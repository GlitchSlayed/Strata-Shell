#!/usr/bin/env python3
"""Capture compositor-owned widgets from a nested Strata session on a private Weston test seat."""
import argparse
import csv
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time

from shell_inspect import read_socket


SAMPLES = (
    ("panel", "Panel", "desktop", [], None),
    ("quick-settings", "Quick Settings", "quick-settings", ["--quick-settings"], "never"),
    ("quick-settings-compact", "Compact Quick Settings", "quick-settings", ["--quick-settings"], "always"),
    ("calendar", "Calendar", "calendar", ["--calendar"], None),
    ("overview", "Overview", "overview", ["--overview"], None),
    ("applications", "Applications", "apps", ["--applications"], None),
)


def wait_for(shell, condition, description, log):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if shell.poll() is not None:
            raise RuntimeError(f"Strata exited before {description}. See {log}")
        result = condition()
        if result:
            return result
        time.sleep(0.05)
    raise RuntimeError(f"Timed out waiting for {description}. See {log}")


def finished_screenshot(pictures):
    for image in (pictures / "Screenshots").glob("*.png"):
        with image.open("rb") as stream:
            if stream.seek(0, os.SEEK_END) >= 12:
                stream.seek(-12, os.SEEK_END)
                if stream.read() == b"\x00\x00\x00\x00IEND\xaeB`\x82":
                    return image
    return None


def scene_submitted(path, view):
    if not path.is_file():
        return False
    with path.open() as stream:
        rows = csv.DictReader(line for line in stream if line.endswith("\n"))
        return any(row["view"] == view and row["submitted"] == "1" for row in rows)


def capture(name, view, options, density, base, command, output, seat):
    with tempfile.TemporaryDirectory(prefix="strata-gallery-") as directory:
        private = Path(directory)
        config = private / "config"
        settings = config / "strata-shell" / "settings.json"
        settings.parent.mkdir(parents=True)
        pictures = private / "pictures"
        pictures.mkdir()
        (config / "user-dirs.dirs").write_text(f'XDG_PICTURES_DIR="{pictures}"\n')
        props = dict(base)
        shortcuts = {action: [key for key in keys if key.lower() != "f9"]
                     for action, keys in props.get("shortcuts", {}).items()}
        props["shortcuts"] = dict(shortcuts, screenshot=["F9"])
        if density:
            props.update(compact_enabled=density != "never", compact_mode=density)
        settings.write_text(json.dumps(props))
        trace = output / f"{name}-components.csv"
        frames = output / f"{name}-frames.csv"
        log = output / f"{name}.log"
        env = dict(os.environ, XDG_CONFIG_HOME=str(config), XDG_STATE_HOME=str(private / "state"),
                   XDG_DATA_HOME=str(private / "data"), XDG_CACHE_HOME=str(private / "cache"),
                   GSETTINGS_BACKEND="memory", STRATA_PROFILE_COMPONENTS=str(trace),
                   STRATA_PROFILE_FRAMES=str(frames))
        with log.open("wb") as stream:
            shell = subprocess.Popen([*command, *options], env=env, stdout=stream, stderr=stream,
                                     start_new_session=True)
            try:
                wait_for(shell, lambda: scene_submitted(frames, view), f"the {view} frame", log)
                time.sleep(1.5)
                # Linux F9 press and release on the host's test input FIFO.
                fd = os.open(seat, os.O_WRONLY | os.O_NONBLOCK)
                with os.fdopen(fd, "wb", buffering=0) as keyboard:
                    keyboard.write(bytes((67, 1, 67, 0)))
                image = wait_for(shell, lambda: finished_screenshot(pictures), "the native screenshot", log)
                inspector = next(line.split(": ", 1)[1] for line in log.read_text().splitlines()
                                 if line.startswith("Strata inspector socket: "))
                tree = read_socket(Path(env["XDG_RUNTIME_DIR"]) / inspector)
                (output / f"{name}.json").write_text(json.dumps(tree, ensure_ascii=False, indent=2))
                shutil.copyfile(image, output / f"{name}.png")
            finally:
                try:
                    os.killpg(shell.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                try:
                    shell.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    os.killpg(shell.pid, signal.SIGKILL)
                    shell.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new gallery directory")
    parser.add_argument("--shell", default="strata-shell", help="path to the nested Strata binary")
    parser.add_argument("--config", type=Path, help="optional Strata settings JSON to use for the gallery")
    parser.add_argument("--allow-software-rendering", action="store_true")
    args = parser.parse_args()
    seat = Path(os.environ["XDG_RUNTIME_DIR"]) / "input.pipe"
    if not seat.is_fifo():
        parser.error("start the private Weston input fixture described in tools/profiling/README.md")
    output = args.output.resolve()
    base = json.loads(args.config.read_text()) if args.config else dict(icon_theme="Yaru", import_clocks=False)
    output.mkdir(parents=True)
    command = [args.shell, "--fullscreen", "--inspect"]
    if args.allow_software_rendering:
        command.append("--allow-software-rendering")
    index = ["# Strata shell gallery", ""]
    for name, title, view, options, density in SAMPLES:
        capture(name, view, options, density, base, command, output, seat)
        index.extend([f"## {title}", "", f"![{title}]({name}.png)", "", f"[Inspect controls]({name}.json)", ""])
    (output / "README.md").write_text("\n".join(index))


if __name__ == "__main__":
    main()
