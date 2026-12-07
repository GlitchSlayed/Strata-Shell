#!/usr/bin/env python3
"""Exercise the live inspector through a private Weston test seat and Strata's regular shortcuts."""
import argparse
import csv
from datetime import date, timedelta
import json
import os
from pathlib import Path
import shlex
import signal
import statistics
import subprocess
import tempfile
import time

from shell_inspect import read_socket, at_point, walk


def check_tree(output):
    def visit(nodes, bounds):
        ids = set()
        x, y, w, h = bounds
        for node in nodes:
            assert node["id"] not in ids, node
            ids.add(node["id"])
            nx, ny, nw, nh = node["bounds"]
            assert x <= nx < nx + nw <= x + w and y <= ny < ny + nh <= y + h, node
            assert node["name"] and node["role"], node
            visit(node.get("children", ()), node["bounds"])
    visit(output["surfaces"], (0, 0, *output["size"]))


def frames(path):
    with path.open() as stream:
        return sum(row["submitted"] == "1" for row in csv.DictReader(line for line in stream if line.endswith("\n")))


def run(args, private):
    dest = args.output.resolve()
    dest.mkdir(parents=True)
    config = private / "config" / "strata-shell" / "settings.json"
    config.parent.mkdir(parents=True)
    config.write_text(json.dumps(dict(icon_theme="Yaru", output_scale=args.scale, import_clocks=False,
                                      shortcuts={"focus-active-notification": ["F8"]})))
    log = dest / "shell.log"
    trace = dest / "frames.csv"
    env = dict(os.environ, XDG_CONFIG_HOME=str(config.parents[1]), XDG_STATE_HOME=str(private / "state"),
               XDG_CACHE_HOME=str(private / "cache"), XDG_DATA_HOME=str(private / "data"),
               GSETTINGS_BACKEND="memory", STRATA_PROFILE_FRAMES=str(trace))
    command = [args.shell, "--fullscreen", "--inspect"]
    if args.allow_software_rendering:
        command.append("--allow-software-rendering")
    runtime = Path(env["XDG_RUNTIME_DIR"])
    with log.open("w") as stream:
        shell = subprocess.Popen(command, env=env, stdout=stream, stderr=stream, start_new_session=True)
    try:
        def wait(fn):
            end = time.monotonic() + 15
            while time.monotonic() < end:
                if shell.poll() is not None:
                    raise RuntimeError(f"Strata exited; see {log}")
                value = fn()
                if value:
                    return value
                time.sleep(.035)
            raise RuntimeError(f"timed out waiting for {fn.__name__}; see {log}")

        def logged(prefix):
            return next((s[len(prefix):] for s in log.read_text().splitlines() if s.startswith(prefix)), None)
        socket_path = runtime / wait(lambda: logged("Strata inspector socket: "))
        app_env = Path(wait(lambda: logged("Strata app environment: ")))
        session = dict(shlex.split(line)[1].split("=", 1) for line in app_env.read_text().splitlines()
                       if line.startswith("export "))
        wait(lambda: trace.exists() and frames(trace))
        time.sleep(1.5)

        def snapshot():
            return read_socket(socket_path)

        def key(*codes):
            fd = os.open(runtime / "input.pipe", os.O_WRONLY | os.O_NONBLOCK)
            with os.fdopen(fd, "wb", buffering=0) as seat:
                seat.write(bytes(n for c in codes for n in (c, 1)) +
                           bytes(n for c in reversed(codes) for n in (c, 0)))

        def until(label, condition):
            def matches():
                tree = snapshot()
                nodes = dict(walk(tree["outputs"][0]["surfaces"]))
                return (tree, nodes) if condition(nodes) else None
            tree, nodes = wait(matches)
            out = tree["outputs"][0]
            check_tree(out)
            assert out["scale"] == args.scale, out
            (dest / (label + ".json")).write_text(json.dumps(tree, ensure_ascii=False, indent=2))
            return nodes

        tasks = Path(f"/proc/{shell.pid}/task")
        ui = tasks / str(shell.pid)
        writer = next(task for task in tasks.iterdir()
                      if (task / "comm").read_text().strip() == "strata-inspector"[:15])
        def cpu_ns(task):
            return int((task / "schedstat").read_text().split()[0])

        def measure():
            # A large software output may still be submitting its first popup frames.
            before = frames(trace)
            quiet_since = time.monotonic()
            deadline = quiet_since + 10
            while time.monotonic() - quiet_since < .75:
                time.sleep(.05)
                current = frames(trace)
                if current != before:
                    before, quiet_since = current, time.monotonic()
                if time.monotonic() >= deadline:
                    raise RuntimeError("frame stream did not settle for the inspector benchmark")
            times = []
            cpu = [cpu_ns(ui), cpu_ns(writer)]
            for _ in range(50):
                start = time.monotonic_ns()
                out = snapshot()["outputs"][0]
                times.append((time.monotonic_ns() - start) / 1000)
                check_tree(out)
            return dict(queries=len(times), median_us=round(statistics.median(times), 1),
                        p95_us=round(sorted(times)[47], 1), submitted_during_queries=frames(trace) - before,
                        ui_cpu_us_per_query=round((cpu_ns(ui) - cpu[0]) / 1000 / len(times), 1),
                        writer_cpu_us_per_query=round((cpu_ns(writer) - cpu[1]) / 1000 / len(times), 1),
                        round_trip_us=times)

        costs = {"panel": measure()}

        key(56, 60)  # Alt+F2
        entry = "/run-dialog/command"
        dialog = until("run-open", lambda n: n.get(entry, {}).get("focused"))
        assert "/panel" not in dialog and dialog[entry]["text"] == {"content": "", "caret": 0}
        for code in (20, 18, 31, 20):
            key(code)
        until("run-edit", lambda n: n[entry]["text"] == {"content": "test", "caret": 4})
        key(42, 102)  # Shift+Home selects back to the start
        until("run-selection", lambda n: n[entry]["text"] == {"content": "test", "caret": 0, "selection": [0, 4]})
        costs["run-dialog"] = measure()
        key(1)
        until("run-closed", lambda n: "/panel" in n and entry not in n)

        key(29, 56, 15)  # Ctrl+Alt+Tab, then Tab to the clock.
        until("panel-focus", lambda n: n["/panel/activities"]["focused"])
        key(15)
        until("clock-focus", lambda n: n["/panel/clock"]["focused"])
        key(28)
        selected = lambda n: next((v["id"] for p, v in n.items() if p.startswith("/calendar/dates/") and v["focused"]), None)
        days = until("calendar", selected)
        costs["calendar"] = measure()
        first = date.fromisoformat(selected(days))
        assert len([p for p in days if p.startswith("/calendar/dates/")]) > 7
        key(106)  # Right on the LTR test seat
        expected = str(first + timedelta(days=1))
        days = until("calendar-next", lambda n: selected(n) == expected)
        node = days["/calendar/dates/" + expected]
        x, y, w, h = node["bounds"]
        assert at_point([days["/calendar"]], (x + w // 2, y + h // 2))[-1] == node
        key(1)
        until("closed", lambda n: "/calendar" not in n)

        dbus = ["gdbus", "call", "--address", session["DBUS_SESSION_BUS_ADDRESS"],
                "--dest", "org.freedesktop.Notifications", "--object-path", "/org/freedesktop/Notifications"]
        subprocess.run([*dbus, "--method", "org.freedesktop.Notifications.Notify", "Inspector Fixture", "0",
                        "", "Inspector message", "Native notification", "['open','Read']", "{}", "0"],
                       check=True, capture_output=True)
        banner = until("banner", lambda n: any(k.startswith("/banner-") for k in n))
        banner_id = next(k for k in banner if k.startswith("/banner-") and k.count("/") == 1)
        key(66)  # F8, focus the active notification
        until("banner-focus", lambda n: any(v["focused"] for k, v in n.items() if k.startswith(banner_id + "/")))
        key(125, 31)  # Super+S
        quick = until("quick", lambda n: n.get("/quick-settings/control-4", {}).get("focused") and ("/notification-history" in n) == (args.history == "visible"))
        costs["quick-settings"] = measure()
        assert "/calendar" not in quick
        # Walk the enabled quick controls and open the power menu via its focused button.
        for _ in range(16):
            if quick["/quick-settings/control-8"]["focused"]:
                break
            old = next((p for p, v in quick.items() if p.startswith("/quick-settings/") and v["focused"]), None)
            key(15)
            quick = until("quick-tab", lambda n: any(p != old and v["focused"] for p, v in n.items() if p.startswith("/quick-settings/")))
        assert quick["/quick-settings/control-8"]["focused"]
        key(28)
        power = until("power", lambda n: "/quick-settings/back" in n and any(k.startswith("/quick-settings/row-") and v["focused"] for k,v in n.items()))
        costs["power"] = measure()
        assert "/notification-history" not in power and "/quick-settings/control-4" not in power
        key(105)  # Left backs out of the submenu without activating a power operation.
        quick = until("power-back", lambda n: "/quick-settings/control-8" in n and "/quick-settings/back" not in n)
        if args.history == "visible":
            pin = next(p for p in quick if p.startswith("/notification-history/pin-"))
            for _ in range(len(quick) + 1):
                if quick[pin]["focused"]:
                    break
                old = next((p for p, v in quick.items() if v["focused"]), None)
                key(15)
                quick = until("history-tab", lambda n: any(p != old and v["focused"] for p, v in n.items()))
            assert quick[pin]["focused"] and not quick[pin]["checked"]
            key(28)
            until("pinned", lambda n: n.get(pin, {}).get("checked"))
            key(28)
            until("unpinned", lambda n: pin in n and not n[pin]["checked"])
        summary = dict(scale=args.scale, history=args.history, surfaces=costs,
                       date_moved=[str(first), expected], output=snapshot()["outputs"][0]["size"])
        (dest / "summary.json").write_text(json.dumps(summary, indent=2))
        print(json.dumps({surface: {k: v for k, v in stats.items() if k != "round_trip_us"}
                          for surface, stats in costs.items()}))
    finally:
        if shell.poll() is None:
            os.killpg(shell.pid, signal.SIGTERM)
        try:
            shell.wait(timeout=4)
        except subprocess.TimeoutExpired:
            os.killpg(shell.pid, signal.SIGKILL)
            shell.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shell", default="strata-shell")
    parser.add_argument("--output", type=Path, required=True, help="new output directory")
    parser.add_argument("--history", choices=("visible", "hidden"), default="visible", help="expected notification history on this logical viewport")
    parser.add_argument("--scale", type=float, default=1.0)
    parser.add_argument("--allow-software-rendering", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="strata-inspector-") as directory:
        run(args, Path(directory))
