"""Regression coverage for workers created before a signalled capture starts."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from cpu_profile import thread_preload


@unittest.skipUnless(sys.platform == "linux" and shutil.which("cc"), "requires Linux and a C compiler")
class ThreadRegistrationTests(unittest.TestCase):
    def test_active_and_armed_profilers_register_new_workers(self):
        with tempfile.TemporaryDirectory() as folder:
            directory = Path(folder)
            library = directory / "probe.so"
            # The probe reports thread-local registration from inside the worker.
            subprocess.run(["cc", "-shared", "-fPIC", "-x", "c", "-", "-o", library], input="""
                #include <stdlib.h>
                static _Thread_local int registered;
                int ProfilingIsEnabledForAllThreads(void) { return getenv("PROBE_ACTIVE") != NULL; }
                void ProfilerRegisterThread(void) { ++registered; }
                int probe_registrations(void) { return registered; }
            """, text=True, check=True)
            preload = thread_preload(directory, library)
            child = """
import ctypes, signal, threading
probe = ctypes.CDLL(None)
signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGPROF})
def run():
    blocked = signal.pthread_sigmask(signal.SIG_BLOCK, set())
    print(probe.probe_registrations(), int(signal.SIGPROF in blocked))
thread = threading.Thread(target=run)
thread.start()
thread.join()
"""
            env = os.environ.copy()
            for key in ["CPUPROFILE", "CPUPROFILESIGNAL", "PROBE_ACTIVE"]:
                env.pop(key, None)
            env["LD_PRELOAD"] = preload
            for flags, expected in [({}, "0 1"), ({"CPUPROFILE": "capture"}, "0 1"),
                                    ({"PROBE_ACTIVE": "1"}, "1 0"),
                                    ({"CPUPROFILE": "capture", "CPUPROFILESIGNAL": "12"}, "1 0")]:
                with self.subTest(flags=flags):
                    result = subprocess.check_output([sys.executable, "-B", "-c", child],
                                                     env=dict(env, **flags), text=True)
                    self.assertEqual(result.strip(), expected)
