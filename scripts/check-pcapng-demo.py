#!/usr/bin/env python3
"""Independently check capture_packets output; requires Scapy in the caller's env."""
import sys
from scapy.utils import RawPcapNgReader

with RawPcapNgReader(sys.argv[1]) as reader:
    rows = list(reader)
assert len(rows) == 2
for (data, meta), name, timestamp, direction in zip(
    rows,
    [b"demo.sw1.p1", b"demo.sw1.p2"],
    [1_000_000_001, 1_000_002_003],
    [1, 2],
):
    assert len(data) == meta.wirelen == 60
    assert meta.linktype == 1
    assert meta.ifname == name
    assert meta.tsresol == 1_000_000_000
    assert (meta.tshigh << 32) + meta.tslow == timestamp
    assert meta.direction == direction
    assert any(b"synthetic" in comment for comment in meta.comments)
assert rows[0][0] == rows[1][0]
print("PCAPNG independent-reader checks passed")
