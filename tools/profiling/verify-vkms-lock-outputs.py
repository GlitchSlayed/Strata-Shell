#!/usr/bin/env python3
"""Recheck a two-controller lock replay from its scanout images, plane states and kernel CRCs."""
import argparse
import importlib
import json
import re
from pathlib import Path

from PIL import Image, ImageChops

mirror = importlib.import_module("verify-vkms-mirror")
overlay = importlib.import_module("verify-vkms-overlay")


def verify(directory):
    receipts = json.loads((directory / "receipts.json").read_text())
    stages = {
        "desktop": (None, None),
        "black": ("black", "black"),
        "first": ("#f09320", "black"),
        "both": ("#f09320", "#2299d4"),
        "retired": ("black", "#2299d4"),
        "removed": ("black", "black"),
        "unlocked": (None, None),
    }
    if set(receipts) != set(stages):
        raise ValueError("missing or unexpected lock stages")
    names = sorted(receipts["desktop"], key=lambda name: receipts["desktop"][name]["size"], reverse=True)
    if len(names) != 2:
        raise ValueError("two independent outputs are required")
    controllers = {name: receipts["desktop"][name]["crtc"] for name in names}
    if len(set(controllers.values())) != 2:
        raise ValueError("the outputs must use different CRTCs")

    pixels = 0
    desktop_changes = {}
    for stage, colors in stages.items():
        heads = mirror.controllers((directory / f"{stage}.txt").read_text())
        if set(heads) != set(controllers.values()) or set(receipts[stage]) != set(names):
            raise ValueError(f"{stage} has an unexpected controller or output")
        for name, color in zip(names, colors):
            receipt = receipts[stage][name]
            crtc = controllers[name]
            plane, = heads[crtc]["planes"]
            with Image.open(directory / f"{stage}-{name}.png") as saved:
                rgb = saved.convert("RGB")
            if (receipt["crtc"] != crtc or receipt["size"] != list(rgb.size)
                    or list(rgb.size) != receipts["desktop"][name]["size"]
                    or plane["rect"] != [*rgb.size, 0, 0]):
                raise ValueError(f"{stage} has the wrong scanout geometry on {name}")
            if overlay.reference_crc(rgb) != receipt["crc"]:
                raise ValueError(f"{stage} does not match the kernel CRC on {name}")
            if color is None:
                if rgb.getcolors(1) is not None:
                    raise ValueError(f"{stage} did not display a desktop on {name}")
            elif ImageChops.difference(rgb, Image.new("RGB", rgb.size, color)).getbbox():
                raise ValueError(f"{stage} has incorrect lock pixels on {name}")
            if stage == "unlocked":
                with Image.open(directory / f"desktop-{name}.png") as original:
                    delta = ImageChops.difference(rgb, original.convert("RGB"))
                desktop_changes[name] = delta.getbbox()
            pixels += rgb.width * rgb.height

    def config(path):
        return re.sub(r"^\s*(?:mode|active|planes|connectors|color_mgmt)_changed=[01]$", "",
                      (directory / path).read_text(), flags=re.M)

    if config("before.txt") != config("restored.txt"):
        raise ValueError("original DRM configuration was not restored")
    return {"controllers": controllers, "stages": len(stages), "readback_pixels": pixels,
            "desktop_difference_bounds": desktop_changes}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    print(json.dumps(verify(parser.parse_args().directory), indent=2))
