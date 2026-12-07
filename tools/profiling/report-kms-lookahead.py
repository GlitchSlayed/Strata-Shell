#!/usr/bin/env python3
"""Check the native burst capture and compare preparation against DRM event time."""
import argparse
import csv
import json
import statistics
from pathlib import Path

from PIL import Image, ImageChops


def image(path):
    with Image.open(path) as capture:
        return capture.convert("RGB")


def check(directory):
    receipts = json.loads((directory / "receipts.json").read_text())
    with (directory / "kms.csv").open() as trace:
        flips = list(csv.DictReader(trace))
    reference = [image(directory / f"0-{index}.png") for index in range(4)]
    for left, right in zip(reference, reference[1:]):
        difference = ImageChops.difference(left, right)
        colors = difference.getcolors(left.width * left.height)
        assert sum(count for count, rgb in colors if rgb != (0, 0, 0)) == 3600
    bursts = [r for r in receipts if r["group"] == "--burst"]
    assert len(bursts) >= 2
    for i, record in enumerate(bursts):
        assert record["frame"] == i * 7
        capture = image(directory / f"1-{i}.png")
        assert capture.size == reference[0].size
        assert not ImageChops.difference(capture, reference[record["frame"] % 4]).getbbox()
        assert record["sequence"] == int(flips[record["flips"] - 1]["sequence"])
        if i:
            assert record["flips"] > bursts[i - 1]["flips"]
    callback_times = []
    for group, length in enumerate((len([r for r in receipts if r["group"] == "--wait-frame"]), bursts[-1]["frame"] + 1)):
        with (directory / f"callbacks-{group}.csv").open() as trace:
            callbacks = list(csv.DictReader(trace))
        assert [int(r["frame"]) for r in callbacks] == list(range(length))
        times = [int(r["callback_us"]) for r in callbacks]
        assert times == sorted(times)
        assert all(int(r["prepare_us"]) <= int(r["callback_us"]) for r in callbacks)
        if group:
            callback_times = times
    intervals = []
    observer_lag = []
    released_before_next_flip = 0
    observed = []
    controllers = None
    last_sequences = {}
    for index, row in enumerate(flips):
        assert row["transfer"] == "dmabuf" and row["input_fence"] == "1"
        events = [(int(row["crtc"]), int(row["sequence"]), int(row["event_us"]))]
        events.extend(tuple(map(int, entry.split(":"))) for entry in row["mirror_events"].split("|") if entry)
        ids = {crtc for crtc, _, _ in events}
        if controllers is None:
            controllers = ids
        assert ids == controllers and len(events) == len(ids)
        for crtc, sequence, _ in events:
            assert sequence > last_sequences.get(crtc, -1)
            last_sequences[crtc] = sequence
        prepared = int(row["lookahead_us"])
        if prepared:
            intervals.append(prepared)
            start = int(row["lookahead_start_us"])
            if start:
                last_flip = max(timestamp for _, _, timestamp in events)
                overlap = min(prepared, max(last_flip - start, 0))
                observed.append(overlap)
                arrival = int(row["event_observed_us"])
                if overlap:
                    observer_lag.append(max(0, arrival - last_flip))
                    if index + 1 < len(flips):
                        next_event = int(flips[index + 1]["event_us"])
                        released_before_next_flip += any(arrival <= t < next_event for t in callback_times)
    if directory.name.startswith(("serial", "off", "fallback")):
        assert not intervals
        assert "strata-kms-flip" not in json.loads((directory / "threads-1.json").read_text())
    elif any(observed):
        assert "strata-kms-flip" in json.loads((directory / "threads-1.json").read_text())
    if directory.name == "fallback":
        assert "Using synchronous KMS presentation: Resource temporarily unavailable" in (directory / "server.log").read_text()
    if directory.name == "live":
        def preparations(begin, end):
            return sum(int(r["lookahead_us"]) > 0 for r in flips[bursts[begin]["flips"]:bursts[end]["flips"]])
        assert preparations(0, 2) > 0
        assert preparations(2, 4) == 0
        assert preparations(4, 6) > 0
    workload = bursts[1:]
    return {
        "size": reference[0].size,
        "crtcs": len(controllers),
        "flips": len(flips),
        "burst_callbacks": workload[-1]["frame"],
        "burst_callback_ms_median": statistics.median(r["callback_ms"] for r in workload),
        "burst_cpu_ticks_median": statistics.median(r["ticks"] for r in workload),
        "pss_kib_median": statistics.median(r["pss_kib"] for r in workload),
        "frames_prepared_ahead": len(intervals),
        "frames_with_kernel_confirmed_overlap": sum(duration > 0 for duration in observed),
        "kernel_overlap_us_total": sum(observed),
        "kernel_overlap_us_max": max(observed, default=0),
        "overlapped_flips_with_client_callback_before_next_event": released_before_next_flip,
        "overlapped_event_to_observation_us_max": max(observer_lag, default=0),
        "flip_wait_us_median": statistics.median(int(r["flip_wait_us"]) for r in flips),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directories", type=Path, nargs="+", help="individual captured workload directories")
    parser.add_argument("--same-pixels", action="store_true", help="also compare the PNGs between runs of the same scene and mode")
    args = parser.parse_args()
    summary = {str(path): check(path) for path in args.directories}
    if args.same_pixels:
        reference = args.directories[0]
        names = sorted(p.name for p in reference.glob("*.png"))
        for path in args.directories[1:]:
            assert names == sorted(p.name for p in path.glob("*.png"))
            for name in names:
                expected, actual = image(reference / name), image(path / name)
                assert expected.size == actual.size
                assert not ImageChops.difference(expected, actual).getbbox(), (name, path)
    print(json.dumps(summary, indent=2))
