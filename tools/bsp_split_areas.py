#!/usr/bin/env python3
"""Copy an IBSP59 map with every open leaf under one node's front child
moved to area 1, so a door over that node's plane stands on an area
portal (cod11-movers.md 26.11). Clusters, and so the PVS, stay as they
were; solid leafs keep area -1. The bytes
`vcod_common::testing::bsp_splitting_areas` builds. Run it after
`bsp_append_entities.py`.

    tools/bsp_split_areas.py in.bsp out.bsp node
"""
import struct
import sys

src, dst, node = sys.argv[1], sys.argv[2], int(sys.argv[3])
b = bytearray(open(src, "rb").read())
assert b[:4] == b"IBSP", "not an IBSP map"
lump = lambda i: struct.unpack_from("<II", b, 8 + i * 8)
nlen, noff = lump(20)
llen, loff = lump(21)
stack = [struct.unpack_from("<i", b, noff + node * 36 + 4)[0]]
while stack:
    c = stack.pop()
    if c >= 0:
        stack += struct.unpack_from("<2i", b, noff + c * 36 + 4)
        continue
    at = loff + (-1 - c) * 36 + 4
    if struct.unpack_from("<i", b, at)[0] >= 0:
        struct.pack_into("<i", b, at, 1)
open(dst, "wb").write(b)
