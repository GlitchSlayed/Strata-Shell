"""Reference pixels for the overlapping SHM tiles in client-buffer-sync --stack-tree."""
from PIL import Image

STAGES = (
    ("initial", (), "orange"),
    ("raise-pending", ("above", "child", "probe"), "orange"),
    ("raised", ("parent",), "green"),
    ("lower-pending", ("desync", "below", "child", "probe"), "green"),
    ("lowered", ("parent",), "orange"),
    ("canceled", ("above", "below", "below", "parent"), "orange"),
    ("behind-pending", ("under-parent", "probe"), "orange"),
    ("behind", ("parent",), "hidden"),
    ("restored", ("above-parent", "above", "parent"), "green"),
    ("separated", ("separate", "parent"), "separate"),
    ("disjoint-swap", ("below", "parent"), "separate"),
    ("joined", ("join", "parent"), "orange"),
    ("patch-pending", ("sync", "patch", "above", "probe"), "orange"),
    ("painted-swap", ("parent",), "patch"),
)

BACKGROUND = (24, 26, 48)


def reference(order):
    image = Image.new("RGB", (480, 320), BACKGROUND)
    orange_x = 250 if order == "separate" else 80
    orange = ((255, 80, 0), (orange_x, 64, orange_x + 128, 160))
    green = ((48, 112, 48), (32, 32, 160, 128))
    layers = [orange] if order == "hidden" else [green, orange]
    if order in ("green", "patch"):
        layers.reverse()
    for color, box in layers:
        image.paste(color, box)
    if order == "patch":
        image.paste((112, 192, 239), (36, 36, 48, 44))
        image.paste((160, 96, 160), (185, 138, 195, 144))
    image.paste((0, 114, 187), (350, 235, 354, 239))
    return image
