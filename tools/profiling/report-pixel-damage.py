#!/usr/bin/env python3
"""Compare lossless output captures with per-submission compositor damage."""

import argparse
import csv
import hashlib
import io
import json
from pathlib import Path

from PIL import Image, ImageChops


def changed_pixels(before, after):
    red, green, blue = ImageChops.difference(before, after).split()
    largest = ImageChops.lighter(ImageChops.lighter(red, green), blue)
    return before.width * before.height - largest.histogram()[0]


def capture_steps(directory, blocks):
    image = None
    captures = json.loads((directory / "receipt.json").read_text())
    if not captures:
        raise ValueError(f"empty capture in {directory}")
    for index, row in enumerate(captures):
        if row["frame"] != index:
            raise ValueError(f"missing or reordered frame {index}")
        box = row["box"]
        changed = 0
        if box is not None:
            key = row["block"]
            if len(key) != 64 or any(c not in "0123456789abcdef" for c in key):
                raise ValueError(f"invalid block identifier for frame {index}")
            data = (blocks / f"{key}.png").read_bytes()
            if hashlib.sha256(data).hexdigest() != key:
                raise ValueError(f"corrupt PNG block in frame {index}")
            with Image.open(io.BytesIO(data)) as png:
                patch = png.convert("RGB")
            left, top, right, bottom = box
            if min(left, top) < 0 or patch.size != (right - left, bottom - top):
                raise ValueError(f"invalid patch bounds in frame {index}")
            if image is None:
                if left or top:
                    raise ValueError("initial capture must start at the output origin")
                image = patch
            else:
                if right > image.width or bottom > image.height:
                    raise ValueError(f"patch outside the output in frame {index}")
                changed = changed_pixels(image.crop(box), patch)
                image.paste(patch, box)
        if image is None:
            raise ValueError("initial frame has no image")
        digest = hashlib.sha256(image.tobytes()).hexdigest()
        if digest != row["sha256"]:
            raise ValueError(f"RGB capture mismatch in {directory}, frame {index}")
        yield row, changed


def measure(directory, blocks):
    with (directory / "frames.csv").open() as stream:
        trace = list(csv.DictReader(stream))
    results = []
    size = None
    previous_end = 0
    for capture, changed in capture_steps(directory, blocks):
        if size is None:
            size = tuple(capture["box"][2:])
        start, end = capture["start"], capture["end"]
        if not previous_end <= start <= end <= len(trace):
            raise ValueError(f"invalid renderer interval for frame {capture['frame']}")
        previous_end = end
        submissions = [row for row in trace[start:end] if row["submitted"] == "1"]
        results.append(dict(frame=capture["frame"], size=size, sha256=capture["sha256"],
                            changed_pixels=changed, submissions=len(submissions),
                            damage_pixels=sum(int(row["damage_pixels"]) for row in submissions),
                            repair_pixels=sum(int(row["repair_pixels"]) for row in submissions)))
    return results


def compare(actual, reference, exact):
    if reference is not None:
        if len(actual) != len(reference):
            raise ValueError("frame count differs from the reference")
        for row, expected in zip(actual, reference):
            if row["size"] != expected["size"] or row["sha256"] != expected["sha256"]:
                raise ValueError(f"frame {row['frame']} differs from the reference")
    updates = actual[1:]
    if exact:
        for row in updates:
            if row["damage_pixels"] != row["changed_pixels"]:
                raise ValueError(f"damage area differs from changed pixels in frame {row['frame']}")
    return {key: sum(row[key] for row in updates)
            for key in ("changed_pixels", "submissions", "damage_pixels", "repair_pixels")}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="capture directory with receipt.json and frames.csv")
    parser.add_argument("--blocks", type=Path, required=True, help="shared directory of SHA-256-named PNG blocks")
    parser.add_argument("--reference", type=Path, help="independent full-repaint capture of the same input")
    parser.add_argument("--exact", action="store_true", help="require reported damage area to equal changed pixels")
    args = parser.parse_args()
    try:
        actual = measure(args.directory, args.blocks)
        reference = measure(args.reference, args.blocks) if args.reference else None
        totals = compare(actual, reference, args.exact)
    except (ValueError, KeyError, OSError) as error:
        parser.exit(1, f"{error}\n")
    print(json.dumps(dict(updates=len(actual) - 1, totals=totals, frames=actual), indent=2))


if __name__ == "__main__":
    main()
