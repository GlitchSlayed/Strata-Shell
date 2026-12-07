#!/usr/bin/env python3
"""Replay adaptive queue decisions from STRATA_PROFILE_OUTPUT_QUEUE."""
import argparse
import csv
import json
import math
from pathlib import Path
from statistics import median

from kms_cadence import scanout_cadence


def capacity(recovery, mode, loaded, dynamic):
    previous_mode, remaining = recovery
    remaining = max(remaining - 1, 0) if previous_mode == mode else 0
    if loaded:
        remaining = 8
    return (mode, remaining), 2 if dynamic and remaining else 1


def summarize(rows):
    groups = {}
    for line, row in enumerate(rows, 2):
        output = row["output"]
        if output not in groups:
            groups[output] = dict(state=(None, 0), old_state=(None, 0), last=-1, work=[], wait=[],
                                  extra=0, wait_only=0, normal_wait=0, expensive=0, excess_wait=0, pending=0)
        g = groups[output]
        mode = tuple(int(row[key]) for key in ("width", "height", "refresh_mhz"))
        time, work, wait, dynamic, observed, pending = (
            int(row[key]) for key in ("completed_us", "work_ns", "flip_wait_ns", "dynamic", "capacity", "pending"))
        if not output or min(mode) <= 0 or time < 0 or time < g["last"] or min(work, wait) < 0 or dynamic not in (0, 1) or pending not in (0, 1):
            raise ValueError(f"invalid queue observation on line {line}")
        rate = max(1000, mode[2])
        period = (10**12 + rate // 2) // rate
        slow = work + max(0, wait - period) >= period
        if "callback_clock" in row:
            clock = row["callback_clock"]
            if clock not in ("page_flip", "timer"):
                raise ValueError(f"invalid callback clock on line {line}")
            clocks = g.setdefault("clocks", {"page_flip": 0, "timer": 0})
            clocks[clock] += 1
        g["state"], limit = capacity(g["state"], mode, slow, dynamic)
        g["old_state"], old_limit = capacity(g["old_state"], mode, work + wait >= period, dynamic)
        if limit != observed:
            raise ValueError(f"line {line}: expected capacity {limit}, got {observed}")
        g["extra"] += limit == 2
        g["wait_only"] += old_limit == 2 and limit == 1
        g["normal_wait"] += work + wait >= period and not slow
        g["expensive"] += work >= period
        g["excess_wait"] += slow and work < period
        g["pending"] += pending
        g["work"].append(work)
        g["wait"].append(wait)
        g["last"] = time
    if not groups:
        raise ValueError("expected at least one completed dispatch snapshot")
    results = {}
    for name, g in groups.items():
        work = sorted(g["work"])
        waits = sorted(value for value in g["wait"] if value)
        results[name] = dict(samples=len(work), expanded_capacity=g["extra"],
            additional_expansions_counting_all_wait=g["wait_only"],
            within_budget_after_discounting_wait=g["normal_wait"],
            work_over_budget=g["expensive"], over_budget_after_excess_wait=g["excess_wait"],
            completions_with_pending_successor=g["pending"],
            median_work_ms=median(work) / 1e6, p95_work_ms=work[math.ceil(.95 * len(work))-1] / 1e6,
            completions_with_flip_wait=len(waits), median_flip_wait_ms=median(g["wait"]) / 1e6,
            median_nonzero_flip_wait_ms=median(waits) / 1e6 if waits else None)
        if "clocks" in g:
            results[name]["completion_clocks"] = g["clocks"]
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("traces", type=Path, nargs="+")
    parser.add_argument("--kms", type=Path, help="also summarize the DRM page-flip trace for a native output group")
    args = parser.parse_args()
    try:
        results = {}
        for path in args.traces:
            with path.open(newline="") as stream:
                results[str(path)] = summarize(csv.DictReader(stream))
        if args.kms:
            with args.kms.open(newline="") as stream:
                kms = scanout_cadence(csv.DictReader(stream))
                if not kms["flips"]:
                    raise ValueError("expected confirmed KMS page flips")
                results[str(args.kms)] = kms
        print(json.dumps(results, indent=2))
    except (OSError, ValueError, KeyError) as error:
        parser.exit(1, f"{error}\n")
