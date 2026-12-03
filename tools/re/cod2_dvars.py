#!/usr/bin/env python3
"""Dump dvar registrations out of the stripped retail `cod2_lnxded` (1.3).

`cod4_dvars.py`'s reader with CoD2's registration functions. CoD2's take no
description, so the arguments are:

    bool   name, value, flags                  0x80b3fd2 (type 0)
    float  name, value, min, max, flags        0x80b408c (type 1)
    int    name, value, min, max, flags        0x80b403a (type 5)
    string name, value, flags                  0x80b4232 (type 7)

each a thin wrapper that calls the common register at 0x80b3f22 with the
type in `[esp+4]`. The vec2, vec3, vec4 and enum wrappers (0x80b40de,
0x80b4148, 0x80b41ba, 0x80b4292) have no caller in `cod2_lnxded`; the colour
one (0x80b4300) registers only `g_TeamColor_*`.

    python3 -I tools/re/cod2_dvars.py <cod2_lnxded> [name-prefix ...]

Prints `name type default min max flags call` per registration (`call` the
call's address), the ones whose name starts with a prefix when any are
given (docs/research/cod2-protocol.md 15.4.1). `?` is an argument stored
from a register the reader did not follow. A call whose name is not an
immediate (the `dvar_*` and `set*` commands') is skipped and counted on
stderr. Needs binutils' `objdump` and `readelf`.
"""
import sys

from pathlib import Path

# The sibling reader, found under `python3 -I` too.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from cod4_dvars import calls, cstring, sections, show  # noqa: E402

KINDS = {
    0x80B3FD2: ("bool", ("value", "flags")),
    0x80B408C: ("float", ("value", "min", "max", "flags")),
    0x80B403A: ("int", ("value", "min", "max", "flags")),
    0x80B4232: ("string", ("value", "flags")),
}


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    path, prefixes = sys.argv[1], sys.argv[2:]
    data = open(path, "rb").read()
    secs = sections(path)
    unnamed = 0
    for at, target, args in calls(path, data, secs):
        if target not in KINDS:
            continue
        kind, fields = KINDS[target]
        name = cstring(data, secs, args.get(0, 0))
        if name is None:
            unnamed += 1
            continue
        if prefixes and not name.startswith(tuple(prefixes)):
            continue
        vals = [show(kind, f, args.get(4 * (i + 1))) for i, f in enumerate(fields)]
        if kind == "string":
            vals[0] = repr(cstring(data, secs, args.get(4, 0)) or "")
        if len(fields) == 2:
            vals = [vals[0], "-", "-", vals[1]]
        print(f"{name} {kind} {' '.join(vals)} {at:#x}")
    if unnamed:
        print(f"{unnamed} registrations with a name not stored as an immediate", file=sys.stderr)


if __name__ == "__main__":
    main()
