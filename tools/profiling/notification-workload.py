#!/usr/bin/env python3
"""Exercise retained notification layouts through the nested compositor's private application bus."""
import argparse
import csv
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import time


def session_address(recording):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        for line in (recording / "shell.log").read_text(errors="replace").splitlines():
            if line.startswith("Strata app environment: "):
                env_file = Path(line.removeprefix("Strata app environment: "))
                for entry in env_file.read_text().splitlines():
                    if entry.startswith("export DBUS_SESSION_BUS_ADDRESS="):
                        return shlex.split(entry.partition("=")[2])[0]
        time.sleep(0.05)
    raise RuntimeError("Strata did not publish its private application bus")


def preview_body(paragraphs, alternate):
    # The first six lines occupy the same geometry in every workload. The
    # sender changes a visible digit so each replacement needs a frame.
    lines = ["Build " + str(int(alternate)), "Compile", "Link", "Test", "Package", "Publish"]
    return "\n".join(lines + [f"Log entry {i:04d}" for i in range(paragraphs - len(lines))])


def desktop_workload(recording, post, call, replacements=False, preview=False, banner_actions=False):
    trace = recording / "frames.csv"
    def frames():
        with trace.open() as stream:
            return list(csv.DictReader(line for line in stream if line.endswith("\n")))

    def wait_submission(start):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if trace.exists() and any(row["view"] == "desktop" and row["submitted"] == "1"
                                      for row in frames()[start:]):
                return
            time.sleep(.05)
        raise RuntimeError("Expected a desktop submission. Start Strata on the desktop with --frames.")

    ids = []
    intervals = {}

    def measure(name, work):
        start = len(frames())
        work()
        recorded = frames()
        rows = recorded[start:]
        if any(row["view"] != "desktop" for row in rows):
            raise RuntimeError("The shell view changed during the desktop workload")
        intervals[name] = dict(first_row=start, evaluations=len(rows),
                               submissions=sum(int(row["submitted"]) for row in rows),
                               damage_pixels=sum(int(row["damage_pixels"]) for row in rows),
                               repair_pixels=sum(int(row["repair_pixels"]) for row in rows),
                               scene_us=sum(int(row["scene_us"]) for row in rows),
                               render_us=sum(int(row["render_us"]) for row in rows),
                               upload_bytes=sum(int(row["overlay_upload_bytes"]) for row in rows))

        for field in ("stage_pixels", "banner_underlay_uploads", "banner_underlay_upload_bytes"):
            if field in recorded[0]:
                intervals[name][field] = sum(int(row[field]) for row in rows)

    def add_history():
        for index in range(10):
            ids.append(post(index, urgency=0))
            time.sleep(.14)
        time.sleep(.35)

    wait_submission(0)
    time.sleep(1.5)
    try:
        if not (replacements or preview or banner_actions):
            measure("history_only", add_history)
        start = len(frames())
        if preview or banner_actions:
            active = post(102, urgency=2, body=preview_body(7, True))
        else:
            active = post(100, urgency=2, body="Working" if replacements else None)
        ids.append(active)
        wait_submission(start)
        time.sleep(.35)
        if replacements or preview or banner_actions:
            def replace(index, body, timeout=0, **options):
                if post(index, active, urgency=2, body=body, timeout=timeout, **options) != active:
                    raise RuntimeError("Replacing the active notification changed its ID")

            def series(kind):
                for index in range(12):
                    start = len(frames())
                    if kind == "title":
                        replace(101 + index % 2, "Working")
                    elif kind == "metadata":
                        replace(102, "Working", timeout=20000 + index)
                    else:
                        replace(102, "First\nSecond\nThird\nFourth" if index % 2 == 0 else "Working")
                    if kind != "metadata":
                        wait_submission(start)
                    time.sleep(.14)
                time.sleep(.35)

            def preview_edit(paragraphs, digit, **options):
                start = len(frames())
                replace(102, preview_body(paragraphs, digit), **options)
                wait_submission(start)

            def preview_series(paragraphs, **options):
                for index in range(12):
                    preview_edit(paragraphs, index % 2, **options)

            if banner_actions:
                measure("without_action", lambda: preview_series(7))
                measure("add_action", lambda: preview_edit(7, True, action=True))
                measure("with_action", lambda: preview_series(7, action=True))
                measure("remove_action", lambda: preview_edit(7, True))
                measure("after_removal", lambda: preview_series(7))
            elif preview:
                for paragraphs in (7, 512):
                    measure(f"paragraphs_{paragraphs}", lambda n=paragraphs: preview_series(n))
            else:
                for kind in ("title", "metadata", "height"):
                    measure(kind, lambda phase=kind: series(phase))
        else:
            measure("steady_banner", lambda: time.sleep(1.5))
            measure("behind_banner", add_history)
            start = len(frames())
            if post(101, active, urgency=2) != active:
                raise RuntimeError("Replacing the active banner changed its notification ID")
            wait_submission(start)
        start = len(frames())
        call("CloseNotification", str(active))
        ids.remove(active)
        wait_submission(start)
    finally:
        for notification_id in ids:
            call("CloseNotification", str(notification_id))
    report = "notification-replacements.json" if replacements else "notification-desktop.json"
    if banner_actions:
        report = "notification-actions.json"
    elif preview:
        report = "notification-preview.json"
    (recording / report).write_text(json.dumps(intervals, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    workload = parser.add_mutually_exclusive_group()
    workload.add_argument("--replacements", action="store_true", help="compare title, metadata and height updates of a visible banner")
    workload.add_argument("--banner-preview", action="store_true", help="compare expanded banners with seven and 512 input paragraphs")
    workload.add_argument("--banner-actions", action="store_true", help="measure visible edits before, during and after adding a banner action")
    workload.add_argument("--desktop", action="store_true", help="profile history-only updates and a steady banner on the desktop")
    args = parser.parse_args()
    recording = Path(os.environ["STRATA_RECORDING"])
    address = session_address(recording)

    def call(method, *arguments):
        command = ["gdbus", "call", "--address", address, "--dest", "org.freedesktop.Notifications",
                   "--object-path", "/org/freedesktop/Notifications",
                   "--method", f"org.freedesktop.Notifications.{method}", "--", *arguments]
        return subprocess.check_output(command, text=True, timeout=5).strip()

    if "Strata Shell" not in call("GetServerInformation"):
        raise RuntimeError("The notification service on the test bus is not Strata")

    def post(index, replace=0, urgency=1, body=None, timeout=0, action=False):
        if body is None:
            body = "Updated" if replace else "Original"
        actions = "['open', 'View log']" if action else "[]"
        reply = call("Notify", f"Source {index % 8}", str(replace), "dialog-information-symbolic",
                     f"Message {index}", body, actions, f"{{'urgency': <byte {urgency}>}}", str(timeout))
        match = re.fullmatch(r"\(uint32 (\d+),\)", reply)
        if match is None:
            raise RuntimeError(f"Unexpected notification ID reply {reply!r}")
        return int(match.group(1))

    if args.desktop or args.replacements or args.banner_preview or args.banner_actions:
        desktop_workload(recording, post, call, args.replacements, args.banner_preview, args.banner_actions)
        return

    start = time.monotonic()
    ids = [post(i) for i in range(64)]
    if len(set(ids)) != len(ids):
        raise RuntimeError("The notification service reused a live ID")
    filled = time.monotonic() - start
    time.sleep(1)
    for index in range(0, 64, 8):
        if post(index, ids[index]) != ids[index]:
            raise RuntimeError("Replacing a notification changed its ID")
    replaced = time.monotonic() - start
    time.sleep(1)
    for notification_id in ids:
        call("CloseNotification", str(notification_id))
    (recording / "notification-workload.json").write_text(json.dumps({
        "posted": len(ids), "replaced": 8, "closed": len(ids), "fill_seconds": filled,
        "replace_finished_seconds": replaced, "close_finished_seconds": time.monotonic() - start,
    }, indent=2))


if __name__ == "__main__":
    main()
