"""Check both full DRM planes against the forced-size xdg fullscreen client."""
import argparse
import importlib
import json
from pathlib import Path

from PIL import Image, ImageChops

overlay = importlib.import_module("verify-vkms-overlay")
mirror = importlib.import_module("verify-vkms-mirror")
primary = "Virtual-2"
secondary = "Virtual-1"
stages = ("baseline", "small", "rescaled", "replacement", "oversized", "restored")


def reference(stage, connector):
    if connector == primary:
        color = "#205030" if stage == "oversized" else "#b04020"
        return Image.new("RGB", (1024, 768), color)
    if stage in ("small", "rescaled"):
        image = Image.new("RGB", (800, 600))
        box = (320, 252, 480, 348) if stage == "small" else (300, 240, 500, 360)
        image.paste("#205030", box)
        return image
    return Image.new("RGB", (800, 600), "#205030" if stage == "replacement" else "#604090")


def verify(directory):
    receipts = json.loads((directory / "receipts.json").read_text())
    assert set(receipts) == set(stages)
    for stage in stages:
        controllers = mirror.controllers((directory / (stage + ".txt")).read_text())
        assert set(receipts[stage]) == {primary, secondary}
        for connector in (primary, secondary):
            record = receipts[stage][connector]
            image = Image.open(directory / f"{stage}-{connector}.png").convert("RGB")
            expected = reference(stage, connector)
            assert image.size == expected.size and not ImageChops.difference(image, expected).getbbox(), (stage, connector)
            assert overlay.reference_crc(image) == record["crc"], (stage, connector)
            planes = controllers[record["crtc"]]["planes"]
            assert len(planes) == 1 and planes[0]["rect"] == [*image.size, 0, 0]
    print("Verified 12 full primary-plane images and their VKMS CRTC checksums.")


def verify_membership(directory):
    expected = {
        "baseline": [(1, primary), (1, secondary)],
        "small": [(1, secondary)],
        "rescaled": [(2, secondary)],
        "replacement": [(2, secondary)],
        "oversized": [(1, primary), (2, secondary)],
        "restored": [(1, primary), (2, secondary)],
    }
    observations = json.loads((directory / "membership.json").read_text())
    assert set(observations) == set(expected)
    for stage, clients in expected.items():
        assert observations[stage] == [f"scale {scale} outputs {name}" for scale, name in clients], stage
    print("Verified nine client reports of output membership and preferred buffer scale.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--membership", action="store_true", help="also verify client output and scale reports")
    args = parser.parse_args()
    verify(args.directory)
    if args.membership:
        verify_membership(args.directory)
