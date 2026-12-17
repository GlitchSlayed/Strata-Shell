import io
import unittest
from unittest.mock import patch

from PIL import Image

from verify_solid_layers import bounds, check_solid, solid_frame
from verify_fullscreen_presenter import (
    check_damage, check_occlusion, check_popup, check_route, check_uploads, expected_frame, pattern, verify,
)


def png(image):
    data = io.BytesIO()
    image.save(data, format="PNG")
    return data.getvalue()


class FullscreenPresenter(unittest.TestCase):
    def test_route_checks_reject_fallback_and_stale_direct_frames(self):
        route = ["vulkan-fullscreen-client", "vulkan-fullscreen-shm", "desktop"]
        self.assertEqual(check_route("sampled", "prime", route[:1], 0), 1)
        self.assertEqual(check_route("sampled", "shm", route[:2], 1), 2)
        self.assertEqual(check_route("sampled", "overflow", route, 2), 3)
        for mode, source, frames, before in [
            ("sampled", "shm", route, 2), ("sampled", "argb", route[:2], 1),
            ("sampled", "prime", route[:1], 1), ("blit", "shm", route[:2], 1),
        ]:
            with self.assertRaises(ValueError):
                check_route(mode, source, frames, before)

    def test_opaque_argb_needs_a_proven_region_to_skip_the_black_backdrop(self):
        direct = "vulkan-fullscreen-shm"
        self.assertEqual(check_route("sampled", "argb-opaque", [direct], 0), 1)
        self.assertEqual(check_route("sampled", "argb", ["vulkan-fullscreen-blended"], 0), 1)
        unexpected = [("argb", direct), ("argb", "desktop"), ("argb-opaque", "desktop"),
                      ("argb-opaque", "vulkan-fullscreen-blended"), ("overflow", direct)]
        for source, route in unexpected:
            with self.assertRaises(ValueError):
                check_route("sampled", source, [route], 0)
        for stage in range(52, 59):
            self.assertEqual(expected_frame(stage).tobytes(), pattern(stage % 7).tobytes())

    def test_shm_tree_must_not_silently_take_the_single_layer_route(self):
        route = ["vulkan-fullscreen-shm-tree"]
        self.assertEqual(check_route("sampled", "tree", route, 0), 1)
        for name in ("desktop", "vulkan-fullscreen-shm", "vulkan-fullscreen-client"):
            with self.assertRaises(ValueError):
                check_route("sampled", "tree", [name], 0)
        with self.assertRaises(ValueError):
            check_route("sampled", "resized", route, 0)
        with self.assertRaises(ValueError):
            check_route("sampled", "resized", ["desktop"], 0)
        self.assertEqual(check_route("sampled", "resized", ["vulkan-fullscreen-shm"], 0), 1)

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

    def test_non_square_sources_exercise_all_orientations_and_crop(self):
        # Green and blue at the top left identify the source corner.
        corners = [(0, 0), (0, 24), (84, 46), (82, 0),
                   (84, 0), (0, 0), (0, 46), (82, 24)]
        for stage, corner in enumerate(corners, 10):
            frame = expected_frame(stage)
            self.assertEqual(frame.size, (1280, 800))
            self.assertEqual(frame.getpixel((0, 0))[1:], corner, f"stage {stage}")
        self.assertEqual(expected_frame(18).getpixel((0, 0))[1:], (5, 9))
        self.assertEqual(expected_frame(18).getpixel((1279, 799))[1:], (89, 55))
        self.assertEqual(expected_frame(19).getcolors(), [(1280 * 800, (33, 164, 89))])

    def test_client_uploads_reject_repeated_root_copies_and_missing_patches(self):
        check_uploads(21, 1, 128 * 96 * 4)
        check_uploads(22, 0, 0)
        check_uploads(31, 1, 12 * 8 * 4)
        for args in ((22, 1, 128 * 96 * 4), (29, 1, 1280 * 800 * 4),
                     (31, 0, 0), (31, 1, 128 * 96 * 4), (33, 2, 128 * 96 * 4)):
            with self.assertRaises(ValueError):
                check_uploads(*args)

    def test_child_moves_repair_old_and_new_areas(self):
        old = expected_frame(21)
        new = expected_frame(22)
        self.assertEqual(old.getpixel((32, 16)), (16, 64, 128))
        self.assertEqual(new.getpixel((32, 16)), pattern(6).getpixel((32, 16)))
        self.assertEqual(new.getpixel((208, 16)), (16, 64, 128))
        self.assertTrue(check_damage(22, 24576, 36864))
        self.assertFalse(check_damage(22, 24576, 1280 * 800))
        with self.assertRaises(ValueError):
            check_damage(22, 12288, 24576)

    def test_partial_patch_preserves_area_through_quarter_turn(self):
        self.assertEqual(expected_frame(31).getpixel((91, 122)), (119, 238, 136))
        self.assertEqual(expected_frame(32).getpixel((178, 122)), (119, 238, 136))
        self.assertEqual(expected_frame(33).getpixel((178, 122)), (238, 82, 153))
        self.assertTrue(check_damage(31, 96, 96))
        self.assertTrue(check_damage(33, 96, 16384))
        with self.assertRaises(ValueError):
            check_damage(33, 96, 95)
        with self.assertRaises(ValueError):
            check_damage(33, 1280 * 800, 1280 * 800)

    def test_one_pixel_reveal_and_translucent_cover_need_the_current_lower_tile(self):
        gap = expected_frame(37)
        self.assertEqual(gap.getpixel((319, 128)), (24, 186, 171))
        self.assertEqual(gap.getpixel((320, 128)), (100, 48, 208))
        self.assertEqual(gap.getpixel((321, 128)), (240, 116, 84))
        self.assertEqual(expected_frame(38).getpixel((256, 128)), (100, 48, 208))
        self.assertEqual(expected_frame(40).getpixel((1279, 368)), (240, 116, 84))
        self.assertEqual(expected_frame(41).getpixel((1279, 368)), (178, 24, 104))
        self.assertEqual(expected_frame(42).tobytes(), pattern(6).tobytes())

    def test_measured_coverage_checks_reject_hidden_copies_and_missing_reveals(self):
        check_occlusion(36, 1, 24576, 6144)
        check_occlusion(37, 1, 49152, 6240)
        check_occlusion(38, 0, 0, 6144)
        check_occlusion(41, 2, 73728, 3072)
        for args in ((35, 3, 98304, 12288), (36, 2, 73728, 12288),
                     (37, 0, 0, 12288), (40, 1, 24576, 12288),
                     (37, 1, 49152, 12384), (38, 0, 0, 12288), (41, 2, 73728, 9216)):
            with self.assertRaises(ValueError):
                check_occlusion(*args)

    def test_popup_geometry_child_stacking_and_nested_role_removal(self):
        menu = expected_frame(43)
        self.assertEqual(menu.getpixel((296, 196)), (16, 64, 128))
        self.assertEqual(menu.getpixel((295, 196)), pattern(6).getpixel((295, 196)))
        self.assertEqual(expected_frame(44).getpixel((288, 204)), (253, 100, 11))
        self.assertEqual(expected_frame(45).getpixel((288, 204)), pattern(6).getpixel((288, 204)))
        self.assertEqual(expected_frame(46).getpixel((318, 220)), (254, 50, 5))
        self.assertEqual(expected_frame(47).getpixel((318, 220)), (253, 100, 11))
        self.assertEqual(expected_frame(48).tobytes(), menu.tobytes())
        self.assertEqual(expected_frame(49).tobytes(), pattern(6).tobytes())
        self.assertEqual(expected_frame(50).getpixel((1279, 799)), (74, 184, 128))
        self.assertEqual(expected_frame(51).tobytes(), pattern(6).tobytes())

    def test_popup_reuse_clipping_and_old_and_new_button_damage(self):
        check_popup(43, 1, 17472, 4368)
        check_popup(45, 0, 0, 1496)
        check_popup(45, 0, 0, 848)
        check_popup(47, 0, 0, 1050)
        check_popup(50, 1, 6144, 100)
        for args in ((43, 0, 0, 4368), (45, 1, 1728, 1496), (45, 0, 0, 432),
                     (47, 0, 0, 0), (49, 1, 4096000, 4368), (50, 1, 6144, 1536),
                     (51, 0, 0, 1280 * 800)):
            with self.assertRaises(ValueError):
                check_popup(*args)

    def test_solid_color_channels_stack_and_fractional_edges(self):
        self.assertEqual(solid_frame(60).getpixel((0, 18)), (136, 32, 64))
        self.assertEqual(solid_frame(62).tobytes(), solid_frame(59).tobytes())
        self.assertEqual(solid_frame(64).getpixel((223, 96)), (224, 144, 32))
        self.assertEqual(solid_frame(65).getpixel((223, 96)), (240, 72, 16))
        self.assertEqual(solid_frame(71).getpixel((0, 0)), (19, 54, 66))
        self.assertEqual(bounds(150)[1], (255, 113, 330, 160))
        self.assertEqual(bounds(210)[3], (1264, 782, 1280, 800))
        clipped = solid_frame(67, 210)
        self.assertEqual(clipped.getpixel((1264, 782)), (0, 0, 255))
        self.assertEqual(clipped.getpixel((1263, 782)), (16, 64, 128))

    def test_solid_color_damage_does_not_upload_textures(self):
        def row(calls, size, area):
            return {"client_shm_uploads": calls, "client_shm_upload_bytes": size, "damage_pixels": area}

        check_solid(60, row(0, 0, 1976))
        check_solid(61, row(0, 0, 4256))
        check_solid(64, row(1, 2304, 576))
        check_solid(68, row(0, 0, 288), 210)
        for stage, metrics in [(60, row(1, 4, 1976)), (61, row(0, 0, 2280)),
                               (64, row(0, 0, 576)), (65, row(1, 2304, 576)),
                               (68, row(0, 0, 1024000))]:
            with self.assertRaises(ValueError):
                check_solid(stage, metrics)

    def test_translucent_root_preserves_lower_siblings_and_explicit_black(self):
        self.assertEqual(solid_frame(72).getpixel((0, 0)), (128, 0, 0))
        self.assertEqual(solid_frame(73).getpixel((222, 95)), (240, 72, 16))
        self.assertEqual(solid_frame(74).getpixel((222, 95)), (128, 0, 0))
        self.assertEqual(solid_frame(75).getpixel((0, 0)), (0, 0, 0))
        self.assertEqual(solid_frame(75).getpixel((270, 120)), (224, 144, 32))
        self.assertEqual(solid_frame(76).getpixel((270, 120)), (120, 104, 80))
        self.assertEqual(solid_frame(77).getpixel((270, 120)), (16, 64, 128))
        self.assertEqual(solid_frame(78).getpixel((270, 120)), (240, 72, 16))
        self.assertEqual(solid_frame(79, 210).getpixel((1279, 799)), (240, 72, 16))
        self.assertEqual(solid_frame(80, 210).getpixel((1279, 799)), (224, 144, 32))
        self.assertEqual(solid_frame(81, 210).getpixel((1279, 799)), (128, 0, 0))

    def test_capacity_fallback_loses_neither_the_root_nor_the_final_dot(self):
        self.assertEqual(solid_frame(82).getpixel((72, 40)), (0, 0, 255))
        self.assertEqual(solid_frame(83).getpixel((72, 40)), (128, 0, 0))
        self.assertEqual(solid_frame(83).getpixel((68, 40)), (0, 0, 255))
        self.assertEqual(solid_frame(84).tobytes(), solid_frame(72).tobytes())
        base = "vulkan-fullscreen-blended"
        self.assertEqual(check_route("sampled", "overflow", ["desktop"], 0), 1)
        self.assertEqual(check_route("sampled", "blended", ["desktop", base], 1), 2)
        with self.assertRaises(ValueError):
            check_route("sampled", "blended", ["desktop"], 0)

    def test_fullscreen_geometry_uses_window_origins_and_exposes_margins(self):
        bg, tile = (16, 64, 128), (224, 144, 32)
        first = solid_frame(86, 210)
        self.assertEqual(first.getpixel((116, 79)), (0, 0, 0))
        self.assertEqual(first.getpixel((117, 79)), bg)
        self.assertEqual(first.getpixel((1163, 722)), bg)
        self.assertEqual(first.getpixel((1164, 722)), (0, 0, 0))
        self.assertEqual(solid_frame(87).getpixel((66, 54)), tile)
        self.assertEqual(solid_frame(87).getpixel((67, 54)), bg)
        self.assertEqual(solid_frame(88).tobytes(), solid_frame(86).tobytes())
        self.assertEqual(solid_frame(90).getpixel((67, 54)), tile)
        self.assertEqual(solid_frame(93, 210).getpixel((0, 0)), (68, 19, 12))
        self.assertEqual(solid_frame(94, 210).getpixel((0, 0)), (68, 5, 4))
        self.assertEqual(solid_frame(95).getpixel((72, 49)), (95, 5, 4))
        self.assertEqual(solid_frame(96).getpixel((72, 49)), (95, 0, 0))
        self.assertEqual(solid_frame(97).tobytes(), solid_frame(59).tobytes())

    def test_window_geometry_changes_do_not_reupload_unchanged_images(self):
        def row(calls, size, area):
            return {"client_shm_uploads": calls, "client_shm_upload_bytes": size, "damage_pixels": area}

        check_solid(87, row(1, 2304, 288))
        check_solid(88, row(0, 0, 288))
        check_solid(90, row(0, 0, 288))
        check_solid(94, row(0, 0, 1280 * 800))
        check_solid(96, row(0, 0, 1151 * 714))
        for stage, metrics in [(87, row(1, 2304, 576)), (89, row(0, 0, 288)),
                               (94, row(1, 1302 * 814 * 4, 1280 * 800)),
                               (96, row(0, 0, 1280 * 800))]:
            with self.assertRaises(ValueError):
                check_solid(stage, metrics)
        with self.assertRaises(ValueError):
            check_route("sampled", "letterbox", ["vulkan-fullscreen-shm"], 0)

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
