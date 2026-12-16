import unittest

from verify_fullscreen_churn import check_descriptors


class FullscreenChurn(unittest.TestCase):
    def test_allows_stable_descriptor_count_with_short_lived_variation(self):
        self.assertEqual(check_descriptors([60, 61, 62] + [66, 68, 67] * 11), (66, 68))

    def test_flags_persistent_growth_after_warmup(self):
        counts = [50 + i // 3 for i in range(36)]
        with self.assertRaisesRegex(ValueError, "grew each cycle"):
            check_descriptors(counts)

    def test_cannot_pass_without_all_attachments(self):
        with self.assertRaisesRegex(ValueError, "36 descriptor counts"):
            check_descriptors([90] * 35)
