#!/usr/bin/env python3
"""Disconnect and restore a VKMS output while it holds both client scanout planes."""
import importlib
import json
import os
from pathlib import Path
import re
import subprocess

test = importlib.import_module("vkms-offline-render")
fixture, plane = test.fixture, test.pixels
dest = fixture.RESULTS / "planes"
dest.mkdir(parents=True)
size = (800, 600)
with fixture.initial_mode(test.SECONDARY, *size, 56), (dest / "shell.log").open("w") as log:
    (dest / "before").write_text(fixture.STATE.read_text())
    trace = dest / "frames.csv"
    shell = subprocess.Popen(["/bin/strata-shell", "--kms", fixture.CARD, test.SECONDARY,
                              "--allow-software-rendering", "--shared-session-bus"],
                             env=dict(os.environ, STRATA_PROFILE_FRAMES=str(trace)), stdout=log, stderr=log)
    client = None
    receipts = {}
    try:
        display = fixture.wait(lambda: re.search(r"^Strata Wayland socket: (.+)$",
                               (dest / "shell.log").read_text(), re.M), "shell", 100)[1]
        client = subprocess.Popen(["/bin/client-buffer-sync", "--overlay-card", fixture.CARD],
                                  env=dict(os.environ, WAYLAND_DISPLAY=display),
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)

        def visible(stage, routing, expected, count):
            def match():
                snapshot = fixture.STATE.read_text()
                head = test.planes.controllers(snapshot).get(55)
                if not head or len(head["planes"]) != count:
                    return
                rows = [row for row in test.frames(trace) if row["submitted"] == "1"]
                if not rows or rows[-1]["view"] != routing:
                    return
                crc = plane.kernel_crc(fixture.STATE.parent, head["name"])
                if crc != expected:
                    return
                (dest / (stage + ".txt")).write_text(snapshot)
                receipts[stage] = {"frame_id": int(rows[-1]["frame_id"]), "view": routing, "crc": crc}
                return True
            fixture.wait(match, stage, 90)
            print("verified", stage, receipts[stage], flush=True)

        assert plane.read_frame(client, 0)[:2] == size
        visible("direct", "direct-scanout", plane.reference_crc(plane.reference(0, size)), 1)
        client.stdin.write(b"\n")
        assert plane.read_frame(client, 1)[:2] == size
        layered = plane.reference_crc(plane.reference(1, size))
        visible("overlay", "overlay-scanout", layered, 2)
        fixture.connected(False)
        test.capture(dest / "unplugged", 55, (0, 0, 0))
        visible("unplugged", "offline", (dest / "unplugged.crc").read_text(), 1)
        fixture.connected(True)
        visible("resumed", "overlay-scanout", layered, 2)
        (dest / "report.json").write_text(json.dumps(receipts, indent=2))
    finally:
        if client is not None:
            client.kill()
            client.wait()
        fixture.connected(True)
        shell.terminate()
        assert shell.wait(timeout=60) == 0
    (dest / "restored").write_text(fixture.STATE.read_text())
