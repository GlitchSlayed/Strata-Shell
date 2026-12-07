import json
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
import unittest


samples = runpy.run_path(str(Path(__file__).with_name("report-overlay-uploads.py")))["samples"]


class DrawReport(unittest.TestCase):
    def test_counts_draw_submissions_inside_each_interaction(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            frame = dict(render_us="4", output_scale="1", damage_pixels="16", repair_pixels="16")

            def key(start):
                return dict(start_us=start, end_us=start + 10, focus="today", frame=frame,
                            total_cpu_us=5, main_cpu_us=3, pss_kib=1024)

            (root / "samples.json").write_text(json.dumps([key(i) for i in (0, 20, 40, 60)]))
            trace = root / "uploads.csv"
            trace.write_text("20,1,1,3,64,64,draw,4\n40,1,1,3,64,64,instanced,7\n"
                             "45,1,1,3,64,64,sub,4\n50,1,1,3,64,64,draw,6\n")
            _, rows = samples(root, count_draws=True)
            self.assertEqual([row["draw_calls"] for row in rows], [2, 0])
            self.assertEqual(rows[0]["upload_bytes"], 16)
            trace.write_text("45,1,1,3,64,64,sub,4\n")
            with self.assertRaisesRegex(ValueError, "no GLES draw calls"):
                samples(root, count_draws=True)
            _, rows = samples(root)
            self.assertNotIn("draw_calls", rows[0])
