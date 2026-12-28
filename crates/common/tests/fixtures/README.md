# vcod-common test fixtures

Recordings of the retail CoD 1.1d, 1.5b and United Offensive 1.51b servers.
The `.txt` files open with a `#` header holding their recipe; the `.bin`
and `.dm_<n>` files cannot carry one, so their recipes are listed here.

| Subdirectory | Recorded by | Read by |
|---|---|---|
| `net` | `vcod --net-probe` against a retail server: `gamestate-<tag>.bin` and `snapshots-<tag>.bin` pairs, most from `--save-snapshots --capture-tag <tag>`, `demo*.dm_<n>` from `--save-demo`, `www-redirect-*.bin` from `--probe-download` (`cod15-protocol-diff.md`, "HTTP downloads"). The recipe per tag is the table under "Fixtures are retail evidence" in `docs/dev/retail.md`. The untagged `gamestate.bin` / `snapshots.bin` pair came from `--save-fixture`: the gamestate off a populated 1.1 server running the CoDaM mod (`cod11-server-handshake.md`), the snapshots a lone spectator on mp_carentan (`docs/protocol-1.1.md`); recipe not recorded | `src/net/` tests, `vcod_common::testing::fixture_frames` users across the server and client tests |
| `shots` | 1.1d, one demo a spot (below) | `tools/retail_shot_diff.sh` |
| `patch` | 1.1d, 1.5b and UO: `bulletTrace` and straight-down traces over patches and terrain, two runs under gdb at the point arm | `src/collision/tests.rs`, `src/terrain.rs` tests |
| `skel11` | 1.1d, 1.5b and UO under gdb: a player's and a turret gun's DObj skeleton; `client-sampler-vectors.txt`, the 1.1, 1.5 and UO clients' clip sampler run in `tools/re/x87emu.py` by `tools/re/cod1_sampler_vectors.py` | `tests/skel11_ab.rs`, `tests/gunskel_ab.rs`, `crates/server/src/game/turret.rs`, `src/skeleton.rs` tests |

## `shots`

Each `.dm_1` holds the opening gamestate and the first four messages of a
retail 1.1d spectator on `client-probes/probe_shotspot`, the frame that
`tools/retail_shot_diff.sh` holds (`docs/dev/retail.md`, "Retail screenshot
diffs"). The recipe, with the row's eye and view:

```
tools/run_probe.sh client-probes/probe_shotspot <map> +set probe_x <x> \
    +set probe_y <y> +set probe_z <z> +set probe_pitch <pitch> +set probe_yaw <yaw>
vcod --net-probe 127.0.0.1:28970 --save-demo --capture-tag <spot> --probe-secs 3
```

A row with players has `+set probe_allies_x` and so on for where they stand
and, some seconds before the recorder, a client for each: `--probe-name allies
--probe-team allies --probe-yaw <yaw> --probe-secs 14`, or `axis`. The demo is
`tmp/probe-<spot>.dm_1`, cut behind its fifth record with the two -1 longs put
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
