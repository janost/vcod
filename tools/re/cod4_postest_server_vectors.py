#!/usr/bin/env python3
"""Runs cod4_lnxded 1.7's position test of a capsule in a triangle (inlined
in the AABB position walk 0x811546a, from 0x81158fd per triangle;
cod4-collision.md 3.1) in tools/re/x87emu.py on generated inputs and writes
one line per case: `pos v0 v1 v2 start radius sphere_z -> startsolid`,
every float as its f32 bits in hex, at the server's 64-bit x87 precision
and again at 53 bits. Cases are kept for each new path through the
compares, then random ones, and every case the two precisions answer
apart (`ALL=1` keeps every case). A quarter of the triangles have two equal
corners, where the server's kept `v2.z - v0.z` and `v1.x - v0.x` leave a
normal the client's stored ones zero (cod4-collision.md 3.1). `DISTINCT=1`
takes only triangles with three distinct corners, a fifth of them thin (a
corner a hair off the line of the other two), and `N` cases (10000).

    python3 -I tools/re/cod4_postest_server_vectors.py <server>/cod4_lnxded \
        > crates/cod4/tests/fixtures/clip/postest-1.7-server.txt
"""
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import cod4_postest_vectors  # noqa: E402
from cod4_postest_vectors import bits, capsule  # noqa: E402
from x87emu import RET_SENTINEL, Emu, f32  # noqa: E402

VERTS = 0x889DE9C  # the clip map's vertex array (0x81156c3, 0x8115959)
LOOP = 0x81158FD  # the per-triangle test's head in 0x811546a's leaf loop
FRAME = 0x2F000000
KEEP_PATHS, EXTRA = 200, 60
TRIES = int(os.environ.get("N", "10000"))
ALL = os.environ.get("ALL") == "1"
DISTINCT = os.environ.get("DISTINCT") == "1"


def triangle():
    """The client's generator's triangles with three distinct corners, or
    one with two equal."""
    while True:
        v = cod4_postest_vectors.triangle()
        if DISTINCT and random.random() < 0.2:
            t = random.uniform(-0.5, 1.5)
            v[2] = [f32(v[0][i] + t * (v[1][i] - v[0][i]) + random.uniform(-1e-3, 1e-3)) for i in range(3)]
        if v[0] != v[1] and v[1] != v[2] and v[0] != v[2]:
            break
    if not DISTINCT and random.random() < 0.25:
        i, j = random.choice([(0, 1), (0, 2), (1, 2)])
        v[j] = list(v[i])
    return v


def run_pos(e):
    """One triangle through the leaf loop: the walk's frame holds the trace
    work (ebp-0x114), the trace (-0x118) and the triangles left (-0x110),
    edi the indices; the loop returns once the count runs out."""
    v = triangle()
    start, radius = capsule()
    sz = 0.0 if random.random() < 0.5 else f32(random.uniform(0.5, 20))
    tw = e.alloc(0x100)
    for i, c in enumerate(start):
        e.wf32(tw + 4 * i, c)
    e.wf32(tw + 0x88, radius)
    e.wf32(tw + 0x8C, sz)
    tr = e.alloc(0x40)
    e.wu(VERTS, 4, e.put_f32s([c for p in v for c in p], "v"))
    ip = e.alloc(8)
    for i in range(3):
        e.wu(ip + 2 * i, 2, i)
    e.wu(FRAME - 0x114, 4, tw)
    e.wu(FRAME - 0x118, 4, tr)
    e.wu(FRAME - 0x110, 4, 1)
    e.wu(FRAME + 4, 4, RET_SENTINEL)
    e.r.update(edi=ip, ebp=FRAME, esp=FRAME - 0x138)
    pc = LOOP
    while pc != RET_SENTINEL:
        e.steps += 1
        if e.steps > 200000:
            raise RuntimeError("runaway at %#x" % pc)
        mn, ops, nxt = e.insn(pc)
        e.pc = pc
        pc = e.step(pc, mn, ops, nxt)
    return v + [start, [radius, sz]], ["%d" % e.ru(tr + 0x29, 1)]


def main():
    e = Emu(sys.argv[1], sym=True, prec=64)
    random.seed(17)
    print("# cod4_lnxded 1.7's triangle position test run by tools/re/x87emu.py at")
    print("# 64 bits on generated inputs (tools/re/cod4_postest_server_vectors.py);")
    print("# a line is the inputs and the startsolid byte, floats as f32 bits, then")
    print("# after a `|` the byte at 53 bits where that differs")
    seen, extra, parted = set(), 0, 0
    for _ in range(TRIES):
        state = random.getstate()
        e.reset()
        e.shadow.clear()
        e.labels.clear()
        ins, outs = run_pos(e)
        key = tuple(e.rels)
        keep = True
        if (key in seen or len(seen) >= KEEP_PATHS) and not ALL:
            keep = extra < EXTRA
            extra += int(keep)
        line = "pos %s -> %s" % (" ".join(bits(x) for group in ins for x in group), " ".join(outs))
        after = random.getstate()
        random.setstate(state)
        e.reset()
        e.shadow.clear()
        e.labels.clear()
        Emu.prec = 53
        again = run_pos(e)
        Emu.prec = 64
        random.setstate(after)
        assert again[0] == ins
        if again[1] != outs:
            line += " | " + " ".join(again[1])
            parted += 1
            keep = True
        if keep:
            seen.add(key)
            print(line)
    print("# pos: %d paths, %d part at 53 bits" % (len(seen), parted))


if __name__ == "__main__":
    main()
