import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

from PIL import Image


def load_verifier():
    path = Path(__file__).with_name("verify-vkms-overlay.py")
    spec = importlib.util.spec_from_file_location("overlay_verifier", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


verify = load_verifier()


class FractionalCaptureTests(unittest.TestCase):
    def test_sampled_clients_are_composed_images_not_scanout(self):
        self.assertIn("vulkan-client", verify.COMPOSED_ROUTES)
        self.assertTrue(verify.COMPOSED_ROUTES.isdisjoint({"direct", "overlay"}))
        self.assertEqual(verify.scanout_route(1, True, False), "overlay")
        self.assertIsNone(verify.scanout_route(1, False, False))
        self.assertIsNone(verify.scanout_route(1, True, True))

    def test_dimensions_and_signed_edges_use_wayland_scale_units(self):
        self.assertEqual(verify.device_pixels(683, 180), 1025)
        self.assertEqual(verify.device_pixels(-3, 180), -5)
        self.assertEqual(verify.patch_rect(3, 150), ((149, 109), (120, 60)))

    def test_sampler_reads_only_displayed_texels_from_padded_primary(self):
        pixels = Image.new("RGB", (5, 4), "red")
        pixels.paste("blue", (0, 0, 4, 3))
        plane = dict(source="4.000000x3.000000+0.000000+0.000000", rect=[4, 3, 0, 0])
        sample = verify.sampled_plane(pixels, plane)
        self.assertEqual(sample.size, (4, 3))
        self.assertEqual(sample.getcolors(), [(12, (0, 0, 255))])

    def test_two_edge_crops_check_source_origin_and_pattern_at_fractional_scale(self):
        for corner, scale, rect, source in [
                ("top-left", 150, [105, 50, 0, 0], (15, 10)),
                ("bottom-right", 210, [28, 19, 772, 581], (0, 0))]:
            with self.subTest(corner=corner):
                w,h,x,y = rect
                left,top = source
                plane = dict(rect=rect, source=f"{w}.000000x{h}.000000+{left}.000000+{top}.000000")
                layer = verify.pattern((verify.device_pixels(96,scale), verify.device_pixels(48,scale)), 149)
                sample = verify.sampled_plane(layer, plane)
                verify.check_overlay_sample(10, (800,600), scale, corner, plane, sample)
                expected = verify.reference(10, (800,600), scale, corner)
                self.assertEqual(sample.tobytes(), expected.crop((x,y,x+w,y+h)).tobytes())
                wrong = dict(plane, source=f"{w}.000000x{h}.000000+{left+1}.000000+{top}.000000")
                with self.assertRaises(AssertionError):
                    verify.check_overlay_sample(10, (800,600), scale, corner, wrong, sample)

    def test_scale_replay_restores_original_bytes_and_preserves_other_edits(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "settings.json"
            original = b'{ "icon_theme": "Yaru" }\n'
            path.write_bytes(original)
            last = verify.change_scale(path, 1.25)
            verify.restore_scale(path, original, last)
            self.assertEqual(path.read_bytes(), original)
            last = verify.change_scale(path, 1.25)
            path.write_text('{"icon_theme":"custom","output_scale":1.25}')
            verify.restore_scale(path, original, last)
            self.assertEqual(json.loads(path.read_bytes()), {"icon_theme": "custom"})
            last = verify.change_scale(path, 1.25)
            path.write_text('{"output_scale":1.75}')
            verify.restore_scale(path, original, last)
            self.assertEqual(json.loads(path.read_bytes()), {"output_scale": 1.75})
