#!/usr/bin/env python3
"""Replay native display-mode previews, pixel captures and DRM timing restoration."""
import argparse
import importlib
import json
import re
from pathlib import Path

from PIL import Image

mirror = importlib.import_module("verify-vkms-mirror")
overlay = importlib.import_module("verify-vkms-overlay")

PRIMARY = "Virtual-2"
SECONDARY = "Virtual-1"
INITIAL = (800, 600, 56250)
SMALL = (640, 480, 59940)
BLUE = (34, 153, 212)


def stable(path):
    return re.sub(r"^\s*(?:mode|active|planes|connectors|color_mgmt)_changed=[01]$",
                  "", path.read_text(), flags=re.M)


def timings(path):
    clocks = {}
    for crtc, body in re.findall(r"^crtc\[(\d+)\]:[^\n]*\n((?:[ \t].*(?:\n|$))*)",
                                 path.read_text(), re.M):
        fields = re.search(r'^\s*mode: "[^"]+":\s+(.*)$', body, re.M)[1].split()
        # These VKMS modes are progressive. debugfs gives the pixel clock in kHz.
        _, khz, width, _, _, htotal, height, _, _, vtotal = map(int, fields[:10])
        clocks[int(crtc)] = (width, height, round(khz * 1_000_000 / (htotal * vtotal)))
    assert len(clocks) == 2, path
    return clocks


def heads(directory, stage):
    return json.loads((directory / f"{stage}-wayland.json").read_text())


def mode(head):
    return (*head["pixels"], head["refresh_mhz"])


def planes(path):
    return mirror.controllers(path.read_text())


def verify_mirror(directory):
    initial, = heads(directory, "initial")
    assert initial["connectors"] == [PRIMARY, SECONDARY]
    assert mode(initial) == mode(heads(directory, "original-timings")[0]) == INITIAL
    assert mode(heads(directory, "kept")[0]) == SMALL

    before = directory / "overlay-before.txt"
    refreshed = directory / "overlay-refresh.txt"
    active = planes(before)
    assert len(active) == 2 and all(len(h["planes"]) == 2 for h in active.values())
    assert active == planes(refreshed)
    boot_timings = timings(before)
    assert len(set(boot_timings.values())) == 2
    assert boot_timings == timings(directory / "original-timings.txt")
    changed = set(timings(refreshed).values())
    assert len(changed) == 1 and next(iter(changed))[:2] == INITIAL[:2]
    assert changed != {INITIAL}

    crcs = json.loads((directory / "crc.json").read_text())
    assert len(crcs) == 2 and len(set(crcs.values())) == 1
    assert set(timings(directory / "mirror.txt").values()) == {SMALL}
    for crtc, crc in crcs.items():
        with Image.open(directory / f"mirror-{crtc}.png") as source:
            image = source.convert("RGB")
            assert image.size == SMALL[:2] and image.getcolors(1) == [(640 * 480, BLUE)]
            assert overlay.reference_crc(image) == crc
    return {
        "common_modes": len(initial["modes"]),
        "controllers_checked": len(crcs),
        "retained_primary_and_overlay_pairs": len(active),
        "crc": next(iter(crcs.values())),
    }


def verify_captures(directory):
    receipts = json.loads((directory / "receipts.json").read_text())
    assert set(receipts) == {"baseline", "before-preview", "kept"}
    pixels = 0
    for stage, crcs in receipts.items():
        state = directory / f"{stage}.txt"
        live = timings(state)
        active = planes(state)
        for name, crtc in [(PRIMARY, 56), (SECONDARY, 55)]:
            record = crcs[name]
            size = live[crtc][:2]
            assert record["crtc"] == crtc and tuple(record["size"]) == size
            assert active[crtc]["planes"][0]["rect"] == [*size, 0, 0]
            with Image.open(directory / f"{stage}-{name}.png") as source:
                image = source.convert("RGB")
                assert image.size == size and overlay.reference_crc(image) == record["crc"]
                if name == SECONDARY:
                    assert image.getcolors(1) == [(size[0] * size[1], BLUE)]
                elif stage == "kept":
                    with Image.open(directory / f"baseline-{name}.png") as baseline:
                        assert image.tobytes() == baseline.convert("RGB").tobytes()
            pixels += size[0] * size[1]
    return pixels


def verify_extended(directory):
    first, second = heads(directory, "initial")
    assert first["connectors"] == [PRIMARY] and second["connectors"] == [SECONDARY]
    assert mode(second) == INITIAL
    available = {(m["width"], m["height"], m["refresh_mhz"]) for m in second["modes"]}
    assert len(available) == len(second["modes"])
    assert {SMALL, INITIAL} <= available

    rate_state = directory / "rate-state.txt"
    refreshed = timings(rate_state)
    assert refreshed[55] in available and refreshed[55] != INITIAL
    assert refreshed[55][:2] == INITIAL[:2] and refreshed[56] == mode(first)
    assert planes(directory / "baseline.txt") == planes(rate_state)
    stages = {
        "refresh": refreshed[55], "reverted": INITIAL,
        "abandoned": SMALL, "expired": INITIAL, "save-failed": refreshed[55],
        "kept": SMALL, "restart": SMALL,
    }
    for stage, expected in stages.items():
        primary, secondary = heads(directory, stage)
        assert mode(primary) == (1024, 768, 60004)
        assert secondary["origin"] == [1024, 0] and mode(secondary) == expected, stage

    errors = json.loads((directory / "errors.json").read_text())
    for key, fragment in [("unavailable", "unsupported"), ("stale", "changed"),
                          ("busy", "progress"), ("owner", "belongs")]:
        assert fragment in errors[key]["Err"].lower()
    for name in ["gtk-editor.log", "gtk-placement.log"]:
        assert "1 passed; 0 failed" in (directory / name).read_text()

    saved = json.loads((directory / "settings.json").read_text())["native_modes"]
    assert saved == {'["Virtual-1"]': dict(width=640, height=480, refresh_mhz=59940)}
    contention = json.loads((directory / "write-contention.json").read_text())
    assert contention == {"frame_while_writer_blocked": True, "saved_before_unlock": False}
    assert "directory" in (directory / "save-error.log").read_text().lower()
    assert "Virtual-1 38ac77 800 600" in (directory / "client-frames.log").read_text()

    samples = json.loads((directory / "preview-costs.json").read_text())
    assert len(samples) == 5
    costs = [{
        "mode": row["mode"],
        "elapsed_ms": round(row["elapsed_ns"] / 1e6, 3),
        "cpu_ms": round(sum(row["thread_cpu_ns"].values()) / 1e6, 3),
        "pss_mib": [round(kib / 1024, 3) for kib in row["pss_kib"]],
    } for row in samples]
    return {
        "preview_costs": costs,
        "output_modes": [len(first["modes"]), len(second["modes"])],
        "refresh_only_mhz": refreshed[55][2],
        "scanout_pixels": verify_captures(directory),
        "gtk_tests": 2,
        "refresh_kept_existing_framebuffers": True,
    }


def verify(directory, mirrored):
    assert stable(directory / "before.txt") == stable(directory / "restored.txt")
    return verify_mirror(directory) if mirrored else verify_extended(directory)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--mirror", action="store_true")
    args = parser.parse_args()
    print(json.dumps(verify(args.directory, args.mirror), indent=2))
