# Testing: suites, ignored gates, soaks, perf

AGENTS.md has the rules every commit follows. This file has the host
setup, the per-install gates, the ignored tests, and the census, soak, perf
and bot harness recipes.
The A/B gates against retail captures are in [retail.md](retail.md).

## Host setup

The build needs ALSA's headers on Linux (`alsa-sys` links it in its build
script) and `pkg-config` to find them:

| Distro family | Build | Lavapipe (headless render tests) |
|---|---|---|
| Debian, Ubuntu | `libasound2-dev pkg-config` | `mesa-vulkan-drivers` |
| Fedora | `alsa-lib-devel pkgconf-pkg-config` | `mesa-vulkan-drivers` |
| Arch | `alsa-lib pkgconf` | `vulkan-swrast` |

Lavapipe's ICD json is the `lvp_icd.*.json` the package puts in the Vulkan
loader's `icd.d/` directory (`/usr/share/vulkan/icd.d/` on these three).
Every script that draws takes its path as `LVP_ICD`; `VCOD_REQUIRE_GPU=1`
then makes a render test that finds no adapter, or whose adapter gives no
device, fail instead of skip. CoD2
voice needs the system's libspeex at run time only.

The gates and tools shell out to more. Each script's header names what it
needs, and the soak, perf and off-LAN scripts stop on the first one missing
(`tools/lib.sh`):

| Tool | Used by |
|---|---|
| a 32-bit glibc (`libc6-i386`, `glibc.i686`, `lib32-glibc`) | `run_server.sh`, `run_probe.sh`, `capture_probes.sh`: the retail Linux servers; 1.5b and UO bring their own `libstdc++.so.5` |
| `gdb`, `gcc -m32` | `GDB_PY` runs (`retail_home.sh`), `run_probe_cod2.sh`'s `RAND_TRACE` |
| `objdump`, `readelf` (binutils), `python3` | `tools/re/` |
| `unshare`, `nsenter`, `taskset`, `ip`, `ss` | the retail servers' namespaces, the soaks, the off-LAN captures |
| `kwin_wayland`, `dbus-run-session` | `cod1_soak.sh`, `cod4_perf.sh`: the nested compositor |
| `unzip` | `cod1_soak.sh` (the maps' arenas) |
| ImageMagick 7, `jpegoptim` | `screenshots.sh` |

## Installs and which tests they run

| Env | Install | Runs |
|---|---|---|
| `COD_DIR` | CoD1 1.1 | the 1.1 tests and gates |
| `COD_DIR` | CoD1 1.5 (`main/` with stock paks only: `--example stock_tree`, below) | `configstrings_15_ab`, `timeout_15_ab`, `legs_ab`'s 1.5 walks (the stop and go too), `turret_ab`'s 1.5 replay, the client's `play::loopback` on the 1.5 wire |
| `COD_DIR` | UO (`uo/` beside 1.5's `main/`) | the UO tests and what reads only data 1.5 and UO share: `moves_ab`'s UO replays (sprint, mounts, cook), `configstrings_uo_ab`, `playerstate_uo_ab`, `playerstate_combat_ab`'s UO capture, `mount_uo_ab`, `uo_weapons_ab`, `legs_ab`'s UO walks, `turret_ab`'s UO replay |
| `COD2_DIR` | CoD2 1.3 | the CoD2 tests, the `cod2_map_census` and `cod2_soak` tools |
| `COD4_DIR` | CoD4 1.7 | the CoD4 tests, `cod4_live_*`, the `cod4_map_sweep` and `cod4_soak` tools |

`cargo run -p vcod-common --example stock_tree -- <install> <out>` links
the stock-only tree the 1.5 and UO rows want: the paks `--vanilla` keeps,
under `<out>/main/` and `<out>/uo/`. A 1.5 tree is that `<out>/main/` alone,
with no `uo/` beside it. A 1.5 test that takes its paks from `game_fs_15()`
runs at the UO tree too, in the gate's UO passes. Neither CI nor
`tools/gate.sh` runs a 1.5 tree, where vcod hosts the 1.5 wire (the client's
`play::loopback`): after a change to that wire, its builtins or the script
host, run `cargo test -p vcod --lib` and `-p vcod-server --lib` there by hand.

The helpers in `vcod_common::testing` (and `vcod_cod4::testing`) read
`COD_DIR`, `COD2_DIR`, `COD4_DIR` and `COD4_LNXDED_DIR`. Both modules,
`vcod_common::collision`'s test worlds and vcod-server's `test_*` and
`*_for_test` seams sit behind each crate's `testing` feature, which every
crate that calls them turns on from its dev-dependencies, so release
builds leave them out:

- Unset or empty: `None`, the test returns early and passes. Each test
  binary prints one `vcod testing: COD_DIR is unset, ...` line per reason
  on stderr, past libtest's capture, so a run shows what it skipped. The
  version pickers print one too (`COD_DIR is not a 1.1 install`, `COD_DIR
  has no uo/`).
- Set to a relative path (it would resolve in the crate's directory), a
  path without `main/` (`zone/` for CoD4), or a search path that opens no
  paks: the helper panics with the variable and the path.
- `VCOD_REQUIRE_INSTALL=<names>` makes a skip panic for each install it
  names: `cod1` (`COD_DIR` set), `cod11` (a 1.1 install there), `cod15`
  (a 1.5 `main/`, a UO install's included), `uo` (`uo/` beside `main/`),
  `cod2`, `cod4`, `cod4_lnxded`. A gate run sets
  the names of the installs it means to test, so a wrong env cannot pass
  with no pak test run: `cod1,cod11` at 1.1, `cod1,cod15` at 1.5,
  `cod1,uo` at UO, plus `cod2` and `cod4` when those are set. An unknown
  name panics.

A test finds its crate's files through `vcod_common::manifest_dir!()`,
`manifest_path!("/tests/...")` or `manifest_const!` (a `static`), never
`env!("CARGO_MANIFEST_DIR")`: that is frozen at compile time, and a worktree
seeded with another checkout's `target/` would read the seed's docs and
fixtures. `crates/common/tests/manifest_dir.rs` fails on a bare use;
`tmp/mg/rewrite-manifest-dir.py <root>` converts new ones.

Pick the fixture helper by what the test asserts:

- Reads paks at all: `vcod_common::testing::game_fs()`. `None` without
  `COD_DIR`, so the test passes vacuously in CI.
- Asserts 1.1's assets or replays a 1.1 capture: `testing::game_fs_11()`,
  `None` at a 1.5 or UO install.
- Replays a 1.5b capture: `testing::game_fs_15()`, the install's `main/`
  when it is 1.5's (a UO install's is), `None` at 1.1.
- A UO test: `testing::uo_fs()`. In the client, `vcod-common` and `vcod-gsc`
  a test that takes this or `game_fs_15()` goes into a `mod uo` beside its
  file's tests: `tools/gate.sh` runs those three crates at the UO tree with
  the filters of its `uo_tests`, `uo::` the first of them.
- CoD4's stock example mod: `vcod_cod4::testing::cod4_mod_install()`, an
  install's `Mods/ModWarfare` set as `fs_game`.
- Reads only 1.1's 12 stock maps and the models they place, and costs
  seconds (a nav graph build): `testing::stock_maps_fs()`, `None` at a UO
  install, whose `main/` holds those files byte for byte. The pass at the
  base install ran the test on the same data.
- Asserts what the stock paks hold (menus, game types, a census):
  `testing::stock_fs()` / `stock_fs_11()`, the `--vanilla` search path, so a
  third-party pak in `main/` cannot fail it.
- A CoD2 test: `testing::cod2_fs()`, `$COD2_DIR/main/`'s stock iwds alone
  (`iw_00`..`iw_24`, `localized_*_iwNN`). A map pack there (a `mp_*.iwd`,
  a `~~~.iwd` sorted last) overrides stock gametype and map scripts and
  joins `sv_iwdNames`, which the wire A/Bs compare with retail's.
- A CoD4 test: `vcod_cod4::testing::cod4_install()` (`COD4_DIR`), or
  `cod4_lnxded_install()` (`COD4_LNXDED_DIR`, the retail dedicated
  server's own `zone/english/`, which `zone_census` reads).

The all-maps census tests scope to stock `pak[0-9].pk3`. Map downloads drop
third-party `zzz_*.pk3` into `main/`; a census failure on one of those is not
a regression.

The CoD4 censuses in `vcod-cod4`'s `tests/` walk every stock map zone,
each its own way, through `vcod_cod4::testing::stock_maps` (21 zones;
`COD4_MAPS=<a,b>` narrows them). They stay unignored. `clip_census`
took 25 s alone in the test profile a map at a time; it walks four at a
time and takes 7 s. The whole `--test cod4` binary took 36 s at 8
threads (2026-12-13). Between 4 and 9 s each: `part_edges`' cylinder
drop, `mapworld_census`, `map_census`, `look_census`, `drawsurf_census`
and two of `sunshadow_census`'s.

`Server::new` seeds its RNG with a constant; only `main.rs` passes the clock
through `Server::with_seed`. Tests that depend on spawn picks rely on that.
Each load still steps a fresh script seed, as retail's `G_InitGame` does
(`cod11-map-cycle.md` 4.8), so a later level never repeats the first's draws.
`Server::test_seed_rng` before the load xors its seed into that script seed
and the level's `srand`, so each seed of a test draws its own spawns.
A gate that compares a later level's spawn with retail's replays retail's
picks through `Server::pin_spawns`, as `gametypes_ab` does.

## CI and the test binaries

- `ci.yml` runs on ubuntu with no game data, so no pak test and no A/B gate
  runs there; they run only on a machine with an install, save the taped
  replays ([Trace tapes](#trace-tapes)). It pins the
  toolchain (`RUST_TOOLCHAIN`, bumped on purpose), passes `--locked`, checks
  the scripts (`tools/lint_tools.sh`) and the 1.95 MSRV, and runs clippy and
  the suite on Windows too: code behind `cfg(windows)` or `cfg(target_os =
  "macos")` meets no lint anywhere else. `macos.yml` does the same on macOS
  once a day at 03:00 UTC, or by hand: GitHub drops a job that finds no free
  macOS runner, which turned every push red. There `wgsl_modules_translate`
  writes every shader module as HLSL or MSL, and a last step runs
  `renderer::pipeline_check` on the runner's own DX12 or Metal adapter; its
  log names the adapter, and a red one does not fail the job yet. A second Linux step runs
  `tools/render_gate.sh` on lavapipe, one test at a time and with no install:
  a headless test takes its adapter through
  `renderer::headless::test_adapter`, so one that finds none fails there.
  Lavapipe is installed in that step only: with it present the main suite
  draws on it too, several tests at once, and the image's Vulkan loader
  (`libvulkan.so.1`) dies on SIGSEGV while they open and close their
  instances. A failed test turns the step red. A SIGSEGV leaves the warning
  "the Vulkan loader or driver crashed" on the run instead, and that run's
  render tests prove nothing.
- `nightly.yml` rebuilds the rolling `nightly` release from master every day
  at 05:00 UTC (06:00 CET), skipping the build when the `nightly` tag is
  already at master's tip. `workflow_dispatch` forces one. When the macOS
  build fails or finds no runner, Linux and Windows are published without
  it: the release keeps its old macOS archive, its notes say which commit
  that is from, and the next scheduled run builds again. The tag moves last,
  so a publish that failed halfway is repeated too. Each platform's steps
  are in `nightly-build.yml`. The nightly's call of
  `ci.yml` sees the `schedule` event, so `ci.yml` takes a scheduled run
  under its own name only as the weekly advisory scan. It runs `ci.yml`
  first and publishes only a green tip, fails the Linux build if a strong
  glibc symbol passes README's floor and the Windows one if a program
  needs the Visual C++ runtime DLL, and ships `THIRD-PARTY-LICENSES`
  (`tools/third_party_licenses.py`) and `SHA256SUMS`. The function names of
  a build are not in its archive but in the run's `symbols-<platform>`
  artifact ([running.md](running.md#crash-reports)).
- `testing::fuzz` runs a reader of outside bytes over seeded noise, and
  fails on a panic, 5 s without an answer or 256 MB held. A crate's
  `hostile_files.rs` is the table for a file reader without a test of its
  own. The suite's seeds are fixed. `nightly.yml`'s `fuzz` job draws new ones
  and runs 50 times the rounds: repeat a failure with the
  `VCOD_FUZZ_SEED` and `VCOD_FUZZ_ROUNDS` it prints.
- Each crate's integration tests are one binary named after the crate
  (`--test common`, `--test cod2`, `--test cod4`, `--test gsc`, `--test
  server`; `tests/main.rs`). A file's tests filter by its name (`--
  vehicle_ab::`). The client's unit tests live in its lib: `cargo test -p
  vcod --lib`.

## Trace tapes

A trace tape lets a pmove A/B gate replay in CI with no install. At an
install the gate's replay runs once with a recorder between pmove and the
world, which writes every collision query pmove asks and the answer it got
to `tests/fixtures/tapes/<capture>.tape`. Without the install the same
replay answers each query off the tape, and the first query that is not the
next one on the tape panics with both, so an edit that changes which traces
pmove makes fails there. Each tape's header holds the report the live
replay gave, and the taped test fails unless the replay gives it back and
passes the gate's own checks.

The seams: `vcod_common::tracetape` holds the tape and CoD1's codec, which
`MoveWorld::with_tape` puts behind `box_trace` and `point_contents` (CoD2's
pmove traces through the same `MoveWorld`); `vcod_cod4::pmove::tape::Taped`
is a `PmWorld` on a tape. The tape is text, one query per line, floats in
their shortest round-trip form, with two shorthands: `^k` repeats the entry
`k` back and `.` repeats a token of the last query of its kind. It holds
query and answer numbers only, no geometry. A weapon list beside it
(`weapons-*.txt`, or the CoD4 tape's header) keeps the numeric keys of the
weapons the captures carry and the ammo names of the rest.

| Test | Captures | Tape size |
|---|---|---|
| `moves_ab::the_taped_captures_replay_without_the_paks` | `moves-1.1` (ground, air, crouch, prone, strafes), `patchwalk-kerb-1.1` (steps up the kerb's patches, slides along them) | 849 KB, 425 KB |
| `ladder_ab::the_taped_ladder_climbs_without_the_paks` | `mp_ship-dm-ladder.txt` (climb, back down, strafe, let go, off the top) | 510 KB |
| `moves_ab::cod4_taped_moves_replay_without_the_zones` (`--test cod4`) | `play-1.7-walk.txt`, unarmed | 202 KB |

A change that moves pmove's queries or its result on purpose re-records
them at the installs (each test records first, then replays the new tape):

```
RECORD_TAPES=1 COD_DIR=<abs 1.1 install> cargo test -p vcod-server --test server -- the_taped_
RECORD_TAPES=1 COD4_DIR=<abs> cargo test -p vcod-cod4 --test cod4 -- cod4_taped_
```

Then run the live gates (`moves_ab::`, `ladder_ab::`, `cod4_moves_ab`): a
tape replays what the live replay did, and only the live gate says it still
matches retail.

## The gate runner

`tools/gate.sh [area...]` runs fmt, `tools/feature_drift.sh`,
`tools/lint_tools.sh`, both clippys and the suite at each install the
environment names: `COD_DIR` (1.1) with `COD2_DIR` and `COD4_DIR`,
then the server suite again at `COD_UO_DIR` (a stock-only UO tree) with
`COD2_DIR` and `COD4_DIR` unset, and there the UO tests of the client,
`vcod-common` and `vcod-gsc` (`uo_tests` in the script). It sets
`VCOD_REQUIRE_INSTALL` to match, so no test can skip an install it names;
at the 1.1 pass the UO and 1.5 tests do, and count as passed. Each area adds
the ignored gates of one row group below:
`nav`, `bots`, `render` (`LVP_ICD` points it at lavapipe), `cod2`, `cod4`.
A step passes only when cargo exited 0 with `test result: ok` lines that ran
tests: a binary that crashed prints no such line. An area with none of its
installs set exits 2 at once, and one with some of them lists the steps it
skipped. `CARGO_WRAP`
puts each cargo run under a wrapper (a memory-capped scope), `DRY=1`
prints the commands. The `nav` and `bots` steps run at most 8 tests at once,
fewer when the shell's cgroup has a memory limit: each test holds a server
with its map and nav graph, up to 1.2 GB.

`tools/feature_drift.sh` fails when `cargo tree -p <member>` resolves a
third-party crate with other features than `cargo tree --workspace`: each
such crate, and every crate above it, would build once per selection. A
member's own dependency takes the workspace's features on its
`[workspace.dependencies]` line; a crate no member names is pinned in
`crates/workspace-hack/Cargo.toml`, which `vcod-common` depends on. Run it
after a dependency change.

`tools/lint_tools.sh` runs shellcheck over the shell scripts of `tools/`
(without it, only a parse; CI has it), compiles the Python ones and runs
their unit tests. Under a second; run it after a change to a script.

## Other tools

The scripts under `tools/` no other section names:

| Tool | What it does |
|---|---|
| `cod4_perf.py` | Summarizes a `VCOD_FRAME_PROFILE` file or `cod4_perf.sh`'s output (Performance, below) |
| `bsp_append_entities.py`, `bsp_worldspawn_key.py` | Copy a CoD1 `.bsp` with entities appended or a worldspawn key added, the bytes `vcod_common::testing`'s `bsp_with_*` builds |
| `bsp_split_areas.py` | Copy a CoD1 `.bsp` with the open leafs under one node's front child moved to area 1, the bytes `vcod_common::testing::bsp_splitting_areas` builds |
| `efx_chains.py` | A census of the stock `.efx` chaining keys (`efx-grammar.md`) |
| `pair_sweep.py` | Pairs a `--probe-sweep` run's hits with the labels the server logged |
| `cod4_handshake_probe.py` | Walks retail `cod4_lnxded` through the handshake and logs each datagram (`cod4-handshake.md`) |
| `udp_relay.py` | The UDP relay `offlan_capture.sh` runs |
| `reflow_md.py` | Rewraps a doc's prose to 78 columns in place |
| `cod1_retail_demo.sh` | Records a demo with vcod against vcod-server and plays it in the build's retail client under Wine (1.1's or 1.5's `CoDMP.exe`, UO's `CoDUOMP.exe`), or plays `DEMO=<file.dm_N>`; fails without retail's `timedemo` line or on a drop, and counts the cgame's event-leak lines (`cod11-demos.md` 9.4). `COD_DIR=<1.1 install> tools/cod1_retail_demo.sh`, or `COD_DIR=<1.5/UO paks> COD_EXE_DIR=<1.5/UO install> tools/cod1_retail_demo.sh 1.5\|uo`, about 80 s; needs Wine and `kwin_wayland` (`docs/dev/retail.md`, "The CoD1 Windows clients") |

`cod4_perf.sh` and `cod4_soak.sh` serve the other games too (`GAME=cod1`,
`uo`, `cod2`), despite the names.

## Client tools

The client's tools are `vcod::tools`, built outside `cfg(test)` under the
crate's `testing` feature, so an edit to one rebuilds no unit test. One
example runs them by name: `cargo run -p vcod --features testing
--example client_tools -- <tool>` (without the feature cargo skips it).

| Tool | Env | What | Where |
|---|---|---|---|
| `cod4_map_sweep` | `COD4_DIR` | every stock map under every gametype (CoD4 map sweep, below) | `tools/cod4_sweep.rs` |
| `cod4_soak`, `cod2_soak` | `COD4_DIR`, `COD2_DIR` | the soaks; `tools/cod4_soak.sh` runs them a map a process (Soaks, below) | `tools/cod4_sweep.rs`, `tools/cod2_soak.rs` |
| `cod4_load_profile` | `COD4_DIR`, `VCOD_PROFILE_MAPS` | a CoD4 map change's zone load, each map loaded twice, with the heap and resident set between loads (Performance, below) | `tools/cod4_load.rs` |
| `cod2_map_census` | `COD2_DIR` | every stock CoD2 map (CoD2 map census, below) | `tools/cod2_census.rs` |
| `cod2_cull_profile`, `cod2_cell_walks_draw_alike`, `cod2_load_profile` | `COD2_DIR`, `VCOD_PROFILE_MAPS`, a Vulkan adapter (lavapipe will do) | the CoD2 cell walk's cost and holes, and the map load's stages (Performance, below) | `renderer/cod2_profile.rs` |

The rigs a tool shares with the live gates (`play/cod4_sweep.rs`,
`play/cod2_soak.rs`, the clock reads in `harness.rs`) stay in the crate
under `cfg(any(test, feature = "testing"))`.

## Refactor checks

`tools/move_check.sh <base> <head> <old-file>... [--into <path>]...`
proves a split commit only moved code: it compares the old files at
`<base>` with the files that received them at `<head>` (the old path, its
module directory, each `--into`), line by line after rustfmt. Its header
lists the differences it allows.

`tools/baselines.sh <out-dir>` records the `bot_match` digests, the
`nav_build` digests and each crate's test list at the installs the
environment names (`COD_DIR`, `COD_UO_DIR`, `COD2_DIR`, `COD4_DIR`; takes
`CARGO_WRAP` as `gate.sh` does). `tools/baselines.sh --compare <old-dir>
<new-dir>` prints what differs and exits 1 if anything does.

## Ignored tests: when to run them

`--ignored` always takes a name filter. Unfiltered it also starts the soaks
and the map sweep (minutes and gigabytes a map) and the two live browser
tests, which ask cod.pm's public master and every server it lists, and
broadcast on the LAN.

Every `#[ignore]` carries a reason (what it needs) and every ignored test is
named below, by name, prefix or `module::` filter. A filter in
`tools/gate.sh` or `tools/render_gate.sh` reaches it, or its reason starts
with `tool:` (a measurement or a census a person runs) or `live:` (it joins
a server outside this repo). `--test common ignored_tests_named` fails on
one that breaks either rule. An example that has tests (`bot_match`) sets
`test = true` in its crate's manifest, which puts them into `--tests`.

| Touching | Run | Cost |
|---|---|---|
| pmove, collision or nav | `cargo test -p vcod-server --test server -- --ignored nav_census::` | ~15 s at 1.1; ~2 min at UO |
| the nav rebuild's walk memo, or a collision query entry point | `cargo test -p vcod-server --lib -- --ignored nav::memo::` (UO install) | ~30 s |
| the bot guard posts (`bots::posts`'s `classify`) | `cargo test -p vcod-server --test server post_census -- --ignored --nocapture` (`post_census` at a 1.1 install, `post_census_uo` at a UO one; each returns at once at the other) | ~65 s at 1.1; ~18 min at UO |
| the cost of the guard posts' builds (`bots::posts`'s survey, outposts and cover lists, `Posts`' memo) | `cargo test -p vcod-server --release --test server -- --ignored --nocapture --test-threads 1 cover_build::` with `COD_DIR` (1.1 for `cover_build_11`, UO for `cover_build_uo`), `COD2_DIR` or `COD4_DIR`; each returns at once without its install | a timing, not a gate: per objective and band, wall ms, instructions, traces and a digest of the posts, equal only for equal lists; ~10 s at 1.1, ~2 min at UO, ~15 s for CoD2 or CoD4 |
| the cost of a bot's line-of-sight trace (`CollisionWorld::shot_trace`) | `cargo test -p vcod-server --release --test server trace_cost -- --ignored --nocapture` with `COD_DIR` (1.1, else UO), `COD2_DIR` and `COD4_DIR` set; a family without its install prints a skip | a timing, not a gate: it times 2000 traces at about 500, 1500 and 3000 units on one stock map per family (mp_carentan or mp_rhinevalley, mp_toujane, mp_crash), ~1 min with the graph builds |
| bots | `cargo test -p vcod-server --test server -- --ignored bots:: --skip bas_round` | ~20 s at 1.1; ~3 min at UO |
| S&D defenders retaking a planted bomb (`Bot::retake`, `bot_match`'s `RETAKE`) | `cargo test -p vcod-server --test server -- --ignored bots::a_retake_goes_in_by_two_ways_on_carentan` with `COD_DIR` at 1.1; it returns at once without it | ~3 s |
| bots answering a player's "Follow me" (`vc_bot_follow`) | `cargo test -p vcod-server --test server -- --ignored bots::a_follow_me_draws_escorts_on_carentan bots::escorts_` with `COD_DIR` at 1.1: the call, escorts that hold while the player looks about, and escorts that fall in again after a fight; they return at once without it. CoD4's call and the escort's "Yes sir" as a client hears and reads it: `cargo test -p vcod-server --lib a_cod4_follow_me_draws_an_escort` with `COD4_DIR`, not ignored | ~3 s; ~2 s for CoD4 |
| the bots' yells (`bots::yell`) | `cargo test -p vcod-server --lib -- yell balance_tests` and `cargo test -p vcod-server --test server -- bot_yells`, not ignored: each game's rows and the quiet, and a fighting bot's yell at the install `COD_DIR` holds (1.1, 1.5 or UO) and with `COD2_DIR`; a bot moved to the other team right after its yell, by the server's balancer or by `scr_teambalance` (`bots/balance_tests.rs`), at each install; with `COD4_DIR` each CoD4 row's alias and text as a client gets them | ~10 s |
| a bot stall's replay lines ("Bot scenarios") | `cargo test -p vcod-server --test server -- --ignored bot_scenario_replays` at a UO install (the fixture's are `uo`) | ~12 s |
| where bots' enemies come from (`BotView::enemy_from`: spawn sides by gametype) | `cargo test -p vcod-server --test server -- --ignored bot_enemy_from::` with `COD2_DIR` (toujane `sd`) and `COD4_DIR` (crash `sd`); each returns at once without its install. CoD1's spawn classes: `nav::spawns` in the lib suite, not ignored | ~10 s per test, most of it the nav graph build |
| UO bot objectives (`sd`, `ctf`, `dom`, `hq`, `bas`) | `cargo test -p vcod-server --test server -- --ignored bot_objectives::` at a UO install | ~50 s |
| the bots' driver or its threads | `cargo test -p vcod-server --test server -- bot_threads::` (not ignored; each install it finds; one match an engine: 1.1 and CoD2 `sd`, UO `ctf`, CoD4 `dom`) | ~16 s with the 1.1, CoD2 and CoD4 installs, most of it their nav graph builds |
| the takers' deal in UO `bas`, or the threads there | `cargo test -p vcod-server --test server -- --ignored bot_threads::uo_bas` at a UO install | 26 to 44 s on a busy machine, half of it mp_ponyri's nav graph |
| UO bot vehicles | `-- --ignored bot_vehicles::` at a UO install | ~21 s |
| CoD4 bots | `cargo test -p vcod-server --lib -- --ignored cod4::bots::` (`COD4_DIR`) | ~14 s, most of it the mp_crash match |
| CoD2 bots | `cargo test -p vcod-server --lib -- --ignored cod2::bots::` (`COD2_DIR`) | ~1 s |
| the bots' S&D fuse and defuse hold (`BotWorld::bomb_fuse_ms`, `BotWorld::defuse_ms`) | `the_fuse_matches_the_stock_script` and `the_defuse_time_matches_the_stock_script`, one pair per engine, each against its install's stock `sd.gsc`: in `bots::` above at a 1.1, 1.5 or UO install (UO's `uo/` and its `main/` both, with `the_bomb_times_are_none_off_sd`), in `cod2::bots::` (`COD2_DIR`) and in `cod4::bots::` (`COD4_DIR`); each returns at once without its install | each loads a level: ~1 s at 1.1, ~1.5 s at UO, ~1 s for CoD2, ~2 s for CoD4 |
| CoD4 bot sprints (`bots::cod4::sprint_key`, `BotView::breath`) | `cargo test -p vcod-server --lib -- cod4::bots::tests::cod4_bots_sprint_to_dom_flags_and_capture_them` (`COD4_DIR`). It is not ignored: the lib suite runs it whenever `COD4_DIR` is set (the gate's suite step), and `--ignored cod4::bots::` above does not | ~10 s with the graph build |
| CoD4 hit boxes per map | `--lib -- --ignored cod4_every_map_poses_both_teams` (`COD4_DIR`) | ~22 s |
| CoD2 gametypes | `--lib -- --ignored cod2_gametype_census` (`COD2_DIR`) | ~18 s |
| CoD2 play: level effects, model pipelines, view weapons, muzzle flash and brass | `tools/render_gate.sh --ignored`, or `VCOD_REQUIRE_GPU=1 cargo test -p vcod --lib -- --ignored play::cod2_soak::cod2_live_` (`COD2_DIR`, a Vulkan adapter) | each plays 16 ms frames for its seconds after the spawn, client and server on one `sim` clock (`harness::run_held`), with a 120 to 180 s deadline on it |
| shaders or render layouts | `cargo test -p vcod --lib -- renderer::pipeline_check` (not ignored: it skips without a Vulkan adapter; lavapipe env below) | ~25 s on lavapipe |
| a draw path, the CoD4 session's frame, effects, the scope or a cheat cvar that culls | the live render tests, by name with the same env, or all of them with `tools/render_gate.sh`, which needs `COD_DIR`, `COD2_DIR` and `COD4_DIR` (not ignored either) | on lavapipe 9 to 20 s for a CoD4 session, most of it the server's and the client's map load; 2 to 16 s for one without a server |
| CoD2 maps, CoD2 load path | `client_tools cod2_map_census`, `cod2_load_profile` | |
| CoD4 maps, gametypes | `client_tools cod4_map_sweep` (below) | 6-8 min and ~3 GB a map |
| the CoD4x join (`net::conn`'s 21 dialect, `net::reliable::Link`) | `COD4X_DEDRUN=<the release's cod4x18_dedrun> cargo test -p vcod --lib -- --ignored --exact play::cod4::tests::cod4x::cod4x_live_join_spawns_and_leaves` (`COD4_DIR`; `COD4X_OUT=<dir>` keeps the capture) | ~12 s past the build |
| the CoD4x join's gamestate timeout (`conn::GAMESTATE_WAIT`) | the same with `--exact play::cod4::tests::cod4x::cod4x_live_withheld_gamestate_times_out` | ~22 s past the build |
| CoD4x downloads (`net::download`'s `XDownloadMsg`, `XAsk`, `Downloads::on_side`) | the same with `--exact play::cod4::tests::cod4x::cod4x_live_download_fetches_the_mods_files` (a mod under `fs_game mods/vcodx`, www, side channel and op 7) | ~55 s past the build |
| a CoD4x download refusal (`sv_allowDownload 0`) | the same with `--exact play::cod4::tests::cod4x::cod4x_live_download_refused_ends_the_join` | ~10 s past the build |
| CoD4x `sv_wwwDlDisconnected` (the reconnects on one qport) | the same with `--exact play::cod4::tests::cod4x::cod4x_live_www_disconnected_reconnects` | ~20 s past the build |
| the CoD4 voice relay against retail (`voice::VoiceLink`, `net::voice`'s `v` packets) | `COD4_LNXDED_DIR=<the 1.7 dedicated server's directory> cargo test -p vcod --lib -- --ignored --exact play::cod4::tests::voice::cod4_retail_voice_relays_the_talker_and_marks_no_snapshot_bit` (`COD4_DIR`; `COD4X_OUT=<dir>` keeps the capture; cod4-voice.md 2.1) | ~15 s past the build |

`nav_census` builds every stock nav graph once: the 12 base maps at a 1.1
or 1.5 install, the 19 United Offensive maps at a UO install, where the
five `bas` maps' charge rooms are checked on the same graphs. A UO
install's `main/` holds the 12 base maps byte for byte, so the base
census returns at once there (`testing::stock_maps_fs`), as the nav unit
tests on those maps do.
`post_census` and `post_census_uo` boot four bots on each stock map and
objective gametype (`sd`, `re` at 1.1; `sd`, `re`, `ctf`, `dom`, `hq`, `bas`
at UO), run 600 ticks, and print per objective and way in the posts that are
hull down, corners, open and blind. They assert only that more than 0
objectives were counted: 50 at 1.1, 214 at UO.
`server/tests/bots.rs` and `bot_vehicles.rs` hold one map scenario a test,
a graph build each; their doc comments name the map and the gametype, and
the UO ones return at once at a 1.1 install. In the `bas` rounds
`BAS_HEALTH=24500` plays stock base health, `BAS_MAP=all` the five stock
bas maps, `BOTS_SEED=` another seed. Each `#[ignore]` reason there quotes the test's
own dev-profile wall, run alone under `tmp/mg/heavy.sh` (2026-11-21): the
`bas` rounds take 2 to 3 min each, the rest under 45 s.

A bot test that asserts an outcome stands on no one seed's draw. Where a
draw decides it, the test pins the draw (`a_bot_fires_rockets_at_an_enemy_tank`
pins its rockets' spread) or passes on the first of a seed set that gets
there (the UO `ctf` tests). The three mp_ship tests in `bots.rs` and the
single-seed tests in `bot_objectives.rs` passed on each of seeds 1 to 16
at both installs (2026-12-01); sweep a new single-seed test the same way
before it lands.

Measurements and by-hand tools, not gates. Each prints what it measured;
its doc comment says what it reads and which env vars drive it.

| Test | Area | Doc |
|---|---|---|
| `the_mover_replays_the_fixture_named_by_slope_fixture` | 1.1 slope replays (panics without `SLOPE_FIXTURE`) | `playerstate_slope_ab.rs` |
| `recover_game_seed`, `recover_spread_seed`, `recover_rocket_seed` | CoD4 and CoD2 seed searches | their doc comments |
| `leaf_order_census` | CoD1 leaf walk order (`LEAF_MAPS`, `LEAF_SAMPLES`) | bsp-ibsp59-format.md |
| `stock_sun_keep`, `regional_sun_keep` | CoD1 sun keep | cod11-light-grid-and-leaf-lights.md 12 |
| `client_tools cod2_cull_profile`, `cod2_cell_walks_draw_alike` (lavapipe), `cell_walks_side_by_side` (`vcod-cod2`) | CoD2 cell walk (`VCOD_PROFILE_MAPS`) | cod2-client-perf.md 8, 9 |
| `lit_pipeline_register_census` | CoD4 shader registers on a driver | cod4-client-perf.md 29 |
| `spawn_wave` | the gsc interpreter | "The gsc interpreter" below |

By-hand tools behind an env var: each is `#[ignore = "tool: set <VAR>"]`
and panics with that line when run without it.

| Test | Var | What | Where |
|---|---|---|---|
| `cod4_browser_against_a_named_server` | `COD4_BROWSER_SERVER=ip:port` (and `COD4_BROWSER_BROADCAST`) | the CoD4 browser's Local and Server Info lists against one server, retail in its namespace | `play/cod4_menus/browser.rs` |
| `bench_the_pose` | `SKEL_BENCH=1` | the CoD2 skeleton walk and build times (`COD2_DIR`) | `cod2/tests/skel_ab.rs` |
| `cull_census` | `CULL_CENSUS=<map>` (`CULL_OLD`, `CULL_TURN`) | CoD4 culled triangles over the spawn views | `cod4/tests/cull_census.rs` |
| `cull_census_view` | `CULL_VIEW=<spec>` | the same for one view | `cod4/tests/cull_census.rs` |
| `cull_techsets` | `CULL_TECHSETS=<map>` | triangles and batches by techset (cod4-client-perf.md 21) | `cod4/tests/cull_census.rs` |
| `cull_draws` | `CULL_DRAWS=<map>` (`CULL_DRAWS_VIEWS`) | 1.7's draw surface count over the views | `cod4/tests/cull_census.rs` |
| `an_env_named_capture_reencodes` | `COD4_REENCODE=<capture>` | any capture through the reencode gate | `cod4/tests/net_decode.rs` |
| `spawn_sweep` | `VIS_RAYS=<map>` | CoD4 visibility rays from the spawns | `cod4/tests/vis_rays.rs` |
| `wire_capture_from_env` | `WIRE_GT_DIR=<dir>` (`WIRE_MAP`, `WIRE_GT`, `WIRE_SEED`, `WIRE_KILL`) | a CoD2 wire capture outside the fixtures through the wire gate (cod2-protocol.md) | `server/src/cod2/wire_ab.rs` |

Never run by an agent: `master_list_live` (cod.pm's public master and every
server it lists) and `lan_scan_live` (a LAN broadcast). Both panic unless
`VCOD_LIVE_NET=1` is set as well.

Times are dev-profile test wall on a 30-thread box, the binary built.
These gates run in the dev profile, which the suite has already built:
`--release` would compile vcod-common, vcod-cod4 and vcod-server a second
time for runs it speeds up by a few seconds. Measured 2026-11-21 (rustc
1.100, 8 jobs under `tmp/mg/heavy.sh`, test time from `finished in`):

| Gate | Dev | Release |
|---|---|---|
| `nav_census::` at 1.1 | 14.4 s | 11.8 s |
| `nav_census::` at UO (36 graph builds then, 19 since 2026-12-06) | 150.0 s | 111.4 s |
| `bots::` at 1.1 | 9.6 s | 7.7 s |
| `bots::` at UO | 387.5 s | 334.4 s |
| `bot_vehicles::` at UO | 15.8 s | |
| `bot_threads::` (1.1, CoD2, CoD4) | 13.3 s | 10.5 s |
| `cod4::bots::` | 4.1 s | 2.9 s |
| `cod2_gametype_census` | 18.3 s | 15.6 s |
| `cod4_every_map_poses_both_teams` | 21.5 s | 17.7 s |
| rebuild of `--test server --lib` after an edit in vcod-common's `pmove()` | 7.5 s | 68.7 s |
| the same after an edit in vcod-server's `Bot::think` | 27.3 s | 60.0 s |
| cold release build of `--test server`, then `--lib` | | 75.5 s, 40.5 s |

Each row's dev run stays under the release rebuild it saves. Only the
whole set at both installs comes out about 40 s ahead in release (618 s
against 511 s and a 70 s rebuild), and the suite already pays the dev
build. `bot_match`, `nav_build` and the gsc bench are measurements, not
gates, and stay in release.

The bit-exact gates (`moves_ab`, `cod4_moves_ab`, `cod4_combat_ab`,
`trace_ab`, `nav_census`) were tuned on the host's glibc. Only `sinf` and
`cosf` are pinned (`vcod_common::libm`, cod4-pmove.md 13.2); `atan2`,
`tan`, `acos`, `pow` and the rest come from the platform's libm, whose
results Rust does not promise across versions. A gate that fails after a
glibc update or on another distro, with no code change, is that before it
is a regression: name `ldd --version` in the report.

CoD4's pmove self-pins (`moves_pins.rs`, `jump_pins.rs`, the
`pmove_single` cases, the charge pick and the legs' anim pick) hold the
model's own output where no capture reaches, not retail's. Each checks a
digest through `pmove::pin::Pin`; a miss prints the first steps and
fields that differ from `crates/cod4/tests/fixtures/pins/<name>.txt`.
After an intended change, update the digest and rerun with `PIN_DUMP=1`
to rewrite the fixtures.

## Headless render: pipeline_check

`renderer::pipeline_check` builds the real `Renderer` headless and draws a
CoD1, a CoD2 and a CoD4 frame under wgpu validation. Its gates are plain
`#[test]`s, not ignored: they need a Vulkan (not GL) adapter with BC
textures, and without one each prints `skipped` and passes, as every
headless render test does; `VCOD_REQUIRE_GPU=1` fails them instead, as
CI sets it on lavapipe. A map-loading live render test takes
`pipeline_check::live_session_slot()` first, one at a time; without an
adapter that returns `None` and the test ends before it loads a map.
`cod4_fly`'s `the_render_tests_maps_build_their_session_levels` builds the
levels of the CoD4 maps only those tests play, with no renderer.
On lavapipe ([Host setup](#host-setup)):
`VK_DRIVER_FILES=$LVP_ICD WGPU_BACKEND=vulkan GALLIVM_PERF=nopt`. Run it
after any shader or layout change. A render test that passes headless can
still draw wrong live; a change to a draw path also needs a test through the
session or replay path.

`tools/render_gate.sh` (`tools/gate.sh`'s `render` area) runs every test
that needs an adapter and fails without one, or without an install
(`VCOD_REQUIRE_INSTALL` names fewer): first the headless ones
(`pipeline_check`, the shaders against their HLSL, the buffers) in one
process, then the live sessions (`*_live.rs` and the few beside what they
test) shared over `LIVE_JOBS` processes, up to 3.6 GB each. `--ignored` adds
CoD2's (`cod2_live_`). The one on UO's paks (`pipeline_check::uo::`) runs in
`tools/gate.sh`'s `render` area with `COD_UO_DIR` set. The script lists
their modules, and `pipeline_check`'s
`every_test_that_draws_is_in_the_render_gate` fails on one it lacks. A live
test draws only the frames it reads: on lavapipe one of 640 by 384 at four
samples takes most of a second.

What the frame checks see:

- `VCOD_FRAME_DIGEST` (`frame_digest.rs`) hashes what the frame hands the
  renderer (view, view weapon, entities, HUD list, sounds, effects,
  console), never a pixel. A shader-only change leaves it the same.
  Under it the menus' colour pulses and edit cursor blink run on the
  drawn `serverTime` (`Ui::set_digest_clock`), so a menu up during a
  replay digests the same twice.
- `VCOD_C1_SHOTS=<dir>` writes CoD1 frames as TGAs for a byte compare
  across builds. `cod1_renderer_builds_and_draws_without_validation_errors`
  writes `mp_carentan.tga` at the renderer's default identityLight 0.5
  (full screen) with every vcod pass on, `vc_bicubic` included.
  `cod1_identity_ramp_frame_matches_the_gamma_pass_and_the_prepass` writes
  `mp_carentan_windowed.tga` at identityLight 1 with `vc_bicubic` 0, the
  only frame through the windowed lightmap shift (`lightmap_lit`,
  cod11-gamma.md 4). Before it, f1808d2b9 changed every windowed CoD1
  lightmap and left both the digest and the one shot the same.
  `cod1_linear_fog_end_culls_the_world_walk` writes `mp_pavlov_fog_end.tga`,
  mp_pavlov from above under its own linear fog, the walk cut at the
  fog's end (cod11-shader-scripts.md 8.4.1).
  `cod1_door_mid_swing_shot` writes `mp_chateau_gate_swing.tga`, a brush
  model drawn moved under a dynamic light, and
  `cod1_vc_shadows_entity_casters_shot` `mp_carentan_vc_shadows.tga`, a
  body casting through `vc_shadows`. `cod2_door_mid_swing_shot`
  (`mp_brecourt_wall_swing.tga`) and `cod4_ssao_split_shot`
  (`mp_crash_ssao.tga`, the scene pass split for SSAO) write under
  `VCOD_C4_SHOTS`.

## CoD2 map census

`COD2_DIR=... cargo run -p vcod --features testing --example client_tools --
cod2_map_census` runs
every stock CoD2 map through vcod-server, a spectating client, a headless
frame (lavapipe env and `nice` as for `pipeline_check`;
`VCOD_CENSUS_FRAMES=0` skips it) and a walk from each spawn. It writes its
table, frames and per-map warnings to `tmp/cod2-map-census/`
(`tools/cod2_census.rs` header).

## CoD4 map sweep

`COD4_DIR=... cargo run -p vcod --features testing --example client_tools --
cod4_map_sweep` runs every stock CoD4 map under war, dm, sd, sab, dom and koth.
Per map: a vcod-server with six shooting bots rotating through the six
gametypes (30 s limits) and one client playing it through `Cod4Client::pump`
into a headless renderer (lavapipe env as for `pipeline_check`).

- Output: `tmp/cod4-map-sweep/summary.md`, the per-pair table (load, end,
  rotate, client spawn, script errors, bot stalls, client and server
  warnings, panics) and the ranked errors.
- Run one map a process (`VCOD_SWEEP_MAPS=<map>`, `VCOD_SWEEP_JOBS=1`) under
  `taskset -c 0-7` with `LP_NUM_THREADS=1` (`tools/cod4_sweep.rs` header).

## CoD4 live tests

The `cod4_live_*` tests (`COD4_DIR`) each run a CoD4 vcod-server and client
in process, on `crate::harness`'s `sim` clock (`src/harness.rs`; the CoD4
joins and war pairs on it are `play/cod4/live.rs`).

- A test's loops count frames its own sleeps move. Under load it runs slower,
  never out of time; only `sim::Clock::sleep`'s 60 s wall assert stops a
  stalled one.
- The clock does not make loopback UDP reliable: a loaded machine can still
  lose a packet. An input whose edge rides one cmd (the location selector's
  confirm, `live_streaks::selector_attack`) is pressed again until its
  effect shows, or one lost packet hangs the test to its limit.
- A test takes one of `harness::live_slot`'s slots before it
  builds its server, five unless `VCOD_LIVE_SLOTS` says otherwise, so a run
  at any `--test-threads` holds at most five sessions at up to 0.8 GB each.
  Against three slots, five took 8 to 33% off the client suite's time at
  the same peak: the other test threads wait for one.
- The stock zones and mp_crash's are walked once a process
  ([assets.md](assets.md)); mp_crash's prediction world and weapon table
  and each map's HUD zones are read once a run (`play::cod4::live`'s
  `crash_world` and `crash_weapons`, `Cod4Hud::load`): a test takes those
  before a load of its own. One whose client loads a whole level itself,
  1.2 GB at the peak, holds `harness::level_load`, so they run one at a
  time. A slot let go trims the heap, or glibc keeps 2 GB of the sessions'
  freed memory. The whole client suite at 8 test threads peaks at about 5
  GB.
- Run the CoD4 client tests once. Two such test binaries side by side under
  one memory cap (a 1.1 and a UO pass of the same suite, both with
  `COD4_DIR` set) swap and crawl for an hour instead of failing. Leave
  `COD4_DIR` unset for a CoD1 or CoD2 pass.
- Only the client's sleeps move the clock, never the wall. A client that
  computes, loads or blocks still runs no server frame, and every serve loop
  builds the bots' graph inline. A helper thread on the wall (`live_www`'s
  HTTP server) holds the server's frames while it works, or the client's
  waits run the level minutes ahead of it.
- A live test runs its server through `harness::run_held`, never on a thread
  of its own pacing frames by `Instant`: under load such a client's
  deadlines run out before it spawns. The browser's and the front end's
  `TestServer` serves on a `sim` clock it puts the starting thread on, and
  a `cod4_loading::Loader`'s worker runs on its starter's clock: the thread
  polling the loader waits off the clock, so only the worker moves it. `play/cod4_sweep.rs`'s `rig` and
  `answer_menu` wait on the thread's `sim` clock, the wall off one (the
  sweep and the soak).
- `play::cod4::tests::cod4x`'s live tests are the exception: they join the
  CoD4x release on the wall clock. Each runs `tools/cod4x_capture.sh` and
  its own binary again inside that script's namespace
  (`COD4X_INNER_ADDR`, `COD4X_INNER_OUT` the capture's directory), where
  the second run joins (cod4x-protocol.md 18.3 to 18.5).
- CoD2's live tests (`cod2_live_*`, `COD2_DIR`) run on the same clock:
  `play::cod2::clock_now` is the session's, and `harness::run_held` serves a
  `Cod2Server` (`harness::Held`: `drain_console`, then the frame). A
  `Connecting`'s worker runs on its starter's clock, the starter waiting
  off it while the worker runs; the load pump (`Cod2Session::pump`) reads
  the clock but sleeps on the wall, so a map's load takes no clock time.
- A live test that writes frames (`VCOD_C4_SHOTS`) runs through
  `harness::run_held`, each frame loop sleeping its 16 ms first. The client
  reads the session's clock through `play::cod4::clock_now`, never
  `Instant`. Three runs of one build then write the same bytes for every
  frame (cod4-client-perf.md 39).

## Soaks

Each soak plays every stock map for minutes through the real client frame and
writes a `soak.md`. The soak, perf and off-LAN scripts first check the host
tools and the built binaries they run (`tools/lib.sh`) and exit 2 naming
the one missing.

### CoD4

`tools/cod4_soak.sh <outdir> [map...]` (`COD4_DIR`, the lavapipe env; `WRAP`
names a wrapper command, default `nice -n 10`) builds the `client_tools`
example and runs its `cod4_soak` (`tools/cod4_sweep.rs`).

- One map a process: war, dm, sd, koth and sab at 3 min limits.
- The client plays as a player through `main`'s whole CoD4 frame, render and
  HUD included: it walks nav paths, fires, throws, dies, respawns, opens the
  board and the Esc menu.
- `soak.md` adds the player's counts, wgpu errors, problem debug lines, audio
  misses, client frames and server ticks past 100 ms, and the resident set
  per level (a `soak rss:` line at each load). Under `LD_PRELOAD` jemalloc
  with `MALLOC_CONF=prof:true` it also dumps a heap profile there
  (cod4-client-perf.md 23).
- About 20 minutes and 3.5 GB a map. What it found: `cod4-map-sweep.md` 5.

### CoD1 and UO

`tools/cod1_soak.sh <outdir> [map...]` (`COD_DIR`, `UO=1`, `LVP_ICD`,
`MINUTES`, `GAMETYPES`).

- Per map: a vcod-server with six shooting bots rotating through every
  gametype the map's arena lists, and the real `vcod` on a nested
  `kwin_wayland --virtual` joined as axis and played by `VCOD_SOAK`
  (`play::cod1_soak`) through `main`'s whole frame.
- `tools/cod1_soak.py <outdir>` writes `soak.md`: stalls by part and action,
  first in-game frame, warnings, script errors, panics, server ticks,
  resident set per level.
- About 6 minutes a 1.1 map and 11 a UO map at `MINUTES=1` (`UO=1 JOBS=2`:
  all nineteen in 105 minutes).
- The log lines that are no fault of vcod's: `cod11-client-soak.md` 4.

### CoD2

`tools/cod2_soak.sh <outdir> [map...]` (`COD2_DIR`, the same env;
`cod4_soak.sh` with `GAME=cod2`) runs `play::cod2_soak` on the same harness.

- Per map: vcod-server `--game cod2` with six shooting bots rotates through
  dm, tdm, sd, ctf and hq (`VCOD_SOAK_MINUTES`), and the client plays through
  `main`'s `Mode::Cod2` frame.
- Same `soak.md` columns, plus the frames past a level's first 5 s that
  built a mark material or loaded an fx image.
- Each map load logs a `soak rss:` line (resident set and malloc's live
  bytes). A repeated `VCOD_SWEEP_GAMETYPES` list runs a map round more than
  once.
- About 10 minutes and 2 GB a map at 2 min limits. What it found:
  `cod2-client-perf.md` 5 to 7.

## Performance

- `VCOD_FRAME_PROFILE=<path>` on `vcod` writes each frame's CPU ms by stage
  (net, bodies, fx, hud, cull, encode...), its counts and its GPU ms per pass
  group (`frame_prof`).
- `tools/cod4_perf.sh <outdir> <map> <secs>` runs a server with 12
  shooting bots and a spectating client under it in a nested kwin, and
  prints the summary. It runs every game (`GAME=`), a real GPU in the
  current session (`SESSION=1`), a one-setting-a-pass sweep (`SWEEP=1`)
  and a gunner's fight on a mounted gun (`MG=`, `cod4-client-perf.md` 44);
  its header lists every knob, and `cod4-client-perf.md` 25 the sweep's
  columns. The summary ends with the frames over 25 and 50 ms and the
  longest with the stages that held them; with `VCOD_TICK_PROFILE_MS` set
  it lines them up with the server's long ticks.
- `tools/cod4_perf_kit.sh` takes `cod4_perf.sh` to another Linux box with
  a real card. `build <bindir>` builds release `vcod` and `vcod-server` in
  an `ubuntu:22.04` podman container (glibc 2.35, where a host build needs
  the host's). `pack <bindir> <out.tar.gz>` makes the kit. On the other
  box, `COD4_DIR=<install> ./run.sh <outdir>` runs the fight, the turned
  view and the 60-bot gunner's fight (`cod4-client-perf.md` 38, 36, 44),
  records the system, and writes `verdict.txt`. For each scenario, the
  verdict says whether the CPU or the GPU holds the frame, and how much of
  it `encode` + `finish` take.
- An A/B on one card alternates the two builds one round of scenarios at
  a time (`BIN=` each side's binaries): run to run, the fight's medians
  spread wider than most changes move them (`cod4-client-perf.md` 53.3,
  54.5). Judge on turn and mg60; the fight follows a random bot. Running
  the kit's container builds on both boxes compares the same binaries.
- What the measurements decided: `cod4-client-perf.md`,
  `cod2-client-perf.md`, `cod11-client-perf.md`.
- Shot compare: a draw-path change that should not move a pixel is held
  to the frames the shot tests write. Run them once per build, each
  install on its own (`COD_DIR` at 1.1, then at UO, `COD2_DIR`,
  `COD4_DIR`), with `VCOD_REQUIRE_GPU=1`, `VCOD_C1_SHOTS` and
  `VCOD_C4_SHOTS` at one directory per build and install: the shot tests
  of `renderer::pipeline_check` ([Headless render](#headless-render-pipeline_check)),
  `renderer::cod4_live::`, `renderer::cod4_worldfx_live::` and
  `cod4_live_crossfire_draw_census`, through `cargo test -p vcod --lib`.
  Then `cmp` every `.tga`, `.ppm`, `.png` and `.f32` file against the
  other build's. Two runs of one build write the same bytes
  (`cod4-client-perf.md` 39), so a differing file is the change. Do it on
  lavapipe and on a real card.
- `client_tools cod2_load_profile` (`renderer/cod2_profile.rs`, run on
  lavapipe as `pipeline_check` is, in release) loads three CoD2 maps twice
  through the renderer, the prediction's collision and the first draw, and
  prints a digest of every texture uploaded and the paks the load marked. A
  load made faster keeps both, unless it stops uploading an image nothing
  binds: then the paks hold and the frames stay byte for byte.
- `client_tools cod4_load_profile` (`tools/cod4_load.rs`, in release, no
  adapter) loads each of `VCOD_PROFILE_MAPS` (`mp_crash mp_crossfire`)
  as a map change does, the list twice, and prints each load's time and
  the heap and resident set once it is dropped; the stage lines log at
  info.

## Bots

Bot play is measured, not eyeballed. Retail has no bots, so these are the
only yardstick.

No gate test asserts the outcome of free play under a fixed seed. A gate
test puts the bots into a set state (a scenario line, a unit test) and checks
one rule: any change to a random draw plays a seeded match out afresh, so a
red there names no rule and no culprit. Free play is judged over many
matches; a red there opens a ticket and reverts nothing. The three
`bas_round` tests are free play: run them by name for a change to `bas`
play, they are in no gate.

- `cargo run --release -p vcod-server --example bot_match -- [seed...]
  [KEY=VALUE...]` runs seeded bot-vs-bot matches in every game. It is the
  one bot measuring tool: extend it rather than add another example. Its
  `KNOBS` table is the one list of knobs, which an unknown key prints.
  `DIGEST=1` is the check that a refactor moved no bot; `TICKSTATS=insns`
  and `SPIKE_MS` the tick's cost on a loaded machine (cod4-server-frame.md
  9.1), and `TICKDUMP=<dir>` each tick's phases to a TSV, to read which
  ticks make a percentile and what ran in them; `VCOD_BOT_THREADS=1` runs the bots' pass serial, with the threaded
  run's digests, and is the default when matches run side by side (`JOBS`). Each match prints one line, then totals by team, by
  skill and by arm. Kills, deaths, suicides and team kills, damage, time
  to kill and accuracy come off the script's `logPrint` lines (`K;`,
  `D;`, `W;`, `A;`) and the bots' bodies. `stalled` counts bot-ticks
  whose last 12 s lie within 150 units of the first, as `ship_stalls`
  does; `held` is the share where the bot held still on purpose. `ended`
  counts matches that reached their end inside `TICKS`. Each match also
  prints a `sight` line per arm (on CoD2 and CoD4 per team, per arm once
  any arm is one-sided): how often a
  bot is already looking when a line to a foe opens after a quiet spell,
  who spots first, the ticks to aim, and the sights nobody answers;
  `SIGHTS=0` turns it off for the crowd and CPU runs. `SIGHT_SPLIT=1`
  adds a `split` line per onset with a stiller: each side's brain state,
  speed, angle off its view to the other, eye height, the other's motion
  across its line of sight, the range, and who held the other first (`S`, `M`,
  `T` a tie, `N` neither within 60 ticks), and after each a `split-cue`
  line: whether the stiller fights another enemy, that one's range and
  whether it lies in the central view, and the flat angles from the
  mover's bearing to the stiller's freshest and nearest read board
  contact, its `enemy_from` and its post's watch. `BOARD_WRITE=1` writes
  both sides' boards in every gametype, read or not, so the board cues
  print where no bot reads one (`RETAKE=` or `PUSH=` in S&D, a look
  under `EYES_LOOK` in any mode). `EYES_SPOT`,
  `EYES_ROLL`, `EYES_SIDES`, `EYES_GUARD`, `EYES_LOOK` and `EYES_SWITCH`
  (`0` or `1`) set one part of `EYES=` where given. A feature arm
  (`COVER=`, `RETREAT=`, `AWARE=` and the like, listed by `KNOBS`) is
  `all`, `none`, `axis`, `allies` or `alt` (axis on odd seeds, allies on
  even), and a one-sided run adds a row per arm. CoD4 `sd` swaps the sides
  every `scr_sd_roundswitch` rounds, so its team wins say nothing of the
  attackers: each match prints `sd rounds attackers A defenders D`, the
  side read off `game["attackers"]` as each round ends. Every `sd` match,
  on every engine, prints per key an `sd attack` and an `sd defend` line
  keyed the same way (deaths before the plant, planter and defuser deaths,
  planted rounds won, the attackers' steps an enemy bot heard near a
  site before the plant, the defenders' median time in to the bomb), the
  counter lines `sd plant-guard`, `sd push`, `sd step-looks`, and `sd
  step-src`, `sd step-only` and `sd step-free` (the heard steps by what
  held the attacker's quiet stretch shut, read as if `QUIET` were on;
  `LOCKSTEP` on) for the attackers, and `sd retake`, `sd retake-frag`,
  `sd retake-why`, `sd retake-go` and `sd planted-alive` (the
  defenders), and under `SIGHTS` an `sd bomb-line` share; `SdRoles` in
  the example defines each. A respawn match prints one line a team, keyed
  by team or, with an arm one-sided, by arm: `tdm` (`tdm`, `war`: the
  playing bot-ticks, those roaming with nothing else to do, the median
  time from a spawn to the first fight), `zone` (`dom`, `hq`, `koth`:
  zone-ticks held of those up, then a `zone captures` line a team: its
  captures and the zone-ticks it waited for them), `ctf` (ticks carrying
  the other flag, captures, ticks the own flag is home, then a
  `ctf drops` line a team: its carries ended short of a capture, those
  it picked up again before the flag went home, the ticks the flag lay
  out before each, and the carry ticks with a playing teammate within
  500 u of the carrier), `sab` (plants, detonations, defuses, carriers
  killed, then a `sab escort` line a team: its bot-ticks dealt as the
  carrier's escort and those within 500 u of him (both 0, as no deal
  reaches `sab`), its ticks carrying the bomb and those with a teammate
  within 500 u, and the ticks from each plant's pickup to it) and `bas`
  (bases breached and killed, plants, defuses,
  then a `bas room` line a team: the ticks a base of the other side lay
  breached with no charge, its playing bot-ticks within 500 u of that
  base's charge spot and the ticks with two or more there; the same at a
  charge ticking on its own base; and its bot-ticks dealt a taker's
  part), each with the team's deaths; `Respawn` in the example defines
  each. `ROAM=` is the `tdm` and `war` roam scored by the threat board
  (on unless set to `none`). `DOMTAKE=` sets the takers' deal in `dom`
  (not `koth`): two bots (three on CoD4) take each flag not their side's,
  nearest the side first; two more hold far posts round each held flag,
  those shown losing first (with none held, round the open flag nearest
  the side), and the rest occupy an open flag by rank as before (on unless
  set to `none`). The `zone` line's `takers` counts the bot-ticks playing
  a taker's part, 0 on `hq` and `koth`, which have no deal. No mode's deal
  gives a part to a bot escorting a player. `BASTAKE=` sets the takers'
  deal in `bas`: at a charge ticking on one of the side's bases that a
  defuse can still beat, the defend half and the bots near it whose run
  and hold fit in the time left are dealt, the nearest defuses and the
  rest hold its room; else at each base of the other side breached with no
  charge, the attack half is dealt, the nearest plants, up to two more hold
  its room and the rest play as before. A plant under way goes on when the
  deal turns to a defuse. A tank's driver, a dry bot's fetch, a post whose
  pick is a charge of its side's or a standing base it holds a rocket for,
  and the defend half on a standing base play as before; a tank's driver
  with a base left to shell is not dealt, nor is any bot at
  `vc_bot_shoot 0` (on unless set to `none`).
  `lockstep` lines (`{key}: lockstep P% of N side S`) key as the lines
  above. A `{team}: lockstep-team ...` line a team (`axis`, `allies`)
  counts the same goal changes by team: 1.1 and UO key an armless run's
  `lockstep` `control` for both teams, so a one-sided arm's line compares
  against the base's `lockstep-team` line of its team. A bot dealt a ctf
  carrier's escort changes goal with him by design, so neither line counts
  its goal changes, alone or as another bot's partner.
- `bot_match` prints one `<map> seed N: fall <start|death> x y z` line
  per `MOD_FALLING` death. The spot is the body's last
  position on the ground or a ladder, so where the fall began (`start`);
  with none on record it is the death position (`death`). `ship_stalls`
  prints its `fell [from] -> [to]` lines, the spell's start. The
  measurement scripts write these to `falls.tsv` beside `rows.tsv` (`set key
  x y z kind`, only for a set whose spots add up to its rows' falls), and
  `compare.sh` prints the falls per map and 64-unit cell, base against new.
  A base without `falls.tsv` gets the totals alone. The spots are
  information; the merge rule reads the totals.
- `bot_match` (CoD1 and UO) prints a `<map> seed N: clocks <count>` line
  every match and a `<map> seed N: clock <tank|four-wheel> x y z` line per
  vehicle contact clock that reached `LEAVE_CONTACT_MS` (5 s), where every
  rider gets out. A clock counts once a contact spell, with a driver in the
  seat at that tick or the one before; the spot is the hull's origin then.
  These exits end a pin before the 12 s stall count sees it, so a vehicle
  change can leave `stalled` alone. The
  measurement scripts write them to `clocks.tsv` (`set key kind x y z`; a
  set counted with no clock has one `set - none 0 0 0` line), and
  `compare.sh` prints them per set, in total and per map, kind and 64-unit
  cell, base against new. A base without `clocks.tsv` gets the totals
  alone. The clocks are information; the merge rule does not read them.
- `bot_match` (CoD1 and UO) also prints `<map> seed N: edge flips <count>`
  every match, and `bot_vehicles` an `edge_flips` column: the ticks a tank
  driver in contact switched between a turn in place and a drive. No
  script reads them yet.
- `bot_match` (CoD1 and UO) prints a `<map> seed N: shells foot F short S
  near R wide W hit H own O other X kills K wrecks T silent S long L` line
  every match: the main gun shells tank drivers fired at an enemy on foot (an enemy tank's
  gunner and a jeep's riders count as on foot, a tank's driver does not);
  those that burst short of him by more than the splash's radius, within
  the radius of him, and the rest (past or wide of him, off the map); those
  of `near` that struck him or could hurt him with no cover between; those
  of `foot` that burst within the radius of the firing hull's middle; the
  shells at a hull or a base; the enemies the main guns killed; and the
  tanks gone from the level. He is measured where he stands as the shell
  bursts, or where he last stood alive when it killed him. `silent` is the
  longest a driver held his tank for a shot with no shell sent, in ticks,
  and `long` the holds over ten seconds. Both count the stock script's 15 s
  capture of a tank too (`tank_capture_think`), when the driver can do
  nothing. Count the same build with `REDRAW=1`
  before trusting a small set: over 16 `bas` matches (mp_foy and mp_kursk,
  seeds 1-8) the tanks lost went from 65 to 29 on the redraw alone.
- `bot_match` (CoD1 and UO) prints a `<map> seed N: rockets fired F hits H
  wrecks W own O base B` line every match: the rockets bots on foot fired at
  a vehicle, the times any rocket damaged one and those that killed it, the
  bodies killed by their own rocket, and the health the `bas` bases lost to
  rockets and shells. Hits, wrecks and own count the rockets fired at a base
  too, so a match can print more hits than it fired.
- A bot behaviour change reports its before and after on the same seeds,
  map and gametype.
- `cargo run --release -p vcod-server --example ship_stalls` is the stall
  detector for the stall counts (`UO=1` for a UO server).
- `--example nav_build` makes the build-time table (`UO=1`, `RULES=`,
  `GAME=cod4` for CoD4's graph over its clip map). Its `digest` matches
  across two builds only when they built the same graph: the check for a
  collision change meant to move no trace. Compare two builds' cost by
  `perf stat -e instructions:u`, not CPU time: a build's CPU time rides
  its worker count (`VCOD_NAV_THREADS`) and the box's load. mp_carentan's
  1.1 build ran about 80 G instructions in 6.0 CPU-s on one worker and
  in 17.5 on sixteen, on 8 cores with 2 threads each (2026-12-13).
- `NAVCACHE=<dir>` (`bot_match` on every game, and in the environment
  `ship_stalls` and `bot_vehicles`) keeps the nav graphs a run builds and
  loads them in the next one, up to 24 GB (`nav::TOOLS_BYTES`), the longest
  unused out first. The matches are the same with it or without. A graph is
  keyed on the sources it is built by, a list a game
  (`crates/server/nav_sources.rs`), not on the binary: a change to the
  follower, to the bots' play, to a comment or to a test loads it. When the
  graph code uses a new file of the server crate, add the file there: until
  then `nav::disk`'s `the_graph_code_uses_only_the_hashed_sources` fails.
  The static models and the mantles' rules and anims are keyed by content,
  so installs whose paks differ can share a directory.
- The tests keep their graphs the same way, in `target/navcache` up to
  512 MB. Four tests of `nav::disk` (`a_kept_*_graph_is_the_one_a_build_makes`)
  build one graph a game from nothing in every run and hold the kept one to
  it. Delete the directory to time a suite without kept graphs.
- `bot_match VEHICLES=0|1` (UO) sets `vc_bot_vehicles` for every match.
  `--example bot_vehicles` (UO) plays each seed with bots' vehicles off and
  on; it stays for its columns and the stored
  baselines.
- `nav_census`'s floors are the counts in `crates/server/tests/nav_census.rs`.

## Bot scenarios

A stall ticket's evidence is a scenario that stalls before the fix and gets
through after, in seconds; `tmp/mg/measure.sh --canary` covers the rest.
A replay line (`seed=`, below) plays the census match itself to the
window's start, so it stalls as the census did whatever held the bot,
moving teammates included, where most one-bot lines leave. It costs the match's prefix, 6 to 22 s a
line on mp_arnhem, and a change that alters the match before the window
makes it `Stale`: three bot fixes left 12 of 40 lines runnable. A replay
line that runs and passes on the fix is the fix's evidence; one the fix
left `Stale` is none. A candidate on trial switched on at the window
plays master's match up to it and never goes `Stale` ("A candidate rule
on trial" below); otherwise the evidence is a one-bot line or the own
sets.

`cargo test -p vcod-server --test server -- bot_scenarios::` (not ignored;
6 s at 1.1 for the ten `cod11` lines it holds, 4 s at UO for the four
`uo` ones, mostly the graphs) runs
each line of `crates/server/tests/fixtures/bot_scenarios.txt` on a server
of its own, 8 lines at a time: one bot placed at `start` facing
`yaw`, sent to its goal (`Bot::force_goal`) for `ticks` 50 ms ticks. A
`cod11` line runs with `COD_DIR` at 1.1, a `uo` line with `COD_DIR` at
UO; the others skip. The lines parse without an install, so CI checks
them. `--nocapture` prints every line's outcome; a failure names each line
that ended otherwise. `BOT_SCENARIOS=<file>` runs another list. The
replay lines run apart, behind `#[ignore]`: `cargo test -p vcod-server
--test server -- --ignored bot_scenario_replays --nocapture` (each line 6
to 22 s at the test profile for a 2000 to 4900-tick prefix of 10 bots,
8 at a time, the most when 8 share the cores; each report line gives its
seconds).

A line, `#` to the end a comment:

```
<cod11|uo> <map> <gametype> start=x,y,z yaw=deg goal=x,y,z[@T]... ticks=N
  [reach=R] [leave=R] [mate=x,y,z]... [foe=x,y,z]... [state=S]
  [trial=name[@T]]... expect=<stall|pass>
<cod11|uo> <map> <gametype> seed=N bots=N at=T bot=B [redraw=1] start=x,y,z ticks=N
  leave=R [trial=name[@T]]... [control=1] expect=<stall|pass>
```

- `goal=` repeats with `@T`, the tick from the start it takes over; the
  first has none.
- `reach=R` passes once the bot stands on the ground within R units across
  of the last goal and 8 of its height: a body pinned on a step under its
  goal has not reached it. `leave=R` passes once it is more than R units
  from the start; the census's 12 s window is 150.
- `mate=` holds a teammate at the spot for the run (both bots on `axis`),
  `foe=` an enemy on `allies` that does not shoot.
- `state=` puts back the census bot's state at the window's start
  (`bots::BotState`, `Server::test_bot_restore`) before the first tick:
  its exact origin, velocity and weapon in hand, its follower's plan,
  avoided and dead edges and clock, its stall and unstick clocks, its
  wander heading and its generator. A state that does not fit the graph
  (another node count, or a node past it) ends `Stale`: the line is
  skipped with a `stale state ... regenerate with tools/stall_scenarios.py`
  line on stderr and does not fail the test, since a graph change makes
  it stale, not wrong.
- `seed=` makes a replay line: `bot_match`'s match of that seed and bot
  count (its default knobs; the set's `TICKS` does not matter), run for
  `at` ticks, then bot `B` watched for the census's window of `ticks`
  samples, `start` the first. Every bot plays as in the census, so no
  `goal=`, `yaw=`, `mate=`, `foe=`, `state=` or `reach=`. A bot not
  playing within a unit of `start` after `at` ticks ends `Stale`: some
  change before the window plays another match. Skipped as a stale state
  is, with a `stale replay` line naming where the bot stood. `redraw=1`
  draws the bots' streams as `bot_match REDRAW=1` does (`ship1r`).
- `trial=` turns a candidate rule on (`bots::trial`, below) before the
  run's tick `T`: on a replay line the match's, by default `at`, so the
  prefix plays the census's match and the window the candidate; on a
  one-bot line the run's own, by default 0. A name not in
  `bots::trial::TRIALS` fails the line.
- `control=1` (replay lines only) turns every bot's random draws over from
  `at`: `Bot::rand` steps its generator once more on each draw
  (`trial::control`). It is no rule and not in `TRIALS`; without the
  `testing` feature it is `false`. A line that leaves with it has a stall
  that hangs on what the other bots do, so any change to the bots' play
  there frees it; a candidate rule counts for the lines it frees that the
  control does not. `--match --control` writes
  it.
- Neither within `ticks` is a stall. A bot that dies or stops playing ends
  `Out`, which is neither.
- `expect=stall` is an open stall that must still stall. The fix flips it:
  the fixing commit changes it to `expect=pass`.

`bot_match STALLS=1` (CoD1, UO) prints each stall as `<map> seed N t<tick>
bot B stalled at [..] (12 s at [..]) lad L wp .. next .. end .. near ..
unstuck U goals [..] state S bodies B`: where the bot stands, where the
12 s window began, whether it is on a ladder, its waypoint, the one after,
its path's last node, the nearest playing bot (spot, distance, `mate` or
`foe`), the window's ticks on an unstick heading, each path end it went to
with its tick in the window, its state at the window's start (one word,
`key:value;...`, the `state=` above; its `goal` is the kind and point the
follower last walked toward) and the bodies within 300 units then
(`mate:x,y,z/foe:x,y,z`, `-` for none). `python3 tools/stall_scenarios.py <run or baseline
dir | .err file>...` turns these into lines with `ticks=240 reach=32
leave=150 expect=stall`: the bot starts at the window's start facing its
waypoint and goes to the next one. `--goal end` sends it to the path's
last node, `--goal replay` through the window's path ends at their ticks,
`--start now` starts it where the stall was counted, and `--mates R` adds
a `mate=` for a teammate within R. A line with a state gets `state=`, the
state's yaw, a `mate=` or `foe=` for each of its `bodies` and, by default,
the state's goal (`--goal state`); `--no-state` leaves the state out.
`--match` makes replay lines instead, `at` the stall's tick less 238; a set
run with knobs past `MAPS`, `GAMETYPE`, `BOTS`, `TICKS`, `UO`, `STALLS`,
`TRIAL` and `REDRAW` (`SET=`, an arm) plays another match and stays
unconverted; a `REDRAW=1` set's lines carry `redraw=1`. A `TRIAL=` set's lines carry `trial=<name>@0`; `--trial NAME`
adds `trial=NAME`, on at the window, and `--control` adds `control=1`. It
takes the game, gametype and bot count from
the `.out` beside the `.err`. CoD4's `STALL` lines carry no waypoint and
stay unconverted.

Most census stalls do not stall as one bot alone, with or without the
state: run a generated batch, and the
`--goal replay` one, through `BOT_SCENARIOS=` and commit the lines that
stall. The `--match` line of a stall none of them reproduces goes in as
`expect=stall`. The fixing commit flips it to `expect=pass`, or drops it
when the fix leaves it `Stale`.

### A candidate rule on trial

A fix changes the match before most windows, so its census's lines go
`Stale`. A candidate behind a trial is tried on master's own stall lines
instead, the prefix playing master's match:

1. Name it in `bots::trial::TRIALS` (`crates/server/src/bots/trial.rs`)
   and guard the new code with `trial::on("<name>")`, the old path in
   its `else`. Off, the build plays master's matches. A rule read in the
   bots' pass (`bots::driver::step`, its workers included) switches; one
   read while a graph builds does not.
2. Make the lines off the baseline:
   `tools/stall_scenarios.py --match --trial <name> --expect pass <the
   master census's run dir> > <list>`, and run them with
   `BOT_SCENARIOS=<list>` under `--ignored bot_scenario_replays
   --nocapture`. A line that passes left the window with the candidate
   in it; one that ends `MISS` still stalls.
3. `bot_match TRIAL=<name>` (`measure.sh --knob TRIAL=<name>`) runs the
   census with the candidate on from the first tick, as the merged rule
   would play it.
4. To merge, drop the guard and the name: master lists no trial.

## The gsc interpreter

`cargo test --release -p vcod-gsc --test gsc bench:: -- --ignored
--nocapture` runs `tests/bench.rs`: CoD2's `getSpawnpoint_DM` loops for
60 spawns over a table host, best of ten, and the result it must keep. A
change to the interpreter, the heap or the scheduler reports it before and
after in its commit body.
