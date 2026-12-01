#!/usr/bin/env python3
"""Runs iw3mp.exe 1.7's ODE triangle cull and its cylinder against a
partition's triangles (cod4-gsc.md 3.6.6, 3.6.11) in tools/re/x87emu.py
on generated inputs and writes one line per case, every float as its f32
bits in hex.

    python3 -I tools/re/cod4_ode_tri_vectors.py <install>/iw3mp.exe \
        > crates/cod4/tests/fixtures/clip/ode-tris-1.7-client.txt

Lines:

- `cull t0 t1 t2 centre radius -> ret nx ny nz d`: 0x596c70 on the
  triangle `(t0, t1, t2)` and the sphere; the plane it wrote, zero when
  it returned 0 before writing one.
- `rad a b -> r`: 0x5616f0 on `a` and `b` (eax and the stack), then
  0x401050's root of it: the world collider's cull radius (0x5a88cf).
- `cyl axis narrow centre col0 col1 col2 radius half body cull surface
  max tris... -> n contacts...`: 0x5a17c0 on a class 13 context (+4 the
  axis, 1-based; +0xa4 the narrow byte; +0x38 the centre; +0x44 the
  rotation's columns; +0x8c and +0x90 the radius; +0x94 the half height;
  +0x98 the body's position; +0x30 the cull radius) and the triangles
  (nine floats each), the list's room `max`; then each contact the list
  holds: position, normal, depth and surface flags.

Cases are kept for each new path: through the cull, its compares; through
the cylinder, which of the cull's exits and which contact arms ran.
"""
import math
import os
import random
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from x87emu import Emu, f32  # noqa: E402

CULL, RADIUS, CYL_TRIS = 0x596C70, 0x5616F0, 0x5A17C0
CRT_SQRT = 0x68AEC0  # 0x401050's root: fsqrt at 53 bits
# 0x5a0f70's arms by the best axis, and where the cull leaves 0x5a17c0's loop.
ARMS = {0x5A02B0: "side", 0x5A09A0: "cap", 0x59F460: "axis", 0x5A0EF0: "edge", 0x5A1171: "corner",
        0x5A0740: "rim", 0x5A0FC0: "behind", 0x596F92: "box", 0x597049: "plane", 0x5970D7: "e0",
        0x597157: "e1", 0x5971E3: "e2"}
KEEP_CULL, KEEP_ARMS, KEEP_OTHER, TRIES = 60, 12, 4, int(os.environ.get("TRIES", 6000))


def bits(x):
    return "%08x" % struct.unpack("<I", struct.pack("<f", x))[0]


def sqrt_hook(e):
    e.st[0] = math.sqrt(float(e.st[0]))


def memmove_hook(e):
    """The CRT's memmove (0x6702b0) and memcpy (0x67cbc0): `(dst, src, n)`."""
    esp = e.r["esp"]
    dst, src, n = (e.ru(esp + 4 * k, 4) for k in (1, 2, 3))
    e.write(dst, e.read(src, n))
    e.r["eax"] = dst


HOOKS = {CRT_SQRT: sqrt_hook, 0x6702B0: memmove_hook, 0x67CBC0: memmove_hook}


class Tracer(Emu):
    """Notes which of `ARMS` a run reached."""

    def step(self, pc, mn, ops, nxt):
        if pc in ARMS:
            self.arms.add(ARMS[pc])
        return super().step(pc, mn, ops, nxt)


def coord(k):
    return float(random.randint(-k, k)) if random.random() < 0.2 else f32(random.uniform(-k, k))


def vec(k):
    return [coord(k) for _ in range(3)]


def add(a, b):
    return [f32(x + y) for x, y in zip(a, b)]


def scale(a, s):
    return [f32(x * s) for x in a]


def unit(a):
    n = math.sqrt(sum(x * x for x in a)) or 1.0
    return [f32(x / n) for x in a]


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def frame():
    """Three orthonormal columns, now and then the identity's."""
    if random.random() < 0.15:
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    x = unit(vec(10))
    y = unit(cross(x, vec(10)))
    return [x, y, unit(cross(x, y))]


def near_tri(c, reach):
    """A triangle round `c`, often crossing it, now and then flat."""
    k = max(2, int(reach * 2))
    base = add(c, scale(unit(vec(10)), random.uniform(0, reach * 1.3)))
    t = [add(base, vec(k)) for _ in range(3)]
    if random.random() < 0.2:
        for v in t[1:]:
            v[2] = t[0][2]
    return t


def run_cull(e):
    r = f32(random.uniform(0.5, 40)) if random.random() < 0.8 else float(random.randint(1, 40))
    c = vec(30)
    t = near_tri(c, r)
    pt = e.put_f32s([x for v in t for x in v])
    pc = e.put_f32s(c)
    pl = e.alloc(16)
    ret = e.call(CULL, args=[pc, r, pl], regs={"edi": pt}, hooks=HOOKS)
    return t + [c, [r]], [ret] + [e.rf32(pl + 4 * i) for i in range(4)]


def run_rad(e):
    a, b = vec(40), vec(40)
    pa, pb = e.put_f32s(a), e.put_f32s(b)
    e.call(RADIUS, args=[pb], regs={"eax": pa}, hooks=HOOKS)
    x = f32(float(e.st.pop()))
    return [a, b], [f32(math.sqrt(x))]


def cyl_bounds(c, r, h):
    """The walk's box (0x5a86ed, 0x5a8370) and the cull radius off it."""
    ext = f32(max(r, h) * 1.414214015007019)
    lo = [f32(x - (ext + 1.0)) for x in c]
    hi = [f32((ext + 1.0) + x) for x in c]
    return lo, hi


def run_cyl(e):
    axis = random.randint(1, 3)
    r = f32(random.uniform(1, 12)) if random.random() < 0.8 else float(random.randint(1, 12))
    h = f32(random.uniform(1, 20)) if random.random() < 0.8 else float(random.randint(1, 20))
    c = vec(30)
    cols = frame()
    body = c if random.random() < 0.5 else add(c, vec(3))
    narrow = random.randint(0, 1)
    lo, hi = cyl_bounds(c, r, h)
    pa = e.put_f32s([f32(x - y) for x, y in zip(lo, c)])
    pb = e.put_f32s([f32(x - y) for x, y in zip(hi, c)])
    e.call(RADIUS, args=[pa], regs={"eax": pb}, hooks=HOOKS)
    cull = f32(math.sqrt(f32(float(e.st.pop()))))
    n = random.randint(1, 3)
    tris = [near_tri(c, r + h) for _ in range(n)]
    surface = random.choice([0, 0x10, 0x200000])
    room = random.choice([4, 16])

    ctx = e.alloc(0xC0)
    e.wu(ctx + 4, 4, axis)
    e.wf32(ctx + 0x30, cull)
    for i in range(3):
        e.wf32(ctx + 0x38 + 4 * i, c[i])
        e.wf32(ctx + 0x98 + 4 * i, body[i])
        for j in range(3):
            e.wf32(ctx + 0x44 + 12 * j + 4 * i, cols[j][i])
    e.wf32(ctx + 0x8C, r)
    e.wf32(ctx + 0x90, r)
    e.wf32(ctx + 0x94, h)
    e.wu(ctx + 0xA4, 1, narrow)
    verts = e.put_f32s([x for t in tris for v in t for x in v])
    idx = e.alloc(6 * n)
    for i in range(3 * n):
        e.wu(idx + 2 * i, 2, i)
    lst = e.alloc(16)
    buf = e.alloc(0x30 * room)
    e.wu(lst, 4, buf)
    e.wu(lst + 4, 4, 0)
    e.wu(lst + 8, 4, room)
    e.wu(lst + 12, 4, 0x30)
    e.call(CYL_TRIS, args=[verts, ctx, surface, lst], regs={"eax": n, "edx": idx, "ecx": idx},
           hooks=HOOKS, max_steps=2000000)
    count = e.ru(lst + 4, 4)
    outs = [count]
    for k in range(count):
        at = buf + 0x30 * k
        outs += [e.rf32(at + o) for o in (0, 4, 8, 0x10, 0x14, 0x18, 0x20)] + [e.ru(at + 0x2C, 4)]
    floats = [c] + cols + [[r, h], body, [cull]] + [v for t in tris for v in t]
    return [axis, narrow], floats, [surface, room], outs


def fmt(x):
    return bits(x) if isinstance(x, float) else "%d" % x


def main():
    e = Tracer(sys.argv[1])
    random.seed(41)
    print("# iw3mp.exe 1.7's ODE triangle cull 0x596c70, the cull radius")
    print("# 0x5616f0 and the cylinder against triangles 0x5a17c0, run by")
    print("# tools/re/x87emu.py on generated inputs")
    print("# (tools/re/cod4_ode_tri_vectors.py); floats as f32 bits")
    for _ in range(100):
        e.reset()
        ins, out = run_rad(e)
        print("rad %s -> %s" % (" ".join(bits(x) for v in ins for x in v), bits(out[0])))
    seen = {}
    for _ in range(TRIES):
        e.reset()
        e.arms = set()
        ins, out = run_cull(e)
        key = frozenset(e.arms)
        if seen.get(key, 0) >= KEEP_CULL:
            continue
        seen[key] = seen.get(key, 0) + 1
        print("cull %s -> %s" % (" ".join(bits(x) for v in ins for x in v), " ".join(fmt(x) for x in out)))
    print("# cull: %s" % sorted((sorted(k), v) for k, v in seen.items()))
    seen = {}
    for _ in range(TRIES):
        e.reset()
        e.arms = set()
        ints, floats, tail, outs = run_cyl(e)
        key = frozenset(e.arms)
        if seen.get(key, 0) >= (KEEP_ARMS if key & {"edge", "corner", "rim"} else KEEP_OTHER):
            continue
        seen[key] = seen.get(key, 0) + 1
        flat = ["%d" % i for i in ints] + [bits(x) for v in floats for x in v] + ["%d" % i for i in tail]
        print("cyl %s -> %s" % (" ".join(flat), " ".join(fmt(x) for x in outs)))
    print("# cyl: %d paths" % len(seen))
    for k, v in sorted(seen.items(), key=lambda kv: sorted(kv[0])):
        print("#   %s: %d" % (" ".join(sorted(k)), v))


if __name__ == "__main__":
    main()
