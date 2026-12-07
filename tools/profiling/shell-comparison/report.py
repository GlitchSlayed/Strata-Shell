#!/usr/bin/env python3
"""Validate the raw pair summaries and frame traces, then recreate the report."""
import argparse
import csv
import gzip
import math
import statistics
from collections import defaultdict
from pathlib import Path

import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.lines import Line2D
from matplotlib.ticker import MaxNLocator

STATES = {"idle": "Desktop", "static": "One static window", "overview": "Overview"}
ACTIVE = {"sparse": "60 × 60 patch", "scroll": "Document scroll", "full": "Full repaint",
          "callback": "Callback only"}
SHELLS = ("Strata", "GNOME")
COLORS = {"Strata": "#C34616", "GNOME": "#285E95"}


def load(folder):
    runs = defaultdict(dict)
    with (folder / "trials.csv").open() as f:
        for row in csv.DictReader(f):
            key = row["case"], row["shell"]
            pair = int(row["pair"])
            if pair in runs[key]:
                raise ValueError(f"Duplicate trial {key} / {pair}")
            runs[key][pair] = {k: float(v) for k, v in row.items()
                               if k not in ("pair", "shell", "case") and v != ""}
    pairs = set(runs["idle", "Strata"])
    cases = {**STATES, **ACTIVE}
    if pairs != set(range(1, len(pairs) + 1)) or not pairs or set(runs) != {(c, s) for c in cases for s in SHELLS}:
        raise ValueError("Missing matched conditions")
    if any(set(group) != pairs for group in runs.values()):
        raise ValueError("Incomplete crossover pairs")
    for group in runs.values():
        for run in group.values():
            if run["seconds"] <= 0 or any(not math.isfinite(x) or x < 0 for x in run.values()):
                raise ValueError("Invalid timing or memory sample")
    traces = defaultdict(dict)
    with gzip.open(folder / "callbacks.csv.gz", "rt") as f:
        for row in csv.DictReader(f):
            key = row["case"], row["shell"], int(row["pair"])
            frame = int(row["frame"])
            if frame in traces[key]:
                raise ValueError(f"Duplicate frame in {key}")
            traces[key][frame] = int(row["queued_to_callback_us"])
    if set(traces) != {(c,s,p) for c in ACTIVE for s in SHELLS for p in pairs}:
        raise ValueError("Missing callback group")
    lengths = set()
    for (case, shell, pair), values in traces.items():
        run = runs[case, shell][pair]
        frames = int(run["commits"])
        lengths.add(frames)
        if len(values) != frames or min(values.values()) < 0 or max(values)-min(values)+1 != frames:
            raise ValueError("Missing or invalid per-frame data")
        p95 = sorted(values.values())[math.ceil(.95*frames)-1] / 1000
        if not math.isclose(p95, run["callback_p95_ms"]):
            raise ValueError("p95 differs from raw callback trace")
    if len(lengths) != 1:
        raise ValueError("Unequal workload lengths")
    return runs, sorted(pairs)


def metric(run, name):
    cpu = run["shell_cpu_s"] + run["host_cpu_s"]
    if name == "pss":
        return run["shell_pss_mib"] + run["host_pss_mib"]
    if name == "cpu":
        return 100 * cpu / run["seconds"]
    if name == "cpu_frame":
        return 1000 * cpu / run["commits"]
    if name == "shell_cpu_frame":
        return 1000 * run["shell_cpu_s"] / run["commits"]
    if name == "throughput":
        return run["commits"] / run["seconds"]
    return run[name]


def values(runs, pairs, case, shell, name):
    return [metric(runs[case, shell][p], name) for p in pairs]


def chart(folder, runs, pairs, cases, columns, title, file):
    plt.rcParams.update({"font.family":"DejaVu Sans", "font.size":10,
                         "axes.spines.top":False, "axes.spines.right":False,
                         "axes.spines.left":False})
    fig, axes = plt.subplots(1, 2, figsize=(9.4, 1.15 + len(cases) * .79 + .85),
                             gridspec_kw={"wspace":.65})
    fig.subplots_adjust(top=.76, bottom=.16, left=.20, right=.965)
    fig.suptitle(title, x=.035, y=.97, ha="left", fontsize=16, fontweight="bold")
    legend = [Line2D([], [], color=COLORS[s], marker="o", lw=1.3, label=s if s=="Strata" else "GNOME 51.0")
              for s in SHELLS]
    fig.legend(handles=legend, loc="upper right", bbox_to_anchor=(.985,.985), frameon=False, ncol=2)
    for ax, (name, label) in zip(axes, columns):
        ax.set_title(label, loc="left", fontsize=11, fontweight="bold", pad=8)
        ax.set_axisbelow(True)
        ax.grid(axis="x", color="#DCE1E5", lw=.65)
        hi = 0
        for j, case in enumerate(cases):
            for shell, dy in zip(SHELLS, [.13, -.13]):
                vals = values(runs, pairs, case, shell, name)
                mid = statistics.median(vals)
                y = len(cases)-1-j+dy
                ax.plot([min(vals),max(vals)],[y,y],lw=1.8,c=COLORS[shell],solid_capstyle="round")
                ax.plot(mid,y,"o",c=COLORS[shell],ms=6.5)
                hi=max(hi,max(vals))
        ax.set_xlim(0,hi*1.09 or 1)
        ax.set_ylim(-.52,len(cases)-.48)
        ax.set_yticks(list(reversed(range(len(cases)))), list(cases.values()))
        ax.tick_params(axis="y",length=0,labelsize=9)
        ax.tick_params(axis="x",length=3,color="#9CA3AA",labelsize=9)
        ax.xaxis.set_major_locator(MaxNLocator(nbins=4, min_n_ticks=3))
        ax.spines["bottom"].set_color("#AAB1B7")
    fig.text(.035,.035,f"Dots show medians. Lines span {len(pairs)} runs per shell.   •   Mesa llvmpipe, 1280 × 720, 60 Hz",
             color="#404952", fontsize=9)
    fig.savefig(folder / file, dpi=180, facecolor="white")
    plt.close(fig)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    folder = parser.parse_args().folder
    runs, pairs = load(folder)
    chart(folder, runs, pairs, STATES, [("pss","Proportional memory (MiB)"),("cpu","Idle CPU (% of one core)")],
          "Settled desktop", "desktop.png")
    chart(folder, runs, pairs, ACTIVE, [("cpu_frame","CPU per update (ms)"),("callback_p95_ms","Frame callback p95 (ms)")],
          "Fullscreen Wayland client", "client.png")
    sections = [
        ("Desktop and overview", STATES, [("pss","Display-process PSS","MiB"),("cpu","Display-process CPU","%"),
                                            ("shell_pss_mib","Shell PSS","MiB")]),
        ("Fullscreen client", ACTIVE, [("cpu_frame","Display-process CPU per update","ms"),
                                      ("shell_cpu_frame","Shell CPU per update","ms"),
                                      ("callback_p95_ms","Frame callback p95","ms"),
                                      ("throughput","Acknowledged updates per second","/s")])]
    lines = ["# Measurements", "", "Each cell gives the median and [minimum, maximum] of the per-run results. "
             "Relative change is the median of 100 × (Strata / GNOME − 1) across pairs. The last column counts paired runs in which Strata used less memory or time, or delivered more updates per second. "
             "The display-process scope includes Weston for Strata. See the [comparison method](README.md)."]
    for title, cases, metrics in sections:
        lines.extend(["", f"## {title}", "", "| Workload | Metric | Strata | GNOME 51.0 | Relative change | Pairs favoring Strata |",
                      "| --- | --- | ---: | ---: | ---: | ---: |"])
        for case, label in cases.items():
            for name, desc, unit in metrics:
                a,b = [values(runs,pairs,case,s,name) for s in SHELLS]
                def stats(vals):
                    return f"{statistics.median(vals):.2f} [{min(vals):.2f}, {max(vals):.2f}]"
                wins = sum((x>y if name=="throughput" else x<y) for x,y in zip(a,b))
                ratios = [100 * (x / y - 1) for x, y in zip(a, b) if y > 0]
                change = f"{statistics.median(ratios):+.1f}%" if len(ratios) == len(pairs) else "—"
                lines.append(f"| {label} | {desc} ({unit}) | {stats(a)} | {stats(b)} | {change} | {wins}/{len(pairs)} |")
    (folder / "results.md").write_text("\n".join(lines)+"\n")


if __name__ == "__main__":
    main()
