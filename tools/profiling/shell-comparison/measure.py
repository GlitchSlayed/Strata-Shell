#!/usr/bin/env python3
"""Compare Linux shell processes with the same SHM client on virtual outputs."""
import argparse
import contextlib
import csv
import ctypes
import gzip
import json
import math
import os
from pathlib import Path
import re
import select
import signal
import subprocess as sp
import time

CASES = {"sparse": [], "scroll": ["--scroll"], "full": ["--repaint-all"],
         "callback": ["--callback-only"]}
SIZE = (1280, 720)
WARM = 12


def cpu_clock(pid):
    clock = ctypes.c_int()
    error = ctypes.CDLL(None).clock_getcpuclockid(pid, ctypes.byref(clock))
    if error:
        raise OSError(error, os.strerror(error))
    return clock.value


def pss(pid):
    lines = Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines()
    return int(next(line.split()[1] for line in lines if line.startswith("Pss:"))) / 1024


def wait_for(test, proc, description):
    until = time.monotonic() + 25
    while time.monotonic() < until and proc.poll() is None:
        value = test()
        if value:
            return value
        time.sleep(.025)
    raise RuntimeError(f"Could not verify {description}. Check the trial log.")


@contextlib.contextmanager
def process(cmd, env, log, **kwargs):
    child = sp.Popen(cmd, env=env, stderr=log, start_new_session=True, **kwargs)
    try:
        yield child
    finally:
        try:
            os.killpg(child.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            child.wait(timeout=2)
        except sp.TimeoutExpired:
            os.killpg(child.pid, signal.SIGKILL)
            child.wait()


def ack(client, number, size):
    if not select.select([client.stdout], [], [], 5)[0]:
        raise RuntimeError(f"No client frame callback for frame {number}")
    reply = client.stdout.readline().decode().split()
    if reply != ["paint", str(number), *map(str, size)]:
        raise RuntimeError(f"Unexpected client geometry or frame number: {reply}")


def intervals(path, count):
    queued, done = {}, {}
    with path.open() as stream:
        for row in csv.DictReader(stream):
            bucket = queued if row["event"] == "queued" else done
            frame = int(row["frame"])
            if frame in bucket:
                raise ValueError(f"Duplicate {row['event']} for {frame}")
            bucket[frame] = int(row["monotonic_us"])
    assert set(queued) == set(done) == set(range(WARM + count + 1))
    values = [done[i] - queued[i] for i in range(WARM + 1, WARM + count + 1)]
    assert min(values) >= 0
    return values


def overview(env, value):
    return sp.run(["gdbus", "call", "--session", "--dest", "org.gnome.Shell",
                   "--object-path", "/org/gnome/Shell", "--method",
                   "org.freedesktop.DBus.Properties." + ("Get" if value is None else "Set"),
                   "org.gnome.Shell", "OverviewActive", *([] if value is None else [value])],
                  env=env, capture_output=True, timeout=3)


def trial(args, shell, pair, folder, cache, show_overview=False):
    folder.mkdir()
    run = folder / "runtime"
    run.mkdir(mode=0o700)
    home = folder / "home"
    home.mkdir()
    bus = "unix:path=" + str(run / "bus")
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               XDG_STATE_HOME=str(home / "state"), XDG_DATA_HOME=str(home / "data"),
               XDG_CACHE_HOME=str(cache), XDG_RUNTIME_DIR=str(run), DBUS_SESSION_BUS_ADDRESS=bus,
               LIBGL_ALWAYS_SOFTWARE="1", GALLIUM_DRIVER="llvmpipe", LP_NUM_THREADS="3",
               GSETTINGS_BACKEND="keyfile", GDK_BACKEND="wayland")
    for key in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
        env.pop(key, None)
    cfg = home / "config/strata-shell"
    cfg.mkdir(parents=True)
    (cfg / "settings.json").write_text(json.dumps(dict(output_scale=1, nested_resolution=SIZE)))
    logfile = folder / "session.log"
    rows, frames = [], []
    with logfile.open("wb", buffering=0) as log, contextlib.ExitStack() as stack:
        def start(cmd, **kw):
            return stack.enter_context(process(cmd, env, log, stdout=log, **kw))

        daemon = start(["dbus-daemon", "--session", "--nofork", "--address=" + bus])
        wait_for(lambda: (run / "bus").is_socket(), daemon, "session bus")
        sp.run(["gsettings", "set", "org.gnome.shell", "welcome-dialog-last-shown-version", "51.0"],
               env=env, check=True, stderr=log)
        host = None
        if shell == "Strata":
            host = start(["weston", "--backend=headless", "--renderer=pixman", "--shell=kiosk-shell.so",
                          "--width=1280", "--height=720", "--refresh-rate=60000",
                          "--socket=parent", "--no-config", "--idle-time=0"])
            wait_for(lambda: (run / "parent").is_socket(), host, "Weston host")
            env["WAYLAND_DISPLAY"] = "parent"
            compositor = start([args.strata, "--fullscreen", "--allow-software-rendering",
                                "--shared-session-bus", *(["--overview"] if show_overview else [])])
            name = wait_for(lambda: re.search(r"Strata Wayland socket: (\S+)", logfile.read_text(errors="replace")),
                            compositor, "Strata client socket").group(1)
        else:
            name = "gnome"
            compositor = start(["gnome-shell", "--headless", "--virtual-monitor", "1280x720@60",
                                "--wayland-display", name, "--no-x11"])
            wait_for(lambda: (run / name).is_socket(), compositor, "GNOME client socket")
            desired = "<true>" if show_overview else "<false>"
            wait_for(lambda: "GNOME Shell started at" in logfile.read_text(errors="replace"),
                     compositor, "GNOME Shell startup")
        env["WAYLAND_DISPLAY"] = name
        info = sp.check_output(["wayland-info"], env=env, stderr=log, text=True, timeout=8)
        (folder / "output.txt").write_text(info)
        if not re.search(r"width: 1280 px, height: 720 px, refresh: 60\.000 Hz,\s+flags: current", info):
            raise RuntimeError("Missing current 1280x720 @ 60 Hz mode")
        time.sleep(args.settle)
        if shell == "GNOME":
            if desired.encode() not in overview(env, None).stdout:
                if overview(env, desired).returncode:
                    raise RuntimeError("Could not change GNOME overview state")
            wait_for(lambda: desired.encode() in overview(env, None).stdout, compositor, "GNOME overview state")
            if "GNOME Shell-CRITICAL" in logfile.read_text(errors="replace"):
                raise RuntimeError("GNOME Shell reported a critical startup error")
        time.sleep(1)
        if "libgallium" not in Path(f"/proc/{compositor.pid}/maps").read_text():
            raise RuntimeError("Mesa driver missing")
        clocks = [cpu_clock(p.pid) for p in [compositor, host] if p]

        def counters():
            return [time.clock_gettime_ns(clock) for clock in clocks]

        def sample(case, work, commits=0):
            before = counters()
            start_ns = time.monotonic_ns()
            work()
            duration = (time.monotonic_ns() - start_ns) / 1e9
            cpu = [(y-x)/1e9 for x,y in zip(before, counters())]
            mem = pss(compositor.pid)
            rows.append(dict(pair=pair, shell=shell, case=case, seconds=duration, commits=commits,
                             shell_cpu_s=cpu[0], host_cpu_s=sum(cpu[1:]), shell_pss_mib=mem,
                             host_pss_mib=pss(host.pid) if host else 0))

        if show_overview:
            sample("overview", lambda: time.sleep(args.idle))
            return rows, frames
        sample("idle", lambda: time.sleep(args.idle))
        with process([args.client, "--floating", "--wait-frame"], env, log,
                     stdin=sp.PIPE, stdout=sp.PIPE, bufsize=0) as client:
            ack(client, 0, (320, 180))
            time.sleep(1)
            sample("static", lambda: time.sleep(args.idle))
        names = list(CASES)
        rotation = (max(pair, 1) - 1) % len(names)
        for case in names[rotation:] + names[:rotation]:
            trace = folder / (case + ".csv")
            client_env = dict(env, STRATA_PROFILE_CLIENT_EVENTS=str(trace))
            with process([args.client, "--fullscreen", "--wait-frame", *CASES[case]], client_env, log,
                         stdin=sp.PIPE, stdout=sp.PIPE, bufsize=0) as client:
                ack(client, 0, SIZE)
                time.sleep(.5)

                def advance(start, count):
                    for number in range(start, start + count):
                        client.stdin.write(b"\n")
                        ack(client, number, SIZE)
                advance(1, WARM)
                sample(case, lambda: advance(WARM + 1, args.frames), args.frames)
            values = intervals(trace, args.frames)
            rows[-1]["callback_p95_ms"] = sorted(values)[math.ceil(.95 * len(values))-1] / 1000
            frames.extend((pair, shell, case, i, us) for i, us in enumerate(values, WARM + 1))
        if compositor.poll() is not None or host and host.poll() is not None:
            raise RuntimeError("Presentation process exited during trial")
    return rows, frames


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--strata", default="strata-shell")
    parser.add_argument("--client", default="damage-client")
    parser.add_argument("--pairs", type=int, default=8)
    parser.add_argument("--frames", type=int, default=120)
    parser.add_argument("--idle", type=float, default=6)
    parser.add_argument("--settle", type=float, default=6)
    args = parser.parse_args()
    if min(args.pairs, args.frames, args.idle, args.settle) <= 0:
        parser.error("sample counts and durations must be positive")
    out = args.output.resolve()
    out.mkdir()
    cache = out / "cache"
    cache.mkdir()
    with (out / "trials.csv").open("w", newline="") as summary, gzip.open(
            out / "callbacks.csv.gz", "wt", newline="") as trace:
        points = csv.writer(trace)
        points.writerow(["pair", "shell", "case", "frame", "queued_to_callback_us"])
        writer = csv.DictWriter(summary, fieldnames=["pair", "shell", "case", "seconds", "commits",
                                "shell_cpu_s", "host_cpu_s", "shell_pss_mib", "host_pss_mib", "callback_p95_ms"])
        writer.writeheader()
        for pair in range(args.pairs + 1):
            for shell in (("GNOME", "Strata") if pair % 2 == 0 else ("Strata", "GNOME")):
                print(f"Pair {pair} {shell}", flush=True)
                rows, samples = trial(args, shell, pair, out / f"{pair}-{shell}", cache)
                overview_rows, _ = trial(args, shell, pair, out / f"{pair}-{shell}-overview", cache, True)
                rows.extend(overview_rows)
                if pair:
                    writer.writerows(rows)
                    points.writerows(samples)
                    summary.flush()
                    trace.flush()


if __name__ == "__main__":
    main()
