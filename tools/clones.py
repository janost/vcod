#!/usr/bin/env python3
"""clones.py: counts the tokens of the crates' code, tests aside, that sit in a run of WINDOW or
more found in another file too, a game's name masked. Exit 1 when the count is not BASELINE: a
copy raised it (call or move the code instead), or a merge of copies lowered it (lower the
number)."""

import array
import gc
import re
import subprocess
import sys
from pathlib import Path

WINDOW = 100
BASELINE = 23061

# Comments and blanks, then what is one token: raw and plain strings, characters, words.
TOKEN = re.compile(
    r"//[^\n]*|/\*(?s:.*?)\*/|\s+"
    r'|b?r#"(?s:.*?)"#|b?r"[^"]*"|b?"(?:\\(?s:.)|[^"\\])*"'
    r"|b?'(?:\\[^']+|[^'\\])'|'\w+|\w+|."
)
GAME = re.compile(r"cod(1|2|4x?)", re.I)
TEST_FILE = re.compile(r"(^|/)(tests/|tests\.rs$|testing\.rs$)|(_tests|_ab|_live)\.rs$")


def tokens(text):
    """The file's tokens with their lines, and the modules it declares for tests only."""
    out, line = [], 1
    for t in TOKEN.findall(text):
        if not (t[0].isspace() or t.startswith(("//", "/*"))):
            out.append((GAME.sub("G", t) if "od" in t or "OD" in t else t, line))
        if "\n" in t:
            line += t.count("\n")
    kept, mods, i = [], [], 0
    while i < len(out):
        if [t for t, _ in out[i : i + 4]] != ["#", "[", "cfg", "("]:
            kept.append(out[i])
            i += 1
            continue
        end = i + 4
        while out[end][0] != "]":
            end += 1
        cfg = [t for t, _ in out[i + 4 : end]]
        if "test" not in cfg or "not" in cfg:
            kept.append(out[i])
            i += 1
            continue
        # Skip the item: to its `;`, or to the brace that closes its first.
        i, depth = end + 1, 0
        while i < len(out):
            t = out[i][0]
            depth += (t in "{([") - (t in "})]")
            if depth == 0 and t in (";", "}", ","):
                if t == ";" and out[i - 2][0] == "mod":
                    mods.append(out[i - 1][0])
                i += 1
                break
            i += 1
    return kept, mods


def main():
    gc.disable()  # millions of tuples, no cycles
    root = Path(__file__).resolve().parent.parent
    names = subprocess.check_output(["git", "ls-files", "crates/*/src/*.rs"], cwd=root, text=True)
    files, excluded = {}, []
    for name in names.split():
        if TEST_FILE.search(name):
            continue
        files[name], mods = tokens((root / name).read_text(encoding="utf-8"))
        path = Path(name)
        here = path.parent if path.stem in ("lib", "main", "mod") else path.with_suffix("")
        excluded += [(here / m).as_posix() for m in mods]
    for name in list(files):
        if any(name == f"{e}.rs" or name.startswith(f"{e}/") for e in excluded):
            del files[name]

    ids, keys, first, second = {}, {}, {}, {}
    for name, toks in files.items():
        data = array.array("I", [ids.setdefault(t, len(ids)) for t, _ in toks]).tobytes()
        keys[name] = [hash(data[i : i + 4 * WINDOW]) for i in range(0, len(data) - 4 * WINDOW + 4, 4)]
        for at, key in enumerate(keys[name]):
            seen = first.get(key)
            if seen is None:
                first[key] = (name, at)
            elif seen[0] != name and key not in second:
                second[key] = (name, at)

    total, runs = 0, []
    for name, own in keys.items():
        end, last = 0, None
        for at, key in enumerate(own):
            other = first[key] if first[key][0] != name else second.get(key)
            if other is None:
                last = None
                continue
            total += at + WINDOW - max(at, end)
            end = at + WINDOW
            if last and other == (last[0], last[1] + 1):
                runs[-1][0] += 1
            else:
                runs.append([WINDOW, name, at, *other])
            last = other

    if total == BASELINE:
        print(f"clones: {total} cloned tokens")
        return 0
    for size, a, i, b, j in sorted(runs, key=lambda r: -r[0]):
        if a < b:
            print(f"{size:6} {a}:{files[a][i][1]}  {b}:{files[b][j][1]}")
    if total > BASELINE:
        print(f"clones: {total} cloned tokens, over {BASELINE}: call or move the code, do not copy it")
    else:
        print(f"clones: {total} cloned tokens, under {BASELINE}: lower BASELINE to {total}")
    return 1


if __name__ == "__main__":
    sys.exit(main())
