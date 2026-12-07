#!/usr/bin/env python3
"""Verify the native damage replay and summarize the counter/rectangle measurements."""
import argparse
import csv
import json
import re
import statistics
from pathlib import Path

from PIL import Image, ImageChops


def read_image(path):
    with Image.open(path) as image:
        return image.convert("RGB")


def check_image(actual, expected, name):
    if actual.size != expected.size or ImageChops.difference(actual, expected).getbbox():
        raise ValueError(f"Pixel mismatch in {name}")


def driver_copies(trace):
    return [tuple(map(int, rect)) for rect in re.findall(
        r"strata_fb_blit:.*?x1=(-?\d+) y1=(-?\d+) x2=(-?\d+) y2=(-?\d+)", trace
    )]


def area(rects):
    return sum((right - left) * (bottom - top) for left, top, right, bottom in rects)


def verify(directory):
    evidence = directory / "results"
    driver = json.loads((evidence / "card.json").read_text())["driver"]
    result = {"driver": driver}
    monitor = directory / "monitor"
    has_monitor = driver != "vkms"
    original = json.loads((evidence / "original.json").read_text())
    for arm in ("control", "clips"):
        folder = evidence / arm
        restored = json.loads((folder / "restored.json").read_text())
        # A kernel object ID can be recycled once its final reference is dropped.
        for states in (original, restored):
            for state in states:
                state.pop("blob", None)
        assert original == restored, "Original plane configuration or damage payload changed"
        if has_monitor:
            check_image(read_image(monitor / f"{arm}-restored.png"),
                        read_image(monitor / "original.png"), arm + " restored monitor")
        with (folder / "kms.csv").open() as trace:
            flips = list(csv.DictReader(trace))
        for row in flips:
            if int(row["damage_blob"]) == 0:
                assert int(row["damage_rects"]) == int(row["damage_clip_pixels"]) == 0
            else:
                assert int(row["damage_planes"]) > 0
                assert int(row["damage_clip_pixels"]) == int(row["damage_pixels"])
            if driver == "vkms":
                assert row["transfer"] == "dmabuf" and int(row["input_fence"]) == 1
        records = json.loads((folder / "receipts.json").read_text())
        assert len(records) == 11
        changed = []
        for record in records:
            stage = record["stage"]
            prefix, group, index = stage.split("-")
            assert prefix == arm
            image = read_image(folder / f"{group}-{index}.png")
            if has_monitor:
                check_image(read_image(monitor / f"{stage}.png"), image, stage + " monitor")
            if arm == "clips":
                check_image(image, read_image(evidence / "control" / f"{group}-{index}.png"), stage)
            if index == "0":
                continue
            head = record["head"]
            rects = [tuple(rect) for rect in head["rects"]]
            row = flips[record["flip_count"] - 1]
            assert int(row["damage_rects"]) == len(rects)
            assert int(row["damage_blob"]) == head["blob"]
            assert int(row["damage_clip_pixels"]) == area(rects)
            previous = read_image(folder / f"{group}-{int(index) - 1}.png")
            diff = ImageChops.difference(previous, image)
            pixels = sum(count for count, color in diff.getcolors(image.width * image.height)
                         if color != (0, 0, 0))
            assert pixels == record["changed_pixels"] == (7200 if group == "paired" else 3600)
            if arm == "clips" and head["supported"]:
                assert area(rects) == pixels
                for rect in rects:
                    diff.paste((0, 0, 0), rect)
                assert diff.getbbox() is None, stage
            else:
                assert not rects
            if driver == "cirrus":
                copied = driver_copies((folder / f"{group}-{index}-kernel.txt").read_text())
                assert copied == (rects or [(0, 0, image.width, image.height)]), stage
                assert area(copied) == record["driver_blit_pixels"]
            changed.append((record, row))
        assert len(changed) == 9
        result[arm] = {
            "frames": len(changed),
            "changed_pixels": sum(record["changed_pixels"] for record, _ in changed),
            "kms_clip_pixels": sum(int(row["damage_clip_pixels"]) for _, row in changed),
            "kms_blobs_created": sum(int(row["damage_blob_created"]) for _, row in changed),
            "flip_us_median": statistics.median(int(row["commit_to_flip_us"]) for _, row in changed),
            "transfer_us_median": statistics.median(int(row["transfer_us"]) for _, row in changed),
            "process_cpu_ticks_median": statistics.median(record["cpu_ticks"] for record, _ in changed),
        }
        if driver == "cirrus":
            result[arm]["driver_copy_pixels"] = sum(record["driver_blit_pixels"] for record, _ in changed)
        if "pss_kib" in changed[0][0]:
            result[arm]["pss_kib_median"] = statistics.median(record["pss_kib"] for record, _ in changed)
            result[arm]["peak_rss_kib"] = max(record["peak_rss_kib"] for record, _ in changed)
    if driver == "virtio_gpu":
        # The first resource on the serial log drives fbcon. Each shell launch
        # subsequently allocates a pair of private scanout resources.
        flushes = re.findall(r"virtio_gpu_cmd_res_flush res (0x[0-9a-f]+), w (\d+), h (\d+), x (\d+), y (\d+)",
                             (directory / "qemu.log").read_text())
        assert flushes
        scanout = [v for v in flushes if v[0] != flushes[0][0]]
        assert len({v[0] for v in scanout}) == 4
        for _, w, h, x, y in scanout:
            assert tuple(map(int, (w, h, x, y))) == (*image.size, 0, 0)
        result["full_scanout_resource_flushes"] = len(scanout)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("captures", type=Path, nargs="+", help="capture directories with results/ and monitor/")
    args = parser.parse_args()
    print(json.dumps([verify(directory) for directory in args.captures], indent=2))
