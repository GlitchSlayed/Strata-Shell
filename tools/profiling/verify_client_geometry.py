"""Independent position and clipping oracle for fullscreen XDG window geometry."""
from PIL import Image

SOURCES = ("letterbox",) * 7 + ("cropped",) * 2 + ("letterbox",) * 2 + ("solid",)
ROUTES = {"letterbox": "vulkan-fullscreen-letterbox", "cropped": "vulkan-fullscreen-shm"}


def pattern(stage, size=(1280, 800)):
    # Independent RGB oracle for client-buffer-sync/scanout.rs::paint.
    width, height = size
    red = Image.new("L", (width, height), 41 + 27 * stage)
    green = Image.frombytes("L", red.size, bytes(x % 239 for x in range(width)) * height)
    blue = Image.frombytes("L", red.size, b"".join(bytes([y % 251]) * width for y in range(height)))
    return Image.merge("RGB", (red, green, blue))


def placement(stage, units):
    def edge(n):
        return (n * units + 60) // 120

    w, h = ((n * 120 + units - 1) // units for n in (1280, 800))
    if stage in (93, 94):
        # A larger buffer with an inner window geometry. Keep the original
        # texture coordinates, including the newly exposed top and left.
        x, y = (11, 7) if stage == 93 else (3, 2)
        return -edge(x), -edge(y), edge(w + 22), edge(h + 14)
    x, y = (72, 49) if stage in (92, 96) else (67, 45)
    return edge(x), edge(y), edge(w - 134), edge(h - 90)


def geometry_frame(stage, units):
    if stage == 97:
        return Image.new("RGB", (1280, 800), (16, 64, 128))
    x, y, width, height = placement(stage, units)
    image = Image.new("RGB", (1280, 800))
    if stage >= 93:
        image.paste(pattern(1 if stage < 95 else 2, (width, height)), (x, y))
        return image
    image.paste((16, 64, 128), (x, y, x + width, y + height))
    if stage in (87, 89, 90):
        def edge(n):
            return (n * units + 60) // 120

        # Only the left half reaches the black margin while below the root.
        right = x + edge(16) if stage == 90 else x
        image.paste((224, 144, 32), (x - edge(16), y + edge(9), right, y + edge(27)))
    return image


def check_geometry(stage, row, units):
    def edge(n):
        return (n * units + 60) // 120

    damage = 1280 * 800
    x, y, width, height = placement(stage, units)
    if 87 <= stage <= 91:
        damage = edge(32 if stage == 91 else 16) * (edge(27) - edge(9))
    if stage in (92, 96):
        damage = (width + x - edge(67)) * (height + y - edge(45))
    upload = 0
    if stage in (87, 89):
        upload = 32 * 18 * 4
    elif stage in (93, 95):
        upload = 4 * width * height
    got = tuple(int(row[field]) for field in ("client_shm_uploads", "client_shm_upload_bytes", "damage_pixels"))
    if got != (int(upload > 0), upload, damage):
        raise ValueError(f"Geometry {stage}: got {got}, expected upload={upload}, damage={damage}")
