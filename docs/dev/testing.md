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
| `kwin_wayland`, `dbus-run-session` | `cod1_soak.sh`, `cod4_perf.sh`, `retail_shot_diff.sh`: the nested compositor |
| `unzip` | `cod1_soak.sh` (the maps' arenas) |
| ImageMagick 7, `jpegoptim` | `screenshots.sh` |

## Installs and which tests they run

| Env | Install | Runs |
|---|---|---|
| `COD_DIR` | CoD1 1.1 | the 1.1 tests and gates |
| `COD_DIR` | CoD1 1.5 (`main/` with stock paks only: `--example stock_tree`, below) | `configstrings_ab`'s 1.5 tables, `timeout_15_ab`, `legs_ab`'s 1.5 walks (the stop and go too), `turret_ab`'s 1.5 replay, the client's `play::loopback` on the 1.5 wire |
| `COD_DIR` | UO (`uo/` beside 1.5's `main/`) | the UO tests and what reads only data 1.5 and UO share: `moves_ab`'s UO replays (sprint, mounts, cook), `configstrings_ab`'s and `playerstate_ab`'s UO tests, `playerstate_combat_ab`'s UO capture, `mount_uo_ab`, `uo_weapons_ab`, `legs_ab`'s UO walks, `turret_ab`'s UO replay |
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

The helpers in `vcod_common::testing` and `vcod_cod4::testing` open the
installs; their doc comments say which one a test takes.

- An install that is unset: the test returns early and passes, and its binary
  prints one `vcod testing: ... is unset` line on stderr.
- A relative path, or one without `main/` (`zone/` for CoD4): it panics.
- `VCOD_REQUIRE_INSTALL=<names>` (`cod1`, `cod11`, `cod15`, `uo`, `cod2`,
  `cod4`, `cod4_lnxded`) makes the skip of a named install a failure.
- A test finds its crate's files through `vcod_common::manifest_dir!()`,
  `manifest_path!` or `manifest_const!`, never `env!("CARGO_MANIFEST_DIR")`
  (`crates/common/src/manifest.rs`).
- A gate that compares a later level's spawn with retail's replays retail's
  picks through `Server::pin_spawns`, as `gametypes_ab` does.
- The CoD4 censuses walk every stock map zone; `COD4_MAPS=<a,b>` narrows them.

## Writing a test

- A run costs a level load and up to a minute of ticks. Before you add a test,
  look for a run that already has your state (`cod4::combat_ab`'s `kill_run`,
  `cod4::wire_ab`'s `walk_run`). A new run needs a reason in its doc line:
  another map, cvar or seed.
- A recapture replaces the capture it repeats: delete the old file and its test
  in the same commit, or say in the test what only the old one shows.
- A test about one spot traces or walks that spot. It builds a map's graph only
  when the graph is what it checks, and then shares the map and gametype another
  test already uses.
- A test that needs one thing to happen stops when it has happened.
- A measurement is an example, not an ignored test.
- Outside the server crate a test that calls `uo_fs()` or `game_fs_15()` sits in
  a `mod uo`: the gate's UO pass runs `uo::`, `play::loopback::` and
  `play::replay::` there, and `ignored_tests_named` fails on a call elsewhere.

## CI and the test binaries

- CI has no game data, so no pak test and no A/B gate runs there but the taped
  replays ([Trace tapes](#trace-tapes)). The comments in
  `.github/workflows/` say what each job is for.
- CI's Windows and macOS jobs are the only lint that code behind
  `cfg(windows)` or `cfg(target_os = "macos")` meets.
- Each crate's integration tests are one binary named after the crate
  (`--test common`, `--test cod2`, `--test cod4`, `--test gsc`, `--test
  server`). A file's tests filter by its name (`-- vehicle_ab::`). The client's
  unit tests live in its lib: `cargo test -p vcod --lib`.
- With `-p vcod-server`, `--test server` and the examples that use the test
  seams need `--features testing`. The gates pass it to `--lib` too, to share
  the workspace's build. The inner loop stays `cargo test -p vcod-server
  --lib`, without it: it compiles the server once.
- `testing::fuzz` runs a reader of outside bytes over seeded noise; a crate's
  `hostile_files.rs` is the table for a file reader without a test of its own.
  Repeat a nightly failure with the `VCOD_FUZZ_SEED` and `VCOD_FUZZ_ROUNDS` it
  prints.

## Trace tapes

A trace tape lets a pmove A/B gate replay in CI with no install: it holds each
collision query pmove asked at an install and the answer it got
(`vcod_common::tracetape` has the format). A replay that asks another query
than the next one on the tape panics with both.

| Test | Tape |
|---|---|
| `moves_ab::the_taped_captures_replay_without_the_paks` | `moves-1.1`, `patchwalk-kerb-1.1` |
| `ladder_ab::the_taped_ladder_climbs_without_the_paks` | `mp_ship-dm-ladder` |
| `moves_ab::cod4_taped_moves_replay_without_the_zones` (`--test cod4`) | the free run of `walk`, `fly`, `mantle`, `lunge`, `sprint` and `sprintend`, without the anim script |

After a change that moves pmove's queries or its result on purpose, record
them again:

```
RECORD_TAPES=1 COD_DIR=<abs 1.1 install> cargo test -p vcod-server --features testing --test server -- the_taped_
RECORD_TAPES=1 COD4_DIR=<abs> cargo test -p vcod-cod4 --test cod4 -- cod4_taped_
```

Then run the live gates (`moves_ab::`, `ladder_ab::`, `cod4_moves_ab`): a
tape replays what the live replay did, and only the live gate says it still
matches retail.

## The gate runner

`tools/gate.sh [area...]` runs what a branch passes before it merges: the
lints, the suite at each install the environment names (`COD_DIR` at 1.1,
`COD_UO_DIR` at a stock-only UO tree, `COD2_DIR`, `COD4_DIR`), then the
ignored gates of each area (`nav`, `bots`, `render`, `cod2`, `cod4`). Its
header has the installs, the areas, the environment and what counts as a pass;
`DRY=1` prints the commands.

Three of its steps on their own: `tools/feature_drift.sh` after a dependency
change, `tools/lint_tools.sh` after a change under `tools/`, and
`tools/clones.py`, which counts the code copied between files, after code moves.

## Other tools

The scripts under `tools/` no other section names:

| Tool | What it does |
|---|---|
| `cod4_perf.py` | Summarizes a `VCOD_FRAME_PROFILE` file or `cod4_perf.sh`'s output (Performance, below) |
| `bsp_append_entities.py`, `bsp_worldspawn_key.py` | Copy a CoD1 `.bsp` with entities appended or a worldspawn key added, the bytes `vcod_common::testing`'s `bsp_with_*` builds |
| `bsp_split_areas.py` | Copy a CoD1 `.bsp` with the open leafs under one node's front child moved to area 1, the bytes `vcod_common::testing::bsp_splitting_areas` builds |
| `pair_sweep.py` | Pairs a `--probe-sweep` run's hits with the labels the server logged |
| `udp_relay.py` | The UDP relay `offlan_capture.sh` runs |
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
| `cod2_map_census` | `COD2_DIR`, a Vulkan adapter | every stock CoD2 map (CoD2 map census, below) | `tools/cod2_census.rs` |
| `cod2_load_profile` | `COD2_DIR`, `VCOD_PROFILE_MAPS`, a Vulkan adapter (lavapipe will do) | the CoD2 map load's stages (Performance, below) | `renderer/cod2_profile.rs` |
| `material_keys <out>` | `COD_DIR` (1.1) | what the renderer derives from every stock block and `.stype` template, as text to diff before and after a change | `renderer/material_keys.rs` |

The rig a tool shares with the live gates (`play/rig.rs`, the clock and loop in
`harness.rs`) stays in the crate under `cfg(any(test, feature = "testing"))`.
A tool or a live test draws its frames through the session's frame function
(`session::run_frame`, by way of `Rig::frame`).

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

`--ignored` always takes a name filter. Unfiltered it also starts tools that
run for minutes and the two live browser tests. Nobody but a person runs
those: `master_list_live` asks cod.pm's public master and every server it
lists, `lan_scan_live` broadcasts on the LAN, and both want `VCOD_LIVE_NET=1`.

Every `#[ignore]` says what it needs and what it costs. A gate runs it, or its
reason starts with `tool:` (a measurement or a census run by hand) or `live:`
(it joins a server outside this repo); `--test common ignored_tests_named`
fails on one that does neither. `git grep '#\[ignore'` lists them, and
the test's doc comment has the environment it reads.

| Touching | Run | Time |
|---|---|---|
| pmove, collision, nav, the walk memo | `tools/gate.sh nav`, or `cargo test -p vcod-server --features testing --test server -- --ignored nav_census::` | 15 s at 1.1, 2.5 min at UO |
| bots, their driver, posts, objectives or vehicles | `tools/gate.sh bots`, or one filter of it: `bots::`, `bot_objectives::`, `bot_vehicles::`, `bot_enemy_from::`, `bot_threads::`, `bot_scenario_replays` | 20 s at 1.1, 5 min at UO, 15 s for CoD2 and CoD4 |
| `bas` play | `cargo test -p vcod-server --features testing --test server -- --ignored bots::bas_round` at a UO install; in no gate | 2 to 3 min each |
| a shader, a render layout, a draw path | `tools/render_gate.sh --ignored`, or `cargo test -p vcod --lib -- renderer::pipeline_check` | 25 s for `pipeline_check` on lavapipe, 2 to 20 s a live test |
| CoD2 gametypes | `tools/gate.sh cod2` | 18 s |
| CoD4 hit boxes per map | `tools/gate.sh cod4` | 22 s |
| the CoD4x join and downloads | `play::cod4::tests::cod4x::` with `COD4X_DEDRUN`, `COD4_DIR` | 10 to 55 s each |
| the CoD4 voice relay against retail | `play::cod4::tests::voice::cod4_retail_voice_` with `COD4_LNXDED_DIR`, `COD4_DIR` | 15 s |

The ignored gates run in the dev profile, which the suite has built: a release
build costs more than it saves. Measurements (`bot_match`, `nav_build`, the
other examples, the `tool:` tests that time something) run in release.

A bot test that asserts an outcome stands on no one seed's draw: it pins the
draw, or passes on the first of a seed set that gets there. Sweep a new
single-seed test over seeds 1 to 16 at both installs before it lands.

A bit-exact gate that fails after a glibc update or on another distro, with no
code change, is the platform's libm before it is a regression
([traps.md](traps.md#floats)): name `ldd --version` in the report.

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
  Two runs of one `timedemo` give the same file on every game. Two of a
  plain `demo` do not: its frames fall where the wall clock puts them.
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
  cod11-gamma.md 4).
  `cod1_linear_fog_end_culls_the_world_walk` writes `mp_pavlov_fog_end.tga`,
  mp_pavlov from above under its own linear fog, the walk cut at the
  fog's end (cod11-shader-scripts.md 8.4.1).
  `cod1_door_mid_swing_shot` writes `mp_chateau_gate_swing.tga`, a brush
  model drawn moved under a dynamic light, and
  `cod1_vc_shadows_entity_casters_shot` `mp_carentan_vc_shadows.tga`, a
  body casting through `vc_shadows`. `cod2_door_mid_swing_shot`
  (`mp_brecourt_wall_swing.tga`) and
  `cod4_renderer_builds_and_draws_without_validation_errors`
  (`mp_crash_ssao.tga`, the scene pass split for SSAO) write under
  `VCOD_C4_SHOTS`.

## CoD2 map census

`client_tools cod2_map_census` (`COD2_DIR`, a Vulkan adapter): every stock CoD2
map through vcod-server, the soaks' client in play and a headless frame from the
first spawn, into `tmp/cod2-map-census/`. The header of `tools/cod2_census.rs`
has the variables.

## CoD4 map sweep

`client_tools cod4_map_sweep` (`COD4_DIR`): the CoD4 soak below in short, every
stock map under every gametype for half a minute each, a frame a second drawn;
6 to 8 minutes a map and up to 5 GB. For one map, or on a machine short of
memory, `VCOD_SWEEP_MAPS=<map> VCOD_SWEEP_JOBS=1`; for all of them the default
three at once, an hour or so. Both under `taskset -c 0-7` with `LP_NUM_THREADS=1`. It writes
`tmp/cod4-map-sweep/soak.md`; the header of `tools/cod4_sweep.rs` has the
rest.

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
  polling the loader waits off the clock, so only the worker moves it. The
  rig (`play/rig.rs`) waits on the thread's `sim` clock, the wall off one
  (the sweep and the soak).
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

Each soak plays every stock map (or the ones named) for minutes through the
real client's frame against a vcod-server with six shooting bots, and writes a
`soak.md`: stalls, first frames, warnings, script errors, panics, server ticks
and the resident set per level. The scripts' headers have the environment;
they exit 2 naming a missing host tool or binary.

| Game | Run | Cost a map | Known noise, what it found |
|---|---|---|---|
| CoD1, UO | `tools/cod1_soak.sh <outdir> [map...]` (`COD_DIR`, `UO=1`, `LVP_ICD`) | 6 min, 11 on UO, at `MINUTES=1` | `cod11-client-soak.md` 4 |
| CoD2 | `tools/cod2_soak.sh <outdir> [map...]` (`COD2_DIR`) | 10 min, 2 GB | `cod2-client-perf.md` 5 to 7 |
| CoD4 | `tools/cod4_soak.sh <outdir> [map...]` (`COD4_DIR`) | 20 min, 3.5 GB | `cod4-map-sweep.md` 5 |

The CoD2 and CoD4 ones and the CoD4 map sweep exit 1 and name each
`map/gametype` that did not end, was forced on, never spawned the client,
panicked, or raised a script or wgpu error. A number in the environment that
does not parse ends the run.

A repeated `VCOD_SWEEP_GAMETYPES` list runs a map's round more than once, each
with its own row.
Under `LD_PRELOAD` jemalloc with `MALLOC_CONF=prof:true` the CoD4 one dumps a
heap profile per level (cod4-client-perf.md 23).

## Performance

- `VCOD_FRAME_PROFILE=<path>` on `vcod` writes each frame's CPU ms by stage,
  its counts and its GPU ms per pass group (`frame_prof`).
- `tools/cod4_perf.sh <outdir> <map> <secs>` runs a server with bots and a
  spectating client under it, in every game (`GAME=`), and prints the summary.
  Its header lists the knobs: a real GPU (`SESSION=1`), a sweep of settings
  (`SWEEP=1`), a mounted gun's fight (`MG=`).
- A script that starts the client gives it `<outdir>/sandbox`, a folder of
  links to the install with its own settings (`own_install` in
  `tools/lib.sh`): the install and your settings stay as they are, and a run
  starts on the defaults.
- `tools/cod4_perf_kit.sh` takes it to another Linux box with a real card.
- An A/B on one card alternates the two builds one round of scenarios at a
  time (`BIN=` each side's binaries): run to run, the medians spread wider than
  most changes move them (`cod4-client-perf.md` 53.3, 54.5). Judge on `turn`
  and `mg60`; the fight follows a random bot.
- `client_tools cod2_load_profile` and `cod4_load_profile`, in release, time a
  map load. The CoD2 one prints a digest of every texture uploaded and the paks
  marked: a load made faster keeps both, unless it stops uploading an image
  nothing binds.
- Shot compare: a draw-path change that should not move a pixel is held to the
  frames the shot tests write. Run them once per build, each install on its
  own (`COD_DIR` at 1.1, then at UO, `COD2_DIR`, `COD4_DIR`), with
  `VCOD_REQUIRE_GPU=1` and `VCOD_C1_SHOTS` and `VCOD_C4_SHOTS` at one directory
  per build and install: the shot tests of `renderer::pipeline_check`,
  `renderer::cod4_live::`, `renderer::cod4_worldfx_live::` and
  `cod4_live_crossfire_draw_census`, through `cargo test -p vcod --lib`. Then
  `cmp` every `.tga`, `.png` and `.f32` file against the other build's.
  Two runs of one build write the same bytes (`cod4-client-perf.md` 39), so a
  differing file is the change. Do it on lavapipe and on a real card.
- Thin LTO with one codegen unit is not worth its build: `bot_match` plays
  3.6% more ticks per second (2% on CoD2, 4% elsewhere; 2 to 3% fewer
  instructions), and a server edit rebuilds it in 158 to 196 s, not 48 to 72.
- What the measurements decided: `cod4-client-perf.md`,
  `cod2-client-perf.md`, `cod11-client-perf.md`.

## Bots

Bot play is measured, not eyeballed: retail has no bots to compare with. A
gate test puts the bots into a set state and checks one rule. Free play is
judged over many matches, and a red there opens a ticket. The three
`bas_round` tests are free play, so they are in no gate.

- `cargo run --release -p vcod-server --features testing --example bot_match -- [seed...]
  [KEY=VALUE...]` plays seeded matches in every game (`GAME=`). It is the one
  tool that measures bot play: extend it, add no other. The item that prints
  a line says what it counts. An unknown key prints the table of knobs.
- A bot behaviour change reports its before and after on the same seeds, map
  and gametype.
- `DIGEST=1` is the check that a refactor moved no bot. `TICKSTATS=insns` and
  `SPIKE_MS` read the tick's cost on a loaded machine (cod4-server-frame.md
  9.1), `TICKDUMP=<dir>` writes each tick's phases.
- `--example ship_stalls` counts stalls on mp_ship. `--example bot_vehicles`
  (UO) plays each seed with the bots' vehicles off and on.
- `--example post_census` prints what the guard posts see, per objective and
  way in (1 min at 1.1, 18 min at UO). `--example cover_build` times their
  builds (10 s to 2 min). `--example trace_cost` times a bot's line-of-sight
  trace (1 min).
- `--example nav_build` prints a build-time table (`UO=1`, `RULES=`,
  `GAME=cod4`). Its `digest` is equal for two builds only when they built the
  same graph: the check for a collision change meant to move no trace. Compare
  two builds' cost by `perf stat -e instructions:u`, not by CPU time, which
  rides the worker count and the box's load.
- `NAVCACHE=<dir>` (a knob of `bot_match`, in the environment of
  `ship_stalls` and `bot_vehicles`) keeps the nav graphs a run builds for the
  next one; the matches are the same with it or without. The tests keep theirs
  in `target/navcache`: delete it to time a suite without kept graphs. The key
  is the graph code's sources (`crates/server/nav_sources.rs`,
  [traps.md](traps.md#bots)).

## Bot scenarios

A stall ticket's evidence is a scenario that stalls before the fix and gets
through after, in seconds. Each line of
`crates/server/tests/fixtures/bot_scenarios.txt` is one: a bot placed where a
census saw the stall and sent to its goal, or a replay line (`seed=`) that
plays the census match itself to the window's start. The `Scenario` struct in
`crates/server/tests/bot_scenarios.rs` documents each key.

- Make lines from the `stalled at` lines of a `bot_match STALLS=1` run (CoD1,
  UO): `tools/stall_scenarios.py <run dir | .err file>...`, its docstring has
  the options. Most census stalls do not stall as one bot alone: run the batch,
  and the `--goal replay` one, and commit the lines that stall. A stall that
  none reproduces goes in as its `--match` line.
- Run them with `cargo test -p vcod-server --features testing --test server -- bot_scenarios::`
  (`COD_DIR` at 1.1 for the `cod11` lines, at UO for the `uo` ones; a few
  seconds). The replay lines run apart, 6 to 22 s each: `-- --ignored
  bot_scenario_replays --nocapture`. `BOT_SCENARIOS=<file>` runs another list,
  `--nocapture` prints every line's outcome.
- `expect=stall` is an open stall that must still stall. The fixing commit
  flips it to `expect=pass`, or drops a line that its fix leaves `Stale`.
- `Stale` is no evidence: a change before the window played another match, or
  the graph no longer fits the line's `state=`. The test skips such a line.
- `control=1` turns every bot's random draws over from the window's start. A
  stall that this frees hangs on what the other bots do, so a rule counts only
  for the lines it frees that the control does not.

### A candidate rule on trial

A fix changes the match before most windows, so its census's lines go `Stale`.
A candidate behind a trial plays master's match up to the window instead:

1. Name it in `bots::trial::TRIALS` and guard the new code with
   `trial::on("<name>")`, the old path in its `else`. A rule read while a graph
   builds does not switch.
2. Make the lines off master's census: `tools/stall_scenarios.py --match
   --trial <name> --expect pass <run dir> > <list>`, and run them with
   `BOT_SCENARIOS=<list>`. A line that ends `MISS` still stalls.
3. `bot_match TRIAL=<name>` plays a census with the candidate on from the
   first tick.
4. To merge, drop the guard and the name: master lists no trial.

## The gsc interpreter

`cargo run --release -p vcod-gsc --example gsc_bench` runs CoD2's `getSpawnpoint_DM` loops for
60 spawns over a table host, best of ten, and the result it must keep. A
change to the interpreter, the heap or the scheduler reports it before and
after in its commit body.
