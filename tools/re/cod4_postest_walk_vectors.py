#!/usr/bin/env python3
"""Runs cod4_lnxded 1.7's position test, `CM_Trace` (0x811ce5c) on model 0
with the start at the end, in tools/re/x87emu.py at the server's 64-bit
precision and again at 53 bits, on generated clip maps round the box
(cod4-collision.md 3.3): the grown box, `CM_BoxLeafnums` (0x8118dee), each
leaf's bounds, its brush tree and brushes (0x811a8ee), its AABB roots
(0x81161d2) and their walk with its triangles (0x811546a). A line is the
case and the trace it left:

    walk start mins maxs mask
      P n (nx ny nz dist)*  N n (plane c0 c1)*
      L n (first_aabb aabb_count brush_contents terrain_contents mins maxs node)*
      BN n (axis count contents dist range c0 c1 first)*  BL n (brush)*
      BR n (mins maxs contents sides plane*)*  M n (surface contents)*
      A n (origin half material children first)*  PT n (tris first)*
      V n (xyz)*  T n (i0 i1 i2)*
      -> fraction startsolid allsolid contents surface material walkable

floats as f32 bits in hex, the rest decimal, a material -1 for none; after
a `|` the 53-bit run's trace where it differs. A case is kept when it
takes a compare (address and outcome, `==` among them) no earlier case
took, then `SEAMS` whose grown box rounds otherwise when its sum is
rounded first and a node's plane lies on that bound, `EXTRA` more, and
every case the two precisions answer apart.
`N=<cases>` (6000).

    python3 -I tools/re/cod4_postest_walk_vectors.py <server>/cod4_lnxded \\
        > crates/cod4/tests/fixtures/clip/postest-walk-1.7-server.txt
"""
import math
import os
import random
import struct
import sys
from fractions import Fraction

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from x87emu import Emu, f32  # noqa: E402

CM_TRACE = 0x811CE5C
TLS = 0x8140E7C  # the thread's trace counter and stamp slots (0x811d16d)
SQRTF_PLT = 0x804A2CC
# The clip map's arrays (0x8118e12, 0x8118eb1, 0x811d90d, 0x811a9a7,
# 0x81161fe, 0x8116212, 0x811568f, 0x8115695, 0x8115959) and its models
# (0x811ce78, 0x811ce87).
NODES, LEAFS, BNODES, BRUSHES = 0x889DE74, 0x889DE7C, 0x889DE84, 0x889DED0
AABBS, MATERIALS, PARTITIONS = 0x889DEC0, 0x889DE5C, 0x889DEB8
INDICES, VERTS, NMODELS, MODELS = 0x889DEA4, 0x889DE9C, 0x889DEC4, 0x889DEC8
MASKS = (0x2810011, 0x1)
EXTRA, SEAMS = 30, 30
TRIES = int(os.environ.get("N", "6000"))


def bits(x):
    return "%08x" % struct.unpack("<I", struct.pack("<f", x))[0]


def ulps(x, k):
    for _ in range(abs(k)):
        x = f32(math.nextafter(x, math.inf if k > 0 else -math.inf))
    return x


def near(x):
    """`x` itself, a step off it or a few ulps off it."""
    p = random.random()
    if p < 0.4:
        return x
    if p < 0.65:
        return f32(x + random.choice((-1, 1)) * random.choice((0.125, 0.5, 1.0)))
    if p < 0.85:
        return ulps(x, random.choice((-2, -1, 1, 2)))
    return f32(x + random.uniform(-3, 3))


def coord(k):
    p = random.random()
    if p < 0.4:
        return float(random.randint(-k, k))
    if p < 0.55:
        return random.randint(-4 * k, 4 * k) / 4
    return f32(random.uniform(-k, k))


def unit(v):
    n = math.sqrt(sum(c * c for c in v))
    return [f32(c / n) for c in v]


def normal():
    """An axial normal, one with eighths, or a float unit vector."""
    p = random.random()
    if p < 0.3:
        n = [0.0, 0.0, 0.0]
        n[random.randrange(3)] = random.choice((1.0, -1.0))
        return n
    while True:
        if p < 0.6:
            n = [random.randint(-8, 8) / 8 for _ in range(3)]
        else:
            n = unit([random.gauss(0, 1) for _ in range(3)])
        if any(n):
            return n


def exact_dot(a, b):
    return sum(Fraction(x) * Fraction(y) for x, y in zip(a, b))


class Box:
    """The box as CM_Trace sets it up (`Sweep::new`): its centre, half
    extents, capsule, swept and grown bounds, in f32."""

    def __init__(self, start, mins, maxs):
        off = [(a + b) / 2 for a, b in zip(mins, maxs)]
        self.s = [f32(start[k] + off[k]) for k in range(3)]
        self.h = [f32(maxs[k] - off[k]) for k in range(3)]
        h = self.h
        self.r = h[2] if h[2] < h[0] else h[0]
        self.sz = f32(h[2] - self.r)
        ext = [self.r, self.r, f32(self.sz + self.r)]
        self.lo = [f32(self.s[k] - ext[k]) for k in range(3)]
        self.hi = [f32(self.s[k] + ext[k]) for k in range(3)]
        self.glo = [f32(self.s[k] - h[k] - 1) for k in range(3)]
        self.ghi = [f32(self.s[k] + h[k] + 1) for k in range(3)]

    def bound(self, k):
        return random.choice((self.lo[k], self.hi[k], self.glo[k], self.ghi[k],
                              f32(self.s[k] - self.h[k]), f32(self.s[k] + self.h[k])))


class Map:
    def __init__(self, box, mask):
        self.box, self.mask = box, mask
        self.planes, self.nodes, self.leafs = [], [], []
        self.bnodes = [(0, 0, 0, 0.0, 0.0, 0, 0, 0)]  # retail's placeholder node 0
        self.blist, self.brushes = [], []
        self.materials = [(random.randrange(1 << 20), c) for c in (1, 0x10000, 0x4, 0x2000000)]
        self.aabbs, self.parts, self.verts, self.tris = [], [], [], []

    def plane(self, n, dist):
        self.planes.append((n, dist))
        return len(self.planes) - 1

    def node_plane(self):
        b, n = self.box, normal()
        corner = [random.choice((b.glo[k], b.ghi[k])) for k in range(3)]
        p = random.random()
        if p < 0.6:
            d = near(f32(float(exact_dot(n, corner))))
        else:
            d = f32(float(exact_dot(n, b.s)) + random.uniform(-20, 20))
        return self.plane(n, d)

    def side_plane(self, brush_lo, brush_hi):
        b, n = self.box, normal()
        lift = f32(abs(f32(n[2] * b.sz)))
        d = float(exact_dot(n, b.s)) - b.r - lift
        p = random.random()
        if p < 0.35:
            d = f32(d)
        elif p < 0.6:
            d = ulps(f32(d), random.choice((-2, -1, 1, 2)))
        else:
            d = f32(d + random.uniform(-4, 4))
        return self.plane(n, d)

    def brush(self):
        b = self.box
        lo, hi = [], []
        for k in range(3):
            p = random.random()
            a, c = b.lo[k], b.hi[k]
            if p < 0.15:  # maxs on the box's low bound
                x = near(a)
                lo.append(f32(x - random.uniform(1, 30)))
                hi.append(x)
            elif p < 0.3:  # mins on its high bound
                x = near(c)
                lo.append(x)
                hi.append(f32(x + random.uniform(1, 30)))
            else:
                lo.append(f32(random.uniform(a - 30, c)))
                hi.append(f32(random.uniform(max(lo[-1], a), c + 30)))
        contents = 1 if random.random() < 0.85 else random.choice((0x4, 0x10000))
        sides = [self.side_plane(lo, hi) for _ in range(random.choice((0, 1, 1, 2, 3)))]
        self.brushes.append((lo, hi, contents, sides))
        return len(self.brushes) - 1

    def brush_leaf(self, brushes):
        first = len(self.blist)
        self.blist += brushes
        contents = 0
        for i in brushes:
            contents |= self.brushes[i][2]
        self.bnodes.append((0, len(brushes), contents, 0.0, 0.0, 0, 0, first))
        return contents

    def brush_tree(self, brushes):
        """A leaf node, or a split near the box's bounds whose children are
        leaves, with the straddlers' leaf after it when there are any."""
        if len(brushes) < 2 or random.random() < 0.4:
            at = len(self.bnodes)
            return at, self.brush_leaf(brushes)
        b = self.box
        k = random.randrange(3)
        dist = near(random.choice((b.lo[k], b.hi[k])))
        above = [i for i in brushes if self.brushes[i][0][k] > dist]
        below = [i for i in brushes if self.brushes[i][1][k] < dist]
        cross = [i for i in brushes if i not in above and i not in below]
        at = len(self.bnodes)
        self.bnodes.append(None)
        contents = 0
        if cross:
            contents |= self.brush_leaf(cross)
        c0 = len(self.bnodes) - at
        contents |= self.brush_leaf(above)
        c1 = len(self.bnodes) - at
        contents |= self.brush_leaf(below)
        clearance = f32(random.uniform(0, 4))
        self.bnodes[at] = (k, -1 if cross else 0, contents, dist, clearance, c0, c1, 0)
        return at, contents

    def tri(self):
        b = self.box
        reach = b.r + b.sz + 4
        p = random.random()
        c = [f32(b.s[k] + random.uniform(-reach, reach)) for k in range(3)]
        v = [[f32(c[k] + coord(12)) for k in range(3)] for _ in range(3)]
        if p < 0.25:  # a floor under the box, or a roof over it
            z = near(random.choice((b.lo[2], b.hi[2], f32(b.s[2] - b.h[2]))))
            for q in v:
                q[2] = z
        elif p < 0.4:  # a wall
            v[1][0], v[1][1] = v[0][0], v[0][1]
        first = len(self.verts)
        self.verts += v
        self.tris.append((first, first + 1, first + 2))
        return len(self.tris) - 1

    def aabb_node(self, tris, material):
        """A tree leaf naming a new partition of `tris`, its box round them,
        an axis now and then put exactly or nearly at the box's reach."""
        part = len(self.parts)
        self.parts.append((len(tris), tris[0]))
        vs = [self.verts[i] for t in tris for i in self.tris[t]]
        lo = [min(q[k] for q in vs) for k in range(3)]
        hi = [max(q[k] for q in vs) for k in range(3)]
        origin = [f32((lo[k] + hi[k]) / 2) for k in range(3)]
        half = [f32((hi[k] - lo[k]) / 2 + 0.125) for k in range(3)]
        b = self.box
        if random.random() < 0.5:
            k = random.randrange(3)
            # |mid - origin| at the half sum: kept by the server, rounded once
            # a float.
            if random.random() < 0.5:
                half[k] = f32(half[k] + random.choice((1, 3, 5)) * 2.0 ** -20 * max(1.0, half[k]))
            reach = Fraction(half[k]) + Fraction(b.h[k])
            reach = ulps(f32(float(reach)), random.choice((0, 0, -1, 1)))
            origin[k] = f32(b.s[k] + random.choice((-1, 1)) * reach)
        self.aabbs.append((origin, half, material, 0, part))
        return len(self.aabbs) - 1

    def aabb_root(self):
        material = random.randrange(len(self.materials))
        tris = [self.tri() for _ in range(random.choice((1, 1, 2)))]
        if random.random() < 0.6:
            return self.aabb_node(tris, material)
        at = len(self.aabbs)
        self.aabbs.append(None)
        kids = [self.aabb_node([t], material) for t in tris]
        more = [self.tri()]
        kids.append(self.aabb_node(more, material))
        vs = [self.verts[i] for t in tris + more for i in self.tris[t]]
        lo = [min(q[k] for q in vs) for k in range(3)]
        hi = [max(q[k] for q in vs) for k in range(3)]
        origin = [f32((lo[k] + hi[k]) / 2) for k in range(3)]
        half = [f32((hi[k] - lo[k]) / 2 + 0.125) for k in range(3)]
        self.aabbs[at] = (origin, half, material, len(kids), kids[0])
        return at

    def leaf(self):
        b = self.box
        brushes = [self.brush() for _ in range(random.choice((0, 1, 1, 2, 3)))]
        node, bcontents = (self.brush_tree(brushes) if brushes else (0, 0))
        if brushes:
            lo = [f32(min(self.brushes[i][0][k] for i in brushes) - 0.125) for k in range(3)]
            hi = [f32(max(self.brushes[i][1][k] for i in brushes) + 0.125) for k in range(3)]
            if random.random() < 0.3:
                k = random.randrange(3)
                if random.random() < 0.5:
                    lo[k] = near(b.hi[k])
                else:
                    hi[k] = near(b.lo[k])
        else:
            lo, hi = list(b.lo), list(b.hi)
        first = len(self.aabbs)
        if random.random() < 0.2 and self.aabbs:  # a root another leaf has
            first, roots = random.randrange(len(self.aabbs)), 1
            while self.aabbs[first] is None:
                first -= 1
        else:
            roots = random.choice((0, 1, 1, 2))
            for _ in range(roots):
                self.aabb_root()
            roots = 0 if not roots else sum(1 for _ in self.roots_from(first))
        tcontents = 0
        for a in self.roots_from(first, roots):
            tcontents |= self.materials[self.aabbs[a][2]][1]
        self.leafs.append((first, roots, bcontents, tcontents, lo, hi, node))
        return len(self.leafs) - 1

    def roots_from(self, first, n=None):
        """The roots in the array from `first`: each root's children follow
        it, so the next root is past them."""
        out, a = [], first
        while a < len(self.aabbs) and (n is None or len(out) < n):
            out.append(a)
            a += 1 + self.aabbs[a][3]
        return out

    def seam_tree(self, k, side):
        """One node on the axial plane through the grown box's bound on axis
        `k`, a leaf either side."""
        n = [0.0, 0.0, 0.0]
        n[k] = 1.0
        b = self.box
        plane = self.plane(n, b.glo[k] if side < 0 else b.ghi[k])
        self.nodes.append(None)
        self.nodes[0] = (plane, -1 - self.leaf(), -1 - self.leaf())

    def tree(self, depth, root=False):
        """A BSP subtree; CM_BoxLeafnums starts at node 0, so the root is a
        node."""
        if not root and (depth == 0 or random.random() < 0.3):
            return -1 - self.leaf()
        at = len(self.nodes)
        self.nodes.append(None)
        plane = self.node_plane()
        c0 = self.tree(depth - 1)
        c1 = self.tree(depth - 1)
        self.nodes[at] = (plane, c0, c1)
        return at


def kind(n):
    for k in range(3):
        if n[k] == 1.0:
            return k
    return 3


def signbits(n):
    return sum(1 << k for k in range(3) if n[k] < 0)


def lay_out(e, m):
    """Writes the map into the clip map's globals."""
    pl = e.alloc(0x14 * max(1, len(m.planes)))
    for i, (n, d) in enumerate(m.planes):
        for k in range(3):
            e.wf32(pl + 0x14 * i + 4 * k, n[k])
        e.wf32(pl + 0x14 * i + 12, d)
        e.wu(pl + 0x14 * i + 16, 1, kind(n))
        e.wu(pl + 0x14 * i + 17, 1, signbits(n))
    nodes = e.alloc(8 * len(m.nodes))
    for i, (p, c0, c1) in enumerate(m.nodes):
        e.wu(nodes + 8 * i, 4, pl + 0x14 * p)
        e.wu(nodes + 8 * i + 4, 2, c0)
        e.wu(nodes + 8 * i + 6, 2, c1)
    e.wu(NODES, 4, nodes)
    blist = e.alloc(2 * max(1, len(m.blist)))
    for i, b in enumerate(m.blist):
        e.wu(blist + 2 * i, 2, b)
    bn = e.alloc(0x14 * len(m.bnodes))
    for i, (axis, count, contents, dist, rng, c0, c1, first) in enumerate(m.bnodes):
        a = bn + 0x14 * i
        e.wu(a, 1, axis)
        e.wu(a + 2, 2, count)
        e.wu(a + 4, 4, contents)
        if count > 0:
            e.wu(a + 8, 4, blist + 2 * first)
        else:
            e.wf32(a + 8, dist)
            e.wf32(a + 12, rng)
            e.wu(a + 16, 2, c0)
            e.wu(a + 18, 2, c1)
    e.wu(BNODES, 4, bn)
    br = e.alloc(0x50 * max(1, len(m.brushes)))
    for i, (lo, hi, contents, sides) in enumerate(m.brushes):
        a = br + 0x50 * i
        for k in range(3):
            e.wf32(a + 4 * k, lo[k])
            e.wf32(a + 16 + 4 * k, hi[k])
        e.wu(a + 12, 4, contents)
        e.wu(a + 28, 4, len(sides))
        sp = e.alloc(0xC * max(1, len(sides)))
        for j, p in enumerate(sides):
            e.wu(sp + 0xC * j, 4, pl + 0x14 * p)
        e.wu(a + 32, 4, sp)
    e.wu(BRUSHES, 4, br)
    lf = e.alloc(0x2C * len(m.leafs))
    for i, (first, count, bc, tc, lo, hi, node) in enumerate(m.leafs):
        a = lf + 0x2C * i
        e.wu(a, 2, first)
        e.wu(a + 2, 2, count)
        e.wu(a + 4, 4, bc)
        e.wu(a + 8, 4, tc)
        for k in range(3):
            e.wf32(a + 12 + 4 * k, lo[k])
            e.wf32(a + 24 + 4 * k, hi[k])
        e.wu(a + 36, 4, node)
        e.wu(a + 40, 2, 0)
    e.wu(LEAFS, 4, lf)
    mat = e.alloc(0x48 * len(m.materials))
    for i, (surface, contents) in enumerate(m.materials):
        e.wu(mat + 0x48 * i + 0x40, 4, surface)
        e.wu(mat + 0x48 * i + 0x44, 4, contents)
    e.wu(MATERIALS, 4, mat)
    ab = e.alloc(0x20 * max(1, len(m.aabbs)))
    for i, (origin, half, material, children, first) in enumerate(m.aabbs):
        a = ab + 0x20 * i
        for k in range(3):
            e.wf32(a + 4 * k, origin[k])
            e.wf32(a + 12 + 4 * k, half[k])
        e.wu(a + 0x18, 2, material)
        e.wu(a + 0x1A, 2, children)
        e.wu(a + 0x1C, 4, first)
    e.wu(AABBS, 4, ab)
    pt = e.alloc(0xC * max(1, len(m.parts)))
    for i, (n, first) in enumerate(m.parts):
        e.wu(pt + 0xC * i, 1, n)
        e.wu(pt + 0xC * i + 4, 4, first)
    e.wu(PARTITIONS, 4, pt)
    e.wu(VERTS, 4, e.put_f32s([c for q in m.verts for c in q] or [0.0]))
    ip = e.alloc(6 * max(1, len(m.tris)))
    for i, t in enumerate(m.tris):
        for j in range(3):
            e.wu(ip + 6 * i + 2 * j, 2, t[j])
    e.wu(INDICES, 4, ip)
    e.wu(NMODELS, 4, 1)
    e.wu(MODELS, 4, e.alloc(0x48))
    return mat


def generate():
    p = random.random()
    if p < 0.35:
        mins, maxs = [-15.0, -15.0, 0.0], [15.0, 15.0, 70.0]
    elif p < 0.6:
        mins, maxs = [-4.0] * 3, [4.0] * 3
    elif p < 0.65:
        mins = maxs = [0.0] * 3
    else:
        h = [f32(random.uniform(0.5, 20)) for _ in range(2)]
        mins = [-h[0], -h[0], -f32(random.uniform(0, 30))]
        maxs = [h[0], h[0], f32(random.uniform(0.5, 40))]
        if random.random() < 0.3:
            maxs[2] = f32(-mins[2] + h[1])
    start = [coord(64) for _ in range(3)]
    mask = random.choice(MASKS)
    seam = None
    if p >= 0.65 and random.random() < 0.4:
        seam = seam_start(maxs[0])
        if seam:
            k = random.randrange(2)
            start[k] = seam[0]
            seam = (k, seam[1])
    m = Map(Box(start, mins, maxs), mask)
    m.seam = bool(seam)
    if seam:
        m.seam_tree(*seam)
    else:
        m.tree(random.choice((1, 1, 2, 2)), True)
    return start, mins, maxs, mask, m


def seam_start(h):
    """A start whose grown bound on an axis of half extent `h` (the box
    centred there) rounds to another float when `start -+ h` is rounded
    first, and the side: -1 the low bound, 1 the high."""
    for _ in range(400):
        b = 2.0 ** random.randint(1, 7)
        side = random.choice((-1, 1))
        s = f32(side * (b - 1 - h) + random.uniform(-4, 4) * 2.0 ** -22 * b)
        once = f32(s + side * h + side)
        twice = f32(f32(s + side * h) + side)
        if once != twice:
            return s, side
    return None


def run(e, case):
    start, mins, maxs, mask, m = case
    mat = lay_out(e, m)
    tls = e.alloc(16)
    e.wu(tls + 4, 4, e.alloc(4 * max(1, len(m.parts))))

    def tls_hook(e):
        e.r["eax"] = tls

    def sqrtf(e):
        e.st.insert(0, float("nan"))

    tr = e.alloc(0x40)
    e.wf32(tr, 1.0)
    sp = e.put_f32s(start, "start")
    ep = e.put_f32s(start, "end")
    e.call(CM_TRACE, args=[e.put_f32s(mins, "mins"), e.put_f32s(maxs, "maxs"), 0, mask],
           regs={"eax": tr, "edx": sp, "ecx": ep}, hooks={TLS: tls_hook, SQRTF_PLT: sqrtf},
           max_steps=2000000)
    mp = e.ru(tr + 0x18, 4)
    material = (mp - mat) // 0x48 if mp else -1
    return [bits(e.rf32(tr)), "%d" % e.ru(tr + 0x29, 1), "%d" % e.ru(tr + 0x28, 1),
            "%d" % e.ru(tr + 0x14, 4), "%d" % e.ru(tr + 0x10, 4), "%d" % material,
            "%d" % e.ru(tr + 0x2A, 1)]


def line(case, outs):
    start, mins, maxs, mask, m = case
    f = lambda xs: " ".join(bits(x) for x in xs)  # noqa: E731
    out = ["walk", f(start), f(mins), f(maxs), "%d" % mask]
    out += ["P %d" % len(m.planes)] + ["%s %s" % (f(n), bits(d)) for n, d in m.planes]
    out += ["N %d" % len(m.nodes)] + ["%d %d %d" % n for n in m.nodes]
    out += ["L %d" % len(m.leafs)] + [
        "%d %d %d %d %s %s %d" % (a, n, bc, tc, f(lo), f(hi), node)
        for a, n, bc, tc, lo, hi, node in m.leafs]
    out += ["BN %d" % len(m.bnodes)] + [
        "%d %d %d %s %s %d %d %d" % (axis, count, c, bits(d), bits(r), c0, c1, first)
        for axis, count, c, d, r, c0, c1, first in m.bnodes]
    out += ["BL %d" % len(m.blist)] + ["%d" % b for b in m.blist]
    out += ["BR %d" % len(m.brushes)] + [
        "%s %s %d %d%s" % (f(lo), f(hi), c, len(s), "".join(" %d" % p for p in s))
        for lo, hi, c, s in m.brushes]
    out += ["M %d" % len(m.materials)] + ["%d %d" % mc for mc in m.materials]
    out += ["A %d" % len(m.aabbs)] + [
        "%s %s %d %d %d" % (f(o), f(h), mt, n, first) for o, h, mt, n, first in m.aabbs]
    out += ["PT %d" % len(m.parts)] + ["%d %d" % p for p in m.parts]
    out += ["V %d" % len(m.verts)] + [f(v) for v in m.verts]
    out += ["T %d" % len(m.tris)] + ["%d %d %d" % t for t in m.tris]
    return " ".join(out) + " -> " + " ".join(outs)


def main():
    e = Emu(sys.argv[1], sym=True, prec=64)
    random.seed(41)
    print("# cod4_lnxded 1.7's position test (CM_Trace on model 0, start at the end)")
    print("# run by tools/re/x87emu.py at 64 bits on generated clip maps")
    print("# (tools/re/cod4_postest_walk_vectors.py); a line is the case and the")
    print("# trace it left, floats as f32 bits, then after a `|` the trace at 53")
    print("# bits where that differs")
    seen, extra, seams, parted, kept = set(), 0, 0, 0, 0
    for _ in range(TRIES):
        case = generate()
        e.reset()
        e.shadow.clear()
        e.labels.clear()
        outs = run(e, case)
        new = set(e.rels) - seen
        seen |= set(e.rels)
        e.reset()
        e.shadow.clear()
        e.labels.clear()
        Emu.prec = 53
        again = run(e, case)
        Emu.prec = 64
        text = line(case, outs)
        keep = bool(new)
        if again != outs:
            text += " | " + " ".join(again)
            parted += 1
            keep = True
        if not keep and case[4].seam and seams < SEAMS:
            keep = True
            seams += 1
        if not keep and extra < EXTRA and outs[1] == "1":
            keep = True
            extra += 1
        if keep:
            kept += 1
            print(text)
    print("# walk: %d cases, %d kept, %d compare outcomes, %d part at 53 bits"
          % (TRIES, kept, len(seen), parted))


if __name__ == "__main__":
    main()
