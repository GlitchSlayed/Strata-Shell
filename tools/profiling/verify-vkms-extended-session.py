#!/usr/bin/env python3
"""Replay independent native desktop scanouts, scaling, output metadata and frame costs."""
import argparse
import csv
import importlib
import json
import re
from pathlib import Path
from statistics import median

from PIL import Image, ImageChops

mirror = importlib.import_module("verify-vkms-mirror")
overlay = importlib.import_module("verify-vkms-overlay")


def verify(directory):
    primary, secondary = "Virtual-2", "Virtual-1"
    names = (primary, secondary)
    sizes = ((1024, 768), (800, 600))
    colors = {
        "desktop": (None, None),
        "secondary": (None, "#2299d4"),
        "retarget": ("#f09320", None),
        "both": ("#f09320", "#2299d4"),
        "scaled": ("#f09320", "#2299d4"),
        "reset": ("#f09320", "#2299d4"),
        "closed": (None, None),
    }
    receipts = json.loads((directory / "receipts.json").read_text())
    has_arrangements = "left" in receipts
    if has_arrangements:
        colors.update({stage: ("#f09320", "#2299d4") for stage in ("left", "left-scaled", "above")})
    assert receipts.keys() == colors.keys()
    controllers = [receipts["desktop"][name]["crtc"] for name in names]
    assert len(set(controllers)) == 2
    pixels = 0
    for stage, expected in colors.items():
        heads = mirror.controllers((directory / f"{stage}.txt").read_text())
        assert set(heads) == set(controllers)
        for name, size, crtc, fill in zip(names, sizes, controllers, expected):
            receipt = receipts[stage][name]
            plane, = heads[crtc]["planes"]
            with Image.open(directory / f"{stage}-{name}.png") as saved:
                image = saved.convert("RGB")
            assert receipt["crtc"] == crtc and image.size == size == tuple(receipt["size"])
            assert plane["rect"] == [*size, 0, 0] and overlay.reference_crc(image) == receipt["crc"]
            if fill:
                assert ImageChops.difference(image, Image.new("RGB", size, fill)).getbbox() is None
            else:
                assert image.getcolors(1) is None
            pixels += size[0] * size[1]
    for stage, width, height, other, scale in [
        ("layout", 1024, 768, (800, 600), 1),
        ("scaled", 820, 615, (640, 480), 1.25),
        ("reset", 1024, 768, (800, 600), 1),
    ]:
        tree = json.loads((directory / (stage + ".json")).read_text())
        heads = {o["name"]: o for o in tree["outputs"]}
        assert not tree["locked"] and set(heads) == set(names)
        for name, origin, size in zip(names, [(0, 0), (width, 0)], [(width, height), other]):
            output = heads[name]
            assert tuple(output["origin"]) == origin and tuple(output["size"]) == size and output["scale"] == scale
        assert not heads[secondary]["surfaces"]
        if stage == "layout":
            assert any(n["id"] == "panel" for n in heads[primary]["surfaces"])
    if has_arrangements:
        assert "overlap" in (directory / "overlap.log").read_text()
        assert "1 passed; 0 failed" in (directory / "gtk-editor.log").read_text()
        saved = json.loads((directory / "settings.json").read_text())["native_layouts"]
        assert saved[json.dumps(names, separators=(",", ":"))] == [
            dict(monitor=secondary, anchor=primary, edge="left", offset=0)]
        for stage, origin, scale in [
            ("reset", (1024, 0), 1), ("left", (-800, 168), 1),
            ("left-scaled", (-640, 135), 1.25), ("above", (0, -600), 1),
            ("editor", (-800, 0), 1), ("restarted", (-800, 0), 1),
        ]:
            tree = json.loads((directory / (stage + ".json")).read_text())
            heads = {o["name"]: o for o in tree["outputs"]}
            wire = json.loads((directory / (stage + "-wayland.json")).read_text())
            assert len(wire) == len(heads) == 2
            for i, (name, physical, wanted) in enumerate(zip(names, sizes, [(0, 0), origin])):
                advertised = wire[i]
                logical = sizes[i] if scale == 1 else [(820, 615), (640, 480)][i]
                assert advertised["connectors"] == [name]
                assert tuple(advertised["pixels"]) == physical
                assert advertised["refresh_mhz"] == (60004, 56250)[i]
                assert advertised["origin"] == heads[name]["origin"] == list(wanted)
                assert advertised["size"] == heads[name]["size"] == list(logical)
                assert heads[name]["scale"] == scale
        for name in names:
            assert receipts["reset"][name] == receipts["left"][name] == receipts["left-scaled"][name]
    timings = {}
    for i, name in enumerate(names):
        status = json.loads((directory / f"{name}-status.json").read_text())
        assert status["connectors"] == [name] and status["extended_groups"] == 1
        suffix = f".{i}" if i else ""
        with (directory / ("frames.csv" + suffix)).open() as f:
            frames = [r for r in csv.DictReader(f) if r["submitted"] == "1"]
        with (directory / ("queue.csv" + suffix)).open() as f:
            queue = list(csv.DictReader(f))
        assert frames and queue and {row["output"] for row in queue} == {name}
        assert any(row["callback_clock"] == "page_flip" for row in queue)
        uploads = sum(int(row["overlay_upload_bytes"]) for row in frames)
        if i:
            assert uploads == 0
        timings[name] = {
            "refresh_mhz": sorted({int(r["refresh_mhz"]) for r in queue}),
            "submitted": len(frames),
            "median_render_ms": median(int(r["render_us"]) for r in frames) / 1000,
            "shell_raster_upload_bytes": uploads,
        }
    def config(file):
        return re.sub(r"^\s*(?:mode|active|planes|connectors|color_mgmt)_changed=[01]$", "",
                      (directory / file).read_text(), flags=re.M)
    assert config("restored.txt") == config("before.txt")
    assert "Duplicate connector" in (directory / "duplicate.log").read_text()
    assert "unavailable" in (directory / "missing.log").read_text()
    return {"scanout_pixels": pixels, "stages": len(colors), "workers": timings}


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("directory", type=Path)
    print(json.dumps(verify(args.parse_args().directory), indent=2))
