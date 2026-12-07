#!/usr/bin/env python3
"""Verify SHM child and popup damage on a quiet, fullscreen 100% Strata output."""
import argparse
from functools import partial
import io
import json
import os
from pathlib import Path
import selectors
import shlex
import subprocess
import time
from PIL import Image, ImageChops

from stack_fixture import BACKGROUND, STAGES, reference


def bounds(image, color):
    channels = [band.point([255 if n == target else 0 for n in range(256)])
                for band, target in zip(image.split(), color)]
    return ImageChops.multiply(ImageChops.multiply(channels[0], channels[1]), channels[2]).getbbox()


def check_image(stage, image):
    root = bounds(image, (24, 26, 48))
    if not root or (root[2] - root[0], root[3] - root[1]) != (480, 320):
        return None
    x, y = root[:2]
    child = bounds(image, (48, 112, 48))
    expected = {"child": (x + 24, y + 32, x + 104, y + 72),
                "moved": (x + 144, y + 112, x + 224, y + 152)}
    popup = bounds(image, (255, 80, 0))
    if child != expected.get(stage) or (popup is not None) != (stage == "popup"):
        return None
    if popup and (popup[2] - popup[0], popup[3] - popup[1]) != (60, 40):
        return None
    return dict(parent=root, child=child, popup=popup)


def await_checkpoint(client, selector, expected):
    while selector.select(timeout=15):
        line = client.stdout.readline()
        if not line:
            raise RuntimeError(f"Wayland client exited before {expected}. See client.log")
        if line.startswith(b"linux-drm-syncobj-v1 advertised: "):
            continue
        if line.decode().strip() != expected:
            raise RuntimeError(f"Expected {expected!r}, received {line!r}")
        return
    raise TimeoutError(f"Wayland client stalled before {expected}")


def check_stack(order, expected, image):
    root = bounds(image, BACKGROUND)
    if root is None:
        return None
    window = image.crop(root)
    if window.size == expected.size and ImageChops.difference(window, expected).getbbox() is None:
        return dict(parent=root, order=order)
    return None


def checkpoints(client, selector, args):
    if args.stack:
        await_checkpoint(client, selector, "stack ready")
        for name, commands, order in STAGES:
            for command in commands:
                client.stdin.write((command + "\n").encode())
                await_checkpoint(client, selector, "stack ok")
            yield name, partial(check_stack, order, reference(order))
        client.stdin.close()
    else:
        stages = ["parent", "child", "moved", "child-role-removed", "popup", "popup-role-removed"]
        if args.precommit_child:
            stages.insert(1, "unassigned")
        for stage in stages:
            await_checkpoint(client, selector, "tree " + stage)
            yield stage, partial(check_image, stage)
            client.stdin.write(b"\n")


def verify(args):
    args.output.mkdir(parents=True)
    env = os.environ.copy()
    for line in args.app_env.read_text().splitlines():
        if line.startswith("export "):
            name, value = shlex.split(line)[1].split("=", 1)
            env[name] = value
    results = {}
    with (args.output / "client.log").open("w") as log, selectors.DefaultSelector() as selector:
        mode = "--stack-tree" if args.stack else "--precommit-tree" if args.precommit_child else "--tree"
        client = subprocess.Popen([args.client, mode], env=env, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=log, bufsize=0)
        try:
            selector.register(client.stdout, selectors.EVENT_READ)
            for stage, check in checkpoints(client, selector, args):
                deadline = time.monotonic() + 12
                while True:
                    pixels = subprocess.check_output(args.capture, timeout=15)
                    image = Image.open(io.BytesIO(pixels)).convert("RGB")
                    result = check(image)
                    if result or time.monotonic() >= deadline:
                        image.save(args.output / (stage + ".png"))
                        if result is None:
                            raise ValueError(f"Unexpected pixels at {stage}")
                        results[stage] = result
                        break
                    time.sleep(.04)
            if client.wait(timeout=10) != 0:
                raise RuntimeError("Wayland client failed. See client.log")
            (args.output / "bounds.json").write_text(json.dumps(results, indent=2) + "\n")
        finally:
            if client.poll() is None:
                client.kill()
            client.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--stack", action="store_true", help="verify all pixels through 14 sibling-order and content changes")
    mode.add_argument("--precommit-child", action="store_true", help="commit the child buffer and frame callback before assigning its role")
    parser.add_argument("--app-env", type=Path, required=True, help="application environment file printed by Strata")
    parser.add_argument("--client", required=True, help="compiled client-buffer-sync example")
    parser.add_argument("--output", type=Path, required=True, help="new results directory")
    parser.add_argument("--capture", nargs=argparse.REMAINDER, help="host screenshot command writing an RGB image to stdout")
    args = parser.parse_args()
    if not args.capture:
        parser.error("--capture requires a host screenshot command")
    verify(args)
