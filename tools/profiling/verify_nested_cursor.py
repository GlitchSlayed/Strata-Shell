"""Validate private Weston cursor attachments, not the compositor's desktop raster."""
import os
from pathlib import Path
import re
import select
import subprocess
import sys
import time


def check_surface(pipe, results, expected):
    # A frame callback only means Strata handed the image to Winit. Wait for
    # the host to import it, not for an assumed presentation latency.
    deadline = time.monotonic() + 2
    observed = None
    while time.monotonic() < deadline:
        pipe.write(b"p")
        while time.monotonic() < deadline:
            line = results.readline()
            if line.startswith("cursor "):
                observed = line.strip()
                break
            if not line:
                time.sleep(0.003)
        if observed == expected:
            return
        time.sleep(0.01)
    raise ValueError(f"expected {expected!r}, received {observed!r}")


def run(binary, host_log, mode, units):
    tmp = Path(os.environ["XDG_RUNTIME_DIR"])
    if os.environ["WAYLAND_DISPLAY"] == "strata-wsi" or not (tmp / "cursor.pipe").is_fifo():
        raise RuntimeError("run through the private nested cursor fixture")
    # Weston is scale 1; Strata's configured scale is in 120ths.
    def px(n):
        return (n * units + 60) // 120

    w, h, x, y = map(px, (32, 24, 3, 5))
    with (tmp / "cursor.pipe").open("wb", buffering=0) as pipe, (tmp / "weston.log").open() as log:
        log.seek(0, 2)
        client = subprocess.Popen(
            [binary, "--cursor"], env=dict(os.environ, STRATA_CURSOR_STEP="1"),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0,
        )
        try:
            step = 1
            deadline = time.monotonic() + 20
            while step <= 16:
                if time.monotonic() > deadline:
                    raise TimeoutError(f"cursor step {step}")
                if step == 1:
                    pipe.write(b"m")
                if not select.select([client.stdout], [], [], 0.05)[0]:
                    continue
                line = client.stdout.readline().decode().strip()
                if not line:
                    raise RuntimeError(f"cursor client ended at step {step}")
                if not line.startswith("cursor "):
                    continue
                if line != f"cursor {step}":
                    raise ValueError(f"out-of-order callback: {line}")
                # The host's selected cursor uses premultiplied ARGB8888.
                color = "fff06020" if step % 2 else "ff40e080"
                if os.environ.get("STRATA_TEST_CURSOR_OPACITY") == "1" and step >= 14:
                    color = ("80783010", "00000000", "fff06020")[step - 14]
                check_surface(pipe, log, f"cursor {w} {h} {x} {y} {color} {w * h}")
                client.stdin.write(b"\n")
                step += 1
            if client.wait(timeout=3):
                raise RuntimeError("cursor client failed")
        finally:
            if client.poll() is None:
                client.kill()
                client.wait()
            client.stdin.close()
            client.stdout.close()
    wire = Path(host_log).read_text(errors="replace")
    setters = re.findall(rf"wl_pointer[#@]\d+\.set_cursor\([^,]+, wl_surface[#@]\d+, {x}, {y}\)", wire)
    if len(setters) != 16:
        raise ValueError(f"expected one host cursor request per image, saw {len(setters)}")
    print(f"{mode} {units / 1.2:.0f}%: 16 images, {16*w*h} ARGB pixels, hotspot ({x}, {y}) and 16 callbacks")


if __name__ == "__main__":
    run(*sys.argv[1:4], int(sys.argv[4]))
