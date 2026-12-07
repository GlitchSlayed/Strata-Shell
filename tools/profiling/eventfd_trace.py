"""Count successful eventfd signals to each descriptor in a timestamped strace interval."""
from collections import Counter
import re

WRITE = re.compile(r'(\d+)\.(\d{1,9}) write\((\d+)<[^>]*eventfd[^>]*>,.*?, 8\)\s+= 8$')


EPOLL = re.compile(r'(\d+)\.(\d{1,9}) epoll_(?:wait|pwait2?)\(.*\)\s+= \d+$')


def within(match, start_ns, end_ns):
    timestamp = int(match[1]) * 1_000_000_000 + int(match[2].ljust(9, '0'))
    return start_ns <= timestamp <= end_ns


def completed_polls(lines, start_ns, end_ns):
    return sum(1 for line in lines if (m := EPOLL.fullmatch(line.rstrip())) and within(m, start_ns, end_ns))


def eventfd_writes(lines, start_ns, end_ns):
    counts = Counter()
    for line in lines:
        match = WRITE.fullmatch(line.rstrip())
        if match and within(match, start_ns, end_ns):
            counts[match[3]] += 1
    return counts
