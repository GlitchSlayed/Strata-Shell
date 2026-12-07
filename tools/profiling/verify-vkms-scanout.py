#!/usr/bin/env python3
"""Verify the scanout-client workload against independent DRM primary-plane captures."""
import argparse
import csv
import json
import select
import shutil
import subprocess
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw


def collect(directory, card, client, reader, trace):
    directory.mkdir(exist_ok=False, parents=True)
    counts = []
    with subprocess.Popen([client, "--scanout-card", card], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, bufsize=0) as process:
        try:
            for stage in range(8):
                while True:
                    if not select.select([process.stdout], [], [], 60)[0]:
                        raise TimeoutError(f"timed out waiting for frame {stage}")
                    line = process.stdout.readline()
                    if line.startswith(f"frame {stage} ".encode()):
                        break
                    if not line:
                        raise RuntimeError(f"client exited before frame {stage}")
                with (directory / f"frame-{stage}.ppm").open("xb") as image:
                    subprocess.run([reader, card], stdout=image, check=True, timeout=30)
                with trace.open() as current:
                    counts.append(sum(1 for _ in csv.DictReader(current)))
                process.stdin.write(b"\n")
            if process.wait(timeout=60):
                raise RuntimeError("client attachment-release check failed")
        finally:
            if process.poll() is None:
                process.kill()
    shutil.copyfile(trace, directory / "kms.csv")
    (directory / "observed-flips.txt").write_text("".join(f"{n}\n" for n in counts))


def verify(directory, compose_only=False):
    frames = sorted(directory.glob("frame-*.ppm"))
    if len(frames) != 8:
        raise ValueError("expected frame-0.ppm through frame-7.ppm")
    flips = list(csv.DictReader((directory / "kms.csv").open()))
    with (directory / "observed-flips.txt").open() as f:
        counts = [int(n) for n in f.read().split()]
    if len(counts) != len(frames) or not all(0 < n <= len(flips) for n in counts):
        raise ValueError("expected the number of confirmed flips at each capture")
    receipts = []
    for index, (base, direct) in enumerate(zip([0, 0, 2, 3, 4, 4, 4, 7],
                                                [True, True, True, False, True, False, True, False])):
        with Image.open(directory / f"frame-{index}.ppm") as source:
            actual = source.convert("RGB")
        width, height = actual.size
        r = Image.new("L", actual.size, 41 + base * 27)
        g = Image.frombytes("L", (width, 1), bytes(x % 239 for x in range(width))).resize(actual.size, Image.Resampling.NEAREST)
        b = Image.frombytes("L", (1, height), bytes(y % 251 for y in range(height))).resize(actual.size, Image.Resampling.NEAREST)
        expected = Image.merge("RGB", (r, g, b))
        if index == 5:
            ImageDraw.Draw(expected).rectangle((37, 61, 100, 92), fill=(249, 115, 32))
        difference = ImageChops.difference(actual, expected).getbbox()
        if difference:
            raise ValueError(f"frame {index} differs inside {difference}")
        flip = flips[counts[index] - 1]
        direct = direct and not compose_only
        if (flip["transfer"] == "direct") != direct:
            raise ValueError(f"frame {index} used {flip['transfer']}")
        if index == 1 and direct and counts[index] != counts[0]:
            raise ValueError("callback-only commit submitted an extra flip")
        if direct and (int(flip["repair_pixels"]) or int(flip["damage_pixels"])):
            raise ValueError(f"frame {index} recorded compositor drawing on the direct path")
        actual.save(directory / f"frame-{index}.png")
        receipts.append({"frame": index, "matched_pixels": width * height, "transfer": flip["transfer"],
                         "sequence": int(flip["sequence"]), "input_fence": int(flip["input_fence"])})
    return receipts


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--compose-only", action="store_true", help="verify a composited control recording")
    parser.add_argument("--card", type=Path, help="collect a new run on a dedicated VKMS card")
    parser.add_argument("--client", type=Path)
    parser.add_argument("--reader", type=Path)
    parser.add_argument("--kms-trace", type=Path)
    args = parser.parse_args()
    options = [args.card, args.client, args.reader, args.kms_trace]
    if any(options):
        if not all(options):
            parser.error("collection requires --card, --client, --reader and --kms-trace")
        collect(args.directory, *options)
    print(json.dumps(verify(args.directory, args.compose_only), indent=2))
