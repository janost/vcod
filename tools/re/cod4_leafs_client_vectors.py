#!/usr/bin/env python3
"""Runs iw3mp.exe 1.7's `CM_BoxLeafnums_r` (0x4f2c60) and the
`BoxOnPlaneSide` it calls (0x562300) in tools/re/x87emu.py at the client's
53-bit precision on generated BSP trees round a box (cod4-collision.md
3.5). A line is the box, the tree and the list it left:

    leafs lo hi P n (nx ny nz dist)* N n (plane c0 c1)* L n
      -> count overflowed leaf*

floats as f32 bits in hex, the rest decimal; every leaf's cluster is -1.
A `cap` line is a chain of `n` nodes on one plane across the box, each
with a leaf on one side and the next node on the other (`front` 1 when the
leaf is child 0), into a list of 0x400:

    cap n front lo hi nx ny nz dist -> count overflowed first last

Planes go through or near the box's corners: axial (type 0..2, sign bits
0), the negated axes, eighths and float unit vectors, every sign-bit
pattern, `dist` on the far or near corner's dot, that dot rounded to a
float, a few ulps off, or anywhere across. A case is kept when it takes a
(sign bits, compare outcome) pair no earlier one took, when vcod's CoD2
leaf list or the server's (cod4-collision.md 3.3) lists other leaves
(`PARTS` of each), then `EXTRA` more. Every case's list is also the one
`client_side`, the model vcod ports, gives. `N=<cases>` (6000).

    python3 -I tools/re/cod4_leafs_client_vectors.py <install>/iw3mp.exe \\
        > crates/cod4/tests/fixtures/clip/leafs-1.7-client.txt
"""
import math
import os
import random
import struct
import sys
from fractions import Fraction

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from x87emu import Emu, f32  # noqa: E402

BOX_LEAFNUMS = 0x4F2C60
BOX_ON_PLANE_SIDE = 0x562300
# The clip map's nodes and leafs (0x4f2c80, 0x4f2cbf).
NODES, LEAFS = 0x14098F4, 0x14098FC
MAX_LEAFS = 0x400
EXTRA, PARTS = 40, 60
TRIES = int(os.environ.get("N", "6000"))


def bits(x):
    return "%08x" % struct.unpack("<I", struct.pack("<f", x))[0]


def ulps(x, k):
    for _ in range(abs(k)):
        x = f32(math.nextafter(x, math.inf if k > 0 else -math.inf))
    return x


def coord(k):
    p = random.random()
    if p < 0.4:
        return float(random.randint(-k, k))
    if p < 0.55:
        return random.randint(-8 * k, 8 * k) / 8
    return f32(random.uniform(-k, k))


def unit(v):
    n = math.sqrt(sum(c * c for c in v))
    return [f32(c / n) for c in v]


def normal():
    """An axis, a negated axis, eighths or a float unit vector."""
    p = random.random()
    if p < 0.3:
        n = [0.0, 0.0, 0.0]
        n[random.randrange(3)] = 1.0 if random.random() < 0.7 else -1.0
        return n
    while True:
        if p < 0.6:
            n = [random.randint(-8, 8) / 8 for _ in range(3)]
        else:
            n = unit([random.gauss(0, 1) for _ in range(3)])
        if any(n):
            return n


def kind(n):
    for k in range(3):
        if n[k] == 1.0:
            return k
    return 3


def signbits(n):
    return sum(1 << k for k in range(3) if n[k] < 0)


def corner(n, lo, hi, near):
    """The box's corner furthest along `n` (`near` the other)."""
    return [(lo[k] if (n[k] < 0) != near else hi[k]) for k in range(3)]


def exact_dot(a, b):
    return sum(Fraction(x) * Fraction(y) for x, y in zip(a, b))


def box():
    p = random.random()
    c = [coord(512) for _ in range(3)]
    if p < 0.4:  # a position test's grown box, each bound stored
        h = random.choice(([15.0, 15.0, 35.0], [4.0] * 3, [0.0] * 3))
        lo = [f32(f32(c[k] - h[k]) - 1) for k in range(3)]
        hi = [f32(f32(c[k] + h[k]) + 1) for k in range(3)]
    else:
        h = [f32(random.uniform(0.01, 40)) for _ in range(3)]
        lo = [f32(c[k] - h[k]) for k in range(3)]
        hi = [f32(c[k] + h[k]) for k in range(3)]
        if random.random() < 0.1:  # no width on an axis
            k = random.randrange(3)
            hi[k] = lo[k]
    return lo, hi


def plane(lo, hi):
    n = normal()
    p = random.random()
    if p < 0.75:
        at = corner(n, lo, hi, random.random() < 0.5)
        if random.random() < 0.15:  # a corner that is neither
            k = random.randrange(3)
            at[k] = lo[k] if at[k] == hi[k] else hi[k]
        d = f32(float(exact_dot(n, at)))
        q = random.random()
        if q < 0.25:
            d = ulps(d, random.choice((-2, -1, 1, 2)))
        elif q < 0.35:
            d = f32(d + random.choice((-1, 1)) * random.choice((0.125, 0.5, 1.0)))
    else:
        mid = [(a + b) / 2 for a, b in zip(lo, hi)]
        d = f32(float(exact_dot(n, mid)) + random.uniform(-60, 60))
    return n, d


class Tree:
    def __init__(self, lo, hi):
        self.lo, self.hi = lo, hi
        self.planes, self.nodes, self.leafs = [], [], 0

    def build(self, depth, root=False):
        if not root and (depth == 0 or random.random() < 0.3):
            self.leafs += 1
            return -self.leafs
        at = len(self.nodes)
        self.nodes.append(None)
        if self.planes and random.random() < 0.2:  # a plane another node has
            p = random.randrange(len(self.planes))
        else:
            self.planes.append(plane(self.lo, self.hi))
            p = len(self.planes) - 1
        c0 = self.build(depth - 1)
        c1 = self.build(depth - 1)
        self.nodes[at] = (p, c0, c1)
        return at


def lay_out(e, planes, nodes, nleafs):
    pl = e.alloc(0x14 * max(1, len(planes)))
    for i, (n, d) in enumerate(planes):
        for k in range(3):
            e.wf32(pl + 0x14 * i + 4 * k, n[k])
        e.wf32(pl + 0x14 * i + 12, d)
        e.wu(pl + 0x14 * i + 16, 1, kind(n))
        e.wu(pl + 0x14 * i + 17, 1, signbits(n))
    nd = e.alloc(8 * len(nodes))
    for i, (p, c0, c1) in enumerate(nodes):
        e.wu(nd + 8 * i, 4, pl + 0x14 * p)
        e.wu(nd + 8 * i + 4, 2, c0)
        e.wu(nd + 8 * i + 6, 2, c1)
    e.wu(NODES, 4, nd)
    lf = e.alloc(0x2C * nleafs)
    for i in range(nleafs):
        e.wu(lf + 0x2C * i + 0x28, 2, 0xFFFF)
    e.wu(LEAFS, 4, lf)


def run(e, lo, hi, planes, nodes, nleafs):
    """The leafList_t 0x4f36c0 sets up (count, maxcount 0x400, overflowed,
    list, bounds, lastLeaf), walked from node 0."""
    lay_out(e, planes, nodes, nleafs)
    out = e.alloc(2 * MAX_LEAFS)
    ll = e.alloc(0x2C)
    e.wu(ll + 4, 4, MAX_LEAFS)
    e.wu(ll + 0xC, 4, out)
    for k in range(3):
        e.wf32(ll + 0x10 + 4 * k, lo[k])
        e.wf32(ll + 0x1C + 4 * k, hi[k])
    e.call(BOX_LEAFNUMS, args=[ll, 0], max_steps=5000000)
    count = e.ru(ll, 4)
    return count, e.ru(ll + 8, 4), [e.ru(out + 2 * i, 2) for i in range(count)]


def walk(side, lo, hi, planes, nodes):
    """vcod's walk (`box_leafnums`) under one `BoxOnPlaneSide`."""
    out = []

    def r(num):
        while num >= 0:
            p, c0, c1 = nodes[num]
            s = side(lo, hi, *planes[p])
            if s == 1:
                num = c0
            elif s == 2:
                num = c1
            else:
                r(c0)
                num = c1
        if len(out) < MAX_LEAFS:
            out.append(-1 - num)

    r(0)
    return out


def dots(n, lo, hi):
    """Both corners' `(x + y) + z` dots in doubles: the far one, the near."""
    return [(n[0] * c[0] + n[1] * c[1]) + n[2] * c[2]
            for c in (corner(n, lo, hi, False), corner(n, lo, hi, True))]


def cod2_side(lo, hi, n, d):
    """vcod's port of CoD2's (0x080aa17e): the axial shortcut, each dot
    rounded to a float, a far corner at `dist` in front."""
    k = kind(n)
    if k < 3:
        return 1 if d <= lo[k] else 2 if hi[k] <= d else 3
    far, near = (f32((n[2] * c[2] + n[1] * c[1]) + n[0] * c[0])
                 for c in (corner(n, lo, hi, False), corner(n, lo, hi, True)))
    return (d <= far) | (2 if near < d else 0)


def client_side(lo, hi, n, d):
    """The model the port takes (cod4-collision.md 3.5): every plane by its
    sign bits, kept dots, a far corner at `dist` in front."""
    far, near = dots(n, lo, hi)
    return (far >= d) | (2 if not near >= d else 0)


def server_side(lo, hi, n, d):
    """cod4_lnxded's (0x8118dee, cod4-collision.md 3.3): kept dots, in
    front only when the far one is over `dist`."""
    far, near = dots(n, lo, hi)
    return (far > d) | (2 if d > near else 0)


def line(lo, hi, planes, nodes, nleafs, got):
    f = lambda xs: " ".join(bits(x) for x in xs)  # noqa: E731
    out = ["leafs", f(lo), f(hi), "P %d" % len(planes)]
    out += ["%s %s" % (f(n), bits(d)) for n, d in planes]
    out += ["N %d" % len(nodes)] + ["%d %d %d" % n for n in nodes]
    out += ["L %d" % nleafs]
    count, over, leafs = got
    return " ".join(out) + " -> %d %d%s" % (count, over, "".join(" %d" % x for x in leafs))


def cap(e, n, front):
    """A chain of `n` nodes on one plane through the box's middle."""
    lo, hi = box()
    while any(hi[k] - lo[k] < 1 for k in range(3)):
        lo, hi = box()
    nrm = normal()
    d = f32(float(exact_dot(nrm, [(a + b) / 2 for a, b in zip(lo, hi)])))
    nodes = []
    for i in range(n):
        nxt = i + 1 if i + 1 < n else -1 - n
        leaf = -1 - i
        nodes.append((0, leaf, nxt) if front else (0, nxt, leaf))
    got = run(e, lo, hi, [(nrm, d)], nodes, n + 1)
    count, over, leafs = got
    assert walk(cod2_side, lo, hi, [(nrm, d)], nodes) == leafs
    f = lambda xs: " ".join(bits(x) for x in xs)  # noqa: E731
    return "cap %d %d %s %s %s %s -> %d %d %d %d" % (
        n, front, f(lo), f(hi), f(nrm), bits(d), count, over, leafs[0], leafs[-1])


def main():
    sys.setrecursionlimit(10000)  # the chains' walks
    e = Emu(sys.argv[1], sym=True)
    random.seed(29)
    print("# iw3mp.exe 1.7's CM_BoxLeafnums_r (0x4f2c60) and its BoxOnPlaneSide")
    print("# (0x562300) run by tools/re/x87emu.py on generated BSP trees")
    print("# (tools/re/cod4_leafs_client_vectors.py); a line is the box, the tree")
    print("# and the list it left (count, overflowed, leaves), floats as f32 bits")
    seen, extra, kept, cod2, server = set(), 0, 0, 0, 0
    kept_cod2 = kept_server = stored = 0
    for _ in range(TRIES):
        lo, hi = box()
        t = Tree(lo, hi)
        t.build(random.choice((1, 1, 2, 3)), True)
        e.reset()
        e.shadow.clear()
        e.labels.clear()
        got = run(e, lo, hi, t.planes, t.nodes, t.leafs)
        # Each visit's two compares (0x562517, 0x56251e), named by the
        # plane the walk took them on: replay the walk on their outcomes.
        rels = iter(zip(*[iter(r for _, r in e.rels)] * 2))
        pairs = set()

        def visit(num):
            while num >= 0:
                p, c0, c1 = t.nodes[num]
                far, near = next(rels)
                n, _ = t.planes[p]
                pairs.add((signbits(n), kind(n) < 3, far, near))
                bit = (far != "<") | (2 if near == "<" else 0)
                if bit == 1:
                    num = c0
                elif bit == 2:
                    num = c1
                else:
                    visit(c0)
                    num = c1

        visit(0)
        assert next(rels, None) is None
        assert walk(client_side, lo, hi, t.planes, t.nodes) == got[2]
        stored += len(e.defs)
        new = pairs - seen
        seen |= pairs
        keep = bool(new)
        if walk(cod2_side, lo, hi, t.planes, t.nodes) != got[2]:
            cod2 += 1
            if kept_cod2 < PARTS:
                kept_cod2 += 1
                keep = True
        if walk(server_side, lo, hi, t.planes, t.nodes) != got[2]:
            server += 1
            if kept_server < PARTS:
                kept_server += 1
                keep = True
        if not keep and extra < EXTRA:
            keep = True
            extra += 1
        if keep:
            kept += 1
            print(line(lo, hi, t.planes, t.nodes, t.leafs, got))
    for n, front in ((MAX_LEAFS + 7, 1), (MAX_LEAFS + 7, 0), (MAX_LEAFS - 1, 1)):
        e.reset()
        print(cap(e, n, front))
    print("# leafs: %d cases, %d kept, %d (sign bits, axial, compares) outcomes,"
          " %d part from vcod's CoD2 list, %d from the server's, %d floats stored"
          % (TRIES, kept, len(seen), cod2, server, stored))


if __name__ == "__main__":
    main()
