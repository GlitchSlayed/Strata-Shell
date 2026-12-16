import io
import unittest
from unittest.mock import patch

from PIL import Image

from verify_fullscreen_presenter import check_route, expected_frame, pattern, verify


def png(image):
    data = io.BytesIO()
    image.save(data, format="PNG")
    return data.getvalue()


class FullscreenPresenter(unittest.TestCase):
    def test_route_checks_reject_fallback_and_stale_direct_frames(self):
        route = ["vulkan-fullscreen-client", "vulkan-fullscreen-shm", "desktop"]
        self.assertEqual(check_route("sampled", "prime", route[:1], 0), 1)
        self.assertEqual(check_route("sampled", "shm", route[:2], 1), 2)
        self.assertEqual(check_route("sampled", "argb", route, 2), 3)
        for mode, source, frames, before in [
            ("sampled", "shm", route, 2), ("sampled", "argb", route[:2], 1),
            ("sampled", "prime", route[:1], 1), ("blit", "shm", route[:2], 1),
        ]:
            with self.assertRaises(ValueError):
                check_route(mode, source, frames, before)

    def test_shm_tree_must_not_silently_take_the_single_layer_route(self):
        route = ["vulkan-fullscreen-shm-tree"]
        self.assertEqual(check_route("sampled", "tree", route, 0), 1)
        for name in ("desktop", "vulkan-fullscreen-shm", "vulkan-fullscreen-client"):
            with self.assertRaises(ValueError):
                check_route("sampled", "tree", [name], 0)
        with self.assertRaises(ValueError):
            check_route("sampled", "transformed", route, 0)

    def test_tree_preserves_premultiplied_alpha_order_and_clipping(self):
        blue = (16, 64, 128)
        first = expected_frame(4)
        self.assertEqual(first.getpixel((0, 17)), blue)
        self.assertNotEqual(first.getpixel((83, 17)), blue)
        self.assertEqual(first.getpixel((47, 48)), (136, 32, 64))
        self.assertEqual(expected_frame(5).getpixel((47, 48)), blue)
        clipped = expected_frame(6)
        self.assertEqual(clipped.getpixel((1248, 783)), pattern(6).getpixel((1248, 783)))
        self.assertEqual(clipped.getpixel((1279, 799)), (229, 42, 23))
        self.assertEqual(expected_frame(7).tobytes(), pattern(0).tobytes())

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
