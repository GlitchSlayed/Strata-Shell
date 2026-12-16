import unittest

from verify_fullscreen_churn import (
    check_descriptors, check_partial, expected_pixels, filtered_edits, geometry, mixed_pixels, rotated_pixels,
)


class ProtectedTrace(unittest.TestCase):
    def setUp(self):
        self.full = dict(view="lock", damage_pixels="1024000", repair_pixels="1024000")

    def test_black_transitions_both_repaint_even_after_partial_edits(self):
        from verify_nested_lock import verify_lock_trace
        rows = [self.full, *[dict(self.full, damage_pixels=64) for _ in range(6)], self.full]
        verify_lock_trace(rows)
        for edge in [0, -1]:
            for metric in ["damage_pixels", "repair_pixels"]:
                changed = list(rows)
                changed[edge] = dict(self.full, **{metric: "1023999"})
                with self.assertRaisesRegex(ValueError, "fully replace"):
                    verify_lock_trace(changed)

    def test_retained_lock_stage_needs_a_real_partial_repair(self):
        from verify_nested_lock import verify_lock_trace
        rows = [self.full] * 8
        with self.assertRaisesRegex(ValueError, "Missing partial"):
            verify_lock_trace(rows, retained=True)
        rows[3] = dict(self.full, damage_pixels=1024)
        verify_lock_trace(rows)  # ordinary rotating EGL buffers can need a larger repair
        with self.assertRaisesRegex(ValueError, "Unexpected retained"):
            verify_lock_trace(rows, retained=True)
        rows[3]["repair_pixels"] = "1024"
        self.assertEqual(verify_lock_trace(rows, retained=True), (7169024, 8192000))

    def test_all_protected_submissions_must_be_present_and_locked(self):
        from verify_nested_lock import verify_lock_trace
        rows = [self.full] * 8
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            verify_lock_trace(rows[1:])
        rows[4] = dict(self.full, view="desktop")
        with self.assertRaisesRegex(ValueError, "non-lock"):
            verify_lock_trace(rows)

    def test_screen_capture_must_match_the_visible_color_and_alpha(self):
        from PIL import Image
        from verify_nested_lock import verify_screenshot
        expected = Image.new("RGB", (4, 3), (3, 4, 10))
        actual = expected.convert("RGBA")
        verify_screenshot(actual, expected)
        with self.assertRaisesRegex(ValueError, "size"):
            verify_screenshot(actual.crop((0, 0, 3, 3)), expected)
        actual.putpixel((3, 2), (3, 4, 10, 254))
        with self.assertRaisesRegex(ValueError, "opaque"):
            verify_screenshot(actual, expected)
        actual.putpixel((3, 2), (3, 4, 11, 255))
        with self.assertRaisesRegex(ValueError, "unexpected RGB"):
            verify_screenshot(actual, expected)

    def test_locked_capture_cannot_be_mistaken_for_an_unlocked_image(self):
        from pathlib import Path
        from types import SimpleNamespace
        from unittest.mock import patch
        from verify_nested_lock import capture_resumed
        args = SimpleNamespace(trace=Path("fixture/frames.csv"))
        with patch("verify_nested_lock.saved_screens", return_value={"stale.png"}):
            with self.assertRaisesRegex(ValueError, "protected interval"):
                capture_resumed(args, set(), None, None)

    def test_first_post_unlock_submission_matters_not_an_idle_duplicate(self):
        from verify_nested_lock import verify_full_resume
        full = dict(self.full, view="vulkan-fullscreen-mixed")
        partial = dict(full, repair_pixels="1073")
        verify_full_resume([full, partial], full["view"])
        for rows in [[], [self.full, full], [partial, full]]:
            with self.assertRaisesRegex(ValueError, "after unlock"):
                verify_full_resume(rows, full["view"])


class FullscreenChurn(unittest.TestCase):
    def test_spatial_oracle_distinguishes_the_final_physical_row_and_column(self):
        image = expected_pixels(1)
        self.assertEqual(image.getpixel((1279, 799)), (68, 84, 46))
        self.assertNotEqual(image.getpixel((1278, 799)), image.getpixel((1279, 799)))
        self.assertNotEqual(image.getpixel((1279, 798)), image.getpixel((1279, 799)))
        self.assertEqual(expected_pixels(3).getcolors(), [(1280 * 800, (238, 127, 3))])

    def test_mixed_overlays_change_order_and_clip_in_output_pixels(self):
        self.assertEqual(mixed_pixels(1, 120).getpixel((30, 60)), (136, 32, 64))
        self.assertEqual(mixed_pixels(4, 120).getpixel((30, 60)), (16, 64, 128))
        clipped = mixed_pixels(4, 240)
        self.assertEqual(clipped.getpixel((111, 88)), (16, 64, 128))
        self.assertEqual(clipped.getpixel((112, 88)), (149, 112, 88))
        self.assertEqual(mixed_pixels(3, 150).getpixel((0, 0)), (238, 127, 3))

    def test_premultiplied_root_exposes_only_the_underlay_not_the_unblended_tile(self):
        frame = mixed_pixels(1, 120, partial=True, blended=True)
        self.assertEqual(frame.getpixel((11, 40)), (21, 6, 20))
        self.assertEqual(frame.getpixel((12, 40)), (29, 38, 84))
        self.assertEqual(frame.getpixel((30, 60)), (142, 23, 47))
        for step, color in (("clear", (138, 7, 15)), ("half", (86, 35, 70))):
            changed = mixed_pixels(1, 120, partial=True, opacity=step, blended=True)
            self.assertEqual(changed.getpixel((30, 60)), color)
        raised = mixed_pixels(4, 120, partial=True, blended=True)
        self.assertEqual(raised.getpixel((30, 60)), (16, 64, 128))
        self.assertEqual(raised.getpixel((1279, 799)), (119, 64, 2))

    def test_opacity_changes_only_the_requested_layer(self):
        clear = mixed_pixels(1, 120, opacity="clear")
        half = mixed_pixels(1, 120, opacity="half")
        self.assertEqual(clear.getpixel((13, 41)), (68, 13, 41))
        self.assertEqual(half.getpixel((13, 41)), (16, 64, 128))
        self.assertEqual(half.getpixel((30, 60)), (76, 48, 96))
        self.assertEqual(clear.getpixel((30, 60)), (162, 15, 30))
        self.assertEqual(mixed_pixels(1, 120, opacity="reset"), mixed_pixels(1, 120))

    def test_shared_storage_is_visible_at_both_child_positions(self):
        image = mixed_pixels(2, 120, alias=True)
        self.assertEqual(image.getpixel((0, 40)), (16, 64, 128))
        self.assertEqual(image.getpixel((86, 98)), (16, 64, 128))
        self.assertEqual(image.getpixel((30, 60)), (16, 64, 128))
        self.assertNotEqual(image.getpixel((88, 99)), (16, 64, 128))

    def test_prime_crop_is_in_oriented_coordinates(self):
        normal = expected_pixels(1, view=(1280, 800))
        quarter = expected_pixels(4, view=(1280, 800))
        self.assertEqual(normal.getpixel((0, 0)), (68, 7, 11))
        self.assertEqual(quarter.getpixel((1279, 799)), (149, 93, 10))
        magnified = expected_pixels(3, view=(1280, 800))
        self.assertEqual(magnified.getpixel((0, 0)), (238, 16, 24))
        self.assertEqual(magnified.getpixel((1, 1)), (238, 20, 28))
        self.assertEqual(magnified, expected_pixels(3, view=(1281, 801)))
        reduced = expected_pixels(27, view=(1280, 800))
        self.assertEqual(reduced.getpixel((0, 0)), (214, 20, 28))
        self.assertEqual(reduced.getpixel((1, 1)), (214, 36, 44))

    def test_filtered_edits_keep_mapping_changes_separate_from_raw_uploads(self):
        from PIL import ImageChops
        for raster in [(1280, 800), (1281, 801)]:
            previous = None
            for step, image, upload, damage in filtered_edits(raster):
                self.assertEqual(image.size, (1280, 800))
                if step == 3:
                    # x=1 is outside the crop, yet contributes to column zero.
                    self.assertEqual(ImageChops.difference(previous, image).getbbox(), (0, 53, 1, 70))
                    self.assertEqual((upload, damage), (32, 42))
                if step in (1, 4, 5, 7, 9):
                    self.assertEqual(upload, 0)
                    self.assertNotEqual(image, previous)
                previous = image

    def test_only_bottom_right_prime_patch_changes(self):
        from PIL import ImageChops
        delta = ImageChops.difference(expected_pixels(2, True), expected_pixels(3, True))
        self.assertEqual(delta.getbbox(), (1243, 771, 1280, 800))
        self.assertEqual(mixed_pixels(3, 210, True).getpixel((1279, 799)), (238, 127, 3))
        row = {"damage_pixels": "1073", "repair_pixels": "1073"}
        self.assertTrue(check_partial(row, False))
        row["repair_pixels"] = "1024000"
        self.assertFalse(check_partial(row, False))
        for changed in (0, 1072, 1074, 1024000):
            row["damage_pixels"] = str(changed)
            with self.assertRaisesRegex(ValueError, "PRIME damage"):
                check_partial(row, False)

    def test_fractional_raster_preserves_rounding_overhang(self):
        self.assertEqual(geometry(120), ((1280, 800), (1280, 800)))
        self.assertEqual(geometry(150), ((1024, 640), (1280, 800)))
        self.assertEqual(geometry(180), ((854, 534), (1281, 801)))
        self.assertEqual(geometry(210), ((732, 458), (1281, 802)))
        self.assertEqual(geometry(240), ((640, 400), (1280, 800)))

    def test_fractional_edges_are_clipped_after_not_before_rotation(self):
        raster = (1281, 801)
        quarter = rotated_pixels(1, raster)
        self.assertEqual(quarter.size, (1280, 800))
        self.assertEqual(quarter.getpixel((0, 0)), (68, 0, 25))
        self.assertEqual(quarter.getpixel((1279, 799)), (68, 82, 1))
        self.assertEqual(rotated_pixels(2, raster).getpixel((0, 0)), (95, 85, 47))
        self.assertEqual(rotated_pixels(3, raster).getpixel((0, 0)), (122, 83, 0))

    def test_allows_stable_descriptor_count_with_short_lived_variation(self):
        self.assertEqual(check_descriptors([60, 61, 62] + [66, 68, 67] * 11), (66, 68))

    def test_flags_persistent_growth_after_warmup(self):
        counts = [50 + i // 3 for i in range(36)]
        with self.assertRaisesRegex(ValueError, "grew each cycle"):
            check_descriptors(counts)

    def test_cannot_pass_without_all_attachments(self):
        with self.assertRaisesRegex(ValueError, "36 descriptor counts"):
            check_descriptors([90] * 35)
