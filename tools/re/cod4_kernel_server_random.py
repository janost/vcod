#!/usr/bin/env python3
"""Runs cod4_lnxded 1.7's trace kernels (cod4-collision.md 3, 3.2) in
tools/re/x87emu.py on random inputs at the server's 64-bit precision and
again at 53 bits, and writes in tools/re/cod4_kernel_vectors.py's line
format every case the two precisions answer apart, then a count per kernel:

- `edge` 0x81150ae, half the edges and sweeps axial (one or two zero
  components)
- `bsph` 0x811626a and `border` the walk's border arm, on
  cod4_kernel_vectors.py's inputs
- `point` the point sweep and `tcap` the capsule sweep (its face, edge and
  corner tests) against one triangle, through the AABB trace walk
  0x811673a on one leaf whose partition holds that triangle; `tcorner` is
  `tcap` aimed past a corner every time

`point` also keeps the first 100 hits whose `v0.x - start.x` is no float
(the depth takes it off the stack, the edge coordinates its store).

    python3 -I tools/re/cod4_kernel_server_random.py <server>/cod4_lnxded \\
        > crates/cod4/tests/fixtures/clip/kernels-1.7-server-random.txt

`N=<cases>` (20000) and kernel names as further arguments pick a subset.
A `tcap` line is `tcap v0 v1 v2 start sweep sweep_len sweep_len2 radius
sphere_z fraction ; walkable_bits walkable`.
"""
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import cod4_kernel_server_vectors as srv  # noqa: E402  (swaps in the server's calls)
import cod4_kernel_vectors as k  # noqa: E402
from x87emu import Emu, f32  # noqa: E402

# The clip map's vertices and triangle indices (0x81169c0, 0x8116ca2) and
# its edges' walkable bits (0x8116f92).
VERTS, INDICES, WALKABLE = 0x889DE9C, 0x889DEA4, 0x889DEA8
SEEDS = {"edge": 7, "bsph": 7, "border": 7, "point": 7, "tcap": 7, "tcorner": 13}


def axial(v):
    p, keep = random.random(), random.randrange(3)
    out = list(v)
    for i in range(3):
        if (p < 0.35 and i != keep) or (0.35 <= p < 0.55 and i == keep):
            out[i] = 0.0
    return out if any(out) else v


def run_edge(e):
    r = k.radius()
    frm = k.vec(40)
    along = axial(k.vec(40))
    to = k.sub(frm, along)
    along = k.sub(frm, to)
    sw = axial(k.a_sweep())
    target = k.near_line(frm, to, r + 0.125)
    sphere = k.sub(target, k.scale(sw, k.at_t()))
    frac, walk = k.fraction(), random.randint(0, 1)
    tw = k.trace_work(e, [0.0] * 3, sw, 0.0, 0.0, r, 0.0)
    tr = k.trace_t(e, frac, walk)
    ps, pf, pa = e.put_f32s(sphere, "sph"), e.put_f32s(frm, "from"), e.put_f32s(along, "along")
    code = k.CALLS["edge"](e, tw, ps, pf, pa, tr)
    return [sphere, frm, along, sw, [r, frac]], [walk], k.left(e, tr, "%d" % code)


def walk_tri(e, tw, tr, v, bits):
    """One triangle through the walk: a leaf node (origin 0, half 1e6)
    naming partition 0, which holds triangle 0 and no border, its edges'
    walkable bits `bits`."""
    node = e.alloc(0x20)
    for i in range(3):
        e.wf32(node + 0xC + 4 * i, 1e6)
    part = e.alloc(0xC)
    e.wu(part, 1, 1)  # one triangle, the first; no border
    e.wu(part + 1, 1, 0)
    e.wu(part + 4, 4, 0)
    e.wu(srv.PARTITIONS, 4, part)
    e.wu(VERTS, 4, e.put_f32s([c for p in v for c in p], "v"))
    ip = e.alloc(8)
    for i in range(3):
        e.wu(ip + 2 * i, 2, i)
    e.wu(INDICES, 4, ip)
    wb = e.alloc(4)
    e.wu(wb, 4, bits)
    e.wu(WALKABLE, 4, wb)
    e.wu(tw + 0x85, 1, 1)
    e.wu(tw + 0xA0, 4, 1)
    e.wu(tw + 0xA4, 4, e.alloc(4))
    e.call(0x811673A, regs={"eax": tw, "edx": node, "ecx": tr}, hooks=srv.HOOKS)


def triangle():
    v = [k.vec(30) for _ in range(3)]
    p = random.random()
    if p < 0.25:  # a wall: v1 over v0
        v[1][0], v[1][1] = v[0][0], v[0][1]
    elif p < 0.45:  # flat
        v[1][2] = v[2][2] = v[0][2]
    elif p < 0.6:  # whole numbers
        v = [[float(round(c)) for c in q] for q in v]
    return v


def run_point(e):
    v = triangle()
    a, b = random.uniform(-0.3, 1.1), random.uniform(-0.3, 1.1)
    if random.random() < 0.7 and a + b > 1:
        a, b = 1 - a, 1 - b
    target = [f32(v[0][i] + a * (v[1][i] - v[0][i]) + b * (v[2][i] - v[0][i])) for i in range(3)]
    start, sw = k.toward(target, k.at_t())
    frac, walk = k.fraction(), random.randint(0, 1)
    tw = k.trace_work(e, start, sw, 0.0, 0.0, 0.0, 0.0)
    e.wu(tw + 0x84, 1, 1)  # a point (0x811698e)
    tr = k.trace_t(e, frac, walk)
    walk_tri(e, tw, tr, v, 0)
    return v + [start, sw, [frac]], [walk], k.left(e, tr)


def run_tcap(e, corner=False):
    v = triangle()
    r = k.radius()
    sz = 0.0 if random.random() < 0.1 else f32(random.uniform(0.5, 30))
    c = [(v[0][i] + v[1][i] + v[2][i]) / 3 for i in range(3)]
    n = k.unit(k.cross(k.sub(v[0], v[2]), k.sub(v[0], v[1])))
    p = random.random()
    if corner or p < 0.3:  # past a corner
        j = random.randrange(3)
        out = k.unit(k.sub(v[j], c))
        target = [v[j][i] + out[i] * random.uniform(0, r + 1) for i in range(3)]
    elif p < 0.65:  # past an edge
        j = random.randrange(3)
        target = k.near_line(v[j], v[(j + 1) % 3], r + 0.125)
    else:  # over the face
        a, b = random.uniform(0, 1), random.uniform(0, 1)
        if a + b > 1:
            a, b = 1 - a, 1 - b
        target = [v[0][i] + a * (v[1][i] - v[0][i]) + b * (v[2][i] - v[0][i]) for i in range(3)]
    d = random.uniform(-1, r + 2)
    target = [f32(target[i] + n[i] * d) for i in range(3)]
    # Either end sphere at the target.
    target[2] = f32(target[2] + (sz if random.random() < 0.5 else -sz))
    sw = k.a_sweep()
    if random.random() < 0.6:  # mostly into the face
        dn = sum(sw[i] * n[i] for i in range(3))
        if dn > 0:
            sw = [f32(sw[i] - 2 * dn * n[i]) for i in range(3)]
    start, sw = k.toward(target, k.at_t(), sw)
    slen, slen2 = k.lens(sw)
    frac, walk, bits = k.fraction(), random.randint(0, 1), random.randint(0, 7)
    tw = k.trace_work(e, start, sw, slen, slen2, r, sz)
    e.wu(tw + 0x84, 1, 0)  # a capsule
    tr = k.trace_t(e, frac, walk)
    walk_tri(e, tw, tr, v, bits)
    return v + [start, sw, [slen, slen2, r, sz, frac]], [bits, walk], k.left(e, tr)


KERNELS = {
    "edge": run_edge,
    "bsph": k.run_bsph,
    "border": k.run_border,
    "point": run_point,
    "tcap": run_tcap,
    "tcorner": lambda e: run_tcap(e, True),
}


def x_rounds(floats):
    """Whether a point case's `v0.x - start.x` is no float."""
    d = floats[0][0] - floats[3][0]
    return f32(d) != d


def run_kernel(e, name, n):
    random.seed(SEEDS[name])
    run = KERNELS[name]
    label = "tcap" if name == "tcorner" else name
    parted = kept = 0
    for _ in range(n):
        state = random.getstate()
        e.reset()
        floats, ints, outs = run(e)
        before = e.before
        line = "%s %s -> %s" % (label, " ".join(
            [k.bits(x) for g in floats for x in g] + ["%d" % i for i in ints]), " ".join(outs))
        after = random.getstate()
        random.setstate(state)
        e.reset()
        Emu.prec = 53
        again = run(e)
        Emu.prec = 64
        random.setstate(after)
        assert again[:2] == (floats, ints)
        if again[2] != outs:
            print(line + " | " + " ".join(again[2]))
            parted += 1
        elif name == "point" and kept < 100 and outs[1:] != before and x_rounds(floats):
            print(line)
            kept += 1
    print("# %s: %d cases, %d part at 53 bits" % (name, n, parted))


def main():
    e = Emu(sys.argv[1], sym=False, prec=64)
    n = int(os.environ.get("N", "20000"))
    names = sys.argv[2:] or list(KERNELS)
    print("# cod4_lnxded 1.7's trace kernels run by tools/re/x87emu.py at 64 bits")
    print("# on random inputs (tools/re/cod4_kernel_server_random.py): each case")
    print("# the 53-bit run answers apart, after a `|`; floats as f32 bits")
    for name in names:
        run_kernel(e, name, n)


if __name__ == "__main__":
    main()
