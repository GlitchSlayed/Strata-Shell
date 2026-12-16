#!/usr/bin/env python3
"""Profile a Strata session on Linux or summarize a saved recording."""
import argparse
import csv
from contextlib import ExitStack
import ctypes.util
import json
import os
import re
from pathlib import Path
import math
import signal
import socket
import subprocess
import sys
import tempfile
import time


helpers = str(Path(__file__).resolve().with_name("profiling"))
if helpers not in sys.path:
    sys.path.insert(0, helpers)
from cpu_profile import thread_preload


def memory(pid):
    fields = {}
    for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
        name, _, value = line.partition(":")
        if name in ("Rss", "Pss", "Private_Clean", "Private_Dirty"):
            fields[name] = int(value.split()[0])
    return fields


def cpu_ticks(pid):
    # Everything after the final ')' starts with field 3 (state).
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(fields[11]) + int(fields[12])


def thread_times(pid):
    for task in Path(f"/proc/{pid}/task").iterdir():
        try:
            # Resolve both files against the same task even if Linux reuses its TID.
            directory = os.open(task, os.O_RDONLY | os.O_DIRECTORY)
            try:
                def from_task(path, flags):
                    return os.open(path, flags, dir_fd=directory)

                with open("stat", "rb", opener=from_task) as stream:
                    stat = stream.read()
                with open("schedstat", "rb", opener=from_task) as stream:
                    schedstat = stream.read()
            finally:
                os.close(directory)
            comm, fields = stat[stat.index(b"(") + 1:].rsplit(b")", 1)
            name = comm.decode(errors="replace")
            birth = int(fields.split()[19])  # field 22, starttime in clock ticks
            runtime, waiting, slices = map(int, schedstat.split()[:3])
        except (FileNotFoundError, ProcessLookupError):
            continue
        yield int(task.name), name, runtime, waiting, slices, birth


THREAD_COUNTERS = ("cpu_ns", "runqueue_ns", "timeslices")


def summarize_thread_timeline(path, window=None):
    """Count deltas only for a task observed in consecutive snapshots inside the window."""
    previous = {}
    previous_ns = None
    first = last = None
    count = 0
    totals = {}
    with path.open("rb") as stream:
        for line in stream:
            if not line.endswith(b"\n"):
                break
            sample = json.loads(line)
            seconds = sample["seconds"]
            if window and not window[0] <= seconds <= window[1]:
                continue
            now = sample["monotonic_ns"]
            if previous_ns is not None and now <= previous_ns:
                raise ValueError("thread observations are out of time order")
            current = {}
            for task in sample["threads"]:
                key = task["tid"], task["start_ticks"]
                if key in current:
                    raise ValueError(f"duplicate thread {key} in one observation")
                current[key] = tuple(task[name] for name in THREAD_COUNTERS)
                if key not in totals:
                    totals[key] = dict(tid=key[0], start_ticks=key[1], intervals=0, observed_ns=0,
                                       cpu_ns=0, runqueue_ns=0, timeslices=0)
                result = totals[key]
                result["name"] = task["name"]
                if key in previous:
                    for name, value, old in zip(THREAD_COUNTERS, current[key], previous[key]):
                        if value < old:
                            raise ValueError(f"thread {key} {name} counter decreased")
                        result[name] += value - old
                    result["observed_ns"] += now - previous_ns
                    result["intervals"] += 1
            first = seconds if count == 0 else first
            last = seconds
            count += 1
            previous, previous_ns = current, now
    ranked = sorted(totals.values(), key=lambda t: (-t["cpu_ns"], t["tid"], t["start_ticks"]))
    return dict(samples=count, first_seconds=first, last_seconds=last, threads=ranked)


def complete_rows(path):
    with path.open() as stream:
        yield from csv.DictReader(line for line in stream if line.endswith("\n"))


def summarize_components(path):
    groups = {}
    byte_counts = {}
    for row in complete_rows(path):
        name, event = row["component"], row["event"]
        groups.setdefault(name, {}).setdefault(event, []).append(int(row["lookup_ns"]))
        if value := row.get("raster_bytes"):
            key = (name, event)
            byte_counts[key] = byte_counts.get(key, 0) + int(value)
    results = {}
    for name, events in groups.items():
        results[name] = {}
        for event, values in events.items():
            metrics = {"count": len(values), "total_ns": sum(values),
                       "p50_ns": sorted(values)[(len(values) - 1) // 2]}
            if (name, event) in byte_counts:
                metrics["raster_bytes"] = byte_counts[name, event]
            results[name][event] = metrics
    return results


def percentiles(values):
    ordered = sorted(values)
    return {f"p{p}": ordered[math.ceil(len(ordered) * p / 100) - 1] for p in (50, 95, 99)}


class RepairGroups:
    """Accumulate pixel totals and exact timing distributions per repair category."""

    def __init__(self, timing_fields):
        self.timing_fields = timing_fields
        self.groups = {}

    def add(self, row):
        damage = int(row["damage_pixels"])
        repair = int(row["repair_pixels"])
        if repair > damage:
            label = "expanded"
        elif repair < damage:
            label = "smaller"
        else:
            label = "equal" if repair else "empty"
        group = self.groups.get(label)
        if group is None:
            group = self.groups[label] = dict(count=0, damage_pixels=0, repair_pixels=0)
            for field in self.timing_fields:
                if field in row:
                    group[field] = []
        group["count"] += 1
        group["damage_pixels"] += damage
        group["repair_pixels"] += repair
        for field in self.timing_fields:
            if field in group:
                group[field].append(int(row[field]))

    def summary(self):
        result = {}
        for label, group in self.groups.items():
            metrics = group.copy()
            for field in self.timing_fields:
                if field in group:
                    metrics[field] = percentiles(group[field])
            result[label] = metrics
        return result


class FrameGroup:
    """Store only percentile samples. Accumulate the other per-view metrics in place."""

    def __init__(self, row):
        times = ("scene_us", "compose_us", "output_us", "submit_us", "render_us")
        counters = ("transition_draws", "transition_regions", "transition_source_preparations",
                    "transition_textured_layers", "overlay_uploads", "overlay_upload_bytes",
                    "stage_clips", "stage_pixels", "banner_underlay_uploads", "banner_underlay_upload_bytes",
                    "client_shm_uploads", "client_shm_upload_bytes")
        self.times = {field: [] for field in times if field in row}
        self.totals = {field: 0 for field in counters if field in row}
        self.repairs = RepairGroups(("output_us", "submit_us")) if "damage_pixels" in row else None
        self.count = 0
        self.over_budget = 0

    def add(self, row):
        self.count += 1
        for field, samples in self.times.items():
            samples.append(int(row[field]))
        for field in self.totals:
            self.totals[field] += int(row[field])
        if self.repairs is not None:
            self.repairs.add(row)
        self.over_budget += int(row["render_us"]) * int(row["refresh_mhz"]) > 1_000_000_000

    def summary(self):
        metrics = {"count": self.count}
        metrics.update({field: percentiles(values) for field, values in self.times.items()})
        if self.repairs is not None:
            costs = self.repairs.summary()
            for field in ("damage_pixels", "repair_pixels"):
                metrics[field] = sum(group[field] for group in costs.values())
            metrics["by_repair"] = costs
        metrics.update(self.totals)
        metrics["over_budget"] = self.over_budget
        return metrics


def summarize_frames(path):
    groups = {}
    result = {"evaluations": 0, "submissions": 0, "groups": {}}
    for row in complete_rows(path):
        if result["evaluations"] == 0 and "stage_clips" in row:
            result["stage_without_submission"] = dict(frames=0, clips=0, pixels=0)
        result["evaluations"] += 1
        if row.get("submitted", "1") != "1":
            if row["submitted"] == "0" and "stage_clips" in row and int(row["stage_clips"]):
                offscreen = result["stage_without_submission"]
                offscreen["frames"] += 1
                offscreen["clips"] += int(row["stage_clips"])
                offscreen["pixels"] += int(row["stage_pixels"])
            continue
        result["submissions"] += 1
        label = f'{row.get("origin", "all")}/{row.get("view", "desktop")}'
        if label not in groups:
            groups[label] = FrameGroup(row)
        groups[label].add(row)
    result["groups"] = {label: group.summary() for label, group in groups.items()}
    return result


def summarize_gpu(frames_path, queries_path):
    """Index delayed query results, then stream successful submissions in frame order."""
    samples = {}
    unavailable = {}
    for row in complete_rows(queries_path):
        if not row["frame_id"]:
            unavailable = {"available": False, "reason": row["status"]}
            samples.clear()
            break
        samples[row["frame_id"]] = (row["status"], row.get("scene_ns"), row.get("compose_ns"), row.get("output_ns"))

    bypass_views = {"direct-scanout", "overlay-scanout"}
    submissions = bypassed = 0
    counts, groups, repairs = {}, {}, {}
    for frame in complete_rows(frames_path):
        if frame["submitted"] != "1":
            continue
        submissions += 1
        bypass = frame["view"] in bypass_views
        if unavailable:
            bypassed += bypass
            continue
        sample = samples.get(frame["frame_id"])
        if bypass:
            status = "scanout_bypass"
        else:
            status = sample[0] if sample else "unresolved"
        counts[status] = counts.get(status, 0) + 1
        if status != "ok":
            continue
        label = f'{frame["origin"]}/{frame["view"]}'
        if label not in groups:
            groups[label] = {field: [] for field in ("scene_ns", "compose_ns", "output_ns", "frame_ns")}
            if "damage_pixels" in frame and "repair_pixels" in frame:
                repairs[label] = RepairGroups(("output_ns",))
        scene, compose, output = map(int, sample[1:])
        columns = groups[label]
        columns["scene_ns"].append(scene)
        columns["compose_ns"].append(compose)
        columns["output_ns"].append(output)
        columns["frame_ns"].append(scene + compose + output)
        if label in repairs:
            frame["output_ns"] = output
            repairs[label].add(frame)

    if unavailable:
        unavailable["submissions"] = submissions
        if bypassed:
            unavailable["status"] = {"scanout_bypass": bypassed}
            if submissions > bypassed:
                unavailable["status"][unavailable["reason"]] = submissions - bypassed
        return unavailable
    del samples
    metrics = {}
    for label, columns in groups.items():
        group = {"count": len(columns["frame_ns"])}
        group.update({field: percentiles(values) for field, values in columns.items()})
        if label in repairs:
            group["by_repair"] = repairs[label].summary()
        metrics[label] = group
    return {"available": True, "submissions": submissions, "status": counts, "groups": metrics}


def write_summary(path, summary):
    # A reader can open the last complete summary during an offline replay.
    stream = tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False)
    temporary = Path(stream.name)
    try:
        with stream:
            json.dump(summary, stream, indent=2)
            stream.write("\n")
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def summarize_kms(path):
    # Load the same cadence reader used by the standalone KMS tools.
    from kms_cadence import scanout_cadence
    repairs = RepairGroups(("transfer_us", "commit_to_flip_us"))

    def flips():
        for row in complete_rows(path):
            if "damage_pixels" in row and "repair_pixels" in row:
                repairs.add(row)
            yield row

    summary = scanout_cadence(flips())
    if repairs.groups:
        summary["by_repair"] = repairs.summary()
    return summary


def write_trace_summaries(directory):
    """Summarize each worker's independent frame IDs and each KMS presentation group."""
    written = 0

    errors = []

    def write(name, summarize, *inputs):
        nonlocal written
        try:
            write_summary(directory / name, summarize(*inputs))
        except (OSError, ValueError, KeyError, TypeError, csv.Error) as exc:
            errors.append(f"{name}: {exc}")
            return
        written += 1

    timeline = directory / "thread-timeline.jsonl"
    if timeline.is_file():
        write("thread-summary.json", summarize_thread_timeline, timeline)
    components = directory / "components.csv"
    if components.is_file():
        write("component-summary.json", summarize_components, components)
    for path in sorted(directory.glob("frames.csv*")):
        match = re.fullmatch(r"frames\.csv(\.[1-9][0-9]*)?", path.name)
        if match and path.is_file():
            suffix = match[1] or ""
            write(f"frame-summary{suffix}.json", summarize_frames, path)
            queries = directory / f"gpu-frames.csv{suffix}"
            if queries.is_file():
                write(f"gpu-summary{suffix}.json", summarize_gpu, path, queries)
    for path in sorted(directory.glob("kms-frames.csv*")):
        match = re.fullmatch(r"kms-frames\.csv(\.crtc-[1-9][0-9]*)?", path.name)
        if match and path.is_file():
            write(f"kms-summary{match[1] or ''}.json", summarize_kms, path)
    if errors:
        raise RuntimeError("\n".join(errors))
    return written


def capture_environment(args, out):
    env = os.environ.copy()
    if args.kms_card:
        env["STRATA_PROFILE_KMS"] = str(out / "kms-clients.jsonl")
        env["STRATA_KMS_CARD"] = str(args.kms_card.resolve())
        if args.kms_connector:
            env["STRATA_KMS_CONNECTOR"] = args.kms_connector
    if args.components:
        env["STRATA_PROFILE_COMPONENTS"] = str(out / "components.csv")
    if args.gpu:
        env["STRATA_PROFILE_GPU"] = str(out / "gpu-frames.csv")
    if args.frames or args.gpu:
        env["STRATA_PROFILE_FRAMES"] = str(out / "frames.csv")
        env["STRATA_PROFILE_KMS_FRAMES"] = str(out / "kms-frames.csv")
    libname = "profiler" if args.mode == "cpu" else "tcmalloc"
    if args.mode != "native":
        lib = env.get("STRATA_PROFILER_LIB") or ctypes.util.find_library(libname)
        if not lib:
            raise RuntimeError(f"install lib{libname} or supply STRATA_PROFILER_LIB")
        if args.mode == "cpu":
            lib = thread_preload(out, lib)
            env["CPUPROFILE_PER_THREAD_TIMERS"] = "1"
        env.update(
            LD_PRELOAD=":".join(filter(None, (lib, env.get("LD_PRELOAD")))),
            HEAP_PROFILE_INUSE_INTERVAL="0", HEAP_PROFILE_ALLOCATION_INTERVAL="0",
            HEAP_PROFILE_DEALLOCATION_INTERVAL="0", HEAP_PROFILE_TIME_INTERVAL="0",
            CPUPROFILE_FREQUENCY="100")
    return env


def require_running(shell):
    if shell.poll() is not None:
        raise RuntimeError(f"shell exited during recording ({shell.returncode})")


def accept_control(listener, shell):
    deadline = time.monotonic() + 30
    listener.settimeout(0.20)
    while time.monotonic() < deadline:
        require_running(shell)
        try:
            peer, _ = listener.accept()
            peer.settimeout(30)
            return peer
        except socket.timeout:
            pass
    raise RuntimeError("profiler connection timed out")


def stop_child(child):
    if child.poll() is None:
        child.terminate()
    try:
        child.wait(timeout=5)
    except subprocess.TimeoutExpired:
        child.kill()
        child.wait()


def sample_session(args, out, run, shell, start, channel, writer, threads, timeline):
    ready = None
    snapshots = 0
    workload = None
    try:
        while True:
            require_running(shell)
            sample_ns = time.monotonic_ns()
            now = sample_ns / 1e9
            elapsed = now - start
            try:
                fields = memory(shell.pid)
                ticks = cpu_ticks(shell.pid)
                observed = []
                for tid, name, cpu, waiting, slices, birth in thread_times(shell.pid):
                    threads[tid] = (name.strip(), cpu, waiting, slices)
                    if timeline is not None:
                        observed.append(dict(tid=tid, start_ticks=birth, name=name, cpu_ns=cpu,
                                             runqueue_ns=waiting, timeslices=slices))
                if timeline is not None:
                    snapshot = dict(seconds=elapsed, monotonic_ns=sample_ns, threads=observed)
                    timeline.write(json.dumps(snapshot, separators=(",", ":")) + "\n")
            except (FileNotFoundError, ProcessLookupError):
                require_running(shell)
                raise
            writer.writerow(dict(seconds=round(elapsed, 3), cpu_ticks=ticks, **fields))
            run["samples"] += 1
            if ready is None and "Strata Wayland socket:" in (out / "shell.log").read_text(errors="replace"):
                ready = now
                run["ready_seconds"] = elapsed
                if args.workload:
                    workload = subprocess.Popen([args.workload, *args.workload_arg],
                        env=dict(os.environ, STRATA_RECORDING=str(out)))
            if ready is None and elapsed > 45:
                raise RuntimeError("shell startup timed out")
            if workload and workload.poll() not in (None, 0):
                raise RuntimeError(f"workload failed ({workload.returncode})")
            if ready is not None:
                active = now - ready
                if args.mode == "heap" and active >= (snapshots + 1) * args.seconds / 3:
                    channel.write(f"checkpoint-{snapshots+1}\n".encode())
                    if channel.readline().strip() != b"ok":
                        raise RuntimeError("heap snapshot failed")
                    snapshots += 1
                if active >= args.seconds:
                    break
            time.sleep(0.20)
        if workload and workload.wait(timeout=3):
            raise RuntimeError(f"workload failed ({workload.returncode})")
    finally:
        if workload:
            stop_child(workload)
            run["workload_returncode"] = workload.returncode


def capture(args, out, command, run, threads):
    env = capture_environment(args, out)
    controlled = args.mode != "native" or args.kms_card is not None
    control_path = out / "control.sock"
    shell = channel = None
    with ExitStack() as files:
        log = files.enter_context((out / "shell.log").open("wb"))
        samples = files.enter_context((out / "process.csv").open("w", newline="", buffering=1))
        writer = csv.DictWriter(samples, ("seconds", "cpu_ticks", "Rss", "Pss", "Private_Clean", "Private_Dirty"))
        writer.writeheader()
        timeline = None
        if args.thread_timeline:
            timeline = files.enter_context((out / "thread-timeline.jsonl").open("w", buffering=1))
        if controlled:
            listener = files.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
            listener.bind(str(control_path))
            files.callback(control_path.unlink, missing_ok=True)
            listener.listen(1)
        start = time.monotonic()
        try:
            shell = subprocess.Popen(command, env=env, stdout=log, stderr=log)
            # Closing the control connection asks the shell to flush and shut down.
            with ExitStack() as connection:
                if controlled:
                    peer = connection.enter_context(accept_control(listener, shell))
                    channel = connection.enter_context(peer.makefile("rwb", buffering=0))
                    if channel.readline().strip() != b"ready":
                        raise RuntimeError("profiler failed to start")
                sample_session(args, out, run, shell, start, channel, writer, threads, timeline)
                require_running(shell)
                if channel:
                    channel.write(b"stop\n")
                    if channel.readline().strip() != b"stopped":
                        raise RuntimeError("profiler failed to flush")
                    if shell.wait(timeout=30) != 0:
                        raise RuntimeError(f"shell failed while draining traces ({shell.returncode})")
        finally:
            if shell:
                if channel and shell.poll() is None:
                    try:
                        shell.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        pass
                stop_child(shell)
                run["shell_returncode"] = shell.returncode
        if shell.returncode not in (0, -signal.SIGTERM):
            raise RuntimeError(f"shell failed while stopping ({shell.returncode})")


class RecordingInterrupted(KeyboardInterrupt):
    def __init__(self, signum):
        self.signum = signum


def record(args, out, command):
    if args.mode != "native" or args.kms_card is not None:
        command = [*command, "--profile-directory", str(out), "--profile-mode", args.mode]
    run = dict(status="recording", mode=args.mode, command=command, kernel=os.uname().release,
               clock_ticks=os.sysconf("SC_CLK_TCK"), workload=args.workload, workload_args=args.workload_arg,
               duration=args.seconds, ready_seconds=None, samples=0, shell_returncode=None, workload_returncode=None)
    threads = {}
    start = time.monotonic()
    write_summary(out / "run.json", run)
    def interrupt(signum, frame):
        raise RecordingInterrupted(signum)
    previous = signal.signal(signal.SIGTERM, interrupt)
    try:
        try:
            capture(args, out, command, run, threads)
        except KeyboardInterrupt as exc:
            signum = getattr(exc, "signum", signal.SIGINT)
            run.update(status="interrupted", error=signal.Signals(signum).name)
            raise SystemExit(128 + signum) from None
        except Exception as exc:
            run.update(status="failed", error=str(exc))
            raise
        else:
            run["status"] = "complete"
        finally:
            run["elapsed_seconds"] = time.monotonic() - start
            # All child writers have stopped. Preserve the original capture error
            # even when an independent trace cannot be decoded.
            try:
                with (out / "threads.csv").open("w", newline="") as stream:
                    writer = csv.writer(stream)
                    writer.writerow(["tid", "name", "cpu_ns", "runqueue_ns", "timeslices"])
                    writer.writerows((tid, *info) for tid, info in sorted(threads.items()))
                write_trace_summaries(out)
            except Exception as exc:
                run["summary_error"] = str(exc)
                if run["status"] == "complete":
                    run.update(status="failed", error=str(exc))
                    raise
                print(f"Could not finalize all reports: {exc}", file=sys.stderr)
            finally:
                write_summary(out / "run.json", run)
    finally:
        signal.signal(signal.SIGTERM, previous)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    operation = parser.add_mutually_exclusive_group(required=True)
    operation.add_argument("--mode", choices=("cpu", "heap", "native"))
    operation.add_argument("--summarize", action="store_true", help="regenerate summaries from an existing recording")
    parser.add_argument("--output", type=Path, required=True, help="recording directory (new for a live run)")
    parser.add_argument("--seconds", type=float, help="recording duration in seconds (default 20)")
    parser.add_argument("--thread-timeline", action="store_true",
                        help="record per-thread CPU, runnable wait and scheduler timeslices at each process sample")
    parser.add_argument("--thread-window", type=float, nargs=2, metavar=("START", "END"),
                        help="with --summarize, print thread deltas within these elapsed seconds")
    parser.add_argument("--frames", action="store_true", help="record submitted desktop frame timings")
    parser.add_argument("--kms-card", type=Path, help="test committed DMA-BUF plane layouts on this DRM card")
    parser.add_argument("--kms-connector", help="limit KMS tests to this connector")
    parser.add_argument("--components", action="store_true", help="trace retained shell layout builds and reuse")
    parser.add_argument("--gpu", action="store_true", help="record asynchronous GLES timestamps and CPU frame timings")
    parser.add_argument("--workload", help="optional executable started when the shell is ready")
    parser.add_argument("--workload-arg", action="append", default=[], help="pass one argument to the workload (repeatable)")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if args.summarize:
        if any((command, args.workload, args.workload_arg, args.kms_card, args.kms_connector,
                args.frames, args.gpu, args.components, args.thread_timeline, args.seconds is not None)):
            parser.error("--summarize reads an existing recording and takes no capture options or shell command")
        if args.thread_window is not None:
            start, end = args.thread_window
            if not (math.isfinite(end) and 0 <= start < end):
                parser.error("--thread-window requires finite bounds with 0 <= START < END")
            timeline = args.output / "thread-timeline.jsonl"
            if not timeline.is_file():
                parser.error("record with --thread-timeline to select a thread window")
            print(json.dumps(summarize_thread_timeline(timeline, (start, end)), indent=2))
            return
        if not write_trace_summaries(args.output):
            parser.error("no frame, KMS, component or thread timeline trace found in the recording")
        return
    if args.thread_window is not None:
        parser.error("--thread-window requires --summarize")
    if args.seconds is None:
        args.seconds = 20
    if not command or not math.isfinite(args.seconds) or args.seconds < 1:
        parser.error("supply a shell command and a positive duration of at least one second")
    if args.workload_arg and not args.workload:
        parser.error("--workload-arg requires --workload")
    if args.kms_connector and not args.kms_card:
        parser.error("--kms-connector requires --kms-card")
    out = args.output.resolve()
    out.mkdir(mode=0o700, parents=True)
    record(args, out, command)


if __name__ == "__main__":
    main()
