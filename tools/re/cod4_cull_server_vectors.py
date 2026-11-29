#!/usr/bin/env python3
"""Runs the `CM_CullBox` cod4_lnxded 1.7 inlines at the head of its AABB
trace walk (`tcull`, 0x811673a) and its position walk (`pcull`, 0x811546a)
in tools/re/x87emu.py at the server's 64-bit precision and again at 53 bits
(cod4-collision.md 3.3). The node is a tree leaf naming a partition with
nothing in it, so the walk returns at once either way; whether it stamped
the partition is whether the cull let the node through. A line is

    <kind> mid half_sweep half_sweep_abs half_box origin half cross -> culled

floats as f32 bits in hex, `cross` 1 when trace work +0x85 is clear (the
cross axes are tested), `culled` 0 or 1, then after a `|` the 53-bit
answer where that differs. A `pcull` case's sweep is the residue a
position test's set-up leaves (`end + off` less the stored `start + off`),
a `tcull` case's a sweep. Most nodes are put on or a few ulps off one of
the cull's bounds, an axis or a cross axis. Cases are kept for each new
compare outcome, then `EXTRA` more, every case the two precisions answer
apart and every case vcod's CoD2 cull with unstored bounds answers apart.
`N=<cases>` (10000) per kind.

    python3 -I tools/re/cod4_cull_server_vectors.py <server>/cod4_lnxded \\
        > crates/cod4/tests/fixtures/clip/cull-1.7-server.txt
"""
import math
import os
import random
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from x87emu import Emu, f32  # noqa: E402

PARTITIONS = 0x889DEB8
WALKS = {"tcull": 0x811673A, "pcull": 0x811546A}
EXTRA = 80
TRIES = int(os.environ.get("N", "10000"))


def bits(x):
    return "%08x" % struct.unpack("<I", struct.pack("<f", x))[0]


def ulps(x, k):
    for _ in range(abs(k)):
        x = f32(math.nextafter(x, math.inf if k > 0 else -math.inf))
    return x


def coord(k):
    p = random.random()
    if p < 0.3:
        return float(random.randint(-k, k))
    return f32(random.uniform(-k, k))


def sweep(kind):
    if kind == "pcull":
        # `end + off` kept less the stored `start + off`: under an ulp of
        # the start, halved
        hd = []
        for _ in range(3):
            s = coord(2000)
            hd.append(0.0 if random.random() < 0.3 else
                      f32(random.choice((-1, 1)) * random.randint(1, 3) * 2.0 ** (math.frexp(s or 1)[1] - 26)))
        return hd
    hd = [f32(random.uniform(-60, 60)) for _ in range(3)]
    if random.random() < 0.3:
        hd[random.randrange(3)] = 0.0
    return hd


def generate(kind):
    mid = [coord(2000) for _ in range(3)]
    hd = sweep(kind)
    ha = [abs(x) for x in hd]
    hb = random.choice(([15.0, 15.0, 35.0], [4.0, 4.0, 4.0], [0.0, 0.0, 0.0],
                        [f32(random.uniform(0.5, 20)) for _ in range(3)]))
    half = [f32(random.uniform(1, 400)) for _ in range(3)]
    if random.random() < 0.5:  # bits the sum with the box's half has to round
        half = [f32(h + 2.0 ** -18 * random.randint(1, 7)) for h in half]
    origin = [f32(mid[k] + random.uniform(-1, 1) * (half[k] + hb[k] + ha[k])) for k in range(3)]
    p = random.random()
    if p < 0.4:  # an axis on its bound
        k = random.randrange(3)
        reach = f32(half[k] + hb[k] + ha[k])
        origin[k] = f32(mid[k] - random.choice((-1, 1)) * ulps(reach, random.choice((0, 0, -1, 1, 2))))
    elif p < 0.8:  # a cross axis on its bound: (i, j) the axes it pairs
        i, j = random.choice(((1, 2), (2, 0), (0, 1)))
        d = [mid[k] - origin[k] for k in range(3)]
        c = abs(hd[i] * d[j] - hd[j] * d[i])
        e_j = half[j] + hb[j]
        if ha[i] > 0:
            e_i = (c - ha[j] * e_j) / ha[i]
            if e_i > hb[i] + 1:
                half[i] = ulps(f32(e_i - hb[i]), random.choice((0, 0, -1, 1, -2, 2)))
    cross = 1 if random.random() < 0.85 else 0
    return mid, hd, ha, hb, origin, half, cross


def run(e, kind, case):
    mid, hd, ha, hb, origin, half, cross = case
    tw = e.alloc(0x100)
    for k in range(3):
        e.wf32(tw + 0x38 + 4 * k, mid[k])
        e.wf32(tw + 0x44 + 4 * k, hd[k])
        e.wf32(tw + 0x50 + 4 * k, ha[k])
        e.wf32(tw + 0x5C + 4 * k, hb[k])
    e.wu(tw + 0x85, 1, 0 if cross else 1)
    e.wu(tw + 0xA0, 4, 1)
    slots = e.alloc(4)
    e.wu(tw + 0xA4, 4, slots)
    node = e.alloc(0x20)
    for k in range(3):
        e.wf32(node + 4 * k, origin[k])
        e.wf32(node + 0xC + 4 * k, half[k])
    part = e.alloc(0xC)
    e.wu(PARTITIONS, 4, part)
    tr = e.alloc(0x40)
    e.call(WALKS[kind], regs={"eax": tw, "edx": node, "ecx": tr})
    return "%d" % (1 - e.ru(slots, 4))


def cod2_form(case):
    """vcod's CoD2 cull with the server's bounds unstored: `d` and `e`
    rounded to floats, each bound and product summed in doubles."""
    mid, hd, ha, hb, origin, half, cross = case
    d = [f32(mid[k] - origin[k]) for k in range(3)]
    e = [f32(half[k] + hb[k]) for k in range(3)]
    if any(e[k] + ha[k] < abs(d[k]) for k in range(3)):
        return "1"
    if not cross:
        return "0"
    x = lambda a, b, c, e2: abs(f32(a * b - c * e2))  # noqa: E731
    return "1" if (e[2] * ha[1] + e[1] * ha[2] < x(hd[1], d[2], hd[2], d[1])
                   or e[0] * ha[2] + e[2] * ha[0] < x(hd[2], d[0], hd[0], d[2])
                   or e[1] * ha[0] + e[0] * ha[1] < x(hd[0], d[1], hd[1], d[0])) else "0"


def main():
    e = Emu(sys.argv[1], sym=True, prec=64)
    random.seed(23)
    print("# cod4_lnxded 1.7's CM_CullBox at the head of its AABB trace walk (tcull)")
    print("# and position walk (pcull), run by tools/re/x87emu.py at 64 bits on")
    print("# generated nodes (tools/re/cod4_cull_server_vectors.py); a line is the")
    print("# trace work's values, the node and whether it was culled, floats as f32")
    print("# bits, then after a `|` the answer at 53 bits where that differs")
    for kind in WALKS:
        seen, extra, parted, culled, cod2 = set(), 0, 0, 0, 0
        for _ in range(TRIES):
            case = generate(kind)
            e.reset()
            e.shadow.clear()
            e.labels.clear()
            out = run(e, kind, case)
            new = set(e.rels) - seen
            seen |= set(e.rels)
            e.reset()
            Emu.prec = 53
            again = run(e, kind, case)
            Emu.prec = 64
            mid, hd, ha, hb, origin, half, cross = case
            text = "%s %s %d -> %s" % (kind, " ".join(bits(x) for g in (mid, hd, ha, hb, origin, half)
                                                    for x in g), cross, out)
            keep = bool(new)
            if again != out:
                text += " | " + again
                parted += 1
                keep = True
            if cod2_form(case) != out:
                cod2 += 1
                keep = True
            if not keep and extra < EXTRA:
                keep = True
                extra += 1
            if keep:
                culled += out == "1"
                print(text)
        print("# %s: %d cases, %d compare outcomes, %d kept culled, %d part at 53 bits,"
              " %d from the CoD2 form" % (kind, TRIES, len(seen), culled, parted, cod2))


if __name__ == "__main__":
    main()
