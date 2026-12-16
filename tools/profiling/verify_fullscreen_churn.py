"""Verify fresh fullscreen PRIME buffers, viewport fallback and release under churn."""
import argparse
import csv
import io
import os
from pathlib import Path
import subprocess
import time

from PIL import Image, ImageChops


def read_submitted(trace):
    with trace.open(newline="") as stream:
        return [row for row in csv.DictReader(stream)
                if row["submitted"] == "1" and row["origin"] == "dispatch"]


def read_route(trace):
    return [row["view"] for row in read_submitted(trace)]


def pattern(stage, size=(1280, 800)):
    # Independent RGB oracle for client-buffer-sync/scanout.rs::paint.
    width, height = size
    red = Image.new("L", (width, height), 41 + 27 * stage)
    green = Image.frombytes("L", red.size, bytes(x % 239 for x in range(width)) * height)
    blue = Image.frombytes("L", red.size, b"".join(bytes([y % 251]) * width for y in range(height)))
    return Image.merge("RGB", (red, green, blue))


def view_geometry(point, raster):
    index = (point - 1) // 3 % 8
    padded = (raster[0] + 17, raster[1] + 23)
    return index, padded[::-1] if index % 2 else padded


def expected_pixels(point, partial=False, view=None):
    if partial:
        image = pattern(0)
        image.paste((241 - point, 127, point), (1243, 771, 1280, 800))
        return image
    if point % 3 == 0:
        return Image.new("RGB", (1280, 800), (241 - point, 127, point))
    if view is not None:
        index, size = view_geometry(point, view)
        orientation = (
            None, Image.Transpose.ROTATE_270, Image.Transpose.ROTATE_180,
            Image.Transpose.ROTATE_90, Image.Transpose.FLIP_LEFT_RIGHT,
            Image.Transpose.TRANSPOSE, Image.Transpose.FLIP_TOP_BOTTOM,
            Image.Transpose.TRANSVERSE,
        )[index]
        image = pattern(point % 7, size)
        if orientation is not None:
            image = image.transpose(orientation)
        return image.crop((7, 11, 1287, 811))
    return pattern(point % 7)


def mixed_pixels(point, units, partial=False, view=None, alias=False, opacity=None):
    expected = expected_pixels(point, partial, view)
    size = (64 * units // 120, 48 * units // 120)
    blue = Image.new("RGB", size, (16, 64, 128))
    # The premultiplied red plane starts at (128, 0, 0, 128). Halving it
    # produces exact UNORM8 values (64, 0, 0, 64), avoiding ambiguous .5 ties.
    red_alpha = 64 if opacity == "half" else 128
    red = Image.new("RGBA", size, (16, 64, 128, 255) if alias else (255, 0, 0, red_alpha))
    pos = ((-8 if point % 2 == 0 else 12) * units // 120, 40 * units // 120)
    if point % 4 and opacity != "clear":
        expected.paste(blue, pos)
    expected.paste(red, (24 * units // 120, 52 * units // 120), red)
    if not point % 4:
        expected.paste(blue, pos)
    return expected


def rotated_pixels(index, raster):
    orientation = (None, Image.Transpose.ROTATE_270,
                   Image.Transpose.ROTATE_180, Image.Transpose.ROTATE_90)[index]
    expected = pattern(index, raster if index % 2 == 0 else raster[::-1])
    if orientation is not None:
        expected = expected.transpose(orientation)
    return expected.crop((0, 0, 1280, 800))


def pixels(capture, point, expected):
    deadline = time.monotonic() + 4
    while True:
        data = subprocess.check_output(["bash", capture], timeout=5)
        with Image.open(io.BytesIO(data)) as image:
            if image.size != expected.size:
                raise ValueError(f"Unexpected host size {image.size}")
            actual = image.convert("RGB")
            bounds = ImageChops.difference(expected, actual).getbbox()
        if not bounds:
            return
        if time.monotonic() >= deadline:
            start = next((x, y)
                         for y in range(bounds[1], bounds[3])
                         for x in range(bounds[0], bounds[2])
                         if actual.getpixel((x, y)) != expected.getpixel((x, y)))
            raise ValueError(f"Frame {point}: wrong RGB at {bounds}: "
                             f"got {actual.getpixel(start)}, expected {expected.getpixel(start)} at {start}")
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
    # size may add raster rows or columns. The sampler must clip the extra
    # texels at the output boundary, not stretch the entire image to fit.
    logical = tuple((pixels * 120 + units - 1) // units for pixels in (1280, 800))
    raster = tuple((v * units + 60) // 120 for v in logical)
    return logical, raster


def check_partial(row, mixed):
    changed = int(row["damage_pixels"])
    repaired = int(row["repair_pixels"])
    patch = 37 * 29
    # At most two 128×96 children at 200%, including old and new footprints.
    limit = patch + (4 * 128 * 128 if mixed else 0)
    if not patch <= changed <= limit or not changed <= repaired <= 1280 * 800:
        raise ValueError(f"Unexpected PRIME damage: {changed} changed, {repaired} repaired")
    return repaired < 1280 * 800


def verify_opacity(p, args, before, direct, route, partial, view, alias):
    for name in ("clear", "restore", "half", "reset"):
        line = p.stdout.readline().strip()
        if line != f"opacity {name}":
            raise ValueError(f"Unexpected opacity response: {line!r}")
        expected = mixed_pixels(1, args.units, partial, view, alias, name)
        pixels(args.capture, name, expected)
        submissions = read_submitted(args.trace)
        if len(submissions) <= before:
            raise ValueError(f"Opacity {name}: no new frame")
        for row in submissions[before:]:
            actual = row["view"] if row["view"].startswith("vulkan-fullscreen-") else None
            if actual != (route if direct else None):
                raise ValueError(f"Opacity {name}: unexpected route {actual}")
            if int(row["client_shm_uploads"]) or int(row["client_shm_upload_bytes"]):
                raise ValueError(f"Opacity {name}: unnecessary texture upload")
        before = len(submissions)
        p.stdin.write("\n")
        p.stdin.flush()
    print(f"Verified XRGB clear/restore and ARGB half/reset opacity without buffer damage ({args.presenter})")
    return before


def run(args, disconnect):
    partial = os.environ.get("STRATA_TEST_PRIME_DAMAGE") == "1"
    repairs = 0
    counts = []
    sampled = 0
    child_mode = os.environ.get("STRATA_TEST_PRIME_CHILDREN", "0")
    alias = child_mode == "alias"
    prime_children = 2 if alias else int(child_mode)
    if prime_children not in (0, 1, 2):
        raise ValueError("Expected zero, one or two PRIME children")
    mixed = prime_children > 0 or os.environ.get("STRATA_TEST_MIXED") == "1"
    opacity = os.environ.get("STRATA_TEST_OPACITY") == "1"
    if opacity and alias:
        raise ValueError("Opacity requires a separate ARGB child")
    if opacity and not mixed:
        raise ValueError("Opacity requires STRATA_TEST_MIXED=1 or a PRIME child")
    route = "vulkan-fullscreen-mixed" if mixed else "vulkan-fullscreen-client"
    if prime_children == 2:
        route = "vulkan-fullscreen-prime-tree"
    before = len(read_route(args.trace))
    cmd = ["timeout", "90s", args.client, "--fullscreen-churn", args.node]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as p:
        try:
            if p.stdout.readline().strip() != "linux-drm-syncobj-v1 advertised: true":
                raise RuntimeError("Missing DRM timeline support")
            logical, raster = geometry(args.units)
            view = raster if os.environ.get("STRATA_TEST_PRIME_VIEW") == "1" else None
            expected = "geometry " + " ".join(map(str, (*logical, *raster, args.units)))
            if os.environ.get("STRATA_TEST_XBGR") == "1":
                expected += " XBGR"
            if prime_children:
                expected += f" children={child_mode}"
            actual = p.stdout.readline().strip()
            if actual != expected:
                raise ValueError(f"Expected {expected}, got {actual}")
            for point in range(1, 37):
                divisor = 2 if not partial and point % 3 == 0 else 1
                source = tuple(v // divisor for v in raster)
                scaled = divisor == 2
                if view is not None and not scaled:
                    _, source = view_geometry(point, view)
                size = " ".join(map(str, source))
                line = p.stdout.readline().strip()
                if line != f"frame {point} {size}":
                    raise ValueError(f"Unexpected frame {point} response: {line!r}")
                expected = (mixed_pixels(point, args.units, partial, view, alias)
                            if mixed else expected_pixels(point, partial, view))
                pixels(args.capture, point, expected)
                submissions = read_submitted(args.trace)
                routes = [row["view"] for row in submissions]
                direct = routes[-1] == route if routes else False
                if partial and direct and point > 1:
                    repairs += check_partial(submissions[-1], mixed)
                if direct and mixed:
                    calls = int(submissions[-1]["client_shm_uploads"])
                    volume = int(submissions[-1]["client_shm_upload_bytes"])
                    if point == 1:
                        width, height = (v * args.units // 120 for v in (64, 48))
                        staged = 2 - prime_children
                        if (calls, volume) != (staged, staged * width * height * 4):
                            raise ValueError(f"Expected exactly {staged} initial child uploads")
                    if point % 3 == 2 and (calls or volume):
                        raise ValueError(f"Frame {point}: unnecessary SHM upload after movement")
                expect_direct = args.presenter == "sampled" and not scaled and not alias
                if (len(routes) <= before or direct != expect_direct
                        or (not direct and routes[-1].startswith("vulkan-fullscreen-"))):
                    raise ValueError(f"Frame {point}: unexpected route {routes[-3:]}")
                sampled += int(direct)
                before = len(routes)
                counts.append(descriptors(args.pid))
                if disconnect and point == 4:
                    p.stdin.close()
                    break
                p.stdin.write("\n")
                p.stdin.flush()
                if point == 1 and opacity:
                    before = verify_opacity(p, args, before, direct, route, partial, view, alias)
            else:
                if partial:
                    if not repairs:
                        raise ValueError("No partial PRIME swapchain repairs")
                    print(f"Partial PRIME repairs: {repairs} of 35 updates")
                for index in range(4):
                    width, height = raster if index % 2 == 0 else raster[::-1]
                    line = p.stdout.readline().strip()
                    if line != f"rotated {index} {width} {height}":
                        raise ValueError(f"Unexpected SHM rotation {index}: {line!r}")
                    pixels(args.capture, 37 + index, rotated_pixels(index, raster))
                    routes = read_route(args.trace)
                    active = routes[-1] if routes and routes[-1].startswith("vulkan-fullscreen-") else None
                    expected = "vulkan-fullscreen-shm" if args.presenter == "sampled" else None
                    if len(routes) <= before or active != expected:
                        raise ValueError(f"Rotation {index}: unexpected route {routes[-3:]}")
                    before = len(routes)
                    p.stdin.write("\n")
                    p.stdin.flush()
                if p.stdout.readline().strip() != "36 releases verified":
                    raise RuntimeError("Final release missing")
            if p.wait(timeout=6) != 0:
                raise RuntimeError("Wayland client failed")
        finally:
            if p.poll() is None:
                p.terminate()
    return counts, sampled


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("client", "node", "capture", "trace"):
        parser.add_argument(name, type=Path)
    parser.add_argument("pid", type=int)
    parser.add_argument("--presenter", choices=("gles", "blit", "sampled"), default="sampled")
    parser.add_argument("--units", type=int, choices=(120, 150, 180, 210, 240), default=120)
    args = parser.parse_args()
    _, interrupted = run(args, disconnect=True)
    counts, complete = run(args, disconnect=False)
    print(f"Fullscreen routes: {interrupted + complete} sampled, {40 - interrupted - complete} composed")
    low, high = check_descriptors(counts)
    print(f"Compositor descriptor range after warm-up: {low} to {high}")
    print(f"Verified 40 fullscreen frames plus 4 SHM rotations at {args.units / 1.2:.0f}%, 36 ordered releases and a fresh client after disconnect")
