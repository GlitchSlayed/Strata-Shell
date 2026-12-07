"""Build localized System and Utilities directory entries from GNOME Shell's PO files."""
from pathlib import Path
import sys

import polib

source = Path(sys.argv[1])
output = Path(__file__).resolve().parents[1] / "data/share/desktop-directories"
output.mkdir(parents=True, exist_ok=True)
labels = {name: [] for name in ("System", "Utilities")}
for locale in (source / "LINGUAS").read_text().split():
    catalog = polib.pofile(str(source / f"{locale}.po"))
    for name, entries in labels.items():
        message = catalog.find(name, msgctxt=False)
        if message and not message.msgctxt and message.translated():
            value = message.msgstr.replace("\\", "\\\\").replace("\n", "\\n")
            entries.append(f"Name[{locale}]={value}")

for name, entries in labels.items():
    path = output / f"X-GNOME-Shell-{name}.directory"
    path.write_text("\n".join(["[Desktop Entry]", "Type=Directory", f"Name={name}", *entries, ""]))
