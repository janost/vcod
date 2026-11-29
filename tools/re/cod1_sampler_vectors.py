#!/usr/bin/env python3
"""Runs the CoD1 Windows clients' clip sampler (cod11-movers.md 15.8.3) in
tools/re/x87emu.py on generated clips and writes the bone record each case
sums, every float as its f32 bits in hex. Each case sums one to three clips
into one zeroed record through the client's dispatcher, which picks the
byte-frame sampler, the short-frame one (256 frames or more) or the last
key's (the time at 1.0). Every exe given runs every case; the script fails
when two of them sum one differently.

    python3 -I tools/re/cod1_sampler_vectors.py <1.1>/CoDMP.exe \
        <1.5>/CoDMP.exe <uo>/CoDUOMP.exe \
        > crates/common/tests/fixtures/skel11/client-sampler-vectors.txt

Lines: `case`; per clip `clip <frames> <time> <weight> <simple>`, then
`r <n>` and n `<frame> <x> <y> <z> <w>` shorts (n 0: a simple bone with
no rotation part, which adds the weight to `w`),
then `t <n>` and n `<frame> <x> <y> <z>`; then `want <q0..q3> <weight>
<t0..t2>`. `<frames>` is the clip's last frame (the header's word);
`<simple>` 1 is a bone whose keys hold `z` and `w` alone (`x`, `y` 0).
"""
import os
import random
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from x87emu import Emu, f32  # noqa: E402

# Each client's sampler dispatcher and the CRT's float-to-int, by the
# dispatcher's first bytes (the three listings differ only in addresses).
CLIENTS = {
    0x484CE0: (0x538BE0, "1.1 CoDMP.exe"),
    0x48A270: (0x562314, "1.5 CoDMP.exe"),
    0x497A60: (0x570FD8, "UO 1.51 CoDUOMP.exe"),
}
CASES = 200


def bits(x):
    return "%08x" % struct.unpack("<I", struct.pack("<f", x))[0]


def find_dispatch(e):
    for d, (ftol, name) in CLIENTS.items():
        # `mov edx,[ecx]` opens each dispatcher
        if e.ru(d, 2) == 0x118B:
            return d, ftol, name
    raise SystemExit("no known client sampler in %s" % e.exe)


def keys(n_frames, every):
    """Key frames from 0 to the last frame: every frame, or a sorted few."""
    if every:
        return list(range(n_frames + 1))
    inner = random.sample(range(1, n_frames), min(n_frames - 1, random.randint(0, 6)))
    return [0] + sorted(inner) + [n_frames]


def short():
    return random.randint(-32767, 32767)


def gen_clip():
    big = random.random() < 0.15
    n = random.randint(256, 400) if big else random.randint(1, 60)
    roll = random.random()
    t = 1.0 if roll < 0.1 else 0.0 if roll < 0.15 else f32(random.random())
    w = f32(random.choice([1.0, random.random(), random.uniform(0.4, 0.6)]))
    simple = int(random.random() < 0.25)

    def rot():
        k = random.random()
        # only a simple bone's part may be absent: the four-short arm reads
        # it unchecked (0x48441b)
        if k < 0.3 and simple:
            return []
        frames = [0] if k < 0.15 else keys(n, n <= 40 and random.random() < 0.4)
        out = []
        for f in frames:
            x, y = (0, 0) if simple else (short(), short())
            out.append((f, x, y, short(), short()))
        return out

    def trans():
        k = random.random()
        if k < 0.3:
            return []
        frames = [0] if k < 0.45 else keys(n, n <= 40 and random.random() < 0.4)
        return [(f, *[f32(random.uniform(-20, 20)) for _ in range(3)]) for f in frames]

    return n, t, w, simple, rot(), trans()


def put_rot(e, simple, rk):
    """The rotation part the sampler reads: inline shorts for one key, else
    a key pointer, the last key's index at +4 and the frame list at +6."""
    if not rk:
        return 0
    big = rk[-1][0] >= 256
    p = e.alloc(16 + 2 * len(rk))
    comp = (lambda k: k[3:5]) if simple else (lambda k: k[1:5])
    if len(rk) == 1:
        c = comp(rk[0])
        offs = (0, 2) if simple else (0, 2, 6, 8)
        for o, v in zip(offs, c):
            e.wu(p + o, 2, v)
        return p
    stride = 4 if simple else 8
    kp = e.alloc(stride * len(rk))
    for i, k in enumerate(rk):
        for j, v in enumerate(comp(k)):
            e.wu(kp + stride * i + 2 * j, 2, v)
    e.wu(p, 4, kp)
    e.wu(p + 4, 2, len(rk) - 1)
    for i, k in enumerate(rk):
        if big:
            e.wu(p + 6 + 2 * i, 2, k[0])
        else:
            e.wu(p + 6 + i, 1, k[0])
    return p


def put_trans(e, tk):
    """The translation part: one key's floats at +0, +8 and +0xc, else a
    pointer to 12-byte keys, the last index at +4 and the frames at +6."""
    if not tk:
        return 0
    big = tk[-1][0] >= 256
    p = e.alloc(16 + 2 * len(tk))
    if len(tk) == 1:
        for o, v in zip((0, 8, 12), tk[0][1:]):
            e.wf32(p + o, v)
        return p
    kp = e.alloc(12 * len(tk))
    for i, k in enumerate(tk):
        for j, v in enumerate(k[1:]):
            e.wf32(kp + 12 * i + 4 * j, v)
    e.wu(p, 4, kp)
    e.wu(p + 4, 2, len(tk) - 1)
    for i, k in enumerate(tk):
        if big:
            e.wu(p + 6 + 2 * i, 2, k[0])
        else:
            e.wu(p + 6 + i, 1, k[0])
    return p


def run(e, clips):
    dispatch, ftol, _ = find_dispatch(e)

    def to_int(e):
        e.r["eax"] = int(e.st.pop(0)) & 0xFFFFFFFF  # truncates, as the CRT's

    rec = e.alloc(0x20)
    for n, t, w, simple, rk, tk in clips:
        parts = e.alloc(0x20)
        e.wu(parts, 2, n)
        count = e.alloc(4)
        e.wu(count, 2, 1)
        e.wu(parts + 0xC, 4, count)
        table = e.alloc(8)
        e.wu(table, 4, put_trans(e, tk))
        e.wu(table + 4, 4, put_rot(e, simple, rk))
        e.wu(parts + 0x10, 4, table)
        flags = e.alloc(4)
        e.wu(flags, 1, simple)
        e.wu(parts + 0x1C, 4, flags)
        info = e.alloc(8)
        e.wu(info + 4, 4, parts)
        mask = e.alloc(0x14)  # the clip's bone mask, then its bone list
        e.wu(mask + 0x10, 1, 0)
        e.reset()
        e.call(dispatch, args=[info, w, t], regs={"ecx": mask, "esi": rec},
               hooks={ftol: to_int})
    return [e.rf32(rec + 4 * i) for i in range(8)]


def main():
    random.seed(1129)
    emus = [Emu(p) for p in sys.argv[1:]]
    if not emus:
        raise SystemExit(__doc__)
    print("# The CoD1 clients' clip sampler on generated clips, each case its "
          "clips summed into one record (tools/re/cod1_sampler_vectors.py, "
          "cod11-movers.md 15.8.3).")
    print("# Run on: " + ", ".join("%s (dispatcher %#x)" % (find_dispatch(e)[2], find_dispatch(e)[0])
                                   for e in emus) + "; every case summed alike on each.")
    for _ in range(CASES):
        clips = [gen_clip() for _ in range(random.choice([1, 1, 2, 3]))]
        outs = [run(e, clips) for e in emus]
        if any(list(map(bits, o)) != list(map(bits, outs[0])) for o in outs):
            raise SystemExit("the clients part on %r: %r" % (clips, outs))
        print("case")
        for n, t, w, simple, rk, tk in clips:
            print("clip %d %s %s %d" % (n, bits(t), bits(w), simple))
            print("r %d" % len(rk) + "".join(" %d %d %d %d %d" % k for k in rk))
            print("t %d" % len(tk) + "".join(" %d %s %s %s" % (k[0], *map(bits, k[1:])) for k in tk))
        print("want " + " ".join(bits(v) for v in outs[0]))


if __name__ == "__main__":
    main()
