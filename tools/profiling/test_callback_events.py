from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from callback_events import CallbackEvents, CallbackStats


class CallbackEventTests(unittest.TestCase):
    def parse(self, body):
        with TemporaryDirectory() as name:
            path = Path(name) / "events.csv"
            path.write_text("frame,event,monotonic_us,server_ms\n" + body)
            return CallbackEvents(path)

    def test_warmup_shared_release_and_pending_tail(self):
        events = self.parse("0,queued,1,\n0,done,2,55\n1,queued,3,\n2,queued,4,\n"
                            "1,done,10003,65\n2,done,10005,65\n3,queued,10006,\n3,do")
        self.assertEqual(list(events.pending()), [3])
        with self.assertRaisesRegex(ValueError, "incomplete"):
            events.completed(0, 3)
        stats = CallbackStats()
        stats.add(events, events.completed(0, 2), 100000)
        self.assertEqual(stats.result(), dict(measured_callbacks=2, peak_pending=2,
                         median_queue_to_done_ms=10.0005, p95_queue_to_done_ms=10.001,
                         max_queue_to_done_ms=10.001, callbacks_with_known_rate=2,
                         callbacks_over_one_period=1, consecutive_equal_server_timestamps=1))

    def test_invalid_event_order_is_detected(self):
        for body in ("0,done,0,1\n", "1,queued,2,\n", "0,queued,2,\n0,done,1,99\n",
                     "0,queued,1,\n1,queued,2,\n1,done,3,11\n"):
            with self.subTest(body=body), self.assertRaises(ValueError):
                self.parse(body)

    def test_unknown_rate_and_server_clock_wrap(self):
        events = self.parse("0,queued,2,\n0,done,3,4294967295\n1,queued,4,\n1,done,5,0\n")
        stats = CallbackStats()
        stats.add(events, events.completed(-1, 1), None)
        self.assertEqual(stats.result()["callbacks_with_known_rate"], 0)
        self.assertEqual(stats.result()["consecutive_equal_server_timestamps"], 0)
