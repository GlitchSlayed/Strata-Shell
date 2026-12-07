"""Bound profiling-client acknowledgements and preserve Linux thread state on failure."""
import csv
import json
import os
from pathlib import Path
import time


def read_paint(stream, selector, timeout):
    """One outstanding request yields one short, newline-terminated paint receipt."""
    deadline = time.monotonic() + timeout
    line = bytearray()
    while not line.endswith(b"\n"):
        left = deadline - time.monotonic()
        if left <= 0 or not selector.select(timeout=left):
            raise TimeoutError(f"Timed out waiting for a paint acknowledgement ({len(line)} bytes received)")
        block = os.read(stream.fileno(), 256)
        if not block:
            raise RuntimeError("Client closed its paint stream")
        line.extend(block)
        if len(line) > 256 or b"\n" in line[:-1]:
            raise RuntimeError("Malformed paint acknowledgement")
    fields = line.split()
    if len(fields) < 2 or fields[0] != b"paint" or not fields[1].isdigit():
        raise RuntimeError(f"Unexpected paint acknowledgement: {line!r}")
    return bytes(line)


def thread_state(process):
    result = dict(pid=process.pid, returncode=process.poll(), threads=[])
    if result["returncode"] is not None:
        return result
    for task in sorted(Path(f"/proc/{process.pid}/task").glob("[0-9]*")):
        try:
            fields = (task / "stat").read_text().rsplit(")", 1)[1].split()
            item = dict(tid=int(task.name), name=(task / "comm").read_text().strip(), state=fields[0],
                        user_ticks=int(fields[11]), system_ticks=int(fields[12]))
            for file in ("schedstat", "wchan"):
                try:
                    value = (task / file).read_text().strip()
                except OSError:
                    continue
                if file == "schedstat":
                    counts = value.split()
                    if len(counts) >= 3:
                        item.update(cpu_ns=int(counts[0]), runnable_ns=int(counts[1]), slices=int(counts[2]))
                else:
                    item["wchan"] = value
            result["threads"].append(item)
        except (FileNotFoundError, ProcessLookupError):
            continue
    return result


def record_failure(path, error, processes, traces):
    record = dict(monotonic_ns=time.monotonic_ns(), reason=str(error),
                  processes={name: thread_state(p) for name, p in processes.items() if p is not None},
                  traces={})
    for name, trace in traces.items():
        if trace and trace.is_file():
            queued = done = 0
            last = None
            with trace.open() as stream:
                for last in csv.DictReader(line for line in stream if line.endswith("\n")):
                    queued += last.get("event") == "queued"
                    done += last.get("event") == "done"
            record["traces"][name] = dict(last=last)
            if name == "client":
                record["traces"][name].update(queued=queued, delivered=done)
    with path.open("x") as dest:
        json.dump(record, dest, indent=2)
        dest.write("\n")
