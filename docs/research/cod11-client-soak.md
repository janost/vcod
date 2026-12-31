# The CoD1 client soak (1.1 and United Offensive 1.51)

`tools/cod1_soak.sh` runs vcod-server with six shooting bots and the real
`vcod` binary, joined through the stock menus and played by `VCOD_SOAK`
(`play::cod1_soak`), over every stock map and gametype. `tools/cod1_soak.py`
writes the report; both headers have the details. CoD1's frame is `lib.rs`'s
`App`, with no `pump` to run in process, so this soak drives the binary where
the CoD2 and CoD4 ones run a session headless.

A run is good with no panic, no wgpu error, no client frame past 100 ms of
CPU in play, a resident set that is flat after a map's first level, and no
problem line but those below. A UO level's round start runs `map_restart` in
one server frame, 107 to 622 ms.

## 3. What a level reads before its first frame

Retail's `CG_RegisterGraphics` (cgame_mp_x86.dll 0x30020da0) registers,
under `LOADING... - server models`, every model configstring from 0x10d
(269) to the first empty one through `trap_R_RegisterModel` (0x30030920
with 7), then every effect configstring from 0x30d (781) through syscall
0xde, the shell shocks from 0x44d, the impact table (0x3001a7e0) and
`fx/impacts/flesh_hit_noblood.efx`. VERIFIED (the decompilation). A
level's models and effects are read before its first frame.

vcod does the same in `prewarm_level` (`lib.rs`), once a gamestate's map has
loaded and on an in-game `vid_restart`'s fresh cgame. The list is
`fx::registry::level_effects` and the model configstrings, each model as an
entity model and as a player part, with the xmodels an effect's `Model`
elements throw. Built in the frame that first drew them, the bots' first
bodies took 124 ms and the first brass of a kind 112.

The HUD's images go up there too (`Hud::level_images`): the ones
`CG_RegisterGraphics` names, each weapon's icons and reticles, the mirrored
banner cvars', and the shader and status icon configstrings, a clock's needle
with its face. An objective icon's compass name drops the announced name's
extension, so those three load under both names.

## 4. Log lines that are no fault of vcod's

Every game: symphonia's `skipped 1024 bytes of junk at 0` is the ID3 tag at
the head of a streamed `.mp3`, a line for each stream opened.

1.1:

- `menu file not found` for nine `ui_mp/ingame*.menu`,
  `ui_mp/in_rec_restart.menu` and two `ui/options_*.menu`: 1.1's
  `ui_mp/ingame.txt` (pak0) lists menus no stock pak holds. VERIFIED
  (the pak listing).
- `unknown sound alias` `grenade_bounce_<surface>` and `land_default`:
  1.1's `iw_sound.csv` has only `grenade_bounce_default` and no
  `land_default`, and the cgame builds both names off the surface
  (`cod11-sound-system.md` 7c), so retail plays nothing there either.
  VERIFIED (the alias table).
- mp_depot's `textures/normandy/windows/glass@window` has no image in the
  stock paks; the scripts parse warning `skins/gradient` and the absent
  `.sun` files are known debug lines.
- The server: `spawn point entity is in solid` on mp_powcamp, a stock spawn
  point. vcod-server warns, retail does not check.

UO:

- `maps/mp/gametypes/tdm::Callback_PlayerKilled:815` on mp_kursk and
  mp_sicily: stock UO `tdm.gsc` reads the unset `level.teamkill_penalty`
  on a death to no player (`cod11-gsc-language.md`, "Runtime errors below
  developer 1"). Retail at `developer 0` runs on past it too.
- `mf_ptrs41.efx` and `mf_ptrs41_turret_v.efx` not found, on every map:
  the stock paks hold them only under `lofx/`.
- `world_hurt_me`, `land_default` and four `grenade_bounce_<surface>`
  aliases unknown: `world_hurt_me` is `SP_trigger_hurt`'s compiled-in
  default, which no UO alias table lists; the rest as on 1.1.
- `blend of "weap_mg42_loop" and "weap_mg42_loop": not one sound file`:
  UO's `generic_mp_sound.csv` gives that alias two variants on different
  files, and each half of a blend picks its own; retail's check
  (0x452a20) prints the same warning.
- `textures/notexture` (mp_berlin, mp_arnhem),
  `textures/decals/decal_clamp@grunge` and mp_uo_depot's
  `textures/normandy/windows/glass@window` have no stock image; absent
  `.sun` files (mp_hurtgen's, mp_depot's, mp_powcamp's, named by UO's
  remakes) and the two shader parse lines are debug.
- The server: `spawn point entity # is in solid` on mp_berlin, mp_foy,
  mp_sicily and mp_uo_depot, as on 1.1.
- `cg_shock_viewKickFadeTime` unknown to the shock parser, as on retail.
