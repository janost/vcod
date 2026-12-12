# CoD4 1.7 map x gametype sweep

Every claim here is VERIFIED by the sweep itself (vcod-server and the
in-process client on this repo's code, lavapipe) unless it carries its
own label.

## 1. The tool

`COD4_DIR=... cargo run -p vcod --features testing --example client_tools --
cod4_map_sweep` (`crates/client/src/tools/cod4_sweep.rs`, its header lists the
knobs). Per map, vcod-server loads it with six shooting bots and
`sv_mapRotation` naming the map once for each of war, dm, sd, sab, dom and
koth (time limits 0.5 min, round limits 1); one client joins through the
stock menus (auto-assign, `assault_mp,0`) and plays through
`Cod4Client::pump` into a headless 320 x 240 renderer, firing and walking.
Each level runs to `postgame` and the server's own `map_rotate`; one that
does not end in 180 s (120 s before 2026-12-12, section 6), or does not
rotate 60 s past its end, is forced on and marked. A row: the level loaded, its match ended, it rotated on its
own, the client spawned, the script errors (`ScriptRuntime::aborts`), the
bots' stalled share of playing bot-time (bot_match's rule: 12 s inside
150 units, not engaged, in cover, retreating or on an objective), the
client's and the server's own warnings (repeats counted), and a panic.

Run one map a process (`VCOD_SWEEP_MAPS=<map>`, `VCOD_SWEEP_JOBS=1`)
under a local wrapper script: a map peaks near 3 GB and takes 5 to 8 minutes.

## 2. Run of 2026-10-27

All 21 maps, 126 pairs, one map a process under a local wrapper, with
`VCOD_SWEEP_LEVEL_SECS=180`. The first ten maps ran on a tree with the
script model damage (`entity_damage.rs`); mp_creek and mp_killhouse ran
after fix 8 below.

| map | gametype | load | end | rotate | client spawn | script errors | stall % | client warn | server warn | panic |
|---|---|---|---|---|---|---|---|---|---|---|
| mp_backlot | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_backlot | dm | yes | yes | yes | yes | 0 (0 distinct) | 1.2 | 0 | 0 |  |
| mp_backlot | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_backlot | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_backlot | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_backlot | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_bloc | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_bloc | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_bloc | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_bloc | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.4 | 0 | 0 |  |
| mp_bloc | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_bloc | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_bog | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_bog | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_bog | sd | yes | yes | yes | yes | 0 (0 distinct) | 1.1 | 0 | 0 |  |
| mp_bog | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_bog | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_bog | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_broadcast | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_broadcast | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_broadcast | sd | yes | yes | yes | yes | 0 (0 distinct) | 1.1 | 0 | 0 |  |
| mp_broadcast | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.3 | 0 | 0 |  |
| mp_broadcast | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_broadcast | koth | yes | yes | yes | yes | 0 (0 distinct) | 1.2 | 0 | 0 |  |
| mp_carentan | war | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_carentan | dm | yes | yes | yes | yes | 0 (0 distinct) | 1.2 | 0 | 0 |  |
| mp_carentan | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.9 | 0 | 0 |  |
| mp_carentan | sab | yes | yes | yes | yes | 0 (0 distinct) | 1.4 | 0 | 0 |  |
| mp_carentan | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_carentan | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_cargoship | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_cargoship | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_cargoship | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_cargoship | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_cargoship | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_cargoship | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_citystreets | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_citystreets | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_citystreets | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_citystreets | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_citystreets | dom | yes | yes | yes | yes | 0 (0 distinct) | 1.8 | 0 | 0 |  |
| mp_citystreets | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_convoy | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_convoy | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_convoy | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_convoy | sab | yes | yes | yes | yes | 0 (0 distinct) | 1.0 | 0 | 0 |  |
| mp_convoy | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_convoy | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_countdown | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_countdown | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_countdown | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.8 | 0 | 0 |  |
| mp_countdown | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_countdown | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_countdown | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_crash | war | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_crash | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_crash | sd | yes | yes | yes | yes | 0 (0 distinct) | 7.1 | 0 | 0 |  |
| mp_crash | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.4 | 0 | 0 |  |
| mp_crash | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_crash | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |

The other eleven maps:

| map | gametype | load | end | rotate | client spawn | script errors | stall % | client warn | server warn | panic |
|---|---|---|---|---|---|---|---|---|---|---|
| mp_crash_snow | war | yes | yes | yes | yes | 0 (0 distinct) | 1.2 | 1 | 0 |  |
| mp_crash_snow | dm | yes | yes | yes | yes | 0 (0 distinct) | 1.2 | 0 | 0 |  |
| mp_crash_snow | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_crash_snow | sab | yes | yes | yes | yes | 0 (0 distinct) | 1.0 | 0 | 0 |  |
| mp_crash_snow | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_crash_snow | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_creek | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_creek | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_creek | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_creek | sab | yes | yes | yes | yes | 0 (0 distinct) | 1.1 | 0 | 0 |  |
| mp_creek | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_creek | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_crossfire | war | yes | yes | yes | yes | 0 (0 distinct) | 1.2 | 0 | 0 |  |
| mp_crossfire | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_crossfire | sd | yes | yes | yes | yes | 0 (0 distinct) | 1.4 | 0 | 0 |  |
| mp_crossfire | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_crossfire | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_crossfire | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_farm | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_farm | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_farm | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_farm | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.3 | 0 | 0 |  |
| mp_farm | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_farm | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_killhouse | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_killhouse | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_killhouse | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_killhouse | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.5 | 0 | 0 |  |
| mp_killhouse | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_killhouse | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_overgrown | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_overgrown | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_overgrown | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_overgrown | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_overgrown | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_overgrown | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_pipeline | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_pipeline | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_pipeline | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_pipeline | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.3 | 0 | 0 |  |
| mp_pipeline | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_pipeline | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_shipment | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_shipment | dm | yes | yes | yes | yes | 0 (0 distinct) | 2.0 | 0 | 0 |  |
| mp_shipment | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_shipment | sab | yes | yes | yes | yes | 0 (0 distinct) | 12.1 | 0 | 0 |  |
| mp_shipment | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.7 | 0 | 0 |  |
| mp_shipment | koth | yes | yes | yes | yes | 0 (0 distinct) | 3.4 | 0 | 0 |  |
| mp_showdown | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_showdown | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_showdown | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.4 | 0 | 0 |  |
| mp_showdown | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_showdown | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_showdown | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_strike | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_strike | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_strike | sd | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 1 |  |
| mp_strike | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_strike | dom | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_strike | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.6 | 0 | 0 |  |
| mp_vacant | war | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_vacant | dm | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_vacant | sd | yes | yes | yes | yes | 0 (0 distinct) | 2.1 | 0 | 0 |  |
| mp_vacant | sab | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |
| mp_vacant | dom | yes | yes | yes | yes | 0 (0 distinct) | 1.8 | 0 | 0 |  |
| mp_vacant | koth | yes | yes | yes | yes | 0 (0 distinct) | 0.0 | 0 | 0 |  |

Every pair loaded, ended, rotated on its own and had the client spawn,
with no script error and no panic. Against the 2026-10-26 run:

- No new script error. The call-scoped `endon` (cod4-gsc.md 4.2) let
  no thread run on into an error, and ended none that a level's end or
  rotation waits on.
- The 12 script errors of the earlier run (mp_bloc `sab`, mp_bog `sd`,
  mp_carentan `sab`; fixes 4 and 5) are gone.
- Its client warnings (the root-grafted `prop_suitcase_bomb` and stowed
  RPGs, fixes 6 and 7) are gone. The one left is mp_crash_snow `war`'s
  missing alias (Left 3).
- At 180 s a level, the three `sab` pairs it forced on (mp_creek,
  mp_overgrown, mp_shipment) end and rotate on their own.
- The stall share moves from run to run (mp_broadcast `koth` 4.8 on an
  earlier tree, 0.0 here); every other column matched.

## 3. Findings and fixes, by count

Fixes 1 to 7 came out of the 2026-10-26 run, 8 to 10 out of the 2026-10-27 one.

1. 1974 + 38 wgpu validation errors on mp_cargoship `war`: the map has
   more reflection probes than wgpu's default 256 array layers hold,
   so the probe cube array, and every entity bind group with it, was
   invalid. Fixed: the devices ask for the adapter's layer limit, and a
   probe past it is left out (cod4-world.md 9.7). The live client had
   the same default limit.
2. A client panic (`attempt to add with overflow`, `trajectory.rs`) on
   mp_backlot `sab`, which ended that map's sweep: a destroyed car's
   `physicsLaunch` sends `trDuration` 0x7fffffff, and the trajectory's end
   time overflowed. Fixed: the clocks wrap as retail's `int`s do.
3. 20 script errors on mp_backlot `sab`, `_utility::play_sound_on_tag:699`
   "failed to link entity since tag ... does not exist": a CoD4 `linkTo`
   looked the tag up on the `.iwd` search path, which holds no xmodel.
   Fixed: it reads the zones' bind tags (cod4-gsc.md 3.4).
4. 12 script errors, `_globallogic::Callback_PlayerKilled:4787`, on `sd`
   and `sab` (mp_bloc, mp_bog, mp_carentan): the bomb's
   `radiusDamage(..., player)` dropped its attacker, so the kill read the
   world. Fixed: 1.7's builtin reads the attacker and the method's
   inflictor, and `weaponClass` of no weapon is `"none"`
   (cod4-combat.md 10.10).

5. The world's classname: 1.7's `SP_worldspawn` writes `worldspawn`
   (cod4-gsc.md 3.5). vcod's world carries it, so a blast with no
   attacker does not fail `Callback_PlayerKilled:4787`.
6. `prop_suitcase_bomb` and `weapon_rpg*_stow` grafted by their root
   (15 pairs of the first run): the roster indexed a new tag after the
   frame's configstring flush, so the client saw `attachTagIndex` a
   snapshot ahead of its string. Fixed: the roster's writes flush before
   the messages (cod4-player-anims.md 5).
7. One stowed RPG still grafted by its root on mp_shipment `dom` after
   fix 6: vcod indexed tags only for a playing or dead client (CoD1's
   rule), where 1.7's `ClientEndFrame` indexes every client's
   (cod4-player-anims.md 5). Fixed; not re-swept.

8. The sweep's client panicked at load on mp_creek and mp_killhouse
   (`create_buffer_init`, "Buffer with 'map vertices' label is
   invalid"), on every gametype after the first. With every static model
   LOD baked (the static model LOD work) their world vertex buffers are
   393 MB and 303 MB, past wgpu's default 256 MB `max_buffer_size`. The
   window's device had the adapter's limit; the headless one the sweep
   and `pipeline_check` build did not. Fixed: both take one
   `renderer::device_limits`. Gate:
   `renderer::pipeline_check::headless_device_has_the_window_limits`.
   The live client was never affected.

9. The bot stalls of the 2026-10-27 run (mp_shipment `sab` 12.1 %,
   `koth` 3.4 %; mp_crash `sd` 7.1 %) had two causes
   (bot-objectives.md 12.8). On mp_shipment every zone's stand lay
   outside the yard: the graph's largest component is the
   out-of-bounds grounds a ladder's ends flood, and the stand came from
   it, so bots stood pressed against the yard's south wall at y -617.
   Fixed: stands come from the floor the spawns flood. On mp_crash the
   bots ran at a mantle edge's end node, which a body run at is never
   offered the climb. Fixed: they run at the landing the graph's climb
   reached. INFERRED (`bot_match` traces). A sweep of mp_crash,
   mp_shipment and mp_strike on the fix (one process, three jobs) read
   0.0 % on every pair but mp_crash `sab` 0.7, mp_shipment
   `dom` 0.7 and mp_strike `sab` 0.4. VERIFIED (the sweep). One sweep's
   share moves from run to run: a sweep of mp_shipment alone on the
   tree before the fix read `sab` 0.0 and `dom` 3.3 (VERIFIED, the
   sweep); `bot_match`'s fixed seeds measure the change.
10. The sweep filed a level's load-time lines under the level before:
   the server logs while the console's `map_rotate` loads the next
   level, before the sweep sees the new level and marks its pair. The
   mp_strike `sd` spawn in solid was `sab`'s. Fixed: the marker goes in
   ahead of the frame's lines. VERIFIED (the re-sweep files it under
   `sab`).

## 4. Left, ranked

1. Bot stalls: after fix 9 no pair of the three maps re-swept is over
   1 %; mp_vacant `sd` (2.1 %) was not re-swept.
2. mp_strike `sab`: one `placeSpawnPoint` "Spawn point entity 315 is in
   solid", which retail 1.7 prints for the same spawn
   (cod4-collision.md 5): not a divergence.
3. mp_crash_snow `war`: `loopSound alias "emt_christmas_heli_radio" is
   not in the alias table`. The map's createfx script names it, and no
   stock zone carries an alias of that name: the string's only copy in
   `zone/english/*.ff` is the script line. VERIFIED (the inflated zones).
   Retail has nothing to play there either. INFERRED.

## 5. The soak

The sweep checks that every level loads, ends and rotates; the soak
checks what a player would hit on the way. `tools/cod4_soak.sh <outdir>
[map...]` runs `tools::cod4_sweep::cod4_soak` one map a process (the run
here went through a local wrapper script as `WRAP`). Per map, vcod-server
loads it with six shooting bots and rotates through war, dm, sd, koth and
sab at 3 min time limits (`VCOD_SOAK_MINUTES`), one round each. The client
joins through the stock menus and plays through `main`'s whole CoD4
frame: `Session::pump`, `scene`, `draw_view`, `ViewTail` and the HUD
quads, rendered at 10 Hz (`VCOD_SOAK_RENDER_HZ`) into a 320 x 240
lavapipe target. Its player (`Player`) walks random paths on the bots'
nav graph, jumps when held up, fires in bursts, throws a frag every 10 to
20 s, opens the scoreboard for 1.5 s every 15 to 30 s and the Esc menu
for 2 s every 25 to 45 s, and answers the team and class menus after
each death and level change.

On top of the sweep's table, `soak.md` counts per pair: the player's
spawns, deaths, frags, board and Esc opens, paths and waypoints reached;
every wgpu validation error; the debug lines that name a problem (an
unknown alias, a missing tag, a menu item or dvar not found); audio cues
whose alias is not in the table; client frames whose CPU side passed
100 ms, by the part that took longest (`pump`, `hud`, `view weapon`, `fx
and sound`, `hud upload`) and what the player did that frame; server
ticks past 100 ms, and those past it on a CPU (cod4-server-frame.md
9); the process's resident set at the level's first and
last sample. `VCOD_FRAME_PROFILE=<path>` adds the frame profile by stage
(`tools/cod4_perf.py`'s format).

The server's first tick on a new map blocks on the bots' nav graph
because the harness asks it to (`wait_for_graph`), and the client gets the
server's address only once the graph has landed (section 6). A live
server builds the graph in the background, so the soak counts no server
stall before the graph lands.

### 5.1 Run of 2026-10-27

All 21 maps x 5 gametypes, 105 pairs, about 25 minutes a map, with fix 1
below in. Totals: 522 spawns, 445 deaths, 951 frags,
559 board opens, 268 Esc menus, 1014 paths with 19371 waypoints reached,
880890 frames. The sweep's columns came out clean on every pair: loaded,
ended, rotated on its own, client spawned, no script error, no panic.
With sd at one round, an sd level ran 73 to 221 s. A sab level ran 116 to
316 s: past its time limit the match goes to overtime and ends on a
plant or a defuse (INFERRED from `game["state"]` staying `playing` past
the limit; the 180 s budget the first run gave it forced two levels on).

| finding | pairs | count | what a player sees | status |
|---|---|---|---|---|
| the client kept every snapshot | all 105 | +100 to 250 MB a level | memory grows for as long as you play | fixed (1) |
| first-use loads: a mark's material, an effect's sprite images | 21 (every first level), a few later | 137 of 160 client stalls on the first level, 15 to 250 ms each | a hitch at your first shot into each surface, the first explosion, the first tracer | fixed (2) |
| the first frame after the join | 21 | one 600 to 1300 ms frame | a pause as the level first draws | fixed (3) |
| server tick past 100 ms | 3 | 101 to 125 ms | none (one tick each) | harness (4) |
| missing alias `emt_christmas_heli_radio` | mp_crash_snow war | 1 | none | left (Left 3 above) |
| spawn point in solid | mp_strike koth | 1 | none | left (Left 2 above) |

No wgpu validation error, no unknown sound alias in play, no menu or HUD
expression error and no problem debug line in any of the 105 pairs.

1. A live session's `Client::snapshots` held every snapshot parsed, and
   two per-frame readers (`Cod4Session::scene`'s `rposition`, the damage
   feedback's `update`) walked the whole list. The run before the fix
   (the first five maps) showed the resident set growing 100 to 250 MB a
   level after the first (mp_backlot 3332 -> 3562, mp_bog 3147 -> 3890
   over four levels). Fixed: a live session sheds down to the newest 1200
   (one minute at 20 snapshots a second) once it holds 2400
   (`Client::shed`, `KEEP_SNAPSHOTS`); a demo sheds the same way (it
   only reads forward), and a capture keeps all of its snapshots, which
   tests index by number. After the fix, a level after the first moves the
   resident set by -1262 to +183 MB, with no growth from level to level.
   Retail's client holds `cl.snapshots[PACKET_BACKUP]`, a ring of 32
   (INFERRED, the Q3 lineage's ; not read out of iw3mp.exe).
   Gate: `play::cod4::tests::live_session::cod4_live_session_sheds_old_snapshots_and_plays_on`
   (a live join on vcod-server sheds at 80, fires, and the clock, scene
   and own fire events carry on) and
   `play::cod4::tests::demo::cod4_demo_sheds_old_snapshots_and_plays_on` (a
   retail demo shed at 80 fires the events it fires unshed).
2. The fx pass loaded an effect material's images the first frame it
   drew it, and the mark pass built a mark material (images, stage bind
   groups, a pipeline per blend) the first frame a mark of it landed. A
   frame profile of mp_cargoship war (`VCOD_FRAME_PROFILE`) put the
   mid-level CPU spikes in `fxdraw`: `images/antiaircraft_tracer.iwi`
   252 ms, `exp_spark` 72 ms, `dirtchunks` 75 ms, `fire_patch_ember_add`
   77 ms, `ak47_flares` 45 ms, and the marks `gfx_impact_metal_painted01`
   168 ms, `gfx_impact_black01` 167 ms, `gfx_crater_blacktop` 123 ms on
   lavapipe. Fixed: when the client hands the level's effects to the fx
   system it builds every `Decal` element's mark material unlit
   (`Renderer::prewarm_marks`) and loads every other element's images
   and the tracer's (`Renderer::prewarm_fx`). A surface's first mark then
   builds only its lightmap's bind groups (0.1 ms). After the fix the same
   level loaded no fx image and registered no mark shader in play. Gate:
   `play::cod4_sweep::cod4_live_first_impact_marks_build_nothing_in_play`
   (a live client on mp_crash fires into the ground; it fails without the
   mark prewarm).
3. The first frame after the join: `net` 622 ms (the gamestate and the
   first snapshots), then `bodies` 389 ms and `pose` 237 ms (the first
   pose of every player model) on mp_cargoship. It comes once a map, as
   the level first draws. Retail spends that time behind its loading
   screen (INFERRED). Fixed: the HUD zones, the effects and every entity
   model build with the load (`Cod4Client::prewarm`); the `net` part
   was the HUD's zones, not the gamestate (cod4-client-perf.md 17).
4. Three single ticks of 101 to 125 ms (mp_citystreets war and sd,
   mp_shipment war), with the client and lavapipe on the same eight
   cores. Not reproduced. The harness: a client joining a level stalls
   every server in its process for 18 to 66 ms on the address space's
   lock while lavapipe compiles, and a dedicated server alone, nav builds
   included, ran no tick past 27 ms (cod4-server-frame.md 9). The table
   counts the stalls on a CPU apart.

The renders themselves (lavapipe's `submit` and `acquire`, 100 to 500 ms
when the view takes in the whole map) are not counted as stalls; they
say nothing about a GPU.

## 6. Connect failures and a forced `sab` (2026-12-12)

The December sweeps at the default `VCOD_SWEEP_JOBS=3` failed mp_shipment
on every run and mp_creek and mp_cargoship `sab` once each. Two causes,
both in the harness.

1. The join timed out behind the nav build. The server thread loaded the
   map, handed the client its address, then ran its first frames, and the
   frame that starts the bots' graph blocks on it (`wait_for_graph`). No
   packet is read meanwhile. The client's challenge resends `getchallenge`
   for 30 s (`Conn::challenge_reply`) and ended with `no challengeResponse`.
   Its thread then ended, `client_gone` stopped the server, and the other
   five gametypes never loaded: one failure showed as six rows. The graph
   builds (`nav_build` with `GAME=cod4`, dev profile, eight cores, other
   jobs on the machine): mp_shipment 29.3 s, mp_creek 15.2 s, mp_crash
   5.1 s, mp_cargoship 4.5 s, mp_killhouse 1.2 s. Alone under the
   exclusive lock, mp_shipment's first tick took 21.4 s and the client
   joined at 23.7 s. Three maps at once push mp_shipment past 30 s every
   time and mp_creek now and then. Fixed: `serve` runs the level's frames
   until the graph has landed and only then binds the socket and hands
   out the address.
2. The level budget was shorter than a `sab` overtime. `sab.gsc`'s
   `onTimeLimit` always starts `onOvertime`, which ends the match in a tie
   after 90 s of unplanted time and stops its count while a bomb is
   planted (`level.bombTimer`, dvar `bombtimer`, 45 s by default);
   VERIFIED (the rawfile, `common_mp.ff`). A 30 s level that reaches the
   full overtime ends past 120 s. mp_cargoship `sab` four times in one
   process, alone: three levels ended at 88, 97 and 92 s of server
   frames, one was forced at 120.8 s, still `playing`; server frames and
   wall time agreed within 0.5 s on each. Fixed: the budget is the time
   limit plus 150 s, as the soak's already was (180 s for the sweep). The
   2026-10-27 run (section 2) set `VCOD_SWEEP_LEVEL_SECS=180` by hand.


## 7. No client spawn on objective gametypes (2026-12-12)

The December sweeps at `VCOD_SWEEP_JOBS=3` read "client spawn: no" on 75
to 83 of 126 pairs: sd, sab, dom and koth on most maps, never war or dm.
The 2026-10-27 run (section 2) ran one map a process. The column read
true: a client bug, which the harness's server brought out.

1. Alone (`VCOD_SWEEP_MAPS=mp_backlot`, `VCOD_SWEEP_JOBS=1`) every pair
   of mp_backlot spawned. With mp_backlot, mp_bloc and mp_bog at three
   jobs, mp_backlot and mp_bog failed sd to koth and mp_bloc passed; a
   second run (war, dm, sd) failed sd on all three.
2. On a failing pair the client took the new level's gamestate and its
   connection went to `CA_ACTIVE`, but vcod-server held its slot at
   `CS_PRIMED` for the rest of the rotation: its reliable commands came
   in, no move with a cmd did, so no snapshot went out and nothing
   spawned. The team and class menus never opened.
3. Before the change the server thread sent nothing for 7 to 8 s while
   the client still played the old level; at war to dm no gap passed
   2 s (the client's acknowledges, read every 2 s). VERIFIED (the
   diagnostics). That frame loads the next level, and the in-process
   server sends `loadingnewmap` only after it, where vcod-server's
   binary sends it before the load (`Cod4Server::set_net_now`).
   INFERRED (the code).

   Traced the same day, with temporary laps (removed) on mp_backlot and
   mp_bog at three jobs. The level-load frame spent its time on the bots'
   nav graph, not the load: from `SV_SpawnServer`'s entry to the end of
   `load_level` took 0.9 to 1.5 s (map and zone load 0.2 to 0.9 s, script
   start and the spawn frames 0.1 to 0.3 s), then the bots' graph
   poll blocked the same tick for 3.6 to 6.6 s (`nav_background` is off in
   the sweep and the soak, `wait_for_graph`), and the tick ended 4.3 to
   7.0 s after the map change began. A repeated map and gametype reused
   the cached graph (poll 0 ms, tick 0.7 to 0.8 s); the objective
   gametypes changed the brush key and rebuilt it. VERIFIED (the laps).
   That the brushes of the objective gametypes are what change the key is
   INFERRED.

   The harness's `serve` now calls `set_net_now` once its socket is bound,
   for the sweep and the soak, as vcod-server's binary does. Before, the
   client read `loadingnewmap` 5 to 13 s after the map change began (the
   tick's end), by the laps on two maps at three jobs; after, 0 to 15 ms
   after `SV_SpawnServer`'s entry, ahead of the 250 ms wait and the load.
   Both runs spawned on 12 of 12 pairs and logged no illegible snapshot.
   VERIFIED (the laps and the summaries). The server's send-then-sleep
   order has its own test (`cod4_a_map_change_sends_loadingnewmap_then_sleeps`);
   the harness wiring has no cheaper seam than the sweep itself.
4. The client's cmd stamp stops 5000 ms past the newest snapshot
   (cod4-netfields.md 14), and vcod makes a cmd only when the stamp
   passes the last one's. After the gamestate the session's clock still
   came from the old level's snapshots, so no cmd was made and no move
   went. Retail's gamestate clears `cl`, the clock and the snapshot the
   cap reads included (cod4-netfields.md 14.3.2).
5. Fixed in the client: the gamestate clears the session's clock (the
   drawn time and the `ServerClock` delta), and the clock, the cmd
   stamp's cap and `spawn()` read only a snapshot read since it. `spawn()`
   had also read the old level's last snapshot after a gamestate, so a
   level could read as spawned on the body of the level before it.
6. After the fix the three maps at three jobs spawned on all 18 pairs,
   and the full sweep (21 maps, 126 pairs, `VCOD_SWEEP_JOBS=3`,
   `taskset -c 0-7`, 66 min) read yes on load, end, rotate and client
   spawn for every pair, with no script error, no panic and no stall
   share over 3 %. New in its warnings: 9 `ignoring illegible message:
   snapshot N deltas from M, which I don't hold` on mp_bog `sd` and
   mp_cargoship `koth`, the refusal of cod4-netfields.md 14.4, after
   which those clients still spawned. Earlier December runs had no
   client in those levels to compare.

   Traced the same day. The server held a delta base still while its
   snapshots went on, and the client's parse rings outgrew it. The
   cause was a client bug that the cmd-stamps change (cod4-netfields.md
   14.3.3) had already fixed:
   - **Not on the current tree.** Four runs got no refusal in 84 pairs.
     The runs were mp_bog, mp_cargoship and mp_backlot on lavapipe at
     three jobs; the full run's two batches of three maps on the GPU at
     three jobs; mp_bog and mp_cargoship at one job; and mp_bog,
     mp_broadcast and mp_cargoship at three jobs. Temporary logging
     showed that the server's base was never more than 7 messages behind
     the message it went in. VERIFIED (the logs).
   - **On the tree before that change.** mp_bog, mp_broadcast and
     mp_cargoship at three jobs refused one message, on mp_bog `koth`.
     The client's last events before the refusal were these: the
     gamestate; 36 moves with no base (the cmds before the level's first
     snapshot); that snapshot; one move with a base, acknowledging it;
     then 20 snapshots and no move. The server sent 7321 to 7341 off base
     7320, with 91 or 92 entities each, for 1.19 s with no move. 7320 to
     7340 put 21 × 92 = 1932 entities in the client's ring, past 0x780
     (1920), so the client refused 7341. Its next move acknowledged 7340
     and the bases moved on. VERIFIED (the logs on both sides).
   - **Why no move.** Before the change, vcod made a cmd only when its
     stamp passed the last cmd's. The cmds before the level's first
     snapshot ran on from the old level's last stamp, 1 ms a frame
     (389601 to 389636). The new level's clock then started 1.2 s behind
     that, and the next cmd (389643) went only when the clock passed it.
     VERIFIED (the logs). The level change holds the server's frame 3 to
     11 s at three jobs and about 3 s at one job. Meanwhile the client's
     old-level stamps run on to their 5 s cap, and the new level's first
     stamp is only 3.4 to 3.9 s past the old level's last one. VERIFIED
     (the logs, current tree). A held base therefore needs a slow level
     change, which is why it showed only at three jobs. INFERRED.
   - **Why these maps.** A snapshot carries every entity that is not
     hidden (cod4-pmove.md 15): 86 to 113 on mp_bog, 135 to 157 on
     mp_cargoship, and 12 to 18 on mp_broadcast. VERIFIED (the logs). A
     held base leaves the client's rings after about 20 messages on
     mp_bog and 14 on mp_cargoship, inside the 28 that the server deltas
     across, and never on a map of 18 entities. INFERRED (the
     arithmetic).
   - **The server.** vcod-server picked the base as retail's server picks
     it (cod4-netfields.md 14.4, "The server's base"), so there is no
     server fix. Retail's client makes a cmd every frame (14.3.3), so its
     base stands still only while the client runs no frames. INFERRED.
   - **The gate.** `cod4_live_map_change_after_a_silence_enters_the_world`
     now plays 3 s past the new level's spawn and fails on a base more
     than 10 messages behind, under the 14-20 where refusals start and
     over the 7 a loaded sweep reached. It measured 27 on the old tree and
     passes on the current one. VERIFIED (the test on both trees).
