import importlib
import json
import tempfile
import unittest
from contextlib import contextmanager
from pathlib import Path
from unittest.mock import Mock

from PIL import Image
from lock_pixels import matches_lock_pixels

lock = importlib.import_module("profile-lock-idle")


class LockEdit(unittest.TestCase):
    def test_blend_rounding_is_limited_to_one_level_inside_the_widget(self):
        expected = Image.new("RGB", (5, 4))
        for point, value, matches in [((2, 2), 1, True), ((2, 2), 2, False), ((0, 0), 1, False)]:
            with self.subTest(point=point, value=value):
                image = expected.copy()
                image.putpixel(point, (0, value, 0))
                self.assertEqual(matches_lock_pixels(image, expected, [(1, 1, 3, 3)]), matches)

    def test_heap_checkpoints_bracket_only_the_edit(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "edit.json"
            trace = Path(directory) / "frames.csv"
            trace.write_text("frame_id,view\n6,lock\n")
            heap = Mock()
            heap.capture.side_effect = ["before", "after"]
            with lock.record_edit(path, None, trace, None, heap):
                self.assertEqual(heap.capture.call_count, 1)
                with trace.open("a") as stream:
                    stream.write("7,lock\n")
            report = json.loads(path.read_text())
            self.assertEqual(report["heap_before"], "before")
            self.assertEqual(report["heap_after"], "after")
            self.assertEqual((report["first_frame"], report["frame_count"]), (1, 1))
            self.assertGreater(report["callback_ns"], 0)

    def test_lost_callback_closes_cpu_profile_and_records_failure(self):
        stopped = []
        @contextmanager
        def recording(shell):
            try:
                yield "cpu.prof.0"
            finally:
                stopped.append(shell)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "edit.json"
            cpu = Mock(recording=recording)
            with self.assertRaisesRegex(RuntimeError, "lost callback"):
                with lock.record_edit(path, 123, None, cpu, None):
                    raise RuntimeError("lost callback")
            self.assertEqual(stopped, [123])
            self.assertEqual(json.loads(path.read_text()), {"cpu_profile": "cpu.prof.0", "error": "lost callback"})
