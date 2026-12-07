#!/usr/bin/env python3
"""Measure periodic Wayland dispatch wakeups across connector changes on the two-head VKMS guest."""
import argparse
from contextlib import ExitStack
import csv
import importlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import time

from eventfd_trace import completed_polls, eventfd_writes

fixture = importlib.import_module("vkms-mode-disconnect")
A, B = "Virtual-2", "Virtual-1"


def samples(task):
    def snapshot():
        status = (task / "status").read_text()
        io = (task / "io").read_text()
        return (time.monotonic_ns(), int((task / "schedstat").read_text().split()[0]),
                int(re.search(r"^syscw:\s+(\d+)", io, re.M)[1]),
                int(re.search(r"^voluntary_ctxt_switches:\s+(\d+)", status, re.M)[1]))
    result = []
    for _ in range(3):
        before = snapshot()
        time.sleep(1.0)
        after = snapshot()
        result.append(dict(zip(("elapsed_ns", "cpu_ns", "writes", "voluntary_switches"),
                               [b - a for a, b in zip(before, after)], strict=True)))
    return result


def trace_pings(shell, task, dest, trace_waits):
    path = dest.with_suffix(".strace")
    with dest.with_suffix(".log").open("w") as log:
        calls = "write,epoll_wait,epoll_pwait,epoll_pwait2" if trace_waits else "write"
        tracer = subprocess.Popen(["/bin/strace", "-qq", "-ttt", "-yy", "-s", "1", "-e", "trace=" + calls,
                                   "-o", str(path), "-p", str(shell.pid)], stderr=log)
        try:
            fixture.wait(lambda: re.search(rf"^TracerPid:\s+{tracer.pid}$", (task / "status").read_text(), re.M),
                         "attach to dispatch", 10)
            start = time.time_ns()
            time.sleep(2.5)
            end = time.time_ns()
        finally:
            tracer.send_signal(signal.SIGINT)
            tracer.wait(timeout=10)
    rows = path.read_text().splitlines()
    result = {"start_ns": start, "end_ns": end, "eventfd_writes": eventfd_writes(rows, start, end)}
    if trace_waits:
        result["completed_epoll"] = completed_polls(rows, start, end)
    return result


def run(label, trace_waits=False, shutdown_signal=signal.SIGTERM):
    dest = fixture.RESULTS / label
    dest.mkdir(parents=True)
    with ExitStack() as stack:
        stack.enter_context(fixture.initial_mode(A, 800, 600, 60))
        stack.enter_context(fixture.initial_mode(B, 800, 600, 56))
        (dest / "before").write_text(fixture.STATE.read_text())
        trace = dest / "frames.csv"
        log = stack.enter_context((dest / "shell.log").open("w"))
        shell = subprocess.Popen(["/bin/reference-shell" if label == "reference" else "/bin/strata-shell",
                                  "--kms", fixture.CARD, A, "--extend", B, "--allow-software-rendering",
                                  "--shared-session-bus"], env=dict(os.environ, STRATA_PROFILE_FRAMES=str(trace)),
                                 stdout=log, stderr=log)
        reports = {}
        task = Path(f"/proc/{shell.pid}/task/{shell.pid}")
        try:
            display = fixture.wait(lambda: re.search(r"^Strata Wayland socket: (.+)$",
                                   (dest / "shell.log").read_text(), re.M), "Wayland socket", 120)[1]
            runtime = Path(os.environ["XDG_RUNTIME_DIR"])
            def rows(index):
                path = trace if index == 0 else dest / "frames.csv.1"
                if not path.exists():
                    return []
                with path.open() as file:
                    return list(csv.DictReader(line for line in file if line.endswith("\n")))
            def cable(name, online):
                index = int(name == B)
                link = "/sys/kernel/config/vkms/dual/connectors/" + ("d0" if index else "d1") + "/status"
                prev = len(rows(index))
                Path(link).write_text("1" if online else "2")
                status = runtime / (display + ".strata-display.json" + (".1" if index else ""))
                fixture.wait(lambda: json.loads(status.read_text()).get("disconnected", []) ==
                             ([] if online else [name]), "connector status")
                fixture.wait(lambda: any((r["view"] != "offline") == online and r["submitted"] == "1"
                                         for r in rows(index)[prev:]), f"{name} presentation", 100)
            def measure(stage):
                time.sleep(.6)
                reports[stage] = {"untraced": samples(task), "trace": trace_pings(shell, task, dest / stage, trace_waits)}
                if trace_waits:
                    rollup = (task / "smaps_rollup").read_text()
                    reports[stage]["pss_kib"] = int(re.search(r"^Pss:\s+(\d+)", rollup, re.M)[1])
                (dest / "report.json").write_text(json.dumps(reports, indent=2))
                print(label, stage, reports[stage]["trace"]["eventfd_writes"], flush=True)
            for index in (0, 1):
                fixture.wait(lambda: any(r["submitted"] == "1" for r in rows(index)), "initial desktop", 100)
            measure("both")
            cable(B, False)
            measure("primary")
            cable(A, False)
            measure("blackout")
            cable(B, True)
            measure("secondary")
            cable(A, True)
            measure("restored")
            cable(A, False)
            cable(B, False)
            # Send the selected termination signal with every output parked.
            start = time.monotonic_ns()
            shell.send_signal(shutdown_signal)
            assert shell.wait(timeout=60) == 0
            reports["shutdown_signal"] = signal.Signals(shutdown_signal).name
            reports["shutdown_ns"] = time.monotonic_ns() - start
            (dest / "shutdown-state").write_text(fixture.STATE.read_text())
            (dest / "report.json").write_text(json.dumps(reports, indent=2))
        finally:
            if shell.poll() is None:
                shell.terminate()
                shell.wait(timeout=60)
            for link in ("d0", "d1"):
                Path(f"/sys/kernel/config/vkms/dual/connectors/{link}/status").write_text("1")
        (dest / "restored-state").write_text(fixture.STATE.read_text())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--dispatch-waits", action="store_true", help="Also trace the dispatch epoll waits")
    parser.add_argument("--interrupt", action="store_true", help="Use SIGINT for the parked shutdown")
    args = parser.parse_args()
    shutdown = signal.SIGINT if args.interrupt else signal.SIGTERM
    if args.reference:
        run("reference", args.dispatch_waits, shutdown)
    run("revised", args.dispatch_waits, shutdown)
