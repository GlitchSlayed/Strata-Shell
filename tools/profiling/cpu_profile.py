"""Thread registration and interval control for Linux gperftools CPU recordings."""
from contextlib import contextmanager
import os
from pathlib import Path
import signal
import subprocess
import time


def thread_preload(directory, library):
    shim = directory / "profile-threads.so"
    source = Path(__file__).resolve().parents[1] / "profile-threads.c"
    subprocess.run(["cc", "-shared", "-fPIC", "-O2", "-o", shim, source, "-ldl", "-pthread"], check=True)
    return f"{shim}:{library}"


class CpuIntervals:
    def __init__(self, output, private, library):
        self.prefix = output / "cpu.prof"
        self.preload = thread_preload(private, library)
        self.sequence = 0

    def environment(self, env):
        return dict(env, CPUPROFILE=str(self.prefix), CPUPROFILESIGNAL=str(signal.SIGUSR2.value),
                    CPUPROFILE_FREQUENCY="500", CPUPROFILE_PER_THREAD_TIMERS="1",
                    LD_PRELOAD=":".join(filter(None, (self.preload, env.get("LD_PRELOAD")))))

    @contextmanager
    def recording(self, shell):
        # Each signal-triggered start chooses the next numbered profile. Confirm
        # the shell's descriptor so another process cannot satisfy the boundary.
        path = self.prefix.with_suffix(f".prof.{self.sequence}")
        self.sequence += 1

        def wait_for_descriptor(opened):
            deadline = time.monotonic() + 10
            while shell.poll() is None and time.monotonic() < deadline:
                found = False
                for fd in Path(f"/proc/{shell.pid}/fd").iterdir():
                    try:
                        if os.readlink(fd) == str(path):
                            found = True
                            break
                    except FileNotFoundError:
                        continue
                if found == opened:
                    return
                time.sleep(.002)
            raise RuntimeError(f"Could not confirm CPU profile {'start' if opened else 'stop'} for {path.name}")

        shell.send_signal(signal.SIGUSR2)
        wait_for_descriptor(True)
        try:
            yield path.name
        finally:
            if shell.poll() is None:
                shell.send_signal(signal.SIGUSR2)
                wait_for_descriptor(False)
