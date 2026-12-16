"""Independent reference for wp_single_pixel_buffer roots and subsurfaces."""
from PIL import Image

SOURCES = ("solid",) + ("solid-tree",) * 8 + ("solid", "argb", "solid", "solid")
ROUTES = {"solid": "vulkan-fullscreen-solid", "solid-tree": "vulkan-fullscreen-solid-tree"}


def bounds(units):
    def edge(value):
        # Round both ends independently. All negative coordinates in this
        # fixture are exact integer physical pixels at supported scales.
        return (value * units + 60) // 120

    w, h = ((p * 120 + units - 1) // units for p in (1280, 800))
    return (
        (0, edge(18), edge(52), edge(56)),
        (edge(204), edge(90), edge(264), edge(128)),
        (edge(222), edge(95), edge(254), edge(113)),
        (edge(w - 10), edge(h - 11), 1280, 800),
    )


def solid_frame(stage, units=120):
    first, second, tile, corner = bounds(units)
    if stage == 69:
        return Image.new("RGB", (1280, 800), (34, 68, 136))
    if stage == 71:
        # The protocol supplied 32-bit fractions, not rounded 8-bit channels.
        return Image.new("RGB", (1280, 800), (19, 54, 66))
    image = Image.new("RGB", (1280, 800), (16, 64, 128))
    if stage == 65:
        image.paste((224, 144, 32), tile)
    if stage in (60, 61, 63, 64, 65, 66):
        x, y, right, bottom = first if stage == 60 else second
        chip = Image.new("RGBA", (right - x, bottom - y), (255, 0, 0, 128))
        image.paste(chip, (x, y), chip)
    if stage == 64:
        image.paste((224, 144, 32), tile)
    if stage == 67:
        image.paste((0, 0, 255), corner)
    return image


def check_solid(stage, row, units=120):
    def area(box):
        x, y, right, bottom = box
        return (right - x) * (bottom - y)

    first, second, tile, corner = map(area, bounds(units))
    damage = {
        60: first, 61: first + second, 62: second, 63: second,
        64: tile, 65: tile, 66: tile, 67: second + corner, 68: corner,
    }.get(stage, 1280 * 800)
    # Only the real SHM sibling should ever enter staging.
    size = 32 * 18 * 4 if stage == 64 else 0
    got = tuple(int(row[key]) for key in ("client_shm_uploads", "client_shm_upload_bytes", "damage_pixels"))
    if got != (int(bool(size)), size, damage):
        raise ValueError(f"Solid {stage}: got {got}, expected upload={size}, damage={damage}")
