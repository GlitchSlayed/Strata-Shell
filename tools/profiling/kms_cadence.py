"""Summarize the kernel confirmations for one KMS presentation group."""
import math
from statistics import median


def scanout_cadence(rows):
    """Use the DRM vblank sequence to include refreshes between sparse page flips."""
    heads = {}
    skew = []
    probes = None
    routes = {}
    for line, row in enumerate(rows, 2):
        events = [(int(row["crtc"]), int(row["sequence"]), int(row["event_us"]))]
        events.extend(tuple(map(int, event.split(":"))) for event in row.get("mirror_events", "").split("|") if event)
        controllers = {crtc for crtc, _, _ in events}
        if len(controllers) != len(events) or (heads and heads.keys() != controllers):
            raise ValueError(f"incomplete or duplicate CRTC group on line {line}")
        if "transfer" in row:
            route = row["transfer"]
            if not route:
                raise ValueError(f"missing presentation route on line {line}")
            routes[route] = routes.get(route, 0) + 1
        times = []
        for crtc, seq, time in events:
            if crtc <= 0 or not 0 <= seq < 2**32 or time < 0:
                raise ValueError(f"invalid DRM flip on line {line}")
            times.append(time)
            head = heads.setdefault(crtc, dict(last=None, periods=[], refreshes=0, span=0, longest=0))
            if head["last"] is not None:
                previous, t = head["last"]
                delta = (seq - previous) % 2**32
                if not 0 < delta < 2**31 or time <= t:
                    raise ValueError(f"non-advancing DRM flip on line {line}")
                gap = time - t
                head["periods"].append(gap / delta)
                head["refreshes"] += delta
                head["span"] += gap
                head["longest"] = max(head["longest"], gap)
            head["last"] = seq, time
        skew.append(max(times) - min(times))
        if "precollected_crtcs" in row:
            count = int(row["precollected_crtcs"])
            if not 0 <= count <= len(events):
                raise ValueError(f"invalid precollected CRTC count on line {line}")
            if probes is None:
                probes = dict(partial=0, complete=0, partial_with_overlap=0, partial_overlap_us=0)
            if count == len(events):
                probes["complete"] += 1
            elif count:
                probes["partial"] += 1
                start = int(row["lookahead_start_us"])
                if start:
                    overlap = min(int(row["lookahead_us"]), max(0, max(times) - start))
                    probes["partial_with_overlap"] += overlap > 0
                    probes["partial_overlap_us"] += overlap
    controllers = {}
    for crtc, head in heads.items():
        intervals = len(head["periods"])
        controllers[str(crtc)] = dict(
            intervals=intervals,
            estimated_hz=round(1e6 / median(head["periods"]), 3) if intervals else None,
            confirmed_flip_hz=round(1e6 * intervals / head["span"], 3) if intervals else None,
            observed_span_us=head["span"],
            longest_flip_interval_us=head["longest"] if intervals else None,
            vblanks_without_flip=head["refreshes"] - intervals,
        )
    return dict(flips=len(skew), controllers=controllers, precollected=probes,
                p95_group_skew_us=sorted(skew)[math.ceil(.95 * len(skew))-1] if skew else None,
                presentation_routes=routes)


if __name__ == "__main__":
    import argparse
    import csv
    import json
    from pathlib import Path

    parser = argparse.ArgumentParser(description="Report refresh and presentation cadence for each KMS trace.")
    parser.add_argument("traces", nargs="+", type=Path)
    args = parser.parse_args()
    try:
        reports = {}
        for path in args.traces:
            with path.open(newline="") as stream:
                reports[str(path)] = scanout_cadence(csv.DictReader(stream))
        print(json.dumps(reports, indent=2))
    except (OSError, KeyError, ValueError) as error:
        parser.exit(1, f"{error}\n")
