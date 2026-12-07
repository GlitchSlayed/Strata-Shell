#!/usr/bin/env python3
"""Drive a private Weston test seat. Times are seconds from shell readiness."""
import os
from pathlib import Path
import time

ESC, SUPER, A, S, RIGHT = 1, 125, 30, 31, 106
sequence = [
    (0.8, [ESC]), (1.5, [SUPER, S]), (2.5, [ESC]),
    (3.0, [SUPER, A]), (4.0, [RIGHT]), (4.5, [ESC]),
    (5.0, [SUPER, S]), (6.0, [ESC]), (6.5, [SUPER, A]), (7.3, [ESC]),
    (8.0, [SUPER, S]), (9.0, [ESC]), (9.5, [SUPER, A]),
    (10.5, [RIGHT]), (11.0, [ESC]),
]
start = time.monotonic()
pipe = Path(os.environ["XDG_RUNTIME_DIR"]) / "input.pipe"
for deadline, keys in sequence:
    time.sleep(max(0, start + deadline - time.monotonic()))
    press = bytes(v for key in keys for v in (key, 1))
    release = bytes(v for key in reversed(keys) for v in (key, 0))
    with pipe.open("wb", buffering=0) as seat:
        seat.write(press + release)
