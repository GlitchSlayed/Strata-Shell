"""Print Strata's overview search strings from a GNOME Shell po directory."""
import ast
from pathlib import Path
import sys

messages = (
    ("Type to search", "Type to search…"),
    ("Searching", "Searching…"),
    ("No results", "No results."),
)
po_dir = Path(sys.argv[1])
for locale in (po_dir / "LINGUAS").read_text().split():
    entries = {}
    for block in (po_dir / (locale + ".po")).read_text().split("\n\n"):
        fields = {}
        field = None
        for line in block.splitlines():
            if line.startswith(("msgid ", "msgstr ")):
                field, value = line.split(" ", 1)
                fields[field] = ast.literal_eval(value)
            elif line.startswith('"') and field:
                fields[field] += ast.literal_eval(line)
            elif line.startswith("msgctxt ") or (line.startswith("#,") and "fuzzy" in line):
                break
        else:
            if fields.get("msgstr") and fields.get("msgid"):
                entries[fields["msgid"]] = fields["msgstr"]
    texts = [next((entries[k] for k in keys if k in entries), "") for keys in messages]
    if any(texts):
        assert all(not any(c in text for c in "\t\r\n") for text in texts)
        print(locale, *texts, sep="\t")
