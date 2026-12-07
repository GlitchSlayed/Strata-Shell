from contextlib import ExitStack
from pathlib import Path
import socket
import tempfile
import unittest

from heap_checkpoints import HeapCheckpoints


class HeapCheckpointTests(unittest.TestCase):
    def setUp(self):
        self.resources = ExitStack()
        self.addCleanup(self.resources.close)
        self.root = Path(self.resources.enter_context(tempfile.TemporaryDirectory()))
        private = self.root / "private"
        private.mkdir()
        self.recorder = HeapCheckpoints(self.resources, self.root, private, "/lib/libtcmalloc.so")

    def test_checkpoint_and_shutdown_match_the_shell_protocol(self):
        command = ["strata-shell"]
        original = {"LD_PRELOAD": "clock.so", "HEAPPROFILE": "other-session"}
        env = self.recorder.launch(command, original)
        self.assertEqual(command[1:], ["--profile-directory", str(self.root / "private/heap"), "--profile-mode", "heap"])
        self.assertEqual(env["LD_PRELOAD"], "/lib/libtcmalloc.so:clock.so")
        self.assertNotIn("HEAPPROFILE", env)
        self.assertEqual(original["LD_PRELOAD"], "clock.so")
        peer = self.resources.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
        peer.connect(str(self.recorder.control / "control.sock"))
        peer.sendall(b"ready\nok\nstopped\n")
        self.recorder.connect()
        (self.root / "heap/heap.0001.heap").write_text("heap profile:\n")
        self.assertEqual(self.recorder.capture(), "heap/heap.0001.heap")
        self.recorder.stop()
        with peer.makefile("rb") as commands:
            self.assertEqual(commands.readline(), b"sample-1\n")
            self.assertEqual(commands.readline(), b"stop\n")

    def test_existing_recording_is_preserved(self):
        with self.assertRaises(FileExistsError):
            HeapCheckpoints(self.resources, self.root, self.root / "private", "libtcmalloc.so")

    def test_missing_dump_after_acknowledgement(self):
        peer = self.resources.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
        peer.connect(str(self.recorder.control / "control.sock"))
        peer.sendall(b"ready\nok\n")
        self.recorder.connect()
        with self.assertRaisesRegex(RuntimeError, "missing after acknowledgement"):
            self.recorder.capture()
