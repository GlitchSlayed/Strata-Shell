import unittest

from verify_fullscreen_churn import check_descriptors, expected_pixels, geometry, rotated_pixels


class FullscreenChurn(unittest.TestCase):
    def test_spatial_oracle_distinguishes_the_final_physical_row_and_column(self):
        image = expected_pixels(1)
        self.assertEqual(image.getpixel((1279, 799)), (68, 84, 46))
        self.assertNotEqual(image.getpixel((1278, 799)), image.getpixel((1279, 799)))
        self.assertNotEqual(image.getpixel((1279, 798)), image.getpixel((1279, 799)))
        self.assertEqual(expected_pixels(3).getcolors(), [(1280 * 800, (238, 127, 3))])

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
