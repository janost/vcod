#!/usr/bin/env python3
"""Runs three of cod4_lnxded 1.7's trace kernels (cod4-collision.md 3) in
tools/re/x87emu.py at the server's 64-bit x87 precision, on the inputs
tools/re/cod4_kernel_vectors.py generates for the client's, and writes its
line format:

- `edge` 0x81150ae (`CM_TraceSphereThroughEdge`)
- `bsph` 0x811626a (`CM_TraceSphereThroughBorder`, which calls 0x81150ae)
- `border` the capsule border arm the AABB trace walk 0x811673a inlines
  (0x8117073..0x8117b06), run through the walk on one leaf node whose
  partition holds no triangle and the one border

    python3 -I tools/re/cod4_kernel_server_vectors.py <server>/cod4_lnxded \\
        > crates/cod4/tests/fixtures/clip/kernels-1.7-server.txt
"""
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import cod4_kernel_vectors as k  # noqa: E402
from x87emu import Emu  # noqa: E402

SQRTF_PLT = 0x804A2CC  # the inline fsqrt's fallback for a NaN (0x811644d)


def sqrtf(e):
    e.st.insert(0, float("nan"))


HOOKS = {SQRTF_PLT: sqrtf}
PARTITIONS = 0x889DEB8  # the clip map's partitions (0x811697f), 0xc bytes each


def walk_border(e, tw, pb, tr):
    """One border through the walk: a leaf node (origin 0, half 1e6) naming
    partition 0, with no triangle and the border; trace work +0x85 set skips
    the node's cross-axis cull, +0xa0 is the stamp the partition's slot
    (+0xa4) does not hold yet."""
    node = e.alloc(0x20)
    for i in range(3):
        e.wf32(node + 0xC + 4 * i, 1e6)
    part = e.alloc(0xC)
    e.wu(part + 1, 1, 1)
    e.wu(part + 8, 4, pb)
    e.wu(PARTITIONS, 4, part)
    e.wu(tw + 0x85, 1, 1)
    e.wu(tw + 0xA0, 4, 1)
    e.wu(tw + 0xA4, 4, e.alloc(4))
    e.call(0x811673A, regs={"eax": tw, "edx": node, "ecx": tr}, hooks=HOOKS)


k.CALLS.update(
    edge=lambda e, tw, ps, pf, pa, tr: e.call(
        0x81150AE, args=[pa, tr], regs={"eax": tw, "edx": ps, "ecx": pf}, hooks=HOOKS),
    bsph=lambda e, tw, pb, tr, dz: e.call(
        0x811626A, args=[dz], regs={"eax": tw, "edx": pb, "ecx": tr}, hooks=HOOKS),
    border=walk_border,
)


def main():
    e = Emu(sys.argv[1], sym=True, prec=64)
    random.seed(29)
    print("# cod4_lnxded 1.7's edge, border sphere and border kernels run by")
    print("# tools/re/x87emu.py at 64 bits on generated inputs")
    print("# (tools/re/cod4_kernel_server_vectors.py); a line is the kernel, its")
    print("# inputs and the trace it left, floats as f32 bits")
    k.write(e, (("edge", k.run_edge), ("bsph", k.run_bsph), ("border", k.run_border)))


if __name__ == "__main__":
    main()
