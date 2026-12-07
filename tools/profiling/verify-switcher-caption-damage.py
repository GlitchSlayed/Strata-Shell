#!/usr/bin/env python3
"""Check live GTK title changes against a nested, full-composition RGB reference."""
import argparse
import csv
import hashlib
import json
from pathlib import Path

from PIL import Image


TITLES = {
    "open": "Edit",
    "long": "Quarterly report 1001",
    "edit": "Quarterly report 1002",
    "insert": "Quarterly report 11002",
    "restore": "Quarterly report 1002",
    "reverse": "Quarterly report 1001",
    "closed": None,
}


def load(directory):
    with (directory / "frames.csv").open() as stream:
        submitted = {row["frame_id"]: row for row in csv.DictReader(stream) if row["submitted"] == "1"}
    with (directory / "selections.csv").open() as stream:
        selections = list(csv.reader(stream))
    if [name for name, _ in selections] != list(TITLES):
        raise ValueError(f"{directory}: incomplete or reordered captures")
    result = {}
    previous = -1
    for name, frame_id in selections:
        row = submitted[frame_id]
        if int(frame_id) <= previous:
            raise ValueError(f"{directory}/{name}: missing new submission")
        previous = int(frame_id)
        output, = json.loads((directory / f"{name}.json").read_text())["outputs"]
        switchers = [node for node in output["surfaces"] if node["id"] == "switcher"]
        focused = [c["name"] for s in switchers for c in s["children"] if c["focused"]]
        title = TITLES[name]
        if title is None:
            if switchers or row["view"] != "desktop":
                raise ValueError(f"{directory}/{name}: switcher stayed open")
        elif focused != [title] or row["view"] != "switcher":
            raise ValueError(f"{directory}/{name}: unexpected active title {focused}")
        with Image.open(directory / f"{name}.png") as capture:
            image = capture.convert("RGB")
        result[name] = {
            "rgb_sha256": hashlib.sha256(image.tobytes()).hexdigest(),
            "size": list(image.size),
            "scale": float(row["output_scale"]),
            **{key: int(row[key]) for key in ("damage_pixels", "repair_pixels", "stage_pixels")},
        }
    if len({result[name]["rgb_sha256"] for name in ("long", "edit", "insert")}) != 3:
        raise ValueError(f"{directory}: title edits did not paint distinct pixels")
    for a, b in [("long", "reverse"), ("edit", "restore")]:
        if result[a]["rgb_sha256"] != result[b]["rgb_sha256"]:
            raise ValueError(f"{directory}: restoring {a} left different pixels")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("baseline", "revised", "full"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    runs = {key: load(path) for key, path in vars(args).items()}
    for phase in TITLES:
        expected = runs["full"][phase]
        width, height = expected["size"]
        if phase in ("edit", "reverse") and expected["stage_pixels"] != width * height:
            raise ValueError(f"{phase}: reference did not fully recompose")
        for name, phases in runs.items():
            if any(phases[phase][key] != expected[key] for key in ("size", "rgb_sha256", "scale")):
                raise ValueError(f"{phase}: {name} differs from full composition")
    for phase in ("edit", "reverse"):
        if runs["revised"][phase]["stage_pixels"] >= runs["baseline"][phase]["stage_pixels"]:
            raise ValueError(f"{phase}: no reduction in single-glyph repaint area")
    print(json.dumps(runs, indent=2))


if __name__ == "__main__":
    main()
