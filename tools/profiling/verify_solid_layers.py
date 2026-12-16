"""Independent reference for wp_single_pixel_buffer roots and subsurfaces."""
from PIL import Image

import verify_client_geometry as geometry

SOURCES = ("solid",) + ("solid-tree",) * 8 + ("solid", "argb", "solid", "solid")
SOURCES += ("blended",) * 5 + ("solid",) + ("blended",) * 4 + ("overflow", "blended", "blended", "solid")
SOURCES += geometry.SOURCES
ROUTES = {**geometry.ROUTES, "solid": "vulkan-fullscreen-solid", "solid-tree": "vulkan-fullscreen-solid-tree",
          "argb": "vulkan-fullscreen-blended", "blended": "vulkan-fullscreen-blended"}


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


def blended_frame(stage, units):
    def edge(value):
        return (value * units + 60) // 120

    if stage in (77, 85):
        return Image.new("RGB", (1280, 800), (16, 64, 128))
    image = Image.new("RGB", (1280, 800), (0, 0, 0))
    _, _, tile, corner = bounds(units)
    moved = tuple(edge(value) for value in (270, 120, 302, 138))
    if stage in (73, 74, 75, 76, 78, 79):
        box = tile if stage == 73 else corner if stage == 79 else moved
        image.paste((224, 144, 32), box)
    if stage != 75:
        color = (16, 64, 128, 128) if stage == 76 else (255, 0, 0, 128)
        veil = Image.new("RGBA", image.size, color)
        image.paste(veil, (0, 0), veil)
    if stage == 80:
        image.paste((224, 144, 32), corner)
    if stage in (82, 83):
        for i in range(16 if stage == 82 else 15):
            x = 12 + 4 * i
            image.paste((0, 0, 255), (edge(x), edge(40), edge(x + 1), edge(41)))
    return image


def solid_frame(stage, units=120):
    if stage >= 86:
        return geometry.geometry_frame(stage, units)
    if stage >= 72:
        return blended_frame(stage, units)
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
    if stage >= 86:
        return geometry.check_geometry(stage, row, units)

    def area(box):
        x, y, right, bottom = box
        return (right - x) * (bottom - y)

    def edge(value):
        return (value * units + 60) // 120

    first, second, tile, corner = map(area, bounds(units))
    moved = area(tuple(edge(v) for v in (270, 120, 302, 138)))
    damage = {
        60: first, 61: first + second, 62: second, 63: second,
        64: tile, 65: tile, 66: tile, 67: second + corner, 68: corner,
        73: tile, 74: tile + moved, 79: moved + corner, 80: corner, 81: corner,
    }.get(stage, 1280 * 800)
    # The renderer coalesces some of the fifteen tiny dot repairs because
    # its damage list is bounded. It must still stay within their envelope.
    if stage == 84:
        damage = int(row["damage_pixels"])
        height = edge(41) - edge(40)
        if not 15 * (edge(13) - edge(12)) * height <= damage <= (edge(69) - edge(12)) * height:
            raise ValueError(f"Unexpected dot repair: {damage}")
    # Only the actual SHM sibling and ARGB root ever enter staging.
    sibling, root = 32 * 18 * 4, 16 * 16 * 4
    uploads = {64: (1, sibling), 73: (1, sibling), 78: (2, sibling + root), 83: (1, root)}
    calls, size = uploads.get(stage, (0, 0))
    got = tuple(int(row[key]) for key in ("client_shm_uploads", "client_shm_upload_bytes", "damage_pixels"))
    if got != (calls, size, damage):
        raise ValueError(f"Solid {stage}: got {got}, expected upload={size}, damage={damage}")
