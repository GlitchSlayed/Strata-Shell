#!/usr/bin/env python3
"""Capture or recheck independent scanout on two active, mixed-mode VKMS controllers."""
import argparse
import csv
import importlib
import io
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import time

from PIL import Image, ImageChops

from kms_cadence import scanout_cadence

mirror = importlib.import_module("verify-vkms-mirror")
overlay = importlib.import_module("verify-vkms-overlay")


def state_key(state):
    return re.sub(r"^\s*(?:mode|active|planes|connectors|color_mgmt)_changed=[01]$", "", state, flags=re.M)


def capture(args):
    directory = args.directory
    directory.mkdir()
    state = args.debugfs / "state"
    original = state.read_text()
    (directory / "original.txt").write_text(original)
    command = [args.shell, "--profile-kms-outputs", args.card, *args.connectors,
               "--allow-software-rendering", "--frames", str(args.frames)]
    env = dict(os.environ, STRATA_PROFILE_KMS_FRAMES=str(directory.resolve() / "flips"),
               STRATA_PROFILE_KMS_GLES=str(int(args.transfer == "dmabuf")))
    with (directory / "report.json").open("w") as report, (directory / "stderr.log").open("w") as log:
        proc = subprocess.Popen(command, env=env, stdout=report, stderr=log)
        try:
            deadline = time.monotonic() + 90
            while time.monotonic() < deadline and proc.poll() is None:
                paths = list(directory.glob("flips.crtc-*"))
                if len(paths) == 2 and all(len(p.read_text().splitlines()) >= 2 for p in paths):
                    break
                time.sleep(.025)
            else:
                raise RuntimeError(f"Could not observe both active controllers. See {directory / 'stderr.log'}")
            # Quiesce userspace while the kernel continues scanning out. Otherwise a
            # fast worker can restore its original framebuffer between readback and CRC.
            proc.send_signal(signal.SIGSTOP)
            try:
                _, status = os.waitpid(proc.pid, os.WUNTRACED)
                if not os.WIFSTOPPED(status):
                    raise RuntimeError("Output profiler exited before capture")
                time.sleep(.12)
                active = state.read_text()
                (directory / "active.txt").write_text(active)
                receipts = {}
                heads = mirror.controllers(active)
                for trace in paths:
                    crtc = trace.name.split(".crtc-")[-1]
                    head = heads[int(crtc)]
                    plane, = head["planes"]
                    raw = subprocess.check_output([args.reader, args.card, str(plane["plane"])], timeout=35)
                    with Image.open(io.BytesIO(raw)) as im:
                        im.convert("RGB").save(directory / f"crtc-{crtc}.png")
                    receipts[crtc] = overlay.kernel_crc(args.debugfs, head["name"])
                (directory / "crc.json").write_text(json.dumps(receipts))
            finally:
                proc.send_signal(signal.SIGCONT)
            if proc.wait(timeout=300):
                raise RuntimeError(f"Native output profiler failed. See {directory / 'stderr.log'}")
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=35)
            (directory / "restored.txt").write_text(state.read_text())


def verify(directory, transfer):
    reports = json.loads((directory / "report.json").read_text())
    assert len(reports) == 2 and len({r["crtc"] for r in reports}) == 2
    assert len({tuple(r["size"]) for r in reports}) == len({r["refresh_millihz"] for r in reports}) == 2
    assert reports[0]["background_rgb"] != reports[1]["background_rgb"]
    assert state_key((directory / "original.txt").read_text()) == state_key((directory / "restored.txt").read_text())
    crcs = json.loads((directory / "crc.json").read_text())
    summary = {}
    for r in reports:
        crtc = str(r["crtc"])
        with (directory / ("flips.crtc-" + crtc)).open(newline="") as stream:
            trace = list(csv.DictReader(stream))
        n = r["frames"]
        assert len(trace) == n and n >= 3
        assert all(x["crtc"] == crtc and not x["mirror_events"] and x["transfer"] == transfer for x in trace)
        for prefix, row in (("first", trace[0]), ("last", trace[-1])):
            assert int(row["sequence"]) == r[f"{prefix}_sequence"]
            assert int(row["event_us"]) == r[f"{prefix}_event_us"]
        w, h = r["size"]
        rect = (0, 0, min(w, 48), min(h, 32))
        area = rect[2] * rect[3]
        assert [int(x["damage_pixels"]) for x in trace] == [w * h] + [area] * (n - 1)
        assert [int(x["repair_pixels"]) for x in trace] == [w * h] * 2 + [area] * (n - 2)
        cadence = scanout_cadence(trace)
        assert abs(cadence["controllers"][crtc]["estimated_hz"] - r["refresh_millihz"] / 1000) < .15
        with Image.open(directory / f"crtc-{crtc}.png") as im:
            rgb = im.convert("RGB")
            assert rgb.size == (w, h)
            patterns = []
            for level in (0, 255):
                expected = Image.new("RGB", rgb.size, tuple(r["background_rgb"]))
                expected.paste((level, level, level), rect)
                patterns.append(expected)
            assert any(ImageChops.difference(rgb, pattern).getbbox() is None for pattern in patterns), crtc
            assert crcs[crtc] == overlay.reference_crc(rgb), crtc
        waits = sorted(int(x["flip_wait_us"]) for x in trace)
        summary[r["connector"]] = dict(frames=n, size=r["size"], crc=crcs[crtc], cadence=cadence,
                                       wait_p50_us=waits[(n - 1) // 2])
    overlap = min(r["last_event_us"] for r in reports) - max(r["first_event_us"] for r in reports)
    assert overlap > 0
    summary["overlapping_event_span_us"] = overlap
    return summary


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--transfer", required=True, choices=("dmabuf", "readback"))
    parser.add_argument("--recheck", action="store_true")
    parser.add_argument("--shell", type=Path)
    parser.add_argument("--card", type=Path)
    parser.add_argument("--debugfs", type=Path)
    parser.add_argument("--reader", type=Path)
    parser.add_argument("--connectors", nargs=2)
    parser.add_argument("--frames", type=int, default=120)
    args = parser.parse_args()
    if not args.recheck:
        if not all((args.shell, args.card, args.debugfs, args.reader, args.connectors)) or args.frames < 3:
            parser.error("live capture requires --shell, --card, --debugfs, --reader, --connectors and at least three frames")
        capture(args)
    print(json.dumps(verify(args.directory, args.transfer), indent=2))
