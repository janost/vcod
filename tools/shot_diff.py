#!/usr/bin/env python3
"""Compares two screenshots of the same view (retail's and vcod's `screenshot`
TGAs) and prints how far apart their bytes are. docs/dev/retail.md, "Retail
screenshot diffs".

    python3 -I tools/shot_diff.py A.tga B.tga [--mask x0,y0,x1,y1 ...]
        [--block 16] [--threshold 6] [--max-share 0.05]
        [--out diff.png] [--side side.png]

Differences are B minus A in framebuffer bytes, over every pixel outside the
masks (top-left origin, x1 and y1 exclusive). The verdict is on blocks: each
block x block square's mean luma (Rec. 601) in A and B, so texture filtering
and alpha-test edges average out; a block counts as off when its means differ
by more than --threshold. Exit 0 when at most --max-share of the blocks are off,
1 when more are, 2 on bad input. The last line has the verdict, the share and
both mean colours. --out writes the per-pixel luma difference as a PNG: grey is
equal, red B brighter, blue B darker, full at 32 steps, the masks green. --side
writes A and B beside each other.
"""

import argparse
import struct
import sys
import zlib


def read_tga(path):
    """An uncompressed truecolour TGA (type 2, 24 or 32 bpp): its width and its
    rows of RGB bytes, top row first."""
    with open(path, "rb") as f:
        d = f.read()
    idlen, cmap, kind = d[0], d[1], d[2]
    w, h, bpp, desc = struct.unpack_from("<HHBB", d, 12)
    if cmap or kind != 2 or bpp not in (24, 32):
        print(f"{path}: not an uncompressed 24/32-bit TGA")
        sys.exit(2)
    n = bpp // 8
    rows = []
    for y in range(h):
        px = d[18 + idlen + y * w * n :][: w * n]
        rgb = bytearray(3 * w)
        for c in range(3):
            rgb[c::3] = px[2 - c :: n]
        rows.append(bytes(rgb))
    # descriptor bit 5: rows run top-down
    return w, rows if desc & 0x20 else rows[::-1]


def write_png(path, w, rows):
    def chunk(tag, data):
        c = tag + data
        return struct.pack(">I", len(data)) + c + struct.pack(">I", zlib.crc32(c))

    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n")
        f.write(chunk(b"IHDR", struct.pack(">IIBBBBB", w, len(rows), 8, 2, 0, 0, 0)))
        f.write(chunk(b"IDAT", zlib.compress(b"".join(b"\0" + bytes(r) for r in rows), 6)))
        f.write(chunk(b"IEND", b""))


def map_pixel(d):
    """The --out map's colour for a luma difference."""
    t = max(-1.0, min(1.0, d / 32))
    g = int(128 - abs(t) * 128)
    return (int(128 + t * 127), g, g) if t > 0 else (g, g, int(128 - t * 127))


def percentile(v, p):
    return v[min(len(v) - 1, len(v) * p // 100)]


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("a")
    p.add_argument("b")
    p.add_argument("--mask", action="append", default=[], help="x0,y0,x1,y1 left out")
    p.add_argument("--block", type=int, default=16)
    p.add_argument("--threshold", type=float, default=6.0)
    p.add_argument("--max-share", type=float, default=0.05)
    p.add_argument("--out")
    p.add_argument("--side")
    o = p.parse_args()

    (w, a), (wb, b) = read_tga(o.a), read_tga(o.b)
    h, bs = len(a), o.block
    if (w, h) != (wb, len(b)):
        print(f"sizes differ: {w}x{h} and {wb}x{len(b)}")
        return 2
    masks = [tuple(int(v) for v in m.split(",")) for m in o.mask]
    sums = [[0] * 3, [0] * 3]
    spread, diff_rows = [], []
    # per whole block: its pixels outside the masks, and their luma difference
    cnt = [[0] * (w // bs) for _ in range(h // bs)]
    tot = [[0.0] * (w // bs) for _ in range(h // bs)]
    for y in range(h):
        ra, rb, out = a[y], b[y], bytearray()
        row_masks = [(x0, x1) for x0, y0, x1, y1 in masks if y0 <= y < y1]
        for x in range(w):
            if any(x0 <= x < x1 for x0, x1 in row_masks):
                out += b"\0\x40\0"
                continue
            pa, pb = ra[3 * x : 3 * x + 3], rb[3 * x : 3 * x + 3]
            dr, dg, db = pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]
            for c in range(3):
                sums[0][c] += pa[c]
                sums[1][c] += pb[c]
            spread.append(max(abs(dr), abs(dg), abs(db)))
            luma = 0.299 * dr + 0.587 * dg + 0.114 * db
            out += bytes(map_pixel(luma))
            if x // bs < w // bs and y // bs < h // bs:
                cnt[y // bs][x // bs] += 1
                tot[y // bs][x // bs] += luma
        diff_rows.append(out)

    n = len(spread)
    mean = [[s / n for s in side] for side in sums]
    d = [mb - ma for ma, mb in zip(*mean)]
    spread.sort()
    # a block a mask touches is left out
    blocks = sorted(t / c for ts, cs in zip(tot, cnt) for t, c in zip(ts, cs) if c == bs * bs)
    up = sum(v > o.threshold for v in blocks)
    down = sum(v < -o.threshold for v in blocks)
    share = (up + down) / len(blocks)
    print(f"{w}x{h}, {n} pixels compared")
    print(f"B-A mean rgb {d[0]:+.2f} {d[1]:+.2f} {d[2]:+.2f}")
    print(
        f"|B-A| max channel: mean {sum(spread) / n:.2f}  p50 {percentile(spread, 50)}  "
        f"p95 {percentile(spread, 95)}  over 8: {sum(v > 8 for v in spread) / n:.1%}  "
        f"over 32: {sum(v > 32 for v in spread) / n:.1%}"
    )
    print(
        f"{bs}px blocks: {len(blocks)}, mean luma diff {sum(blocks) / len(blocks):+.2f}, "
        f"p5 {percentile(blocks, 5):+.1f} p95 {percentile(blocks, 95):+.1f}, "
        f"off by over {o.threshold:g}: {up} brighter, {down} darker in B"
    )
    if o.out:
        write_png(o.out, w, diff_rows)
    if o.side:
        write_png(o.side, 2 * w, [ra + rb for ra, rb in zip(a, b)])
    ok = share <= o.max_share
    print(
        f"{'PASS' if ok else 'FAIL'} {share:6.1%} of blocks off"
        + "".join(f", {side} rgb {m[0]:5.1f} {m[1]:5.1f} {m[2]:5.1f}" for side, m in zip("AB", mean))
    )
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
