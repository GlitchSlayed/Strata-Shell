#!/usr/bin/env python3
"""Verify overlapping toplevels, subsurfaces and full-window occlusion in a nested Strata shell."""
import argparse
from contextlib import ExitStack
from io import BytesIO
import json
import os
from pathlib import Path
import select
import shlex
import subprocess
import time

from PIL import Image

# The exact RGB fills produced by damage-client and overlap-client at 100% scale.
COLORS = {"back": (24, 26, 48), "tree": (46, 174, 98), "front": (48, 112, 48)}


def capture_stage(output, command, name, visible):
    deadline = time.monotonic() + 15
    previous = None
    while True:
        pixels = subprocess.check_output(command, timeout=15)
        with Image.open(BytesIO(pixels)) as image:
            colors = {color: count for count, color in image.convert("RGB").getcolors(image.width * image.height)}
        counts = {label: colors.get(color, 0) for label, color in COLORS.items()}
        if counts == previous and all((count > 100 if label in visible else count == 0)
                                      for label, count in counts.items()):
            (output / (name + ".png")).write_bytes(pixels)
            return counts
        if time.monotonic() >= deadline:
            (output / (name + ".png")).write_bytes(pixels)
            raise RuntimeError(f"{name} expected visible fills {visible}, measured {counts}")
        previous = counts
        time.sleep(.15)


def close(client):
    if client.poll() is None:
        client.terminate()
        client.wait(timeout=10)


def record(args):
    args.output.mkdir(parents=True)
    env = os.environ.copy()
    for line in args.app_env.read_text().splitlines():
        if line.startswith("export "):
            key, value = shlex.split(line)[1].split("=", 1)
            env[key] = value
    counts = {}
    with ExitStack() as cleanup:
        log = cleanup.enter_context((args.output / "clients.log").open("w"))

        def launch(binary, *options):
            client = cleanup.enter_context(subprocess.Popen(
                [binary, *options], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=log, env=env, bufsize=0))
            cleanup.callback(close, client)
            if not select.select([client.stdout], [], [], 20)[0] or not client.stdout.readline().startswith(b"paint 0 "):
                raise RuntimeError(f"Could not map {binary} {options}")
            return client

        def check(name, *visible):
            counts[name] = capture_stage(args.output, args.capture, name, visible)

        back = launch(args.damage_client, "--initial-frame")
        check("background", "back")
        tree = launch(args.overlap_client, "--opaque")
        check("subsurfaces", "back", "tree")
        front = launch(args.damage_client, "--initial-frame", "--front", "--floating")
        check("three-windows", "back", "tree", "front")
        close(tree)
        check("middle-removed", "back", "front")
        cover = launch(args.damage_client, "--initial-frame", "--front")
        check("maximized-cover", "front")
        close(cover)
        check("uncovered", "back", "front")
        close(front)
        check("background-restored", "back")
        close(back)
        check("all-closed")
    for first, second in [("background", "background-restored"), ("middle-removed", "uncovered")]:
        if counts[first] != counts[second]:
            raise RuntimeError(f"Visible window coverage changed between {first} and {second}")
    (args.output / "counts.json").write_text(json.dumps(counts, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app-env", type=Path, required=True)
    parser.add_argument("--damage-client", required=True)
    parser.add_argument("--overlap-client", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--capture", required=True, nargs=argparse.REMAINDER, help="host screenshot command writing PNG to stdout")
    options = parser.parse_args()
    if not options.capture:
        parser.error("--capture requires a host screenshot command")
    record(options)
