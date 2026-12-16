"""Check a real fullscreen PRIME client, then its SHM replacement, on a private host."""
import argparse
import io
import subprocess
import time
from pathlib import Path

from PIL import Image, ImageChops

from verify_fullscreen_churn import pattern, read_route, read_submitted
from verify_solid_layers import ROUTES, SOURCES, check_solid, solid_frame


def child_damage_frame(stage):
    image = pattern(20 % 7)
    if stage in (29, 34):
        return image
    tile = Image.new("RGB", (128, 96), (16, 64, 128))
    if stage >= 31:
        color = (238, 82, 153) if stage == 33 else (119, 238, 136)
        tile.paste(color, (4, 4, 16, 12))
    if stage >= 32:
        tile = tile.transpose(Image.Transpose.ROTATE_270)
    position = (87, 118)
    if stage <= 27:
        position = (32 + 176 * (stage - 21), 16)
    elif stage == 28:
        position = (1210, 740)
    image.paste(tile, position)
    return image


def check_uploads(stage, calls, volume):
    if stage in (21, 30, 31, 33):
        # Initial child, return from offscreen, and both replacement buffers.
        expected = 12 * 8 * 4 if stage in (31, 33) else 128 * 96 * 4
        if calls != 1 or volume != expected:
            raise ValueError(f"Stage {stage}: expected one {expected}-byte upload, got {calls}, {volume}")
    elif calls or volume:
        raise ValueError(f"Stage {stage}: unchanged texels uploaded: {calls}, {volume}")


def check_damage(stage, damage, repair):
    expected = {
        21: 128 * 96, 28: 128 * 96 + 70 * 60, 29: 70 * 60,
        30: 128 * 96, 31: 12 * 8, 32: 128 * 128, 33: 12 * 8, 34: 96 * 128,
    }.get(stage, 2 * 128 * 96)
    if damage != expected:
        raise ValueError(f"Stage {stage}: damaged {damage}, expected {expected}")
    if not 0 < damage <= repair <= 1280 * 800:
        raise ValueError(f"Stage {stage}: invalid damage and repair: {damage}, {repair}")
    return repair < 1280 * 800


def occlusion_frame(stage):
    image = pattern(20 % 7)
    if stage == 42:
        return image
    x, y = (1184, 368) if stage in (40, 41) else (256, 128)
    tile = (48, 128, 48) if stage == 35 else (100, 48, 208)
    image.paste(tile, (x, y, x + 128, y + 96))
    if stage != 38:
        left = (66, 161, 229) if stage == 35 else (24, 186, 171)
        image.paste(left, (x, y, x + 64, y + 96))
    rx = x + 64 + int(stage in (37, 38))
    if stage == 41:
        red = Image.new("RGBA", (64, 96), (255, 0, 0, 128))
        image.paste(red, (rx, y), red)
    else:
        image.paste((240, 116, 84), (rx, y, rx + 64, y + 96))
    return image


def check_occlusion(stage, calls, volume, changed):
    # The two upper tiles together cover the lower surface. Only one changes
    # visibly in stage 36. A one-pixel gap in 37 reveals the hidden replacement.
    if stage == 35 and (calls, volume) != (2, 128 * 96 * 4):
        raise ValueError("Fully covered SHM child was uploaded")
    if stage == 36 and (calls, volume, changed) != (1, 64 * 96 * 4, 64 * 96):
        raise ValueError("A hidden replacement incorrectly changed the output")
    if stage == 37 and (calls, volume) != (1, 128 * 96 * 4):
        raise ValueError("A one-pixel opening must reveal the replacement")
    maximum_visible = {37: 65 * 96, 38: 64 * 96, 41: 32 * 96}
    if stage in maximum_visible and not 0 < changed <= maximum_visible[stage]:
        raise ValueError(f"Stage {stage}: invisible areas counted in {changed} pixels")
    if stage == 40 and (calls or volume):
        raise ValueError("Clipped movement must reuse the two visible textures")


def check_popup(stage, calls, volume, changed):
    # A new attachment is uploaded once, even when part of it is off-screen.
    # Moving a button and removing any role must reuse the surviving layers.
    paper, button, submenu = 84 * 52, 24 * 18, 42 * 25
    upload = {43: paper, 44: button, 46: submenu, 50: 48 * 32}.get(stage, 0)
    if (calls, volume) != (int(upload != 0), upload * 4):
        raise ValueError(f"Popup {stage}: unexpected staging work: {calls}, {volume} bytes")
    visible = {43: paper, 44: button, 46: submenu, 47: submenu,
               48: button, 49: paper, 50: 10 * 10, 51: 10 * 10}
    if stage == 45:
        # Both positions overlap by 4×2. Their bounding box is a valid
        # conservative repair, as is any tighter cover of the changed pixels.
        valid = 2 * (button - 4 * 2) <= changed <= 44 * 34
    else:
        valid = changed == visible[stage]
    if not valid:
        raise ValueError(f"Popup {stage}: invalid damage: {changed} pixels")


def popup_frame(stage):
    image = pattern(20 % 7)
    if 43 <= stage <= 48:
        # XDG places the menu's declared geometry at (300, 199). Its
        # 4×3 inset lies inside the attached 84×52 surface, not outside.
        image.paste((16, 64, 128), (296, 196, 380, 248))
    if 44 <= stage <= 47:
        x, y = (288, 204) if stage == 44 else (308, 220)
        image.paste((253, 100, 11), (x, y, x + 24, y + 18))
    if stage == 46:
        submenu = Image.new("RGBA", (42, 25), (255, 0, 0, 128))
        image.paste(submenu, (318, 219), submenu)
    if stage == 50:
        image.paste((74, 184, 128), (1270, 790, 1280, 800))
    return image


def expected_frame(stage):
    if stage >= 59:
        return solid_frame(stage)
    if stage >= 52:
        return pattern(stage % 7)
    if stage >= 43:
        return popup_frame(stage)
    if stage >= 35:
        return occlusion_frame(stage)
    if stage >= 21:
        return child_damage_frame(stage)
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
            "resized": "vulkan-fullscreen-shm",
            "argb-opaque": "vulkan-fullscreen-shm",
            "tree": "vulkan-fullscreen-shm-tree",
            **ROUTES,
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
            sources += ("tree",) * 8 + ("shm",) + ("tree",) * 4 + ("shm",)
            sources += ("tree",) * 7 + ("shm",)
            sources += ("tree",) * 6 + ("shm", "tree", "shm")
            sources += ("argb", "argb-opaque") * 3 + ("argb",)
            sources += SOURCES
            partial = 0
            calls = volume = 0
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
                submitted = read_submitted(args.trace)
                before = check_route(args.mode, source, [row["view"] for row in submitted], before)
                if stage >= 59 and args.mode == "sampled":
                    row = submitted[-1]
                    check_solid(stage, row)
                    print(f"Solid {stage}: {row['client_shm_uploads']} uploads, "
                          f"{row['client_shm_upload_bytes']} bytes, {row['damage_pixels']} changed pixels")
                if 43 <= stage <= 51 and args.mode == "sampled":
                    row = submitted[-1]
                    check_popup(stage, int(row["client_shm_uploads"]),
                                int(row["client_shm_upload_bytes"]), int(row["damage_pixels"]))
                    print(f"Popup {stage}: {row['client_shm_uploads']} uploads, "
                          f"{row['client_shm_upload_bytes']} bytes, {row['damage_pixels']} changed pixels")
                if 35 <= stage <= 41 and args.mode == "sampled":
                    row = submitted[-1]
                    check_occlusion(stage, int(row["client_shm_uploads"]),
                                    int(row["client_shm_upload_bytes"]), int(row["damage_pixels"]))
                    print(f"Occlusion {stage}: {row['client_shm_uploads']} uploads, "
                          f"{row['client_shm_upload_bytes']} bytes, {row['damage_pixels']} changed pixels")
                if 21 <= stage <= 34 and args.mode == "sampled":
                    row = submitted[-1]
                    check_uploads(stage, int(row["client_shm_uploads"]), int(row["client_shm_upload_bytes"]))
                    calls += int(row["client_shm_uploads"])
                    volume += int(row["client_shm_upload_bytes"])
                    partial += check_damage(stage, int(row["damage_pixels"]), int(row["repair_pixels"]))
                process.stdin.write("\n")
                process.stdin.flush()
            if args.mode == "sampled":
                if not partial:
                    raise RuntimeError("No partial SHM swapchain repair was observed")
                print(f"Verified {partial}/14 partial repairs for SHM-only changes; "
                      f"{calls} staging uploads, {volume:,} bytes")
            if process.wait(timeout=8):
                raise RuntimeError("Fullscreen client release check failed")
        finally:
            if process.poll() is None:
                process.terminate()
    print(f"{args.mode}: fullscreen PRIME, XRGB, ARGB coverage, stacked SHM, popups, solid colors, XDG geometry, transforms, crop and fallbacks matched {len(sources) * 1280 * 800:,} pixels and all routes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("node", type=Path)
    parser.add_argument("capture", type=Path)
    parser.add_argument("mode", choices=("gles", "blit", "sampled"))
    parser.add_argument("trace", type=Path)
    main(parser.parse_args())
