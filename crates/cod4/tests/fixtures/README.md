# vcod-cod4 test fixtures

Recordings of the retail CoD4 1.7 Linux server (`cod4_lnxded`) on loopback,
inside the namespace of `docs/research/cod4-handshake.md` 7, plus the gsc
probes that drove them; the `*-x21*` net captures are of the CoD4x 21.3
release server in `tools/cod4x_capture.sh`'s namespace, but for
`auth-x21.txt`, a public CoD4x server's side channel up to its stats
request (cod4x-protocol.md 19, 18.4). Each capture opens with a `#` header holding its
recipe; the parsers skip `#` lines (`vcod_cod4::net::capture::parse` for
`net/`, the gdb dump readers for `heli/` and `skel/`).

| Subdirectory | Recorded by | Read by |
|---|---|---|
| `clip` | Not a capture: 1.7's trace kernels, most of them `iw3mp.exe`'s, run on generated inputs by `tools/re/x87emu.py`. `postest-1.7-client.txt` (the position test, cod4-collision.md 3.1) is written by `tools/re/cod4_postest_vectors.py`, `kernels-1.7-client.txt` (the edge, corner, point, border and border sphere kernels, cod4-collision.md 3) by `tools/re/cod4_kernel_vectors.py`, `postest-1.7-server.txt` (`cod4_lnxded` 1.7's triangle position test, 3.1) by `tools/re/cod4_postest_server_vectors.py`, `postest-1.7-server-sphere.txt` (its sphere arm at the reach, 3.2) by the same with `SPHERE=1 TIE=1 N=20000`, `kernels-1.7-server.txt` (its edge, border sphere and border kernels, 3) by `tools/re/cod4_kernel_server_vectors.py`, `postest-walk-1.7-server.txt` (its whole position test on generated clip maps, 3.3) by `tools/re/cod4_postest_walk_vectors.py`, `cull-1.7-server.txt` (the cull its AABB walks inline, 3.3) by `tools/re/cod4_cull_server_vectors.py`, `leafs-1.7-client.txt` (`iw3mp.exe`'s leaf list on generated BSP trees, 3.5) by `tools/re/cod4_leafs_client_vectors.py`, and `ode-tris-1.7-client.txt` (`iw3mp.exe`'s ODE triangle cull, its radius and the cylinder against triangles, cod4-gsc.md 3.6.11) by `tools/re/cod4_ode_tri_vectors.py`, the server's at its 64-bit precision with the 53-bit answer after a `|` where that differs; each script's header has the line format. Captures: `border-take-mp_crash-1.7.txt`, `cod4_lnxded` under gdb (`tools/re/cod4_trace_gdb.py`) running 400 `playerPhysicsTrace` sweeps, each with the arm that ended it (cod4-collision.md 3.4); `border-take-mp_crash-1.7-client.txt` and `border-take-mp_crash-1.7-client-server-sweeps.txt`, `iw3mp.exe`'s listen server under Wine and gdb (`tools/re/cod4_trace_client_gdb.py`) running 400 of its own and the server's 400 (3.6); `knife-sedan-mp_crash-1.7.txt`, two `cod4_probe` clients on `cod4_lnxded` under `gsc/knife_sedan`'s probe, its `PROBE` lines and the swinger's melee events (3.4.1.5.2); `owner-pass-mp_crash-1.7.txt`, two `cod4_probe` clients on `cod4_lnxded` under `gsc/owner_pass`'s probe, the entity a bulletTrace from above a C4 and a claymore meets (3.4.1.3, read by `cod4_trace.rs`); `bullet-trace-mp_crash-1.7.txt`, `cod4_lnxded` under gdb (`tools/re/cod4_trace_gdb.py`) running `gsc/bullet_trace`'s 400 `bulletTrace` calls (3.4.1, `cod4_trace.rs`); `body-passed-mp_crash-1.7.txt` and `body-passed-poses-mp_crash-1.7.txt`, `cod4_lnxded`'s `PROBE` lines from `gsc/body_passed` and `gsc/body_passed_poses` (the latter with `tools/re/cod4_body_stance_gdb.py` holding the client's stance and logging the temp boxes), the passed traces against a body (3.4.1.7, `cod4_trace.rs`, and `crates/cod4/src/collision/mod.rs` for the first); `sight-face-mp_crash-1.7.txt`, `cod4_lnxded`'s `PROBE` lines from `gsc/sight_face`, the passed traces to points by a face (3.4.1.9, `cod4_trace.rs`); `c4-shot-mp_crash-1.7.txt` and `c4-blast-mp_crash-1.7.txt`, two `cod4_probe` clients on `cod4_lnxded` under `gsc/c4_shot` and `gsc/c4_blast`, their `PROBE` lines and the log's kill lines, a C4 shot (3.4.1.4) and blown (3.4.1.5); `blast_tests.rs` takes its numbers from them without parsing them; `clone-melee-mp_crash-1.7.txt` and `clone-rounds-mp_crash-1.7.txt`, `cod4_lnxded` under `tools/re/cod4_body_stance_gdb.py` running `gsc/clone_melee`, a knife and rounds into a clone (3.4.1.8 and 3.4.1.8.1; `clone-rounds` with `CLONE_ANIMS=1`, three takes, parsed by `blast_tests.rs`; no test reads `clone-melee`); `spectator-end-frame-mp_crash-1.7.txt`, the same gdb script with `CLONE_ANIMS=1 CLONE_TREE=1` running `gsc/spectator_end_frame`, a spectator's end frame (3.4.1.8.2.1; no test reads it); `tree-restart-mp_crash-1.7.txt`, `cod4_lnxded`'s `PROBE` lines from `gsc/tree_restart` across a `map_restart( true )`, the world sector tree's restart order (3.4.1.5.1.1, `tree_restart_tests.rs`); each header has the recipe | `vcod_common::clipmap::pos4`'s test, `clipmap::mesh4::vectors`, `clipmap::walk_vectors`, `tests/border_take_ab.rs`, `tests/phys_tri_vectors.rs`, `crates/server/src/cod4/blast_tests.rs`, `crates/server/src/cod4/tree_restart_tests.rs`, `crates/server/src/game/builtins/cod4_trace.rs`, `crates/cod4/src/collision/mod.rs` |
| `gsc` | Written for these runs: one probe gsc per capture, packed into a mod's iwd (`+set fs_game mods/vcod<x>`) or loose in its homepath, as each capture's header says | `crates/server/src/cod4/capture_ab.rs`, `hardpoint_ab.rs`, `light_ab.rs`, `planefx_ab.rs`, `shot_aim_ab.rs`, the client's CoD4 tests; `mod_calls` its own `retail-1.7.txt` (`crates/server/src/game/builtins/script_mods.rs`); `tree_restart` `clip/tree-restart-mp_crash-1.7.txt` (`crates/server/src/cod4/tree_restart_tests.rs`), `knife_sedan` `clip/knife-sedan-mp_crash-1.7.txt` (`crates/server/src/cod4/blast_tests.rs`), `serverinfo` `net/serverinfo-1.7.txt` (`crates/server/src/cod4/serverinfo_ab.rs`) |
| `heli` | `cod4_lnxded` under gdb with the `heli_idle`, `hardpoint_flight` and `heli_yaw` probes (`cod4-gsc.md`, "The flight's float model") | `crates/server/src/game/cod4/vehicle/flight.rs` |
| `net` | `tools/cod4_handshake_probe.py` at commit `e4203eef5` (`handshake-1.7*.txt`) and `cargo run -p vcod-cod4 --example cod4_probe` (`play-1.7-*.txt`): one `<ms> <c2s\|s2c\|auth> <peer> <hex>` line per datagram, raw, the join's stats packets and their answers kept in `handshake-1.7.txt` alone; `play-1.7-*-hits.txt` are the server's `PROBE` log lines beside a pair; `download-1.7.txt` holds decoded lines from three `cod4_probe` download runs, whose raw datagrams carry a mod's file bytes and are not kept; `writeconfig-1.7.cfg` is the `players/vtest.cfg` the retail server's `writeconfig vtest.cfg` wrote; `serverinfo-1.7.txt` is `tools/run_probe_cod4_gsc.sh`'s output (the `PROBE` lines, the rcon and `getstatus` replies, the client's server commands as `C <n> <text>`) for `gsc/serverinfo`, its header the recipe; `handshake-x21.txt` and `two-x21-first.txt` are joins of the `cod4x_probe` example at the same commit against the CoD4x 21.3 release server, cut by `tools/cod4x_fixture.py` (cod4x-protocol.md 16, 18.1); `auth-x21.txt` is one of a public server, cut the same way, its address replaced (18.4) | `tests/net_decode.rs`, `tests/cod4x_join.rs`, `tests/moves_ab.rs`, `crates/server/src/cod4/` (`download`, `wire_ab`, `capture_ab`, `combat_ab`, `light_ab`, `shot_aim_ab`, `hardpoint_ab`, `planefx_ab`, `prematch_ab`, `oob_ab`, `mod_tests`, `console_tests`), `crates/client/src/play/cod4.rs`, `cod4_hud.rs` and the client's other CoD4 tests |
| `tapes` | Not retail: a trace tape, every trace a `moves_ab` replay asked of mp_crash's clip and the answer it got; its header holds the fitted yaw, the weapon list's move scales, the words of the held weapons' defs and the mantle clips played; written under `RECORD_TAPES=1` at `COD4_DIR` (docs/dev/testing.md, "Trace tapes") | `tests/moves_ab.rs` |
| `skel` | `cod4_lnxded` under gdb, a pose or anim dump per header | `tests/skel_ab.rs`, `crates/common/src/playerpose.rs` |
| `phys` | Not the server: the Windows client under Wine and gdb (`tools/cod4_wine/run.sh` with `tools/re/cod4_phys_gdb.py`, docs/dev/retail.md, "Worlds 0 and 1 from the first push to rest"), ODE worlds 0 and 1 from the first body after a map load to rest; format and recipes in `phys/README.md` | `tools/re/cod4_phys_summary.py`; `tests/phys_ab.rs`, `phys_create.rs` |
| `rounds` | Not the server: `iw3mp.exe` under Wine and gdb plays a `net/play-1.7-*` capture as a demo (`capture_demo`) at `cl_avidemo` 20 (`kill-target`, `spec`) or 30 (`sway-target`), a stop at 0x456470; a line for each round of another player: `cg.time`, the seed, its start, its forward axis (cod4-effects.md 12.2.1) | the client's `another_players_rounds_leave_where_retails_do` |
| `shots` | `vcod --net-probe` with `VCOD_PROBE_RECORD` on `cod4_lnxded`, below | `tools/retail_shot_diff.sh cod4` |
| `ragdoll` | Not the server: the Windows client `iw3mp.exe` under Wine and gdb (`tools/cod4_wine/run.sh` with `tools/re/cod4_ragdoll_gdb.py`, docs/dev/retail.md, "A ragdoll from spawn to rest"), its own player killed on mp_crash and its corpse's ragdoll dumped step by step to rest; format below | `tools/re/cod4_ragdoll_summary.py`; `ragdoll_ab`, the gate of the ODE port (`cod4-player-anims.md` 10.5, 10.7) |

## `shots`

Each `.dm_1` is two seconds of a spectator that `client-probes/probe_shotspot_cod4.gsc`
(`crates/gsc/tests/fixtures/semantics/`) holds on the retail server, the frame
`tools/retail_shot_diff.sh cod4` compares (`docs/dev/retail.md`, "Retail
screenshot diffs"). With the row's eye and view:

```
MAPCMD=devmap DEVELOPER=0 SECS=90 PROBE_UNTIL='PROBE start done' \
PRE_MAP_ARGS="+set probe_x <x> +set probe_y <y> +set probe_z <z> +set probe_pitch <pitch> +set probe_yaw <yaw>" \
CLIENT='VCOD_PROBE_RECORD=<dir>/<spot> vcod --game cod4 --game-dir <copy> --net-probe 127.0.0.1:$PORT --probe-secs 2' \
    tools/run_probe_cod4_gsc.sh <probe> <map>
```

`<copy>` is a folder of links to the install (`own_install` in `tools/lib.sh`):
the client downloads the probe's mod into its game folder. A row with players
has `+set probe_allies_x`, `_y`, `_z`, `_yaw` and the same for `axis` in
`PRE_MAP_ARGS`, and in `CLIENT`, 5 s before the recorder, a
`vcod ... --probe-secs 25 &` for each, 3 s apart.

| Spot | Map | Eye | Pitch, yaw | Shows |
|---|---|---|---|---|
| `bloc_shaft` | mp_bloc | 1021 -7004 511 | 36 270 | a stairwell under a shadowed spot light |
| `city_dusk` | mp_citystreets | 2712 752 144 | 10 280 | dusk, fog down a street, cars |
| `crash_cars` | mp_crash | 336 60 260 | 8 65 | day, a wreck, a car; allies at 470 330 200 yaw 200, axis at 360 400 200 yaw 300 |
| `creek_water` | mp_creek | 46 7653 12 | 10 198 | day, a creek, leaves |
| `farm_fog` | mp_farm | 916 1708 380 | 0 300 | fog, wet roofs |
| `overgrown_grass` | mp_overgrown | -732 -3328 -56 | 0 105 | overcast, grass, a tree |
| `ship_night` | mp_cargoship | 2550 428 248 | 5 170 | night, a wet deck, lamps, the sea |
| `snow_night` | mp_crash_snow | 336 60 260 | 0 65 | night, snow, strings of lamps |
| `vacant_hall` | mp_vacant | 720 616 32 | 0 270 | indoors, a skylight |

### `shots/fp` and `shots/scenes`

What a living player sees: vcod's windowed client joins the server above and
records himself. `fp` is `tools/retail_shot_diff.sh cod4 fp`'s, `scenes` are
played whole in both clients (docs/dev/retail.md). `PRE_MAP_ARGS` has
`+set probe_allies_x <x>`, `_y`, `_z`, `_pitch`, `_yaw`, `+set probe_weapon
<gun>`, `+set probe_health <health>` (0 leaves it alone) and `+set probe_kit
<kit>`, and `CLIENT`, on a nested display (`nested_kwin` in `tools/lib.sh`):

```
vcod --game cod4 --game-dir <copy> --window 800x600 --no-audio --connect 127.0.0.1:$PORT \
    --exec-after "4 <key>" ... --exec-after "2 record <spot>" \
    --exec-after "1.7 stoprecord" --exec-after "0.5 quit"
```

The demo lands in `<copy>/Mods/vcodprobe/demos/`. On mp_crash at 470 330 200,
view 0 200, but for `crash_shade` (120 200 200, 0 20) and `ship_nvg`
(mp_cargoship, 2550 428 200, 0 170):

| Demo | Gun, health, kit, keys |
|---|---|
| `fp/crash_sun` | m4_mp |
| `fp/crash_sights` | m4_mp; `toggleads` |
| `fp/crash_scope` | m40a3_mp; `toggleads` |
| `fp/crash_acog` | g36c_acog_mp; `toggleads` |
| `fp/crash_prone_hurt` | saw_mp, 25; `goprone` |
| `fp/crash_shade` | ak47_mp; `gocrouch`; an M1014 lies at his feet |
| `fp/ship_nvg` | mp5_mp, `nightvision`; `+actionslot 1` |
| `fp/crash_war` | stock war without the probe: `--team allies --class assault_mp,0`, a second client on axis, 29 s after the first picture |
| `scenes/crash_reload` | m4_mp; 0.3 s in `+attack` for 0.4 s, 0.6 s later `+reload` |
| `scenes/crash_melee` | m4_mp; 0.3 s in `+melee` |
| `scenes/crash_smoke` | m4_mp, `smoke_grenade_mp`, pitch 5; 0.3 s in `+smoke` for 0.5 s, 18 s |
| `scenes/crash_blasts` | beretta_mp; `probe_fx` `explosions/grenadeexp_concrete_1`, `explosions/grenadeexp_dirt_1`, `explosions/small_vehicle_explosion`, `smoke/car_damage_blacksmoke_fire` at 235 245 197; 24 s |
| `scenes/crash_clips` | a spectator at 470 330 260 watches client 1, whom a probe drives: he stands, changes his model, runs, changes it in the run, is set elsewhere and turned, spawns again in place, changes model and gun, crouches, changes it crouched, fires, reloads, changes it in the reload, and mantles over the wall at -39.8 -1376.2 124.5. `crash_clips.txt` has 1.7's clips and node times per picture |
| `scenes/overgrown_gunner` | mp_overgrown, a spectator beside its first `misc_turret` watches client 1, whom a probe drives: he mounts seven times and lets go at several angles, dies 0.1 s after one release, spawns again in place 0.1 s after another, and dies on the gun. `overgrown_gunner.txt` has 1.7's clip shares and controls per picture |

## `ragdoll/` lines

One ragdoll slot of world 2 (the ragdolls'), from the frame its bodies are
built to the step it goes idle. Every float is its IEEE bits in hex
(`f32::from_bits`); units are the game's, seconds and radians.

- `# frame F ragdoll_time T: CMD`: the console commands the driver sent,
  `F` frames after `cl_ingame` first read 1, `T` the ragdoll clock
  (0xd5ec534) then.
- `world W seed S msec_step M`: world 2's `dxWorld` address, its reorder
  seed (world +0x30) and its step length when the first body appears.
- `start SLOT BONE FLAGS IDLE | px py pz | qw qx qy qz | vx vy vz | wx wy wz`:
  each body as the slot built it, before its first step: ODE's flags
  (+0x18; 0x4 disabled, 0x10 auto-disable), the idle time left (+0xd8), the
  position (+0xe0, the centre of mass), the quaternion (+0xf0, ODE's w
  first), the linear (+0x130) and angular (+0x140) velocity. `BONE` is the
  def's bone index, `ragdoll.cfg`'s `ragdoll_bone 1` lines in order (0 the
  root, 1 and 2 the spine, 3 the neck, 4 and 5 the left upper and lower
  arm, 6 and 7 the right's, 8 and 9 the left thigh and shin, 10 and 11
  the right's).
- `bone SLOT BONE PARENT LEN DT | MASS | CUR | PREV` (the max-life take
  only, after each `start`): the slot bone's parent (+0) and length (+0xc),
  the time between the two pose snapshots (slot +0x30), the body's `dMass`
  (+0x20: mass, `c[4]`, `I[12]`), and the two snapshots the build read
  (0x2e0 each from slot +0x2f4, +0x2f0 the latest): each bone's origin and
  IW quaternion (`x y z w`). The latest is read after the build frame's
  state 4 saved its pose over it (0x5bc4f0).
- `step N msec M sim T to E seed S next M2`: after world 2's `N`th step
  since the first body (0x5a6e69 in `Phys_RunToTime`): its length, the
  world's clock after it, the time the frame runs it to, the seed after
  the step and the next step's length.
- `slot I state S msec M frames F`: the slot's state (4 simulating, 5 idle),
  the time and frames in that state (+0x24, +0x28, +0x2c).
- `body SLOT BONE ...`: as `start`, after the step. An idle slot has let
  its bodies go and lists none.
- The max-life take only, from `RAGDOLL_SKEL=1` (cod4-player-anims.md
  10.7.2):
  - `models SLOT NAME:BONE,BONE,... ...`: the corpse's DObj's models in
    order, each with its bones' names in its `boneNames` order; the DObj's
    bones are these, model by model.
  - `ent SLOT | ORIGIN | ANGLES | AXES`: the corpse's entity as the build
    read it (0x5bc930): its origin (+0x1c), its angles (+0x28) and the
    nine words of the axes made of them, forward, left, up.
  - `skel F T SLOT STATE PC | ORIGIN | ANGLES | SHIFT | BITS | MATS`: the
    corpse's skeleton after frame `F`'s last pose (`PC` the hook it was
    read at: 642a35 the renderer's), `T` the ragdoll clock, the slot's
    state, the entity's origin and angles then, the vector the
    skeleton's positions are relative to (0x797648), the four words of
    the DObj's bits of the bones computed (+0x34; bone `b` is `0x80000000
    >> (b & 31)` of word `b >> 5`) and each bone's eight words: its
    quaternion `x y z w`, its position less `SHIFT`, its weight. A bone
    whose bit is clear holds nothing. The committed take keeps the lines
    to 30 frames after the build.
- `end`: the dump stopped (the slot idle, or `RAGDOLL_STEPS` passed).
- `trace SITE N | START | END | A | B | MASK | TRACE` (`RAGDOLL_TRACES=1`;
  `traces-mp_crash-1.7-fall.txt` keeps only these, steps 85 to 95, of a
  corpse dropped from 1200 up, `traces-mp_carentan-1.7-roof.txt` only the
  hits of one dropped onto a tiled roof, `traces-mp_crash-1.7-bone.txt`
  only the tunnel test's bone traces of one killed by a wall, step 0): a `CM_Trace` (0x4f4d30) the ragdolls or
  the after-frame sweep ran during step `N`, `SITE` its call (5a6aea the
  sweep, 5be30c, 5be33c, 5be37c `Ragdoll_BoneTrace`), its start, its end,
  the box's two corners (eax and `[esp+0xc]` at the call; their order is
  not read), its mask, and the `trace_t`'s eleven words after it: the
  fraction, the normal, then the surface flags, contents and hit words;
  the last word's bytes are +0x28 to +0x2b, `startsolid` at +0x29 and
  `walkable` at +0x2a.
