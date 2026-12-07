#!/usr/bin/env python3
"""Measure a quiet session lock in a private fullscreen nested Wayland session."""
import argparse
from contextlib import ExitStack, contextmanager, nullcontext
import importlib
import io
import json
import os
from pathlib import Path
import selectors
import shlex
import subprocess
import tempfile
import time

from PIL import Image
from client_ack import read_paint
from heap_checkpoints import HeapCheckpoints
from cpu_profile import CpuIntervals
from lock_pixels import lock_image_matches

cadence = importlib.import_module("profile-client-cadence")


def checkpoint(args, shell, name, color=None, tiles=(), scale=1.):
    def capture():
        pixels = subprocess.check_output(args.capture, timeout=10)
        image = Image.open(io.BytesIO(pixels)).convert("RGB")
        matches = lock_image_matches(image, color, tiles, scale, args.lock_alpha)
        image.save(args.output / (name + ".png"))
        return image.size if matches else None

    return cadence.wait(name, capture, shell)


@contextmanager
def record_edit(path, shell, trace, cpu, heap):
    interval = {}
    try:
        if heap:
            interval["heap_before"] = heap.capture()
        first = len(cadence.frame_rows(trace)) if trace else 0
        with cpu.recording(shell) if cpu else nullcontext() as profile:
            if profile:
                interval["cpu_profile"] = profile
            start = time.monotonic_ns()
            yield
            interval["callback_ns"] = time.monotonic_ns() - start
        if trace:
            interval["first_frame"] = first
            interval["frame_count"] = len(cadence.frame_rows(trace)) - first
        if heap:
            interval["heap_after"] = heap.capture()
    except Exception as error:
        interval["error"] = str(error)
        raise
    finally:
        path.write_text(json.dumps(interval, indent=2) + "\n")


def run(args, private, cleanup):
    dest = args.output
    dest.mkdir(parents=True)
    env = dict(os.environ, GSETTINGS_BACKEND="memory")
    for part in ["config", "cache", "state", "data"]:
        env["XDG_" + part.upper() + "_HOME"] = str(private / part)
    config = private / "config/strata-shell/settings.json"
    config.parent.mkdir(parents=True)
    settings = dict(args.base_config or {})
    settings.update(output_scale=1., show_setup_hints=False, shortcuts={"screensaver": ["F8"]})
    if args.base_config is not None:
        (dest / "settings.json").write_text(json.dumps(settings, indent=2) + "\n")
    config.write_text(json.dumps(settings))
    # Only the measured compositor resolves the test locker under this name.
    (private / "swaylock").symlink_to(args.locker.resolve(strict=True))
    env["PATH"] = str(private) + os.pathsep + env["PATH"]
    events = dest / "locker.log"
    events.touch()
    fifo = private / "commands"
    os.mkfifo(fifo, 0o600)
    commands = os.open(fifo, os.O_RDWR | os.O_CLOEXEC)
    cleanup.callback(os.close, commands)
    env.update(STRATA_TEST_LOCK_ALPHA=args.lock_alpha, STRATA_TEST_LOCK_COMMANDS=str(fifo), STRATA_TEST_LOCK_EVENTS=str(events),
               STRATA_TEST_LOCK_FRAMES=str(args.callback_frames),
               STRATA_TEST_LOCK_DAMAGE_FRAMES=str(args.damage_frames))
    queue = dest / "queue.csv"
    env.pop("STRATA_PROFILE_OUTPUT_QUEUE", None)
    if not args.no_queue_trace:
        env["STRATA_PROFILE_OUTPUT_QUEUE"] = str(queue)
    argv = [args.shell, "--fullscreen"]
    if args.allow_software_rendering:
        argv.append("--allow-software-rendering")
    log = dest / "shell.log"
    heap = HeapCheckpoints(cleanup, dest, private, args.heap_library) if args.heap_library else None
    shell_env = heap.launch(argv, env) if heap else env
    cpu = CpuIntervals(dest, private, args.cpu_library) if args.cpu_library else None
    if cpu:
        shell_env = cpu.environment(shell_env)
    with log.open("w") as stream:
        shell = cleanup.enter_context(subprocess.Popen(argv, env=shell_env, stdout=stream, stderr=stream))
    cleanup.callback(shell.terminate)
    if heap:
        heap.connect()

    prefix = "Strata app environment: "
    exports = cadence.wait("application socket", lambda: next(
        (line[len(prefix):] for line in log.read_text().splitlines() if line.startswith(prefix)), None), shell)
    app = env.copy()
    for entry in Path(exports).read_text().splitlines():
        if entry.startswith("export "):
            name, value = shlex.split(entry)[1].split("=", 1)
            app[name] = value
    client = cleanup.enter_context(subprocess.Popen([args.client, "--callback-only"], env=app,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0))
    cleanup.callback(client.kill)
    selector = cleanup.enter_context(selectors.DefaultSelector())
    selector.register(client.stdout, selectors.EVENT_READ)
    # Heap instrumentation can make cold Mesa shader compilation take tens of seconds.
    read_paint(client.stdout, selector, 90 if heap else 10)
    def residency_sample():
        sample = cadence.memory_kib(shell.pid)
        if heap:
            sample["heap"] = heap.capture()
        return sample

    if args.residency:
        time.sleep(args.seconds)
    width, height = checkpoint(args, shell, "before-lock")
    if args.residency:
        residency = {"desktop": residency_sample()}
        lock_start = time.monotonic_ns()
    with args.input_fifo.open("wb", buffering=0) as keys:
        keys.write(bytes([66, 1, 66, 0]))  # F8
    cadence.wait("lock confirmation", lambda: "locked" in events.read_text().splitlines(), shell)
    if args.residency:
        residency["confirm_ms"] = (time.monotonic_ns() - lock_start) / 1e6
        checkpoint(args, shell, "black", (0, 0, 0))
        client.stdin.write(b"\n")
        time.sleep(args.seconds)
        if selector.select(timeout=0):
            raise RuntimeError("Background client received an acknowledgement while locked")
        residency["locked"] = residency_sample()
        unlock_start = time.monotonic_ns()
        os.write(commands, b"u")
        read_paint(client.stdout, selector, 90 if heap else 10)
        residency["resume_callback_ms"] = (time.monotonic_ns() - unlock_start) / 1e6
        time.sleep(args.seconds)
        checkpoint(args, shell, "unlocked")
        residency["resumed"] = residency_sample()
        (dest / "residency.json").write_text(json.dumps(residency, indent=2) + "\n")
        if heap:
            heap.stop()
            if shell.wait(timeout=10) != 0:
                raise RuntimeError("Shell failed while closing the heap recording")
        return

    samples = {}

    def dispatch_writes():
        # Task-local syscw excludes Mesa workers and the locker process.
        io_stats = Path(f"/proc/{shell.pid}/task/{shell.pid}/io").read_text()
        return int(next(line.split()[1] for line in io_stats.splitlines() if line.startswith("syscw:")))

    def idle(name):
        time.sleep(.25)
        before = len(cadence.frame_rows(queue))
        writes = dispatch_writes()
        sample = cadence.measure(None, shell, None, args.seconds, None, "shell-idle", None)
        sample["dispatch_writes"] = dispatch_writes() - writes
        if not args.no_queue_trace:
            if before == 0:
                raise RuntimeError("Missing initial output queue trace")
            sample["completions"] = len(cadence.frame_rows(queue)) - before
        samples[name] = sample

    def frames():
        return [s.split() for s in events.read_text().splitlines() if s.startswith("frame ")]

    def next_frame(action, size):
        start = len(frames())
        action()
        cadence.wait("locker frame at " + str(size), lambda: any(
            tuple(map(int, f[2:])) == size for f in frames()[start:]), shell)

    batches = {}
    damaged = {}
    def measure_batch(command, count):
        start = len(frames())
        barrier = len(cadence.frame_rows(queue))
        frame_trace = Path(env["STRATA_PROFILE_FRAMES"]) if env.get("STRATA_PROFILE_FRAMES") else None
        frame_start = len(cadence.frame_rows(frame_trace)) if frame_trace else None
        before = cadence.thread_counters(shell.pid)
        started = time.monotonic_ns()
        os.write(commands, command)
        seen = start
        deadline = time.monotonic() + 10
        while seen < start + count:
            current = len(frames())
            if current > seen:
                seen = current
                deadline = time.monotonic() + 10
            elif shell.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError(f"Locker stalled after {seen - start} callbacks")
            else:
                time.sleep(.01)
        finished = time.monotonic_ns()
        threads = cadence.thread_usage(before, cadence.thread_counters(shell.pid), shell.pid)
        timestamps = [int(f[1]) for f in frames()[start:]]
        if len(timestamps) != count:
            raise RuntimeError(f"Unexpected callback count for {command!r}")
        sample = dict(start_ns=started, end_ns=finished, first_callback=start,
                      server_ms=timestamps, threads=threads, memory_kib=cadence.memory_kib(shell.pid))
        if not args.no_queue_trace:
            sample["first_completion"] = barrier
            sample["completions"] = len(cadence.frame_rows(queue)) - barrier
        if frame_trace:
            sample["first_frame"] = frame_start
            sample["frame_count"] = len(cadence.frame_rows(frame_trace)) - frame_start
        return sample

    def callback_batch(name):
        batches[name] = measure_batch(b"b", args.callback_frames)

    def damage_batch(name, scale):
        size = (round(width / scale), round(height / scale))
        next_frame(lambda: os.write(commands, b"s"), size)
        sample = measure_batch(b"l", args.damage_frames)
        if not args.no_queue_trace:
            completions = sample["completions"]
            if completions < args.damage_frames or (not args.baseline and completions != args.damage_frames):
                raise RuntimeError(f"Unexpected changed-frame count at {name}: {completions}")
        damaged[name] = sample
        for extra in range(4):
            if extra:
                next_frame(lambda: os.write(commands, b"n"), size)
            phase = (args.damage_frames + extra) % 4
            bottom = (231, 130, 54) if phase in (1, 2) else (43, 149, 95)
            top = (40, 142, 212) if phase in (2, 3) else (86, 58, 143)
            checkpoint(args, shell, f"{name}-paint-{phase}", (178, 83, 39),
                       [(16, 24, bottom), (32, 36, top)], scale)
        next_frame(lambda: os.write(commands, b"h"), size)
        checkpoint(args, shell, name + "-hidden", (178, 83, 39))
        trace = Path(env["STRATA_PROFILE_FRAMES"]) if env.get("STRATA_PROFILE_FRAMES") else None
        first = len(cadence.frame_rows(trace)) if trace else 0
        next_frame(lambda: os.write(commands, b"n"), size)
        if trace and not args.baseline:
            records = cadence.frame_rows(trace)[first:]
            expected = "1" if env.get("STRATA_PROFILE_FULL_COMPOSITION") == "1" else "0"
            if len(records) != 1 or records[0]["view"] != "lock" or records[0]["submitted"] != expected:
                raise RuntimeError(f"Unexpected offscreen paint at {name}")
        checkpoint(args, shell, name + "-hidden-update", (178, 83, 39))
        next_frame(lambda: os.write(commands, b"e"), size)
        checkpoint(args, shell, name + "-cleared", (178, 83, 39))

    checkpoint(args, shell, "black", (0, 0, 0))
    idle("blank")
    client.stdin.write(b"\n")
    next_frame(lambda: os.write(commands, b"m"), (width, height))
    checkpoint(args, shell, "mapped", (36, 76, 119))
    idle("mapped")
    if args.background_commits:
        # This second client acknowledges each Wayland roundtrip itself, so it
        # can keep changing its hidden surface while display callbacks are held.
        with subprocess.Popen([args.client, "--floating"], env=app, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, bufsize=0) as background, selectors.DefaultSelector() as ready:
            try:
                ready.register(background.stdout, selectors.EVENT_READ)
                read_paint(background.stdout, ready, 10)
                time.sleep(.15)
                first = len(cadence.frame_rows(queue))
                writes = dispatch_writes()
                sample = cadence.measure(background, shell, None, args.seconds, ready, "client", None,
                                         rounds=args.background_commits, heap=heap)
                time.sleep(.15)
                final_writes = dispatch_writes()
                sample["dispatch_write_counts"] = [writes, final_writes]
                sample["dispatch_writes_including_warmup"] = final_writes - writes
                if not args.no_queue_trace:
                    sample["completions_including_warmup"] = len(cadence.frame_rows(queue)) - first
                (dest / "background.json").write_text(json.dumps(sample, indent=2) + "\n")
                if not args.no_queue_trace and sample["completions_including_warmup"]:
                    raise RuntimeError("Hidden desktop damage submitted a lock frame")
                checkpoint(args, shell, "background-commits", (36, 76, 119))
            finally:
                background.kill()
    next_frame(lambda: os.write(commands, b"p"), (width, height))
    checkpoint(args, shell, "updated", (178, 83, 39))
    for _ in range(3):
        next_frame(lambda: os.write(commands, b"c"), (width, height))
    checkpoint(args, shell, "callbacks", (178, 83, 39))
    if args.callback_frames:
        callback_batch("root")
        green = (43, 149, 95)
        purple = (32, 36, (86, 58, 143))
        moved = (24, 28, green)
        edits = [
            (b"s", "children", [(16, 24, green), purple]),
            (b"g", "move", [moved, purple]),
            (b"z", "restack", [purple, moved]),
            (b"a", "damage", [purple, moved]),
            (b"e", "detach", []),
        ]
        for command, name, tiles in edits:
            barrier = len(cadence.frame_rows(queue))
            profiling = nullcontext()
            if name == args.profile_edit:
                trace = Path(env["STRATA_PROFILE_FRAMES"]) if env.get("STRATA_PROFILE_FRAMES") else None
                profiling = record_edit(dest / f"edit-{name}.json", shell, trace, cpu, heap)
            with profiling:
                next_frame(lambda: os.write(commands, command), (width, height))
            if not args.no_queue_trace and len(cadence.frame_rows(queue)) <= barrier:
                raise RuntimeError(f"Missing updated lock frame at {name}")
            checkpoint(args, shell, name, (178, 83, 39), tiles)
            if name == "children":
                callback_batch("tree")
    if args.damage_frames:
        damage_batch("native-scale", 1.)
    settings["output_scale"] = 1.25
    next_frame(lambda: config.write_text(json.dumps(settings)), (round(width / 1.25), round(height / 1.25)))
    checkpoint(args, shell, "fractional", (178, 83, 39))
    if args.callback_frames:
        callback_batch("fractional")
        (dest / "callbacks.json").write_text(json.dumps(batches, indent=2) + "\n")
        if not args.baseline and any(b.get("completions", 0) for b in batches.values()):
            raise RuntimeError("Unchanged locker submitted render work. See callbacks.json")
    if args.damage_frames:
        damage_batch("fractional-scale", 1.25)
        (dest / "damage.json").write_text(json.dumps(damaged, indent=2) + "\n")
    os.write(commands, b"d")
    checkpoint(args, shell, "removed", (0, 0, 0))
    idle("removed")
    if selector.select(timeout=.1):
        raise RuntimeError("Background client received an acknowledgement while locked")
    os.write(commands, b"u")
    read_paint(client.stdout, selector, 10)
    checkpoint(args, shell, "unlocked")
    (dest / "samples.json").write_text(json.dumps(samples, indent=2) + "\n")
    if heap:
        heap.stop()
        if shell.wait(timeout=10) != 0:
            raise RuntimeError("Shell failed while closing the heap recording")
    if not args.baseline and any(s.get("completions", 0) for s in samples.values()):
        raise RuntimeError("Quiet lock submitted work. See samples.json and queue.csv")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shell", required=True)
    parser.add_argument("--base-config", type=cadence.read_base_config, metavar="FILE",
                        help="start with these shell settings before applying the lock workload controls")
    parser.add_argument("--residency", action="store_true",
                        help="measure desktop, confirmed blank lock and resumed desktop at the same scale")
    parser.add_argument("--locker", type=Path, required=True, help="compiled lock-idle-client fixture")
    parser.add_argument("--client", required=True, help="compiled damage-client fixture")
    parser.add_argument("--input-fifo", type=Path, required=True, help="private Weston test keyboard FIFO")
    parser.add_argument("--output", type=Path, required=True, help="new recording directory")
    parser.add_argument("--seconds", type=float, default=2.2, help="duration per quiet state")
    parser.add_argument("--callback-frames", type=int, default=0,
                        help="measure this many chained callbacks per view and check synchronized child edits")
    parser.add_argument("--damage-frames", type=int, default=0,
                        help="replace alternating child buffers this many times at 100% and 125%")
    parser.add_argument("--background-commits", type=int, default=0,
                        help="measure N roundtrip-confirmed hidden desktop paints after four warmups")
    parser.add_argument("--lock-alpha", choices=["opaque", "root", "children", "all"], default="opaque",
                        help="paint selected lock surfaces with half-alpha premultiplied SHM buffers")
    parser.add_argument("--profile-edit", choices=["children", "move", "restack", "damage", "detach"],
                        help="record one synchronized lock-tree edit up to its Wayland callback")
    parser.add_argument("--cpu-library", help="sample compositor CPU stacks during the selected edit")
    parser.add_argument("--heap-library", help="take heap checkpoints for residency, hidden paints or the selected edit")
    parser.add_argument("--no-queue-trace", action="store_true")
    parser.add_argument("--baseline", action="store_true", help="record older shells that submit idle lock frames")
    parser.add_argument("--allow-software-rendering", action="store_true")
    parser.add_argument("--capture", nargs=argparse.REMAINDER, help="host command that writes a cursor-free output image")
    args = parser.parse_args()
    if args.residency and (args.background_commits or args.damage_frames or args.callback_frames):
        parser.error("--residency uses a fixed-scale lock/unlock cycle without additional client workloads")
    if args.cpu_library and not args.profile_edit:
        parser.error("--cpu-library requires --profile-edit")
    if args.profile_edit and (not args.callback_frames or not (args.cpu_library or args.heap_library)):
        parser.error("--profile-edit requires --callback-frames and a CPU or heap profiler library")
    if args.heap_library and not (args.background_commits or args.residency or args.profile_edit):
        parser.error("--heap-library requires --background-commits, --residency or --profile-edit")
    if args.background_commits < 0:
        parser.error("--background-commits must be nonnegative")
    if not args.input_fifo.is_fifo() or not args.capture or args.seconds <= 0:
        parser.error("provide a test input FIFO, a capture command and a positive interval")
    if not all(0 <= count <= 2**31 - 1 for count in (args.callback_frames, args.damage_frames)):
        parser.error("frame counts must fit a nonnegative signed integer")
    args.output = args.output.resolve()
    with tempfile.TemporaryDirectory() as work, ExitStack() as cleanup:
        run(args, Path(work), cleanup)
