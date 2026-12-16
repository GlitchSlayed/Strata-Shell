"""Compare presented RGB with a known-good nested GLES run, allowing the clock to tick."""
import argparse
from pathlib import Path

from PIL import Image, ImageChops

from stack_fixture import STAGES


def compare(reference, candidate):
    with Image.open(reference) as original, Image.open(candidate) as actual:
        if original.size != (1280, 800) or actual.size != original.size:
            raise ValueError(f"Expected two 1280x800 desktops, got {original.size} and {actual.size}")
        difference = ImageChops.difference(original.convert("RGB"), actual.convert("RGB"))
    if difference.getbbox() is None:
        return True
    # The fixture fixes the scale to 100%. Only the panel clock can advance
    # between independent sessions. Never mask the client or the full panel.
    difference.paste(0, (544, 0, 736, 32))
    if bounds := difference.getbbox():
        raise ValueError(f"Presented pixels differ in {candidate.name} at {bounds}")
    return False


def check(reference, candidate):
    stages = {
        "precommit-child": ("parent", "unassigned", "child", "moved", "child-role-removed",
                            "popup", "popup-role-removed"),
        "stack": [name for name, _, _ in STAGES],
    }
    frames = [Path(suite) / f"{name}.png" for suite, names in stages.items() for name in names]
    exact = sum(compare(reference / image, candidate / image) for image in frames)
    print(f"{candidate.name}: {exact}/{len(frames)} exact desktop matches; "
          f"{len(frames) - exact} differed only in the panel clock area")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    check(args.reference, args.candidate)
