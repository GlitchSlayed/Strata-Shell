#!/usr/bin/env python3
"""Count client texture preparation routes logged by RUST_LOG=client_snapshot=trace."""
import argparse
import json
import re
from collections import Counter
from pathlib import Path

ansi = re.compile(r"\x1b\[[0-9;]*m")


def summarize(lines):
    totals = Counter()
    buffers = {}
    for index, line in enumerate(lines, 1):
        message = ansi.sub("", line)
        if "client_snapshot: prepare client texture " not in message:
            continue
        fields = dict(re.findall(r'(\w+)="?([\w-]+)"?', message))
        try:
            width, height = (int(fields[k]) for k in ("width", "height"))
            if min(width, height) <= 0:
                raise ValueError
            field = {"current": "cached", "retained": "surface_alive"}[fields["route"]]
            flag = {"true": True, "false": False}[fields[field]]
            if field == "cached":
                route = "cached" if flag else "current_import"
            else:
                route = "superseded" if flag else "destroyed"
        except (KeyError, ValueError) as exc:
            raise ValueError(f"invalid client snapshot event on line {index}") from exc
        totals[route] += 1
        buffers.setdefault(f"{width}x{height}", Counter())[route] += 1
    return dict(preparations=sum(totals.values()), routes=dict(totals), by_buffer_size=buffers)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    args = parser.parse_args()
    try:
        with args.log.open() as stream:
            print(json.dumps(summarize(stream), indent=2, sort_keys=True))
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
