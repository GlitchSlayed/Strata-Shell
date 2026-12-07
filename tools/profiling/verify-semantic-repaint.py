#!/usr/bin/env python3
"""Verify shell pixels, submitted frames and accessible names across switcher title edits."""
import argparse
import csv
import hashlib
import json
from pathlib import Path

from PIL import Image


PHASES = (
    "open", "visible", "hidden-1", "hidden-2", "edited", "normalized",
    "normalized-again", "hidden-3", "restored", "revealed", "closed",
)
HIDDEN = ("hidden-1", "hidden-2", "hidden-3")
NORMALIZED = ("normalized", "normalized-again")


def read_csv(path):
    with path.open() as stream:
        return list(csv.DictReader(stream))


def read_phases(directory, phases):
    frames = read_csv(directory / "frames.csv")
    submitted = {int(r["frame_id"]): r for r in frames if r["submitted"] == "1"}
    components = read_csv(directory / "components.csv")
    with (directory / "intervals.csv").open() as stream:
        intervals = {name: tuple(int(v) - 1 for v in bounds) for name, *bounds in csv.reader(stream)}
    with (directory / "selections.csv").open() as stream:
        selections = list(csv.reader(stream))
    if [name for name, _ in selections] != list(phases):
        raise ValueError(f"{directory}: missing or reordered phase")

    previous_frame = 0
    for phase, frame_id in selections:
        with Image.open(directory / f"{phase}.png") as capture:
            image = capture.convert("RGB")
        output, = json.loads((directory / f"{phase}.json").read_text())["outputs"]
        current_frame = int(frame_id)
        last = submitted.get(current_frame)
        view = "desktop" if phase == "closed" else "switcher"
        if (last is None or last["view"] != view or float(last["output_scale"]) != output["scale"]
                or current_frame < previous_frame):
            raise ValueError(f"{directory}/{phase}: invalid last submitted frame")
        previous_frame = current_frame
        atspi = directory / f"{phase}.atspi.json"
        if atspi.exists():
            expected = {c["id"]: (c["name"], c["focused"]) for row in output["surfaces"]
                        if row["id"] in ("switcher", "switcher-members") for c in row["children"]}
            actual = {n["id"]: (n["name"], n["focused"]) for n in json.loads(atspi.read_text())
                      if n["id"].startswith(("switcher-entry-", "switcher-member-"))}
            if actual != expected:
                raise ValueError(f"{directory}/{phase}: AT-SPI disagrees with the inspector")
        record = {
            "size": list(image.size), "scale": output["scale"],
            "rgb": hashlib.sha256(image.tobytes()).hexdigest(), "last_submission": int(frame_id),
        }
        if phase in intervals:
            start, end, c_start, c_end = intervals[phase]
            if not (0 <= start <= end <= len(frames) and 0 <= c_start <= c_end <= len(components)):
                raise ValueError(f"{directory}/{phase}: invalid measurement interval")
            rows = frames[start:end]
            if any(row["view"] != "switcher" for row in rows):
                raise ValueError(f"{directory}/{phase}: incomplete settled interval")
            record.update(
                submissions=sum(int(r["submitted"]) for r in rows),
                stage_pixels=sum(int(r["stage_pixels"]) for r in rows),
                damage_pixels=sum(int(r["damage_pixels"]) for r in rows),
                rasters=sum(r["component"] == "shell-raster" for r in components[c_start:c_end]),
            )
        yield phase, output["surfaces"], record


def inspect_run(directory):
    focused, background = "Edit", "Files"
    report = {}
    for phase, surfaces, record in read_phases(directory, PHASES):
        grids = [n for n in surfaces if n["id"] == "switcher"]
        if phase in HIDDEN:
            background = f"Background file 100{phase[-1]}"
        elif phase in ("visible", "restored"):
            focused = "Quarterly report 1001"
        elif phase == "edited":
            focused = "Quarterly report 1002"
        elif phase in NORMALIZED:
            focused = "Quarterly" + " " * (NORMALIZED.index(phase) + 2) + "report 1002"
        elif phase == "revealed":
            focused = background
        if phase == "closed":
            if grids:
                raise ValueError(f"{directory}: switcher stayed open")
        else:
            grid, = grids
            names = {c["name"]: c["focused"] for c in grid["children"]}
            if not names.get(focused) or names.get(background) != (phase == "revealed"):
                raise ValueError(f"{directory}/{phase}: incorrect switcher names or focus")
        report[phase] = record
    for a, b in [("visible", "hidden-1"), ("hidden-1", "hidden-2"), ("edited", "normalized"),
                 ("normalized", "normalized-again"), ("normalized-again", "hidden-3"), ("visible", "restored")]:
        if report[a]["rgb"] != report[b]["rgb"]:
            raise ValueError(f"{directory}/{b}: unchanged visible content produced different pixels")
    if len({report[p]["rgb"] for p in ("visible", "edited", "revealed")}) != 3:
        raise ValueError(f"{directory}: visible changes missing")
    return report


def compare_pixels(candidate, reference):
    for phase in candidate:
        if any(candidate[phase][key] != reference[phase][key] for key in ("size", "scale", "rgb")):
            raise ValueError(f"{phase}: output differs from reference")


def compare(candidate, reference):
    compare_pixels(candidate, reference)
    for phase in HIDDEN + NORMALIZED:
        row = candidate[phase]
        if row["submissions"] or row["stage_pixels"] or (phase in HIDDEN and row["rasters"]):
            raise ValueError(f"{phase}: unexpected render work: {row}")
    for phase in ("visible", "edited", "restored"):
        if not candidate[phase]["submissions"] or not candidate[phase]["damage_pixels"]:
            raise ValueError(f"{phase}: visible title change did not reach the output")


GROUP_PHASES = (
    "open", "hidden-app", "fallback", "hidden-page", "visible-page", "recolored", "combined",
    "restored-color", "last-page", "collapsed", "hidden-collapsed", "reopened", "closed",
)


def inspect_groups(directory):
    report = {}
    for phase, surfaces, record in read_phases(directory, GROUP_PHASES):
        grids = {g["id"]: g for g in surfaces if g["id"] in ("switcher", "switcher-members")}
        primary = [c["name"] for c in grids.get("switcher", {}).get("children", [])]
        members = [c["name"] for c in grids.get("switcher-members", {}).get("children", [])]
        if phase == "closed":
            if grids:
                raise ValueError(f"{directory}: application switcher stayed open")
        else:
            camera = "Camera" if phase in ("open", "hidden-app") else "Camera document"
            if primary != ["Maps", "Edit", "Terminal", "Music", camera, "Files"]:
                raise ValueError(f"{directory}/{phase}: incorrect primary captions {primary}")
            if phase in ("collapsed", "hidden-collapsed"):
                if "switcher-members" in grids:
                    raise ValueError(f"{directory}/{phase}: previews stayed open")
            elif not members:
                raise ValueError(f"{directory}/{phase}: preview captions missing")
            elif phase == "last-page":
                if "Hidden draft" not in members:
                    raise ValueError(f"{directory}/{phase}: hidden edit was lost")
            else:
                front = {"visible-page":"Visible draft", "recolored":"Visible draft",
                         "combined":"Revised draft", "restored-color":"Visible draft",
                         "reopened":"Collapsed edit"}.get(phase, "Edit")
                if members[0] != front or "Hidden draft" in members:
                    raise ValueError(f"{directory}/{phase}: incorrect preview captions {members}")
        report[phase] = record
    for a, b in [("open","hidden-app"), ("fallback","hidden-page"),
                 ("visible-page","restored-color"), ("collapsed","hidden-collapsed")]:
        if report[a]["rgb"] != report[b]["rgb"]:
            raise ValueError(f"{directory}/{b}: stale or unexpected pixels")
    changed = ("hidden-app", "fallback", "visible-page", "recolored", "combined")
    if len({report[phase]["rgb"] for phase in changed}) != len(changed):
        raise ValueError(f"{directory}: missing visible caption or client repaint")
    return report


def compare_groups(candidate, reference):
    compare_pixels(candidate, reference)
    for phase in ("hidden-app", "hidden-page", "hidden-collapsed"):
        if any(candidate[phase][key] for key in ("rasters", "submissions", "stage_pixels")):
            raise ValueError(f"{phase}: hidden title triggered a repaint")
    for phase in ("visible-page", "fallback", "recolored", "combined", "restored-color"):
        row = candidate[phase]
        pixels = row["size"][0] * row["size"][1]
        if not row["submissions"] or not 0 < row["stage_pixels"] < pixels * row["submissions"]:
            raise ValueError(f"{phase}: expected partial composition")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("reference", type=Path)
    parser.add_argument("--grouped", action="store_true", help="verify the paged application and thumbnail fixture")
    args = parser.parse_args()
    inspect, check = (inspect_groups, compare_groups) if args.grouped else (inspect_run, compare)
    revised, reference = map(inspect, [args.candidate, args.reference])
    check(revised, reference)
    print(json.dumps({"candidate": revised, "reference": reference}, indent=2))


if __name__ == "__main__":
    main()
