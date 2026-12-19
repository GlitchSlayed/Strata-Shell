"""Compare the private mock backlight indicator at rest and after its fade."""
import csv
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

from PIL import Image, ImageChops


def capture(root):
    data = subprocess.check_output(["bash", root / "capture.sh"], timeout=5)
    image = Image.open(io.BytesIO(data)).convert("RGB")
    if image.size != (1280, 800):
        raise RuntimeError("Unexpected host size")
    return image.crop((0, 540, 1280, 800))


def submitted(profile):
    with (profile / "frames.csv").open() as stream:
        return [r for r in csv.DictReader(stream) if r["submitted"] == "1"]


def main(profile, mode, units):
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    fixture = Path(__file__).parent / "fixtures/brightnessctl"
    if (profile.parent != root or Path.home() != root / "home"
            or not (root / "input.pipe").is_fifo()
            or not fixture.samefile(shutil.which("brightnessctl"))):
        raise RuntimeError("Indicator checks require the private Weston seat and mock backlight")
    time.sleep(1.5)
    baseline = capture(root)
    start = len(submitted(profile))
    with (root / "input.pipe").open("wb", buffering=0) as keys:
        keys.write(bytes([225, 1, 225, 0]))
    deadline = time.monotonic() + 2
    while (root / "level").read_text().strip() != "47":
        if time.monotonic() >= deadline:
            raise RuntimeError("Mock backlight did not advance")
        time.sleep(0.02)
    time.sleep(0.45)
    visible = capture(root)
    bounds = ImageChops.difference(visible, baseline).getbbox()
    scale = int(units)
    width = (242 * scale + 60) // 120
    height = 56 * scale // 120
    left = (1280 - width) // 2
    top = 260 - 2 * height
    expected = (left, top, left + width, top + height)
    if bounds != expected:
        raise RuntimeError(f"Expected indicator at {expected}, observed {bounds}")
    peak = 0
    reference = root / f"indicator-{units}.png"
    if mode == "gles":
        visible.save(reference)
    else:
        if "Vulkan indicator foreground presented" not in (profile / "desktop.log").read_text():
            raise RuntimeError("Missing Vulkan indicator")
        delta = ImageChops.difference(visible, Image.open(reference))
        peak = max(high for _, high in delta.getextrema())
        if peak > 1:
            raise RuntimeError(f"Indicator differs from GLES at {delta.getbbox()} {delta.getextrema()}")
    time.sleep(1.45)
    if ImageChops.difference(capture(root), baseline).getbbox():
        raise RuntimeError("Indicator left stale pixels")
    area = str(width * height)
    rows = submitted(profile)
    frames = [r for r in rows[start:] if r["damage_pixels"] == area]
    if len(frames) < 2 or sum(r["repair_pixels"] == area for r in frames) < 2:
        raise RuntimeError(f"Missing partial indicator redraws for {area} pixels")
    time.sleep(0.25)
    if any(r["damage_pixels"] == area for r in submitted(profile)[len(rows):]):
        raise RuntimeError("Indicator damage continued after fade")
    print(mode, units, bounds, f"{len(frames)} bounded frames, peak RGB difference {peak}")


if __name__ == "__main__":
    main(Path(sys.argv[1]), *sys.argv[2:])
