#!/usr/bin/env python3
"""Runs iw3mp.exe 1.7's CG_DObjGetWorldTagMatrix (0x434070) for a mounted
gun's `tag_weapon` in x87emu on the `case` lines of a vectors file, and the
barrel's angle lerp (0x432be0) on its `lerp` lines, the gun's anim tree
on its `seq` lines and the tag over that tree on its `treecase` lines, and
rewrites its `out` lines (cod4-gsc.md 9.2.3.3, 9.2.3.3.1).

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

A `seq` runs the gun's tree (root over node 1, the weapon's idleAnim, and
node 2, its fireAnim; the `clip` lines) frame by frame as the client does:
the step (0x583bf0) by the frame's ms times the double at 0x70af98, then
XAnimSetCompleteGoalWeight (0x5847f0) with 1, 0.1 and 1 on node 2 for a
firing frame, else node 1, both run whole: the info pool's free list is
built at 0xcc1bd18 and the infos are made (0x584360, 0x584250, 0x5840e0)
and freed (0x581910, 0x5817c0) by the binary. Hooked: the clip's model
name list (0x5812a0) and its bone remap (0x581330), which hand back a
remap built off the `clipbones` names. A `treecase` runs a `seq` to a
frame with the fire node on the clip it names, then 0x434070 with that
tree on the DObj: DObjCalcAnim walks it
(0x5872c0) and sums the clips (0x586b20, 0x587c70), with `_ftol2` hooked.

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
IMPORT_DEC = 0x691178
FAKE_DEC = 0x7FFE0010
ET_MG42 = 11
INFOS = 0xCC1BD18  # the anim info pool, 0x38 an info
REMAPS = 0x14E8A04  # the bone remaps' base, 12 bytes a step
STEP_SCALE = 0x70AF98  # the double 0.001
BLEND = 0x6B72DC  # the float 0.1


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


def dec(e):
    # InterlockedDecrement(addend), stdcall
    ret = e.pop()
    a = e.ru(e.r["esp"], 4)
    e.wu(a, 4, e.ru(a, 4) - 1)
    e.r["eax"] = e.ru(a, 4)
    e.r["esp"] += 4
    e.push(ret)


def ftol(e):
    e.r["eax"] = int(e.st.pop(0)) & 0xFFFFFFFF
    e.r["edx"] = 0


def fail(e):
    raise RuntimeError("an error print")


def clip_parts(e, clip):
    """An XAnimParts (0x58) off a `clip`'s fields and streams."""
    p = e.alloc(0x58)
    data = clip["data"]
    for off, key, size in ((4, "byte", 1), (6, "short", 2), (8, "int", 4), (10, "rbyte", 1),
                           (12, "rint", 4)):
        e.wu(p + off, 2, len(data.get(key, b"")) // size)
    e.wu(p + 14, 2, clip["frames"])
    e.wu(p + 16, 1, clip["looped"])
    for k, c in enumerate(clip["counts"]):
        e.wu(p + 18 + k, 1, c)
    e.wu(p + 32, 4, len(data.get("rshort", b"")) // 2)
    e.wu(p + 36, 4, len(data.get("index", b"")))
    e.wf32(p + 40, clip["framerate"])
    e.wf32(p + 44, clip["frequency"])
    for off, key in ((52, "byte"), (56, "short"), (60, "int"), (64, "rshort"), (68, "rbyte"),
                     (72, "rint"), (76, "index")):
        if data.get(key):
            a = e.alloc(len(data[key]))
            e.write(a, data[key])
            e.wu(p + off, 4, a)
    return p


def gun_tree(e, dobj, names, clips):
    """The gun's tree on `dobj` (0x432a40's shape) with no info yet, the
    pool's free list, and each clip's parts and remap; returns the hooks
    its calls need."""
    for i in range(32):
        e.wu(INFOS + 0x38 * i + 0xA, 2, (i + 1) % 32)
    anims = e.alloc(0xC + 8 * 3)
    e.wu(anims + 0xC, 2, 2)
    table = e.alloc(0x100)
    e.wu(REMAPS, 4, table)
    remap_of = {}
    for anim, key, idx in ((1, "idle", 1), (2, "fire", 4)):
        c = clips[key]
        parts = clip_parts(e, c)
        e.wu(anims + 0xC + 8 * anim + 4, 4, parts)
        # the remap's count of users, its bones' mask, their count and each
        # one's bone
        at = table + 12 * idx + 4
        e.wu(at - 4, 4, 0x100)
        e.wu(at + 0x10, 1, len(c["bones"]))
        for k, n in enumerate(c["bones"]):
            b = names[n]
            e.wu(at + 4 * (b >> 5), 4, e.ru(at + 4 * (b >> 5), 4) | (0x80000000 >> (b & 31)))
            e.wu(at + 0x11 + k, 1, b)
        remap_of[parts] = idx
    tree = e.alloc(8)
    e.wu(tree, 4, anims)
    e.wu(dobj, 4, tree)

    def remap(e_):
        e.r["eax"] = remap_of[e.r["ecx"]]

    e.wu(IMPORT_DEC, 4, FAKE_DEC)
    return {0x5812A0: lambda e_: None, 0x581330: remap, 0x68B360: ftol, FAKE_DEC: dec,
            0x4FCD30: fail, 0x4FD330: fail}


def frame(e, dobj, ms, fire, hooks):
    """One client frame of the gun's tree: the step, then the goal."""
    dt = struct.unpack("<f", struct.pack("<f", ms * e.rf64(STEP_SCALE)))[0]
    e.call(0x583BF0, args=[dt, 1], regs={"edi": dobj}, hooks=hooks, max_steps=400000)
    e.st.clear()
    one, blend = 1.0, e.rf32(BLEND)
    e.call(0x5847F0, args=[one, blend, one], regs={"ecx": dobj, "eax": 2 if fire else 1},
           hooks=hooks, max_steps=400000)
    e.st.clear()


def infos(e, dobj):
    """Each child of the root: its anim, time, goal time, goal weight and
    weight."""
    root = e.ru(e.ru(dobj, 4) + 4, 2)
    out, i = [], e.ru(INFOS + 0x38 * root + 0xC, 2)
    while i:
        a = INFOS + 0x38 * i
        out.append("%d:%s" % (e.ru(a + 0x10, 2), ",".join(
            bf(e.rf32(a + off)) for off in (0x18, 0x24, 0x28, 0x2C))))
        i = e.ru(a + 0xA, 2)
    return " ".join(out)


def run_seq(exe, clips, seq):
    """A `seq`'s tree after each frame."""
    e = Emu(exe)
    dobj = e.alloc(0x100)
    hooks = gun_tree(e, dobj, {}, {k: dict(c, bones=[]) for k, c in clips.items()})
    out = []
    for ms, fire in seq:
        frame(e, dobj, ms, fire, hooks)
        out.append(infos(e, dobj))
    return out


def run(exe, roots, bones, case, clips=None, seq=()):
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
    hooks = {}
    if clips:
        hooks = gun_tree(e, dobj, names, clips)
        for ms, fire in seq:
            frame(e, dobj, ms, fire, hooks)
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

    hooks.update({
        0x57F2B0: bone_index, FAKE_CAS: cas, 0x684A10: chkstk, 0x68AEC0: sqrt,
    })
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


def pose(p, at):
    c = {}
    for key, k in (("gun", at), ("angles", at + 4), ("barrel", at + 8), ("view", at + 12)):
        assert p[k] == key, p
        c[key] = [fb(x) for x in p[k + 1:k + 4]]
    return c


def main(exe, path):
    lines = [l for l in open(path).read().splitlines() if not l.startswith("out ")]
    roots, bones, outs, clips, seqs = 0, {}, [], {}, {}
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
            outs.append("out %s %s" % (p[1], run(exe, roots, bones, pose(p, 2))))
        elif p[0] == "clip":
            clips[p[1]] = {"frames": int(p[3]), "looped": int(p[5]), "framerate": fb(p[7]),
                           "frequency": fb(p[9]), "counts": [int(x) for x in p[11:21]],
                           "bones": [], "data": {}}
        elif p[0] == "clipbones":
            clips[p[1]]["bones"] = p[2:]
        elif p[0] == "clipdata":
            clips[p[1]]["data"][p[2]] = bytes.fromhex(p[3])
        elif p[0] == "seq":
            seqs[p[1]] = [(int(x.rstrip("f")), x.endswith("f")) for x in p[2:]]
            for k, o in enumerate(run_seq(exe, clips, seqs[p[1]])):
                outs.append("out %s.%d %s" % (p[1], k, o))
        elif p[0] == "treecase":
            seq = seqs[p[2]][:int(p[3]) + 1]
            tree = {"idle": clips["idle"], "fire": clips[p[4]]}
            outs.append("out %s %s" % (p[1], run(exe, roots, bones, pose(p, 5), tree, seq)))
        elif p[0] == "lerp":
            outs.append("out %s %s" % (p[1], lerp(exe, fb(p[2]), fb(p[3]), fb(p[4]))))
    open(path, "w").write("\n".join(lines + outs) + "\n")
    print("\n".join(outs))


if __name__ == "__main__":
    main(*sys.argv[1:])
