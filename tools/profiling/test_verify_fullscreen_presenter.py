import io
import unittest
from unittest.mock import patch

from PIL import Image

from verify_fullscreen_presenter import pattern, verify


def png(image):
    data = io.BytesIO()
    image.save(data, format="PNG")
    return data.getvalue()


class FullscreenPresenter(unittest.TestCase):
    def test_gradient_distinguishes_position_orientation_and_source(self):
        prime = pattern(0)
        self.assertEqual(prime.getpixel((0, 0)), (41, 0, 0))
        self.assertEqual(prime.getpixel((257, 293)), (41, 18, 42))
        self.assertEqual(prime.getpixel((1279, 799)), (41, 84, 46))
        self.assertEqual(pattern(1).getpixel((257, 293)), (68, 18, 42))

    @patch("verify_fullscreen_presenter.subprocess.check_output")
    def test_waits_for_replacement_and_checks_every_pixel(self, capture):
        old, new = pattern(0), pattern(1)
        capture.side_effect = [png(old), png(new)]
        verify("capture", 1)
        self.assertEqual(capture.call_count, 2)
        new.putpixel((640, 15), (41, 162, 15))
        capture.side_effect = [png(new)]
        with patch("verify_fullscreen_presenter.time.monotonic", side_effect=[0, 6]):
            with self.assertRaisesRegex(ValueError, r"640, 15, 641, 16"):
                verify("capture", 1)

    @patch("verify_fullscreen_presenter.subprocess.check_output")
    def test_rejects_wrong_size(self, capture):
        capture.return_value = png(Image.new("RGB", (1280, 720)))
        with self.assertRaisesRegex(ValueError, "Unexpected host size"):
            verify("capture", 0)
