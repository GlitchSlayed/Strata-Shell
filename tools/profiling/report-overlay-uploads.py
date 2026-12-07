#!/usr/bin/env python3
"""Compare settled calendar replays and verify the GLES transfers against frame counters."""
import argparse
import csv
import json
import statistics
from pathlib import Path

from PIL import Image, ImageChops


def compare_pixels(reference, candidate):
    names = {p.name for p in reference.glob("*.png")}
    if not names or names != {p.name for p in candidate.glob("*.png")}:
        raise ValueError(f"capture lists differ or are empty: {reference}, {candidate}")
    for name in sorted(names):
        with Image.open(reference / name) as a, Image.open(candidate / name) as b:
            if a.size != b.size:
                raise ValueError(f"{candidate / name}: output size changed")
            bounds = ImageChops.difference(a.convert("RGB"), b.convert("RGB")).getbbox()
            if bounds:
                raise ValueError(f"{candidate / name}: different pixels within {bounds}")
    return len(names)


def samples(directory, *, count_draws=False):
    replay = json.loads((directory / "samples.json").read_text())
    with (directory / "uploads.csv").open() as file:
        events = []
        draws = []
        for tick, _, _, _, width, height, op, argument in csv.reader(file):
            if op == "image" and int(argument):
                events.append((int(tick), int(width) * int(height) * 4))
            elif op == "sub":
                events.append((int(tick), int(argument) * 4))
            elif count_draws and op in ("draw", "instanced"):
                draws.append(int(tick))
    if count_draws and not draws:
        raise ValueError(f"{directory}: trace contains no GLES draw calls")
    measured = []
    for sample in replay[2:]:
        start, end = sample["start_us"], sample["end_us"]
        frame = sample["frame"]
        transfers = [size for tick, size in events if start <= tick <= end]
        volume = sum(transfers)
        if "overlay_upload_bytes" in frame and (
            int(frame["overlay_upload_bytes"]) != volume or int(frame["overlay_uploads"]) != len(transfers)
        ):
            raise ValueError(f"{directory}, frame {frame['frame_id']}: GLES and frame counters disagree")
        measured.append(dict(
            render_ms=int(frame["render_us"]) / 1000,
            process_cpu_ms=sample["total_cpu_us"] / 1000,
            dispatch_cpu_ms=sample["main_cpu_us"] / 1000,
            observed_ms=(end - start) / 1000,
            pss_mib=sample["pss_kib"] / 1024,
            upload_bytes=volume,
            upload_calls=len(transfers),
            damage_pixels=int(frame["damage_pixels"]),
            repair_pixels=int(frame["repair_pixels"]),
        ))
        if count_draws:
            measured[-1]["draw_calls"] = sum(start <= tick <= end for tick in draws)
    if not measured:
        raise ValueError(f"{directory}: no samples after warmup")
    return [(s["focus"], s["frame"]["output_scale"]) for s in replay], measured


def summarize(rows):
    return dict(samples=len(rows), **{
        key: round(statistics.median(row[key] for row in rows), 3) for key in rows[0]
    })


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--draws", action="store_true", help="count GL draws during each measured key")
    args = parser.parse_args()
    baseline, a = samples(args.reference, count_draws=args.draws)
    candidate, b = samples(args.candidate, count_draws=args.draws)
    if baseline != candidate:
        raise ValueError("selection sequence or output scale differs")
    print(json.dumps(dict(matching_captures=compare_pixels(args.reference, args.candidate),
                          reference=summarize(a), candidate=summarize(b)), indent=2))


if __name__ == "__main__":
    main()
