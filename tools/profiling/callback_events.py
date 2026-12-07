"""Inspect a Wayland client's queued frame requests and callback deliveries."""
import argparse
import csv
import json
import math
from pathlib import Path
from statistics import median


class CallbackEvents:
    def __init__(self, path):
        self.queued = []
        self.done = []
        self.server_ms = []
        self.depth = []
        last_us = -1
        with path.open() as stream:
            # A killed writer can leave a partial last line.
            rows = csv.DictReader(line for line in stream if line.endswith("\n"))
            if rows.fieldnames != ["frame", "event", "monotonic_us", "server_ms"]:
                raise ValueError(f"{path}: invalid client event header")
            for row in rows:
                seq = int(row["frame"])
                when = int(row["monotonic_us"])
                if when < last_us:
                    raise ValueError(f"{path}: non-monotonic client clock at {seq}")
                last_us = when
                if row["event"] == "queued" and seq == len(self.queued):
                    self.queued.append(when)
                    self.depth.append(len(self.queued) - len(self.done))
                elif row["event"] == "done" and seq == len(self.done) and seq < len(self.queued):
                    self.done.append(when)
                    self.server_ms.append(int(row["server_ms"]))
                else:
                    raise ValueError(f"{path}: unexpected {row['event']} for request {seq}")

    def completed(self, first_exclusive, last):
        if not -1 <= first_exclusive <= last < len(self.done):
            raise ValueError(f"incomplete callback range ({first_exclusive}, {last}]")
        return range(first_exclusive + 1, last + 1)

    def pending(self):
        return range(len(self.done), len(self.queued))


class CallbackStats:
    def __init__(self):
        self.latencies = []
        self.max_pending = 0
        self.same_release = 0
        self.with_rate = 0
        self.over_period = 0

    def add(self, events, sequences, rate_mhz):
        previous_ms = None
        for seq in sequences:
            delay_us = events.done[seq] - events.queued[seq]
            self.latencies.append(delay_us)
            self.max_pending = max(self.max_pending, events.depth[seq])
            if rate_mhz and rate_mhz > 0:
                self.with_rate += 1
                self.over_period += delay_us * rate_mhz > 1_000_000_000
            self.same_release += events.server_ms[seq] == previous_ms
            previous_ms = events.server_ms[seq]

    def result(self):
        us = sorted(self.latencies)
        return dict(measured_callbacks=len(us), peak_pending=self.max_pending,
                    median_queue_to_done_ms=median(us) / 1000 if us else None,
                    p95_queue_to_done_ms=us[math.ceil(.95 * len(us)) - 1] / 1000 if us else None,
                    max_queue_to_done_ms=us[-1] / 1000 if us else None,
                    callbacks_with_known_rate=self.with_rate, callbacks_over_one_period=self.over_period,
                    consecutive_equal_server_timestamps=self.same_release)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    args = parser.parse_args()
    try:
        events = CallbackEvents(args.trace)
        stats = CallbackStats()
        stats.add(events, range(len(events.done)), None)
        print(json.dumps(dict(queued=len(events.queued), pending=list(events.pending()), **stats.result()), indent=2))
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
