#!/usr/bin/env python3
"""Check a nested client’s pointer and touch coordinates against physical test points."""
import argparse
import json
from pathlib import Path
import re


def pair(value):
    x, y = value.split(",")
    return float(x), float(y)


def observations(wire, device, event):
    # libwayland logs use either # or @ between an interface and its object ID.
    messages = re.findall(rf"wl_{device}[#@]\d+\.{event}\(([^()]*)\)", wire)
    return [tuple(map(float, message.rsplit(",", 2)[-2:])) for message in messages]


def verify(wire, scale, origin, start, finish):
    pointer = observations(wire, "pointer", "motion")
    down = observations(wire, "touch", "down")
    move = observations(wire, "touch", "motion")
    if len(pointer) < 2 or not down or not move:
        raise ValueError("expected two pointer motions, a touch down and a touch motion")
    results = {}
    for name, observed, pixel in [
        ("pointer_start", pointer[-2], start), ("pointer_end", pointer[-1], finish),
        ("touch_start", down[-1], start), ("touch_end", move[-1], finish),
    ]:
        expected = [p * 120 / scale - o for p, o in zip(pixel, origin)]
        error = max(abs(a - b) for a, b in zip(expected, observed))
        if error > 1/256 + 1e-8:
            raise ValueError(f"{name} at {pixel}: received {observed}, expected {expected}")
        results[name] = dict(physical=pixel, expected=expected, observed=observed)
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("wire_log", type=Path)
    parser.add_argument("--scale-120", type=int, required=True)
    parser.add_argument("--origin", type=pair, required=True, help="client surface origin in logical output coordinates, X,Y")
    parser.add_argument("--start", type=pair, default=(200, 200))
    parser.add_argument("--end", type=pair, default=(995, 700))
    args = parser.parse_args()
    if args.scale_120 <= 0:
        parser.error("scale must be positive")
    print(json.dumps(verify(args.wire_log.read_text(), args.scale_120, args.origin, args.start, args.end), indent=2))
