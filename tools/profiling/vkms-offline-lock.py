#!/usr/bin/env python3
"""Check an offline native output across the authenticated session-lock barrier."""
from contextlib import ExitStack
import argparse
import importlib
import json
import os
import re
from pathlib import Path
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--parked-recovery", action="store_true", help="Replace an exited locker while both cables are unplugged")
args = parser.parse_args()

test = importlib.import_module("vkms-offline-render")
fixture = test.fixture
dest = fixture.RESULTS
dest.mkdir(exist_ok=True)
fifo = dest / "commands"
events = dest / "events.log"
events.touch()
os.mkfifo(fifo)
black = (0, 0, 0)
blue = (34, 153, 212)

with ExitStack() as stack:
    stack.enter_context(fixture.initial_mode(test.PRIMARY, 1024, 768, 60))
    stack.enter_context(fixture.initial_mode(test.SECONDARY, 800, 600, 56))
    fd = os.open(fifo, os.O_RDWR)
    stack.callback(fifo.unlink)
    stack.callback(os.close, fd)
    (dest / "before").write_text(fixture.STATE.read_text())
    log = stack.enter_context((dest / "shell.log").open("w"))
    shell = subprocess.Popen(["/bin/lock-test-shell", "--kms", fixture.CARD, test.PRIMARY, "--extend", test.SECONDARY,
                              "--allow-software-rendering", "--shared-session-bus"],
                             env=dict(os.environ, STRATA_TEST_LOCK_COMMANDS=str(fifo), STRATA_TEST_LOCK_EVENTS=str(events),
                                      STRATA_PROFILE_FRAMES=str(dest / "frames.csv")), stdout=log, stderr=log)
    def command(text):
        n = len(events.read_text().splitlines())
        os.write(fd, (text + "\n").encode())
        def reply():
            lines = events.read_text().splitlines()
            if len(lines) > n:
                try:
                    return json.loads(lines[n])
                except json.JSONDecodeError:
                    return None
        return fixture.wait(reply, text)

    def snap(stage, crtc, color):
        test.capture(dest / stage, crtc, color)
        print("verified", stage, flush=True)

    try:
        fixture.wait(lambda: "ready" in events.read_text(), "authenticated locker startup", 100)
        display = fixture.wait(lambda: re.search(r"^Strata Wayland socket: (.+)$",
                               (dest / "shell.log").read_text(), re.M), "socket name")[1]
        status = Path(os.environ["XDG_RUNTIME_DIR"]) / (display + ".strata-display.json.1")
        def cable(connected):
            fixture.connected(connected)
            expected = [] if connected else [test.SECONDARY]
            fixture.wait(lambda: json.loads(status.read_text()).get("disconnected", []) == expected,
                         "published connector state")
        primary_cable = Path("/sys/kernel/config/vkms/dual/connectors/d1/status")
        def primary(online):
            primary_cable.write_text("1" if online else "2")
            head = status.with_name(display + ".strata-display.json")
            expected = [] if online else [test.PRIMARY]
            fixture.wait(lambda: json.loads(head.read_text()).get("disconnected", []) == expected, "primary cable")
        primary_trace, secondary_trace = dest / "frames.csv", dest / "frames.csv.1"
        def presented(trace, view):
            return trace.exists() and any(r["view"] == view and r["submitted"] == "1" for r in test.frames(trace))
        for trace in (primary_trace, secondary_trace):
            fixture.wait(lambda: presented(trace, "desktop"), "initial desktop submission", 240)
        cable(False)
        fixture.wait(lambda: presented(secondary_trace, "offline"), "secondary blank submission", 120)
        snap("offline", 55, black)
        if args.parked_recovery:
            primary(False)
            fixture.wait(lambda: presented(primary_trace, "offline"), "primary blank submission", 120)
        command("lock")
        fixture.wait(lambda: command("sync")["locked"] == 1, "confirmed on both controllers")
        snap("locked-primary", 56, black)
        snap("locked-secondary", 55, black)
        command("map " + test.SECONDARY)
        command("paint " + test.SECONDARY + " 2299d4")
        fixture.wait(lambda: command("sync")["frames"].get(test.SECONDARY) == 1, "locker callback")
        snap("painted-offline", 55, blue)
        if args.parked_recovery:
            # Exit the authenticated client without sending the protocol unlock.
            os.write(fd, b"quit\n")
            fixture.wait(lambda: events.read_text().splitlines().count("ready") == 2, "supervised replacement", 60)
            snap("lost-owner", 55, black)
            command("lock")
            fixture.wait(lambda: command("sync")["locked"] == 1, "replacement lock on both controllers")
            command("map " + test.SECONDARY)
            command("paint " + test.SECONDARY + " 2299d4")
            fixture.wait(lambda: command("sync")["frames"].get(test.SECONDARY) == 1, "replacement callback")
            snap("replacement-offline", 55, blue)
            primary(True)
        cable(True)
        snap("reconnected-locked", 55, blue)
        cable(False)
        command("unlock")
        os.write(fd, b"quit\n")
        snap("unlocked-offline", 55, black)
        trace = dest / "frames.csv.1"
        last_blank = max(int(row["frame_id"]) for row in test.frames(trace) if row["view"] == "offline")
        cable(True)
        fixture.wait(lambda: any(int(row["frame_id"]) > last_blank and row["submitted"] == "1"
                                 and row["view"] not in ("lock", "offline") for row in test.frames(trace)),
                     "unlocked desktop", 100)
        snap("restored-desktop", 55, None)
    finally:
        if args.parked_recovery:
            Path("/sys/kernel/config/vkms/dual/connectors/d1/status").write_text("1")
        fixture.connected(True)
        shell.terminate()
        assert shell.wait(timeout=60) == 0
    (dest / "restored").write_text(fixture.STATE.read_text())
