#!/usr/bin/env python3
"""Check two GTK clients' reported scales, logical placement and VKMS scanout pixels."""
import argparse
import csv
import importlib
import json
from pathlib import Path

from PIL import Image

modes = importlib.import_module("verify-vkms-modes")
overlay = importlib.import_module("verify-vkms-overlay")


def load(directory, filename):
    return json.loads((directory / filename).read_text())


def verify_pattern(image, units, gtk_buffer=None):
    # The GTK client draws an opaque 96 × 72 logical-pixel rectangle at (32,32).
    # Ignore one sampled pixel on either side of the four rasterized edges.
    background = image.getpixel((8, 8))
    foreground = image.getpixel((round(64 * units / 120), round(64 * units / 120)))
    assert max(abs(a - b) for a, b in zip(background, (32, 64, 128))) <= 1
    assert max(abs(a - b) for a, b in zip(foreground, (192, 128, 64))) <= 1
    left, top, right, bottom = [round(v * units / 120) for v in (32, 32, 128, 104)]
    w, h = image.size
    if all(v * units % 120 == 0 for v in (32, 128, 104)):
        reference = Image.new("RGB", image.size, background)
        reference.paste(foreground, (left, top, right, bottom))
        assert reference.tobytes() == image.tobytes(), ("client's native-resolution buffer", units)
        return
    if gtk_buffer is not None:
        with Image.open(gtk_buffer) as source:
            reference = source.convert("RGB")
            assert reference.size == image.size
            assert reference.tobytes() == image.tobytes(), "GTK client buffer differs from scanout"
    # GTK/Cairo can paint partial coverage at the far edges of a fractional
    # window. The client-buffer comparison above also verifies those border pixels.
    w -= 1
    h -= 1
    areas = [
        ((0, 0, w, top - 1), background),
        ((0, bottom + 1, w, h), background),
        ((0, top - 1, left - 1, bottom + 1), background),
        ((right + 1, top - 1, w, bottom + 1), background),
        ((left + 1, top + 1, right - 1, bottom - 1), foreground),
    ]
    for bounds, color in areas:
        part = image.crop(bounds)
        assert part.getcolors(1) == [(part.width * part.height, color)], (units, bounds)


def verify(directory, mirrored=False, gtk_buffer=None):
    assert modes.stable(directory / "before.txt") == modes.stable(directory / "restored.txt")
    if mirrored:
        stages = {"baseline": (120, 120), "mirrored": (150, 150), "inherited": (120, 120)}
        sizes = {56: (800, 600), 55: (800, 600)}
    else:
        stages = {
            "baseline": (120, 120), "independent": (120, 150),
            "default-changed": (180, 150), "inherited": (180, 180), "thirds": (180, 160),
        }
        sizes = {56: (1024, 768), 55: (800, 600)}
    scanned = 0
    previous = {}
    original_timings = modes.timings(directory / "before.txt")
    for stage, factors in stages.items():
        assert modes.timings(directory / f"{stage}.txt") == original_timings, stage
        crcs = load(directory, stage + "-crc.json")
        heads = load(directory, stage + "-wayland.json")
        assert len(heads) == (1 if mirrored else 2)
        assert heads[0]["connectors"] == (["Virtual-2", "Virtual-1"] if mirrored else ["Virtual-2"])
        if not mirrored:
            assert heads[1]["connectors"] == ["Virtual-1"]
        for i, crtc in enumerate(sizes):
            head = heads[0 if mirrored else i]
            units = factors[i]
            logical = [(n * 120 + units - 1) // units for n in sizes[crtc]]
            assert head["size"] == logical and tuple(head["pixels"]) == sizes[crtc]
            origin = [0, 0] if i == 0 or mirrored else [-logical[0], heads[0]["size"][1] - logical[1]]
            assert head["origin"] == origin
            with Image.open(directory / f"{stage}-{crtc}.png") as source:
                image = source.convert("RGB")
                assert image.size == sizes[crtc]
                assert overlay.reference_crc(image) == crcs[str(crtc)]
                source_path = None
                if units == 160:
                    source_path = gtk_buffer or directory / "gtk-buffer-160.png"
                    raw = (directory / "gtk-160.bgra").read_bytes()
                    assert len(raw) == image.width * image.height * 4
                    submitted = Image.frombytes("RGBA", image.size, raw, "raw", "BGRA")
                    assert submitted.getchannel("A").getextrema() == (255, 255)
                    assert submitted.convert("RGB").tobytes() == image.tobytes()
                    wire = (directory / "Virtual-1-gtk-errors.log").read_text()
                    assert "800, 600, 3200, 0)" in wire and "set_destination(600, 450)" in wire
                verify_pattern(image, units, source_path)
                old = previous.get(crtc)
                if old is not None and old[0] == units:
                    assert image.tobytes() == old[1], (stage, crtc)
                previous[crtc] = (units, image.tobytes())
                scanned += image.width * image.height
            name = head["connectors"][0]
            with (directory / f"{name}-gtk.csv").open() as f:
                rows = list(csv.DictReader(f))
            assert any([int(r["logical_width"]), int(r["logical_height"])] == logical
                       and round(float(r["surface_scale"]) * 120) == units
                       and int(r["integer_scale"]) == (units + 119) // 120 for r in rows)
        if mirrored:
            assert previous[56][1] == previous[55][1]
    report = {"stages": len(stages), "scanout_pixels": scanned}
    if not mirrored:
        for action in ["set", "clear"]:
            assert "1 passed; 0 failed" in (directory / f"gtk-{action}.log").read_text()
        assert load(directory, "saved.json")["native_scales"] == {'["Virtual-1"]': 150}
        assert load(directory, "restart-wayland.json") == load(directory, "thirds-wayland.json")
        idle = load(directory, "idle.json")
        assert idle["page_flips"] == [0, 0]
        report["idle"] = {
            "page_flips": idle["page_flips"],
            "elapsed_ms": round(idle["elapsed_ns"] / 1e6, 2),
            "cpu_ms": round(sum(v[1] for v in idle["threads"].values()) / 1e6, 2),
            "pss_mib": round(idle["pss_kib"] / 1024, 2),
        }
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--mirror", action="store_true")
    parser.add_argument("--gtk-buffer", type=Path, help="reference GTK client buffer for the 160/120 stage")
    args = parser.parse_args()
    print(json.dumps(verify(args.directory, args.mirror, args.gtk_buffer), indent=2))
