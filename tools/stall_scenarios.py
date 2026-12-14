#!/usr/bin/env python3
"""Bot scenario lines from a bot_match run's stall lines.

Usage: tools/stall_scenarios.py [--ticks N] [--expect stall|pass] [--start window|now]
       [--goal next|end|replay|state] [--mates R] [--no-state] [--match [--trial NAME]... [--control]]
       PATH...

PATH is a run or baseline directory (every <set>.err / <set>.err.zst in
it) or one such file. Each CoD1/UO `stalled at` line becomes one line of
crates/server/tests/fixtures/bot_scenarios.txt (docs/dev/testing.md, "Bot
scenarios"): the bot starts where the 12 s window began (`--start now`:
where it stood when the stall was counted), faces its waypoint and is sent to the waypoint after it (the waypoint itself when
there is none). A stall line with a `state` (the bot's navigation state at
the window's start) gives its line that `state=`, its yaw, a `mate=` or
`foe=` for each body within 300 units then, and sends the bot to the
state's goal (`--goal state`, the default there; `--no-state` leaves the
state out). The game and gametype come from the <set>.out beside the
.err (bot_match's `maps ... gametype G ... uo B` header). CoD4 `STALL`
lines carry no waypoints and are counted on stderr, not converted.

`--match` makes each stall a replay line instead: the census match itself
(`seed=`, `bots=`) run to the window's start (`at=`, the tick count before
it), then the stalled bot (`bot=`) watched from `start=` for the ticks. Only
a set run with bot_match's default knobs, `REDRAW=1` aside (`redraw=1`),
replays (no SET=, CONSOLE= or arm); the others are counted on stderr. A set run with `TRIAL=` replays
with its candidate rules on from the start (`trial=NAME@0`); `--trial NAME`
turns one on at the window's start (`trial=NAME`, bots::trial). `--control`
adds `control=1`: every bot's random draws turned over from the window's
start, a change to no rule (testing.md, "Bot scenarios").
"""

import argparse
import math
import re
import subprocess
import sys
from pathlib import Path

VEC = r"\[(-?[\d.]+), (-?[\d.]+), (-?[\d.]+)\]"
STALL = re.compile(
    rf"^(?P<map>\S+) seed (?P<seed>\d+) t(?P<tick>\d+) bot (?P<bot>\d+) stalled at {VEC} "
    rf"\(12 s at {VEC}\) lad (?P<lad>\d) wp (?:Some\({VEC}\)|None) next (?:Some\({VEC}\)|None)"
    # bot_match's later fields, absent from older runs.
    rf"(?: end (?:Some\({VEC}\)|None)"
    rf" near (?:Some\(\({VEC}, (?P<near>[\d.]+), \"(?P<side>mate|foe)\"\)\)|None)"
    rf"(?: unstuck (?P<unstuck>\d+) goals \[(?P<goals>.*?)\]"
    rf"(?: state (?P<state>\S+) bodies (?P<bodies>\S+))?$)?)?"
)
GOAL = re.compile(rf"\((\d+), {VEC}\)")
HEADER = re.compile(r"^maps \S+ gametype (\S+) bots (\d+) .* uo (true|false) ")
# bot_match's knobs a replay line's match is built with; any other changes it.
REPLAY_KNOBS = {"MAPS", "GAMETYPE", "BOTS", "TICKS", "JOBS", "UO", "STALLS", "TRIAL", "REDRAW"}
# The census's 12 s window, in ticks: a stall line's tick is its last.
WINDOW = 240


def read(path: Path) -> str:
    if path.suffix == ".zst":
        return subprocess.run(
            ["zstdcat", str(path)], check=True, capture_output=True, text=True
        ).stdout
    return path.read_text()


def header(err: Path) -> tuple[str, str, int, bool, list[str], bool] | None:
    """(game, gametype, bots, whether a replay line rebuilds the match, the
    trials it ran with, whether it ran with `REDRAW=1`) off the .out beside
    `err`."""
    stem = err.name.removesuffix(".zst").removesuffix(".err")
    for out in (err.with_name(stem + ".out.zst"), err.with_name(stem + ".out")):
        if out.exists():
            replays, trials, redraw = False, [], False
            for line in read(out).splitlines():
                if line.startswith("knobs: "):
                    knobs = [k.split("=", 1) for k in line.split()[1:]]
                    replays = all(k[0] in REPLAY_KNOBS for k in knobs)
                    trials = [n for k in knobs if k[0] == "TRIAL" for n in k[1].split(",")]
                    redraw = ["REDRAW", "1"] in knobs
                if m := HEADER.match(line):
                    game = "uo" if m[3] == "true" else "cod11"
                    return (game, m[1], int(m[2]), replays, trials, redraw)
    return None


def vec(groups) -> list[float] | None:
    return None if groups[0] is None else [float(g) for g in groups]


def fmt(v: list[float]) -> str:
    return ",".join(f"{x:g}" for x in v)


def state_fields(state: str) -> dict[str, str]:
    """A `state` token's `key:value` fields (`vcod_server::bots::BotState`)."""
    return dict(f.split(":", 1) for f in state.split(";"))


def scenarios(
    err: Path,
    ticks: int,
    expect: str,
    at_now: bool,
    goal_from: str | None,
    mates: float,
    use_state: bool,
    match: bool,
    trials: list[str],
    control: bool,
    seen: set,
) -> tuple[list[str], int, int]:
    """The fixture lines for `err`, and its CoD4 and unconverted line counts."""
    text = read(err)
    set_name = err.name.removesuffix(".zst").removesuffix(".err")
    game = header(err)
    lines, cod4, skipped = [], 0, 0
    for raw in text.splitlines():
        if raw.startswith("STALL "):
            cod4 += 1
            continue
        m = STALL.match(raw)
        if not m:
            continue
        g = m.groups()
        now, window, wp, nxt = vec(g[4:7]), vec(g[7:10]), vec(g[11:14]), vec(g[14:17])
        if match:
            line = replay_line(m, game, window, now, ticks, expect, trials, control, set_name)
            if line is None:
                skipped += 1
            elif line not in seen:
                seen.add(line)
                lines.append(line)
            continue
        end, near = vec(g[17:20]), vec(g[20:23])
        start = now if at_now else window
        state = m["state"] if use_state and not at_now and m["state"] not in (None, "-") else None
        fields = state_fields(state) if state else {}
        how = goal_from or ("state" if state else "next")
        goal = (end if how == "end" else None) or nxt or wp
        if how == "state":
            kind, _, point = fields.get("goal", "hold:-").partition(":")
            goal = [float(x) for x in point.split(",")] if state and point != "-" else None
        sched = [(int(g[0]), [float(x) for x in g[1:]]) for g in GOAL.findall(m["goals"] or "")]
        # The replay's goals by tick from the window's start, the first at 0.
        sched = [(t if i else 0, p) for i, (t, p) in enumerate(sched)]
        if how != "replay" or not sched:
            sched = [(0, goal)] if goal else []
        mate = near if m["side"] == "mate" and float(m["near"]) <= mates else None
        held = ""
        if state:
            mate = None
            bodies = m["bodies"] if m["bodies"] != "-" else ""
            held = "".join(f"{b.replace(':', '=', 1)} " for b in bodies.split("/") if b)
        if game is None or not sched:
            skipped += 1
            continue
        goal = sched[-1][1]
        face = wp if wp and math.hypot(wp[0] - start[0], wp[1] - start[1]) >= 1 else sched[0][1]
        yaw = math.degrees(math.atan2(face[1] - start[1], face[0] - start[0]))
        if "yaw" in fields:
            yaw = float(fields["yaw"])
        goals = " ".join(f"goal={fmt(p)}" + (f"@{t}" if t else "") for t, p in sched)
        key = (game[:2], m["map"], fmt(start), goals, mate and fmt(mate), state)
        if key in seen:
            continue
        seen.add(key)
        lines.append(
            f"{game[0]} {m['map']} {game[1]} start={fmt(start)} yaw={round(yaw)} "
            f"{goals} ticks={ticks} reach=32 leave=150 "
            + (f"mate={fmt(mate)} " if mate else "")
            + held
            + (f"state={state} " if state else "")
            + "".join(f"trial={t} " for t in game[4])
            + f"expect={expect} "
            f"# {set_name} seed {m['seed']} t{m['tick']} bot {m['bot']} lad {m['lad']}: "
            f"stalled at {fmt(now)}, 12 s at {fmt(window)}, wp {fmt(wp) if wp else '-'}, "
            f"next {fmt(nxt) if nxt else '-'}"
            + (f", nearest bot {m['near']} away ({m['side']})" if m["near"] else "")
            + (f", {kind} goal" if how == "state" else "")
        )
    return lines, cod4, skipped


def replay_line(m, game, window, now, ticks, expect, trials, control, set_name) -> str | None:
    """The `--match` line for stall `m`: its match run to the window's start,
    `trials` on from there, `None` when the set's knobs change the match."""
    if game is None or not game[3]:
        return None
    tick, seed, bot = int(m["tick"]), m["seed"], m["bot"]
    # The window's first sample is taken after tick `tick - WINDOW + 1`
    # (0-based), so that many and one ticks run before it.
    at = tick - WINDOW + 2
    return (
        f"{game[0]} {m['map']} {game[1]} seed={seed} bots={game[2]} at={at} bot={bot} "
        + ("redraw=1 " if game[5] else "")
        + f"start={fmt(window)} ticks={ticks} leave=150 "
        + "".join(f"trial={t}@0 " for t in game[4])
        + "".join(f"trial={t} " for t in trials)
        + ("control=1 " if control else "")
        + f"expect={expect} "
        f"# {set_name} seed {seed} t{tick} bot {bot} lad {m['lad']}: "
        f"stalled at {fmt(now)}, 12 s at {fmt(window)}"
        + (f", nearest bot {m['near']} away ({m['side']})" if m["near"] else "")
    )


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("paths", nargs="+", type=Path)
    ap.add_argument("--ticks", type=int, default=240, help="tick budget (default 240, 12 s)")
    ap.add_argument("--expect", choices=["stall", "pass"], default="stall")
    ap.add_argument("--start", choices=["window", "now"], default="window")
    ap.add_argument(
        "--goal",
        choices=["next", "end", "replay", "state"],
        help="default: state for a line with a state, else next",
    )
    ap.add_argument(
        "--mates", type=float, default=0, metavar="R", help="hold a teammate found within R units"
    )
    ap.add_argument("--no-state", action="store_true", help="leave a line's state out")
    ap.add_argument(
        "--match", action="store_true", help="replay the census match to the window's start"
    )
    ap.add_argument(
        "--trial",
        action="append",
        default=[],
        metavar="NAME",
        help="--match: turn candidate rule NAME on at the window's start (bots::trial)",
    )
    ap.add_argument(
        "--control",
        action="store_true",
        help="--match: turn every bot's random draws over from the window's start (control=1)",
    )
    a = ap.parse_args()
    if a.match and (a.start == "now" or a.goal or a.mates or a.no_state):
        ap.error("--match plays the census's own bots: no --start now, --goal, --mates or --no-state")
    if (a.trial or a.control) and not a.match:
        ap.error("--trial and --control switch a replay line's window: they need --match")
    if a.goal == "replay" and a.start == "now":
        ap.error("--goal replay times its goals from the window's start")
    errs = []
    for p in a.paths:
        if p.is_dir():
            errs += sorted(p.glob("*.err.zst")) + sorted(p.glob("*.err"))
        else:
            errs.append(p)
    seen: set = set()
    for err in errs:
        lines, cod4, skipped = scenarios(
            err,
            a.ticks,
            a.expect,
            a.start == "now",
            a.goal,
            a.mates,
            not a.no_state,
            a.match,
            a.trial,
            a.control,
            seen,
        )
        for line in lines:
            print(line)
        if cod4 or skipped:
            print(
                f"{err.name}: {len(lines)} lines; {cod4} CoD4 STALL lines and {skipped} "
                "without a goal, a .out header or (--match) the default knobs not converted",
                file=sys.stderr,
            )


if __name__ == "__main__":
    main()
