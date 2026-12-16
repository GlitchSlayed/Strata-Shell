"""Check a real fullscreen PRIME client, then its SHM replacement, on a private host."""
import argparse
import io
import subprocess
import time
from pathlib import Path

from PIL import Image, ImageChops

from verify_fullscreen_churn import read_route


def pattern(stage):
    # Independent RGB oracle for client-buffer-sync/scanout.rs::paint.
    width, height = 1280, 800
    red = Image.new("L", (width, height), 41 + 27 * stage)
    green = Image.frombytes("L", red.size, bytes(x % 239 for x in range(width)) * height)
    blue = Image.frombytes("L", red.size, b"".join(bytes([y % 251]) * width for y in range(height)))
    return Image.merge("RGB", (red, green, blue))


def verify(capture, stage):
    expected = pattern(stage)
    deadline = time.monotonic() + 5
    while True:
        data = subprocess.check_output(["bash", capture], timeout=6)
        with Image.open(io.BytesIO(data)) as frame:
            if frame.size != expected.size:
                raise ValueError(f"Unexpected host size {frame.size}")
            bounds = ImageChops.difference(frame.convert("RGB"), expected).getbbox()
        if not bounds:
            return
        if time.monotonic() >= deadline:
            raise ValueError(f"Fullscreen stage {stage} disagrees with the client pattern at {bounds}")
        time.sleep(0.05)


def check_route(mode, source, routes, before):
    expected = None
    if mode == "sampled":
        expected = {"prime": "vulkan-fullscreen-client", "shm": "vulkan-fullscreen-shm"}.get(source)
    if len(routes) <= before:
        raise ValueError(f"No submitted frame for {mode} {source}")
    actual = routes[-1] if routes[-1].startswith("vulkan-fullscreen-") else None
    if actual != expected:
        raise ValueError(f"{mode} {source}: unexpected route {routes[-3:]}")
    return len(routes)


def main(args):
    before = len(read_route(args.trace))
    cmd = ["timeout", "45s", args.client, "--fullscreen-render-node", args.node]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as process:
        try:
            for stage, source in enumerate(("prime", "shm", "shm", "shm", "argb")):
                expected = f"fullscreen {source} 1280 800"
                for line in process.stdout:
                    if line.startswith("linux-drm-syncobj-v1 advertised: "):
                        continue
                    if line.strip() != expected:
                        raise ValueError(f"Expected {expected!r}, got {line!r}")
                    break
                else:
                    raise RuntimeError(f"Client exited before {source}")
                verify(args.capture, stage)
                before = check_route(args.mode, source, read_route(args.trace), before)
                process.stdin.write("\n")
                process.stdin.flush()
            if process.wait(timeout=8):
                raise RuntimeError("Fullscreen client release check failed")
        finally:
            if process.poll() is None:
                process.terminate()
    print(f"{args.mode}: fullscreen PRIME, three padded XRGB uploads and ARGB fallback matched 5,120,000 pixels and all routes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("node", type=Path)
    parser.add_argument("capture", type=Path)
    parser.add_argument("mode", choices=("gles", "blit", "sampled"))
    parser.add_argument("trace", type=Path)
    main(parser.parse_args())
