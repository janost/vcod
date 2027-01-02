# Module map

`tools/layout.sh [crate|word]` lists every source file with its line count and
the first sentence of its `//!` header. With a word it searches path and
header. This page holds what no one header says.

## How the games split

- Client: `session.rs` picks a `Session` by game. CoD1's state is still `App`'s
  `mode`/`world`/`hud`; CoD2's is `cod2_client.rs`, CoD4's `cod4_client.rs`
  over `play/cod4.rs`, its menus alone `cod4_front.rs`. Unprefixed client
  modules are shared or CoD1's: `hud/` is CoD1's HUD, `fx/` every game's
  effects (the `.efx` grammar, particles, the event registry, CoD2's and
  CoD4's effects and trails), `audio/` every game's sound.
- Server: `engine/` is `Engine<G: GameModule>`. CoD1's is `server.rs` with
  `server/`, CoD2's `cod2/`, CoD4's `cod4/`. CoD1's console table is
  `server/console_cmds.rs`, the others' are in their `oob.rs`.
- Script host: `game/` is shared and CoD1's level. CoD2's level is
  `game/cod2*.rs`, CoD4's `game/cod4/`. Version rules are a `HostProfile`; a
  game's own host state is `GameHost::ext`, a `HostExt` arm reached through
  `host.cod2()` or `host.cod4()`, `as_cod2()` / `as_cod4()` from shared code.
- Bots: the brain (`bots.rs`, `bots/`, `nav/`) runs over `BotWorld`, one impl a
  game: `server/bot_world.rs`, `cod2/bots.rs`, `cod4/bots.rs`, the last two
  over `bots/cod2.rs` and `bots/cod4.rs`.
- `collision.rs` is CoD1's collision: its public types and the test worlds.
- `cod4_hud/weapon_info.rs` is the `weaponinfo` menu's owner draws.

## Shared code of CoD2 and CoD4

`cod2` and `cod4` do not depend on each other, so what both need is in
`vcod-common`: `clipmap/`, `dobjanim`, `pmshared`, `pmladder`, `mantle`,
`x87`, `net/voice.rs`. In the server: `engine/conn.rs`, `engine/info.rs`,
`engine/bots.rs`, `bots/body.rs`, `bots/bridge.rs`, `bots/game_bots.rs`,
`bots/gun.rs`, `voice.rs`, `game/use_list.rs`, `game/mantle_block.rs`,
`game/corpse.rs`. CoD4's pmove was seeded from CoD2's; what differs stays
forked.

A CoD4 install is found through `COD4_DIR` by tests and tools, through
`COD_DIR` or `--game-dir` by the binaries.

## Tests and rigs

- Unit tests sit in their module, `tests.rs` or `tests/` beside it. A crate's
  integration tests are one binary, `tests/main.rs`.
- Shared helpers: `vcod_common::testing`, `tracetape`; the server's
  `server/test_hooks.rs`, `game/script/testing.rs`, `cod4/test_harness.rs`.
- Retail A/B gates in the server: `*_ab.rs` in `cod2/`, `cod4/` and `game/`.
- Client: `harness.rs` (the live tests' clock and server), `play/cod4/live.rs`,
  `play/loopback.rs`, `play/replay.rs`; GPU gates `renderer/*_live.rs` and
  `renderer/pipeline_check.rs` over `renderer/frame_rig.rs`; soaks and sweeps
  in `tools/`, run by `examples/client_tools.rs`.
- The gsc interpreter's microbench: `crates/gsc/examples/gsc_bench.rs`.
