#!/usr/bin/env python3
"""Runs iw3mp.exe 1.7's CG_PlayerTurretPositionAndBlend (0x444c70) in
x87emu on the `leaf`, `inc` and `case` lines of a vectors file, and the
body yaw's round trip (0x561b00, then 0x561b50) on its `turn` lines, and
rewrites its `out` lines (cod4-gsc.md 9.2.3, 9.2.3.1).

The function runs as is at the client's 53 bits, with its AnglesToAxis,
vectoyaw, AngleDelta, Vec3Lerp, delta walk (0x5835c0), leaf blend
(0x581720), turn, root yaw and the round trip. Hooked: the tag's world
matrix (0x434070, the case's tag), each row's leaf delta at time 0
(0x584020, 0x587a20, the leaf lines), XAnimClearTreeGoalWeights (0x584540)
and XAnimSetGoalWeight (0x584fd0, recorded, under its 0.001 floor), the
info lookup (0x583a20, which builds the info tree off the recorded weights
in anim order), 0x561b00 (records the yaw, then runs), the trace (0x45a230,
recorded, no hit) and the CRT's atan2, sqrt, ftol and floorf.

    tools/re/cod4_gunner_place_client.py <iw3mp.exe> <vectors file>
"""
import math
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from x87emu import Emu  # noqa: E402

INFO = 0xCC1BD18  # the XAnimInfo array, 0x38 a record
LEGS = 0x35
ROW0, LEAF0 = 0x100, 0x200
GUNNER, GUN = 1, 100


def fb(h):
    return struct.unpack("<f", struct.pack("<I", int(h, 16)))[0]


def bf(x):
    return "%08x" % struct.unpack("<I", struct.pack("<f", x))[0]


def f32(x):
    return struct.unpack("<f", struct.pack("<f", x))[0]


def leaf_anim(r, c):
    return LEAF0 + 0x10 * r + c


def run(exe, inc, leaves, case):
    e = Emu(exe)
    nrows = 1 + max(r for r, _ in leaves)
    ncols = [1 + max(c for r2, c in leaves if r2 == r) for r in range(nrows)]
    xa = e.alloc(0x4000)
    e.wu(0x839220, 4, xa)

    def node(idx, n, first):
        e.wu(xa + 8 * idx + 0xC, 2, n)
        e.wu(xa + 8 * idx + 0x12, 2, first)

    node(LEGS, nrows, ROW0)
    for r in range(nrows):
        node(ROW0 + r, ncols[r], leaf_anim(r, 0))
    # the gunner's clientinfo: valid, legs anim, its anim flags (turret), tree
    ci = 0x839270 + 0x4CC * GUNNER
    flags = e.alloc(0x60)
    e.wu(flags + 0x50, 1, 4)
    e.wu(ci, 4, 1)
    e.wu(ci + 0x38C, 4, LEGS)
    e.wu(ci + 0x390, 4, flags)
    e.wu(ci + 0x4A8, 4, e.alloc(16))
    cent = 0x84F2D8 + 0x1DC * GUNNER
    gun = 0x84F2D8 + 0x1DC * GUN
    e.wu(cent + 0xCC, 4, GUNNER)
    e.wu(cent + 0x140, 4, GUN)
    e.wu(cent + 0x158, 4, GUNNER)
    for i, v in enumerate(case["player"]):
        e.wf32(cent + 0x1C + 4 * i, v)
    e.wu(gun + 0xCC, 4, GUN)
    e.wu(gun + 0x1C0, 1, 1)
    e.wu(gun + 0x190, 4, 5)
    for i, v in enumerate(case["gun"] + case["angles"]):
        e.wf32(gun + 0x1C + 4 * i, v)
    wd = e.alloc(0x800)
    e.wf32(wd + 0x7D4, inc)
    e.wu(0x736DB8 + 4 * 5, 4, wd)
    # DObj handles and the gunner's DObj, whose tree has a root info
    e.wu(0x14A9F30 + 2 * GUNNER, 2, 1)
    e.wu(0x14A9F30 + 2 * GUN, 2, 2)
    tree = e.alloc(16)
    e.wu(tree + 4, 2, 1)
    e.wu(0x1477F30 + 0x64 * 1, 4, tree)
    e.wu(0x79445C, 4, 1)

    weights = {}
    rec = {}
    parts = {}

    def arg(k):
        return e.ru(e.r["esp"] + 4 * k, 4)

    def argf(k):
        return e.rf32(e.r["esp"] + 4 * k)

    def tag(e_):
        out = arg(3)
        for i, v in enumerate(case["tag"]):
            e.wf32(out + 4 * i, v)
        for i in range(9):
            e.wf32(e.r["edi"] + 4 * i, 0.0)
        e.wf32(e.r["edi"], case["axis"][0])
        e.wf32(e.r["edi"] + 4, case["axis"][1])
        e.r["eax"] = 1

    def leaf_of(anim):
        r, c = divmod(anim - LEAF0, 0x10)
        return leaves[(r, c)]

    def row_delta(e_):
        t, rot = leaf_of(e.r["eax"])
        for i, v in enumerate(t):
            e.wf32(e.r["edi"] + 4 * i, v)
        e.wf32(arg(1), 0.0)
        e.wf32(arg(1) + 4, 1.0)

    def set_weight(e_):
        w = argf(2)
        if w < f32(0.001):
            w = 0.0
        weights[e.r["eax"]] = w
        e.r["eax"] = 0

    def info(e_):
        # the legs' info (1), its weighted rows and their leaves, anim order
        nxt = [2]

        def new():
            i = nxt[0]
            nxt[0] += 1
            for k in range(0, 0x38, 4):
                e.wu(INFO + 0x38 * i + k, 4, 0)
            return INFO + 0x38 * i, i

        def link(parent, kids):
            prev = None
            for a, i in kids:
                if prev is None:
                    e.wu(parent + 0xC, 2, i)
                else:
                    e.wu(prev + 0xA, 2, i)
                prev = a

        rows = []
        for r in range(nrows):
            if ROW0 + r not in weights:
                continue
            a, i = new()
            e.wf32(a + 0x28, weights[ROW0 + r])
            kids = []
            for c in range(ncols[r]):
                anim = leaf_anim(r, c)
                if anim not in weights:
                    continue
                la, li = new()
                e.wu(la + 0x12, 2, 1)
                p = e.alloc(0x60)
                e.wu(p + 0x11, 1, 1)
                parts[p] = (r, c)
                e.wu(la + 0x14, 4, p)
                e.wf32(la + 0x18, 0.0)
                e.wf32(la + 0x28, weights[anim])
                kids.append((la, li))
            link(a, kids)
            rows.append((a, i))
        link(INFO + 0x38, rows)
        e.r["eax"] = 1

    def leaf_delta(e_):
        t, rot = leaves[parts[e.r["eax"]]]
        e.wf32(e.r["edx"], rot[0])
        e.wf32(e.r["edx"] + 4, rot[1])
        for i, v in enumerate(t):
            e.wf32(arg(2) + 4 * i, v)

    def yaw(e_):
        rec["yaw"] = argf(1)
        e.call(0x561B00, args=[rec["yaw"]], hooks=crt, max_steps=10**6)
        e.pop()

    def trace(e_):
        rec["start"] = [e.rf32(arg(2) + 4 * i) for i in range(3)]
        rec["end"] = [e.rf32(arg(5) + 4 * i) for i in range(3)]
        rec["mask"] = arg(7)
        e.wf32(arg(1), 1.0)

    def ftol(e_):
        e.r["eax"] = int(e.st.pop(0)) & 0xFFFFFFFF
        e.r["edx"] = 0

    def floorf(e_):
        e.st.insert(0, float(math.floor(argf(1))))

    def fail(e_):
        raise RuntimeError("an error print at %#x" % e.pc)

    hooks = dict(crt)
    hooks.update({
        0x434070: tag, 0x584020: row_delta, 0x584540: lambda e_: None,
        0x584FD0: set_weight, 0x583A20: info, 0x587A20: leaf_delta,
        0x561B00: yaw, 0x45A230: trace,
        0x68B360: ftol, 0x401020: floorf,
        0x4FCD30: fail, 0x4FD330: fail,
    })
    e.call(0x444C70, args=[cent], regs={"ecx": 0}, hooks=hooks, max_steps=400000)
    origin = [e.rf32(cent + 0x1C + 4 * i) for i in range(3)]
    angles = [e.rf32(cent + 0x28 + 4 * i) for i in range(3)]
    assert rec["mask"] == 0x2810011 and rec["end"] == origin, rec
    groups = []
    for r in range(nrows):
        if ROW0 + r in weights:
            cols = ["%d:%s" % (c, bf(weights[leaf_anim(r, c)]))
                    for c in range(ncols[r]) if leaf_anim(r, c) in weights]
            groups.append("%d:%s/%s" % (r, bf(weights[ROW0 + r]), ",".join(cols)))
    return "origin %s yaw %s angles %s trace %s weights %s" % (
        " ".join(map(bf, origin)), bf(rec["yaw"]), " ".join(map(bf, angles)),
        bf(rec["start"][2]), ";".join(groups))


def atan2(e):
    x = e.st.pop(0)
    y = e.st.pop(0)
    e.st.insert(0, math.atan2(y, x))


def sqrt(e):
    e.st[0] = math.sqrt(e.st[0])


crt = {0x68B86A: atan2, 0x68AEC0: sqrt}


def turn(exe, yaw):
    """0x561b00's axis of `yaw` (edx), then 0x561b50's angles of it (ecx in,
    eax out), as 0x445286..0x44529a calls them."""
    e = Emu(exe)
    axis, angles = e.alloc(0x24), e.alloc(12)
    e.call(0x561B00, args=[yaw], regs={"edx": axis}, hooks=crt)
    e.call(0x561B50, regs={"eax": angles, "ecx": axis}, hooks=crt)
    return "angles " + " ".join(bf(e.rf32(angles + 4 * i)) for i in range(3))


def main(exe, path):
    lines = [l for l in open(path).read().splitlines() if not l.startswith("out ")]
    inc, leaves, outs = None, {}, []
    for l in lines:
        p = l.split()
        if not p or p[0].startswith("#"):
            continue
        if p[0] == "inc":
            inc = fb(p[1])
        elif p[0] == "leaf":
            leaves[(int(p[1]), int(p[2]))] = ([fb(x) for x in p[3:6]], [fb(x) for x in p[6:8]])
        elif p[0] == "case":
            c = {"name": p[1]}
            for key, at, n in (("tag", 2, 3), ("axis", 6, 2), ("gun", 9, 3), ("angles", 13, 3), ("player", 17, 3)):
                assert p[at] == key, l
                c[key] = [fb(x) for x in p[at + 1:at + 1 + n]]
            outs.append("out %s %s" % (c["name"], run(exe, inc, leaves, c)))
        elif p[0] == "turn":
            outs.append("out %s %s" % (p[1], turn(exe, fb(p[2]))))
    open(path, "w").write("\n".join(lines + outs) + "\n")
    print("\n".join(outs))


if __name__ == "__main__":
    main(*sys.argv[1:])
