#!/usr/bin/env python3
"""Exercise native mode transactions inside the disposable two-output VKMS test guest."""
import argparse
import fcntl
import importlib
import io
import json
import os
import re
import select
import socket
import subprocess
import time
from contextlib import contextmanager, ExitStack
from pathlib import Path

from PIL import Image

CARD = "/dev/dri/card0"
STATE = Path("/sys/kernel/debug/dri/0/state")
CONNECTOR = Path("/sys/kernel/config/vkms/dual/connectors/d0/status")
STATUS = Path("/sys/class/drm/card0-Virtual-1/status")
CONFIG = Path(os.environ["XDG_CONFIG_HOME"]) / "strata-shell/settings.json"
RESULTS = Path("/tmp/results")


def wait(read, description, timeout=40):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        value = read()
        if value:
            return value
        time.sleep(.05)
    raise RuntimeError(f"Timed out waiting for {description}")


@contextmanager
def initial_mode(name, width, height, rate):
    connector = re.search(rf"^connector\[(\d+)\]: {name}$", STATE.read_text(), re.M)[1]
    with subprocess.Popen(["/bin/set-mode", CARD, connector, str(width), str(height), str(rate)],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as helper:
        try:
            assert helper.stdout.readline() == b"READY\n"
            yield
        finally:
            helper.communicate(b"\n", timeout=30)
            assert helper.returncode == 0


def connected(value):
    requested = "1" if value else "2"
    CONNECTOR.write_text(requested)
    assert CONNECTOR.read_text().strip() == requested
    with (RESULTS / "connector-status.log").open("a") as log:
        print("configfs", requested, "cached", STATUS.read_text().strip(), file=log)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mirror", action="store_true")
    parser.add_argument("--baseline", action="store_true", help="Record acceptance by the earlier binary")
    args = parser.parse_args()
    RESULTS.mkdir(exist_ok=True)
    evidence = {}
    primary, secondary = "Virtual-2", "Virtual-1"
    env = dict(os.environ, STRATA_PROFILE_OUTPUT_QUEUE=str(RESULTS / "queue.csv"))
    with ExitStack() as stack:
        primary_start = (800, 600, 60) if args.mirror else (1024, 768, 60)
        stack.enter_context(initial_mode(primary, *primary_start))
        stack.enter_context(initial_mode(secondary, 800, 600, 56))
        before = STATE.read_text()
        (RESULTS / "startup-state").write_text(before)
        log = stack.enter_context((RESULTS / "shell.log").open("w"))
        shell = subprocess.Popen(["/bin/strata-shell", "--kms", CARD, primary,
                                  "--mirror" if args.mirror else "--extend", secondary,
                                  "--allow-software-rendering", "--shared-session-bus"],
                                 env=env, stdout=log, stderr=log)
        try:
            display = wait(lambda: re.search(r"^Strata Wayland socket: (.+)$",
                           (RESULTS / "shell.log").read_text(), re.M), "startup", 100)[1]
            app = dict(env, WAYLAND_DISPLAY=display)
            def heads():
                return json.loads(subprocess.check_output(["/bin/native-arrangement"], env=app, timeout=20))
            head = heads()[0 if args.mirror else 1]
            original = (*head["pixels"], head["refresh_mhz"])
            alternate = next((m["width"], m["height"], m["refresh_mhz"]) for m in head["modes"]
                             if (m["width"], m["height"]) == (800, 600) and m["refresh_mhz"] != original[2])
            def preview(mode, name=secondary, ready=True):
                process = subprocess.Popen(["/bin/native-arrangement", "preview", name, *map(str, mode)],
                                           env=app, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                if ready:
                    assert select.select([process.stdout], [], [], 30)[0]
                    assert process.stdout.readline().startswith(b"Preview active"), process.stderr.read()
                return process
            def finish(process, action, success):
                _, err = process.communicate((action + "\n").encode(), timeout=30)
                assert (process.returncode == 0) == success, (action, process.returncode, err)
                if not success:
                    assert secondary in err.decode() and "disconnected" in err.decode(), err
                return {"exit": process.returncode, "error": err.decode().strip()}
            status = Path(app["XDG_RUNTIME_DIR"]) / (display + ".strata-display.json" + ("" if args.mirror else ".1") + ".mode")
            queue = RESULTS / ("queue.csv" if args.mirror else "queue.csv.1")
            wait(lambda: queue.exists() and "page_flip" in queue.read_text(), "first presentation", 80)
            evidence["current_mode_profile"] = profile_current(status, original, shell.pid)
            connected(False)
            evidence["unplugged_same_mode"] = finish(preview(original, ready=False), "revert", args.baseline)
            connected(True)
            unchanged = preview(original)
            connected(False)
            evidence["release_unchanged"] = finish(unchanged, "revert", True)
            connected(True)
            finish(preview(original), "keep", True)
            saved = CONFIG.read_bytes()
            evidence["saved_before"] = json.loads(saved)["native_modes"]
            trial = preview(alternate)
            with CONFIG.with_name("settings.lock").open("a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                trial.stdin.write(b"keep\n")
                trial.stdin.flush()
                def saving():
                    try:
                        return any((tid / "comm").read_text().startswith("strata-display-")
                                   for tid in Path(f"/proc/{shell.pid}/task").iterdir())
                    except FileNotFoundError:
                        return False
                wait(saving, "settings thread awaiting its lock")
                connected(False)
                assert trial.poll() is None and CONFIG.read_bytes() == saved
            _, err = trial.communicate(timeout=30)
            evidence["disconnected_keep"] = {"exit": trial.returncode, "error": err.decode().strip()}
            assert (trial.returncode == 0) == args.baseline, err
            evidence["saved_after"] = json.loads(CONFIG.read_bytes())["native_modes"]
            if not args.baseline:
                assert b"disconnected" in err and secondary.encode() in err
                assert CONFIG.read_bytes() == saved
                wait(lambda: heads()[0 if args.mirror else 1]["refresh_mhz"] == original[2], "rollback")
                (RESULTS / "rollback-state").write_text(STATE.read_text())
                if not args.mirror:
                    other = heads()[0]
                    finish(preview((*other["pixels"], other["refresh_mhz"]), primary), "keep", True)
                    evidence["live_primary_crc"] = primary_frame(app, primary)
                    evidence["other_output_keep"] = True
            connected(True)
            finish(preview(alternate), "revert", True)
            finish(preview(alternate), "keep", True)
            evidence["reconnected"] = json.loads(CONFIG.read_text())["native_modes"]
            evidence["timings"] = [original, alternate]
            evidence["mirror"] = args.mirror
        finally:
            connected(True)
            shell.terminate()
            assert shell.wait(timeout=60) == 0
        stable = lambda s: re.sub(r"^\s*(?:mode|active|planes|connectors|color_mgmt)_changed=[01]$", "", s, flags=re.M)
        after = STATE.read_text()
        (RESULTS / "restored-state").write_text(after)
        assert stable(before) == stable(after)
    (RESULTS / "report.json").write_text(json.dumps(evidence, indent=2))


def profile_current(status, mode, pid):
    """Time the display control socket, excluding discovery and client process startup."""
    values = dict(zip(("width", "height", "refresh_mhz"), mode))
    request = json.dumps({"Preview": {"current": values, "requested": values}}).encode()
    metrics = Path(f"/proc/{pid}")
    def cpu():
        total = 0
        for task in (metrics / "task").glob("*/schedstat"):
            try:
                total += int(task.read_text().split()[0])
            except FileNotFoundError:
                continue
        return total
    def pss():
        return int(re.search(r"^Pss:\s+(\d+)", (metrics / "smaps_rollup").read_text(), re.M)[1])
    timings = []
    address = status.with_name("measurement-owner")
    with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as owner:
        owner.bind(str(address))
        try:
            owner.connect(str(status))
            owner.settimeout(25)
            for sample in range(8):
                if sample == 1:
                    memory_before, cpu_before = pss(), cpu()
                begin = time.monotonic_ns()
                owner.send(request)
                assert json.loads(owner.recv(2048)) == {"Ok": None}
                applied = time.monotonic_ns()
                owner.send(b'"Revert"')
                assert json.loads(owner.recv(2048)) == {"Ok": None}
                if sample:
                    timings.append([applied - begin, time.monotonic_ns() - applied])
            cpu_ns = cpu() - cpu_before
            return {"round_trip_ns": timings, "shell_cpu_ns": cpu_ns, "pss_kib": [memory_before, pss()]}
        finally:
            address.unlink()


def primary_frame(env, name):
    mirror = importlib.import_module("verify-vkms-mirror")
    overlay = importlib.import_module("verify-vkms-overlay")
    with subprocess.Popen(["/bin/extended-client"], env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as client:
        try:
            assert select.select([client.stdout], [], [], 30)[0]
            assert client.stdout.readline().startswith(b"ready ")
            client.stdin.write(f"{name} 2299d4\n".encode())
            client.stdin.flush()
            assert select.select([client.stdout], [], [], 45)[0]
            assert client.stdout.readline().decode().strip() == f"{name} 2299d4 1024 768"

            def capture():
                for head in mirror.controllers(STATE.read_text()).values():
                    planes = head["planes"]
                    if len(planes) != 1 or planes[0]["rect"] != [1024, 768, 0, 0]:
                        continue
                    plane = planes[0]
                    raw = subprocess.check_output(["/bin/read-primary", CARD, str(plane["plane"])], timeout=30)
                    image = overlay.sampled_plane(Image.open(io.BytesIO(raw)), plane).convert("RGB")
                    if image.getcolors(1) != [(1024 * 768, (34, 153, 212))]:
                        continue
                    crc = overlay.kernel_crc(STATE.parent, head["name"])
                    if crc == overlay.reference_crc(image):
                        image.save(RESULTS / "connected-primary.png")
                        return crc
            return wait(capture, "independent primary frame", 60)
        finally:
            client.stdin.close()
            if client.poll() is None:
                try:
                    client.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    client.kill()


if __name__ == "__main__":
    main()
