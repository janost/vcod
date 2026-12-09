#!/usr/bin/env python3
"""Compares two screenshots of the same view (retail's and vcod's `screenshot`
TGAs) and prints how far apart their bytes are. docs/dev/retail.md, "Retail
screenshot diffs".

    python3 -I tools/shot_diff.py A.tga B.tga [--mask x0,y0,x1,y1 ...]
        [--block 16] [--threshold 6] [--max-share 0.05] [--out diff.png]

Differences are B minus A in framebuffer bytes, over every pixel outside the
masks (top-left origin, x1 and y1 exclusive). The verdict is on blocks: each
block x block square's mean luma (Rec. 601) in A and B, so texture filtering
and alpha-test edges average out; a block counts as off when its means differ
by more than --threshold. Exit 0 when at most --max-share of the blocks are off,
1 when more are, 2 on bad input. --out writes the per-pixel luma difference as
a PNG: grey is equal, red B brighter, blue B darker, full at 32 steps.
"""

import argparse
import struct
import sys
import zlib

import numpy as np


def read_tga(path):
    """An uncompressed truecolour TGA (type 2, 24 or 32 bpp) as an RGB uint8
    array, top row first."""
    with open(path, "rb") as f:
        d = f.read()
    idlen, cmap, kind = d[0], d[1], d[2]
    w, h, bpp, desc = struct.unpack_from("<HHBB", d, 12)
    if cmap or kind != 2 or bpp not in (24, 32):
        sys.exit(f"{path}: not an uncompressed 24/32-bit TGA")
    n = bpp // 8
    px = np.frombuffer(d, np.uint8, w * h * n, 18 + idlen).reshape(h, w, n)
    rgb = px[:, :, 2::-1]
    # descriptor bit 5: rows run top-down
    return rgb if desc & 0x20 else rgb[::-1]


def write_png(path, rgb):
    h, w, _ = rgb.shape
    raw = b"".join(b"\0" + rgb[y].tobytes() for y in range(h))

    def chunk(tag, data):
        c = tag + data
        return struct.pack(">I", len(data)) + c + struct.pack(">I", zlib.crc32(c))

    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n")
        f.write(chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)))
        f.write(chunk(b"IDAT", zlib.compress(raw, 6)))
        f.write(chunk(b"IEND", b""))


def luma(rgb):
    return rgb @ np.array([0.299, 0.587, 0.114])


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("a")
    p.add_argument("b")
    p.add_argument("--mask", action="append", default=[], help="x0,y0,x1,y1 left out")
    p.add_argument("--block", type=int, default=16)
    p.add_argument("--threshold", type=float, default=6.0)
    p.add_argument("--max-share", type=float, default=0.05)
    p.add_argument("--out")
    o = p.parse_args()

    a, b = read_tga(o.a), read_tga(o.b)
    if a.shape != b.shape:
        print(f"sizes differ: {a.shape[1]}x{a.shape[0]} and {b.shape[1]}x{b.shape[0]}")
        return 2
    h, w, _ = a.shape
    keep = np.ones((h, w), bool)
    for m in o.mask:
        x0, y0, x1, y1 = (int(v) for v in m.split(","))
        keep[y0:y1, x0:x1] = False
    af, bf = a.astype(float), b.astype(float)
    d = bf - af
    k = keep
    print(f"{w}x{h}, {k.sum()} pixels compared")
    for name, img in (("A", af), ("B", bf)):
        r, g, bl = (img[:, :, c][k].mean() for c in range(3))
        print(f"{name} mean rgb {r:6.2f} {g:6.2f} {bl:6.2f}  luma {luma(img)[k].mean():6.2f}")
    sd = [d[:, :, c][k].mean() for c in range(3)]
    ld = luma(bf) - luma(af)
    print(f"B-A mean rgb {sd[0]:+6.2f} {sd[1]:+6.2f} {sd[2]:+6.2f}  luma {ld[k].mean():+6.2f}")
    ad = np.abs(d).max(axis=2)[k]
    print(
        f"|B-A| max channel: mean {ad.mean():.2f}  p50 {np.percentile(ad, 50):.0f}  "
        f"p95 {np.percentile(ad, 95):.0f}  over 8: {(ad > 8).mean():.1%}  over 32: {(ad > 32).mean():.1%}"
    )

    bs = o.block
    bh, bw = h // bs, w // bs
    sl = (slice(0, bh * bs), slice(0, bw * bs))
    la, lb, kk = luma(af)[sl], luma(bf)[sl], k[sl].astype(float)

    def blocks(x):
        return x.reshape(bh, bs, bw, bs).sum(axis=(1, 3))

    cnt = blocks(kk)
    full = cnt == bs * bs  # a block a mask touches is left out
    bd = (blocks(lb * kk)[full] - blocks(la * kk)[full]) / (bs * bs)
    off = np.abs(bd) > o.threshold
    print(
        f"{bs}px blocks: {full.sum()}, mean luma diff {bd.mean():+.2f}, "
        f"p5 {np.percentile(bd, 5):+.1f} p95 {np.percentile(bd, 95):+.1f}, "
        f"off by over {o.threshold:g}: {off.sum()} ({off.mean():.1%}; "
        f"{(bd > o.threshold).sum()} brighter, {(bd < -o.threshold).sum()} darker in B)"
    )

    if o.out:
        t = np.clip(ld / 32.0, -1, 1)
        img = np.full((h, w, 3), 128.0)
        img[:, :, 0] += np.where(t > 0, t * 127, t * 128)
        img[:, :, 1] -= np.abs(t) * 128
        img[:, :, 2] -= np.where(t > 0, t * 128, t * 127)
        img[~k] = (0, 64, 0)
        write_png(o.out, np.clip(img, 0, 255).astype(np.uint8))
        print(f"wrote {o.out}")

    ok = off.mean() <= o.max_share
    print("PASS" if ok else "FAIL", f"(at most {o.max_share:.0%} of blocks off)")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
