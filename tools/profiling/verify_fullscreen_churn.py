"""Verify fresh fullscreen PRIME buffers, viewport fallback and release under churn."""
import argparse
import csv
import io
from pathlib import Path
import subprocess
import time

from PIL import Image, ImageChops


def read_route(trace):
    with trace.open(newline="") as stream:
        return [row["view"] for row in csv.DictReader(stream)
                if row["submitted"] == "1" and row["origin"] == "dispatch"]


def pixels(capture, point):
    color = (241 - point, 127, point)
    expected = Image.new("RGB", (1280, 800), color)
    deadline = time.monotonic() + 4
    while True:
        data = subprocess.check_output(["bash", capture], timeout=5)
        with Image.open(io.BytesIO(data)) as image:
            if image.size != expected.size:
                raise ValueError(f"Unexpected host size {image.size}")
            bounds = ImageChops.difference(expected, image.convert("RGB")).getbbox()
        if not bounds:
            return
        if time.monotonic() >= deadline:
            raise ValueError(f"Frame {point}: wrong RGB at {bounds}, wanted {color}")
        time.sleep(0.05)


def descriptors(pid):
    # Count only descriptors of the test compositor we spawned. Do not follow
    # symlinks or inspect the user's own session.
    return sum(1 for _ in (Path("/proc") / str(pid) / "fd").iterdir())


def check_descriptors(counts):
    if len(counts) != 36:
        raise ValueError("Expected 36 descriptor counts")
    # Each complete cycle presents two direct buffers and one scaled buffer.
    # Ignore the first warm-up cycle. Check for persistent growth, not a
    # machine-specific descriptor limit or a claim that all leaks are absent.
    floors = [min(counts[i:i + 3]) for i in range(3, 36, 3)]
    if all(b > a for a, b in zip(floors, floors[1:])):
        raise ValueError(f"Compositor descriptors grew each cycle: {floors}")
    return min(counts[3:]), max(counts[3:])


def geometry(units):
    # Fullscreen configure rounds up to logical pixels. Rendering that logical
    # size may add a raster row or column. An overhang may not use the direct
    # full-image sampler because it would rescale a different source area.
    logical = tuple((pixels * 120 + units - 1) // units for pixels in (1280, 800))
    raster = tuple((v * units + 60) // 120 for v in logical)
    return logical, raster


def run(args, disconnect):
    counts = []
    before = len(read_route(args.trace))
    cmd = ["timeout", "90s", args.client, "--fullscreen-churn", args.node]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as p:
        try:
            if p.stdout.readline().strip() != "linux-drm-syncobj-v1 advertised: true":
                raise RuntimeError("Missing DRM timeline support")
            logical, raster = geometry(args.units)
            expected = "geometry " + " ".join(map(str, (*logical, *raster, args.units)))
            actual = p.stdout.readline().strip()
            if actual != expected:
                raise ValueError(f"Expected {expected}, got {actual}")
            for point in range(1, 37):
                divisor = 2 if point % 3 == 0 else 1
                source = tuple(v // divisor for v in raster)
                scaled = source != (1280, 800)
                size = " ".join(map(str, source))
                line = p.stdout.readline().strip()
                if line != f"frame {point} {size}":
                    raise ValueError(f"Unexpected frame {point} response: {line!r}")
                pixels(args.capture, point)
                routes = read_route(args.trace)
                if len(routes) <= before or (routes[-1] == "vulkan-fullscreen-client") == scaled:
                    raise ValueError(f"Frame {point}: unexpected route {routes[-3:]}")
                before = len(routes)
                counts.append(descriptors(args.pid))
                if disconnect and point == 4:
                    p.stdin.close()
                    break
                p.stdin.write("\n")
                p.stdin.flush()
            else:
                if p.stdout.readline().strip() != "36 releases verified":
                    raise RuntimeError("Final release missing")
            if p.wait(timeout=6) != 0:
                raise RuntimeError("Wayland client failed")
        finally:
            if p.poll() is None:
                p.terminate()
    return counts


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("client", "node", "capture", "trace"):
        parser.add_argument(name, type=Path)
    parser.add_argument("pid", type=int)
    parser.add_argument("--units", type=int, choices=(120, 150, 180, 210, 240), default=120)
    args = parser.parse_args()
    run(args, disconnect=True)
    counts = run(args, disconnect=False)
    low, high = check_descriptors(counts)
    print(f"Compositor descriptor range after warm-up: {low} to {high}")
    print(f"Verified 40 fullscreen frames at {args.units / 1.2:.0f}%, 36 ordered releases and a fresh client after disconnect")
