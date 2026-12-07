#!/usr/bin/env python3
"""Replay three brightness changes with a private Weston seat and mock backlight."""
import os
from pathlib import Path
import shutil
import time

runtime = Path(os.environ["XDG_RUNTIME_DIR"])
fixture = Path(__file__).resolve().parent / "fixtures" / "brightnessctl"
command = shutil.which("brightnessctl")
if not command or not fixture.samefile(command):
    raise SystemExit("The indicator workload requires tools/profiling/fixtures first on PATH")

start = time.monotonic()
for deadline, key, expected in [(1.2, 225, 47), (3.5, 224, 42), (5.8, 225, 47)]:
    time.sleep(max(0, start + deadline - time.monotonic()))
    with (runtime / "input.pipe").open("wb", buffering=0) as seat:
        seat.write(bytes([key, 1, key, 0]))
    level = runtime / "level"
    for _ in range(30):
        if level.exists() and level.read_text().strip() == str(expected):
            break
        time.sleep(0.04)
    else:
        raise RuntimeError(f"Backlight did not acknowledge {expected}%")
