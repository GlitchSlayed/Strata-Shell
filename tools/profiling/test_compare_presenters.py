import tempfile
import unittest
from pathlib import Path

from PIL import Image

from compare_presenters import check, compare


class PresenterComparison(unittest.TestCase):
    def test_exact_or_clock_only_and_never_ignore_a_client_pixel(self):
        with tempfile.TemporaryDirectory() as directory:
            a, b = (Path(directory) / name for name in ("a.png", "b.png"))
            desktop = Image.new("RGB", (1280, 800))
            desktop.save(a)
            self.assertTrue(compare(a, a))
            desktop.putpixel((640, 16), (10, 20, 30))
            desktop.save(b)
            self.assertFalse(compare(a, b))
            for point in ((640, 32), (736, 10), (543, 10), (800, 420)):
                changed = desktop.copy()
                changed.putpixel(point, (0, 1, 0))
                changed.save(b)
                with self.assertRaisesRegex(ValueError, "pixels differ"):
                    compare(a, b)

    def test_reject_wrong_resolution_and_missing_stages(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            frame = path / "frame.png"
            Image.new("RGB", (640, 400)).save(frame)
            with self.assertRaisesRegex(ValueError, "1280x800"):
                compare(frame, frame)
            with self.assertRaises(FileNotFoundError):
                check(path, path)
