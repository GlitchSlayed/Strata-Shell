#!/usr/bin/env python3
"""Check the VKMS offline-render replay and report CPU, frame and memory observations."""
import argparse
import csv
import importlib
import json
from pathlib import Path

from PIL import Image

stable = importlib.import_module("verify-vkms-modes").stable
plane = importlib.import_module("verify-vkms-overlay")
checksum = plane.reference_crc
BLACK = (0, 0, 0)
BLUE = (34, 153, 212)


def image_crc(directory, stage, size, color=None, desktop=False):
    with Image.open(directory / (stage + ".png")) as source:
        image = source.convert("RGB")
    if image.size != size:
        raise ValueError(f"{stage} has the wrong scanout size")
    if color is not None and image.getcolors(1) != [(image.width * image.height, color)]:
        raise ValueError(f"{stage} contains unexpected pixels")
    if desktop and image.getcolors(1) is not None:
        raise ValueError(f"{stage} did not restore the desktop")
    expected = (directory / (stage + ".crc")).read_text()
    if checksum(image) != expected:
        raise ValueError(f"{stage} does not match the kernel CRTC checksum")
    return expected


def read_frames(path):
    with path.open() as source:
        return list(csv.DictReader(source))


def interval(rows, bounds):
    begin, end = bounds
    if not 0 <= begin <= end <= len(rows):
        raise ValueError("frame interval lies outside the trace")
    return rows[begin:end]


def desktop_run(directory, reference):
    second = read_frames(directory / "frames.csv.1")
    data = json.loads((directory / "report.json").read_text())
    edited = interval(second, data["secondary_range"])
    live = interval(read_frames(directory / "frames.csv"), data["primary_range"])
    if sum(int(row["submitted"]) for row in live) < 6:
        raise ValueError("the surviving monitor did not present the workload")
    crcs = {
        "initial": image_crc(directory, "initial", (800, 600), BLUE),
        "disconnected": image_crc(directory, "disconnected", (800, 600), None if reference else BLACK),
        "reconnected": image_crc(directory, "reconnected", (800, 600), (171, 49, 205)),
    }
    if reference and any(row["view"] == "offline" for row in second):
        raise ValueError("reference build unexpectedly uses the disconnected-output renderer")
    if not reference:
        crcs["after-edits"] = image_crc(directory, "after-edits", (800, 600), BLACK)
        blanks = [i for i, row in enumerate(second) if row["view"] == "offline" and row["submitted"] == "1"]
        if edited or len(blanks) != 1 or blanks[0] >= data["secondary_range"][0]:
            raise ValueError("offline output did not park after its blank frame")
    if stable(directory / "before") != stable(directory / "restored"):
        raise ValueError("DRM state changed after shutdown")
    before, after = data["before_edits"], data["after_edits"]
    cpu = [round((b - a) / 1e6, 3) if a is not None and b is not None else None
           for a, b in zip(before["render_cpu_ns"], after["render_cpu_ns"], strict=True)]
    if len(cpu) != 2 or any(cost < 0 for cost in cpu if cost is not None) or after["time_ns"] <= before["time_ns"]:
        raise ValueError("invalid worker CPU interval")
    if not reference or any(data["worker_tids"]):
        for trace, tid in zip(("frames.csv", "frames.csv.1"), data["worker_tids"], strict=True):
            if not tid or any(int(row["worker_tid"]) != tid for row in read_frames(directory / trace)):
                raise ValueError("mismatched render thread and output trace")
    return {
        "process_cpu_ms": (after["process_ticks"] - before["process_ticks"]) * 1000 / data["ticks_per_second"],
        "primary_submissions": sum(int(row["submitted"]) for row in live),
        "secondary_frames": len(edited),
        "secondary_submissions": sum(int(row["submitted"]) for row in edited),
        "secondary_render_ms": round(sum(int(row["render_us"]) for row in edited) / 1000, 3),
        "primary_worker_cpu_ms": cpu[0],
        "secondary_worker_cpu_ms": cpu[1],
        "elapsed_ms": round((after["time_ns"] - before["time_ns"]) / 1e6, 3),
        "rss_mib": [round(data[stage]["rss_kib"] / 1024, 2) for stage in ("before_disconnect", "before_edits", "after_edits")],
        "pss_mib": [round(data[stage]["pss_kib"] / 1024, 2) for stage in ("before_disconnect", "before_edits", "after_edits")],
        "crcs": crcs,
    }


def locked_run(directory):
    stages = {
        "offline": BLACK, "locked-primary": BLACK, "locked-secondary": BLACK,
        "painted-offline": BLUE, "reconnected-locked": BLUE, "unlocked-offline": BLACK,
        "restored-desktop": None,
    }
    checks = {name: image_crc(directory, name, (1024, 768) if name == "locked-primary" else (800, 600),
                              color, desktop=color is None) for name, color in stages.items()}
    if stable(directory / "before") != stable(directory / "restored"):
        raise ValueError("lock replay did not restore DRM state")
    passes = [row["view"] for row in read_frames(directory / "frames.csv.1") if row["submitted"] == "1"]
    blanks = [i for i, label in enumerate(passes) if label == "offline"]
    if len(blanks) != 2 or "lock" not in passes[blanks[0]+1:blanks[1]]:
        raise ValueError("expected independent lock presentations between offline desktop blanks")
    return checks


def plane_run(directory):
    receipts = json.loads((directory / "report.json").read_text())
    trace = {int(row["frame_id"]): row for row in read_frames(directory / "frames.csv")}
    base = checksum(plane.reference(0, (800, 600)))
    layers = checksum(plane.reference(1, (800, 600)))
    blank = image_crc(directory, "unplugged", (800, 600), BLACK)
    expected = [("direct", "direct-scanout", base, 1), ("overlay", "overlay-scanout", layers, 2),
                ("unplugged", "offline", blank, 1), ("resumed", "overlay-scanout", layers, 2)]
    controllers = importlib.import_module("verify-vkms-mirror").controllers
    previous = 0
    for stage, view, crc, count in expected:
        result = receipts[stage]
        frame = result["frame_id"]
        state = controllers((directory / (stage + ".txt")).read_text())[55]
        if (result["view"], trace[frame]["view"], trace[frame]["submitted"], result["crc"]) != (view, view, "1", crc):
            raise ValueError(f"{stage} has the wrong scanout content or route")
        if frame <= previous or len(state["planes"]) != count:
            raise ValueError(f"{stage} has the wrong plane count or presentation order")
        previous = frame
    if stable(directory / "before") != stable(directory / "restored"):
        raise ValueError("plane replay did not restore DRM state")
    return receipts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--lock", type=Path)
    parser.add_argument("--planes", type=Path)
    args = parser.parse_args()
    report = {"revised": desktop_run(args.directory / "revised", False)}
    if (args.directory / "reference").exists():
        report["reference"] = desktop_run(args.directory / "reference", True)
    if args.lock:
        report["lock"] = locked_run(args.lock)
    if args.planes:
        report["planes"] = plane_run(args.planes)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
