# vcod-cod2 test fixtures

Recordings of the retail CoD2 1.3 Linux server (`cod2_lnxded`) on loopback,
plus the gsc probes that drove them. Each text file opens with a `#`
header: the map, and a `made by:` line with the `tools/run_probe_cod2.sh`
command and its flags, or the gdb script and breakpoints. The script's
header and `docs/dev/retail.md` cover the harness. The `.gsc` files are the
probe gametypes written for these runs.

A capture ends where its test stops comparing, or a second after the last
change in it, and holds only the entity, roster and packet rows its test
reads. The whole takes, and those a later take replaced, are in git at
3d5a0e8a4.

| Subdirectory | Recorded by | Read by |
|---|---|---|
| `antilag` | `tools/run_probe_cod2.sh` with `probe_antilag.gsc`, some runs under gdb | `crates/server/src/game/cod2_antilag_ab.rs` |
| `bodies` | `tools/run_probe_cod2.sh bodies` with `probe_bodies.gsc`; the one man's cmds and playerstates; `toujane-corpse-trace.txt`: `tools/run_probe_cod2_gsc.sh` with `probe_corpse_trace.gsc`, no client | `crates/server/src/game/cod2_bodies_ab.rs`, `cod2_gaps.rs` |
| `builtins` | `tools/run_probe_cod2_gsc.sh` with `probe_builtins.gsc`, no client | `crates/server/src/game/builtins/script_mods.rs` |
| `combat` | `tools/run_probe_cod2.sh`, `GT=combat`, one file per weapon or case | `crates/server/src/game/cod2_combat_ab.rs`, `cod2_hitpose_ab.rs`, `tests/moves_ab.rs` |
| `demos` | `mp_toujane-retail.dm_1`: retail `CoD2MP_s.exe` 1.3 under Wine, `record` then `devmap mp_toujane`; binary, recipe on `a_retail_demo_parses_every_record` in `tests/demo.rs` (`cod2-demos.md` 6) | `tests/demo.rs`, `crates/client/src/play/cod2.rs` |
| `dropring` | `tools/run_probe_cod2.sh dropring` with `probe_dropring.gsc`, one file per `g_maxDroppedWeapons` case | `crates/server/src/game/cod2_dropring_ab.rs` |
| `dvars` | `tools/run_probe_cod2_gsc.sh` with `probe_dvars.gsc` or `probe_engine_dvars.gsc` and `SRV` `+set`s (no client); the console's refusals as `> ` lines (`>> ` for the command line's), `toujane_engine.txt`'s, `toujane_colour.txt`'s and `toujane_latch.txt`'s `RCON` replies as `# rcon` blocks of `< ` lines, each run on a fresh `COD2_HOME`; `toujane_serverinfo.txt`, `toujane_mirror.txt` and `toujane_script_cs.txt` add a `spectate` `CLIENT`, its server commands as `C <ms> <text>` lines; `writeconfig.cfg` is the `main/vtest.cfg` that the retail server's `writeconfig vtest` wrote (cod2-protocol.md 17.9) | `crates/server/src/game/cod2_dvars_ab.rs`, `crates/server/src/cod2/dvars_ab.rs` |
| `hitpose` | `tools/run_probe_cod2.sh` with `probe_hitpose.gsc` under `tools/re/cod2_trace_gdb.py` | `crates/server/src/game/cod2_hitpose_ab.rs` |
| `killcam` | `tools/run_probe_cod2.sh` with `probe_killcam.gsc` | `crates/server/src/game/cod2_killcam_ab.rs` |
| `movers` | `tools/run_probe_cod2.sh still30` with `probe_movers.gsc`; the entity rows are the moved brush model's and the spawned mp40's | `crates/server/src/game/cod2_movers_ab.rs` |
| `moves` | `tools/run_probe_cod2.sh`, one move script per file | `tests/moves_ab.rs`, `tests/anim_ab.rs`, `crates/server/src/game/cod2_ladder.rs`, `crates/client/src/play/cod2_predict.rs` |
| `pickup` | `tools/run_probe_cod2.sh` with `probe_pickup.gsc`, `toujane-health` with `probe_health.gsc`, `toujane-takes` with `probe_takes.gsc`, its `Weapon;` lines from that run's `games_mp.log` | `crates/server/src/game/cod2_pickup_ab.rs` |
| `scriptmodel` | `tools/run_probe_cod2_gsc.sh` with `probe_scriptmodel.gsc` (`sherman.txt`) or `probe_pallets.gsc` (`pallets.txt`), no client | `crates/server/src/game/cod2_scriptmodel_ab.rs` |
| `shots` | `tools/run_probe_cod2_gsc.sh` with `probe_shotspot.gsc`, one demo a spot (below) | `tools/retail_shot_diff.sh cod2` |
| `skel` | `cod2_lnxded` under gdb (`tools/re/cod2_skel_gdb.py`), the pose build per player | `tests/skel_ab.rs` |
| `stance` | `tools/run_probe_cod2.sh poses` with `probe_stance.gsc` and `SECOND=still30`; the poser's cmds and playerstates, his `solid` off the other client's snapshots as `# solid` lines | `crates/server/src/game/cod2_stance_ab.rs` |
| `trace` | `cod2_lnxded` under gdb (`tools/re/cod2_trace_gdb.py`), the `DObjTraceline` calls of the capture beside each | `tests/dobj_trace_ab.rs`, `crates/server/src/game/cod2_antilag_ab.rs`, `cod2_hitpose_ab.rs` |
| `traces` | `cod2_lnxded` running the gametype `examples/trace_probe.rs` writes: `bulletTrace`, `physicsTrace` and `placeSpawnPoint` per stock map | `tests/trace_ab.rs` |
| `turret` | `tools/run_probe_cod2.sh` with `probe_turret.gsc` | `crates/server/src/game/cod2_turret_ab.rs` |
| `mp_toujane-spectate.bin` | the first 40 server messages of `examples/spectate.rs --fly --save ... --save-messages 40` beside a `--join --fly` client; binary, recipe in `tests/replay.rs`'s module comment and `cod2-protocol.md` 10 | `tests/replay.rs`, `tests/demo.rs`, `src/net/write.rs`, the client's CoD2 scene, effect and sound tests |

## `shots`

Each `.dm_1` holds the opening gamestate and the first four messages of a
spectator that the CoD1 probe `client-probes/probe_shotspot.gsc` holds on the
retail server, the frame `tools/retail_shot_diff.sh cod2` compares
(`docs/dev/retail.md`, "Retail screenshot diffs"). With the row's eye and view:

```
SRV="+set probe_x <x> +set probe_y <y> +set probe_z <z> +set probe_pitch <pitch> +set probe_yaw <yaw>" \
PROBE_UNTIL='PROBE start done' SECS=60 CLIENT='VCOD_PROBE_STILL=1 VCOD_PROBE_RECORD=<dir>/<spot> \
    vcod --game cod2 --net-probe 127.0.0.1:$PORT --probe-secs 6' \
    tools/run_probe_cod2_gsc.sh crates/gsc/tests/fixtures/semantics/client-probes/probe_shotspot.gsc <map>
```

A row with players has `+set probe_allies_x`, `_y`, `_z` and `_yaw` in `SRV`
(and `probe_axis_x` and so on for the second), and in `CLIENT`, 8 s before the
recorder, a `VCOD_PROBE_STILL=1 vcod ... --probe-team allies --probe-secs 25 &`
for each. The demo is cut behind its fifth record with the two -1 longs put
back.

| Spot | Map | Eye | Pitch, yaw | Shows |
|---|---|---|---|---|
| `carentan_salon` | mp_carentan | 426 2158 236 | 0 270 | an interior with a lamp; allies at 380 1990 180 yaw 60 |
| `carentan_street` | mp_carentan | 384 -248 280 | 5 90 | day, stone and wood, a tree |
| `decoy_night` | mp_decoy | 5762 -13836 -259 | 0 18 | night, lamplight on sand |
| `farmhouse_dusk` | mp_farmhouse | -336 -1464 576 | 10 135 | dusk, trees |
| `harbor_ship` | mp_harbor | -9500 -7500 900 | 25 90 | water, snowed roofs, fog to the horizon |
| `leningrad_snow` | mp_leningrad | 330 818 200 | 8 248 | snow; allies at 290 680 200 yaw 40 with mosin_nagant_mp, axis at 215 620 200 yaw 90 |
| `matmata_truck` | mp_matmata | 2616 5096 96 | 0 60 | desert, palms; allies at 2700 5330 60 yaw 200, axis at 2830 5260 60 yaw 200 |
| `toujane_roofs` | mp_toujane | -170 1008 456 | 5 34 | sunlit walls, awnings far off |

### `shots/fp`

What a living player sees, for `tools/retail_shot_diff.sh cod2 fp`: vcod's
client plays under the CoD1 probe `client-probes/probe_shotfirst.gsc` and
records himself. The keys and times are those of "shots/fp" in
`crates/common/tests/fixtures/README.md`, the server that of `shots` above, all on
mp_carentan:

| Spot | Feet | Pitch, yaw | Gun, health, keys |
|---|---|---|---|
| `street_sun` | 384 -248 222 | 5 90 | m1garand_mp |
| `salon_crouch` | 426 2158 178 | 0 270 | thompson_mp; `gocrouch` |
| `salon_sights` | 426 2158 178 | 0 270 | thompson_mp; `gocrouch`, `toggleads` |
| `street_scope` | 384 -248 176 | 0 90 | springfield_mp; `gocrouch`, `toggleads` |
| `street_prone_hurt` | 384 -248 176 | -5 90 | bar_mp, 25; `goprone` |
| `street_scene` | 384 -248 176 | 0 90 | m1garand_mp; the scene, not cut |

`street_scene` has `probe_fx_wait 5.5`, `probe_fx_a`
`fx/explosions/grenadeExp_concrete.efx` and `probe_fx_b`
`fx/props/american_smoke_grenade.efx` at 384 60 180, and the second player at
330 -20 176. The recorder's keys are `1 record street_scene`, `2.5 +attack`,
`0.35 -attack`, `1 say hello there`, `6 stoprecord`.
