#!/usr/bin/env python3
"""Check each primary and CRTC checksum on a dedicated mirrored VKMS output."""
import argparse
import csv
import importlib
import io
import json
from pathlib import Path
import re
import subprocess
from PIL import Image, ImageChops

overlay = importlib.import_module("verify-vkms-overlay")


def controllers(state):
    names = {name: int(number) for number, name in re.findall(r"^crtc\[(\d+)\]: (\S+)", state, re.M)}
    heads = {}
    for record in re.finditer(r"^plane\[\d+\]:[^\n]*\n(?:[ \t].*(?:\n|$))*", state, re.M):
        active = overlay.planes(record[0])
        if active:
            crtc = re.search(r"^\s*crtc=(\S+)", record[0], re.M)[1]
            heads.setdefault(names[crtc], {"name": crtc, "planes": []})["planes"].extend(active)
    return heads


def flip_events(row):
    events = [(int(row["crtc"]), int(row["sequence"]), int(row["event_us"]))]
    events.extend(tuple(map(int, m.split(":"))) for m in row["mirror_events"].split("|") if m)
    assert len(events) == len({e[0] for e in events}), events
    return sorted(events)


def image_for(directory, stage, head, size, capture=None, corner=None, scale=120):
    result = Image.new("RGB", size)
    for index, plane in enumerate(head["planes"]):
        path = directory / f"stage-{stage}-plane-{plane['plane']}.png"
        if capture:
            data = subprocess.check_output([*capture, str(plane["plane"])], timeout=45)
            with Image.open(io.BytesIO(data)) as image:
                image.save(path)
        with Image.open(path) as image:
            sample = overlay.sampled_plane(image, plane)
        width, height, x, y = plane["rect"]
        if index == 0:
            assert (width, height) == size and (x, y) == (0, 0)
        else:
            overlay.check_overlay_sample(stage, size, scale, corner, plane, sample)
        result.paste(sample, (x, y))
    return result


def expected_routes(stage, args):
    scanout = overlay.scanout_route(stage, args.overlays, args.composed)
    return {scanout} if scanout else {"readback", "dmabuf"}


def check_pixels(args, stage, size, heads, route, saved, scale, corner):
    expected = overlay.reference(stage, size, scale, corner)
    expected_crc = overlay.reference_crc(expected)
    checks = {}
    buffers = set()
    for crtc, head in heads.items():
        head["planes"].sort(key=lambda plane: plane["rect"][:2] != list(size))
        assert len(head["planes"]) == (2 if route == "overlay" else 1)
        buffers.add(tuple(plane["fb"] for plane in head["planes"]))
        capture = None if saved else [args.reader, args.card]
        actual = image_for(args.directory, stage, head, size, capture, corner, scale)
        assert ImageChops.difference(actual, expected).getbbox() is None, (stage, crtc)
        crc = saved["crc"][str(crtc)] if saved else overlay.kernel_crc(args.debugfs, head["name"])
        assert crc == expected_crc, (stage, crtc, crc, expected_crc)
        checks[str(crtc)] = crc
    assert len(buffers) == 1, buffers
    return checks


def verify(args):
    dest = args.directory
    if args.recheck:
        receipts = json.loads((dest / "receipts.json").read_text())
        assert len(receipts) == 12
        client = None
    else:
        dest.mkdir(parents=True)
        receipts = []
        client = subprocess.Popen([args.client, "--overlay-card", args.card],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
    try:
        def usage():
            if args.shell_pid and client:
                return overlay.process_usage(args.shell_pid)
            return None

        start = usage()
        previous = None
        for stage in range(12):
            saved = None if client else receipts[stage]
            if client:
                frame = overlay.read_frame(client, stage)
                size = tuple(frame[:2])
                scale = frame[4] if len(frame) == 5 else 120
                assert scale > 0 and scale == getattr(args, "scale_120", 120)
                if len(frame) == 5:
                    assert tuple(frame[2:4]) == tuple((v * 120 + scale - 1) // scale for v in size)
            else:
                size = tuple(saved["size"])
                scale = saved.get("scale_120", 120)
            end = usage()
            state_path = dest / f"state-{stage}.txt"
            if client:
                state_path.write_text((args.debugfs / "state").read_text())
            heads = controllers(state_path.read_text())
            assert len(heads) == 2, heads
            rows = list(csv.DictReader(args.trace.read_text().splitlines()))
            position = len(rows) if client else saved["flip_count"]
            row = rows[position - 1]
            events = flip_events(row)
            assert {e[0] for e in events} == set(heads)
            if previous:
                if stage == 2:
                    assert events == previous, "callback-only commit flipped the group"
                else:
                    assert all(a[0] == b[0] and a[2] < b[2] for a, b in zip(previous, events))
            previous = events
            route = row["transfer"]
            allowed = expected_routes(stage, args)
            if stage == 10 and saved and "scale_120" not in saved and args.overlays:
                # Earlier recordings composed the partly offscreen child.
                allowed = {"readback", "dmabuf"}
            assert route in allowed, (stage, route)
            if route in ("direct", "overlay"):
                assert int(row["repair_pixels"]) == int(row["damage_pixels"]) == 0
            corner = saved.get("clip_corner") if saved else getattr(args, "clip_corner", None)
            checks = check_pixels(args, stage, size, heads, route, saved, scale, corner)
            record = dict(stage=stage, size=list(size), flip_count=position,
                          events=[list(e) for e in events], transfer=route, crc=checks)
            if client or "scale_120" in saved:
                record["scale_120"] = scale
            if stage == 10 and corner:
                record["clip_corner"] = corner
            if end:
                record.update(cpu_ticks=end[0] - start[0], pss_kib=end[1])
            elif saved and "cpu_ticks" in saved:
                record.update(cpu_ticks=saved["cpu_ticks"], pss_kib=saved["pss_kib"])
            if client:
                receipts.append(record)
                (dest / "receipts.json").write_text(json.dumps(receipts, indent=2))
                print("stage", stage, route, checks, flush=True)
                start = usage()
                client.stdin.write(overlay.next_command(stage, corner))
            else:
                assert record == saved
        if client:
            output, _ = client.communicate(timeout=60)
            assert client.returncode == 0 and b"all plane attachments released" in output
    finally:
        if client and client.poll() is None:
            client.kill()
            client.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--card", default="/dev/dri/card0")
    parser.add_argument("--debugfs", type=Path,default=Path("/sys/kernel/debug/dri/0"))
    parser.add_argument("--scale-120", type=int, default=120, help="expected Wayland preferred scale in units of 1/120")
    parser.add_argument("--clip-corner", choices=["top-left", "bottom-right"], help="replace the child with a patterned buffer and crop two edges")
    parser.add_argument("--trace", required=True, type=Path)
    parser.add_argument("--client", help="client-buffer-sync example")
    parser.add_argument("--reader", help="capture-vkms-primary")
    parser.add_argument("--shell-pid", type=int, help="sample process CPU ticks and PSS per client commit")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--composed", action="store_true")
    mode.add_argument("--overlays", action="store_true")
    parser.add_argument("--recheck", action="store_true")
    args = parser.parse_args()
    if not args.recheck and not (args.client and args.reader):
        parser.error("live replay requires --client and --reader")
    verify(args)
