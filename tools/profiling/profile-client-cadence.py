#!/usr/bin/env python3
"""Measure a mapped client's Wayland frame callbacks and the compositor CPU they consume."""
import argparse
from contextlib import contextmanager, ExitStack, nullcontext
import csv
import ctypes
import json
import os
from pathlib import Path
import selectors
import shlex
import signal
import stat
import struct
import subprocess
import tempfile
import time

from heap_checkpoints import HeapCheckpoints
from cpu_profile import CpuIntervals
from shell_inspect import read_socket
from callback_events import CallbackEvents
from client_ack import read_paint, record_failure


def read_base_config(filename):
    try:
        settings = json.loads(Path(filename).read_bytes())
    except (OSError, ValueError) as error:
        raise argparse.ArgumentTypeError(f"could not read {filename}: {error}") from error
    if not isinstance(settings, dict):
        raise argparse.ArgumentTypeError("base configuration must be a JSON object")
    return settings


def wait(description, check, shell, timeout=15):
    until = time.monotonic() + timeout
    while shell.poll() is None and time.monotonic() < until:
        if result := check():
            return result
        time.sleep(.025)
    raise RuntimeError(f"Could not observe {description}. See shell.log")


def thread_counters(pid):
    counters = {}
    for thread in Path(f"/proc/{pid}/task").iterdir():
        try:
            # The name in parentheses can itself contain spaces and parentheses.
            head, tail = (thread / "stat").read_bytes().rsplit(b")", 1)
            name = head.split(b"(", 1)[1].decode(errors="replace")
            start_ticks = int(tail.split()[19])
            runtime, wait_ns, slices = map(int, (thread / "schedstat").read_text().split()[:3])
            counters[(int(thread.name), start_ticks)] = (name, runtime, wait_ns, slices)
        except (FileNotFoundError, ProcessLookupError):
            continue
    return counters


def process_clock(pid):
    """POSIX CPU clock for all threads in the target, including workers that exit."""
    clock = ctypes.c_int()
    get_clock = ctypes.CDLL(None).clock_getcpuclockid
    get_clock.argtypes = [ctypes.c_int, ctypes.POINTER(ctypes.c_int)]
    error = get_clock(pid, ctypes.byref(clock))
    if error:
        raise OSError(error, os.strerror(error))
    return clock.value


def frame_rows(path):
    if not path.is_file():
        return []
    with path.open() as stream:
        return list(csv.DictReader(line for line in stream if line.endswith("\n")))


def memory_kib(pid):
    def count(file, key):
        for line in (Path(f"/proc/{pid}") / file).read_text().splitlines():
            if line.startswith(key + ":"):
                return int(line.split()[1])
        raise ValueError(f"Missing {key} in {file}")

    return dict(pss=count("smaps_rollup", "Pss"), peak_rss=count("status", "VmHWM"))


def thread_usage(before, after, pid):
    threads = {}
    for task in before.keys() & after.keys():
        name, runtime, wait_ns, slices = after[task]
        group = "dispatch" if task[0] == pid else name
        total = threads.setdefault(group, {"cpu_ns": 0, "wait_ns": 0, "slices": 0})
        total["cpu_ns"] += runtime - before[task][1]
        total["wait_ns"] += wait_ns - before[task][2]
        total["slices"] += slices - before[task][3]
    return threads


def measure(client, shell, trace, seconds, selector, mode, event_path, *, rounds=None, heap=None, cpu=None):
    last_request = None
    delivered = 0
    counted_rounds = 0

    def tick():
        nonlocal last_request, delivered, counted_rounds
        client.stdin.write(b"\n")
        ack = read_paint(client.stdout, selector, 10)
        _, marker, count = ack.rstrip().rpartition(b" callbacks=")
        if marker:
            if not count.isdigit() or int(count) < 1:
                raise RuntimeError(f"Invalid callback count in client acknowledgement: {ack!r}")
            counted_rounds += 1
            delivered += int(count)
        if event_path:
            last_request = int(ack.split()[1])
        return time.monotonic_ns()

    if client is not None:
        for _ in range(4):
            tick()
    counted_rounds = delivered = 0
    first_exclusive = last_request
    barrier = int(frame_rows(trace)[-1]["frame_id"]) if trace else None
    heap_start = heap.capture() if heap else None
    clock = process_clock(shell.pid)
    with cpu.recording(shell) if cpu else nullcontext() as cpu_profile:
        before = thread_counters(shell.pid)
        process_start = time.clock_gettime_ns(clock)
        start = time.monotonic_ns()
        timestamps = []
        if mode in ("idle", "shell-idle"):
            # No outstanding frame request during the quiet interval.
            time.sleep(seconds)
        elif rounds is not None:
            for _ in range(rounds):
                timestamps.append(tick())
        else:
            while time.monotonic_ns() - start < seconds * 1e9:
                timestamps.append(tick())
        end = time.monotonic_ns() if not timestamps else timestamps[-1]
        process_ns = time.clock_gettime_ns(clock) - process_start
        after = thread_counters(shell.pid)
    threads = thread_usage(before, after, shell.pid)
    sample = dict(start=start, timestamps=timestamps, client_rounds=len(timestamps), elapsed=end - start,
                main_cpu_ms=threads["dispatch"]["cpu_ns"] / 1e6,
                total_cpu_ms=process_ns / 1e6, process_cpu_ns=process_ns, threads=threads,
                memory_kib=memory_kib(shell.pid))
    if cpu_profile:
        sample["cpu_profile"] = cpu_profile
    if heap:
        sample["heap_before"] = heap_start
        sample["heap_after"] = heap.capture()
    if counted_rounds:
        if counted_rounds != len(timestamps):
            raise RuntimeError("Client reported callback counts for only part of the sample")
        sample["delivered_callbacks"] = delivered
    if trace:
        batch = [r for r in frame_rows(trace) if int(r["frame_id"]) > barrier]
        sample.update(first_frame_exclusive=barrier,
                      last_frame=int(batch[-1]["frame_id"]) if batch else barrier,
                      evaluations=len(batch), submitted=sum(r["submitted"] == "1" for r in batch))
    if event_path:
        sample.update(first_callback_exclusive=first_exclusive, last_callback=last_request)
    if mode == "idle":
        wake = time.monotonic_ns()
        sample["resume_damage_ms"] = (tick() - wake) / 1e6
    return sample


@contextmanager
def hold_switcher(cover_binary, fifo, env, errors):
    """Cover the measured client and keep Alt held for the sample."""
    cover_env = env.copy()
    cover_env.pop("STRATA_PROFILE_CLIENT_EVENTS", None)
    with ExitStack() as cleanup:
        fd = os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)
        cleanup.callback(os.close, fd)
        if not stat.S_ISFIFO(os.fstat(fd).st_mode):
            raise ValueError(f"Expected private Weston input FIFO at {fifo}")
        cover = cleanup.enter_context(subprocess.Popen(
            [cover_binary, "--callback-only"], env=cover_env, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=errors, bufsize=0))
        cleanup.callback(cover.kill)
        with selectors.DefaultSelector() as selector:
            selector.register(cover.stdout, selectors.EVENT_READ)
            read_paint(cover.stdout, selector, 15)
        os.write(fd, bytes([56, 1, 66, 1, 66, 0]))  # Alt down, F8 press and release
        try:
            yield
        finally:
            try:
                os.write(fd, bytes([56, 0]))
            except BrokenPipeError:
                pass  # The private host already disconnected.


def run(args, private):
    dest = args.output.resolve()
    dest.mkdir(parents=True)
    with ExitStack() as cleanup:
        heap = HeapCheckpoints(cleanup, dest, private, args.heap_library) if args.heap_library else None
        cpu = CpuIntervals(dest, private, args.cpu_library) if args.cpu_library else None
        run_session(args, private, dest, heap, cpu)


def run_session(args, private, dest, heap, cpu):
    trace = None if args.no_frame_trace else dest / "frames.csv"
    event_path = dest / "client-events.csv" if args.trace_callbacks or args.mode == "burst" else None
    config = private / "config/strata-shell/settings.json"
    config.parent.mkdir(parents=True)
    settings = dict(args.base_config or {})
    settings.update(output_scale=args.scale, show_setup_hints=False, weather_animated=False)
    if args.view == "quick-settings-compact":
        settings.update(compact_enabled=True, compact_mode="always")
    if args.view == "switcher":
        settings.update(window_switcher_mode="both", shortcuts={"switch-windows": ["<Alt>F8"]})
    config.write_text(json.dumps(settings))
    if args.base_config is not None:
        (dest / "settings.json").write_text(json.dumps(settings, indent=2) + "\n")
    env = dict(os.environ, XDG_CONFIG_HOME=str(private / "config"), XDG_CACHE_HOME=str(private / "cache"),
               XDG_STATE_HOME=str(private / "state"), XDG_DATA_HOME=str(private / "data"),
               GSETTINGS_BACKEND="memory")
    env.pop("STRATA_PROFILE_FRAMES", None)
    if trace:
        env["STRATA_PROFILE_FRAMES"] = str(trace)
    command = [args.shell, "--fullscreen"]
    popup = "quick-settings" if args.view.startswith("quick-settings") else args.view
    if popup not in ("desktop", "switcher"):
        command.extend(["--search", "clock"] if popup == "search" else ["--" + popup])
    if popup != "desktop" or args.mode == "shell-idle":
        command.append("--inspect")
    if args.allow_software_rendering:
        command.append("--allow-software-rendering")
    log = dest / "shell.log"
    with log.open("w") as stream:
        shell_env = heap.launch(command, env) if heap else env
        if cpu:
            shell_env = cpu.environment(shell_env)
        shell = subprocess.Popen(command, env=shell_env, stdout=stream, stderr=stream, start_new_session=True)
    try:
        prefix = "Strata app environment: "
        exported = wait("application socket", lambda: next((line[len(prefix):] for line in log.read_text().splitlines()
                                                            if line.startswith(prefix)), None), shell)
        if heap:
            heap.connect()
        client_env = env.copy()
        for line in Path(exported).read_text().splitlines():
            if line.startswith("export "):
                name, value = shlex.split(line)[1].split("=", 1)
                client_env[name] = value
        results = []
        with (dest / "client.log").open("w") as errors, selectors.DefaultSelector() as selector, ExitStack() as views:
            client = None
            command = None
            initial_client_size = None
            try:
                # Heap stack collection can stretch cold scene import on software GLES.
                initial_frame_timeout = 60 if heap else 15
                idle_windows = []
                for _ in range(args.idle_windows):
                    peer = views.enter_context(subprocess.Popen(
                        [args.client, "--wait-frame", "--floating"], env=client_env,
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors, bufsize=0))
                    views.callback(peer.kill)
                    selector.register(peer.stdout, selectors.EVENT_READ)
                    read_paint(peer.stdout, selector, initial_frame_timeout)
                    selector.unregister(peer.stdout)
                    idle_windows.append(peer)
                if args.mode != "shell-idle":
                    command = [args.client, "--callback-only" if args.mode == "static" else "--wait-frame"]
                    if args.mode == "burst":
                        command.append("--burst" if args.burst_size is None else f"--burst-size={args.burst_size}")
                    client_env["STRATA_PROFILE_ROUND_COUNTS"] = "1"
                    if event_path:
                        client_env["STRATA_PROFILE_CLIENT_EVENTS"] = str(event_path)
                    if args.floating:
                        command.append("--floating")
                    if args.paired:
                        command.append("--paired")
                    command.extend(args.client_arg)
                    client = subprocess.Popen(command,
                                              env=client_env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                              stderr=errors, bufsize=0)
                    selector.register(client.stdout, selectors.EVENT_READ)
                    first_paint = read_paint(client.stdout, selector, initial_frame_timeout)
                    fields = first_paint.split()
                    if len(fields) >= 4 and all(v.isdigit() for v in fields[2:4]):
                        initial_client_size = [int(v) for v in fields[2:4]]
                if popup == "switcher":
                    fifo = args.input_fifo or Path(env["XDG_RUNTIME_DIR"]) / "input.pipe"
                    views.enter_context(hold_switcher(args.cover_client or args.client, fifo, client_env, errors))
                if popup != "desktop" or args.mode == "shell-idle":
                    prefix = "Strata inspector socket: "
                    name = wait("inspector socket", lambda: next((line[len(prefix):] for line in log.read_text().splitlines()
                                                                 if line.startswith(prefix)), None), shell)
                    inspector = Path(env["XDG_RUNTIME_DIR"]) / name
                    def popup_bounds():
                        tree = read_socket(inspector)["outputs"][0]
                        nodes = {node["id"]: node for node in tree["surfaces"]}
                        if popup == "desktop":
                            return [0, 0, *tree["size"]] if "panel" in nodes else None
                        if popup == "switcher":
                            row = nodes.get("switcher", {})
                            cells = row.get("children", [])
                            if len(cells) != 2 or sum(cell["focused"] for cell in cells) != 1:
                                return None
                            return row["bounds"]
                        if popup == "overview":
                            if "applications" in nodes or nodes.get("search", {}).get("description"):
                                return None
                            return nodes.get("dash", {}).get("bounds")
                        if popup == "search" and nodes.get("search", {}).get("description") != "clock":
                            return None
                        return nodes.get(popup, {}).get("bounds")
                    wait(popup, popup_bounds, shell)
                    # Exclude the opening transition and initial provider replies from the idle sample.
                    time.sleep(1)
                current = None
                if trace:
                    rows = wait("initial frame", lambda: frame_rows(trace), shell, initial_frame_timeout)
                    current = int(rows[-1]["refresh_mhz"])
                for announcement in args.rates if args.rate_fifo else [None]:
                    if announcement is not None:
                        fd = os.open(args.rate_fifo, os.O_WRONLY | os.O_NONBLOCK)
                        try:
                            os.write(fd, struct.pack("=i", announcement))
                        finally:
                            os.close(fd)
                        current = announcement or current
                        wait("output rate", lambda: frame_rows(trace)[-1]["refresh_mhz"] == str(current), shell)
                    for _ in range(args.samples):
                        sample = measure(client, shell, trace, args.seconds, selector, args.mode, event_path, rounds=args.rounds, heap=heap, cpu=cpu)
                        if idle_windows:
                            if any(peer.poll() is not None for peer in idle_windows):
                                raise RuntimeError("An idle window exited during the measurement")
                            sample["idle_windows"] = len(idle_windows)
                        if command is not None:
                            sample["client_args"] = command[1:]
                        if initial_client_size is not None:
                            sample["initial_client_size"] = initial_client_size
                        if popup != "desktop":
                            sample.update(view=args.view, popup_bounds=wait(popup, popup_bounds, shell))
                        results.append(dict(announcement=announcement, rate=current, **sample))
            except (RuntimeError, TimeoutError) as error:
                try:
                    record_failure(dest / "failure.json", error, {"shell": shell, "client": client},
                                   {"frames": trace, "client": event_path})
                except (OSError, ValueError) as diagnostic_error:
                    error.add_note(f"Could not save thread diagnostics: {diagnostic_error}")
                raise
            finally:
                if client is not None:
                    client.kill()
                    client.wait()
                if results:
                    if event_path:
                        events = CallbackEvents(event_path)
                        for sample in results:
                            sequences = events.completed(sample["first_callback_exclusive"], sample["last_callback"])
                            sample["timestamps"] = [events.done[seq] * 1000 for seq in sequences]
                    (dest / "samples.json").write_text(json.dumps(results, indent=2) + "\n")
        if heap:
            heap.stop()
            if shell.wait(timeout=10) != 0:
                raise RuntimeError("Shell failed while closing the heap recording")
    finally:
        if shell.poll() is None:
            os.killpg(shell.pid, signal.SIGTERM)
        try:
            shell.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(shell.pid, signal.SIGKILL)
            shell.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shell", default="strata-shell")
    parser.add_argument("--base-config", type=read_base_config, metavar="FILE",
                        help="load settings.json before applying the workload settings and record the effective configuration")
    parser.add_argument("--client", help="compiled Wayland profiling client")
    parser.add_argument("--idle-windows", type=int, default=0, metavar="COUNT",
                        help="map and retain this many quiet floating clients for a shell-idle desktop measurement")
    parser.add_argument("--client-arg", action="append", default=[], metavar="ARG",
                        help="pass one extra argument to the client, repeatable")
    parser.add_argument("--output", required=True, type=Path, help="new directory for this recording")
    parser.add_argument("--mode", choices=("static", "damage", "burst", "idle", "shell-idle"), default="static")
    parser.add_argument("--burst-size", type=int, help="commits per burst, from 1 to 64 (default 7)")
    parser.add_argument("--trace-callbacks", action="store_true",
                        help="log each queued request and callback delivery (automatic in burst mode)")
    parser.add_argument("--view", choices=("desktop", "calendar", "quick-settings", "quick-settings-compact", "overview", "applications", "search", "switcher"),
                        default="desktop", help="shell surface visible above the mapped client")
    parser.add_argument("--input-fifo", type=Path, help="switcher input FIFO (defaults to the private Weston input.pipe)")
    parser.add_argument("--cover-client", help="switcher cover window fixture supporting --callback-only (defaults to --client)")
    parser.add_argument("--scale", type=float, default=1., help="Strata output scale, from 0.5 to 4")
    parser.add_argument("--floating", action="store_true", help="request an unmaximized window with a 320 × 180 initial size")
    parser.add_argument("--paired", action="store_true", help="change both separated client regions on each paint")
    length = parser.add_mutually_exclusive_group()
    length.add_argument("--seconds", type=float, default=2.)
    length.add_argument("--rounds", type=int, help="complete exactly this many client request rounds per sample")
    profiler = parser.add_mutually_exclusive_group()
    profiler.add_argument("--cpu-library", metavar="LIBRARY",
                          help="sample CPU stacks around each measured interval with gperftools libprofiler")
    profiler.add_argument("--heap-library", metavar="LIBRARY",
                        help="sample allocations around each measured interval with gperftools libtcmalloc")
    parser.add_argument("--samples", type=int, default=1, help="repeat each measurement at the same output rate")
    parser.add_argument("--no-frame-trace", action="store_true", help="measure CPU at the active host rate without writing the frame CSV")
    parser.add_argument("--rate-fifo", type=Path, help="refresh.pipe created by the private Weston refresh module")
    parser.add_argument("--rates", type=int, nargs="+", help="host announcements in millihertz, zero for unknown")
    parser.add_argument("--allow-software-rendering", action="store_true")
    options = parser.parse_args()
    if options.idle_windows < 0 or (options.idle_windows and
            (not options.client or options.mode != "shell-idle" or options.view != "desktop")):
        parser.error("--idle-windows requires a nonnegative count and a shell-idle desktop with --client")
    if options.burst_size is not None and (options.mode != "burst" or not 1 <= options.burst_size <= 64):
        parser.error("burst size requires burst mode and a count from 1 through 64")
    if options.rounds is not None and (options.rounds < 1 or options.mode in ("idle", "shell-idle")):
        parser.error("--rounds requires a positive count and an active client mode")
    if not (0 < options.seconds < float("inf")):
        parser.error("seconds must be finite and positive")
    if not 0.5 <= options.scale <= 4.:
        parser.error("output scale must be between 0.5 and 4")
    if options.paired and options.mode in ("static", "shell-idle"):
        parser.error("paired damage requires a painting client")
    if options.floating and options.mode == "shell-idle":
        parser.error("a floating window requires a client measurement")
    if options.client_arg and options.mode == "shell-idle":
        parser.error("client arguments require a client measurement")
    if options.trace_callbacks and options.mode == "shell-idle":
        parser.error("callback tracing requires a client")
    if options.mode != "shell-idle" and not options.client:
        parser.error("callback measurements require --client")
    if options.view in ("applications", "search") and options.mode != "shell-idle":
        parser.error("the application grid and search hide clients; select --mode shell-idle")
    if options.view == "switcher" and options.mode == "shell-idle":
        parser.error("switcher requires mapped windows; select --mode idle for a static switcher")
    if options.view != "switcher" and (options.cover_client or options.input_fifo):
        parser.error("--cover-client and --input-fifo apply to --view switcher")
    if options.samples < 1:
        parser.error("samples must be positive")
    if options.no_frame_trace and options.rate_fifo:
        parser.error("synthetic rate changes need the frame trace to confirm mode adoption")
    if options.rates and (not options.rate_fifo or any(not 0 <= rate <= 2**31-1 for rate in options.rates)):
        parser.error("rates require a rate FIFO and nonnegative int32 millihertz values")
    options.rates = options.rates or [30000, 144000, 59940, 0, 120000]
    with tempfile.TemporaryDirectory(prefix="strata-callbacks-") as tmp:
        run(options, Path(tmp))
