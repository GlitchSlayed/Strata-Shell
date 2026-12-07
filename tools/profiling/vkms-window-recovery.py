#!/usr/bin/env python3
"""Exercise client membership, scanout pixels and shell controls after native cable changes."""
import argparse
from contextlib import ExitStack
import importlib
import io
import json
import os
from pathlib import Path
import re
import select
import socket
import subprocess
import time

from PIL import Image

fixture = importlib.import_module("vkms-mode-disconnect")
overlay = importlib.import_module("verify-vkms-overlay")
mirror = importlib.import_module("verify-vkms-mirror")
A, B = "Virtual-2", "Virtual-1"
BLUE = (34, 153, 212)
CABLES = Path("/sys/kernel/config/vkms/dual/connectors")


def cable(name, plugged):
    (CABLES / ("d1" if name == A else "d0") / "status").write_text("1" if plugged else "2")


def exercise(label):
    mirrored, reference = label == "mirror", label == "reference"
    dest = fixture.RESULTS / label
    dest.mkdir(parents=True)
    samples = []
    timing = {}
    process_samples = {}
    with ExitStack() as stack:
        width, height = (800, 600) if mirrored else (1024, 768)
        stack.enter_context(fixture.initial_mode(A, width, height, 60))
        stack.enter_context(fixture.initial_mode(B, 800, 600, 56))
        before = fixture.STATE.read_text()
        (dest / "before").write_text(before)
        log = stack.enter_context((dest / "shell.log").open("w"))
        shell = subprocess.Popen(["/bin/reference-shell" if reference else "/bin/strata-shell", "--kms",
                                  fixture.CARD, A, "--mirror" if mirrored else "--extend", B,
                                  "--allow-software-rendering", "--inspect", "--shared-session-bus"],
                                 stdout=log, stderr=log)
        client = None
        try:
            display = fixture.wait(lambda: re.search(r"^Strata Wayland socket: (.+)$",
                                   (dest / "shell.log").read_text(), re.M), "compositor startup", 100)[1]
            runtime = Path(os.environ["XDG_RUNTIME_DIR"])
            def inspect():
                with socket.socket(socket.AF_UNIX) as sock:
                    sock.settimeout(15)
                    sock.connect(str(runtime / (display + "-inspect")))
                    with sock.makefile() as reply:
                        return json.load(reply)
            client = subprocess.Popen(["/bin/extended-client"], env=dict(os.environ, WAYLAND_DISPLAY=display),
                                      stdin=subprocess.PIPE, stdout=subprocess.PIPE)
            def reply():
                assert select.select([client.stdout], [], [], 60)[0], "client timeout"
                return client.stdout.readline().decode().strip()
            assert reply().startswith("ready ")
            def send(command):
                client.stdin.write((command + "\n").encode())
                client.stdin.flush()
                return reply()
            def process_sample():
                proc = Path("/proc") / str(shell.pid)
                fields = (proc / "stat").read_text().rsplit(")", 1)[1].split()
                memory = (proc / "smaps_rollup").read_text()
                return {
                    "time_ns": time.monotonic_ns(),
                    "cpu_ticks": int(fields[11]) + int(fields[12]),
                    "rss_kib": int(re.search(r"^Rss:\s+(\d+)", memory, re.M)[1]),
                    "pss_kib": int(re.search(r"^Pss:\s+(\d+)", memory, re.M)[1]),
                }

            def member(stage, name):
                expected = "scale 1 outputs" + (" " + name if name else "")
                begin = time.monotonic_ns()
                fixture.wait(lambda: send("status") == expected, stage, 45)
                samples.append([stage, expected])
                timing[stage] = time.monotonic_ns() - begin
                process_samples[stage] = process_sample()
            def capture(stage, target, expected):
                crtc = 56 if target == A else 55
                def check():
                    state = fixture.STATE.read_text()
                    head = mirror.controllers(state).get(crtc)
                    if not head or len(head["planes"]) != 1:
                        return
                    plane = head["planes"][0]
                    raw = subprocess.check_output(["/bin/read-primary", fixture.CARD, str(plane["plane"])], timeout=40)
                    im = overlay.sampled_plane(Image.open(io.BytesIO(raw)), plane).convert("RGB")
                    if im.size != expected.size or im.tobytes() != expected.tobytes():
                        return
                    checksum = overlay.kernel_crc(fixture.STATE.parent, head["name"])
                    if checksum != overlay.reference_crc(im):
                        return
                    im.save(dest / (stage + ".png"))
                    (dest / (stage + ".crc")).write_text(checksum)
                    return True
                fixture.wait(check, stage + " pixels", 60)
            home = A if mirrored else B
            assert send(home + " 2299d4") == f"{home} 2299d4 800 600"
            member("initial", home)
            cable(B, False)
            if reference or mirrored:
                # Wait for the kernel event to reach the status publisher first.
                path = runtime / (display + ".strata-display.json" + ("" if mirrored else ".1"))
                fixture.wait(lambda: json.loads(path.read_text()).get("disconnected") == [B], "observer")
                member("secondary-unplug", home)
                capture("secondary-unplug", A if mirrored else B, Image.new("RGB", (800,600), BLUE))
            else:
                member("secondary-unplug", A)
                expected = Image.new("RGB", (1024,768))
                expected.paste(BLUE, (112,84,912,684))
                capture("secondary-unplug", A, expected)
            if not reference:
                cable(A, False)
                member("all-unplugged", None)
                cable(B, True)
                member("secondary-only", home)
                capture("secondary-only", B, Image.new("RGB", (800,600), BLUE))
                cable(A, True)
                member("reconnected", home)
                if not mirrored:
                    # An already-bound offline output must fall back to a live destination.
                    cable(A, False)
                    path = runtime / (display + ".strata-display.json")
                    fixture.wait(lambda: json.loads(path.read_text()).get("disconnected") == [A], "primary unplug")
                    assert send(A + " 2299d4") == f"{A} 2299d4 800 600"
                    member("stale-target", B)
            client.stdin.close()
            assert client.wait(timeout=25)==0
            if not reference and not mirrored:
                def switched():
                    shot=inspect()
                    trees={o["name"]:bool(o["surfaces"]) for o in shot["outputs"]}
                    if trees=={A:False,B:True}:
                        (dest/"shell-controls.json").write_text(json.dumps(shot))
                        return True
                fixture.wait(switched,"shell controls on surviving monitor",60)
            (dest / "report.json").write_text(json.dumps({"samples": samples, "observation_ns": timing, "process": process_samples,
                                                         "ticks_per_second": os.sysconf("SC_CLK_TCK")},indent=2))
        finally:
            if client and client.poll() is None:
                client.kill()
                client.wait()
            cable(A, True)
            cable(B, True)
            shell.terminate()
            assert shell.wait(timeout=60)==0
        (dest / "restored").write_text(fixture.STATE.read_text())


if __name__ == "__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    args=parser.parse_args()
    for label in (["reference"] if args.reference else []) + ["extended","mirror"]:
        print("starting",label,flush=True)
        exercise(label)
        print("verified",label,flush=True)
