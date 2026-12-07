import importlib
import os
import select
from pathlib import Path
import tempfile
import unittest

hold_switcher = importlib.import_module("profile-client-cadence").hold_switcher


class SwitcherFixtureTests(unittest.TestCase):
    def test_releases_modifier_if_sampling_fails_and_isolates_cover_events(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fifo = root / "keyboard"
            os.mkfifo(fifo)
            client = root / "cover"
            client.write_text("#!/bin/sh\n"
                              '[ "$1" = --callback-only ] || exit 1\n'
                              '[ -z "${STRATA_PROFILE_CLIENT_EVENTS+x}" ] || exit 2\n'
                              'echo "paint 0"\nread signal\n')
            client.chmod(0o700)
            env = dict(os.environ, STRATA_PROFILE_CLIENT_EVENTS="measured-client.csv")
            with fifo.open("r+b", buffering=0) as reader, (root / "errors").open("w") as errors:
                with self.assertRaisesRegex(RuntimeError, "sample interrupted"):
                    with hold_switcher(client, fifo, env, errors):
                        self.assertTrue(select.select([reader], [], [], 2)[0])
                        self.assertEqual(reader.read(6), bytes([56, 1, 66, 1, 66, 0]))
                        raise RuntimeError("sample interrupted")
                self.assertTrue(select.select([reader], [], [], 2)[0])
                self.assertEqual(reader.read(2), bytes([56, 0]))

    def test_rejects_regular_file_before_launching_or_writing(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "file"
            path.write_bytes(b"keep")
            with self.assertRaisesRegex(ValueError, "FIFO"):
                with hold_switcher("/missing", path, os.environ, None):
                    self.fail("unexpected active switcher")
            self.assertEqual(path.read_bytes(), b"keep")
