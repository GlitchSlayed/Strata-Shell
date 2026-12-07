#!/usr/bin/env python3
"""Compare two nested app-switcher replays using RGB captures and inspector geometry."""
import argparse
import csv
import json
import math
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw


def phases(directory):
    with (directory / "selections.csv").open() as stream:
        names = [row[0] for row in csv.reader(stream)]
    if len(set(names)) != len(names) or names[:1] != ["open"] or names[-1:] != ["closed"]:
        raise ValueError(f"{directory} has missing or duplicate capture checkpoints")
    return names


def switcher(directory, phase):
    with (directory / (phase + ".json")).open() as stream:
        output, = json.load(stream)["outputs"]
    rows = {row["id"]: row for row in output["surfaces"]
            if row["id"] in ("switcher", "switcher-members")}
    return output["scale"], rows


def caption_mask(size, scale, rows):
    mask = Image.new("L", size)
    draw = ImageDraw.Draw(mask)
    # The primary captions stay in the raster when a member popover is visible.
    members = "switcher-members" in rows
    row = rows.get("switcher-members" if members else "switcher")
    if row:
        for cell in row["children"]:
            x, y, w, h = cell["bounds"]
            bottom = y + h
            # Bounds on the inspector are clipped on very short outputs.
            top = max(y, bottom - (38 if members else 35))
            left, top, right, bottom = [math.floor(edge * scale + .5)
                                        for edge in (x, top, x + w, bottom)]
            if right > left and bottom > top:
                draw.rectangle((left, top, right - 1, bottom - 1), fill=255)
    return mask


def icon_mask(size, scale, rows):
    """Full application icons occupy individually rounded squares above their captions."""
    mask = Image.new("L", size)
    row = rows.get("switcher")
    if not row or "switcher-members" in rows:
        return mask
    draw = ImageDraw.Draw(mask)
    _, top, _, row_height = row["bounds"]
    extent = row_height - 56
    pixels = math.floor(extent * scale + .5)
    if pixels <= 0:
        raise ValueError("Icon comparison requires a fully visible primary switcher")
    for cell in row["children"]:
        x, _, width, _ = cell["bounds"]
        left = math.floor((x + width // 2 - extent // 2) * scale + .5)
        y = math.floor((top + 15) * scale + .5)
        draw.rectangle((left, y, left + pixels - 1, y + pixels - 1), fill=255)
    return mask


def compare(reference, candidate, layer="captions", exact=False):
    icons = layer == "icons"
    expected_modes = ("Applications", "Windows") if icons or exact else ("Applications",)
    mask = icon_mask if icons else caption_mask
    outside_key = "outside_" + layer
    checkpoints = phases(candidate)
    if phases(reference) != checkpoints:
        raise ValueError("The replays reached different checkpoints")
    results = {}
    for phase in checkpoints:
        scale, rows = switcher(candidate, phase)
        if phase == "closed" and rows:
            raise ValueError("The switcher is still open in the closed capture")
        if phase != "closed" and rows.get("switcher", {}).get("name") not in expected_modes:
            raise ValueError(f"{phase} has no application switcher")
        if (reference / (phase + ".json")).exists() and (scale, rows) != switcher(reference, phase):
            raise ValueError(f"{phase} has different selection, labels or geometry")
        with Image.open(reference / (phase + ".png")) as a, Image.open(candidate / (phase + ".png")) as b:
            if a.size != b.size:
                raise ValueError(f"{phase} has different output sizes")
            red, green, blue = ImageChops.difference(a.convert("RGB"), b.convert("RGB")).split()
            delta = ImageChops.lighter(red, ImageChops.lighter(green, blue))
            result = dict(changed_pixels=sum(delta.histogram()[1:]), max_channel_delta=delta.getextrema()[1])
            if exact:
                if result["changed_pixels"]:
                    raise ValueError(f"{phase} differs in an exact RGB comparison: {result}, bounds={delta.getbbox()}")
                results[phase] = result
                continue
            outside = ImageChops.subtract(delta, mask(b.size, scale, rows))
            result[outside_key] = sum(outside.histogram()[1:])
            if result[outside_key] or result["max_channel_delta"] > (1 if icons else 2):
                if icons:
                    raise ValueError(f"{phase} differs beyond icon blending precision: {result}")
                raise ValueError(f"{phase} differs beyond glyph blending precision: {result}")
            results[phase] = result
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--layer", choices=("captions", "icons"), default="captions")
    parser.add_argument("--exact", action="store_true", help="require identical RGB throughout every checkpoint")
    args = parser.parse_args()
    print(json.dumps(compare(args.reference, args.candidate, args.layer, args.exact), indent=2))
