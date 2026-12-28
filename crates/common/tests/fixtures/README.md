# vcod-common test fixtures

Recordings of the retail CoD 1.1d, 1.5b and United Offensive 1.51b servers.
The `.txt` files open with a `#` header holding their recipe; the `.bin`
and `.dm_<n>` files cannot carry one, so their recipes are listed here.

| Subdirectory | Recorded by | Read by |
|---|---|---|
| `net` | `vcod --net-probe` against a retail server: `gamestate-<tag>.bin` and `snapshots-<tag>.bin` pairs, most from `--save-snapshots --capture-tag <tag>`, `demo*.dm_<n>` from `--save-demo`, `www-redirect-*.bin` from `--probe-download` (`cod15-protocol-diff.md`, "HTTP downloads"). The recipe per tag is the table under "Fixtures are retail evidence" in `docs/dev/retail.md`. The untagged `gamestate.bin` / `snapshots.bin` pair came from `--save-fixture`: the gamestate off a populated 1.1 server running the CoDaM mod (`cod11-server-handshake.md`), the snapshots a lone spectator on mp_carentan (`docs/protocol-1.1.md`); recipe not recorded | `src/net/` tests, `vcod_common::testing::fixture_frames` users across the server and client tests |
| `shots` | 1.1d (`.dm_1`), 1.5b (`.dm_2`) and UO (`.dm_3`), one demo a spot (below) | `tools/retail_shot_diff.sh` |
| `patch` | 1.1d, 1.5b and UO: `bulletTrace` and straight-down traces over patches and terrain, two runs under gdb at the point arm | `src/collision/tests.rs`, `src/terrain.rs` tests |
| `skel11` | 1.1d, 1.5b and UO under gdb: a player's and a turret gun's DObj skeleton; `client-sampler-vectors.txt`, the 1.1, 1.5 and UO clients' clip sampler run in `tools/re/x87emu.py` by `tools/re/cod1_sampler_vectors.py` | `tests/skel11_ab.rs`, `tests/gunskel_ab.rs`, `crates/server/src/game/turret.rs`, `src/skeleton.rs` tests |

## `shots`

Each demo holds the opening gamestate and the first four messages of a
spectator of its build's retail server on `client-probes/probe_shotspot`, the frame that
`tools/retail_shot_diff.sh` holds (`docs/dev/retail.md`, "Retail screenshot
diffs"). The recipe, with the row's eye and view:

```
tools/run_probe.sh client-probes/probe_shotspot <map> +set probe_x <x> \
    +set probe_y <y> +set probe_z <z> +set probe_pitch <pitch> +set probe_yaw <yaw>
vcod --net-probe 127.0.0.1:28970 --save-demo --capture-tag <spot> --probe-secs 3
```

On 1.5 and UO `COD_VERSION` picks the server, and on UO the client takes
`--game uo`.

A row with players has `+set probe_allies_x` and so on for where they stand
and, some seconds before the recorder, a client for each: `--probe-name allies
--probe-team allies --probe-yaw <yaw> --probe-secs 14`, or `axis`, and
`probe_allies_weapon` for a weapon other than the default. The demo is
`tmp/probe-<spot>.dm_<n>`, cut behind its fifth record with the two -1 longs put
back; the `-<spot>.bin` pair the probe writes beside it is not kept.

| Spot | Map | Eye | Pitch, yaw | Shows |
|---|---|---|---|---|
| `carentan_square` | mp_carentan | -640 1000 60 | 0 20 | crates, sandbags, walls, a fence, cobbles; allies at -300 1250 0 yaw 200, axis at 60 1200 0 yaw 290 |
| `carentan_room` | mp_carentan | 330 1210 60 | 0 45 | an interior with wallpaper, a wainscot and furniture; allies at 440 1300 8 yaw 0 |
| `brecourt_field` | mp_brecourt | -300 -900 80 | 0 40 | terrain, trees, hedges, a flak gun under its net |
| `brecourt_bunker` | mp_brecourt | 1180 -860 10 | 0 250 | an interior lit by bulbs, props near |
| `harbor_water` | mp_harbor | -6336 -6476 248 | 20 195 | water, snow, fog |
| `chateau_door` | mp_chateau | -300 1100 200 | 0 20 | night, spot-lit stone, lamps, the door |
| `depot_yard` | mp_depot | -2800 -1872 248 | 0 45 | a coloured sky, boxcars, wire fences, coronas |
| `ship_deck` | mp_ship | 7200 -900 600 | 0 140 | the ocean, guns, railings, the flag |
| `powcamp_sheds` | mp_powcamp | -1175 778 400 | 5 45 | sheds with lit windows, crates, far trees in fog |

1.5, on the maps 1.1 does not have:

| Spot | Map | Eye | Pitch, yaw | Shows |
|---|---|---|---|---|
| `bocage_lane` | mp_bocage | 272 3824 320 | 10 135 | hedges, exponential fog, a sky |
| `neuville_road` | mp_neuville | -16168 3024 176 | 0 23 | ruins, exponential fog, a sky |
| `stalingrad_yard` | mp_stalingrad | 2396 -264 60 | 0 270 | snow, linear fog; allies at 2300 -420 40 yaw 90 with mosin_nagant_mp, axis at 2480 -440 40 yaw 270 |
| `tigertown_ruins` | mp_tigertown | -1873 -53 439 | 10 315 | sunlit crates, a tree, a road drawn over the ground |

United Offensive:

| Spot | Map | Eye | Pitch, yaw | Shows |
|---|---|---|---|---|
| `berlin_night` | mp_berlin | -3496 3216 752 | 7 180 | night, lit windows, tanks |
| `cassino_square` | mp_cassino | -500 -600 80 | 0 50 | a Sherman, soot on a wall, a far mountain; allies at -380 -500 -8 yaw 0 |
| `foy_village` | mp_foy | 1000 904 448 | 5 225 | snowed pines near and far, linear fog |
| `kharkov_street` | mp_kharkov | 384 -640 -70 | 0 10 | trams, street lights; allies at 640 -650 -138 yaw 190 with ppsh_mp, axis at 760 -520 -138 yaw 0 with mp44_mp |
| `kursk_car` | mp_kursk | 4180 -15650 170 | 5 60 | a GAZ-67, a straw roof, a turning windmill, exponential fog |
| `peaks_dusk` | mp_peaks | -912 -384 464 | 5 45 | snow at dusk, scrolling clouds |
| `rhinevalley_view` | mp_rhinevalley | -5992 -9932 4096 | 10 45 | the farthest view, mountains, exponential fog |
| `sicily_shore` | mp_sicily | 1108 -948 1090 | 10 135 | the sea, pines, a red sky |

### `shots/fp`

What a living player sees: vcod's client plays on the build's retail server
under `client-probes/probe_shotfirst` and records himself. The spots of
`tools/retail_shot_diff.sh ... fp`. The recipe, with the row's place, view,
gun and health (0 leaves it alone):

```
tools/run_probe.sh client-probes/probe_shotfirst <map> +set probe_x <x> \
    +set probe_y <y> +set probe_z <z> +set probe_pitch <pitch> +set probe_yaw <yaw> \
    +set probe_weapon <gun> +set probe_health <health>
vcod --window 800x600 --no-audio --connect 127.0.0.1:28970 --exec-after "4 echo spawned" \
    --exec-after "1 <key>" ... --exec-after "2 record <spot>" \
    --exec-after "1.5 stoprecord" --exec-after "0.5 quit"
```

A still is cut behind its fifth record, as above. Map mp_carentan, on UO
`square_*` mp_cassino:

| Spot | Builds | Feet | Pitch, yaw | Gun, health, keys |
|---|---|---|---|---|
| `square_sun` | 1.1, 1.5 | -640 1000 0 | 5 20 | m1garand_mp |
| `square_sun` | UO | -500 -600 20 | 5 50 | m1garand_mp |
| `room_sights` | all | 440 1300 8 | 0 0 | m1carbine_mp; `gocrouch`, `+speed` |
| `street_scope` | 1.1, 1.5 | -300 1250 0 | -5 200 | springfield_mp; `gocrouch`, `+speed` |
| `square_scope` | UO | -500 -600 20 | -5 50 | springfield_mp; `gocrouch`, `+speed` |
| `square_prone_hurt` | 1.1, 1.5 | -640 1000 0 | -5 60 | thompson_mp, 25; `goprone` |
| `square_prone_hurt` | UO | -500 -600 20 | -5 80 | bar_mp, 25; `goprone` |
| `street_scene` | all | -300 1250 0 | 0 212 | thompson_mp; the scene below, not cut |

`street_scene` adds `probe_fx 1`, `probe_fx_wait 5.5`, `probe_fx_a` and `_b`
`fx/explosions/grenade2.efx` (UO's `_b` is `fx/smoke/smoke_grenade.efx`) at
-560 1180 0, and the second player at `probe_axis_*` -640 1100 0: 9 s after the
server is up, `vcod --net-probe ... --probe-name other --probe-say "3:say hello
there" --probe-secs 25`. The recorder's keys are `1 record street_scene`,
`2.5 +attack`, `0.35 -attack`, `7 stoprecord`.
