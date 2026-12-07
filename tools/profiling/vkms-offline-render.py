#!/usr/bin/env python3
"""Measure an unplugged output while a live Wayland client and its desktop change."""
import argparse
from contextlib import ExitStack
import csv
import importlib
import io
import json
import os
from pathlib import Path
import re
import select
import subprocess
import time

from PIL import Image

fixture = importlib.import_module("vkms-mode-disconnect")
planes = importlib.import_module("verify-vkms-mirror")
pixels = importlib.import_module("verify-vkms-overlay")
PRIMARY, SECONDARY = "Virtual-2", "Virtual-1"


def frames(path):
    with path.open() as file:
        return list(csv.DictReader(line for line in file if line.endswith("\n")))


def capture(path, crtc, color=None):
    def sample():
        head = planes.controllers(fixture.STATE.read_text()).get(crtc)
        if not head or len(head["planes"]) != 1:
            return
        plane = head["planes"][0]
        raw = subprocess.check_output(["/bin/read-primary", fixture.CARD, str(plane["plane"])], timeout=40)
        image = pixels.sampled_plane(Image.open(io.BytesIO(raw)), plane).convert("RGB")
        if color is not None and image.getcolors(1) != [(image.width * image.height, color)]:
            return
        crc = pixels.kernel_crc(fixture.STATE.parent, head["name"])
        if pixels.reference_crc(image) != crc:
            return
        image.save(path.with_suffix(".png"))
        path.with_suffix(".crc").write_text(crc)
        return True
    fixture.wait(sample, path.name + " pixels", 90)
    print("captured", path.name, flush=True)


def exercise(reference):
    dest = fixture.RESULTS / ("reference" if reference else "revised")
    dest.mkdir(parents=True)
    print("starting", dest.name, flush=True)
    config = fixture.CONFIG.read_bytes()
    with ExitStack() as stack:
        stack.enter_context(fixture.initial_mode(PRIMARY, 1024, 768, 60))
        stack.enter_context(fixture.initial_mode(SECONDARY, 800, 600, 56))
        (dest / "before").write_text(fixture.STATE.read_text())
        primary = dest / "frames.csv"
        secondary = dest / "frames.csv.1"
        log = stack.enter_context((dest / "shell.log").open("w"))
        shell = subprocess.Popen(["/bin/reference-shell" if reference else "/bin/strata-shell",
                                  "--kms", fixture.CARD, PRIMARY, "--extend", SECONDARY,
                                  "--allow-software-rendering", "--shared-session-bus"],
                                 stdout=log, stderr=log, env=dict(os.environ, STRATA_PROFILE_FRAMES=str(primary)))
        client = None
        try:
            display = fixture.wait(lambda: re.search(r"^Strata Wayland socket: (.+)$",
                                   (dest / "shell.log").read_text(), re.M), "shell", 100)[1]
            client = subprocess.Popen(["/bin/extended-client"], env=dict(os.environ, WAYLAND_DISPLAY=display),
                                      stdin=subprocess.PIPE, stdout=subprocess.PIPE)
            def reply():
                assert select.select([client.stdout], [], [], 90)[0], "client timeout"
                return client.stdout.readline().decode().strip()
            def send(command):
                client.stdin.write((command + "\n").encode())
                client.stdin.flush()
                return reply()
            proc = Path(f"/proc/{shell.pid}")
            def writer_tid(path):
                rows = fixture.wait(lambda: path.exists() and frames(path), "first frame trace", 90)
                return int(rows[-1]["worker_tid"]) if "worker_tid" in rows[-1] else None

            tids = [writer_tid(path) for path in (primary, secondary)]
            if not reference:
                assert None not in tids and len(set(tids)) == 2

            def counters():
                memory = (proc / "smaps_rollup").read_text()
                stat = (proc / "stat").read_text().rsplit(")", 1)[1].split()
                return {
                    "time_ns": time.monotonic_ns(),
                    "process_ticks": int(stat[11]) + int(stat[12]),
                    "render_cpu_ns": [int((proc / "task" / str(tid) / "schedstat").read_text().split()[0])
                                      if tid else None for tid in tids],
                    "rss_kib": int(re.search(r"^Rss:\s+(\d+)", memory, re.M)[1]),
                    "pss_kib": int(re.search(r"^Pss:\s+(\d+)", memory, re.M)[1]),
                }
            assert reply().startswith("ready ")
            assert send(SECONDARY + " 2299d4").endswith(" 800 600")
            capture(dest / "initial", 55, (34, 153, 212))
            warm = counters()
            fixture.connected(False)
            fixture.wait(lambda: send("status") == "scale 1 outputs " + PRIMARY, "transfer")
            capture(dest / "disconnected", 55, None if reference else (0, 0, 0))
            begin = len(frames(secondary))
            primary_begin = len(frames(primary))
            mark = counters()
            # Change real config through its file watcher and await presentation of
            # each distinct client repaint. Only the primary monitor is connected.
            for i in range(6):
                updated = dict(json.loads(config), light=i % 2 == 0)
                temp = fixture.CONFIG.with_suffix(".tmp")
                temp.write_text(json.dumps(updated))
                temp.replace(fixture.CONFIG)
                color = "ed7520" if i % 2 == 0 else "228855"
                assert send(PRIMARY + " " + color).endswith(" 1024 768")
                time.sleep(.35)
            time.sleep(.5)
            end = len(frames(secondary))
            final = counters()
            report = {"secondary_range": [begin, end], "primary_range": [primary_begin, len(frames(primary))],
                      "before_disconnect": warm, "before_edits": mark, "after_edits": final,
                      "worker_tids": tids, "ticks_per_second": os.sysconf("SC_CLK_TCK")}
            (dest / "report.json").write_text(json.dumps(report, indent=2))
            assert report["primary_range"][1] - primary_begin >= 6
            if not reference:
                assert end == begin, report
                assert sum(row["view"] == "offline" for row in frames(secondary)) == 1
                capture(dest / "after-edits", 55, (0, 0, 0))
            fixture.connected(True)
            status = Path(os.environ["XDG_RUNTIME_DIR"]) / (display + ".strata-display.json.1")
            fixture.wait(lambda: not json.loads(status.read_text()).get("disconnected"), "reconnect")
            fixture.wait(lambda: len(frames(secondary)) > end, "resumed output")
            assert send(SECONDARY + " ab31cd").endswith(" 800 600")
            capture(dest / "reconnected", 55, (171, 49, 205))
            assert send("status") == "scale 1 outputs " + SECONDARY
            print("verified", dest.name, report, flush=True)
        finally:
            if client is not None:
                client.kill()
                client.wait()
            fixture.connected(True)
            shell.terminate()
            assert shell.wait(timeout=60) == 0
            fixture.CONFIG.write_bytes(config)
        (dest / "restored").write_text(fixture.STATE.read_text())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    if parser.parse_args().reference:
        exercise(True)
    exercise(False)
