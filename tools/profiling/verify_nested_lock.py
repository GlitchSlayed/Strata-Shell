"""Private Weston session-lock transitions above an explicitly synchronized client."""
import io
import os
from pathlib import Path
import subprocess
import time

from PIL import Image, ImageChops

from lock_pixels import lock_image_matches


def verify_lock_trace(rows, *, retained=False):
    if len(rows) < 8:
        raise ValueError("Incomplete trace of protected transitions")
    if any(row["view"] != "lock" for row in rows):
        raise ValueError("Unexpected non-lock frame inside the protected interval")
    for row in (rows[0], rows[-1]):
        if int(row["damage_pixels"]) != 1280 * 800 or int(row["repair_pixels"]) != 1280 * 800:
            raise ValueError("The blank lock frame did not fully replace the client")
    if retained:
        # A single DMA-BUF holds the previous GLES result. Swapchain history
        # is separate; the trace here accounts for the composition target.
        sizes = [(int(row["damage_pixels"]), int(row["repair_pixels"])) for row in rows]
        if any(damage != repair or not 0 < damage <= 1280 * 800 for damage, repair in sizes):
            raise ValueError(f"Unexpected retained lock-stage repair: {sizes}")
        if not any(repair < 1280 * 800 for _, repair in sizes):
            raise ValueError("Missing partial lock-stage repair")
        return sum(p for _, p in sizes), len(sizes) * 1280 * 800


def verify_full_resume(rows, expected):
    if not rows or rows[0]["view"] != expected or any(
            int(rows[0][key]) != 1280 * 800 for key in ("damage_pixels", "repair_pixels")):
        raise ValueError("First client frame after unlock or capture was not fully repainted")


def private_key(profile, code):
    private = Path(os.environ["XDG_RUNTIME_DIR"])
    keys = private / "input.pipe"
    if (profile.parent != private or Path.home() != private / "home" or not keys.is_fifo()
            or not (profile / "commands").is_fifo() or not (private / "fixture/swaylock").is_file()):
        raise RuntimeError("Keyboard checks require the private Weston fixture")
    fd = os.open(keys, os.O_WRONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    try:
        os.write(fd, bytes([code, 1, code, 0]))
    finally:
        os.close(fd)


def saved_screens(profile):
    return set((profile / "Pictures/Screenshots").glob("*.png"))


def verify_screenshot(actual, expected):
    if actual.size != expected.size:
        raise ValueError(f"Wrong Strata screenshot size: {actual.size}")
    if actual.mode != "RGBA" or actual.getchannel("A").getextrema() != (255, 255):
        raise ValueError("Composed fullscreen screenshot was not opaque")
    bounds = ImageChops.difference(actual.convert("RGB"), expected).getbbox()
    if bounds is not None:
        raise ValueError(f"Resumed screenshot has unexpected RGB at {bounds}")


def capture_resumed(args, saved, expected, read_submitted):
    profile = args.trace.parent
    if saved_screens(profile) != saved:
        raise ValueError("Screenshot shortcut escaped the protected interval")
    before = len(read_submitted(args.trace))
    private_key(profile, 67)  # F9, active Strata output
    end = time.monotonic() + 5
    while time.monotonic() < end:
        files = saved_screens(profile) - saved
        if len(files) > 1:
            raise ValueError("Extra screenshots after resuming a locked client")
        if files:
            try:
                with Image.open(next(iter(files))) as image:
                    actual = image.copy()
            except OSError:
                # The PNG writer runs on a separate thread.
                time.sleep(0.01)
                continue
            verify_screenshot(actual, expected)
            rows = read_submitted(args.trace)
            for index in range(before, len(rows)):
                if rows[index]["view"] == "desktop":
                    verify_full_resume([rows[index]], "desktop")
                    print(f"Verified unlocked screenshot after blocked shortcut ({args.presenter} {args.units}/120)")
                    return index + 1
        time.sleep(0.01)
    raise RuntimeError("Missing composed screenshot after unlock")


def show_indicator(args, read_submitted):
    profile = args.trace.parent
    level = profile.parent / "level"
    if not level.is_file():
        raise RuntimeError("Missing private mock backlight")
    target = str(int(level.read_text()) + 5)

    def capture():
        data = subprocess.check_output(["bash", args.capture], timeout=5)
        return Image.open(io.BytesIO(data)).convert("RGB")

    baseline = capture()
    width = (242 * args.units + 60) // 120
    height = 56 * args.units // 120
    x = (1280 - width) // 2
    expected = (x, 800 - 2 * height, x + width, 800 - height)
    start = len(read_submitted(args.trace))
    private_key(profile, 225)
    time.sleep(0.3)
    visible = capture()
    bounds = ImageChops.difference(baseline, visible).getbbox()
    if level.read_text().strip() != target or bounds != expected:
        raise RuntimeError(f"Expected mock indicator at {expected}, got {bounds}")
    rows = read_submitted(args.trace)[start:]
    if not rows or rows[-1]["view"] != "vulkan-fullscreen-indicator":
        raise RuntimeError("Missing sampled fullscreen client with indicator")
    print(f"Verified visible indicator over PRIME before lock at {args.units}/120")


def pause_client(process, args, read_submitted):
    private = Path(os.environ["XDG_RUNTIME_DIR"])
    profile = args.trace.parent
    saved = saved_screens(profile)
    commands = profile / "commands"
    events = profile / "locker.log"
    if profile.parent != private or not commands.is_fifo():
        raise RuntimeError("Session-lock checks require the private Weston fixture")

    def wait_for(label, check):
        deadline = time.monotonic() + 5
        while not check():
            if time.monotonic() >= deadline or process.poll() is not None:
                raise RuntimeError(f"Missing {label} in the private lock test")
            time.sleep(0.01)

    def frame(label, color=(0, 0, 0), tiles=(), *, immediate=False):
        sample = None

        def matches():
            nonlocal sample
            data = subprocess.check_output(["bash", args.capture], timeout=6)
            with Image.open(io.BytesIO(data)) as image:
                sample = image.convert("RGB")
                return (image.size == (1280, 800) and
                        lock_image_matches(sample, color, tiles, args.units / 120, "all"))

        try:
            if immediate:
                if not matches():
                    raise RuntimeError(f"{label}: unexpected pixels immediately after confirmation")
            else:
                wait_for(label + " pixels", matches)
        except RuntimeError as error:
            rows = [(r["view"], r["damage_pixels"], r["repair_pixels"])
                    for r in read_submitted(args.trace)[-4:]]
            raise RuntimeError(f"{error}: RGB range {sample.getextrema()}, "
                               f"bounds {sample.getbbox()}, frames {rows}") from error

    def next_client(expected):
        process.stdin.write("\n")
        process.stdin.flush()
        if process.stdout.readline().strip() != expected:
            raise RuntimeError(f"Missing fullscreen client acknowledgement: {expected}")

    with open(commands, "r+b", buffering=0) as pipe:
        if args.presenter == "sampled" and os.environ.get("STRATA_TEST_LOCK_INDICATOR") == "1":
            show_indicator(args, read_submitted)
        prior = len(events.read_text().splitlines())
        before = len(read_submitted(args.trace))
        private_key(profile, 66)  # F8, lock the synthetic session
        wait_for("locker confirmation", lambda: "locked" in events.read_text().splitlines()[prior:])
        frame("confirmed black", immediate=args.presenter != "gles")
        next_client("queued behind lock")

        first = (16, 24, (43, 149, 95))
        second = (32, 36, (86, 58, 143))
        moved = (24, 28, first[2])
        color = (178, 83, 39)
        for command, tiles in [(b"m", ()), (b"p", ()), (b"s", (first, second)),
                               (b"g", (moved, second)), (b"z", (second, moved)), (b"e", ())]:
            index = len(events.read_text().splitlines())
            pipe.write(command)
            wait_for("locker callback", lambda: any(row.startswith("frame ")
                     for row in events.read_text().splitlines()[index:]))
            frame(command.decode(), (36, 76, 119) if command == b"m" else color, tiles)
            if command == b"s":
                private_key(profile, 67)  # F9 must not capture a locked session
        pipe.write(b"d")
        frame("black after removal")
        next_client("still pending")
        rows = read_submitted(args.trace)
        areas = verify_lock_trace(rows[before:], retained=args.presenter != "gles")
        if areas:
            print(f"Retained lock-stage repairs: {areas[0]} of {areas[1]} pixels")
        pipe.write(b"u")
    print(f"Verified protected black, translucent lock, restack and callback pause ({args.presenter} {args.units}/120)")
    return len(rows), saved
