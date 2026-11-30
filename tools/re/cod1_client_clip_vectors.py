#!/usr/bin/env python3
"""Runs the CoD1 Windows clients' patch and terrain clip code
(cod15-movement.md 8.4) in tools/re/x87emu.py on generated cases and writes
what each returns, every float as its f32 bits in hex. Every exe given runs
every case; the script fails when two of them answer one differently.

    python3 -I tools/re/cod1_client_clip_vectors.py <1.1>/CoDMP.exe \
        <1.5>/CoDMP.exe <uo>/CoDUOMP.exe \
        > crates/common/tests/fixtures/patch/client-clip-vectors.txt

Lines, one case each, the kind first:

- `findplane <n> <pool: n x (nx ny nz d)> <p1 p2 p3> -> <index> [nx ny nz d]`:
  `CM_FindPlane` on a pool of n planes and three points; the plane it adds,
  when it adds one.
- `postest <radius> <offset> <start> <facets>... -> <0|1>`:
  `CM_PositionTestInPatchCollide`'s capsule arm, one facet per `facet
  <surface plane> <k> <k x (plane inward)>`, the planes `(nx ny nz d)`.
- `facetplane <plane nx ny nz d> <start> <end> <enter> <leave> -> <ret>
  <hit> <enter> <leave>`: `CM_CheckFacetPlane`.
- `pointtrace <start> <end> <fraction> <facets>... -> <fraction> <normal>`:
  `CM_TracePointThroughPatchCollide` (the fraction and normal it leaves).
- `terrain <p0 p1 p2> <start> <end> <fraction> -> <record: n d u ud v vd>
  <fraction> <normal>`: the triangle record `CM_GenerateTerrainCollide`
  builds off three points, then the point trace's clip against it.
"""
import os
import random
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from x87emu import Emu, f32  # noqa: E402

RET_SENTINEL = 0xDEAD0000

# Per client: the functions and the CRT's sqrt and stack probe, found by the
# first bytes of `CM_FindPlane` (`sub esp,0x10`) and checked below.
CLIENTS = {
    "1.1 CoDMP.exe": dict(
        findplane=0x41B000, postest=0x41DB90, facetplane=0x41D0E0, facetplane_args=False,
        pointtrace=0x41CBD0, tri=(0x42050D, 0x420724, 0x44), pointclip=0x420D50,
    ),
    "1.5 CoDMP.exe": dict(
        findplane=0x41CF00, postest=0x41FA90, facetplane=0x41EFE0, facetplane_args=False,
        pointtrace=0x41EAD0, tri=(0x42240D, 0x422624, 0x44), pointclip=0x422C50,
    ),
    "UO 1.51 CoDUOMP.exe": dict(
        findplane=0x41E540, postest=0x421510, facetplane=0x420A70, facetplane_args=True,
        pointtrace=0x420390, tri=(0x423EA3, 0x4240B1, 0x40), pointclip=0x4247C0,
    ),
}
N = {"findplane": 120, "postest": 200, "facetplane": 120, "pointtrace": 120, "terrain": 300}


def bits(x):
    return "%08x" % struct.unpack("<I", struct.pack("<f", x))[0]


def unbits(h):
    return struct.unpack("<f", struct.pack("<I", int(h, 16)))[0]


def op(e, a):
    """The disassembly text at `a`, or "" inside an instruction."""
    if a not in e.code:
        e.disasm(a)
    if a not in e.code:
        return ""
    mn, ops, _ = e.insn(a)
    return mn + " " + ",".join(ops)


def imm(text):
    return int(text.rsplit("0x", 1)[1].rstrip("]"), 16)


class Client:
    def __init__(self, exe):
        self.e = Emu(exe)
        for name, c in CLIENTS.items():
            if self.e.ru(c["findplane"], 3) == 0x10EC83 and self.e.ru(c["pointclip"], 3) == 0x14EC83:
                self.name, self.c = name, c
                break
        else:
            raise SystemExit("no known client in %s" % exe)
        e, c = self.e, self.c
        # `mov edx,ds:<count>` at +0x25 and `mov ecx,<planes + 4>` at +0x36
        self.count = imm(op(e, c["findplane"] + 0x25))
        self.planes = imm(op(e, c["findplane"] + 0x36)) - 4
        # the trace's `cm_playerCurveClip` pointer: `mov eax,ds:<cvar>` at +0xa
        self.curveclip = imm(op(e, c["pointtrace"] + 0xA))
        # PlaneFromPoints' call to VectorNormalize, and its call to sqrt
        pfp = imm(op(e, c["findplane"] + 0x13))
        vn = [a for a in range(pfp, pfp + 0x90) if op(e, a).startswith("call")][0]
        vn = imm(op(e, vn))
        self.sqrt = imm([op(e, a) for a in range(vn, vn + 0x40) if op(e, a).startswith("call")][0])
        self.chkstk = imm(op(e, c["pointtrace"] + 0x5))
        assert op(e, c["pointtrace"]) == "mov eax,0x800c", self.name

    def hooks(self, stop=None):
        def sqrt(e):
            e.st[-1] = float(e.st[-1]) ** 0.5

        def chkstk(e):
            ret = e.pop()
            e.r["esp"] -= e.r["eax"]
            e.push(ret)

        h = {self.sqrt: sqrt, self.chkstk: chkstk}
        if stop is not None:
            h[stop] = lambda e: e.push(RET_SENTINEL)
        return h

    def run(self, addr, args=(), regs=None, stop=None):
        e = self.e
        e.reset()
        e.st = []
        return e.call(addr, args=args, regs=regs, hooks=self.hooks(stop), max_steps=5_000_000)

    # The cases.
    def findplane(self, pool, p1, p2, p3):
        e = self.e
        e.mem.clear()
        e.wu(self.count, 4, len(pool))
        for i, pl in enumerate(pool):
            for k, x in enumerate(pl):
                e.wf32(self.planes + 0x14 * i + 4 * k, x)
        a, b, c = (e.put_f32s(p) for p in (p1, p2, p3))
        i = self.run(self.c["findplane"], args=[b], regs={"eax": a, "ebx": c})
        i = i - (1 << 32) if i >> 31 else i
        out = [str(i)]
        if i == len(pool):
            out += [bits(e.rf32(self.planes + 0x14 * i + 4 * k)) for k in range(4)]
        return out

    def put_patch(self, planes, facets):
        """A patchCollide_t: plane records (`n`, `d`, signbits), facet records
        of 0x140 bytes (surface, count, borders, inward flags)."""
        e = self.e
        pp = e.alloc(0x14 * len(planes))
        for i, pl in enumerate(planes):
            for k, x in enumerate(pl):
                e.wf32(pp + 0x14 * i + 4 * k, x)
            sb = sum(1 << k for k in range(3) if pl[k] < 0)
            e.wu(pp + 0x14 * i + 0x10, 4, sb)
        fp = e.alloc(0x140 * len(facets))
        for i, (s, borders) in enumerate(facets):
            f = fp + 0x140 * i
            e.wu(f, 4, s)
            e.wu(f + 4, 4, len(borders))
            for j, (b, inward) in enumerate(borders):
                e.wu(f + 8 + 4 * j, 4, b)
                e.wu(f + 0x70 + 4 * j, 4, int(inward))
        pc = e.alloc(0x40)
        e.wu(pc, 4, len(planes))
        e.wu(pc + 4, 4, pp)
        e.wu(pc + 8, 4, len(facets))
        e.wu(pc + 0xC, 4, fp)
        return pc

    def put_tw(self, start, end, fraction=1.0, radius=None, offset=0.0):
        e = self.e
        tw = e.alloc(0x200)
        for k in range(3):
            e.wf32(tw + 4 * k, start[k])
            e.wf32(tw + 0xC + 4 * k, end[k])
            e.wf32(tw + 0x18 + 4 * k, f32(end[k] - start[k]))
        e.wf32(tw + 0xC4, fraction)
        if radius is None:
            e.wu(tw + 0xC0, 4, 1)
        else:
            e.wu(tw + 0xF4, 4, 1)
            e.wf32(tw + 0xF8, radius)
            e.wf32(tw + 0x108, offset)
        return tw

    def postest(self, radius, offset, start, planes, facets):
        self.e.mem.clear()
        pc = self.put_patch(planes, facets)
        tw = self.put_tw(start, start, radius=radius, offset=offset)
        return [str(self.run(self.c["postest"], regs={"eax": pc, "ecx": tw}))]

    def facetplane(self, plane, start, end, enter, leave):
        e = self.e
        e.mem.clear()
        pl, s, en = e.put_f32s(plane), e.put_f32s(start), e.put_f32s(end)
        hit, fe, fl = e.alloc(4), e.put_f32s([enter]), e.put_f32s([leave])
        regs = {"esi": hit, "edi": fe, "ebx": fl, "ecx": en, "edx": s}
        # UO's takes the start on the stack after the plane
        args = [pl, s] if self.c["facetplane_args"] else [pl]
        r = self.run(self.c["facetplane"], args=args, regs=regs)
        return [str(r), str(e.ru(hit, 4)), bits(e.rf32(fe)), bits(e.rf32(fl))]

    def pointtrace(self, start, end, fraction, planes, facets):
        e = self.e
        e.mem.clear()
        cvar = e.alloc(0x40)
        e.wu(cvar + 0x20, 4, 1)
        e.wu(self.curveclip, 4, cvar)
        pc = self.put_patch(planes, facets)
        tw = self.put_tw(start, end, fraction)
        self.run(self.c["pointtrace"], args=[pc], regs={"edx": tw})
        return [bits(e.rf32(tw + 0xC4))] + [bits(e.rf32(tw + 0xD4 + 4 * k)) for k in range(3)]

    def terrain(self, pts, start, end, fraction):
        e = self.e
        e.mem.clear()
        start_at, stop, slot = self.c["tri"]
        p = [e.put_f32s(x) for x in pts]
        part = e.alloc(4 + 0x48)
        e.wu(part, 2, 1)
        rec = part + 4
        e.r["esp"] = 0x30000000
        sp = 0x30000000 - 4
        e.wu(sp + slot, 4, p[2])
        # the snippet takes the record's z component's address in ebx (ebp
        # on UO) and the record in edx
        reg = "ebp" if "UO" in self.name else "ebx"
        regs = {"edi": p[0], "ecx": p[1], "esi": p[1], "eax": p[2], "edx": rec, reg: rec + 8}
        self.e.reset()
        self.e.r["esp"] = 0x30000000
        self.e.call(start_at, regs=regs, hooks=self.hooks(stop), max_steps=100000)
        record = [bits(e.rf32(rec + 4 * k)) for k in range(12)]
        tw = self.put_tw(start, end, fraction)
        self.run(self.c["pointclip"], regs={"edi": part, "edx": tw})
        return record + [bits(e.rf32(tw + 0xC4))] + [bits(e.rf32(tw + 0xD4 + 4 * k)) for k in range(3)]


def rnd(lo, hi):
    return f32(random.uniform(lo, hi))


def unit():
    while True:
        v = [random.gauss(0, 1) for _ in range(3)]
        n = sum(x * x for x in v) ** 0.5
        if n > 1e-3:
            return [f32(x / n) for x in v]


def dot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def near_axial():
    """A unit normal with one or two components a few float steps off 0."""
    v = unit()
    for k in random.sample(range(3), random.randint(1, 2)):
        v[k] = f32(random.choice([-1, 1]) * random.uniform(1e-9, 1e-6))
    n = sum(x * x for x in v) ** 0.5
    return [f32(x / n) for x in v]


def gen_findplane():
    """A triangle and a pool. Half the pools hold a plane at right angles to
    the triangle's, `(-n1, n0, z)` with `z * n2` under a half step of the
    others' products, through a triangle thin enough to lie on it: its
    facing test `n . q < 0` then reads `(n1 q1 + n2 q2) + n0 q0`'s rounding."""
    o = [rnd(-2000, 2000) for _ in range(3)]
    t = unit()
    side = unit()
    w = rnd(0.01, 0.09)
    length = rnd(8, 200)
    p1 = o
    p2 = [f32(o[k] + length * t[k]) for k in range(3)]
    p3 = [f32(o[k] + 0.5 * length * t[k] + w * side[k]) for k in range(3)]
    pool = []
    for _ in range(random.randint(0, 6)):
        n = unit()
        pool.append(n + [f32(dot(n, p1) + random.uniform(-0.2, 0.2))])
    return pool, p1, p2, p3


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def norm(v):
    m = dot(v, v) ** 0.5
    return [x / m for x in v]


def gen_findplane_crossed(c):
    """A pool holding the plane `q = (-n1, n0, z)` at right angles to the
    triangle's `n`, `z * n2` under a half step of `n0 n1`, and a triangle
    thin enough along the planes' crossing to lie on `q` too: the facing
    test `n . q < 0` reads 0 summed x last, `z n2` summed z last. `n` is
    what the client's own `CM_FindPlane` adds to an empty pool."""
    n = unit()
    q = norm([-n[1], n[0], 0.0])
    t = norm(cross(n, q))
    o = [rnd(-2000, 2000) for _ in range(3)]
    length = rnd(8, 200)
    w = rnd(0.01, 0.08) * random.choice([1, -1])
    p1 = o
    p2 = [f32(o[k] + length * t[k]) for k in range(3)]
    p3 = [f32(o[k] + 0.5 * length * t[k] + w * q[k]) for k in range(3)]
    got = c.findplane([], p1, p2, p3)
    pool = []
    for _ in range(random.randint(0, 4)):
        m = unit()
        pool.append(m + [f32(dot(m, p1) + random.uniform(-0.2, 0.2))])
    if got[0] != "0":
        return pool, p1, p2, p3
    n = [unbits(h) for h in got[1:4]]
    q = [f32(-n[1]), f32(n[0]), 0.0]
    if n[2] != 0:
        q[2] = f32(random.uniform(-0.9, 0.9) * abs(n[0] * n[1]) * 2.0**-54 / n[2])
    pool.insert(random.randint(0, len(pool)), q + [f32(dot(q, p1))])
    return pool, p1, p2, p3


def facet_box(c, half):
    """The planes and facet of an axial box `c +/- half` whose top is the
    surface: the borders the four sides and the bottom."""
    planes = [
        [0.0, 0.0, 1.0, f32(c[2] + half[2])],
        [1.0, 0.0, 0.0, f32(c[0] + half[0])],
        [-1.0, 0.0, 0.0, f32(-(c[0] - half[0]))],
        [0.0, 1.0, 0.0, f32(c[1] + half[1])],
        [0.0, -1.0, 0.0, f32(-(c[1] - half[1]))],
    ]
    return planes, [(0, [(1, False), (2, False), (3, False), (4, False)])]


def gen_postest():
    """A capsule resting a hair over or under a slanted surface: the test
    reads `dist + radius` and the shifted start, which the client keeps at
    53 bits."""
    n = unit()
    if n[2] < 0.2:
        n[2] = f32(abs(n[2]) + 0.2)
        s = sum(x * x for x in n) ** 0.5
        n = [f32(x / s) for x in n]
    radius = random.choice([15.0, 8.0, rnd(1, 20)])
    offset = random.choice([20.0, 4.0, rnd(-30, 30)])
    centre = [rnd(-3000, 3000) for _ in range(3)]
    d = f32(dot(n, centre) - radius)
    shift = -offset if n[2] * offset > 0 else offset
    want = d + radius + random.uniform(-2e-4, 2e-4) * random.choice([1, 1e-2, 1e-3])
    s2 = (want - n[0] * centre[0] - n[1] * centre[1]) / n[2] - shift
    start = [centre[0], centre[1], f32(s2)]
    # the borders: big axial planes round the start, inward or not
    planes = [n + [d]]
    borders = []
    for k in range(3):
        for sgn in (1.0, -1.0):
            m = [0.0, 0.0, 0.0]
            m[k] = sgn
            inward = random.random() < 0.5
            dist = f32(sgn * start[k] + 500)
            if inward:
                m = [-x if x else 0.0 for x in m]
                dist = -dist
            planes.append(m + [dist])
            borders.append((len(planes) - 1, inward))
    return radius, offset, start, planes, [(0, borders)]


def crossed_pair(n, k):
    """A point whose products with `n` cancel in x and y exactly, its z
    product `k` times a half step of them, so `(z + y) + x` and `(x + y) +
    z` part."""
    t = 2.0 ** random.randint(4, 10)
    p = [f32(n[1] * t), f32(-n[0] * t), 0.0]
    y = abs(p[1] * n[1])
    if n[2] != 0 and y != 0:
        p[2] = f32(k * y * 2.0**-53 / n[2])
    return p


def gen_facetplane():
    n = unit()
    if random.random() < 0.5:
        d = 0.0
        s = crossed_pair(n, random.uniform(-0.9, 0.9))
        e = crossed_pair(n, random.uniform(-0.9, 0.9))
        if random.random() < 0.5:
            e = [f32(s[k] - n[k] * rnd(0.2, 40)) for k in range(3)]
    else:
        d = rnd(-500, 500)
        s = [rnd(-500, 500) for _ in range(3)]
        e = [f32(s[k] + rnd(-60, 60)) for k in range(3)]
    return n + [d], s, e, random.choice([-1.0, rnd(0, 0.5)]), random.choice([1.0, rnd(0.5, 1)])


def gen_pointtrace():
    """A segment through one facet's surface, the box of `facet_box` round
    its crossing, or a slanted surface whose crossing point sits on the
    border planes' cancelling products."""
    c = [rnd(-1000, 1000) for _ in range(3)]
    half = [rnd(4, 64), rnd(4, 64), rnd(4, 64)]
    planes, facets = facet_box(c, half)
    if random.random() < 0.5:
        n = unit()
        n[2] = f32(abs(n[2]) + 0.3)
        s = sum(x * x for x in n) ** 0.5
        n = [f32(x / s) for x in n]
        start = crossed_pair(n, random.uniform(-0.9, 0.9))
        start = [f32(start[0]), f32(start[1]), f32(start[2] + rnd(0.13, 0.2) / n[2])]
        end = [f32(start[k] - n[k] * rnd(0.3, 30)) for k in range(3)]
        planes = [n + [0.0]] + [
            [1.0, 0.0, 0.0, 1e5],
            [-1.0, 0.0, 0.0, 1e5],
            [0.0, 1.0, 0.0, 1e5],
            [0.0, -1.0, 0.0, 1e5],
        ]
        return start, end, random.choice([1.0, rnd(0.2, 1)]), planes, facets
    top = c[2] + half[2]
    start = [f32(c[0] + rnd(-1.2, 1.2) * half[0]), f32(c[1] + rnd(-1.2, 1.2) * half[1]), f32(top + rnd(0.05, 30))]
    end = [f32(start[0] + rnd(-20, 20)), f32(start[1] + rnd(-20, 20)), f32(top - rnd(0.05, 30))]
    return start, end, random.choice([1.0, rnd(0.2, 1)]), planes, facets


def gen_terrain():
    """A triangle and a point segment through it near an edge, a corner or
    the fraction it must beat."""
    o = [rnd(-3000, 3000), rnd(-3000, 3000), rnd(-500, 500)]
    size = random.choice([64.0, 128.0, rnd(8, 400)])
    p0 = o
    p1 = [f32(o[0] + size * rnd(0.5, 1.5)), f32(o[1] + size * rnd(-0.3, 0.3)), f32(o[2] + size * rnd(-0.5, 0.5))]
    p2 = [f32(o[0] + size * rnd(-0.3, 0.3)), f32(o[1] + size * rnd(0.5, 1.5)), f32(o[2] + size * rnd(-0.5, 0.5))]
    if random.random() < 0.5:
        p1, p2 = p2, p1
    # a point at barycentric (a, b), a or b or a + b a hair off a bound
    edge = random.choice(["a0", "b0", "ab1", "in"])
    eps = random.choice([1e-3, 1e-4, 1e-6, 1e-7]) * random.uniform(-1, 1)
    a, b = random.uniform(0, 1), random.uniform(0, 1)
    if a + b > 1:
        a, b = 1 - a, 1 - b
    if edge == "a0":
        a = -1e-3 + eps
    elif edge == "b0":
        b = -1e-3 + eps
    elif edge == "ab1":
        b = 1.001 - a + eps
    q = [p0[k] + a * (p1[k] - p0[k]) + b * (p2[k] - p0[k]) for k in range(3)]
    e1 = [p1[k] - p0[k] for k in range(3)]
    e2 = [p2[k] - p0[k] for k in range(3)]
    n = [e2[1] * e1[2] - e2[2] * e1[1], e2[2] * e1[0] - e2[0] * e1[2], e2[0] * e1[1] - e2[1] * e1[0]]
    m = sum(x * x for x in n) ** 0.5
    n = [x / m for x in n]
    up = rnd(0.2, 40)
    down = rnd(0.2, 40)
    start = [f32(q[k] + n[k] * up) for k in range(3)]
    end = [f32(q[k] - n[k] * down) for k in range(3)]
    fraction = 1.0
    if random.random() < 0.3:
        # the fraction a hair past the clip's own
        fraction = f32((up - 0.125) / (up + down) + random.uniform(-1, 1) * 1e-6)
    return [p0, p1, p2], start, end, fraction


def fmt(xs):
    return " ".join(bits(x) for x in xs)


def fmt_planes(planes):
    return " ".join(fmt(p) for p in planes)


def fmt_facets(facets):
    return " ".join(
        "facet %d %d %s" % (s, len(b), " ".join("%d %d" % (p, int(i)) for p, i in b)) for s, b in facets
    )


def main():
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    clients = [Client(x) for x in sys.argv[1:]]
    random.seed(1130)
    print("# CoD1 Windows clients' patch and terrain clip on generated cases, "
          "tools/re/cod1_client_clip_vectors.py; every float its f32 bits;")
    print("# the same answer from %s." % ", ".join(c.name for c in clients))
    lines = []
    for i in range(N["findplane"]):
        pool, p1, p2, p3 = gen_findplane_crossed(clients[0]) if i % 2 else gen_findplane()
        got = [c.findplane(pool, p1, p2, p3) for c in clients]
        lines.append(("findplane %d %s %s" % (len(pool), fmt_planes(pool), fmt(p1 + p2 + p3)), got))
    for _ in range(N["postest"]):
        radius, offset, start, planes, facets = gen_postest()
        got = [c.postest(radius, offset, start, planes, facets) for c in clients]
        lines.append(("postest %s %s %d %s %s" % (fmt([radius, offset] + start), "", len(planes),
                                                  fmt_planes(planes), fmt_facets(facets)), got))
    for _ in range(N["facetplane"]):
        plane, s, e, enter, leave = gen_facetplane()
        got = [c.facetplane(plane, s, e, enter, leave) for c in clients]
        lines.append(("facetplane %s" % fmt(plane + s + e + [enter, leave]), got))
    for _ in range(N["pointtrace"]):
        start, end, fraction, planes, facets = gen_pointtrace()
        got = [c.pointtrace(start, end, fraction, planes, facets) for c in clients]
        lines.append(("pointtrace %s %d %s %s" % (fmt(start + end + [fraction]), len(planes),
                                                  fmt_planes(planes), fmt_facets(facets)), got))
    for _ in range(N["terrain"]):
        pts, start, end, fraction = gen_terrain()
        got = [c.terrain(pts, start, end, fraction) for c in clients]
        lines.append(("terrain %s" % fmt(pts[0] + pts[1] + pts[2] + start + end + [fraction]), got))
    for case, got in lines:
        for c, g in zip(clients[1:], got[1:]):
            if g != got[0]:
                raise SystemExit("%s and %s part on %s: %s, %s" % (clients[0].name, c.name, case, got[0], g))
        print(" ".join(case.split()), "->", " ".join(got[0]))


if __name__ == "__main__":
    main()
