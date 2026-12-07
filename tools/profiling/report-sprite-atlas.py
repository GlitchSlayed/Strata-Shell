#!/usr/bin/env python3
"""Compare two nested switcher replays with framebuffer captures and badge GLES call traces."""
import argparse
import csv
import json
from collections import Counter
from pathlib import Path

from PIL import Image, ImageChops


def check(condition, message):
    if not condition:
        raise ValueError(message)


def read_run(directory):
    with (directory / "selections.csv").open() as stream:
        selections = [(name, title) for name, title, _ in csv.reader(stream)]
    check([name for name, _ in selections] ==
          ["open", *(f"step-{i}" for i in range(1, 6)), "with-banner", "closed"],
          f"{directory}: incomplete switcher navigation")
    check(len({title for _, title in selections[:6]}) == 6, f"{directory}: expected six distinct windows")
    cutoff = int((directory / "banner-start-us").read_text())
    sizes = Counter()
    uploads = uploaded_bytes = draws = quads = 0
    with (directory / "gl.csv").open() as stream:
        for time_us, _, _, _, width, height, call, count in csv.reader(stream):
            if int(time_us) >= cutoff:
                continue
            count = int(count)
            if call == "image" and count:
                sizes[f"{width}x{height}"] += 1
                uploads += 1
                uploaded_bytes += int(width) * int(height) * 4
            elif call == "sub":
                uploads += 1
                uploaded_bytes += count * 4
            elif call == "instances":
                draws += 1
                quads += count
            elif call == "draw":
                draws += 1
                quads += count // 6
    check(uploads and draws and quads, f"{directory}: missing badge draws or uploads")
    return selections, dict(uploads=uploads, rgba_bytes=uploaded_bytes, draw_calls=draws,
                            quads=quads, texture_sizes=dict(sizes))


def compare(reference, candidate):
    navigation, before = read_run(reference)
    steps, after = read_run(candidate)
    # The closed frame has no switcher title. OCR from that rectangle is immaterial.
    check(steps[:-1] == navigation[:-1], "The runs selected different windows")
    check(before["quads"] == after["quads"], "Different number of badge instances across the runs")
    for name, _ in steps:
        with Image.open(reference / f"{name}.png") as left, Image.open(candidate / f"{name}.png") as right:
            check(left.size == right.size, f"{name}: output dimensions differ")
            changed = ImageChops.difference(left.convert("RGB"), right.convert("RGB")).getbbox()
            check(changed is None, f"{name}: output pixels differ in {changed}")
    return dict(matched_frames=len(steps), reference=before, candidate=after)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    print(json.dumps(compare(args.reference, args.candidate), indent=2))
