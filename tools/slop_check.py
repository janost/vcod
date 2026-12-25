#!/usr/bin/env python3
"""slop_check.py [RANGE]: refuses what a diff (default: the staged one) adds against AGENTS.md.
Old comment blocks may stay or shrink, moved lines pass."""
import re, subprocess, sys

LIMIT = {"//": 2, "///": 3, "//!": 10, "test": 2}
ADDED = [
    (r"//(.*\u2014|(?!.*cargo ).*( -- | --$))", "a dash in a comment: colon, comma or full stop"),
    (r".*eprintln!\(.*(_DIR|install).*\bskip", "the install helper reports this skip: delete the line; no helper: testing::skip"),
]
diff = subprocess.run(["git", "diff", "-U20", *(sys.argv[1:] or ["--cached"]), "--", "*.rs"],
                      capture_output=True, text=True, errors="replace", check=True).stdout.split("\n") + ["@@"]
gone = {l[1:].strip() for l in diff if l[:1] == "-"}
hits, block, cut, path, n = [], [], 0, "", 0


def close(i):
    if re.match(r".\s*#\[(arg|command|clap)\b", diff[i]):
        return  # clap prints the text as help
    while re.match(r"[ +]\s*#\[(?!test\])", diff[i]):
        i += 1
    at, kind = block[0][:2]
    if kind == "///" and re.match(r"[ +]\s*#\[test\]", diff[i]):
        kind = "test"
    text = " ".join(b[2] for b in block)
    size = max(len(block), -(-len(text) // 100))
    if sum(b[3] for b in block) > cut and size > LIMIT[kind] and not re.search("SAFETY:|# Safety|See NOTICE", text):
        hits.append(f"{path}:{at}: {size} comment lines ({kind}), at most {LIMIT[kind]}: keep what the code "
                    "cannot say, the rest goes into the research doc or the commit body")


for i, l in enumerate(diff):
    sign, body = l[:1], l[1:].strip()
    m = re.match(r"(//[/!]?)(?!/)\s?(.*)", body) if sign in ("-", " ", "+") else None
    if sign == "-":
        cut += bool(m)
        continue
    if block and (not m or m[1] != block[0][1]):
        close(i)
        block, cut = [], 0
    if l[:4] == "+++ ":
        path = l[6:]
        continue
    if h := re.match(r"@@ -\S+ \+(\d+)", l):
        n = int(h[1]) - 1
    n += sign in (" ", "+")
    new = sign == "+" and body not in gone
    if m:
        block.append((n, m[1], m[2], new))
    elif sign == " ":
        cut = 0
    if new:
        hits += [f"{path}:{n}: {why}" for r, why in ADDED if re.match(r, body)]
sys.exit("\n".join(hits) or 0)
