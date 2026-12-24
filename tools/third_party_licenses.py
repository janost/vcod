#!/usr/bin/env python3
"""Write the licence notices of the code others wrote that the release binaries
hold, for the nightly archives (NOTICE points at the file): the code ported
into vcod under a licence that asks for its text, Rust's standard library and
every third-party crate.

    tools/third_party_licenses.py <target-triple> <out-file>

Reads `cargo metadata --locked --filter-platform <triple>` and walks the
normal (not dev, not build) dependencies of the vcod and vcod-server
packages. metadata resolves features for the whole workspace, so the list
holds every crate `cargo tree -e normal --target <triple>` prints and a few
the binaries do not link. For each crate it copies the licence, copying and
notice files the published package carries; a text already printed for
another crate is named, not repeated.

The standard library's notices are the toolchain's own COPYRIGHT-library.html,
which rustup installs; a distribution's rustc may lack it, and the file then
says so.
"""
import hashlib
import html
import json
import os
import re
import subprocess
import sys

ROOTS = ("vcod", "vcod-server")
PREFIXES = ("license", "licence", "copying", "notice", "unlicense", "copyright")
REPO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
# What the file is of, and its path in the repository.
PORTED = (
    ("The rigid body core, from the Open Dynamics Engine 0.5", "crates/cod4/src/ode/LICENSE-ODE-BSD.txt"),
)
RULE = "\n" + "=" * 78 + "\n"


def ported():
    out = RULE + "Code ported into vcod\n"
    for what, path in PORTED:
        with open(os.path.join(REPO, path), encoding="utf-8") as fh:
            out += f"\n--- {what} ---\n" + fh.read().strip("\n") + "\n"
    return out


def standard_library():
    def rustc(*args):
        return subprocess.run(["rustc", *args], check=True, capture_output=True, text=True).stdout.strip()

    out = RULE + f"The Rust standard library, {rustc('--version')}\n"
    path = os.path.join(rustc("--print", "sysroot"), "share", "doc", "rust", "COPYRIGHT-library.html")
    if not os.path.isfile(path):
        return out + "Licence: MIT OR Apache-2.0\nThis toolchain carries no copy of the library's notices.\n"
    with open(path, encoding="utf-8") as fh:
        page = fh.read()
    body = page[page.index("<body>") :]
    text = html.unescape(re.sub(r"<[^>]*>", "", body))
    # The page's template leaves runs of blank and indented lines.
    return out + "\n" + re.sub(r"\n(?:[ \t]*\n){2,}", "\n\n", text).strip() + "\n"


def main():
    triple, out_path = sys.argv[1], sys.argv[2]
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", triple],
            check=True,
            capture_output=True,
        ).stdout
    )
    pkgs = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    members = set(meta["workspace_members"])

    seen, stack = set(), [i for i in members if pkgs[i]["name"] in ROOTS]
    while stack:
        node = nodes[stack.pop()]
        for dep in node["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]) and dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                stack.append(dep["pkg"])
    crates = sorted((pkgs[i] for i in seen - members), key=lambda p: (p["name"], p["version"]))

    texts = {}
    with open(out_path, "w", encoding="utf-8", newline="\n") as out:
        out.write(
            "Third-party licences\n\n"
            "vcod and vcod-server hold the code ported into them and Rust's standard\n"
            "library, which come first below, and the crates after them, built from\n"
            "their published sources on crates.io\n"
            "(https://crates.io/crates/<name>/<version>), which is also where the\n"
            "source of each MPL-2.0 crate is available. Each crate's entry gives its\n"
            "licence expression and the licence and notice files its package carries.\n"
            f"Target: {triple}. {len(crates)} crates.\n"
        )
        out.write(ported())
        out.write(standard_library())
        for p in crates:
            out.write(RULE)
            out.write(f"{p['name']} {p['version']}\n")
            out.write(f"Licence: {p.get('license') or 'see the file below'}\n")
            if p.get("repository"):
                out.write(f"Source: {p['repository']}\n")
            root = os.path.dirname(p["manifest_path"])
            files = sorted(
                f
                for f in os.listdir(root)
                if f.lower().startswith(PREFIXES) and os.path.isfile(os.path.join(root, f))
            )
            if p.get("license_file") and os.path.basename(p["license_file"]) not in files:
                files.append(p["license_file"])
            if not files:
                out.write("The package carries no licence file; its licence is the expression above.\n")
            for f in files:
                with open(os.path.join(root, f), encoding="utf-8", errors="replace") as fh:
                    text = fh.read().strip("\n")
                key = hashlib.sha256(text.encode()).hexdigest()
                if key in texts:
                    out.write(f"\n{f}: the same text as {texts[key]}.\n")
                    continue
                texts[key] = f"{p['name']} {p['version']}'s {f}"
                out.write(f"\n--- {f} ---\n{text}\n")


if __name__ == "__main__":
    main()
