"""Regression tests for delayed, missing and interrupted frame measurements."""
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

module = importlib.util.spec_from_file_location("profiler", Path(__file__).resolve().parents[1] / "profile-shell.py")
profiler = importlib.util.module_from_spec(module)
module.loader.exec_module(profiler)


class GpuSummaryTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.frames = Path(work.name) / "frames.csv"
        self.queries = Path(work.name) / "gpu-frames.csv"
        self.frames.write_text(
            "frame_id,submitted,origin,view\n"
            "1,0,dispatch,desktop\n2,1,dispatch,desktop\n3,1,animation,overview\n"
            "4,1,animation,overview\n5,1,dispatch,desktop\n6,1,dispatch,desktop\n"
        )
        self.header = "frame_id,status,scene_ns,compose_ns,output_ns\n"

    def test_results_join_by_id_and_incomplete_records_count_as_unresolved(self):
        self.queries.write_text(self.header + "4,ok,2,3,4\n2,ok,0,1,0\n3,disjoint,,,\n5,busy,,,\n6,ok,2")
        summary = profiler.summarize_gpu(self.frames, self.queries)
        self.assertEqual(summary["status"], {"ok": 2, "disjoint": 1, "busy": 1, "unresolved": 1})
        self.assertEqual(summary["submissions"], 5)
        self.assertEqual(summary["groups"]["animation/overview"]["frame_ns"]["p50"], 9)
        self.assertEqual(summary["groups"]["dispatch/desktop"]["scene_ns"]["p99"], 0)

    def test_scanout_bypass_and_lock_queries_have_separate_coverage(self):
        self.frames.write_text(
            "frame_id,submitted,origin,view\n1,1,dispatch,direct-scanout\n"
            "2,1,dispatch,lock\n3,0,dispatch,overlay-scanout\n4,1,dispatch,overlay-scanout\n"
            "5,1,dispatch,lock\n6,1,dispatch,desktop\n"
        )
        self.queries.write_text(self.header + "5,pending_at_shutdown,,,\n2,ok,3,7,2\n")
        summary = profiler.summarize_gpu(self.frames, self.queries)
        self.assertEqual(summary["submissions"], 5)
        self.assertEqual(summary["status"], {"ok": 1, "unresolved": 1,
                                             "pending_at_shutdown": 1, "scanout_bypass": 2})
        self.assertEqual(summary["groups"]["dispatch/lock"]["frame_ns"]["p50"], 12)
        self.queries.write_text(self.header + ",unsupported,,,\n")
        summary = profiler.summarize_gpu(self.frames, self.queries)
        self.assertEqual(summary["status"], {"scanout_bypass": 2, "unsupported": 3})

    def test_delayed_duplicate_and_unmatched_query_payloads(self):
        # A timer completion supersedes its earlier status. Unsubmitted and
        # superseded rows never contribute timings to the distribution.
        self.queries.write_text(self.header + "2,ok,incomplete,,,\n"
                                "1,ok,unused,,,\n3,ok,4,5,6\n2,ok,1,2,3\n")
        result = profiler.summarize_gpu(self.frames, self.queries)
        self.assertEqual(result["status"], {"ok": 2, "unresolved": 3})
        self.assertEqual(result["groups"]["dispatch/desktop"]["frame_ns"]["p95"], 6)
        self.assertEqual(result["groups"]["animation/overview"]["frame_ns"]["p95"], 15)
        with self.queries.open("a") as stream:
            stream.write(",unsupported,,,\n")
        self.assertEqual(profiler.summarize_gpu(self.frames, self.queries),
                         {"available": False, "reason": "unsupported", "submissions": 5})

    def test_missing_extension_preserves_submission_count(self):
        self.queries.write_text(self.header + ",unsupported,,,\n")
        self.assertEqual(profiler.summarize_gpu(self.frames, self.queries),
                         {"available": False, "reason": "unsupported", "submissions": 5})


class ComponentSummaryTests(unittest.TestCase):
    def test_raster_bytes_count_allocations_and_reuse_separately(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "components.csv"
            path.write_text("elapsed_us,component,event,lookup_ns,raster_bytes\n"
                            "1,shell-raster,allocate,100,128\n2,shell-raster,reuse,40,128\n"
                            "3,shell-raster,allocate,200,256\n4,panel,build,20,\n")
            summary = profiler.summarize_components(path)
        self.assertEqual(summary["shell-raster"]["allocate"]["raster_bytes"], 384)
        self.assertEqual(summary["shell-raster"]["reuse"]["raster_bytes"], 128)
        self.assertNotIn("raster_bytes", summary["panel"]["build"])

    def test_builds_and_reuse_are_independent_for_each_node(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "components.csv"
            path.write_text("elapsed_us,component,event,lookup_ns\n"
                            "1,panel,build,300\n2,panel,reuse,20\n3,app-grid,build,400\n"
                            "4,panel,reuse,10\n5,panel,reuse,27")
            summary = profiler.summarize_components(path)
        self.assertEqual(summary["panel"]["reuse"], {"count": 2, "total_ns": 30, "p50_ns": 10})
        self.assertEqual(summary["panel"]["build"]["count"], 1)
        self.assertEqual(set(summary["app-grid"]), {"build"})


class ClientUploadTests(unittest.TestCase):
    def test_client_staging_is_separate_from_shell_and_legacy_fields(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "frames.csv"
            fields = "submitted,origin,view,render_us,refresh_mhz"
            row = "1,dispatch,vulkan-fullscreen-shm,8000,60000"
            path.write_text(fields + ",client_shm_uploads,client_shm_upload_bytes\n"
                            + row + ",1,1024\n" + row + ",0,0\n")
            summary = profiler.summarize_frames(path)["groups"]["dispatch/vulkan-fullscreen-shm"]
            self.assertEqual((summary["client_shm_uploads"], summary["client_shm_upload_bytes"]),
                             (1, 1024))
            self.assertNotIn("overlay_upload_bytes", summary)
            path.write_text(fields + "\n" + row + "\n")
            legacy = profiler.summarize_frames(path)["groups"]["dispatch/vulkan-fullscreen-shm"]
            self.assertNotIn("client_shm_uploads", legacy)


class TransitionSummaryTests(unittest.TestCase):
    def test_draw_counts_follow_submissions_and_legacy_frames_remain_readable(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "frames.csv"
            fields = "submitted,origin,view,render_us,refresh_mhz"
            row = "1,animation,quick-settings,8000,60000"
            path.write_text(fields + ",transition_draws,transition_regions,overlay_uploads,overlay_upload_bytes,banner_underlay_uploads,banner_underlay_upload_bytes\n"
                            + row + ",4,15,1,4096,1,8192\n" + row + ",3,11,2,128,0,0\n0,animation,quick-settings,5,60000,0,0,0,0,0,0\n")
            summary = profiler.summarize_frames(path)["groups"]["animation/quick-settings"]
            self.assertEqual((summary["count"], summary["transition_draws"], summary["transition_regions"]),
                             (2, 7, 26))
            self.assertEqual((summary["overlay_uploads"], summary["overlay_upload_bytes"]), (3, 4224))
            self.assertEqual((summary["banner_underlay_uploads"], summary["banner_underlay_upload_bytes"]), (1, 8192))
            path.write_text(fields + ",transition_source_preparations,transition_textured_layers\n"
                            + row + ",2,29\n" + row + ",1,8\n0,animation,quick-settings,5,60000,1,1\n")
            summary = profiler.summarize_frames(path)["groups"]["animation/quick-settings"]
            self.assertEqual((summary["transition_source_preparations"], summary["transition_textured_layers"]), (3, 37))
            path.write_text(fields + ",stage_clips,stage_pixels\n" + row + ",2,6000\n" +
                            row + ",1,4000\n0,animation,quick-settings,5,60000,2,1440\n")
            summary = profiler.summarize_frames(path)["groups"]["animation/quick-settings"]
            self.assertEqual((summary["stage_clips"], summary["stage_pixels"]), (3, 10000))
            self.assertEqual(profiler.summarize_frames(path)["stage_without_submission"],
                             {"frames": 1, "clips": 2, "pixels": 1440})
            path.write_text(fields + "\n" + row + "\n")
            self.assertNotIn("transition_draws", profiler.summarize_frames(path)["groups"]["animation/quick-settings"])


class OutputSummaryTests(unittest.TestCase):
    def test_repair_distribution_preserves_timing_populations(self):
        with tempfile.TemporaryDirectory() as tmp:
            frames = Path(tmp) / "frames.csv"
            frames.write_text(
                "frame_id,submitted,origin,view,refresh_mhz,render_us,output_us,submit_us,damage_pixels,repair_pixels\n"
                "1,1,dispatch,desktop,60000,10,2,3,12,12\n"
                "2,0,dispatch,desktop,60000,1,0,0,0,0\n"
                "3,1,dispatch,desktop,60000,20,5,9,12,80\n"
                "4,1,dispatch,desktop,60000,40,15,19,9,80\n"
            )
            gpu = Path(tmp) / "gpu-frames.csv"
            gpu.write_text("frame_id,status,scene_ns,compose_ns,output_ns\n"
                           "3,pending_at_shutdown,,,\n4,ok,5,7,240\n1,ok,12,105,35\n")
            cpu = profiler.summarize_frames(frames)["groups"]["dispatch/desktop"]["by_repair"]
            self.assertEqual(cpu["expanded"]["count"], 2)
            self.assertEqual(cpu["expanded"]["repair_pixels"], 160)
            self.assertEqual(cpu["expanded"]["damage_pixels"], 21)
            self.assertEqual(cpu["expanded"]["submit_us"], dict(p50=9, p95=19, p99=19))
            samples = profiler.summarize_gpu(frames, gpu)["groups"]["dispatch/desktop"]["by_repair"]
            self.assertEqual(samples["expanded"]["count"], 1)
            self.assertEqual(samples["expanded"]["output_ns"]["p50"], 240)
            self.assertEqual(samples["equal"]["output_ns"]["p50"], 35)

    def test_offline_cli_keeps_worker_and_controller_namespaces_independent(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            for suffix, view, ns in (("", "desktop", 7), (".2", "lock", 91)):
                (directory / f"frames.csv{suffix}").write_text(
                    "frame_id,submitted,origin,view,refresh_mhz,render_us,damage_pixels,repair_pixels\n"
                    f"1,1,dispatch,{view},60000,1,1,1\n")
                (directory / f"gpu-frames.csv{suffix}").write_text(
                    f"frame_id,status,scene_ns,compose_ns,output_ns\n1,ok,1,2,{ns}\n")
            for controller in (55, 56):
                (directory / f"kms-frames.csv.crtc-{controller}").write_text(
                    "crtc,sequence,event_us,damage_pixels,repair_pixels,transfer,transfer_us\n"
                    f"{controller},1,100,25,50,dmabuf,7\n")
            (directory / "frames.csv.bak").write_text("unused")
            (directory / "gpu-frames.csv.1").write_text("has no matching frame stream")
            (directory / "kms-frames.csv.crtc-55.bak").write_text("unused")
            (directory / "frame-summary.2.json").write_text("stale report")
            inputs = {p: p.read_bytes() for p in directory.glob("*csv*")}
            subprocess.run([sys.executable, profiler.__file__, "--summarize", "--output", tmp], check=True)
            summaries = {p.name: json.loads(p.read_bytes()) for p in directory.glob("*json")}
            self.assertEqual(set(summaries), {"frame-summary.json", "frame-summary.2.json",
                             "gpu-summary.json", "gpu-summary.2.json", "kms-summary.crtc-55.json",
                             "kms-summary.crtc-56.json"})
            self.assertEqual(summaries["gpu-summary.2.json"]["groups"]["dispatch/lock"]["output_ns"]["p50"], 91)
            self.assertEqual(summaries["gpu-summary.json"]["groups"]["dispatch/desktop"]["output_ns"]["p50"], 7)
            for controller in (55, 56):
                summary = summaries[f"kms-summary.crtc-{controller}.json"]
                self.assertEqual(set(summary["controllers"]), {str(controller)})
                self.assertEqual(summary["by_repair"]["expanded"]["transfer_us"]["p95"], 7)
            self.assertTrue(all(path.read_bytes() == original for path, original in inputs.items()))

    def test_rejects_capture_arguments_during_replay_and_nonfinite_recording_duration(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "capture"
            for arguments in (["--summarize", "--seconds", "2"],
                              ["--mode", "native", "--seconds", "nan", "--", "/bin/true"],
                              ["--mode", "native", "--seconds", "inf", "--", "/bin/true"]):
                result = subprocess.run([sys.executable, profiler.__file__, "--output", str(dest), *arguments],
                                        capture_output=True, timeout=5)
                self.assertEqual(result.returncode, 2)
                self.assertFalse(dest.exists())

    def test_offscreen_only_and_header_only_keep_distinct_coverage(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "frames.csv"
            header = "submitted,stage_clips,stage_pixels,refresh_mhz,render_us\n"
            path.write_text(header)
            empty = {"evaluations": 0, "submissions": 0, "groups": {}}
            self.assertEqual(profiler.summarize_frames(path), empty)
            path.write_text(header + "0,3,200,60000,85\n0,0,0,60000,3\n0,3")
            self.assertEqual(profiler.summarize_frames(path),
                             {**empty, "evaluations": 2, "stage_without_submission":
                              {"frames": 1, "clips": 3, "pixels": 200}})

    def test_legacy_frames_include_all_rows_and_keep_large_exact_integers(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "frames.csv"
            large = 2 ** 64
            path.write_text("render_us,refresh_mhz,damage_pixels,repair_pixels\n"
                            f"100,60000,{large},0\n200,60000,0,0\n300,60000,4,4\n400,60000,8,12\n")
            summary = profiler.summarize_frames(path)
            group = summary["groups"]["all/desktop"]
            self.assertEqual(group["render_us"], {"p50": 200, "p95": 400, "p99": 400})
            self.assertEqual(group["damage_pixels"], large + 12)
            self.assertEqual(set(group["by_repair"]), {"smaller", "empty", "equal", "expanded"})
            self.assertEqual(group["by_repair"]["smaller"],
                             {"count": 1, "damage_pixels": large, "repair_pixels": 0})

    def test_older_single_stream_and_empty_recording(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            self.assertEqual(profiler.write_trace_summaries(directory), 0)
            (directory / "frames.csv.12").write_text(
                "submitted,origin,view,render_us,refresh_mhz\n1,dispatch,desktop,4,60000\n")
            self.assertEqual(profiler.write_trace_summaries(directory), 1)
            summary = json.loads((directory / "frame-summary.12.json").read_bytes())
            self.assertNotIn("by_repair", summary["groups"]["dispatch/desktop"])


if __name__ == "__main__":
    unittest.main()
