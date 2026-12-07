"""Build the notification time catalogs from GNOME Shell's po directory (requires polib)."""
from pathlib import Path
import sys

import polib

MESSAGES = {"Just now", "Yesterday"} | {
    f"%d {unit} ago" for unit in ("minute", "hour", "day", "week", "month", "year")
}


def generate(source, dest):
    for path in sorted(source.glob("*.po")):
        original = polib.pofile(str(path))
        catalog = polib.POFile()
        catalog.metadata = {"Content-Type": "text/plain; charset=UTF-8"}
        if "Plural-Forms" in original.metadata:
            catalog.metadata["Plural-Forms"] = original.metadata["Plural-Forms"]
        for entry in original.translated_entries():
            if not entry.msgctxt and entry.msgid in MESSAGES:
                catalog.append(entry)
        if catalog:
            target = dest / path.stem / "LC_MESSAGES" / "strata-notifications.mo"
            target.parent.mkdir(parents=True, exist_ok=True)
            catalog.save_as_mofile(str(target))


if __name__ == "__main__":
    generate(Path(sys.argv[1]), Path(__file__).resolve().parents[1] / "data/share/locale")
