#!/usr/bin/env python3
"""Measure submitted calendar frames during live fractional output scale changes."""
import argparse
import csv
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

from shell_inspect import read_socket, walk


def submitted(path):
    if not path.is_file():
        return []
    with path.open() as stream:
        return [row for row in csv.DictReader(line for line in stream if line.endswith("\n"))
                if row["view"] == "calendar" and row["submitted"] == "1"]


def replay(args, private):
    dest = args.output.resolve()
    dest.mkdir(parents=True)
    config = private / "config/strata-shell/settings.json"
    config.parent.mkdir(parents=True)
    settings = dict(output_scale=1.25, weather_animated=False, show_events=False,
                    world_clocks=[], import_clocks=False, show_avatar=False)
    config.write_text(json.dumps(settings))
    trace = dest / "frames.csv"
    log = dest / "shell.log"
    env = dict(os.environ, XDG_CONFIG_HOME=str(private / "config"),
               XDG_CACHE_HOME=str(private / "cache"), XDG_STATE_HOME=str(private / "state"),
               XDG_DATA_HOME=str(private / "data"), GSETTINGS_BACKEND="memory",
               STRATA_PROFILE_FRAMES=str(trace))
    command = [args.shell, "--calendar", "--inspect", "--fullscreen"]
    if args.allow_software_rendering:
        command.append("--allow-software-rendering")
    with log.open("w") as stream:
        shell = subprocess.Popen(command, env=env, stdout=stream, stderr=stream, start_new_session=True)
    try:
        def wait(description, condition):
            end = time.monotonic() + args.timeout
            while time.monotonic() < end:
                if shell.poll() is not None:
                    raise RuntimeError(f"Shell exited while waiting for {description}. See {log}")
                result = condition()
                if result:
                    return result
                time.sleep(.025)
            raise TimeoutError(f"Timed out waiting for {description}. See {log}")

        prefix = "Strata inspector socket: "
        name = wait("inspector", lambda: next(
            (line[len(prefix):] for line in log.read_text().splitlines() if line.startswith(prefix)), None))
        socket = Path(env["XDG_RUNTIME_DIR"]) / name
        samples = []
        focus = None
        for index, scale in enumerate([1.25] + [1.75, 1.25] * args.cycles):
            pause_ms = args.interval_ms[(index - 1) % len(args.interval_ms)] if index else 0
            if pause_ms:
                time.sleep(pause_ms / 1000)
            prior = max((int(row["frame_id"]) for row in submitted(trace)), default=0) if index else 0
            start = time.monotonic()
            if index:
                settings["output_scale"] = scale
                pending = config.with_suffix(".tmp")
                pending.write_text(json.dumps(settings))
                pending.replace(config)
            written = time.monotonic() if index else start
            frame = wait(f"submitted {scale:g}x frame", lambda: next(
                (r for r in submitted(trace) if int(r["frame_id"]) > prior and float(r["output_scale"]) == scale),
                None))
            frame_observed = time.monotonic()
            output = read_socket(socket)["outputs"][0]
            assert output["scale"] == scale, output
            selected = [p for p, node in walk(output["surfaces"]) if node["focused"]]
            assert len(selected) == 1 and selected[0].startswith("/calendar/dates/"), selected
            if focus is None:
                focus = selected[0]
            assert selected == [focus], selected
            inspected = time.monotonic()
            samples.append(dict(index=index, scale=scale, pause_ms=pause_ms, frame_id=int(frame["frame_id"]),
                                render_us=int(frame["render_us"]), logical_size=output["size"],
                                write_us=round((written - start) * 1e6),
                                submit_seen_us=round((frame_observed - written) * 1e6),
                                inspector_us=round((inspected - frame_observed) * 1e6),
                                observed_us=round((inspected - start) * 1e6), focus=focus))
        (dest / "samples.json").write_text(json.dumps(samples, indent=2) + "\n")
    finally:
        if shell.poll() is None:
            os.killpg(shell.pid, signal.SIGTERM)
        try:
            shell.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(shell.pid, signal.SIGKILL)
            shell.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shell", default="strata-shell")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--cycles", type=int, default=5)
    parser.add_argument("--interval-ms", type=int, nargs="+", default=[0], metavar="MS",
                        help="cycle these pauses between observed frames and the next settings write")
    parser.add_argument("--timeout", type=float, default=30, help="maximum seconds per transition")
    parser.add_argument("--allow-software-rendering", action="store_true")
    args = parser.parse_args()
    if any(ms < 0 for ms in args.interval_ms):
        parser.error("intervals must be nonnegative")
    if args.cycles < 1 or args.timeout <= 0:
        parser.error("cycles and timeout must be positive")
    with tempfile.TemporaryDirectory(prefix="strata-scale-") as temp:
        replay(args, Path(temp))


if __name__ == "__main__":
    main()
