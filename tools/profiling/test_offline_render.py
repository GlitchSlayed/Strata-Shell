import importlib
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from PIL import Image

report = importlib.import_module("report-offline-render")


class OfflineRenderTests(unittest.TestCase):
    def test_empty_interval_is_valid_but_truncation_is_not(self):
        self.assertEqual(report.interval([0, 1, 2], [2, 2]), [])
        self.assertEqual(report.interval([0, 1, 2], [1, 3]), [1, 2])
        for bounds in ([-1, 1], [3, 2], [0, 4]):
            with self.subTest(bounds=bounds), self.assertRaises(ValueError):
                report.interval([0, 1, 2], bounds)

    def test_offline_blank_checks_pixels_and_kernel_checksum_independently(self):
        with TemporaryDirectory() as temp:
            path = Path(temp)
            image = Image.new("RGB", (3, 2))
            image.save(path / "offline.png")
            crc = report.checksum(image)
            (path / "offline.crc").write_text(crc)
            self.assertEqual(report.image_crc(path, "offline", (3, 2), report.BLACK), crc)
            with self.assertRaisesRegex(ValueError, "desktop"):
                report.image_crc(path, "offline", (3, 2), desktop=True)
            (path / "offline.crc").write_text("bad crc")
            with self.assertRaisesRegex(ValueError, "checksum"):
                report.image_crc(path, "offline", (3, 2), report.BLACK)
            image.putpixel((2, 1), (1, 0, 0))
            image.save(path / "offline.png")
            (path / "offline.crc").write_text(report.checksum(image))
            with self.assertRaisesRegex(ValueError, "unexpected pixels"):
                report.image_crc(path, "offline", (3, 2), report.BLACK)
