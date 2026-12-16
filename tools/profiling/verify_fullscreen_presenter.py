"""Check a real fullscreen PRIME client, then its SHM replacement, on a private host."""
import argparse
import io
import subprocess
import time
from pathlib import Path

from PIL import Image, ImageChops

from verify_fullscreen_churn import pattern, read_route


def expected_frame(stage):
    if 10 <= stage <= 17:
        orientation = (
            None, Image.Transpose.ROTATE_270, Image.Transpose.ROTATE_180,
            Image.Transpose.ROTATE_90, Image.Transpose.FLIP_LEFT_RIGHT,
            Image.Transpose.TRANSPOSE, Image.Transpose.FLIP_TOP_BOTTOM,
            Image.Transpose.TRANSVERSE,
        )[stage - 10]
        size = (800, 1280) if stage % 2 else (1280, 800)
        raster = pattern(stage % 7, size)
        return raster if orientation is None else raster.transpose(orientation)
    if stage == 18:
        return pattern(stage % 7, (1293, 815)).crop((5, 9, 1285, 809))
    if stage == 19:
        return Image.new("RGB", (1280, 800), (33, 164, 89))
    expected = pattern(stage % 7)
    # Composite straight red at half opacity to independently predict the
    # client's premultiplied ARGB sample. Pillow also clips at image edges.
    blue = Image.new("RGB", (96, 96), (16, 64, 128))
    red = Image.new("RGBA", (64, 80), (255, 0, 0, 128))
    if stage == 4:
        expected.paste(blue, (-13, 17))
    if stage in (4, 5, 6):
        location = (1249, 783) if stage == 6 else (24, 48)
        expected.paste(red, location, red)
    if stage in (5, 8):
        expected.paste(blue, (47, 42))
    return expected


def verify(capture, stage):
    expected = expected_frame(stage)
    deadline = time.monotonic() + 5
    while True:
        data = subprocess.check_output(["bash", capture], timeout=6)
        with Image.open(io.BytesIO(data)) as frame:
            if frame.size != expected.size:
                raise ValueError(f"Unexpected host size {frame.size}")
            actual = frame.convert("RGB")
            bounds = ImageChops.difference(actual, expected).getbbox()
        if not bounds:
            return
        if time.monotonic() >= deadline:
            raise ValueError(f"Fullscreen stage {stage}: mismatch in {bounds}, "
                             f"got {actual.getpixel(bounds[:2])} expected {expected.getpixel(bounds[:2])}")
        time.sleep(0.05)


def check_route(mode, source, routes, before):
    expected = None
    if mode == "sampled":
        expected = {
            "prime": "vulkan-fullscreen-client",
            "shm": "vulkan-fullscreen-shm",
            "tree": "vulkan-fullscreen-shm-tree",
        }.get(source)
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
            sources = ("prime", "shm", "shm", "shm", "tree", "tree", "tree", "shm",
                       "tree", "argb") + ("shm",) * 9 + ("resized", "shm")
            for stage, source in enumerate(sources):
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
    print(f"{args.mode}: fullscreen PRIME, XRGB, stacked SHM, all transforms, crop and fallbacks matched {len(sources) * 1280 * 800:,} pixels and all routes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("node", type=Path)
    parser.add_argument("capture", type=Path)
    parser.add_argument("mode", choices=("gles", "blit", "sampled"))
    parser.add_argument("trace", type=Path)
    main(parser.parse_args())
