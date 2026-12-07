"""Pixel expectations for the nested Wayland lock fixture."""
from PIL import Image, ImageChops


def matches_lock_pixels(image, expected, blended_boxes):
    diff = ImageChops.difference(image, expected)
    # GLES fixed-point blending may round a channel differently within a widget.
    if blended_boxes and max(high for _, high in diff.getextrema()) <= 1:
        for box in blended_boxes:
            diff.paste((0, 0, 0), box)
    return diff.getbbox() is None


def lock_image_matches(image, color, tiles, scale, alpha):
    if color is None:
        # The maximized damage client paints this color across its content.
        return image.getpixel((image.width // 2, image.height // 2)) == (24, 26, 48)
    root = tuple((c * 128 + 127) // 255 for c in color) if alpha in ("root", "all") else color
    expected = Image.new("RGB", image.size, root)
    blended_boxes = []
    for x, y, rgb in tiles:
        box = (x, y, x + 64, y + 48)
        box = tuple(round(edge * scale) for edge in box)
        if alpha in ("children", "all"):
            blended_boxes.append(box)
            # SHM stores premultiplied channels. Composite each widget in paint order.
            lookup = [min(255, (c * 128 + 127) // 255 + (dst * 127 + 127) // 255)
                      for c in rgb for dst in range(256)]
            expected.paste(expected.crop(box).point(lookup), box)
        else:
            expected.paste(rgb, box)
    return matches_lock_pixels(image, expected, blended_boxes)
