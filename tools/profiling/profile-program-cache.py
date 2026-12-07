#!/usr/bin/env python3
"""Measure source links and program-binary reloads through a nested Quick Settings launch."""
import argparse
import csv
import importlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import time

gallery = importlib.import_module("shell-gallery")
cadence = importlib.import_module("profile-client-cadence")
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def measure(args, name, enabled):
    run = args.output / name
    run.mkdir()
    frames = run / "frames.csv"
    log = run / "shell.log"
    pictures = run / "pictures"
    pictures.mkdir()
    config = run / "config"
    prefs = config / "strata-shell"
    prefs.mkdir(parents=True)
    (prefs / "settings.json").write_text(json.dumps({
        "shortcuts": {"screenshot": ["F9"]}, "show_setup_hints": False,
        "show_events": False, "world_clocks": [], "import_clocks": False,
        "show_avatar": False, "weather_animated": False, "clock_seconds": False,
    }))
    (config / "user-dirs.dirs").write_text(f'XDG_PICTURES_DIR="{pictures}"\n')
    env = dict(os.environ, XDG_CACHE_HOME=str(args.output / "cache"), XDG_CONFIG_HOME=str(config),
               XDG_STATE_HOME=str(run / "state"), GSETTINGS_BACKEND="memory", STRATA_PROFILE_FRAMES=str(frames),
               STRATA_PROGRAM_CACHE=str(int(enabled)), RUST_LOG="error,gles_programs=debug", NO_COLOR="1")
    command = [args.shell, "--quick-settings", "--fullscreen"]
    if args.allow_software_rendering:
        command.append("--allow-software-rendering")
    with log.open("wb") as stream:
        start = time.monotonic_ns()
        shell = subprocess.Popen(command, env=env, stdout=stream, stderr=stream, start_new_session=True)
        try:
            while not gallery.scene_submitted(frames, "quick-settings"):
                if shell.poll() is not None or time.monotonic_ns() - start > 45_000_000_000:
                    raise RuntimeError(f"Quick Settings did not present. See {log}")
                time.sleep(.005)
            first_ms = (time.monotonic_ns() - start) / 1e6
            usage = Path(f"/proc/{shell.pid}/stat").read_text().rsplit(") ", 1)[1].split()
            cpu_ms = 1000 * (int(usage[11]) + int(usage[12])) / os.sysconf("SC_CLK_TCK")
            memory = cadence.memory_kib(shell.pid)
            if args.capture:
                time.sleep(1)
                fd = os.open(args.capture, os.O_WRONLY | os.O_NONBLOCK)
                with os.fdopen(fd, "wb", buffering=0) as seat:
                    seat.write(bytes((67, 1, 67, 0)))
                gallery.wait_for(shell, lambda: gallery.finished_screenshot(pictures), "the screenshot", log)
        finally:
            if shell.poll() is None:
                os.killpg(shell.pid, signal.SIGTERM)
            try:
                shell.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(shell.pid, signal.SIGKILL)
                shell.wait()
    links = re.findall(r'route="(source|binary)"\s+link_us=(\d+)', ANSI.sub("", log.read_text()))
    if not links:
        raise RuntimeError(f"No program link samples found in {log}")
    with frames.open() as stream:
        first = next(r for r in csv.DictReader(stream) if r["submitted"] == "1" and r["view"] == "quick-settings")
    return dict(run=name, first_visible_ms=first_ms, first_frame_ms=int(first["render_us"]) / 1000,
                process_cpu_ms=cpu_ms, **memory,
                source_links=sum(route == "source" for route, _ in links),
                binary_loads=sum(route == "binary" for route, _ in links),
                total_link_ms=sum(int(micros) for _, micros in links) / 1000)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new recording directory")
    parser.add_argument("--shell", default="strata-shell")
    parser.add_argument("--runs", type=int, default=5, help="paired repetitions after warmup")
    parser.add_argument("--allow-software-rendering", action="store_true")
    parser.add_argument("--capture", type=Path, help="private Weston test input FIFO for F9 screenshots")
    args = parser.parse_args()
    if args.runs < 1 or (args.capture and not args.capture.is_fifo()):
        parser.error("use at least one repetition and a test input FIFO for --capture")
    args.output = args.output.resolve()
    args.output.mkdir(parents=True)
    sequence = [("driver-warmup", False), ("populate", True)]
    for i in range(args.runs):
        pair = [(f"source-{i+1}", False), (f"reload-{i+1}", True)]
        sequence.extend(reversed(pair) if i % 2 else pair)
    samples = []
    for name, enabled in sequence:
        samples.append(measure(args, name, enabled))
        (args.output / "samples.json").write_text(json.dumps(samples, indent=2))
        print(name, samples[-1]["source_links"], samples[-1]["binary_loads"], flush=True)


if __name__ == "__main__":
    main()
