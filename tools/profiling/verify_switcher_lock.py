"""Exercise the live switcher and lock transition on the private Weston host."""
import io
import os
from pathlib import Path
import subprocess
import sys
import time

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


def main(profile, mode, units):
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    if (profile.parent != root or Path.home() != root / "home"
            or not (root / "input.pipe").is_fifo() or not (profile / "commands").is_fifo()
            or not (root / "fixture/swaylock").is_file()):
        raise RuntimeError("Requires private lock fixture")
    windows = [Gtk.Window(title=name) for name in ("Atlas Alpha", "Atlas Beta")]
    for window in windows:
        window.set_default_size(360, 260)
        window.present()
    loop = GLib.MainLoop()
    with (root / "input.pipe").open("wb", buffering=0) as keys:
        def show():
            keys.write(bytes([56, 1, 65, 1, 65, 0]))  # Hold Alt, tap F7
            return False

        GLib.timeout_add(1800, show)
        GLib.timeout_add(3800, loop.quit)
        loop.run()
        if mode == "sampled" and "Vulkan switcher foreground presented" not in (profile / "desktop.log").read_text():
            raise RuntimeError("Missing Vulkan switcher foreground")
        visible = capture(root)
        reference = root / f"switcher-{units}.png"
        if mode == "gles":
            visible.save(reference)
        else:
            diff = ImageChops.difference(visible, Image.open(reference))
            # Separate sessions can cross a minute boundary.
            scale = int(units) / 120
            radius = round(96 * scale)
            diff.paste(0, (640 - radius, 0, 640 + radius, round(32 * scale)))
            # The two UNORM blend implementations can differ by one code
            # inside the switcher. Require exact RGB elsewhere.
            bounds = diff.getbbox()
            peak = max(high for _, high in diff.getextrema())
            if peak > 1:
                raise RuntimeError(f"Switcher RGB delta {peak} at {bounds}")
            diff.paste(0, (320, 240, 960, 560))
            if diff.getbbox():
                raise RuntimeError(f"Unexpected desktop difference at {diff.getbbox()}")
            print(f"Switcher {units}/120, peak RGB delta {peak}, bounds {bounds}")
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
