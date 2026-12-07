"""Exercise recorder startup, signal handling, child exit and partial trace recovery on Linux."""
import csv
import json
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest


RECORDER = Path(__file__).resolve().parents[1] / "profile-shell.py"
# One complete submission whose GPU timer never resolved, then a torn frame row.
SHELL = """
import os, time
from pathlib import Path
Path(os.environ["STRATA_PROFILE_FRAMES"]).write_text(
    "submitted,origin,view,frame_id,render_us,refresh_mhz\\n1,dispatch,desktop,1,200,60000\\n1,dispatch")
Path(os.environ["STRATA_PROFILE_GPU"]).write_text("frame_id,status,scene_ns,compose_ns,output_ns\\n1,ok,3")
print("Strata Wayland socket: fixture", flush=True)
"""


class ProfileRecoveryTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.out = Path(temporary.name) / "run"

    def command(self, shell, *options):
        return [sys.executable, str(RECORDER), "--mode", "native", "--output", str(self.out),
                "--gpu", "--seconds", "30", *options, "--", sys.executable, "-c", shell]

    def report(self, name):
        return json.loads((self.out / name).read_text())

    def records(self, name):
        with (self.out / name).open() as stream:
            return list(csv.DictReader(stream))

    def verify_partial(self):
        samples = self.records("process.csv")
        self.assertGreaterEqual(len(samples), 2)
        self.assertTrue(any(int(row["Pss"] or 0) > 0 for row in samples))
        self.assertEqual(self.report("run.json")["samples"], len(samples))
        self.assertTrue(self.records("threads.csv"))
        self.assertEqual(self.report("frame-summary.json")["submissions"], 1)
        self.assertEqual(self.report("gpu-summary.json")["status"], {"unresolved": 1})

    def test_child_exit_preserves_samples_and_torn_traces(self):
        command = self.command(SHELL + "time.sleep(.65); raise SystemExit(7)")
        result = subprocess.run(command, capture_output=True, timeout=6)
        self.assertNotEqual(result.returncode, 0)
        run = self.report("run.json")
        self.assertEqual((run["status"], run["shell_returncode"]), ("failed", 7))
        self.verify_partial()

    def test_controlled_startup_reports_early_exit(self):
        result = subprocess.run(self.command("raise SystemExit(5)", "--kms-card", "/fixture/card"),
                                capture_output=True, timeout=5)
        self.assertNotEqual(result.returncode, 0)
        run = self.report("run.json")
        self.assertEqual((run["status"], run["shell_returncode"], run["samples"]), ("failed", 5, 0))
        self.assertIsNone(run["ready_seconds"])
        self.assertFalse((self.out / "control.sock").exists())

    def test_thread_window_handles_reuse_gaps_and_incomplete_snapshot(self):
        self.out.mkdir()
        path = self.out / "thread-timeline.jsonl"
        def sample(n, birth=None, cpu=0):
            tasks = [] if birth is None else [dict(tid=41, start_ticks=birth, name="render ) worker",
                                                   cpu_ns=cpu, runqueue_ns=cpu * 2, timeslices=cpu)]
            return json.dumps(dict(seconds=n, monotonic_ns=n * 1000000000, threads=tasks)) + "\n"
        path.write_bytes(("".join([sample(0, 90, 1), sample(1, 90, 8), sample(2, 90, 10),
                                   sample(3), sample(4, 90, 77), sample(5, 135, 2),
                                   sample(6, 135, 5), sample(7, 135, 7)])).encode() + b'{"partial":"\xf0')
        cmd = [sys.executable, str(RECORDER), "--summarize", "--output", str(self.out)]
        def window(start, end):
            return json.loads(subprocess.check_output([*cmd, "--thread-window", str(start), str(end)]))
        report = window(1, 6)
        self.assertEqual((report["samples"], report["first_seconds"], report["last_seconds"]), (6, 1, 6))
        self.assertEqual([(t["start_ticks"], t["cpu_ns"], t["runqueue_ns"], t["timeslices"],
                           t["intervals"], t["observed_ns"]) for t in report["threads"]],
                         [(135, 3, 6, 3, 1, 1000000000), (90, 2, 4, 2, 1, 1000000000)])
        self.assertFalse((self.out / "thread-summary.json").exists())
        self.assertEqual(window(8, 9)["samples"], 0)
        subprocess.run(cmd, check=True)
        self.assertEqual(self.report("thread-summary.json")["samples"], 8)
        failed = subprocess.run([*cmd, "--thread-window", "3", "1"], capture_output=True)
        self.assertNotEqual(failed.returncode, 0)

    def test_timeline_survives_a_failed_recording(self):
        thread = "import ctypes; ctypes.CDLL(None).prctl(15, b'work) name', 0, 0, 0)\n"
        result = subprocess.run(self.command(SHELL + thread + "time.sleep(.9); raise SystemExit(9)",
                                             "--thread-timeline"), capture_output=True, timeout=8)
        self.assertNotEqual(result.returncode, 0)
        timeline = self.report("thread-summary.json")
        self.assertTrue(any(t["name"] == "work) name" and t["observed_ns"] > 0 for t in timeline["threads"]))
        self.assertEqual(self.report("run.json")["shell_returncode"], 9)
        self.assertEqual(timeline["samples"], len(self.records("process.csv")))
        self.assertEqual(list(self.records("threads.csv")[0]), ["tid", "name", "cpu_ns", "runqueue_ns", "timeslices"])

    def test_signal_preserves_live_samples_and_reaps_child(self):
        with subprocess.Popen(self.command(SHELL + "time.sleep(20)"), stderr=subprocess.PIPE) as proc:
            try:
                for _ in range(100):
                    if (self.out / "process.csv").is_file() and len(self.records("process.csv")) >= 3:
                        break
                    time.sleep(.03)
                self.assertEqual(self.report("run.json")["status"], "recording")
                self.assertGreaterEqual(len(self.records("process.csv")), 3)
            finally:
                proc.send_signal(signal.SIGTERM)
                proc.communicate(timeout=6)
            self.assertEqual(proc.returncode, 128 + signal.SIGTERM)
        run = self.report("run.json")
        self.assertEqual((run["status"], run["error"], run["shell_returncode"]),
                         ("interrupted", "SIGTERM", -signal.SIGTERM))
        self.verify_partial()

    def test_workload_failure_survives_independent_summary_failure(self):
        bad = '\nPath(os.environ["STRATA_PROFILE_FRAMES"] + ".1").write_text("render_us,refresh_mhz\\nbad,60000\\n")\n'
        second = '\nframes = Path(os.environ["STRATA_PROFILE_FRAMES"])\nPath(str(frames) + ".2").write_bytes(frames.read_bytes())\n'
        command = self.command(SHELL + bad + second + "time.sleep(20)", "--workload", sys.executable,
                               "--workload-arg=-c", "--workload-arg=raise SystemExit(23)")
        result = subprocess.run(command, capture_output=True, timeout=6)
        self.assertNotEqual(result.returncode, 0)
        run = self.report("run.json")
        self.assertEqual((run["error"], run["workload_returncode"]), ("workload failed (23)", 23))
        self.assertIn("frame-summary.1.json", run["summary_error"])
        self.assertEqual(self.report("frame-summary.2.json")["submissions"], 1)
        self.verify_partial()


if __name__ == "__main__":
    unittest.main()
