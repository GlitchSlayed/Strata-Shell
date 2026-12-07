import hashlib
import importlib
import io
import json
from pathlib import Path
import tempfile
import unittest

from PIL import Image

report = importlib.import_module("report-pixel-damage")


class PixelDamageTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.blocks = self.root / "blocks"
        self.blocks.mkdir()
        self.image = Image.new("RGB", (8, 4))
        self.receipts = []
        self.capture((0, 0, 8, 4))
        self.image.putpixel((2, 1), (0, 0, 50))
        self.image.putpixel((5, 2), (10, 20, 30))
        self.capture((2, 1, 6, 3))
        self.capture(None)
        (self.root / "frames.csv").write_text(
            "submitted,damage_pixels,repair_pixels\n1,32,32\n1,2,32\n0,0,0\n"
        )

    def capture(self, box):
        index = len(self.receipts)
        row = dict(frame=index, start=index, end=index + 1, box=box,
                   sha256=hashlib.sha256(self.image.tobytes()).hexdigest())
        if box:
            buf = io.BytesIO()
            self.image.crop(box).save(buf, format="PNG")
            data = buf.getvalue()
            row["block"] = hashlib.sha256(data).hexdigest()
            (self.blocks / (row["block"] + ".png")).write_bytes(data)
        self.receipts.append(row)
        self.save()

    def save(self):
        (self.root / "receipt.json").write_text(json.dumps(self.receipts))

    def test_counts_changed_pixels_across_channels_and_excludes_initial_repair(self):
        frames = report.measure(self.root, self.blocks)
        totals = report.compare(frames, frames, exact=True)
        self.assertEqual(totals, dict(changed_pixels=2, damage_pixels=2, repair_pixels=32, submissions=1))
        frames[1]["damage_pixels"] = 3
        with self.assertRaisesRegex(ValueError, "frame 1"):
            report.compare(frames, None, exact=True)

    def test_identical_areas_do_not_substitute_for_matching_pixels(self):
        frames = report.measure(self.root, self.blocks)
        reference = [dict(row) for row in frames]
        reference[1]["sha256"] = reference[0]["sha256"]
        with self.assertRaisesRegex(ValueError, "reference"):
            report.compare(frames, reference, exact=False)

    def test_corrupt_patch_and_overlapping_trace_intervals_are_rejected(self):
        self.receipts[-1]["start"] = 0
        self.save()
        with self.assertRaisesRegex(ValueError, "interval"):
            report.measure(self.root, self.blocks)
        patch = self.blocks / (self.receipts[1]["block"] + ".png")
        patch.write_bytes(b"truncated")
        with self.assertRaisesRegex(ValueError, "corrupt PNG"):
            report.measure(self.root, self.blocks)
