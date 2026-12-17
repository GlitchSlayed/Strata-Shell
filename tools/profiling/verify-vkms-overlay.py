#!/usr/bin/env python3
"""Replay a synchronized Wayland subsurface and verify the actual VKMS plane stack."""
import argparse
import csv
import io
import json
import os
from pathlib import Path
import re
import select
import subprocess
import tempfile
import zlib

from PIL import Image, ImageChops


COMPOSED_ROUTES = {"dmabuf", "vulkan-dmabuf", "vulkan-client", "readback"}


def pattern(size, red):
    w, h = size
    green = Image.frombytes("L", (w, 1), bytes(x % 239 for x in range(w)))
    blue = Image.frombytes("L", (1, h), bytes(y % 251 for y in range(h)))
    return Image.merge("RGB", (Image.new("L", size, red),
                               green.resize(size, Image.Resampling.NEAREST),
                               blue.resize(size, Image.Resampling.NEAREST)))


def device_pixels(value, scale):
    magnitude = (abs(value) * scale + 60) // 120
    return -magnitude if value < 0 else magnitude


def patch_rect(stage, scale, corner=None, size=None):
    x,y = (37, 61) if stage <= 2 else (-12, 37) if stage == 10 else (119, 87)
    if stage == 10 and corner == "top-left":
        x,y = -12,-8
    elif stage == 10 and corner == "bottom-right":
        logical_width, logical_height = ((v * 120 + scale - 1) // scale for v in size)
        x, y = logical_width - 17, logical_height - 11
    w,h = (192, 96) if stage == 6 else (96, 48)
    left,top = device_pixels(x, scale), device_pixels(y, scale)
    return (left,top), (device_pixels(x+w, scale)-left, device_pixels(y+h, scale)-top)


def source_rect(plane):
    # The test accepts only integral source pixels with one-to-one KMS sampling.
    match = re.fullmatch(r"(\d+)\.0+x(\d+)\.0+\+(\d+)\.0+\+(\d+)\.0+", plane["source"])
    if not match:
        raise ValueError(f"unexpected sampling rectangle {plane['source']}")
    return tuple(map(int, match.groups()))


def sampled_plane(image, plane):
    w,h,x,y = source_rect(plane)
    assert [w,h] == plane['rect'][:2] and x+w <= image.width and y+h <= image.height
    return image.crop((x,y,x+w,y+h))


def patch_image(stage, extent, corner):
    if stage < 4 or (stage == 10 and corner):
        return pattern(extent, 149)
    return Image.new("RGB", extent, (249, 115, 32))


def reference(stage, size, scale=120, corner=None):
    full = pattern(size, 41 if stage < 5 else 122)
    if stage in (0, 8, 11):
        return full
    pos, extent = patch_rect(stage, scale, corner, size)
    layer = patch_image(stage, extent, corner)
    full.paste(layer, pos)
    return full


def check_overlay_sample(stage, size, scale, corner, plane, sample):
    (left, top), (width, height) = patch_rect(stage, scale, corner, size)
    x, y = max(0, left), max(0, top)
    w = min(size[0], left + width) - x
    h = min(size[1], top + height) - y
    assert plane["rect"] == [w, h, x, y]
    sx, sy = x - left, y - top
    assert source_rect(plane) == (w, h, sx, sy)
    expected = patch_image(stage, (width, height), corner).crop((sx, sy, sx + w, sy + h))
    assert ImageChops.difference(sample, expected).getbbox() is None


def scanout_route(stage, overlays, composed):
    if not composed:
        if stage in (0, 8, 11):
            return "direct"
        if overlays and stage in (1, 2, 3, 4, 5, 7, 9, 10):
            return "overlay"
    return None


def next_command(stage, corner):
    return f"clip {corner}\n".encode() if stage == 9 and corner else b"\n"


def reference_crc(rgb):
    # VKMS feeds little-endian u16 A,R,G,B rows into crc32_le with seed zero.
    n = rgb.width * rgb.height
    pixels = bytearray(8 * n)
    for channel, data in enumerate([b'\xff' * n, *(c.tobytes() for c in rgb.split())]):
        pixels[2 * channel::8] = data
        pixels[2 * channel + 1::8] = data
    return f"{zlib.crc32(pixels, 0xffffffff) ^ 0xffffffff:08x}"


def kernel_crc(debugfs, controller=None):
    directory = debugfs / controller / "crc" if controller else next(debugfs.glob("crtc-*/crc"))
    (directory / "control").write_text("auto\n")
    # Opening data starts sampling. Closing it stops the CRC source.
    fd = os.open(directory / "data", os.O_RDONLY | os.O_NONBLOCK)
    try:
        if not select.select([fd], [], [], 30)[0]:
            raise TimeoutError("no VKMS CRTC CRC")
        value = os.read(fd, 4096).splitlines()[0].decode().split()[-1]
        return f"{int(value, 16):08x}"
    finally:
        os.close(fd)


def planes(state):
    active = []
    for match in re.finditer(r"^plane\[(\d+)\]:[^\n]*\n((?:[ \t].*(?:\n|$))*)", state, re.M):
        props = dict(re.findall(r"^\s*([\w-]+)=(.*?)$", match[2], re.M))
        if int(props["fb"]) == 0:
            continue
        rect = re.fullmatch(r"(\d+)x(\d+)([+-]\d+)([+-]\d+)", props["crtc-pos"])
        active.append(dict(plane=int(match[1]), fb=int(props["fb"]),
                           rect=list(map(int, rect.groups())), source=props["src-pos"]))
    return active


def read_frame(client, stage, event="frame"):
    while select.select([client.stdout], [], [], 60)[0]:
        line = client.stdout.readline()
        if not line:
            raise RuntimeError(f"client stopped before frame {stage}")
        words = line.decode().split()
        if words[:2] == [event, str(stage)]:
            return tuple(map(int, words[2:]))
    raise TimeoutError(f"waiting for frame {stage}")


def process_usage(pid):
    # /proc/PID/stat wraps an arbitrary command name in parentheses.
    fields = (Path("/proc") / str(pid) / "stat").read_text().rsplit(") ", 1)[1].split()
    memory = (Path("/proc") / str(pid) / "smaps_rollup").read_text()
    pss = re.search(r"^Pss:\s+(\d+) kB$", memory, re.M)
    return int(fields[11]) + int(fields[12]), int(pss[1])


def replace_settings(path, contents):
    with tempfile.NamedTemporaryFile(mode="wb", dir=path.parent, delete=False) as f:
        temp = Path(f.name)
        try:
            f.write(contents)
            f.flush()
            os.fchmod(f.fileno(), path.stat().st_mode & 0o777)
            os.replace(temp, path)
        finally:
            temp.unlink(missing_ok=True)


def change_scale(path, value):
    config = json.loads(path.read_bytes())
    config["output_scale"] = value
    contents = json.dumps(config).encode()
    replace_settings(path, contents)
    return contents


def restore_scale(path, original, last):
    current = path.read_bytes()
    if current == last:
        replace_settings(path, original)
        return
    config = json.loads(current)
    if config.get("output_scale") == json.loads(last)["output_scale"]:
        prior = json.loads(original)
        if "output_scale" in prior:
            config["output_scale"] = prior["output_scale"]
        else:
            config.pop("output_scale", None)
        replace_settings(path, json.dumps(config).encode())


def capture_transition(args, stage, units):
    state = (args.debugfs / "state").read_text()
    (args.directory / f"transition-{stage}.txt").write_text(state)
    active = planes(state)
    rows = list(csv.DictReader(args.trace.read_text().splitlines()))
    assert len(active) == 1 and rows[-1]["transfer"] in COMPOSED_ROUTES
    capture = subprocess.check_output([args.reader, args.card, str(active[0]["plane"])], timeout=45)
    with Image.open(io.BytesIO(capture)) as image:
        sample = sampled_plane(image, active[0])
        sample.save(args.directory / f"transition-{stage}.png")
        crc = kernel_crc(args.debugfs)
        assert crc == reference_crc(sample)
    return dict(scale_120=units, planes=active, flip_count=len(rows), crc=crc)


def run(args):
    d = args.directory
    d.mkdir(exist_ok=False, parents=True)
    receipts = []
    switches = {3: 150, 5: 180, 9: 210, 11: 120} if args.live_scale_config else {}
    original = args.live_scale_config.read_bytes() if switches else None
    last_settings = None
    expected_scale = args.scale_120
    transition = None
    with subprocess.Popen([args.client, "--overlay-card", args.card], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, bufsize=0) as client:
        try:
            start = process_usage(args.shell_pid) if args.shell_pid else None
            for stage in range(12):
                reported = read_frame(client, stage)
                size = reported[:2]
                logical, scale = (reported[2:4], reported[4]) if len(reported) == 5 else (size, 120)
                assert scale == expected_scale and scale > 0, (scale, expected_scale)
                # Smithay configures fullscreen windows in whole logical pixels.
                assert logical == tuple((v * 120 + scale - 1) // scale for v in size), (logical, size, scale)
                backing = tuple(device_pixels(v, scale) for v in logical)
                end = process_usage(args.shell_pid) if args.shell_pid else None
                state = (args.debugfs / "state").read_text()
                (d / f"state-{stage}.txt").write_text(state)
                active = planes(state)
                rows = list(csv.DictReader(args.trace.read_text().splitlines()))
                flip = rows[-1]
                scanout = scanout_route(stage, args.mode == "auto", args.mode == "composed")
                layered = scanout == "overlay"
                direct = scanout == "direct"
                route = flip['transfer']
                print(f"stage {stage} {route}, {len(active)} planes, sequence {flip['sequence']}", flush=True)
                assert len(active) == (2 if layered else 1), active
                assert route in ({"overlay"} if layered else {"direct"} if direct else COMPOSED_ROUTES), flip
                if direct or layered:
                    assert int(flip["repair_pixels"]) == int(flip["damage_pixels"]) == 0
                if layered and stage == 2:
                    assert receipts[-1]['sequence'] == int(flip["sequence"])
                if stage == 6 and args.mode == "auto":
                    assert int(flip["plane_rejections"]) >= 1, flip
                if stage == 7 and args.mode == "auto":
                    assert int(flip["plane_rejections"]) == 0, "unchanged rejected layout was retested"
                active.sort(key=lambda p: p['rect'][:2] != list(size))
                if layered and stage in (2, 3, 4, 5, 10) and not transition:
                    old = [p["fb"] for p in receipts[-1]["planes"]]
                    same = [p["fb"] == prev for p, prev in zip(active, old)]
                    assert same == [stage != 5, stage != 4 and not (stage == 10 and args.clip_corner)], (active, old)
                source_images = []
                actual = None
                for plane in active:
                    w, h, x, y = plane['rect']
                    capture = subprocess.check_output([args.reader, args.card, str(plane['plane'])], timeout=45)
                    with Image.open(io.BytesIO(capture)) as image:
                        image.load()
                        if actual is None and (direct or layered):
                            assert image.size == backing, (plane, image.size, backing)
                            assert ImageChops.difference(image, pattern(backing, 41 if stage < 5 else 122)).getbbox() is None
                        sample = sampled_plane(image, plane)
                        if layered or (direct and image.size != (w, h)):
                            source_images.append(plane["plane"])
                            image.save(d / f"plane-{stage}-{plane['plane']}.png")
                        if actual is None:
                            assert (w, h) == size and (x, y) == (0, 0), plane
                            actual = sample
                        else:
                            check_overlay_sample(stage, size, scale, args.clip_corner, plane, sample)
                            actual.paste(sample, (x, y))
                expected = reference(stage, size, scale, args.clip_corner)
                actual.save(d / f"frame-{stage}.png")
                delta = ImageChops.difference(actual, expected).getbbox()
                assert delta is None, (stage, delta)
                crc, want = kernel_crc(args.debugfs), reference_crc(expected)
                assert crc == want, (stage, crc, want)
                receipts.append(dict(stage=stage, transfer=route, planes=active, matched_pixels=size[0]*size[1],
                                     scale_120=scale, logical_size=logical, backing_size=backing, source_images=source_images, crc=crc, sequence=int(flip["sequence"]), flip_count=len(rows)))
                if stage == 10 and args.clip_corner:
                    receipts[-1]["clip_corner"] = args.clip_corner
                if transition:
                    assert receipts[-2]["flip_count"] < transition["flip_count"] < len(rows)
                    receipts[-1]["transition"] = transition
                    transition = None
                if start and end:
                    receipts[-1].update(shell_cpu_ms=(end[0]-start[0])*1000/os.sysconf("SC_CLK_TCK"),
                                        shell_pss_kib=end[1])
                (d / "receipts.json").write_text(json.dumps(receipts, indent=2))
                if stage + 1 in switches:
                    expected_scale = switches[stage + 1]
                    last_settings = change_scale(args.live_scale_config, expected_scale / 120)
                    client.stdin.write(f"scale {expected_scale}\n".encode())
                    acknowledged = read_frame(client, stage + 1, "transition")
                    assert acknowledged == (expected_scale,), acknowledged
                    transition = capture_transition(args, stage + 1, expected_scale)
                if args.shell_pid:
                    start = process_usage(args.shell_pid)
                client.stdin.write(next_command(stage, args.clip_corner))
            output, _ = client.communicate(timeout=60)
            assert client.returncode == 0 and b"all plane attachments released" in output, output
        finally:
            if client.poll() is None:
                client.kill()
            if last_settings is not None:
                restore_scale(args.live_scale_config, original, last_settings)


def recheck(directory, trace):
    receipts = json.loads((directory / "receipts.json").read_text())
    rows = list(csv.DictReader(trace.read_text().splitlines()))
    if [r["stage"] for r in receipts] != list(range(12)):
        raise ValueError("expected twelve consecutive capture receipts")
    for r in receipts:
        stage = r["stage"]
        flip = rows[r["flip_count"] - 1]
        assert (r["transfer"], r["sequence"]) == (flip["transfer"], int(flip["sequence"]))
        active = planes((directory / f"state-{stage}.txt").read_text())
        assert sorted(active, key=lambda p: p["plane"]) == sorted(r["planes"], key=lambda p: p["plane"])
        transition = r.get("transition")
        if transition:
            assert transition["scale_120"] == r["scale_120"]
            count = transition["flip_count"]
            assert receipts[stage-1]["flip_count"] < count < r["flip_count"]
            assert rows[count-1]["transfer"] in COMPOSED_ROUTES
            assert planes((directory / f"transition-{stage}.txt").read_text()) == transition["planes"]
            with Image.open(directory / f"transition-{stage}.png") as intermediate:
                assert reference_crc(intermediate) == transition["crc"]
        with Image.open(directory / f"frame-{stage}.png") as image:
            expected = reference(stage, image.size, r.get("scale_120", 120), r.get("clip_corner"))
            assert r["matched_pixels"] == image.width * image.height
            assert ImageChops.difference(image, expected).getbbox() is None, stage
            assert reference_crc(expected) == r["crc"], stage
            if r["transfer"] == "overlay" or r.get("source_images"):
                if "source_images" in r:
                    assert r["source_images"] == [p["plane"] for p in r["planes"]]
                result = None
                for plane in r["planes"]:
                    with Image.open(directory / f"plane-{stage}-{plane['plane']}.png") as pixels:
                        w,h,x,y = plane["rect"]
                        sample = sampled_plane(pixels, plane)
                        if result is None:
                            assert pixels.size == tuple(r.get("backing_size", image.size))
                            assert ImageChops.difference(pixels, pattern(pixels.size, 41 if stage < 5 else 122)).getbbox() is None
                            assert sample.size == image.size and (x,y) == (0,0)
                            result = sample
                        else:
                            check_overlay_sample(stage, image.size, r.get("scale_120",120),
                                                 r.get("clip_corner"), plane, sample)
                            result.paste(sample,(x,y))
                assert ImageChops.difference(image, result).getbbox() is None, stage
    print(f"{len(receipts)} recorded plane stacks and CRTC checksums matched")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--debugfs", type=Path, default=Path("/sys/kernel/debug/dri/0"))
    parser.add_argument("--card", default="/dev/dri/card0")
    parser.add_argument("--clip-corner", choices=["top-left", "bottom-right"], help="replace the child with a patterned buffer and crop two edges")
    parser.add_argument("--trace", type=Path, required=True)
    parser.add_argument("--client")
    parser.add_argument("--reader")
    parser.add_argument("--scale-120", type=int, default=120, help="expected Wayland preferred scale in units of 1/120")
    parser.add_argument("--shell-pid", type=int, help="sample shell process CPU and PSS around each client update")
    parser.add_argument("--mode", choices=["auto", "primary-only", "composed"], default="auto")
    parser.add_argument("--live-scale-config", type=Path, help="change output_scale in a dedicated test session settings.json during replay")
    parser.add_argument("--recheck", action="store_true", help="verify a saved capture without a DRM device")
    args = parser.parse_args()
    if args.live_scale_config and (args.scale_120 != 120 or args.recheck):
        parser.error("live switching requires a 100% starting scale and live capture")
    if args.recheck:
        recheck(args.directory, args.trace)
    elif args.client and args.reader:
        run(args)
    else:
        parser.error("live capture requires --client and --reader")
