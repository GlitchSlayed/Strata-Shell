#!/usr/bin/env python3
"""Compare tiled scrolling updates against a whole-output redraw on a private nested host."""
import argparse
import io
import json
import math
import os
import selectors
import shlex
import subprocess
import tempfile
from contextlib import ExitStack
from importlib import import_module
from pathlib import Path

from PIL import Image, ImageChops

from client_ack import read_paint

wait = import_module("profile-client-cadence").wait
COLORS = [(57, 140, 132), (237, 167, 89), (88, 127, 177), (155, 114, 175)]
BACKGROUND = (24, 26, 48)


def check_content(image, size, frame, scale):
    """Check flat interiors independently of output sampling at stripe boundaries."""
    width, height = size
    left, top = width // 8, height // 8
    probes = [(left // 2, height // 2, BACKGROUND), (width // 2, top // 2, BACKGROUND)]
    for y in range(top + 3, height - top - 3):
        line = y - top + frame * 4
        if line % 16 == 8:
            probes.append((width // 2, y, COLORS[(line // 16) % 4]))
    return all(image.getpixel((int((x + .5) * scale), int((y + .5) * scale))) == expected
               for x, y, expected in probes)


def record(args, dest, scale, full):
    dest.mkdir(parents=True)
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as cleanup:
        env = dict(os.environ, GSETTINGS_BACKEND="memory", STRATA_PROFILE_FULL_COMPOSITION="1" if full else "0")
        for part in ("config", "cache", "state", "data"):
            env[f"XDG_{part.upper()}_HOME"] = str(Path(tmp) / part)
        config = Path(env["XDG_CONFIG_HOME"]) / "strata-shell/settings.json"
        config.parent.mkdir(parents=True)
        config.write_text(json.dumps(dict(output_scale=scale, show_setup_hints=False, weather_animated=False)))
        shell_cmd = [args.shell, "--fullscreen"]
        if args.allow_software_rendering:
            shell_cmd.append("--allow-software-rendering")
        env["STRATA_PROFILE_FRAMES"] = str(dest / "frames.csv")
        log = dest / "shell.log"
        stream = cleanup.enter_context(log.open("w"))
        shell = cleanup.enter_context(subprocess.Popen(shell_cmd, env=env, stdout=stream, stderr=stream))
        cleanup.callback(shell.terminate)
        prefix = "Strata app environment: "
        path = wait("application socket", lambda: next((r[len(prefix):] for r in log.read_text().splitlines()
                                                        if r.startswith(prefix)), None), shell)
        for line in Path(path).read_text().splitlines():
            if line.startswith("export "):
                name, value = shlex.split(line)[1].split("=", 1)
                env[name] = value
        pattern = "--scroll" if full else "--scroll-bands"
        client = cleanup.enter_context(subprocess.Popen([args.client, "--wait-frame", pattern], env=env,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0))
        cleanup.callback(client.kill)
        selector = cleanup.enter_context(selectors.DefaultSelector())
        selector.register(client.stdout, selectors.EVENT_READ)
        for frame in range(17):  # Exercise all sixteen positions and the wrap back to the first.
            if frame:
                client.stdin.write(b"\n")
            _, seq, w, h = read_paint(client.stdout, selector, 15).split()
            size = (int(w), int(h))
            if int(seq) != frame:
                raise RuntimeError(f"Unexpected client sequence {seq}")
            def capture():
                data = subprocess.check_output(args.capture, timeout=10)
                host = Image.open(io.BytesIO(data)).convert("RGB")
                width, height = (math.floor(n * scale + .5) for n in size)
                # xdg configure sizes are integral logical units. A fractional
                # scale can leave one logical pixel of rounding at the far edge.
                if abs(host.width - width) > math.ceil(scale) or host.height < height:
                    raise ValueError("Capture must cover the fullscreen nested output with its maximized client")
                image = host.crop((0, host.height - height, min(width, host.width), host.height))
                return image if check_content(image, size, frame, scale) else None
            image = wait(f"visible client phase {frame}", capture, shell)
            image.save(dest / f"{frame}.png")
        (dest / "client.json").write_text(json.dumps(dict(size=size, scale=scale, pattern=pattern)) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shell", required=True)
    parser.add_argument("--client", required=True)
    parser.add_argument("--output", type=Path, required=True, help="new recording directory")
    parser.add_argument("--scales", type=float, nargs="+", default=[1., 1.25])
    parser.add_argument("--allow-software-rendering", action="store_true")
    parser.add_argument("--capture", nargs=argparse.REMAINDER, required=True, help="host command writing a cursor-free PNG")
    args = parser.parse_args()
    if not args.capture or any(not .5 <= s <= 4 for s in args.scales):
        parser.error("provide a host capture command and supported output scales")
    dest = args.output.resolve()
    dest.mkdir(parents=True)
    for scale in args.scales:
        oracle = dest / str(scale) / "full"
        partial = dest / str(scale) / "bands"
        record(args, oracle, scale, True)
        record(args, partial, scale, False)
        for phase in range(17):
            with Image.open(oracle / f"{phase}.png") as full, Image.open(partial / f"{phase}.png") as actual:
                if actual.size != full.size or ImageChops.difference(actual, full).getbbox():
                    raise RuntimeError(f"Client pixels differed at {scale}× on phase {phase}")
        print(f"{scale}×: all 17 client images matched", flush=True)


if __name__ == "__main__":
    main()
