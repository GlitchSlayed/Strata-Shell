#!/usr/bin/env python3
"""Rank disjoint stack owners in Linux 64-bit gperftools CPU or heap recordings."""
import argparse
import bisect
from collections import Counter
from contextlib import contextmanager
from io import BytesIO
from pathlib import Path
import re
import struct
import subprocess


def stacks(payload, mode):
    if mode == "cpu":
        # gperftools' native little-endian 64-bit CPU format has 5 header words.
        if len(payload) < 40 or struct.unpack_from("<3Q", payload) != (0, 3, 0):
            raise ValueError("expected a little-endian 64-bit gperftools CPU profile")
        offset = 40
        while True:
            if len(payload) - offset < 16:
                raise ValueError("Incomplete gperftools CPU sample header")
            samples, depth = struct.unpack_from("<QQ", payload, offset)
            offset += 16
            if depth > (len(payload) - offset) // 8:
                raise ValueError("Incomplete gperftools CPU sample stack")
            pcs = struct.unpack_from(f"<{depth}Q", payload, offset)
            offset += 8 * depth
            if pcs == (0,):
                return
            yield samples, tuple(pc - int(i != 0) for i, pc in enumerate(pcs))
    else:
        yield from heap_stacks(BytesIO(payload), mode, HeapAddresses())


class HeapAddresses(dict):
    """Share the decoded return address across every stack that uses it."""
    def __missing__(self, token):
        pc = int(token, 16) - 1
        self[token] = pc
        return pc


def heap_stacks(stream, mode, addresses, maps=None):
    if not stream.readline().startswith(b"heap profile:"):
        raise ValueError("Expected gperftools heap checkpoints")
    # Per line: live objects and bytes, followed by cumulative objects and bytes.
    counts_pattern = re.compile(rb"\s*\d+:\s*(\d+)\s*\[\s*\d+:\s*(\d+)\s*\]\s*")
    index = 1 if mode == "live" else 2
    for line in stream:
        counts, marker, trace = line.partition(b" @ ")
        if not marker:
            # The memory maps follow the stack table. Consume the complete stream,
            # including the checksum on a compressed input.
            footer = line + stream.read()
            if maps is not None:
                maps.extend(mappings(footer))
            break
        amounts = counts_pattern.fullmatch(counts)
        if amounts is None:
            raise ValueError("Invalid gperftools heap sample counts")
        weight = int(amounts[index])
        if weight:
            yield weight, tuple(map(addresses.__getitem__, trace.split()))


def changed_stacks(current, previous):
    changes = Counter()
    for weight, stack in current:
        changes[stack] += weight
    for weight, stack in previous:
        changes[stack] -= weight
    if any(value < 0 for value in changes.values()):
        raise ValueError("Expected ordered checkpoints from the same process. A cumulative allocation count decreased.")
    return [(weight, stack) for stack, weight in changes.items() if weight]


def interval_allocations(current, previous):
    """Subtract two cumulative heap checkpoints from the same process, by full stack."""
    addresses = HeapAddresses()
    return changed_stacks(heap_stacks(BytesIO(current), "allocated", addresses),
                          heap_stacks(BytesIO(previous), "allocated", addresses))


@contextmanager
def open_profile(path):
    if path.suffix != ".zst":
        with path.open("rb") as stream:
            yield stream
        return
    with subprocess.Popen(["zstd", "-dcq", "--", path], stdout=subprocess.PIPE) as decoder:
        with decoder.stdout as stream:
            yield stream
        if decoder.wait():
            raise ValueError(f"Could not decompress {path}")


def mappings(payload):
    # Some gperftools versions omit the space after long overlayfs inode numbers.
    pattern = rb"(?m)^([0-9a-f]+)-([0-9a-f]+) (\S+) ([0-9a-f]+) [0-9a-f:]+ \d+ *(.*)$"
    return sorted((int(a, 16), int(b, 16), int(off, 16), path.decode(errors="replace"))
                  for a, b, _, off, path in re.findall(pattern, payload))


def resolve(binary, addresses, maps):
    starts = [m[0] for m in maps]
    relative = {}
    modules = {}
    loads = []
    for line in subprocess.check_output(["readelf", "-lW", binary], text=True).splitlines():
        bits = line.split()
        if bits and bits[0] == "LOAD":
            off, vaddr, _, size = (int(n, 16) for n in bits[1:5])
            loads.append((off, off + size, vaddr - off))
    for pc in addresses:
        index = bisect.bisect_right(starts, pc) - 1
        if index < 0 or pc >= maps[index][1]:
            modules[pc] = "unmapped / JIT code"
            continue
        start, _, off, path = maps[index]
        modules[pc] = Path(path).name or "anonymous / JIT code"
        if Path(path).name != binary.name:
            continue
        file_offset = pc - start + off
        for low, high, displacement in loads:
            if low <= file_offset < high:
                relative[pc] = file_offset + displacement
                break
    pcs = list(relative)
    result = {}
    if pcs:
        lines = subprocess.check_output(["addr2line", "-aifCe", binary],
            input="".join(f"{relative[pc]:x}\n" for pc in pcs), text=True).splitlines()
        iterator = iter(pcs)
        for line in lines:
            if line.startswith("0x"):
                pc = next(iterator)
                result[pc] = []
            elif line and line != "??" and not re.search(r":\d+|:\?$", line):
                result[pc].append(re.sub(r"::h[0-9a-f]{16}$", "", line))
    return modules, result


def samples_through(samples, symbols, text):
    """Include a sample once if any symbolized frame contains the literal text."""
    matching = {pc for pc, frames in symbols.items() if any(text in frame for frame in frames)}
    return ((weight, stack) for weight, stack in samples if not matching.isdisjoint(stack))


def rank_samples(samples, modules, symbols, selected=None, callee_prefix=None):
    ranks = Counter()
    # Inline symbols and their closure groups are properties of an address.
    # The same address can occur in thousands of distinct allocation stacks.
    project_owners = {}
    for pc, frames in symbols.items():
        for name in frames:
            if name.startswith(("strata_shell::", "<strata_shell::")) or " as strata_shell::" in name:
                project_owners[pc] = name
                break
    groups = {}
    for weight, stack in samples:
        if not stack:
            if selected in (None, "unattributed"):
                ranks["[no matching callee]" if callee_prefix else "unattributed"] += weight
            continue
        # Charge each stack once to the nearest project frame, including inline frames.
        project = next(filter(None, map(project_owners.get, stack)), None)
        owner = project or next(iter(symbols.get(stack[0], ())), modules[stack[0]])
        group = groups.get(owner)
        if group is None:
            group = groups[owner] = re.sub(r"(?:::\{closure#\d+\})+", "", owner)
        if selected is None:
            ranks[group] += weight
        elif selected == group:
            frames = [frame for pc in stack for frame in (symbols.get(pc) or (modules[pc],))]
            path = frames[:frames.index(owner) + 1]
            if callee_prefix:
                # Examine only callees of the owner. The first match from the
                # leaf identifies the deepest operation in the selected library.
                key = next((frame for frame in path[:-1]
                            if frame.removeprefix("<").startswith(callee_prefix)), "[no matching callee]")
            else:
                key = " <- ".join(path)
            ranks[key] += weight
    return ranks


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("profile", type=Path)
    parser.add_argument("mode", choices=("cpu", "live", "allocated"))
    parser.add_argument("--since", type=Path, metavar="EARLIER_HEAP",
                        help="rank bytes allocated between two checkpoints of the same process")
    parser.add_argument("--owner", metavar="NAME",
                        help="break down one owner from the ranking by its symbolized leaf-to-owner paths")
    parser.add_argument("--through", metavar="TEXT",
                        help="include stacks with this literal substring in any symbolized binary frame")
    parser.add_argument("--callee-prefix", metavar="PREFIX",
                        help="within --owner, group by the deepest callee whose name begins with PREFIX "
                             "(ignoring an opening Rust type bracket); keep unmatched samples in one row")
    args = parser.parse_args()
    if args.callee_prefix is not None and (not args.owner or not args.callee_prefix):
        parser.error("--callee-prefix requires --owner and a nonempty prefix")
    if args.through == "":
        parser.error("--through requires nonempty frame text")
    if args.since and args.mode != "allocated":
        parser.error("--since requires the cumulative allocated mode")
    maps = []
    try:
        with open_profile(args.profile) as stream:
            if args.mode == "cpu":
                data = stream.read()
                samples = list(stacks(data, "cpu"))
                maps = mappings(data)
            else:
                addresses = HeapAddresses()
                rows = heap_stacks(stream, args.mode, addresses, maps)
                if args.since:
                    with open_profile(args.since) as previous:
                        samples = changed_stacks(rows, heap_stacks(previous, "allocated", addresses))
                else:
                    samples = list(rows)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    modules, symbols = resolve(args.binary, {pc for _, stack in samples for pc in stack}, maps)
    if args.through is not None:
        samples = samples_through(samples, symbols, args.through)
    ranks = rank_samples(samples, modules, symbols, args.owner, args.callee_prefix)
    label = "callee" if args.callee_prefix else "leaf_to_owner" if args.owner else "owner"
    print(f"weight\tpercent\t{label}")
    total = ranks.total()
    for owner, weight in ranks.most_common():
        print(f"{weight}\t{100*weight/total:.2f}\t{owner}")


if __name__ == "__main__":
    main()
