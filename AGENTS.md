# vcod agent notes

vcod is a Rust client, dedicated server and map viewer for four Call of Duty
games. `docs/features.md` and its per-game pages (`docs/features/<game>.md`)
say what it does and doesn't do. This file holds what the code and configs
don't tell you: where the evidence lives, how to measure against retail, and
the rules every change follows.

Retail is the oracle. When vcod and retail disagree, retail is right, and the
answer goes into a research doc with the bytes.

| Game | Version | Protocol | Test env | Detected by |
|---|---|---|---|---|
| Call of Duty | 1.1 | 1 | `COD_DIR` | default |
| Call of Duty | 1.5 | 6 | `COD_DIR` | 1.5's `pak0` checksum |
| United Offensive | 1.51 | 22 | `COD_DIR` (`uo/` beside 1.5's `main/`) | `uo/pakuo*`, `--mod-dir uo` |
| Call of Duty 2 | 1.3 | 118 | `COD2_DIR` | `main/iw_*.iwd`, `CoD2MP_s.exe` |
| Call of Duty 4 | 1.7 only | 6 | `COD4_DIR` | `zone/`, `iw3mp.exe` |

CoD1 1.5 and CoD4 1.7 both speak protocol 6: a wire is named by its game and
version together (`WireGame::id()`), never the version alone.

## Layout

| Crate | Package | Owns |
|---|---|---|
| `crates/common` | `vcod-common` | what the games share: `mapworld`, CoD1 formats, collision and `clipmap/`, pmove, weapons, `asset_source`, `net/` (the CoD1 wires, `Transport`, `WireGame`, the field codec) |
| `crates/cod2` | `vcod-cod2` | CoD2 1.3 formats, wire, pmove, collision |
| `crates/cod4` | `vcod-cod4` | CoD4 1.7 fastfiles, assets, wire, pmove, collision |
| `crates/gsc` | `vcod-gsc` | the `.gsc` compiler and VM |
| `crates/server` | `vcod-server` | the dedicated server: `engine/` (`Engine<G: GameModule>`), each game's module, `game/` (the script host), bots and nav |
| `crates/client` | `vcod` | window, renderer, HUD, audio, console, front end, `play/`, `session.rs`, `probe.rs` |

The module map per crate is `docs/dev/layout.md`.

Check a file's size before you read it whole: grep and jump in a source past
5k lines or a research doc past 150 KB.

Gitignored and local to one machine: `private/` (local reference material,
the retail 1.1d Linux server and its homepaths, old plans) and `tmp/`
(scratch; probe captures land there).

### Dependency rules

- `common` imports no wgpu, winit or kira.
- `cod2` and `cod4` depend on `common` only among vcod's crates, and on no
  wgpu, winit or kira either. `cargo deny check` (`deny.toml`, run in CI)
  enforces the wgpu, winit and kira half of these two rules.
- `gsc` depends on neither `common` nor the client: `cargo tree -p vcod-gsc
  -e normal` lists only `log`. `vcod-common` is a gsc
  dev-dependency for the corpus tests.
- Every `-p` selection resolves the features `--workspace` does, so they
  share one build of each crate. `tools/feature_drift.sh` fails when they
  differ; run it after a dependency change (`docs/dev/testing.md`, The gate
  runner). `crates/workspace-hack` holds the features and no code.
- Assets load by kind and name through `vcod_common::asset_source`
  (`load::<T>`). A reader that only reads takes `&dyn AssetSource`, not
  `&Pk3Fs`. Which kinds cache and who owns each: `docs/dev/assets.md`.

## Before you change code

Read the pointer that matches what you are doing:

| When you are about to | Read |
|---|---|
| touch wire, map cycle, movement, collision, combat, items, script, assets, rendering, sound or bots | `docs/dev/traps.md`, All games plus that game's section: the traps already paid for |
| move work inside a server frame, add a `GameModule` hook | `docs/dev/server-tick.md` |
| add an asset kind or change a loader's cache | `docs/dev/assets.md` |
| run an install's gates, an ignored test, a census, soak, perf or bot run | `docs/dev/testing.md` |
| run a retail server, write a probe or a fixture, add an A/B gate | `docs/dev/retail.md` |
| read a retail binary or port disassembly | `docs/dev/reverse-engineering.md` |
| run the binaries, read the F3 overlay, set debug env vars | `docs/dev/running.md` |
| find which module owns something | `docs/dev/layout.md` |
| learn a subsystem's retail behaviour | its research doc, picked from `docs/research/README.md` |

Player-facing docs: `README.md`, `docs/features.md`,
`docs/features/<game>.md` (`cod1`, `uo`, `cod2`, `cod4`: the feature and
limitation lists), `docs/getting-started.md`, `docs/usage.md` (flags),
`docs/bots.md`.

## Workflow

- Feature work happens on a branch in a worktree. Master is merge-only:
  `git fetch`, merge `origin/master` into the branch, then `git merge
  --no-ff` with `merge <branch>: <summary>`. Other sessions push to master
  too.
- Commit subject: `<type>(<area>): <what changed>`, at most 72 characters,
  type one of `feat fix docs test perf refactor style chore`. The why and the
  details go in the body. `git config core.hooksPath tools/hooks` turns on
  the hook that checks it.
- Fix the class, not the case. Before the first edit, search `crates/` and
  `tools/` for every copy of the wrong rule: the other engines, the client and
  server twin, a bot probe that repeats a game rule. Fix them all on the
  branch or move the rule into shared code. The commit body names each copy
  you left and why.
- State that ends with a level, a life or a connection lives in a struct of
  that name, replaced whole; never extend a list of fields to clear. State
  kept over frames names its owner (address, clientNum and spawn), not a row
  or a slot.
- What nothing reads is deleted, and an option without effect is refused. An
  old path, its switch and the tool that compared it leave in the merge that
  decides between them.
- Comments: none, unless the code cannot say it: an invariant, a unit, a sign
  or wire format, a workaround and its cause, or the retail function an item
  ports (name and address, or the doc section). At most 2 lines for `//`, 3
  for `///`, 10 for `//!`. Retail facts go into the research doc, history and
  measurements into the commit body. No map spots, seeds, dates or ids.
- Before a merge, grep AGENTS.md, README.md and `docs/` (research aside) for
  each flag, cvar and behaviour the branch changed, and fix the hits on the
  branch. The README stays short. What bots do goes into `docs/bots.md` only.
- A failure that follows a player's action is shown on screen
  (`App::tell_player`): what happened, then what to do.
- Pixel and by-ear checks (aim sign, lean direction, shading, sound) belong
  to the human. Report them as pending.

### Tests

- A test fails when a named piece of vcod is wrong. A fact about a capture, an
  asset or a binary goes into the research doc, not into a test.
- A ported rule has one test that enters where a client or a script enters (a
  packet, a usercmd, a script thread).
- A test that something does not happen also runs the input for which it does.
- A test that cannot run calls `testing::skip`, never a bare `return`.
- A recapture replaces the old capture and its test. A new check on a capture
  joins the test that already plays it. A test about one spot builds no whole
  nav graph.
- No gate test asserts how free play under a fixed seed ends.

### What CI runs

CI and the merge gate run this. Before a commit run fmt, clippy and the tests
your change touches:

```
cargo fmt --all --check
cargo clippy --workspace --all-targets --features vcod/testing -- -D warnings
cargo clippy -p vcod-common -p vcod-cod4 -p vcod-server -p vcod --lib --bins -- -D warnings
cargo test --workspace --lib --bins --tests
cargo deny check      # after a dependency change
tools/lint_tools.sh   # after a change under tools/
```

- `COD_DIR`, `COD2_DIR` and `COD4_DIR` are absolute. Unset, the install tests
  pass without running; `VCOD_REQUIRE_INSTALL` makes that a failure.
- A new integration test file needs its `mod` line in the crate's
  `tests/main.rs`. The client's unit tests: `cargo test -p vcod --lib`.
- `tools/gate.sh [area...]` runs all of it, then the ignored gates of each
  area (`nav`, `bots`, `render`, `cod2`, `cod4`). Fixtures, installs and
  costs: `docs/dev/testing.md`.

## Research docs

`docs/research/README.md` holds the index, the evidence labels (VERIFIED,
INFERRED) and what each needs: read it before you write in a research doc, and
read a subsystem's doc before you touch the subsystem. Code cites sections by
number, so never renumber one: add subsections. The 1.1 wire is
`docs/protocol-1.1.md`; check it before assuming Q3 semantics.
