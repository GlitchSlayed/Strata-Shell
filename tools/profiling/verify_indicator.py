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


def advance(root, level):
    with (root / "input.pipe").open("wb", buffering=0) as keys:
        keys.write(bytes([225, 1, 225, 0]))
    deadline = time.monotonic() + 2
    while (root / "level").read_text().strip() != str(level):
        if time.monotonic() >= deadline:
            raise RuntimeError("Mock backlight did not advance")
        time.sleep(0.02)


def screenshot(root, profile):
    with (root / "input.pipe").open("wb", buffering=0) as keys:
        keys.write(bytes([67, 1, 67, 0]))  # F9
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        for path in (profile / "Pictures/Screenshots").glob("*.png"):
            try:
                image = Image.open(path).convert("RGB")
            except OSError:
                continue  # The compositor may still be writing the PNG.
            if image.size != (1280, 800):
                raise RuntimeError(f"Unexpected screenshot size {image.size}")
            return image.crop((0, 540, 1280, 800))
        time.sleep(0.05)
    raise RuntimeError("Missing indicator screenshot")


def live_client():
    import gi
    gi.require_version("Gtk", "4.0")
    from gi.repository import GLib, Gtk

    window = Gtk.Window(title="Indicator backdrop")
    provider = Gtk.CssProvider()
    Gtk.StyleContext.add_provider_for_display(
        window.get_display(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
    window.fullscreen()
    window.present()

    def paint(color, duration):
        provider.load_from_data(f"window {{ background: {color}; }}".encode())
        window.queue_draw()
        loop = GLib.MainLoop()
        GLib.timeout_add(duration, loop.quit)
        loop.run()

    paint("#2070c0", 1800)
    return paint


def main(profile, mode, units):
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    fixture = Path(__file__).parent / "fixtures/brightnessctl"
    if (profile.parent != root or Path.home() != root / "home"
            or not (root / "input.pipe").is_fifo()
            or not fixture.samefile(shutil.which("brightnessctl"))):
        raise RuntimeError("Indicator checks require the private Weston seat and mock backlight")
    paint = live_client() if os.environ.get("STRATA_TEST_INDICATOR_CLIENT") == "1" else None
    if not paint:
        time.sleep(1.5)
    baseline = capture(root)
    start = len(submitted(profile))
    advance(root, 47)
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
    samples = [("initial", visible)]
    if paint:
        paint("#e04020", 300)
        changed = capture(root)
        if baseline.getchannel("R").getextrema() != (32, 32):
            raise RuntimeError(f"Missing fullscreen client {baseline.getextrema()}")
        background = changed.getpixel((0, 0))
        if background[0] != 224:
            raise RuntimeError(f"Client redraw missing {background}")
        baseline = Image.new("RGB", changed.size, background)
        if ImageChops.difference(changed, baseline).getbbox() != expected:
            raise RuntimeError("Indicator lost during client redraw")
        samples.append(("redraw", changed))
        visible = changed
    advance(root, 52)
    time.sleep(0.25)
    updated = capture(root)
    if ImageChops.difference(updated, baseline).getbbox() != expected:
        raise RuntimeError("Replacement indicator changed bounds")
    if not ImageChops.difference(updated, visible).getbbox():
        raise RuntimeError("Replacement reused stale indicator pixels")
    before_capture = (profile / "desktop.log").read_text().count("Vulkan indicator foreground presented")
    if mode == "sampled" and not before_capture:
        raise RuntimeError("Missing Vulkan indicator")
    saved = screenshot(root, profile)
    if os.environ.get("STRATA_TEST_NIGHT_LIGHT") == "1":
        if updated.getchannel("B").getbbox() or not saved.crop(expected).getchannel("B").getbbox():
            raise RuntimeError("Incorrect display-only Night Light transform")
        delta = ImageChops.difference(updated.getchannel("R"), saved.getchannel("R"))
    else:
        delta = ImageChops.difference(updated, saved)
    if max(high for _, high in delta.convert("RGB").getextrema()) > 1:
        raise RuntimeError(f"Screenshot differs from replacement at {delta.getbbox()}")
    peak = 0
    for label, image in samples + [("replacement", updated), ("saved", saved)]:
        reference = root / f"indicator-{label}-{units}.png"
        if mode == "gles":
            image.save(reference)
        else:
            delta = ImageChops.difference(image, Image.open(reference))
            peak = max(peak, *(high for _, high in delta.getextrema()))
            if peak > 1:
                raise RuntimeError(f"{label} differs from GLES at {delta.getbbox()} {delta.getextrema()}")
    time.sleep(1.45)
    if mode == "sampled" and (profile / "desktop.log").read_text().count(
            "Vulkan indicator foreground presented") <= before_capture:
        raise RuntimeError("Vulkan indicator did not resume after screenshot")
    if ImageChops.difference(capture(root), baseline).getbbox():
        raise RuntimeError("Indicator left stale pixels")
    area = str(width * height)
    rows = submitted(profile)
    if paint and mode == "sampled":
        combined = "vulkan-fullscreen-indicator"
        sequence = rows[start:]
        capture_index = next((i for i, row in enumerate(sequence)
                              if row["view"] == "desktop"), None)
        if capture_index is None:
            raise RuntimeError("No desktop capture fallback")
        before = sequence[:capture_index]
        after = sequence[capture_index + 1:]
        if not any(r["view"] == combined and r["damage_pixels"] == "1024000"
                   and int(r["client_shm_uploads"]) > 0 for r in before):
            raise RuntimeError("Client repaint bypassed the combined submission")
        for group in (before, after):
            if not any(r["view"] == combined and r["damage_pixels"] == area
                       and r["repair_pixels"] == area and r["client_shm_uploads"] == "0"
                       for r in group):
                raise RuntimeError("Missing partial combined repair with resident client")
        if not any(r["view"].startswith("vulkan-fullscreen-") and r["view"] != combined
                   and r["damage_pixels"] == area for r in after):
            raise RuntimeError("Missing fullscreen repair on indicator removal")
    frames = [r for r in rows[start:] if r["damage_pixels"] == area]
    if len(frames) < 2 or sum(r["repair_pixels"] == area for r in frames) < 2:
        raise RuntimeError(f"Missing partial indicator redraws for {area} pixels")
    time.sleep(0.25)
    if any(r["damage_pixels"] == area for r in submitted(profile)[len(rows):]):
        raise RuntimeError("Indicator damage continued after fade")
    print(mode, units, bounds, f"{len(frames)} bounded frames, peak RGB difference {peak}")


if __name__ == "__main__":
    main(Path(sys.argv[1]), *sys.argv[2:])
