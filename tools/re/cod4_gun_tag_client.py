#!/usr/bin/env python3
"""Runs iw3mp.exe 1.7's CG_DObjGetWorldTagMatrix (0x434070) for a mounted
gun's `tag_weapon` in x87emu on the `case` lines of a vectors file, and the
barrel's angle lerp (0x432be0) on its `lerp` lines, and rewrites its `out`
lines (cod4-gsc.md 9.2.3.3).

0x434070 runs as is at the client's 53 bits with the skeleton build it
calls (0x4352e0): the current-frame test (0x45b6b0), the bones the tag
needs (0x57de10), the turret's control tags (0x446d40, 0x446810, 0x580910,
AnglesToQuat 0x580a40), the root about the view origin (0x4468b0,
AnglesToAxis 0x5635c0, AxisToQuat 0x562980), DObjCalcAnim with no tree
(0x5875f0) and DObjCalcSkel (0x580190, 0x57f550, 0x57fbd0). The DObj and
its one xmodel are built from the `bone` lines. Hooked: the bone lookup
(0x57f2b0, by name off the bone lines), the lock's
InterlockedCompareExchange (the import at 0x691154), `_chkstk` and the
CRT's sqrt and floorf.

    tools/re/cod4_gun_tag_client.py <iw3mp.exe> <vectors file>
"""
import math
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from x87emu import Emu  # noqa: E402

VIEW = 0x797648  # cg.refdef.vieworg
FRAC = 0x794458  # cg.frameInterpolation
IMPORT_CAS = 0x691154
FAKE_CAS = 0x7FFE0000
ET_MG42 = 11


def fb(h):
    return struct.unpack("<f", struct.pack("<I", int(h, 16)))[0]


def bf(x):
    return "%08x" % struct.unpack("<I", struct.pack("<f", x))[0]


def sqrt(e):
    e.st[0] = math.sqrt(e.st[0])


def chkstk(e):
    ret = e.pop()
    e.r["esp"] = (e.r["esp"] - e.r["eax"]) & 0xFFFFFFFF
    e.push(ret)


def cas(e):
    # InterlockedCompareExchange(dest, exchange, comparand), stdcall
    ret = e.pop()
    dest, exch, cmp = (e.ru(e.r["esp"] + 4 * k, 4) for k in range(3))
    old = e.ru(dest, 4)
    if old == cmp:
        e.wu(dest, 4, exch)
    e.r["eax"] = old
    e.r["esp"] += 12
    e.push(ret)


def floorf(e):
    e.st.insert(0, float(math.floor(e.rf32(e.r["esp"] + 4))))


def run(exe, roots, bones, case):
    e = Emu(exe)
    names = {b["name"]: i for i, b in bones.items()}
    n = roots + len(bones)
    # the xmodel: bone counts, parent offsets, quats, translations
    model = e.alloc(0x100)
    e.wu(model + 4, 1, n)
    e.wu(model + 5, 1, roots)
    parents = e.alloc(n)
    quats = e.alloc(8 * n)
    trans = e.alloc(12 * n)
    for i, b in bones.items():
        k = i - roots
        e.wu(parents + k, 1, i - b["parent"])
        for c, q in enumerate(b["quat"]):
            e.wu(quats + 8 * k + 2 * c, 2, q)
        for c, t in enumerate(b["trans"]):
            e.wf32(trans + 12 * k + 4 * c, t)
    e.wu(model + 0xC, 4, parents)
    e.wu(model + 0x10, 4, quats)
    e.wu(model + 0x14, 4, trans)
    # the DObj: no tree, one model on no parent bone, its skeleton current
    # for no bone this frame
    dobj = e.alloc(0x100)
    models = e.alloc(8)
    e.wu(models, 4, model)
    e.wu(models + 4, 1, 0xFF)
    e.wu(dobj + 9, 1, 1)
    e.wu(dobj + 0xA, 1, n)
    e.wu(dobj + 0x48, 4, e.alloc(0x20 * n))
    e.wu(dobj + 0x60, 4, models)
    # the gun's pose: its type, origin, angles and barrel, no player on it,
    # its three control tags
    cpose = e.alloc(0x200)
    e.wu(cpose + 2, 1, ET_MG42)
    for i, v in enumerate(case["gun"] + case["angles"]):
        e.wf32(cpose + 0x1C + 4 * i, v)
    for i, v in enumerate(case["barrel"]):
        e.wf32(cpose + 0x40 + 4 * i, v)
    for k, tag in enumerate(("tag_aim", "tag_aim_animated", "tag_flash")):
        e.wu(cpose + 0x4D + k, 1, names[tag])
    for i, v in enumerate(case["view"]):
        e.wf32(VIEW + 4 * i, v)
    e.wu(IMPORT_CAS, 4, FAKE_CAS)

    def bone_index(e_):
        out = e.ru(e.r["esp"] + 8, 4)
        e.wu(out, 1, names["tag_weapon"])
        e.r["eax"] = 1

    hooks = {
        0x57F2B0: bone_index, FAKE_CAS: cas, 0x684A10: chkstk, 0x68AEC0: sqrt,
    }
    axis, origin = e.alloc(0x24), e.alloc(12)
    ok = e.call(0x434070, args=[cpose, dobj, origin], regs={"ecx": 0, "edi": axis},
                hooks=hooks, max_steps=400000)
    assert ok == 1
    return "origin %s axis %s" % (
        " ".join(bf(e.rf32(origin + 4 * i)) for i in range(3)),
        " ".join(bf(e.rf32(axis + 4 * i)) for i in range(9)))


def lerp(exe, a, b, frac):
    """0x432be0's pitch on a gun nobody on this client uses: the previous
    state's angle at cent+0xb0, the current one at cent+0x120, the frame's
    fraction; the bone lookups and the goal weight hooked."""
    e = Emu(exe)
    cent = e.alloc(0x200)
    e.wf32(cent + 0xB0, a)
    e.wf32(cent + 0x120, b)
    e.wf32(FRAC, frac)
    hooks = {0x57F2B0: lambda e_: None, 0x5847F0: lambda e_: None, 0x401020: floorf}
    e.call(0x432BE0, regs={"esi": cent, "edi": 0}, hooks=hooks)
    return "barrel %s" % bf(e.rf32(cent + 0x40))


def main(exe, path):
    lines = [l for l in open(path).read().splitlines() if not l.startswith("out ")]
    roots, bones, outs = 0, {}, []
    for l in lines:
        p = l.split()
        if not p or p[0].startswith("#"):
            continue
        if p[0] == "roots":
            roots = int(p[1])
        elif p[0] == "bone":
            bones[int(p[1])] = {
                "name": p[2], "parent": int(p[3]),
                "quat": [int(x) for x in p[4:8]], "trans": [fb(x) for x in p[8:11]],
            }
        elif p[0] == "case":
            c = {}
            for key, at in (("gun", 2), ("angles", 6), ("barrel", 10), ("view", 14)):
                assert p[at] == key, l
                c[key] = [fb(x) for x in p[at + 1:at + 4]]
            outs.append("out %s %s" % (p[1], run(exe, roots, bones, c)))
        elif p[0] == "lerp":
            outs.append("out %s %s" % (p[1], lerp(exe, fb(p[2]), fb(p[3]), fb(p[4]))))
    open(path, "w").write("\n".join(lines + outs) + "\n")
    print("\n".join(outs))


if __name__ == "__main__":
    main(*sys.argv[1:])
