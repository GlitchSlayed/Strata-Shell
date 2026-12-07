#!/usr/bin/env python3
"""Test native DRM cable notifications and open GTK controls in the dual VKMS guest."""
import argparse
from contextlib import ExitStack
import fcntl
import importlib
import json
import os
from pathlib import Path
import re
import subprocess
import time

modes = importlib.import_module("vkms-mode-disconnect")
PRIMARY, SECONDARY = "Virtual-2", "Virtual-1"


def read(path):
    return json.loads(path.read_text())


def watched_group(mirror):
    out = modes.RESULTS / ("mirror" if mirror else "extended")
    out.mkdir(parents=True)
    with ExitStack() as stack:
        primary_mode = (800, 600, 60) if mirror else (1024, 768, 60)
        stack.enter_context(modes.initial_mode(PRIMARY, *primary_mode))
        stack.enter_context(modes.initial_mode(SECONDARY, 800, 600, 56))
        before = modes.STATE.read_text()
        (out / "before.txt").write_text(before)
        log = stack.enter_context((out / "shell.log").open("w"))
        shell = subprocess.Popen(["/bin/strata-shell", "--kms", modes.CARD, PRIMARY,
                                  "--mirror" if mirror else "--extend", SECONDARY,
                                  "--allow-software-rendering", "--shared-session-bus"],
                                 env=dict(os.environ, STRATA_PROFILE_OUTPUT_QUEUE=str(out / "queue.csv")),
                                 stdout=log, stderr=log)
        try:
            display = modes.wait(lambda: re.search(r"^Strata Wayland socket: (.+)$",
                                 (out / "shell.log").read_text(), re.M), "startup", 100)[1]
            app = dict(os.environ, WAYLAND_DISPLAY=display)
            base = Path(app["XDG_RUNTIME_DIR"]) / (display + ".strata-display.json")
            status = base if mirror else Path(str(base) + ".1")
            queue = out / ("queue.csv" if mirror else "queue.csv.1")
            modes.wait(lambda: queue.exists() and "page_flip" in queue.read_text(), "initial presentation", 100)
            startup = read(status)
            primary_stat = base.stat()
            probe = next(p for p in Path(f"/proc/{shell.pid}/task").iterdir()
                         if (p / "comm").read_text().strip() == "strata-hotplug")
            def cpu():
                return int((probe / "schedstat").read_text().split()[0])
            def change(connected):
                begin = time.monotonic_ns()
                modes.CONNECTOR.write_text("1" if connected else "2")
                want = [] if connected else [SECONDARY]
                deadline = time.monotonic() + 25
                while (observed := read(status)).get("disconnected", []) != want:
                    if time.monotonic() >= deadline:
                        raise RuntimeError(("Missing connector notification", observed, want))
                    time.sleep(.001)
                assert {k:v for k,v in observed.items() if k != "disconnected"} == startup
                return {"connected": connected, "elapsed_ns": time.monotonic_ns() - begin, "status": observed}

            results = {"startup": startup}
            # No Settings client is connected while these events are delivered.
            clock = time.monotonic_ns()
            idle = cpu()
            time.sleep(1)
            results["idle_ns"] = time.monotonic_ns() - clock
            results["idle_probe_cpu_ns"] = cpu() - idle
            recorded = cpu()
            results["transitions"] = [change(value) for value in (False, True) * 4]
            results["probe_cpu_ns"] = cpu() - recorded
            if not mirror:
                results["unaffected_status_unchanged"] = base.stat().st_ino == primary_stat.st_ino
                assert results["unaffected_status_unchanged"]
                saved = modes.CONFIG.read_bytes()
                with modes.CONFIG.with_name("settings.lock").open("a") as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX)
                    proc = subprocess.Popen(["/bin/native-arrangement", SECONDARY, "1024", "0"],
                                            env=app, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                    modes.wait(lambda: re.search(rf"-> FLOCK\s+ADVISORY\s+WRITE {proc.pid} ", Path("/proc/locks").read_text()),
                               "arrangement writer waiting on the shared settings lock")
                    change(False)
                _, err = proc.communicate(timeout=30)
                assert proc.returncode and b"Virtual-1 is disconnected" in err, err
                assert modes.CONFIG.read_bytes() == saved
                results["locked_arrangement_error"] = err.decode().strip()
                results["surviving_crc"] = modes.primary_frame(app, PRIMARY)
                change(True)
            with (out / "gtk.log").open("w") as log:
                gtk = subprocess.run(["/bin/settings-tests", "--ignored", "--exact",
                        "monitor_editor::modes::tests::native_hotplug_reverts_the_open_dialog_and_recovers_controls",
                        "--nocapture"], env=dict(app, STRATA_TEST_NATIVE_HOTPLUG="1", GTK_A11Y="none",
                        GDK_BACKEND="wayland", GSK_RENDERER="cairo"), stdout=log, stderr=log, timeout=160)
            assert gtk.returncode == 0, (out / "gtk.log").read_text()
            assert "1 passed; 0 failed" in (out / "gtk.log").read_text()
            assert read(status) == startup
            (out / "report.json").write_text(json.dumps(results, indent=2))
            print("verified", out.name, flush=True)
        finally:
            modes.CONNECTOR.write_text("1")
            shell.terminate()
            assert shell.wait(timeout=60) == 0
        assert not status.exists() and not base.exists()
        after = modes.STATE.read_text()
        (out / "restored.txt").write_text(after)
        stable = lambda s: re.sub(r"^\s*(?:mode|active|planes|connectors|color_mgmt)_changed=[01]$", "", s, flags=re.M)
        assert stable(before) == stable(after)


def reference():
    """Check the previous release's behavior when only the cable changes."""
    out = modes.RESULTS / "reference"
    out.mkdir(parents=True)
    saved = modes.CONFIG.read_bytes()
    with modes.initial_mode(PRIMARY, 1024, 768, 60), modes.initial_mode(SECONDARY, 800, 600, 56):
        with (out / "shell.log").open("w") as log:
            shell = subprocess.Popen(["/bin/reference-shell", "--kms", modes.CARD, PRIMARY, "--extend", SECONDARY,
                                      "--allow-software-rendering", "--shared-session-bus"], stdout=log, stderr=log)
            try:
                display = modes.wait(lambda: re.search(r"^Strata Wayland socket: (.+)$",
                                     (out / "shell.log").read_text(), re.M), "reference startup", 90)[1]
                path = Path(os.environ["XDG_RUNTIME_DIR"]) / (display + ".strata-display.json.1")
                before = read(path)
                modes.CONNECTOR.write_text("2")
                time.sleep(1)
                assert read(path) == before
                result = subprocess.run(["/bin/reference-arrangement", SECONDARY, "1024", "0"],
                                        env=dict(os.environ, WAYLAND_DISPLAY=display), capture_output=True, timeout=40)
                assert result.returncode == 0, result.stderr
                assert read(modes.CONFIG).get("native_layouts")
                (out / "result.json").write_text(json.dumps({"published": read(path), "exit":result.returncode,
                                                            "saved":read(modes.CONFIG)["native_layouts"]}, indent=2))
            finally:
                modes.CONNECTOR.write_text("1")
                shell.terminate()
                assert shell.wait(timeout=60) == 0
                modes.CONFIG.write_bytes(saved)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true", help="also run the previous shell and arrangement client")
    if parser.parse_args().reference:
        reference()
    watched_group(False)
    watched_group(True)
