import csv
import importlib
import json
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

summarize = runpy.run_path(str(Path(__file__).with_name("report-client-cadence.py")))["summarize"]


class ThreadAccounting(unittest.TestCase):
    def test_worker_created_and_joined_between_reads_counts_toward_process_cpu(self):
        cadence = importlib.import_module("profile-client-cadence")
        code = """
import sys, threading, time
def work():
    start = time.thread_time_ns()
    while time.thread_time_ns() - start < 40_000_000:
        pass
    print(time.thread_time_ns() - start, flush=True)
print('ready', flush=True)
sys.stdin.readline()
thread = threading.Thread(target=work)
thread.start()
thread.join()
print('joined', flush=True)
sys.stdin.readline()
"""
        with subprocess.Popen([sys.executable, "-c", code], stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, text=True) as child:
            try:
                self.assertEqual(child.stdout.readline().strip(), "ready")
                worker_ns = 0
                def run_worker(_seconds):
                    nonlocal worker_ns
                    child.stdin.write("go\n")
                    child.stdin.flush()
                    worker_ns = int(child.stdout.readline())
                    self.assertEqual(child.stdout.readline().strip(), "joined")
                with patch.object(cadence.time, "sleep", run_worker):
                    sample = cadence.measure(None, child, None, 1, None, "shell-idle", None)
                self.assertGreaterEqual(sample["process_cpu_ns"], worker_ns)
                observed = sum(thread["cpu_ns"] for thread in sample["threads"].values())
                self.assertGreater(sample["process_cpu_ns"] - observed, worker_ns * .9)
                self.assertEqual(sample["total_cpu_ms"], sample["process_cpu_ns"] / 1e6)
            finally:
                child.kill()

    def test_reused_tid_is_excluded_from_observed_groups(self):
        cadence = importlib.import_module("profile-client-cadence")
        before = {(20, 1): ("main", 15, 6, 3), (21, 1): ("old", 30, 4, 8)}
        after = {(20, 1): ("main", 20, 9, 4), (21, 2): ("new", 1, 0, 1)}
        self.assertEqual(cadence.thread_usage(before, after, 20),
                         {"dispatch": {"cpu_ns": 5, "wait_ns": 3, "slices": 1}})


class CadenceReport(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name)
        self.sample = dict(timestamps=[200, 300], elapsed=100_000_000,
                           threads={"strata-render": {"cpu_ns": 3_000_000}}, memory_kib={"pss": 512})

    def record(self, *samples):
        (self.directory / "samples.json").write_text(json.dumps(samples))

    def test_cpu_reports_use_run_duration_and_separate_legacy_thread_totals(self):
        legacy = dict(self.sample, elapsed=1_000_000_000, threads={"dispatch": {"cpu_ns": 5_000_000}})
        fresh = dict(self.sample, elapsed=3_000_000_000, process_cpu_ns=36_000_000,
                     threads={"dispatch": {"cpu_ns": 12_000_000, "wait_ns": 6_000_000},
                              "worker": {"cpu_ns": 18_000_000, "wait_ns": 4_000_000}})
        self.record(legacy, fresh)
        result = summarize([self.directory], cpu=True)["cpu"]
        self.assertEqual(result["process"]["intervals"], 1)
        self.assertEqual(result["process"]["median_ms_per_s"], 12)
        observed = result["observed_threads"]
        self.assertEqual(observed["median_ms_per_s"], 7.5)
        self.assertEqual(observed["weighted_ms_per_s"], 8.75)
        self.assertEqual([row["sample"] for row in observed["median_intervals"]], [1, 2])
        self.assertEqual(observed["peak_interval"]["threads_ms_per_s"], {"dispatch": 4, "worker": 6})
        self.assertEqual([row["name"] for row in result["top_threads"]], ["worker", "dispatch"])
        self.assertEqual(result["top_threads"][0]["runnable_wait_ms_per_s"], 1)
        self.assertIsNone(result["top_threads"][1]["runnable_wait_ms_per_s"])
        self.record(legacy)
        self.assertIsNone(summarize([self.directory], cpu=True)["cpu"]["process"])
        self.record(dict(fresh, process_cpu_ns=-1))
        with self.assertRaisesRegex(ValueError, "invalid CPU interval"):
            summarize([self.directory], cpu=True)

    def test_heap_reports_interval_traffic_and_live_endpoint_separately(self):
        (self.directory / "before.heap").write_bytes(b"heap profile: 8: 100 [12: 120] @ heapprofile\n")
        (self.directory / "after.heap").write_bytes(b"heap profile: 4: 50 [17: 220] @ heapprofile\n")
        sample = dict(self.sample, client_rounds=2, total_cpu_ms=3, heap_before="before.heap", heap_after="after.heap")
        self.record(sample)
        measured = summarize([self.directory], heap=True)["heap"]
        self.assertEqual(measured, dict(intervals=1, allocated_objects=5, allocated_bytes=100,
                                        median_endpoint_live_bytes=50, median_allocated_bytes_per_round=50))
        self.record(dict(sample, client_rounds=0, timestamps=[]))
        self.assertIsNone(summarize([self.directory], heap=True)["heap"]["median_allocated_bytes_per_round"])
        self.record(dict(sample, heap_before="after.heap", heap_after="before.heap"))
        with self.assertRaisesRegex(ValueError, "counters decreased"):
            summarize([self.directory], heap=True)
        self.record(self.sample)
        with self.assertRaisesRegex(ValueError, "missing its heap checkpoint pair"):
            summarize([self.directory], heap=True)
        self.assertNotIn("heap", summarize([self.directory]))

    @unittest.skipUnless(shutil.which("zstd"), "requires zstd")
    def test_compressed_heap_matches_the_raw_checkpoint(self):
        from heap_checkpoints import read_heap_totals
        path = self.directory / "checkpoint.heap"
        path.write_bytes(b"heap profile:  2:   90 [ 7:  200] @ heapprofile\n")
        expected = read_heap_totals(path)
        subprocess.run(["zstd", "-q", "--rm", path], check=True)
        self.assertEqual(read_heap_totals(path), expected)
        path.write_bytes(b"not an allocator header\n")
        with self.assertRaisesRegex(ValueError, "Invalid gperftools heap header"):
            read_heap_totals(path)

    def test_uses_only_submitted_frames_in_measured_range(self):
        self.record(dict(self.sample, first_frame_exclusive=1, last_frame=4, evaluations=3, submitted=2))
        with (self.directory / "frames.csv").open("w") as stream:
            writer = csv.writer(stream)
            writer.writerow(["frame_id", "submitted", "render_us", "damage_pixels", "repair_pixels"])
            for i, submitted, cost in [(1, 1, 9000), (2, 1, 1000), (3, 0, 0), (4, 1, 2000), (5, 1, 9000)]:
                writer.writerow([i, submitted, cost, 16, 24])
        report = summarize([self.directory])
        self.assertEqual(report["submissions"], 2)
        self.assertEqual(report["median_render_ms"], 1.5)
        self.assertEqual(report["p95_render_ms"], 2)
        self.assertEqual(report["median_render_thread_ms_per_callback"], 1.5)
        self.assertEqual(report["callbacks_per_second"], 20)

    def test_untraced_idle_does_not_imply_zero_cost_frames(self):
        self.record(dict(self.sample, timestamps=[]))
        report = summarize([self.directory])
        self.assertEqual(report["callbacks"], 0)
        self.assertIsNone(report["median_render_thread_ms_per_callback"])
        self.assertIsNone(report["submissions"])

    def test_round_cost_is_independent_of_callbacks_per_round(self):
        self.record(dict(self.sample, client_rounds=1, total_cpu_ms=3.5), self.sample)
        report = summarize([self.directory])
        self.assertEqual(report["callbacks"], 4)
        self.assertEqual(report["client_rounds"], {
            "intervals": 1, "completed": 1, "median_cpu_ms_per_round": 3.5})
        self.record(dict(self.sample, client_rounds=3, total_cpu_ms=3.5))
        with self.assertRaisesRegex(ValueError, "completed client rounds"):
            summarize([self.directory])

    def test_grouped_child_callbacks_are_counted_from_client_receipts(self):
        self.record(dict(self.sample, client_rounds=2, delivered_callbacks=144, total_cpu_ms=2.2))
        report = summarize([self.directory])
        self.assertEqual(report["callbacks"], 144)
        self.assertEqual(report["client_rounds"]["completed"], 2)
        self.assertEqual(report["client_rounds"]["median_cpu_ms_per_round"], 1.1)
        self.assertEqual(report["median_render_thread_ms_per_callback"], 0.021)
        self.record(dict(self.sample, delivered_callbacks=1))
        with self.assertRaisesRegex(ValueError, "client callback count"):
            summarize([self.directory])

    def test_recorded_window_requires_matching_trace(self):
        self.record(dict(self.sample, first_frame_exclusive=1, last_frame=4, evaluations=3, submitted=2))
        with self.assertRaisesRegex(ValueError, "missing frame trace"):
            summarize([self.directory])
        (self.directory / "frames.csv").write_text("frame_id,submitted\n2,0\n")
        with self.assertRaisesRegex(ValueError, "disagrees"):
            summarize([self.directory])

    def test_dispatch_queue_includes_skips_and_excludes_retained_animation(self):
        self.record(dict(self.sample, first_frame_exclusive=1, last_frame=4, evaluations=3, submitted=2))
        path = self.directory / "frames.csv"
        path.write_text("frame_id,submitted,render_us,damage_pixels,repair_pixels,origin,render_queue_us\n"
                        "2,1,2000,12,12,dispatch,0\n3,0,10,0,0,dispatch,120\n4,1,2000,10,10,animation,\n")
        self.assertEqual(summarize([self.directory])["render_queue"],
                         dict(evaluations=2, median_us=60, p95_us=120, max_us=120))
        with path.open("a") as f:
            f.write("5,1,2000,10,10,animation,5\n")
        self.record(dict(self.sample, first_frame_exclusive=4, last_frame=5, evaluations=1, submitted=1))
        with self.assertRaisesRegex(ValueError, "invalid render queue"):
            summarize([self.directory])

    def test_stage_distributions_use_only_the_measured_outcome(self):
        self.record(dict(self.sample, first_frame_exclusive=1, last_frame=4, evaluations=3, submitted=2))
        path = self.directory / "frames.csv"
        path.write_text("frame_id,submitted,render_us,damage_pixels,repair_pixels,scene_us,compose_us\n"
                        "1,1,9500,12,12,9000,200\n2,1,800,12,12,300,0\n"
                        "3,0,10,0,0,10,\n4,1,1500,10,10,500,900\n")
        self.assertEqual(summarize([self.directory])["stages"], {
            "submitted": {"scene": dict(evaluations=2, median_us=400, p95_us=500),
                          "compose": dict(evaluations=2, median_us=450, p95_us=900)},
            "skipped": {"scene": dict(evaluations=1, median_us=10, p95_us=10)},
        })
        path.write_text(path.read_text().replace("500,900", "500,-1"))
        with self.assertRaisesRegex(ValueError, "negative compose duration"):
            summarize([self.directory])

    def test_receipts_must_match_measured_sample(self):
        sample = dict(self.sample, first_callback_exclusive=0, last_callback=1)
        (self.directory / "client-events.csv").write_text("frame,event,monotonic_us,server_ms\n"
              "0,queued,0,\n0,done,2,99\n1,queued,3,\n1,done,7,102\n")
        self.record(sample)
        with self.assertRaisesRegex(ValueError, "disagree"):
            summarize([self.directory])
        self.record(dict(sample, timestamps=[7000]))
        events = summarize([self.directory])["client_events"]
        self.assertEqual(events["measured_callbacks"], 1)
        self.assertEqual(events["p95_queue_to_done_ms"], .004)
