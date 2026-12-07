#!/usr/bin/env python3
"""Summarize callback cadence, render costs and memory for repeated runs of one workload."""
import argparse
from bisect import bisect_right
import csv
import json
import math
from pathlib import Path
from statistics import median

from callback_events import CallbackEvents, CallbackStats
from heap_checkpoints import read_heap_totals


def cpu_summary(intervals):
    total_elapsed = sum(row["elapsed"] for row in intervals)
    thread_totals = {}
    for row in intervals:
        for name, group in row["threads"].items():
            totals = thread_totals.setdefault(name, dict(cpu=0, wait=0, active=0))
            totals["cpu"] += group["cpu_ns"]
            totals["active"] += group["cpu_ns"] > 0
            if "wait_ns" not in group:
                totals["wait"] = None
            elif totals["wait"] is not None:
                totals["wait"] += group["wait_ns"]

    def distribution(rows, field):
        ordered = sorted(rows, key=lambda row: row[field] / row["elapsed"])
        rates = [1000 * row[field] / row["elapsed"] for row in ordered]

        def describe(row):
            return dict(run=row["run"], sample=row["sample"],
                        ms_per_s=round(1000 * row[field] / row["elapsed"], 3),
                        threads_ms_per_s={name: round(1000 * group["cpu_ns"] / row["elapsed"], 3)
                                          for name, group in sorted(row["threads"].items()) if group["cpu_ns"]})
        lower = (len(rows) - 1) // 2
        upper = len(rows) // 2
        return dict(intervals=len(rows), median_ms_per_s=round(median(rates), 3),
                    p95_ms_per_s=round(rates[math.ceil(.95 * len(rates)) - 1], 3),
                    weighted_ms_per_s=round(1000 * sum(row[field] for row in rows) / sum(row["elapsed"] for row in rows), 3),
                    median_intervals=[describe(row) for row in ordered[lower:upper + 1]],
                    peak_interval=describe(ordered[-1]))

    observed = distribution(intervals, "observed_ns")
    exact = [row for row in intervals if row["process_ns"] is not None]
    top_threads = []
    ranked = sorted(thread_totals.items(), key=lambda pair: (-pair[1]["cpu"], pair[0]))
    for name, totals in ranked[:10]:
        if not totals["cpu"]:
            break
        wait = totals["wait"]
        top_threads.append(dict(name=name, active_intervals=totals["active"],
                                cpu_ms_per_s=round(1000 * totals["cpu"] / total_elapsed, 3),
                                runnable_wait_ms_per_s=None if wait is None else round(1000 * wait / total_elapsed, 3)))
    return dict(process=distribution(exact, "process_ns") if exact else None,
                observed_threads=observed, top_threads=top_threads)


def summarize(directories, *, heap=False, cpu=False):
    allocated_objects = allocated_bytes = 0
    bytes_per_round, endpoint_heap_bytes = [], []
    frame_durations, damage, repair = [], [], []
    cpu_per_callback, memory = [], []
    rounds = round_intervals = 0
    cpu_per_round = []
    queue_wait_us = []
    stages = {"submitted": {}, "skipped": {}}
    callback_count = elapsed_ns = intervals = 0
    traced_intervals = 0
    client_stats = CallbackStats()
    client_intervals = 0
    cpu_intervals = []
    for directory in directories:
        events = None
        trace_path = directory / "frames.csv"
        if trace_path.is_file():
            with trace_path.open() as stream:
                rows = list(csv.DictReader(stream))
            frame_ids = [int(row["frame_id"]) for row in rows]
            if any(a >= b for a, b in zip(frame_ids, frame_ids[1:])):
                raise ValueError(f"{trace_path}: expected increasing frame IDs")
        else:
            rows, frame_ids = [], []
        for index, sample in enumerate(json.loads((directory / "samples.json").read_text()), start=1):
            intervals += 1
            if cpu:
                groups = sample["threads"]
                process_ns = sample.get("process_cpu_ns")
                counters = [group[key] for group in groups.values() for key in ("cpu_ns", "wait_ns") if key in group]
                if process_ns is not None:
                    counters.append(process_ns)
                if (sample["elapsed"] <= 0 or any(type(value) is not int or value < 0 for value in counters)):
                    raise ValueError(f"{directory}, sample {index}: invalid CPU interval")
                cpu_intervals.append(dict(run=str(directory), sample=index, elapsed=sample["elapsed"],
                                          process_ns=process_ns, threads=groups,
                                          observed_ns=sum(group["cpu_ns"] for group in groups.values())))
            observations = len(sample["timestamps"])
            count = sample.get("delivered_callbacks", observations)
            if type(count) is not int or count < observations:
                raise ValueError(f"{directory}: invalid client callback count")
            if "first_callback_exclusive" in sample:
                if events is None:
                    events = CallbackEvents(directory / "client-events.csv")
                sequences = events.completed(sample["first_callback_exclusive"], sample["last_callback"])
                if count != len(sequences) or [events.done[seq] * 1000 for seq in sequences] != sample["timestamps"]:
                    raise ValueError(f"{directory}: callback timestamps disagree with the event trace")
                client_stats.add(events, sequences, sample.get("rate"))
                client_intervals += 1
            if "client_rounds" in sample:
                completed = sample["client_rounds"]
                if type(completed) is not int or completed < 0 or completed > observations:
                    raise ValueError(f"{directory}: invalid number of completed client rounds")
                round_intervals += 1
                rounds += completed
                if completed:
                    cpu_per_round.append(sample["total_cpu_ms"] / completed)
            if heap:
                if "heap_before" not in sample or "heap_after" not in sample:
                    raise ValueError(f"{directory}: sample is missing its heap checkpoint pair")
                before, after = (read_heap_totals(directory / sample[key]) for key in ("heap_before", "heap_after"))
                objects = after.allocated_objects - before.allocated_objects
                size = after.allocated_bytes - before.allocated_bytes
                if size < 0 or objects < 0:
                    raise ValueError(f"{directory}: cumulative heap counters decreased between checkpoints")
                allocated_objects += objects
                allocated_bytes += size
                endpoint_heap_bytes.append(after.live_bytes)
                if sample.get("client_rounds", 0):
                    bytes_per_round.append(size / sample["client_rounds"])
            callback_count += count
            elapsed_ns += sample["elapsed"]
            memory.append(sample["memory_kib"]["pss"])
            worker = sample["threads"].get("strata-render")
            if count and worker is not None:
                cpu_per_callback.append(worker["cpu_ns"] / (count * 1e6))
            if "first_frame_exclusive" not in sample:
                continue
            if not trace_path.is_file():
                raise ValueError(f"{directory}: missing frame trace for a measured interval")
            start = bisect_right(frame_ids, sample["first_frame_exclusive"])
            end = bisect_right(frame_ids, sample["last_frame"])
            frames = [row for row in rows[start:end] if row["submitted"] == "1"]
            if end - start != sample["evaluations"] or len(frames) != sample["submitted"]:
                raise ValueError(f"{directory}: measured interval disagrees with the frame trace")
            traced_intervals += 1
            for row in rows[start:end]:
                group = stages["submitted" if row["submitted"] == "1" else "skipped"]
                for stage in ("scene", "compose", "output", "submit"):
                    value = row.get(stage + "_us")
                    if value not in (None, ""):
                        duration = int(value)
                        if duration < 0:
                            raise ValueError(f"{trace_path}: negative {stage} duration")
                        group.setdefault(stage, []).append(duration)
                if row.get("render_queue_us") not in (None, ""):
                    wait_us = int(row["render_queue_us"])
                    if row["origin"] != "dispatch" or wait_us < 0:
                        raise ValueError(f"{trace_path}: invalid render queue time")
                    queue_wait_us.append(wait_us)
            for frame in frames:
                frame_durations.append(int(frame["render_us"]) / 1000)
                damage.append(int(frame["damage_pixels"]))
                repair.append(int(frame["repair_pixels"]))

    if not intervals or elapsed_ns <= 0:
        raise ValueError("expected at least one measured interval with positive elapsed time")
    frame_durations.sort()
    report = {
        "intervals": intervals,
        "callbacks": callback_count,
        "callbacks_per_second": round(callback_count * 1e9 / elapsed_ns, 3),
        "median_render_thread_ms_per_callback": round(median(cpu_per_callback), 3) if cpu_per_callback else None,
        "median_pss_kib": median(memory),
        "traced_intervals": traced_intervals,
        "submissions": len(frame_durations) if traced_intervals else None,
        "median_render_ms": round(median(frame_durations), 3) if frame_durations else None,
        "p95_render_ms": round(frame_durations[math.ceil(.95 * len(frame_durations)) - 1], 3) if frame_durations else None,
        "damaged_px": median(damage) if damage else None,
        "repaired_px": median(repair) if repair else None,
    }
    if cpu:
        report["cpu"] = cpu_summary(cpu_intervals)
    if heap:
        report["heap"] = dict(
            intervals=intervals, allocated_objects=allocated_objects, allocated_bytes=allocated_bytes,
            median_endpoint_live_bytes=median(endpoint_heap_bytes),
            median_allocated_bytes_per_round=median(bytes_per_round) if bytes_per_round else None,
        )
    if round_intervals:
        report["client_rounds"] = dict(
            intervals=round_intervals, completed=rounds,
            median_cpu_ms_per_round=round(median(cpu_per_round), 3) if cpu_per_round else None,
        )
    if any(stages.values()):
        report["stages"] = {}
        for outcome, group in stages.items():
            if group:
                report["stages"][outcome] = {}
                for stage, durations in group.items():
                    durations.sort()
                    report["stages"][outcome][stage] = dict(
                        evaluations=len(durations), median_us=median(durations),
                        p95_us=durations[math.ceil(.95 * len(durations)) - 1],
                    )
    if client_intervals:
        report["client_events"] = dict(intervals=client_intervals, **client_stats.result())
    if queue_wait_us:
        queue_wait_us.sort()
        report["render_queue"] = dict(evaluations=len(queue_wait_us), median_us=median(queue_wait_us),
                                      p95_us=queue_wait_us[math.ceil(.95 * len(queue_wait_us)) - 1],
                                      max_us=queue_wait_us[-1])
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("runs", type=Path, nargs="+", help="recording directories for the same workload and build")
    parser.add_argument("--heap", action="store_true", help="include recorded heap checkpoint totals and allocations per client round")
    parser.add_argument("--cpu", action="store_true", help="rank thread CPU and show the intervals behind the median and peak")
    args = parser.parse_args()
    try:
        print(json.dumps(summarize(args.runs, heap=args.heap, cpu=args.cpu), indent=2))
    except (OSError, ValueError, KeyError) as error:
        parser.exit(1, f"{error}\n")
