import unittest

from verify_fullscreen_churn import check_descriptors, geometry


class FullscreenChurn(unittest.TestCase):
    def test_fractional_raster_preserves_rounding_overhang(self):
        self.assertEqual(geometry(120), ((1280, 800), (1280, 800)))
        self.assertEqual(geometry(150), ((1024, 640), (1280, 800)))
        self.assertEqual(geometry(180), ((854, 534), (1281, 801)))
        self.assertEqual(geometry(210), ((732, 458), (1281, 802)))
        self.assertEqual(geometry(240), ((640, 400), (1280, 800)))

    def test_allows_stable_descriptor_count_with_short_lived_variation(self):
        self.assertEqual(check_descriptors([60, 61, 62] + [66, 68, 67] * 11), (66, 68))

    def test_flags_persistent_growth_after_warmup(self):
        counts = [50 + i // 3 for i in range(36)]
        with self.assertRaisesRegex(ValueError, "grew each cycle"):
            check_descriptors(counts)

    def test_cannot_pass_without_all_attachments(self):
        with self.assertRaisesRegex(ValueError, "36 descriptor counts"):
            check_descriptors([90] * 35)
