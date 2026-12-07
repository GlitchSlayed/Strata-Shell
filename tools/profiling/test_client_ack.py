import json
from pathlib import Path
import os
import selectors
import subprocess
import tempfile
import unittest

from client_ack import read_paint, record_failure


class ClientAckTests(unittest.TestCase):
    def test_deadline_applies_to_partial_lines_and_reports_peer_exit(self):
        read, write = os.pipe()
        with os.fdopen(read, "rb", buffering=0) as reader, selectors.DefaultSelector() as selector:
            selector.register(reader, selectors.EVENT_READ)
            with os.fdopen(write, "wb", buffering=0) as writer:
                writer.write(b"paint 2 800 600\n")
                self.assertEqual(read_paint(reader, selector, 1), b"paint 2 800 600\n")
                writer.write(b"paint 3")
                with self.assertRaisesRegex(TimeoutError, "7 bytes received"):
                    read_paint(reader, selector, .02)
            with self.assertRaisesRegex(RuntimeError, "closed"):
                read_paint(reader, selector, 1)

    def test_failure_snapshot_can_be_taken_before_terminating_a_blocked_client(self):
        with tempfile.TemporaryDirectory() as temp, subprocess.Popen(["sleep", "30"]) as child:
            try:
                root = Path(temp)
                events = root / "events.csv"
                events.write_text("frame,event,monotonic_us,server_ms\n0,queued,10,\n0,done,20,1\n1,queued,30,\n1,do")
                target = root / "failure.json"
                record_failure(target, TimeoutError("no receipt"), {"client": child}, {"client": events})
                failure = json.loads(target.read_text())
                self.assertIsNone(failure["processes"]["client"]["returncode"])
                threads = failure["processes"]["client"]["threads"]
                self.assertEqual(threads[0]["tid"], child.pid)
                self.assertIn("state", threads[0])
                self.assertEqual(failure["traces"]["client"]["queued"], 2)
                self.assertEqual(failure["traces"]["client"]["delivered"], 1)
                self.assertEqual(failure["traces"]["client"]["last"]["frame"], "1")
            finally:
                child.terminate()
