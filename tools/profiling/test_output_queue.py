import importlib
import unittest

queue = importlib.import_module("report-output-queue")


class OutputQueueTests(unittest.TestCase):
    def test_mixed_outputs_and_recovery_follow_the_submitted_mode(self):
        def sample(name, rate, work, wait, capacity, enabled=1):
            return dict(output=name, width=800, height=600, refresh_mhz=rate, work_ns=work,
                        flip_wait_ns=wait, completed_us=1000, pending=0, dynamic=enabled, capacity=capacity)

        rows = [sample("fast", 100000, 10000000, 0, 2), sample("slow", 50000, 4000000, 20000000, 1),
                sample("fast", 100000, 0, 0, 1, 0), sample("slow", 50000, 4000000, 36000000, 2),
                sample("fast", 50000, 5000000, 0, 1)]
        report = queue.summarize(rows)
        self.assertNotIn("completion_clocks", report["fast"])
        traced = [dict(row, callback_clock=clock) for row, clock in zip(rows,
                  ["page_flip", "timer", "timer", "timer", "page_flip"])]
        self.assertEqual(queue.summarize(traced)["fast"]["completion_clocks"], {"page_flip": 2, "timer": 1})
        traced[0]["callback_clock"] = "unknown"
        with self.assertRaisesRegex(ValueError, "callback clock"):
            queue.summarize(traced)
        self.assertEqual(report["fast"]["work_over_budget"], 1)
        self.assertEqual(report["slow"]["additional_expansions_counting_all_wait"], 1)
        self.assertEqual(report["slow"]["over_budget_after_excess_wait"], 1)
        self.assertEqual(report["slow"]["within_budget_after_discounting_wait"], 1)
        rows[1]["capacity"] = 2
        with self.assertRaisesRegex(ValueError, "expected capacity 1"):
            queue.summarize(rows)

    def test_crtc_clocks_span_idle_refreshes_and_sequence_wrap(self):
        rows = [dict(crtc="8", sequence=2**32-1, event_us=1000, mirror_events="7:10:2000"),
                dict(crtc="8", sequence=1, event_us=21000, mirror_events="7:11:22000")]
        rows[0]["transfer"] = "direct"
        rows[1]["transfer"] = "overlay"
        result = queue.scanout_cadence(rows)
        self.assertEqual(result["presentation_routes"], {"direct": 1, "overlay": 1})
        self.assertEqual(result["controllers"]["8"]["vblanks_without_flip"], 1)
        self.assertEqual(result["controllers"]["7"]["vblanks_without_flip"], 0)
        self.assertEqual(result["controllers"]["8"]["confirmed_flip_hz"], 50.)
        self.assertEqual(result["controllers"]["7"]["longest_flip_interval_us"], 20000)
        self.assertEqual(result["controllers"]["8"]["estimated_hz"], 100.)
        self.assertEqual(result["controllers"]["7"]["estimated_hz"], 50.)
        self.assertEqual(result["p95_group_skew_us"], 1000)
        rows[1]["mirror_events"] = ""
        with self.assertRaisesRegex(ValueError, "incomplete"):
            queue.scanout_cadence(rows)

    def test_empty_and_first_flip_provide_no_rate_estimate(self):
        self.assertIsNone(queue.scanout_cadence([])["p95_group_skew_us"])
        report = queue.scanout_cadence([dict(crtc=3, sequence=99, event_us=109)])
        self.assertEqual(report["presentation_routes"], {})
        head = report["controllers"]["3"]
        self.assertEqual(head["intervals"], 0)
        self.assertIsNone(head["estimated_hz"])
        self.assertIsNone(head["confirmed_flip_hz"])
        self.assertIsNone(head["longest_flip_interval_us"])

    def test_partial_probe_overlap_stops_at_last_kernel_event(self):
        rows = [dict(crtc=2, sequence=3, event_us=1000, mirror_events="4:6:1350",
                     precollected_crtcs=1, lookahead_start_us=1100, lookahead_us=600),
                dict(crtc=2, sequence=4, event_us=2000, mirror_events="4:7:2100",
                     precollected_crtcs=2, lookahead_start_us=0, lookahead_us=0)]
        self.assertEqual(queue.scanout_cadence(rows)["precollected"],
                         dict(partial=1, complete=1, partial_with_overlap=1, partial_overlap_us=250))
        rows[0]["precollected_crtcs"] = 3
        with self.assertRaisesRegex(ValueError, "precollected"):
            queue.scanout_cadence(rows)
