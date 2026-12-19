"""Exercise the live switcher and lock transition on the private Weston host."""
import csv
import io
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

from verify_indicator import advance

import gi
from PIL import Image, ImageChops

gi.require_version("Gtk", "4.0")
from gi.repository import Gtk, GLib


def capture(root):
    data = subprocess.check_output(["bash", root / "capture.sh"], timeout=5)
    image = Image.open(io.BytesIO(data)).convert("RGB")
    if image.size != (1280, 800):
        raise RuntimeError(f"Unexpected host dimensions {image.size}")
    return image


def mask_clock(diff, units):
    # The panel clock can tick between captures.
    scale = int(units) / 120
    radius = round(96 * scale)
    diff.paste(0, (640 - radius, 0, 640 + radius, round(32 * scale)))


def compare(root, mode, units, label, visible):
    reference = root / f"switcher-{label}-{units}.png"
    if mode == "gles":
        visible.save(reference)
    else:
        diff = ImageChops.difference(visible, Image.open(reference))
        mask_clock(diff, units)
        # The two UNORM blend implementations can differ by one code
        # inside the switcher. Require exact RGB elsewhere.
        bounds = diff.getbbox()
        peak = max(high for _, high in diff.getextrema())
        warm = os.environ.get("STRATA_TEST_NIGHT_LIGHT") == "1" and label != "capture"
        if peak > 1:
            raise RuntimeError(f"Switcher RGB delta {peak} at {bounds}")
        if label == "combined":
            diff.paste(0, (320, 560, 960, 800))
        if label != "dismissed":
            diff.paste(0, (320, 240, 960, 560))
        # With Night Light, green is multiplied across the entire image.
        # Check that channel against the original capture below.
        if warm:
            diff = ImageChops.lighter(diff.getchannel("R"), diff.getchannel("B"))
        if diff.getbbox():
            raise RuntimeError(f"Unexpected desktop difference at {diff.getbbox()}")
        print(f"Switcher {label} {units}/120, peak RGB delta {peak}, bounds {bounds}")


def main(profile, mode, units):
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    if (profile.parent != root or Path.home() != root / "home"
            or not (root / "input.pipe").is_fifo() or not (profile / "commands").is_fifo()
            or not (root / "fixture/swaylock").is_file()):
        raise RuntimeError("Requires private lock fixture")
    fixture = Path(__file__).parent / "fixtures/brightnessctl"
    if not fixture.samefile(shutil.which("brightnessctl")):
        raise RuntimeError("Expected mock backlight")
    windows = [Gtk.Window(title=name) for name in ("Atlas Alpha", "Atlas Beta")]
    for window in windows:
        window.set_default_size(360, 260)
        window.present()
    loop = GLib.MainLoop()
    with (root / "input.pipe").open("wb", buffering=0) as keys:
        def show():
            keys.write(bytes([56, 1, 65, 1, 65, 0]))  # Hold Alt, tap F7
            return False

        GLib.timeout_add(1800, loop.quit)
        loop.run()
        # Reveal dismisses existing indicators. Release the asynchronous
        # backlight response only after the switcher has settled.
        gate = root / "backlight-release"
        os.mkfifo(gate, 0o600)
        advance(root, 47)
        show()
        GLib.timeout_add(750, loop.quit)
        loop.run()
        with gate.open("w") as release:
            release.write("ready\n")
        gate.unlink()
        GLib.timeout_add(450, loop.quit)
        loop.run()
        combined = capture(root)
        compare(root, mode, units, "combined", combined)
        if mode == "sampled" and "Vulkan switcher and indicator presented together" not in (profile / "desktop.log").read_text():
            raise RuntimeError("Missing combined Vulkan foreground")
        GLib.timeout_add(1250, loop.quit)
        loop.run()
        if mode == "sampled" and "Vulkan switcher foreground presented" not in (profile / "desktop.log").read_text():
            raise RuntimeError("Missing Vulkan switcher foreground")
        visible = capture(root)
        compare(root, mode, units, "initial", visible)
        delta = ImageChops.difference(combined, visible)
        mask_clock(delta, units)
        if not delta.getbbox() or delta.getbbox()[1] < 560:
            raise RuntimeError(f"Unexpected indicator fade bounds {delta.getbbox()}")

        def settle():
            GLib.timeout_add(500, loop.quit)
            loop.run()
            return capture(root)

        def frames():
            with (profile / "frames.csv").open() as stream:
                return [row for row in csv.DictReader(stream) if row["submitted"] == "1"]

        before = len(frames())
        keys.write(bytes([65, 1, 65, 0]))
        moved = settle()
        if not ImageChops.difference(visible, moved).crop((320, 240, 960, 560)).getbbox():
            raise RuntimeError("Selection did not change")
        compare(root, mode, units, "moved", moved)
        repairs = [(int(r["damage_pixels"]), int(r["repair_pixels"]))
                   for r in frames()[before:]]
        if not repairs or any(not 0 < damage < 1280 * 800 for damage, _ in repairs):
            raise RuntimeError(f"Expected partial switcher damage, got {repairs}")
        if mode == "sampled" and any(damage != repair for damage, repair in repairs):
            raise RuntimeError(f"Unexpected retained stage repair {repairs}")
        print("Selection damage and repair", repairs)

        keys.write(bytes([67, 1, 67, 0]))  # Alt+F9
        deadline = time.monotonic() + 4
        while True:
            files = list((profile / "Pictures/Screenshots").glob("*.png"))
            if files:
                try:
                    saved = Image.open(files[0]).convert("RGB")
                    break
                except OSError:
                    pass
            if time.monotonic() > deadline:
                raise RuntimeError("No switcher screenshot")
            time.sleep(0.05)
        if saved.size != moved.size:
            raise RuntimeError(f"Wrong switcher screenshot dimensions {saved.size}")
        compare(root, mode, units, "capture", saved)
        if os.environ.get("STRATA_TEST_NIGHT_LIGHT") == "1":
            # At 1700 K the blue gain is zero and red is unchanged. Check
            # the unadjusted capture independently of presenter parity.
            if moved.getchannel("B").getbbox() or saved.getchannel("B").getextrema()[1] < 128:
                raise RuntimeError("Night Light missing on display or baked into screenshot")
            def green(kelvin):
                return 99.4708 * math.log(kelvin / 100) - 161.1196

            gain = green(1700) / green(6500)
            expected = saved.getchannel("G").point([round(i * gain) for i in range(256)])
            error = ImageChops.difference(expected, moved.getchannel("G"))
            mask_clock(error, units)
            if error.getextrema()[1] > 1:
                raise RuntimeError(f"Unexpected green gain at {error.getbbox()}")
            delta = ImageChops.difference(saved.getchannel("R"), moved.getchannel("R"))
            delta = delta.convert("RGB")
        else:
            delta = ImageChops.difference(saved, moved)
        mask_clock(delta, units)
        if max(high for _, high in delta.getextrema()) > int(mode == "sampled"):
            raise RuntimeError(f"Screenshot differs from host at {delta.getbbox()}")
        delta.paste(0, (320, 240, 960, 560))
        if delta.getbbox():
            raise RuntimeError("Screenshot changed outside switcher")
        keys.write(bytes([1, 1, 1, 0, 56, 0]))  # Escape, release Alt
        dismissed = settle()
        if not ImageChops.difference(moved, dismissed).crop((320, 240, 960, 560)).getbbox():
            raise RuntimeError("Switcher remained visible after Escape")
        compare(root, mode, units, "dismissed", dismissed)
        show()
        visible = settle()
        compare(root, mode, units, "reopened", visible)
        if mode == "sampled" and (profile / "desktop.log").read_text().count(
                "Vulkan switcher foreground presented") < 2:
            raise RuntimeError("Vulkan foreground did not resume after capture")
        with (profile / "commands").open("r+b", buffering=0) as commands:
            keys.write(bytes([66, 1, 66, 0]))  # Alt+F8 while switcher is visible
            deadline = time.monotonic() + 4
            while "locked" not in (profile / "locker.log").read_text().splitlines():
                if time.monotonic() > deadline:
                    raise RuntimeError("Missing lock confirmation")
                time.sleep(0.01)
            if capture(root).getbbox():
                raise RuntimeError("Visible pixels after lock confirmation")
            keys.write(bytes([56, 0]))
            commands.write(b"u")
            deadline = time.monotonic() + 4
            while True:
                resumed = capture(root)
                if resumed.getbbox() and ImageChops.difference(visible, resumed).crop(
                        (320, 240, 960, 560)).getbbox():
                    break
                if time.monotonic() > deadline:
                    raise RuntimeError("Desktop did not resume after switcher lock")
                time.sleep(0.05)
            print("Verified black after switcher and desktop resume", mode, units)


if __name__ == "__main__":
    main(Path(sys.argv[1]), *sys.argv[2:])
