import importlib.util
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("report", Path(__file__).with_name("report-client-snapshots.py"))
report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(report)


class SnapshotReportTests(unittest.TestCase):
    def test_counts_the_actual_route_and_buffer_size(self):
        prefix = "\x1b[35mTRACE\x1b[0m client_snapshot: prepare client texture "
        events = ['route="current" cached=true', 'route="current" cached=false',
                  'route="retained" surface_alive=true', 'route="retained" surface_alive=false']
        summary = report.summarize(["unrelated line"] + [prefix + event + " width=80 height=40" for event in events])
        expected = dict(cached=1, current_import=1, superseded=1, destroyed=1)
        self.assertEqual(summary, dict(preparations=4, routes=expected, by_buffer_size={"80x40": expected}))

    def test_incomplete_snapshot_event_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "line 2"):
            report.summarize(["client startup", "client_snapshot: prepare client texture width=10 height=20 route=retained"])


if __name__ == "__main__":
    unittest.main()
