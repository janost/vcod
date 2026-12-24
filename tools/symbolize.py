#!/usr/bin/env python3
"""Name the functions of a nightly's crash report, whose stack holds only
addresses (`vcod_common::contain::stack`).

    tools/symbolize.py <binary> < vcod-error.log

<binary> is the vcod or vcod-server of the report's commit and platform out
of the nightly run's `symbols-<platform>` artifact, a Windows one with its
.pdb beside it. Prints the report with a name on each frame inside the
program. Needs llvm-symbolizer.
"""
import re
import subprocess
import sys

BASE = re.compile(r"image base (0x[0-9a-f]+)")
FRAME = re.compile(r"^(\s*\d+:\s+)(0x[0-9a-f]+) - <unknown>")
# A Mach-O program is linked to load at 4 GiB; the other two take offsets.
MACHO, MACHO_BASE = b"\xcf\xfa\xed\xfe", 0x1_0000_0000


def main():
    binary = sys.argv[1]
    with open(binary, "rb") as fh:
        linked_at = MACHO_BASE if fh.read(4) == MACHO else 0
    lines, base, frames = sys.stdin.read().splitlines(), None, {}
    for i, line in enumerate(lines):
        if m := BASE.search(line):
            base = int(m[1], 16)
        elif (m := FRAME.match(line)) and base is not None:
            # Further from the base is a system library.
            if 0 < (offset := int(m[2], 16) - base) < 1 << 30:
                # A frame holds the return address: the call is before it.
                frames[i] = hex(offset - 1 + linked_at)
    if frames:
        cmd = ["llvm-symbolizer", "--no-inlines", "--relative-address", "--obj=" + binary]
        out = subprocess.run(
            cmd + list(frames.values()), check=True, capture_output=True, text=True
        ).stdout
        # An address's block is its name, its place and a blank line.
        for i, block in zip(frames, out.split("\n\n")):
            lines[i] = lines[i].replace("<unknown>", block.split("\n")[0])
    print("\n".join(lines))


if __name__ == "__main__":
    main()
