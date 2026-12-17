"""Verify fresh fullscreen PRIME buffers, viewport filtering and release under churn."""
import argparse
import csv
import io
import math
import os
from pathlib import Path
import subprocess
import time

from PIL import Image, ImageChops

from verify_client_geometry import pattern
from verify_solid_layers import ROUTES, SOURCES, check_solid, solid_frame


def read_submitted(trace):
    with trace.open(newline="") as stream:
        return [row for row in csv.DictReader(stream)
                if row["submitted"] == "1" and row["origin"] == "dispatch"]


def read_route(trace):
    return [row["view"] for row in read_submitted(trace)]


def view_geometry(point, raster):
    group = (point - 1) // 3
    index = group % 8
    w, h = raster
    if point % 3:
        padded = w + 17, h + 23
    elif group < 8:
        padded = w // 2 + 6, h // 2 + 8
    else:
        padded = (w if index % 2 else 2 * w) + 6, 2 * h + 8
    return index, padded[::-1] if index % 2 else padded


def filtered_pattern(point, size):
    w, h = size
    red = Image.new("L", size, 241 - point)
    green = Image.frombytes("L", size, bytes(8 * (x % 31) for x in range(w)) * h)
    blue = Image.frombytes("L", size, b"".join(bytes([8 * (y % 29)]) * w for y in range(h)))
    return Image.merge("RGB", (red, green, blue))


def expected_pixels(point, partial=False, view=None):
    if partial:
        image = pattern(0)
        image.paste((241 - point, 127, point), (1243, 771, 1280, 800))
        return image
    if view is not None:
        index, size = view_geometry(point, view)
        orientation = (
            None, Image.Transpose.ROTATE_270, Image.Transpose.ROTATE_180,
            Image.Transpose.ROTATE_90, Image.Transpose.FLIP_LEFT_RIGHT,
            Image.Transpose.TRANSPOSE, Image.Transpose.FLIP_TOP_BOTTOM,
            Image.Transpose.TRANSVERSE,
        )[index]
        image = pattern(point % 7, size) if point % 3 else filtered_pattern(point, size)
        if orientation is not None:
            image = image.transpose(orientation)
        if point % 3:
            return image.crop((7, 11, 1287, 811))
        # At exactly 2:1 reduction a linear sample averages two adjacent texels per reduced axis.
        # At 1:2, the quarter-texel source origin puts every other pixel on a
        # texel center. Evaluate only visible pixels, not the rounded overhang.
        if point <= 24:
            return image.resize((1280, 800), Image.Resampling.BILINEAR,
                                box=(2.25, 3.25, 642.25, 403.25))
        right = 1282 if index % 2 else 2562
        return image.resize((1280, 800), Image.Resampling.BOX, box=(2, 3, right, 1603))
    if point % 3 == 0:
        return Image.new("RGB", (1280, 800), (241 - point, 127, point))
    return pattern(point % 7)


def mixed_pixels(point, units, partial=False, view=None, alias=False, opacity=None, blended=False):
    expected = expected_pixels(point, partial, view)
    size = (64 * units // 120, 48 * units // 120)
    blue = Image.new("RGB", size, (16, 64, 128))
    # The premultiplied red plane starts at (128, 0, 0, 128). Halving it
    # produces exact UNORM8 values (64, 0, 0, 64), avoiding ambiguous .5 ties.
    red_alpha = 64 if opacity == "half" else 128
    red = Image.new("RGBA", size, (16, 64, 128, 255) if alias else (255, 0, 0, red_alpha))
    pos = ((-8 if point % 2 == 0 else 12) * units // 120, 40 * units // 120)
    if blended:
        # The producer quantizes straight gradient channels to premultiplied
        # half intensity. Blend the lower tile into that quantized result.
        expected = expected.point(lambda byte: (byte + 1) // 2)
        if point % 4 and opacity != "clear":
            behind = Image.new("RGB", expected.size)
            behind.paste(Image.new("RGB", size, (8, 32, 64)), pos)
            expected = ImageChops.add(expected, behind)
    elif point % 4 and opacity != "clear":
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


def night_light_reference(image):
    # Same calibrated endpoints as the shell, evaluated independently on the
    # final composite. Adjusting each translucent layer first changes rounding.
    green = lambda t: 99.4708 * math.log(t) - 161.1196
    blue = lambda t: 138.5177 * math.log(t - 10) - 305.0448
    gains = (1, green(40) / green(65), blue(40) / blue(65))
    return image.point([round(value * gain) for gain in gains for value in range(256)])


def pixels(capture, point, expected, night_light=False):
    if night_light:
        expected = night_light_reference(expected)
    deadline = time.monotonic() + 4
    while True:
        data = subprocess.check_output(["bash", capture], timeout=5)
        with Image.open(io.BytesIO(data)) as image:
            if image.size != expected.size:
                raise ValueError(f"Unexpected host size {image.size}")
            actual = image.convert("RGB")
            difference = ImageChops.difference(expected, actual)
            if night_light:
                # The hardware blend may round either way on UNORM targets.
                difference = difference.point(list(range(256)) + [max(0, v - 1) for v in range(256)] * 2)
            bounds = difference.getbbox()
        if not bounds:
            return
        if time.monotonic() >= deadline:
            start = next((x, y)
                         for y in range(bounds[1], bounds[3])
                         for x in range(bounds[0], bounds[2])
                         if any(difference.getpixel((x, y))))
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
    # Each ordinary cycle presents two aligned buffers and a scaled buffer.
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


def filtered_edits(raster):
    image = filtered_pattern(49, raster)
    w, h = raster
    # Patches use raw buffer coordinates. Damage includes a one-texel filter
    # footprint projected into visible output pixels, never into the upload.
    patches = {
        2: ((15, 11, 23, 17), 20 * 17),
        3: ((1, 30, 2, 38), 2 * 21),
        6: ((28, 18, 35, 23), 14 * 19),
        8: ((33, h - 21, 37, h - 15), 16 * 13),
    }
    for step in range(10):
        upload, damage = (w * h * 4 if step == 0 else 0), 1280 * 800
        if step in patches:
            (x, y, right, bottom), damage = patches[step]
            image.paste((16 * step, 64, 32), (x, y, right, bottom))
            upload = (right - x) * (bottom - y) * 4
        if step in (0, 4, 9):
            expected = image.crop((0, 0, 1280, 800))
        else:
            oriented = image
            if step in (5, 6):
                oriented = image.transpose(Image.Transpose.TRANSPOSE)
            elif step in (7, 8):
                oriented = image.transpose(Image.Transpose.ROTATE_270)
            expected = oriented.resize((1280, 800), Image.Resampling.BILINEAR,
                                       box=(2, 3.25, 642, 403.25))
        yield step, expected, upload, damage


def verify_filtered(p, args, before, raster):
    sampled = args.presenter == "sampled"
    for step, expected, upload, damage in filtered_edits(raster):
        line = p.stdout.readline().strip()
        if line != f"filtered {step}":
            raise ValueError(f"Unexpected filtered damage response: {line!r}")
        pixels(args.capture, f"filtered {step}", expected, args.night_light)
        rows = read_submitted(args.trace)
        if len(rows) <= before:
            raise ValueError(f"Filtered {step}: no redraw")
        row = rows[-1]
        route = row["view"] if row["view"].startswith("vulkan-fullscreen-") else None
        if route != ("vulkan-fullscreen-shm" if sampled else None):
            raise ValueError(f"Filtered {step}: unexpected route {route}")
        if sampled:
            metrics = tuple(int(row[key]) for key in (
                "client_shm_uploads", "client_shm_upload_bytes", "damage_pixels"))
            if metrics != (int(upload > 0), upload, damage):
                raise ValueError(f"Filtered {step}: got {metrics}, expected upload={upload}, damage={damage}")
        before = len(rows)
        p.stdin.write("\n")
        p.stdin.flush()
    print(f"Verified 10 filtered SHM frames, including outside-crop damage ({args.presenter})")
    return before


def verify_opacity(p, args, before, direct, route, partial, view, alias, blended):
    for name in ("clear", "restore", "half", "reset"):
        line = p.stdout.readline().strip()
        if line != f"opacity {name}":
            raise ValueError(f"Unexpected opacity response: {line!r}")
        expected = mixed_pixels(1, args.units, partial, view, alias, name, blended)
        pixels(args.capture, name, expected, args.night_light)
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


def verify_solids(p, args, before, logical):
    for stage, source in enumerate(SOURCES, 59):
        line = p.stdout.readline().strip()
        if line != f"fullscreen {source} {logical[0]} {logical[1]}":
            raise ValueError(f"Unexpected solid frame {stage}: {line!r}")
        pixels(args.capture, f"solid {stage}", solid_frame(stage, args.units), args.night_light)
        rows = read_submitted(args.trace)
        if len(rows) <= before:
            raise ValueError(f"Solid {stage}: no redraw")
        row = rows[-1]
        route = row["view"] if row["view"].startswith("vulkan-fullscreen-") else None
        expected = ROUTES.get(source) if args.presenter == "sampled" else None
        if route != expected:
            raise ValueError(f"Solid {stage}: unexpected route {route}")
        if args.presenter == "sampled":
            check_solid(stage, row, args.units)
        before = len(rows)
        p.stdin.write("\n")
        p.stdin.flush()
    print(f"Verified {len(SOURCES)} solid-color and window-geometry frames at {args.units}/120 ({args.presenter})")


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
    blended = os.environ.get("STRATA_TEST_ARGB") == "blend"
    if blended:
        if not mixed or alias:
            raise ValueError("A blended ARGB root needs distinct overlay and underlay")
        route = "vulkan-fullscreen-blended"
    before = len(read_route(args.trace))
    cmd = ["timeout", "90s", args.client, "--fullscreen-churn", args.node]
    env = dict(os.environ, STRATA_TEST_PRESENTER=args.presenter)
    if args.session_lock:
        if opacity:
            raise ValueError("Test session locking separately from opacity edits")
        env["STRATA_TEST_PENDING_LOCK"] = "1"
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=env) as p:
        try:
            if p.stdout.readline().strip() != "linux-drm-syncobj-v1 advertised: true":
                raise RuntimeError("Missing DRM timeline support")
            logical, raster = geometry(args.units)
            view = raster if os.environ.get("STRATA_TEST_PRIME_VIEW") == "1" else None
            expected = "geometry " + " ".join(map(str, (*logical, *raster, args.units)))
            xbgr = os.environ.get("STRATA_TEST_XBGR") == "1"
            if blended:
                expected += " ABGR-blend" if xbgr else " ARGB-blend"
            elif xbgr:
                expected += " XBGR"
            elif os.environ.get("STRATA_TEST_ARGB") == "1":
                expected += " ARGB"
            if prime_children:
                expected += f" children={child_mode}"
            actual = p.stdout.readline().strip()
            if actual != expected:
                raise ValueError(f"Expected {expected}, got {actual}")
            for point in range(1, 37):
                divisor = 2 if not partial and point % 3 == 0 else 1
                source = tuple(v // divisor for v in raster)
                if view is not None:
                    _, source = view_geometry(point, view)
                size = " ".join(map(str, source))
                line = p.stdout.readline().strip()
                if line != f"frame {point} {size}":
                    raise ValueError(f"Unexpected frame {point} response: {line!r}")
                expected = (mixed_pixels(point, args.units, partial, view, alias, blended=blended)
                            if mixed else expected_pixels(point, partial, view))
                pixels(args.capture, point, expected, args.night_light)
                submissions = read_submitted(args.trace)
                routes = [row["view"] for row in submissions]
                direct = routes[-1] == route if routes else False
                resumed = args.session_lock and point in (2, 3)
                if resumed and direct:
                    from verify_nested_lock import verify_full_resume
                    verify_full_resume(submissions[before:], route)
                elif partial and direct and point > 1:
                    repairs += check_partial(submissions[-1], mixed)
                if direct and mixed:
                    # Unlock may be followed immediately by another dispatch
                    # of the same client. Only the first one rebuilds the cache.
                    metrics = submissions[before] if resumed else submissions[-1]
                    calls = int(metrics["client_shm_uploads"])
                    volume = int(metrics["client_shm_upload_bytes"])
                    if point == 1 or resumed:
                        width, height = (v * args.units // 120 for v in (64, 48))
                        staged = 2 - prime_children
                        if (calls, volume) != (staged, staged * width * height * 4):
                            raise ValueError(f"Frame {point}: expected {staged} initial child uploads, got {calls} ({volume} bytes)")
                    elif point % 3 == 2 and (calls or volume):
                        raise ValueError(f"Frame {point}: unnecessary SHM upload after movement")
                expect_direct = args.presenter == "sampled" and not alias
                if (len(routes) <= before or direct != expect_direct
                        or (not direct and routes[-1].startswith("vulkan-fullscreen-"))):
                    raise ValueError(f"Frame {point}: unexpected route {routes[-3:]}")
                sampled += int(direct)
                before = len(routes)
                counts.append(descriptors(args.pid))
                if disconnect and point == 4:
                    p.stdin.close()
                    break
                if args.session_lock and point == 1:
                    from verify_nested_lock import pause_client
                    before, saved = pause_client(p, args, read_submitted)
                    continue
                if args.session_lock and point == 2:
                    from verify_nested_lock import capture_resumed
                    before = capture_resumed(args, saved, expected, read_submitted)
                p.stdin.write("\n")
                p.stdin.flush()
                if point == 1 and opacity:
                    before = verify_opacity(p, args, before, direct, route, partial, view, alias, blended)
            else:
                # Other presenters and aliased trees deliberately use the GLES path.
                if partial and expect_direct:
                    if not repairs:
                        raise ValueError("No partial PRIME swapchain repairs")
                    print(f"Partial PRIME repairs: {repairs} of {35 - 2 * int(args.session_lock)} updates")
                for index in range(4):
                    width, height = raster if index % 2 == 0 else raster[::-1]
                    line = p.stdout.readline().strip()
                    if line != f"rotated {index} {width} {height}":
                        raise ValueError(f"Unexpected SHM rotation {index}: {line!r}")
                    pixels(args.capture, 37 + index, rotated_pixels(index, raster), args.night_light)
                    routes = read_route(args.trace)
                    active = routes[-1] if routes and routes[-1].startswith("vulkan-fullscreen-") else None
                    expected = "vulkan-fullscreen-shm" if args.presenter == "sampled" else None
                    if len(routes) <= before or active != expected:
                        raise ValueError(f"Rotation {index}: unexpected route {routes[-3:]}")
                    before = len(routes)
                    p.stdin.write("\n")
                    p.stdin.flush()
                if view is not None:
                    before = verify_filtered(p, args, before, raster)
                if os.environ.get("STRATA_TEST_SOLIDS") == "1":
                    verify_solids(p, args, before, logical)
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
    parser.add_argument("--session-lock", action="store_true")
    parser.add_argument("--night-light", action="store_true")
    args = parser.parse_args()
    _, interrupted = run(args, disconnect=True)
    counts, complete = run(args, disconnect=False)
    print(f"Fullscreen routes: {interrupted + complete} sampled, {40 - interrupted - complete} composed")
    low, high = check_descriptors(counts)
    print(f"Compositor descriptor range after warm-up: {low} to {high}")
    print(f"Verified 40 fullscreen frames plus 4 SHM rotations at {args.units / 1.2:.0f}%, 36 ordered releases and a fresh client after disconnect")
