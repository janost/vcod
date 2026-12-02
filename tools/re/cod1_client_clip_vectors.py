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
- `bounds <lo> <hi> <start> <end> -> <0|1>`: the leaf walk's bounds test
  ahead of a point trace's patch or terrain clip.
- `tbuild <n> <n points> <k> <k x 3 corners> -> <down> <k x (record,
  3 vertex and 3 edge links)> <vertex count> <points> <edge count>
  <edges: origin u v w len>`: `CM_GenerateTerrainCollide` on one partition,
  each link a record's index (-1: none).
- `capsule <partition> <start> <end> <radius> <half height> <fraction> ->
  <fraction> <normal> <startsolid>`: the terrain capsule clip on what the
  client built of the partition (`<partition>` as `tbuild`'s).
- `terrpos <partition> <start> <radius> <half height> -> <0|1>`: the
  terrain position test.
- `capsuleuo <as capsule> -> <1.1's and 1.5's answer> uo <UO's>`: the cases
  of a search where UO's clip, which sums the start's distance z last,
  parts from the others'; the only kind whose clients may part.
- `tdrop <as tbuild>`: the cases of a search where the edge drop, as the
  clients store and sum it, parts from 1.1d's, which keeps the dot and
  both squared lengths and sums them x first.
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
        build=0x420030, alloc=0x432170, error=0x435AD0, cookie=0x52E7B9,
        capsule=0x420EC0, terrpos=0x4216B0, bounds=0x422E60,
    ),
    "1.5 CoDMP.exe": dict(
        findplane=0x41CF00, postest=0x41FA90, facetplane=0x41EFE0, facetplane_args=False,
        pointtrace=0x41EAD0, tri=(0x42240D, 0x422624, 0x44), pointclip=0x422C50,
        build=0x421F30, alloc=0x434370, error=0x437F70, cookie=0x5681E9,
        capsule=0x422DC0, terrpos=0x4235B0, bounds=0x424D60,
    ),
    "UO 1.51 CoDUOMP.exe": dict(
        findplane=0x41E540, postest=0x421510, facetplane=0x420A70, facetplane_args=True,
        pointtrace=0x420390, tri=(0x423EA3, 0x4240B1, 0x40), pointclip=0x4247C0,
        build=0x4239D0, alloc=0x435D70, error=0x43A020, cookie=None,
        capsule=0x424930, terrpos=0x425120, bounds=0x426820,
    ),
}
N = {"findplane": 120, "postest": 200, "facetplane": 120, "pointtrace": 120, "terrain": 300, "bounds": 300,
     "partition": 150, "capsuleuo": 12, "tdrop": 8}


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
        # the trace's check count: the edge test's `mov eax,ds:<count>`
        self.checkcount = [
            imm(t) for t in (op(e, a) for a in range(c["capsule"], c["terrpos"])) if t.startswith("mov eax,ds:")
        ][0]
        assert op(e, c["terrpos"]) == op(e, c["capsule"]).replace("edx", "esi"), self.name
        assert op(e, c["bounds"]) == "fld DWORD PTR [ecx+0xa4]", self.name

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


    def build(self, pts, tris):
        """`CM_GenerateTerrainCollide` on one partition's points and
        triangles: the partition it returns (a u16 count, the down flag at
        +2, then 0x48-byte triangle records whose last six words point at
        vertex and edge records)."""
        e = self.e
        e.mem.clear()
        e.reset()
        pp = e.put_f32s([x for p in pts for x in p])
        idx = e.alloc(6 * len(tris))
        for i, t in enumerate(tris):
            for k in range(3):
                e.wu(idx + 6 * i + 2 * k, 2, t[k])
        bounds = e.alloc(24)
        h = self.hooks()

        def alloc(em):
            em.r["eax"] = em.alloc(em.r["ecx"])

        def error(em):
            raise RuntimeError("%s: Com_Error" % self.name)

        h[self.c["alloc"]] = alloc
        h[self.c["error"]] = error
        if self.c["cookie"]:
            h[self.c["cookie"]] = lambda em: None
            args, regs = [3 * len(tris), idx, len(pts), pp, bounds], {}
        else:
            # UO's takes the points in ebx
            args, regs = [3 * len(tris), idx, len(pts), bounds], {"ebx": pp}
        self.part = e.call(self.c["build"], args=args, regs=regs, hooks=h, max_steps=5_000_000)
        self.traces = 0
        return self.part

    def records(self, ntris):
        """The partition `build` made: its down flag, each triangle's record
        and the vertex and edge records it names, every pointer as the
        record's index in the order the build allocated them (-1: none)."""
        e, part = self.e, self.part
        tris, verts, edges = [], {}, {}
        for t in range(ntris):
            r = part + 4 + 0x48 * t
            links = [e.ru(r + 0x30 + 4 * k, 4) for k in range(6)]
            for k, a in enumerate(links):
                if a:
                    (verts if k < 3 else edges)[a] = None
            tris.append(([e.rf32(r + 4 * k) for k in range(12)], links))
        vi = {a: i for i, a in enumerate(sorted(verts))}
        ei = {a: i for i, a in enumerate(sorted(edges))}
        out = [str(e.ru(part + 2, 1))]
        for rec, links in tris:
            out += [bits(x) for x in rec]
            out += [str(vi[a] if k < 3 else ei[a]) if a else "-1" for k, a in enumerate(links)]
        out += [str(len(vi))] + [bits(e.rf32(a + 4 + 4 * k)) for a in sorted(vi) for k in range(3)]
        out += [str(len(ei))] + [bits(e.rf32(a + 4 + 4 * k)) for a in sorted(ei) for k in range(13)]
        return out

    def put_capsule(self, start, end, radius, half_height, fraction):
        """A capsule trace as `CM_BoxTrace` hands it to the terrain clip:
        the centre-shifted start and end, the delta and its squared length
        summed x last (CoDMP15.exe 0x426542-0x426566), the radius and the
        half height."""
        e = self.e
        tw = self.put_tw(start, end, fraction)
        e.wu(tw + 0xC0, 4, 0)
        d = [f32(end[k] - start[k]) for k in range(3)]
        e.wf32(tw + 0x24, f32((d[2] * d[2] + d[1] * d[1]) + d[0] * d[0]))
        e.wu(tw + 0xF4, 4, 1)
        e.wf32(tw + 0xF8, radius)
        e.wf32(tw + 0xFC, half_height)
        # a fresh check count: no record has seen this trace
        self.traces += 1
        e.wu(self.checkcount, 4, self.traces)
        return tw

    def capsule(self, start, end, radius, half_height, fraction):
        """The terrain capsule clip on the partition `build` made: the
        fraction, normal and startsolid it leaves."""
        e = self.e
        tw = self.put_capsule(start, end, radius, half_height, fraction)
        self.run(self.c["capsule"], args=[self.part], regs={"edx": tw})
        return [bits(e.rf32(tw + 0xC4))] + [bits(e.rf32(tw + 0xD4 + 4 * k)) for k in range(3)] + [
            str(e.ru(tw + 0xF3, 1))
        ]

    def terrpos(self, start, radius, half_height):
        """The terrain position test on the partition `build` made."""
        tw = self.put_capsule(start, start, radius, half_height, 1.0)
        return [str(self.run(self.c["terrpos"], args=[self.part], regs={"esi": tw}))]

    def bounds(self, lo, hi, start, end):
        """The leaf walk's bounds test ahead of a point trace's patch or
        terrain clip: the box `lo..hi` against the segment's bounds and its
        three cross axes."""
        e = self.e
        e.mem.clear()
        tw = self.put_tw(start, end)
        for k in range(3):
            e.wf32(tw + 0xA4 + 4 * k, min(start[k], end[k]))
            e.wf32(tw + 0xB0 + 4 * k, max(start[k], end[k]))
        lo_at, hi_at = e.put_f32s(lo), e.put_f32s(hi)
        return [str(self.run(self.c["bounds"], regs={"ecx": tw, "esi": lo_at, "edx": hi_at}))]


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


def gen_partition():
    """A terrain partition: a bumpy or flat grid of one to three quads a
    side, split either way per quad, its winding flipped now and then so
    it faces down; or a quad one of whose triangles is a sliver whose area
    sits a hair either side of the edge drop's coplanarity bound."""
    o = [rnd(-3000, 3000), rnd(-3000, 3000), rnd(-500, 500)]
    if random.random() < 0.15:
        # the sliver: (b, a, c) with c `w` off the shared edge, where
        # `|ab| w` squared is the bound times the longer edge to the far
        # corner squared
        a, b = o, [f32(o[0] + rnd(20, 200)), f32(o[1] + rnd(-50, 50)), f32(o[2] + rnd(-30, 30))]
        opp = [f32(o[0] + rnd(-50, 150)), f32(o[1] + rnd(30, 120)), f32(o[2] + rnd(-20, 20))]
        ab = [b[k] - a[k] for k in range(3)]
        n_ab = dot(ab, ab) ** 0.5
        side = norm(cross(ab, [0.0, 0.0, 1.0]))
        far = max(sum((opp[k] - a[k]) ** 2 for k in range(3)), sum((opp[k] - b[k]) ** 2 for k in range(3)))
        w = (far * 6.4e-9) ** 0.5 / n_ab * random.uniform(0.98, 1.02) * random.choice([1, -1])
        t = random.uniform(0.2, 0.8)
        c = [f32(a[k] + t * ab[k] + w * side[k] + random.uniform(-1, 1) * w * 0.1 * (k == 2)) for k in range(3)]
        return [a, b, opp, c], [[0, 1, 2], [1, 0, 3]]
    n = random.choice([1, 1, 2, 2, 3])
    size = random.choice([32.0, 64.0, rnd(8, 200)])
    flat = random.random() < 0.2
    bump = 0.0 if flat else size * random.choice([0.05, 0.3, 0.8])
    pts = []
    for y in range(n + 1):
        for x in range(n + 1):
            pts.append([f32(o[0] + x * size), f32(o[1] + y * size), f32(o[2] + rnd(-bump, bump))])
    tris = []
    for y in range(n):
        for x in range(n):
            i = y * (n + 1) + x
            if random.random() < 0.5:
                tris += [[i, i + n + 1, i + n + 2], [i, i + n + 2, i + 1]]
            else:
                tris += [[i, i + n + 1, i + 1], [i + 1, i + n + 1, i + n + 2]]
    if random.random() < 0.2:
        tris = [[a, c, b] for a, b, c in tris]
    if random.random() < 0.1:
        # a corner moved onto its neighbour: two triangles of no area,
        # whose records the build writes all the same
        pts[1] = list(pts[0])
    return pts, tris


def gen_tilted():
    """One quad far from the origin, tilted by a hair: its normal's x and y
    products with a point are many binades under z's, so a three-term sum
    of them rounds, and in another place for another order."""
    o = [rnd(-3000, 3000), rnd(-3000, 3000), rnd(-500, 500)]
    size = rnd(16, 200)
    tilt = size * random.choice([1e-3, 1e-4, 1e-5])
    pts = [[f32(o[0] + x * size), f32(o[1] + y * size), f32(o[2] + rnd(-tilt, tilt))]
           for y in range(2) for x in range(2)]
    return pts, [[0, 2, 3], [0, 3, 1]]


COPLANAR_EPS = f32(6.4e-9)


def edge_drops(pts):
    """Whether the second triangle of `[a, b, opp, c]`'s quad `(0 1 2)
    (1 0 3)` drops the shared edge, the clients' way and 1.1d's, with the
    sums in doubles: the differences and the normal stored; the clients'
    dot and both squared lengths summed x last and stored, 1.1d's summed x
    first and kept; 1.1d takes the larger length off the stored first."""
    pa, pb, po, pc = pts[1], pts[0], pts[2], pts[3]
    sub = lambda p, q: [f32(p[k] - q[k]) for k in range(3)]
    x_last = lambda u, v: (u[2] * v[2] + u[1] * v[1]) + u[0] * v[0]
    x_first = lambda u, v: (u[0] * v[0] + u[1] * v[1]) + u[2] * v[2]
    d0, d1, d2 = sub(pa, pc), sub(pb, pc), sub(po, pc)
    n = [f32(x) for x in cross(d1, d0)]
    m1, m2 = (f32(x_last(e, e)) for e in (sub(po, pa), sub(po, pb)))
    clients = 0 < f32(x_last(n, d2)) and x_last(n, n) < max(m1, m2) * COPLANAR_EPS
    e1, e2 = ([po[k] - p[k] for k in range(3)] for p in (pa, pb))
    m1, m2 = x_first(e1, e1), x_first(e2, e2)
    m = m1 if f32(m1) > m2 else m2
    linux = 0 < x_first(n, d2) and m * COPLANAR_EPS > x_first(n, n)
    return clients, linux


def gen_drop(rng):
    """A sliver quad whose edge drop the clients and 1.1d decide apart, or
    None: the far corner put where the coplanarity bound meets the sliver's
    normal, then stepped a float step at a time across it, where the
    clients' stored squared length rounds the bound to the other side."""
    o = [f32(rng.uniform(-60, 60)) for _ in range(3)]
    length = rng.uniform(40, 200)
    a = o
    b = [f32(o[0] + length), f32(o[1] + rng.uniform(-20, 20)), f32(o[2] + rng.uniform(-10, 10))]
    t = rng.uniform(0.2, 0.8)
    w = rng.uniform(1e-4, 1e-3) * rng.choice([1, -1])
    c = [f32(a[k] + t * (b[k] - a[k]) + (w if k == 1 else 0.0)) for k in range(3)]
    n = [f32(x) for x in cross([f32(a[k] - c[k]) for k in range(3)], [f32(b[k] - c[k]) for k in range(3)])]
    n_sq = dot(n, n)
    if n_sq == 0:
        return None
    for side in (1, -1):
        y = a[1] + side * (n_sq / COPLANAR_EPS) ** 0.5
        opp = [f32(a[0] + t * (b[0] - a[0]) + rng.uniform(-0.3, 0.3) * length), f32(y), f32(o[2] + rng.uniform(-5, 5))]
        for _ in range(4):
            far = max(sum((opp[k] - p[k]) ** 2 for k in range(3)) for p in (a, b))
            opp[1] = f32(a[1] + (opp[1] - a[1]) * (n_sq / (COPLANAR_EPS * far)) ** 0.5)
        y = struct.unpack("<i", struct.pack("<f", opp[1]))[0]
        for k in range(-300, 301):
            q = [opp[0], struct.unpack("<f", struct.pack("<i", y + k))[0], opp[2]]
            pts = [a, b, q, c]
            clients, linux = edge_drops(pts)
            if clients != linux:
                return pts
    return None


def orders_part(planes, start, end, radius, half):
    """Whether the start's distance to one of `planes`, summed x last and
    z last, rounds the stored distance between start and end apart where
    the start is at or past the pad: a cheap model of the clip's front arm
    that picks the cases worth running."""
    hr = half - radius
    s, e = list(start), list(end)
    s[2], e[2] = f32(s[2] - hr), f32(e[2] - hr)
    re = f32(radius + 0.125)
    for n0, n1, n2, d in planes:
        de = ((n2 * e[2] + n1 * e[1]) + n0 * e[0]) - d
        dx = ((n2 * s[2] + n1 * s[1]) + n0 * s[0]) - d
        dz = ((n1 * s[1] + n0 * s[0]) + n2 * s[2]) - d
        if f32(dx - de) != f32(dz - de) and f32(dx - de) > 0 and f32(dx) >= re:
            return True
    return False


def gen_slide(pts, tris):
    """A capsule sliding along the face at its pad, the start's distance a
    hair over the padded radius and the end's a hair under: the distance
    between them is a few float steps of the coordinates, so the order the
    start's distance is summed in can round it either way."""
    radius, half = capsule_shape()
    q, n = near_point(pts, tris)
    r = radius + 0.125
    a = [q[k] + n[k] * (r + random.uniform(0, 4e-4)) for k in range(3)]
    d = norm(cross(n, unit()))
    length = random.uniform(1, 60)
    b = [a[k] + d[k] * length - n[k] * random.uniform(0, 4e-4) for k in range(3)]
    down = n[2] < 0
    return sphere_to_centre(a, radius, half, down), sphere_to_centre(b, radius, half, down), radius, half, 1.0


def tri_normal(p0, p1, p2):
    e1 = [p1[k] - p0[k] for k in range(3)]
    e2 = [p2[k] - p0[k] for k in range(3)]
    return norm(cross(e2, e1))


def near_point(pts, tris):
    """A point on one of the triangles a hair off an edge, a corner or
    inside, and that triangle's unit normal."""
    while True:
        p0, p1, p2 = (pts[i] for i in random.choice(tris))
        if dot(*[cross([p2[k] - p0[k] for k in range(3)], [p1[k] - p0[k] for k in range(3)])] * 2) > 0:
            break
    edge = random.choice(["a0", "b0", "ab1", "corner", "in", "out"])
    eps = random.choice([1e-2, 1e-4, 1e-6]) * random.uniform(-1, 1)
    a, b = random.uniform(0, 1), random.uniform(0, 1)
    if a + b > 1:
        a, b = 1 - a, 1 - b
    if edge == "a0":
        a = eps
    elif edge == "b0":
        b = eps
    elif edge == "ab1":
        b = 1 - a + eps
    elif edge == "corner":
        a, b = random.choice([(eps, eps), (1 + eps, eps), (eps, 1 + eps)])
    elif edge == "out":
        a, b = random.uniform(-0.5, 1.5), random.uniform(-0.5, 1.5)
    q = [p0[k] + a * (p1[k] - p0[k]) + b * (p2[k] - p0[k]) for k in range(3)]
    return q, tri_normal(p0, p1, p2)


def capsule_shape():
    radius = random.choice([15.0, 15.0, rnd(1, 20)])
    half = random.choice([35.0, 25.0, 15.0, f32(radius + rnd(0, 30))])
    return radius, max(half, radius)


def sphere_to_centre(q, radius, half, down):
    """The box centre whose near sphere is at `q`: the lower sphere sits
    `half - radius` under the centre, the upper one over it."""
    hr = half - radius
    return [f32(q[0]), f32(q[1]), f32(q[2] - hr if down else q[2] + hr)]


def gen_capsule(pts, tris):
    """A capsule swept onto the partition: its near sphere from over the
    face down onto a point by an edge or a corner, along it, or from under
    the face where the deep arm reads the axis."""
    radius, half = capsule_shape()
    q, n = near_point(pts, tris)
    down = n[2] < 0
    kind = random.choice(["fall", "fall", "slide", "deep", "graze"])
    r = radius + 0.125
    if kind == "deep":
        a = [q[k] - n[k] * random.uniform(r * 0.9, r + 2 * (half - radius) + 1) for k in range(3)]
        b = [a[k] + random.uniform(-4, 4) for k in range(3)]
    elif kind == "slide":
        a = [q[k] + n[k] * random.uniform(r - 0.05, r + 0.5) for k in range(3)]
        d = norm(cross(n, unit()))
        b = [a[k] + d[k] * random.uniform(1, 60) - n[k] * random.uniform(0, 1) for k in range(3)]
    else:
        up = random.uniform(r + 0.01, r + 60)
        down_by = random.uniform(-r, 30)
        side = norm(cross(n, unit())) if kind == "graze" else [0.0, 0.0, 0.0]
        off = random.uniform(r - 0.5, r + 0.5) if kind == "graze" else 0.0
        a = [q[k] + n[k] * up + side[k] * off for k in range(3)]
        b = [q[k] - n[k] * down_by + side[k] * off for k in range(3)]
    fraction = random.choice([1.0, 1.0, rnd(0.05, 1)])
    return (sphere_to_centre(a, radius, half, down), sphere_to_centre(b, radius, half, down), radius, half,
            fraction)


def gen_terrpos(pts, tris):
    """A capsule resting with its near sphere a hair over, on or under the
    face near an edge or a corner, or sunk under it on the axis."""
    radius, half = capsule_shape()
    q, n = near_point(pts, tris)
    if random.random() < 0.3:
        depth = random.uniform(radius * 0.9, radius + 2 * (half - radius) + 1)
    else:
        depth = -radius + random.choice([1e-2, 1e-4, 1e-6, 1.0]) * random.uniform(-1, 1)
    c = [q[k] - n[k] * depth for k in range(3)]
    return sphere_to_centre(c, radius, half, n[2] < 0), radius, half


def gen_bounds():
    """A box and a segment that passes a hair off one of its edges, so a
    cross axis nearly separates them, at coordinates whose sums need more
    than a float's bits."""
    c = [rnd(-4000, 4000) for _ in range(3)]
    half = [rnd(0.5, 300) for _ in range(3)]
    lo = [f32(c[k] - half[k]) for k in range(3)]
    hi = [f32(c[k] + half[k]) for k in range(3)]
    ax = random.randrange(3)
    q = [random.choice([lo[k], hi[k]]) for k in range(3)]
    q[ax] = random.uniform(lo[ax], hi[ax])
    d = unit()
    out = [(1.0 if q[k] == hi[k] else -1.0) * (k != ax) for k in range(3)]
    eps = random.choice([1e-2, 1e-4, 1e-5]) * random.uniform(-1, 1)
    t1, t2 = rnd(1, 200), rnd(1, 200)
    start = [f32(q[k] - t1 * d[k] + eps * out[k]) for k in range(3)]
    end = [f32(q[k] + t2 * d[k] + eps * out[k]) for k in range(3)]
    return lo, hi, start, end


def fmt_part(pts, tris):
    return "%d %s %d %s" % (len(pts), fmt([x for p in pts for x in p]), len(tris),
                            " ".join(str(i) for t in tris for i in t))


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
    for _ in range(N["bounds"]):
        lo, hi, start, end = gen_bounds()
        got = [c.bounds(lo, hi, start, end) for c in clients]
        lines.append(("bounds %s" % fmt(lo + hi + start + end), got))
    for _ in range(N["partition"]):
        pts, tris = gen_partition()
        for c in clients:
            c.build(pts, tris)
        part = fmt_part(pts, tris)
        lines.append(("tbuild %s" % part, [c.records(len(tris)) for c in clients]))
        for _ in range(4):
            start, end, radius, half, fraction = gen_capsule(pts, tris)
            got = [c.capsule(start, end, radius, half, fraction) for c in clients]
            lines.append(("capsule %s %s" % (part, fmt(start + end + [radius, half, fraction])), got))
        for _ in range(3):
            start, radius, half = gen_terrpos(pts, tris)
            got = [c.terrpos(start, radius, half) for c in clients]
            lines.append(("terrpos %s %s" % (part, fmt(start + [radius, half])), got))
    # UO's client sums the clip's start distance z last, 1.1's and 1.5's
    # x last: slides at the pad of partitions far from the origin, kept
    # where UO's answer parts from theirs
    uo = [i for i, c in enumerate(clients) if c.name.startswith("UO")]
    found, tries = 0, 0
    while uo and found < N["capsuleuo"] and tries < 400000:
        pts, tris = gen_tilted()
        for c in clients:
            c.build(pts, tris)
        e = clients[0].e
        planes = [[e.rf32(clients[0].part + 4 + 0x48 * t + 4 * k) for k in range(4)] for t in range(len(tris))]
        for _ in range(2000):
            tries += 1
            start, end, radius, half, fraction = gen_slide(pts, tris)
            if not orders_part(planes, start, end, radius, half):
                continue
            got = [c.capsule(start, end, radius, half, fraction) for c in clients]
            rest = [g for i, g in enumerate(got) if i not in uo]
            if got[uo[0]] != rest[0] and all(g == rest[0] for g in rest):
                found += 1
                case = "capsuleuo %s %s" % (fmt_part(pts, tris), fmt(start + end + [radius, half, fraction]))
                lines.append((case, [rest[0] + ["uo"] + got[uo[0]]] * len(clients)))
    # the edge drop where the clients' stores part from 1.1d's sums, half
    # of each way
    rng = random.Random(1202)
    want = {True: N["tdrop"] // 2, False: N["tdrop"] // 2}
    while any(want.values()):
        pts = gen_drop(rng)
        if pts is None or not want[edge_drops(pts)[0]]:
            continue
        want[edge_drops(pts)[0]] -= 1
        tris = [[0, 1, 2], [1, 0, 3]]
        for c in clients:
            c.build(pts, tris)
        lines.append(("tdrop %s" % fmt_part(pts, tris), [c.records(len(tris)) for c in clients]))
    for case, got in lines:
        for c, g in zip(clients[1:], got[1:]):
            if g != got[0]:
                raise SystemExit("%s and %s part on %s: %s, %s" % (clients[0].name, c.name, case, got[0], g))
        print(" ".join(case.split()), "->", " ".join(got[0]))


if __name__ == "__main__":
    main()
