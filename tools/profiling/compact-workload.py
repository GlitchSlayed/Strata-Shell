#!/usr/bin/env python3
"""Exercise full, compact and reversed Quick Settings motion on a private Weston seat."""
import json
import os
from pathlib import Path
import time

settings = Path(os.environ["XDG_CONFIG_HOME"]) / "strata-shell/settings.json"
runtime = Path(os.environ["XDG_RUNTIME_DIR"])
config = json.loads(settings.read_text())
if not (config.get("compact_enabled") and config.get("compact_mode") == "demand"
        and config.get("remember_expanded") and not config.get("compact_expanded")):
    raise SystemExit("Use on-demand compact mode with remembered expansion and start collapsed")

pipe = runtime / "input.pipe"
if not pipe.is_fifo():
    raise SystemExit("Start the private Weston test seat before running the workload")

delays = [0.70, 0.70, 0.18, 0.70] * 3
applied = []
start = time.monotonic()
time.sleep(1)
with pipe.open("wb", buffering=0) as seat:
    seat.write(bytes((42, 1, 15, 1, 15, 0, 42, 0)))  # Shift+Tab selects the footer.
    time.sleep(0.2)
    expanded = False
    for interval in delays:
        seat.write(bytes((28, 1, 28, 0)))
        expanded = not expanded
        deadline = time.monotonic() + 2
        while json.loads(settings.read_text()).get("compact_expanded", False) != expanded:
            if time.monotonic() >= deadline:
                raise RuntimeError("Quick Settings did not acknowledge the density change")
            time.sleep(0.02)
        applied.append({"expanded": expanded, "acknowledged_seconds": time.monotonic() - start})
        time.sleep(interval)

recording = Path(os.environ["STRATA_RECORDING"])
(recording / "compact-workload.json").write_text(json.dumps(applied, indent=2))
