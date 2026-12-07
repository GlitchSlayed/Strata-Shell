"""Take acknowledged gperftools heap checkpoints in a running Strata recording."""
import re
import socket
import subprocess
from typing import NamedTuple


class HeapCheckpoints:
    def __init__(self, cleanup, output, private, library):
        self.cleanup = cleanup
        self.library = library
        self.directory = output / "heap"
        self.directory.mkdir()
        # Unix-domain socket paths have a platform length limit. Keep the control
        # name short even when the recording lives in a deeply nested directory.
        self.control = private / "heap"
        self.control.symlink_to(self.directory, target_is_directory=True)
        self.listener = cleanup.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
        path = self.control / "control.sock"
        self.listener.bind(str(path))
        cleanup.callback(path.unlink, missing_ok=True)
        self.listener.listen(1)
        self.listener.settimeout(15)
        self.sequence = 0

    def launch(self, command, env):
        command.extend(["--profile-directory", str(self.control), "--profile-mode", "heap"])
        shell_env = dict(env, LD_PRELOAD=":".join(filter(None, (self.library, env.get("LD_PRELOAD")))),
                    HEAP_PROFILE_INUSE_INTERVAL="0", HEAP_PROFILE_ALLOCATION_INTERVAL="0",
                    HEAP_PROFILE_DEALLOCATION_INTERVAL="0", HEAP_PROFILE_TIME_INTERVAL="0")
        shell_env.pop("HEAPPROFILE", None)
        return shell_env

    def connect(self):
        peer, _ = self.listener.accept()
        self.cleanup.enter_context(peer)
        peer.settimeout(30)
        self.channel = self.cleanup.enter_context(peer.makefile("rwb", buffering=0))
        if self.channel.readline() != b"ready\n":
            raise RuntimeError("Heap recorder did not report readiness")

    def capture(self):
        self.sequence += 1
        self.channel.write(f"sample-{self.sequence}\n".encode())
        if self.channel.readline() != b"ok\n":
            raise RuntimeError("Heap recorder did not acknowledge the checkpoint")
        path = self.directory / f"heap.{self.sequence:04d}.heap"
        if not path.is_file():
            raise RuntimeError(f"Heap checkpoint missing after acknowledgement: {path}")
        return str(path.relative_to(self.directory.parent))

    def stop(self):
        self.channel.write(b"stop\n")
        if self.channel.readline() != b"stopped\n":
            raise RuntimeError("Heap recorder did not confirm shutdown")


class HeapTotals(NamedTuple):
    live_objects: int
    live_bytes: int
    allocated_objects: int
    allocated_bytes: int


def read_heap_totals(path):
    """Read the gperftools totals, including checkpoints archived with zstd."""
    if path.is_file():
        with path.open("rb") as stream:
            header = stream.readline(512)
    else:
        archived = path.with_suffix(path.suffix + ".zst")
        if not archived.is_file():
            raise FileNotFoundError(f"Missing heap checkpoint {path}")
        with subprocess.Popen(["zstd", "-dqc", "--", archived], stdout=subprocess.PIPE) as decoder:
            with decoder.stdout as stream:
                header = stream.readline(512)
                # Consume the stream so zstd verifies the archived checkpoint.
                while stream.read(1024 * 1024):
                    pass
            if decoder.wait():
                raise ValueError(f"Could not decode heap checkpoint {archived}")
    match = re.fullmatch(rb"heap profile:\s*(\d+):\s*(\d+)\s*\[\s*(\d+):\s*(\d+)\s*\] @ heapprofile\s*", header)
    if match is None:
        raise ValueError(f"Invalid gperftools heap header in {path}")
    return HeapTotals(*map(int, match.groups()))
