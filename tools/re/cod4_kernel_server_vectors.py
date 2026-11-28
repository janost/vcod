#!/usr/bin/env python3
"""Runs two of cod4_lnxded 1.7's trace kernels (cod4-collision.md 3) in
tools/re/x87emu.py at the server's 64-bit x87 precision, on the inputs
tools/re/cod4_kernel_vectors.py generates for the client's, and writes its
line format:

- `edge` 0x81150ae (`CM_TraceSphereThroughEdge`)
- `bsph` 0x811626a (`CM_TraceSphereThroughBorder`, which calls 0x81150ae)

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

k.CALLS.update(
    edge=lambda e, tw, ps, pf, pa, tr: e.call(
        0x81150AE, args=[pa, tr], regs={"eax": tw, "edx": ps, "ecx": pf}, hooks=HOOKS),
    bsph=lambda e, tw, pb, tr, dz: e.call(
        0x811626A, args=[dz], regs={"eax": tw, "edx": pb, "ecx": tr}, hooks=HOOKS),
)


def main():
    e = Emu(sys.argv[1], sym=True, prec=64)
    random.seed(29)
    print("# cod4_lnxded 1.7's edge and border sphere kernels run by")
    print("# tools/re/x87emu.py at 64 bits on generated inputs")
    print("# (tools/re/cod4_kernel_server_vectors.py); a line is the kernel, its")
    print("# inputs and the trace it left, floats as f32 bits")
    k.write(e, (("edge", k.run_edge), ("bsph", k.run_bsph)))


if __name__ == "__main__":
    main()
