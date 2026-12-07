#!/usr/bin/env python3
"""Validate weather animation damage against a replay's frame trace and full output captures."""
import argparse
import csv
import json
import math
from pathlib import Path

from PIL import Image, ImageChops


def difference(first, second):
    with Image.open(first) as a, Image.open(second) as b:
        if a.size != b.size:
            raise ValueError(f"output dimensions differ between {first} and {second}")
        return ImageChops.difference(a.convert("RGB"), b.convert("RGB")).getbbox()


def verify(directory):
    with (directory / "frames.csv").open() as stream:
        frames = list(csv.DictReader(stream))
    runs = json.loads((directory / "summary.json").read_text())
    if not runs:
        raise ValueError("no measured animation intervals")
    for run in runs:
        scale = run["scale"]
        frames_at_scale = [f for f in frames if f["view"] == "calendar" and f["submitted"] == "1"
                           and float(f["output_scale"]) == scale]
        # Output scaling rounds both edges independently.
        extent = 56 * scale
        dimensions = {math.floor(extent), math.ceil(extent)}
        allowed = {w * h for w in dimensions for h in dimensions}
        if len(run["damage"]) != 1 or run["damage"][0] not in allowed:
            raise ValueError(f"{scale}× damage exceeds the weather shader bounds")
        area = run["damage"][0]
        partial = [f for f in frames_at_scale if int(f["damage_pixels"]) == area]
        if len(partial) < run["ticks"] or run["ticks"] < 5:
            raise ValueError(f"{scale}× trace lacks enough weather ticks")
        if not any(f["origin"] == "animation" for f in partial):
            raise ValueError(f"{scale}× weather never advanced on the animation clock")
        images = sorted(directory.glob(f"motion-{scale}-*.png"))
        if len(images) < 2:
            raise ValueError(f"{scale}× replay needs successive motion captures")
        changes = [difference(a, b) for a, b in zip(images, images[1:])]
        if not all(changes):
            raise ValueError(f"{scale}× consecutive captures show a stationary image")
        x = min(r[0] for r in changes)
        y = min(r[1] for r in changes)
        w = max(r[2] for r in changes) - x
        h = max(r[3] for r in changes) - y
        if max(w, h) > math.ceil(extent):
            raise ValueError(f"{scale}× pixels changed across {w}×{h} outside the weather sprite extent")
        if difference(directory / f"static-{scale}.png", directory / f"restored-{scale}.png"):
            raise ValueError(f"{scale}× switching animation off left different pixels")
    return len(runs)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("replay", type=Path, help="animated weather replay directory")
    args = parser.parse_args()
    print(f"Verified weather damage at {verify(args.replay)} output scales.")
