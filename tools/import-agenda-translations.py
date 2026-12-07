"""Print the native agenda catalog from the GNOME Shell po directory."""

import ast
import sys
from pathlib import Path

# The column order matches LABELS in src/agenda.rs.
messages = [
    ("", "Today"), ("", "Yesterday"), ("", "Tomorrow"),
    ("calendar heading", "%B %-d"), ("calendar heading", "%B %-d %Y"),
    ("", "No Events"), ("event list time", "All Day"), ("", "%m/%d"),
]


def read_entries(source):
    active, obsolete = {}, {}
    for block in source.split("\n\n"):
        fields = {}
        field = None
        retired = False
        for raw in block.splitlines():
            line = raw.removeprefix("#~ ")
            if line.startswith("#,") and "fuzzy" in line.split(", "):
                break
            if line.startswith(("msgid ", "msgstr ", "msgctxt ")):
                field, value = line.split(" ", 1)
                fields[field] = ast.literal_eval(value)
                retired = retired or raw.startswith("#~ ")
            elif line.startswith('"') and field:
                fields[field] += ast.literal_eval(line)
            else:
                field = None
        else:
            if fields.get("msgid") and fields.get("msgstr"):
                catalog = obsolete if retired else active
                catalog[fields.get("msgctxt", ""), fields["msgid"]] = fields["msgstr"]
    return active, obsolete


card_messages = {
    "World Clocks": (),
    "Add World Clocks…": ("Add world clocks…",),
    "Select Weather Location…": ("Select a location…",),
}


def main(po_dir, cards=False):
    for path in sorted(po_dir.glob("*.po")):
        active, obsolete = read_entries(path.read_text(encoding="utf-8"))
        values = []
        keys = [("", key) for key in card_messages] if cards else messages
        for context, message in keys:
            key = (context, message)
            value = active.get(key, "")
            if not value and cards:
                value = next((active["", k] for k in card_messages[message] if ("", k) in active), "")
            if not value and context == "calendar heading":
                value = active.get(("", message), "")
            if not value and message in ("Today", "Yesterday", "Tomorrow"):
                # Older calendars used the same standalone relative-day labels.
                value = obsolete.get(key, "")
            if any(ch in value for ch in "\r\n\t"):
                raise ValueError(f"{path}: invalid TSV field for {message}")
            values.append(value)
        if any(values):
            print(path.stem, *values, sep="\t")


if __name__ == "__main__":
    main(Path(sys.argv[1]), cards="--cards" in sys.argv[2:])
