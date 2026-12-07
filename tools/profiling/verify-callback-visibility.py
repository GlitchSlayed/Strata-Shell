#!/usr/bin/env python3
"""Exercise client callback visibility inside a running private Strata test session."""
import argparse
import json
import os
from pathlib import Path
import select
import subprocess
import time


def advance(client):
    client.stdin.write(b"\n")


def received(client, timeout):
    if not select.select([client.stdout], [], [], timeout)[0]:
        return False
    if not client.stdout.readline().startswith(b"paint "):
        raise RuntimeError("The Wayland client disconnected")
    return True


def count(client, seconds):
    deadline = time.monotonic() + seconds
    frames = 0
    while (left := deadline - time.monotonic()) > 0 and received(client, left):
        frames += 1
        advance(client)
    return frames


def replay(args):
    clients = []

    def launch(*flags):
        client = subprocess.Popen([args.client, "--callback-only", *flags],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
        clients.append(client)
        if not received(client, 10):
            raise RuntimeError("The new window did not receive its first frame")
        return client

    def input_events(*events):
        fd = os.open(args.input_fifo, os.O_WRONLY | os.O_NONBLOCK)
        try:
            os.write(fd, bytes(events))
        finally:
            os.close(fd)

    try:
        back = launch()
        front = launch("--front")
        advance(back)
        results = {"covered": count(back, .8)}
        advance(front)
        results["front"] = count(front, .35)
        # Hold Alt across the switcher, activate F8 and leave both previews open.
        input_events(56, 1, 66, 1, 66, 0)
        results["visible_thumbnail"] = count(back, .8)
        input_events(1, 1, 1, 0, 56, 0)
        count(back, .35)  # allow the final visible thumbnail to retire
        results["covered_again"] = count(back, .6)
        front.terminate()
        front.wait(timeout=5)
        results["revealed"] = count(back, .5)
        small = launch("--front", "--floating")
        results["partial"] = count(back, .35)
        advance(small)
        results["partial_front"] = count(small, .35)
        return results
    finally:
        for client in clients:
            if client.poll() is None:
                client.kill()
            client.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", required=True, help="compiled damage-client")
    parser.add_argument("--input-fifo", required=True, type=Path,
                        help="private host Weston's input.pipe with switch-windows bound to <Alt>F8 in Strata")
    options = parser.parse_args()
    results = replay(options)
    print(json.dumps(results, indent=2))
    for stage, frames in results.items():
        if (frames == 0) != (stage in ("covered", "covered_again")):
            raise SystemExit(f"{stage} received {frames} frame callbacks")
