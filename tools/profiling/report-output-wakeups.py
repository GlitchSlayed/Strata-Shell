#!/usr/bin/env python3
"""Verify output wakeups and summarize main Wayland thread costs across connector changes."""
import argparse
import csv
import importlib
import json
import re
from pathlib import Path
from statistics import median

from eventfd_trace import completed_polls, eventfd_writes

modes = importlib.import_module("verify-vkms-modes")
STAGES = ("both", "primary", "blackout", "secondary", "restored")


def summarize(folder, reference):
    initial = modes.stable(folder / "before")
    if initial != modes.stable(folder / "shutdown-state"):
        raise ValueError(f"{folder}: DRM state changed at shutdown before cable reconnection")
    # Reconnecting without a DRM master lets the guest framebuffer console select
    # its preferred timings. Framebuffer, routing and other plane state must survive.
    def without_geometry(state):
        return re.sub(r"^\s*(?:mode: |crtc-pos=|src-pos=).+$", "", state, flags=re.M)
    if without_geometry(initial) != without_geometry(modes.stable(folder / "restored-state")):
        raise ValueError(f"{folder}: post-reconnection framebuffer or controller routing changed")
    data = json.loads((folder / "report.json").read_text())
    rates = {}
    signals = {}
    for stage in STAGES:
        observation = data[stage]
        trace = observation["trace"]
        interval = (trace["end_ns"] - trace["start_ns"]) / 1e9
        if interval < 2:
            raise ValueError(f"{stage}: insufficient trace interval")
        rows = (folder / (stage + ".strace")).read_text().splitlines()
        counts = eventfd_writes(rows, trace["start_ns"], trace["end_ns"])
        if counts != trace["eventfd_writes"]:
            raise ValueError(f"{stage}: independent counts differ from guest")
        signals[stage] = set(counts)
        samples = observation["untraced"]
        if len(samples) != 3 or any(s["elapsed_ns"] < 1e9 for s in samples):
            raise ValueError(f"{stage}: incomplete untraced intervals")
        def per_second(key, unit=1):
            return round(median(s[key] * 1e9 / s["elapsed_ns"] / unit for s in samples), 2)
        rates[stage] = dict(eventfd_writes_per_second=round(sum(counts.values()) / interval, 2),
                            writes_per_second=per_second("writes"),
                            voluntary_switches_per_second=per_second("voluntary_switches"),
                            cpu_ms_per_second=per_second("cpu_ns", 1e6))
        if "completed_epoll" in trace:
            polls = completed_polls(rows, trace["start_ns"], trace["end_ns"])
            if polls != trace["completed_epoll"] or observation["pss_kib"] <= 0:
                raise ValueError(f"{stage}: invalid dispatch-wait or memory observation")
            rates[stage].update(completed_polls_per_second=round(polls / interval, 2),
                                pss_mib=round(observation["pss_kib"] / 1024, 2))
    both = signals["both"]
    if len(both) != 2 or signals["restored"] != both:
        raise ValueError("both output descriptors must resume after reconnect")
    if reference:
        if any(fds != both for fds in signals.values()):
            raise ValueError("reference periodic signals changed with cable state")
    elif (signals["blackout"] or len(signals["primary"]) != 1 or len(signals["secondary"]) != 1
          or (signals["primary"] | signals["secondary"]) != both):
        raise ValueError("disconnected output still wakes or surviving output stopped waking")
    for filename in ("frames.csv", "frames.csv.1"):
        with (folder / filename).open() as stream:
            labels = [r["view"] == "offline" for r in csv.DictReader(stream) if r["submitted"] == "1"]
        transitions = [v for i, v in enumerate(labels) if i == 0 or labels[i-1] != v]
        if transitions != [False, True, False, True]:
            raise ValueError(f"{filename}: missing blank, recovery or final blank")
    return {"stages": rates, "shutdown_ms": round(data["shutdown_ns"] / 1e6, 2),
            "post_reconnection_modes": modes.timings(folder / "restored-state")}


def verify_mode(folder):
    def read(stage):
        return json.loads((folder / (stage + ".json")).read_text())
    expectations = (("initial", [800, 600], False), ("live-preview", [640, 480], False),
                    ("parked-preview", [640, 480], True),
                    ("parked-expiry", [800, 600], True), ("reconnected", [800, 600], False))
    for stage, size, parked in expectations:
        heads = read(stage)
        if (len(heads) != 2 or any(bool(head.get("disconnected")) != parked for head in heads)
                or heads[1]["pixels"] != size or heads[1]["size"] != size):
            raise ValueError(f"{stage}: incorrect Wayland output or connector state")
        drm = modes.timings(folder / (stage + ".drm"))
        if not all((*head["pixels"], head["refresh_mhz"]) in drm.values() for head in heads):
            raise ValueError(f"{stage}: published timings differ from kernel")
    if (read("initial")[1]["refresh_mhz"] != read("parked-expiry")[1]["refresh_mhz"]
            or "expired" not in (folder / "keep-error").read_text()
            or modes.stable(folder / "before") != modes.stable(folder / "restored")):
        raise ValueError("expired mode was persisted or controller state changed")
    if (folder / "parked-scale.json").exists():
        for stage, expected in (("parked-scale", [640, 480]), ("parked-scale-reset", [800, 600])):
            heads = read(stage)
            if (not all(h["disconnected"] == h["connectors"] for h in heads)
                    or heads[1]["size"] != expected or heads[1]["pixels"] != [800, 600]
                    or modes.timings(folder / (stage + ".drm")) != modes.timings(folder / "parked-expiry.drm")):
                raise ValueError(f"{stage}: offline logical and physical dimensions differ from expected")
    return "Recovered 800x600 while both cables were unplugged"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    parser.add_argument("--mode", type=Path)
    parser.add_argument("--parked-service", action="store_true",
                        help="Compare to the release that already suppresses per-output signals")
    args = parser.parse_args()
    report = {name: summarize(args.results / name, name == "reference" and not args.parked_service)
              for name in ("reference", "revised") if (args.results / name).is_dir()}
    if "revised" not in report:
        parser.error("missing revised results")
    if args.parked_service:
        for name, data in report.items():
            observed = data["stages"]["blackout"].get("completed_polls_per_second")
            if observed is None or (name == "reference" and observed < 5) or (name == "revised" and observed > 1):
                raise ValueError(f"{name}: expected the idle session timer to wake only the previous release")
    if args.mode:
        if args.parked_service and not (args.mode / "parked-scale.json").exists():
            raise ValueError("missing the parked settings-change replay")
        report["mode"] = verify_mode(args.mode)
    print(json.dumps(report, indent=2))
