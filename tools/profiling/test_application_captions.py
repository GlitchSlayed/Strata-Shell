import importlib
import json
import tempfile
import unittest
from pathlib import Path

from PIL import Image

compare = importlib.import_module("report-application-captions").compare


class ApplicationCaptionComparison(unittest.TestCase):
    def test_icon_mask_uses_separately_rounded_extents_and_excludes_member_popovers(self):
        mask = importlib.import_module("report-application-captions").icon_mask
        row = {"bounds": [0, 3, 25, 62], "children": [{"bounds": [4, 9, 10, 50]}]}
        rows = {"switcher": row}
        # A 6px icon occupies 8 device pixels at 125%. Both origins end in .5.
        self.assertEqual(mask((64, 90), 1.25, rows).getbbox(), (8, 23, 16, 31))
        rows["switcher-members"] = {}
        self.assertIsNone(mask((64, 90), 1.25, rows).getbbox())

    def test_blend_tolerance_is_local_and_navigation_must_match(self):
        with tempfile.TemporaryDirectory() as directory:
            reference, candidate = (Path(directory) / name for name in ("reference", "candidate"))
            row = {"id": "switcher", "name": "Applications",
                   "children": [{"bounds": [4, 4, 40, 48], "focused": True}]}
            for dest in (reference, candidate):
                dest.mkdir()
                (dest / "selections.csv").write_text("open,1\nclosed,3\n")
                for name, rows in [("open", [row]), ("closed", [])]:
                    tree = {"outputs": [{"scale": 1.25, "surfaces": rows}]}
                    (dest / (name + ".json")).write_text(json.dumps(tree))
                    Image.new("RGB", (100, 100)).save(dest / (name + ".png"))

            self.assertEqual(compare(reference, candidate, exact=True)["open"]["changed_pixels"], 0)
            image = Image.new("RGB", (100, 100))
            image.putpixel((30, 25), (2, 0, 1))
            image.save(candidate / "open.png")
            self.assertEqual(compare(reference, candidate)["open"],
                             dict(changed_pixels=1, max_channel_delta=2, outside_captions=0))

            with self.assertRaisesRegex(ValueError, "exact RGB"):
                compare(reference, candidate, exact=True)

            for pos, value in [((30, 25), 3), ((30, 20), 1)]:
                changed = image.copy()
                changed.putpixel(pos, (value, 0, 0))
                changed.save(candidate / "open.png")
                with self.assertRaisesRegex(ValueError, "glyph blending precision"):
                    compare(reference, candidate)

            image.save(candidate / "open.png")
            row["children"][0]["focused"] = False
            (candidate / "open.json").write_text(json.dumps({"outputs": [{"scale": 1.25, "surfaces": [row]}]}))
            with self.assertRaisesRegex(ValueError, "selection, labels or geometry"):
                compare(reference, candidate)
