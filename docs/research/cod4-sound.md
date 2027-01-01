# CoD4 1.7: sound aliases, loaded sounds, the event sounds

How a 1.7 client finds and plays a sound: the alias lists in the zones,
the samples they point at, the channels, and the alias names the cgame
plays for each entity event. Code: `crates/cod4/src/sound.rs` (the
aliases, `channels.def`, the `.wav` wrap), `crates/client/src/cod4_audio.rs`
(the client's alias table, the event arms); gates:
`crates/cod4/tests/sound_census.rs`, the replay gate in
`crates/client/src/play/cod4/tests/` (`spectator_capture_plays_its_sounds_and_effects`,
`kill_captures_play_their_hits`) and `cod4_audio`'s decode test.

## Sources

- `iw3mp.exe` 1.7 (image base 0x400000, `.rdata` at file offset
  0x291000), its strings and the code that references them, found by
  scanning `.text` for each string's address. Asset layouts are
  `cod4-fastfile.md` 10's.
- The zones of a 1.7 install, walked with their bulk data
  (`COD4_DIR`).
- A claim labelled INFERRED that names no 1.7 address is not yet
  confirmed on 1.7.
- The captures of `cod4-netfields.md` 8 and 10.

## 1. Where the aliases and samples live

- A client loading an MP map holds its sound aliases in
  `localized_common_mp` (2769 lists: footsteps, weapons, impacts, the
  voices) and the map's own zone (mp_crash: 149 lists, its ambient and
  emitters among them); `common_mp`, `code_post_gfx_mp` and `ui_mp`
  hold none and `localized_code_post_gfx_mp` 15. VERIFIED (the walk).
- Across `code_post_gfx_mp`, `localized_code_post_gfx_mp`,
  `localized_common_mp` and `mp_crash` there are 2930 lists, 5723 rows
  on loaded sounds and 2734 on streamed files. VERIFIED (the census).
- A loaded sound (`LoadedSound`, 0x2C) keeps its samples in the zone with
  no file header: `data_len` is `samples * block_size`. Every one of the
  749 carrying data in those zones is `format` 1 (PCM), 16-bit, mono or
  stereo. VERIFIED (the census wraps each, the decode test decodes
  each).
- A loaded sound whose name starts with `,` carries no data (format,
  rate and length 0): it names one an earlier zone loaded (the map
  zone's `,weapons/grenade/mrk_grenade_2.wav`). VERIFIED (the walk);
  that the engine resolves it by name is INFERRED.
- A streamed row names a directory and a file; the file is
  `sound/<dir>/<file>` in the iwds (`iw_07`..`iw_11`, the
  `localized_english_iw*` voices), `.wav` or `.mp3`. Every streamed row
  of those zones finds its file. VERIFIED (the census).
- mp_crash_snow's createfx names the loop `emt_christmas_heli_radio`, and no
  stock zone carries an alias of that name: the string's only copy in
  `zone/english/*.ff` is the script line. VERIFIED (the inflated zones). So
  retail has nothing to play there either. INFERRED.
- vcod wraps each loaded sound as a RIFF `.wav` and puts it on the
  search path's overlay at `sound/<name>`, where an alias row's file
  reads; the audio system's bank decodes all 749 and the mp_crash
  ambient's mp3. VERIFIED (`cod4_audio`'s decode test).

## 2. `snd_alias_t` (0x5C)

Name 0, subtitle 4, secondary 8, chain 12, sound file 16, sequence 20,
volume min and max 24, 28, pitch 32, 36, distance min and max 40, 44,
flags 48, slave percentage 52, probability 56, LFE 60, centre 64,
start delay 68, falloff curve 72, envelope 76..84, speaker map 88.
VERIFIED for the slots the walk follows (16, 72, 88, `cod4-fastfile.md`
10); the float fields' order is INFERRED and fits the values
(`step_run_asphalt`: volume 0.288..0.342, pitch 0.85..1.05, distance
50..1200; VERIFIED).

The flags, read off the stock rows:

| Bits | Meaning | Evidence |
|---|---|---|
| 0x1 | looping | every `emt_*` and `ambient_*` row has it, no footstep or shot does. VERIFIED (the rows); the meaning is INFERRED |
| 0x2, 0x4 | master, slave | INFERRED |
| 0x8, 0x10 | full dry level, no wet level | INFERRED |
| 0xc0 | file type: 0x40 loaded, 0x80 streamed | every row's bits match its `SoundFile.type`. VERIFIED (the census) |
| 0x3f00 | channel, a row of `channels.def` | the footsteps' 0xb is `body`, the shots' 0x12 `weapon`, `ambient_crash`'s 0x18 `ambient`. VERIFIED (the rows against section 3) |

The falloff: `SND_Attenuate` gives 1 inside `distMin`, 0 at or past
`distMax`, and between them the curve's value at
`(dist - distMin) / (distMax - distMin)`. INFERRED. vcod
plays every row along its zone curve so (`VfCurve::attenuate`). Of the
8457 rows across the mp_crash zones, 2994 carry the straight two-knot
curve and the rest one of six bent ones; 139 of those are mp_crash's own
rows, whose curve is a `,name` reference to `localized_common_mp`'s
(2.1). VERIFIED (the census
`sound_census::mp_crash_falloff_and_speaker_fields`). The envelope
fields (76..84, `envelopMin`, `envelopMax`, `envelopPercentage`) are read
by the loaders only, never by the mixer. INFERRED;
vcod reads them nowhere.

The speaker map (`SpeakerMap`, 0x198): `isDefault` at 0, its name at 4,
then `channelMaps[2][2]` at 8, each `MSSChannelMap` 0x64 (`speakerCount`,
six `{speaker, numLevels, levels[2]}` of 0x10), indexed by [source is
stereo][output is multichannel]. INFERRED; the
values fit: every map's stereo-source, stereo-output row is speaker 0
at (1, 0) and speaker 1 at (0, 1) or half that. VERIFIED (the census).
`SND_ApplyChannelMap` sets a 2D voice's levels from it, each speaker at
the larger of its two; a 3D voice takes the LFE and centre sends
instead, and only on a multichannel output (`SND_Apply3DSpatializationTweaks`).
INFERRED. In the mp_crash zones the maps are the default
(7699 rows), `radio` (641), `ambience` (47), `music` (36), `amb_front`
and `amb_rear` (17 each); on a stereo output every one sends a mono
source 0.5 to each front speaker and a stereo one whole, except
`amb_rear`, which halves the stereo source; its rows are the maps'
2D `_sur` ambients (`ambient_crash_sur`). 588 rows carry an LFE send and
895 a centre one. VERIFIED (the census). vcod mixes to stereo: a 2D row
plays a mono file at half on each side and a stereo one whole
(`audio::spatial::Miles::sides`, row `Cod4`), at its map's stereo level
against the default's (`cod4_audio::stereo_speaker_gain`, gate
`a_speaker_map_scales_a_2d_stereo_row`), so the `_sur` rows play at
half, and the LFE and centre sends do nothing, as on a stereo retail
output. VERIFIED (ours).

### 2.1 A curve named `,name`

- mp_crash's zone holds six falloff curves: a straight two-knot one with
  no name, and `,helicopter1`, `,weapon2`, `,weapon1`, `,weapon4` and
  `,reaction` with no knots. 139 of its rows point at the five
  (`,reaction` 71, `,weapon2` 43, `,weapon1` 12, `,helicopter1` 8,
  `,weapon4` 5). `localized_common_mp` holds the five by name with their
  knots (`weapon1` 0, 1; 0.0415, 0.6839; 0.2796, 0.4024; 0.6314, 0.1975;
  1, 0), and `code_post_gfx_mp` one named `default` (0, 1; 0.25, 0.65;
  0.5, 0.42; 0.75, 0.2; 1, 0) that no row of the four zones names.
  VERIFIED (the walk).
- 1.7 links each asset a zone loads through 0x489b00: it takes the
  asset's name through the per-type table at 0x7268d0, sets a flag when
  its first byte is `,` and skips it (0x489b2c..0x489b3d), hashes type
  and name (0x488fd0: lower case, `\` as `/`) and walks the hash chain
  at 0xe62a80 over the 0x10-byte entries at 0xf0d640 for one of the same
  type (0x489b6d) whose name matches with no regard to case (0x571a90).
  A `,` name with a match returns that entry (0x489bb0, 0x489e41); one
  with none goes to 0x4893a0, which copies the type's default asset under
  the name (0x4893fc..0x48941e) or, with no default, prints "Could not
  load default asset '%s' for asset type '%s'." (0x6d3738, 0x4893db).
  `DB_AddXAsset`'s shape at 0x489e50 hands the zone the entry's header
  (`[edi+4]`, 0x489ead), so the reference becomes the earlier zone's
  asset. VERIFIED (the instructions). The default's name for type 8
  (`sndcurve`, the table at 0x726840) is `default` (the table at
  0x726678, its string at 0x69d934). VERIFIED (the bytes).

## 3. The channels

`soundaliases/channels.def` is a rawfile in `code_post_gfx_mp`: 33 rows
of `name, priority, is3d, restricted, pausable, maxvoices` under `#`
comments, `physics` first, `shellshock` last; a row's index is the
flags' channel. VERIFIED (the zone). `iw3mp.exe` references the name
`soundaliases/channels.def` (0x6f2d1c) from 0x565ad4 and eleven other
sites. VERIFIED.

The fourth column is `restricted` (the default) or `unrestricted`; the
file's own header reads it as "whether channel subject one sound per
channel per entity rule". `auto`, `auto2d`, `menu`, `physics`, the
bullet, `element` and `vehicle` rows are unrestricted, the rest
restricted. VERIFIED (the zone). The promotion's `mp_level_up`,
`MP_hit_alert`, `mp_killstreak_jet` and `mp_challenge_complete` ride
`auto2d` (channel 7). VERIFIED (their alias flags).

The last column is set on four rows: `physics` 6, `bulletwhizby` 8,
`bulletimpact` and `vehiclelimited` 10. VERIFIED (the zone). The parser
(0x5c6800) gives the others 0x35 (0x5c6a32), and a row is an 80-byte
record at 0xcc9303c: priority +0x40, is3d +0x44, restricted +0x45,
pausable +0x46, the limit +0x48, the voices that play +0x4c
(0x5c68a8..0x5c6ac1). VERIFIED (the instructions).

vcod carries the row on each alias and voice (`ChannelRow`): its place, is3d,
restricted and the priority. A shock record's volume, which
`setChannelVolumes` and the held breath take too, is read by the row
(`cod4-client-view.md` 8): `flashbang_explode_*` rides `nonshock`, 1.0 under
`shock/flashbang.shock` where `auto` has 0.05. VERIFIED (the zones).

### 3.1 What ends a voice when another starts

That 0x5c38a0 is `SND_PlaySoundAlias_Internal` is INFERRED. What it does, in
order, each VERIFIED (the instructions):

- A 3D alias past its `distMax` starts nothing and ends nothing
  (0x5c38d5..0x5c392b); its secondary is still tried (0x5c3aaf).
- A looping voice on the same entity whose two alias names match is refreshed,
  and nothing else happens to it (0x5c3660).
- When the alias's row is restricted, every voice with its entity number and
  its row ends, in all three pools (0x5c39b0, 0x5c3050). Nothing else is
  compared: not the alias, not the place, and a master or a looping voice ends
  like any other. So a landing (`body2d`) leaves a reload (`reload2d`) alone,
  and a second blast on the world entity (0x3fe, `effects1`) ends the first
  one's wherever it was.
- A `null.wav` then returns, without its secondary (0x5c39cc..0x5c39d3,
  0x5c3850). It has ended its row's voices by then: `weap_putaway_npc`
  (`reload`) cuts another player's reload.
- The voice starts (0x5c3a5e..0x5c3aa9), and the secondary after it through the
  same function (0x5c3bdb). `weap_raise_npc` and its `weap_raise_layer_npc` both
  ride `reload`, so the layer ends the primary at once. It is the only stock
  pair on one restricted row beside the ambients, which have streams of their
  own. VERIFIED (the zones of mp_crash).

The start itself:

- A row at its limit refuses the newcomer: 0x5c1a10 counts the row's voices
  and the streams still to open, and no voice gives way (0x5c2df2, 0x5c2e62,
  0x5c2edf). VERIFIED (the instructions).
- The pools hold 8 2D voices, 32 3D ones and 8 streams, 13 less the 5 kept for
  music and ambients (0x5735d1..0x5735e5, 0x5c2ef9). VERIFIED (the
  instructions).
- A full pool runs 0x5c2b90 over its voices. One that is no loop and past its
  end goes at once. A voice with a subtitle does not go for an alias without
  one, nor one of a higher row priority than the newcomer's. Of the rest the
  newcomer's entity comes first, then the lowest priority, then the farthest
  voice, for a 2D newcomer the quietest. With equal priorities it has to be
  farther or quieter than the newcomer, else the newcomer does not start.
  VERIFIED (the instructions).
- One stream more is refused: an alias whose own voice would be the one to go,
  when that one is no farther off (0x5c2f60..0x5c303a). VERIFIED (the
  instructions). vcod does not: it takes a second one of an alias on one
  entity, on an unrestricted row, in a full pool.
- No stock MP alias of mp_crash's zones has a subtitle. VERIFIED (the zones).
  vcod does not read that rule.

Recorded on the 1.7 client, each burst in one server frame, twice: of 16
impacts 10 play, the first ten; of 12 2D sounds on one player 8 play, the
later ones on `menu` in place of the quietest on `auto2d`; of 40
3D sounds 32 play, the last eight in place of the two on `physics` and then
of the farthest six on `auto` and `auto2`. VERIFIED (the recording). vcod
plays the same sounds of each burst.

vcod: `VoiceTable::ended_by`, `add` and `farthest`, `AudioProfile`'s
`silent_row_ends` and `cod4_pools`, `AudioSystem::play_pair`; gates
`a_sound_ends_its_own_row_on_its_entity_alone` and
`a_full_row_refuses_and_a_full_pool_gives_up_the_farthest`. A loop past its
`distMax` has no voice in retail; vcod keeps its silent one and leaves it, the
music and the ambients out of every count.

### 3.2 `musicPlay`'s second word

- 1.7's server sends `o <alias> 1` (`%c %s 1`, 0x821bf44; `cod4_lnxded`
  0x80bbe0c..0x80bbe49). VERIFIED (the instructions). vcod's server does too
  (`music_play`).
- The client's arm (0x44c140) hands `atoi` of that word, not 0, to the music's
  start (0x5c47e0, 0x5c44d0), which stores it at +0x86 of the voice
  (0x5c2b24). 0 when the word is missing. VERIFIED (the instructions).
- A voice with that byte has its playback rate multiplied by 0xcc8e260
  (0x57479a, 0x5c35e8), and by the change whenever that moves
  (0x5c57f7..0x5c5874). The factor is `timescale` times `com_timescale`, or
  `fixedtime` when that is set, 1 for 0 or less (0x5c5793..0x5c57d6).
  VERIFIED (the instructions). So without the 1 a track keeps its speed while
  the game runs at another `timescale`; at 1 there is no difference.
- vcod's client does not read the word: none of its sounds follow
  `timescale`.

## 4. The event sounds

`CG_RegisterSounds` sits at 0x43e140 in `iw3mp.exe`: the references to
`land_damage` (0x43e147), `grenade_explode` (0x43e14e), `bullet_small`
(0x43e171), `step_run` (0x43e207), `step_run_plr` (0x43e216), `land`
(0x43e264), `land_plr` (0x43e273) and `gear_rattle_run` (0x43e2fc) run
in that order inside one function. VERIFIED. A per-surface name is
`<prefix>_<surface>` (`%s_%s` at 0x6c2518, `%s_default` at 0x6c4d30
referenced from 0x43df04). VERIFIED (the strings and the reference);
that the registration loops over the 29 surfaces is INFERRED.

The surface names are `infoParms`' (0x71fbbc, 20-byte rows of name,
then the surface bits): `bark` carries 0x100000, `asphalt` 0x1600000
(22), `paintedmetal` 0x1c00000 (28), so surface `n` is `n << 20`.
VERIFIED. The 29 in order are `default`, `bark` .. `wood`, `asphalt`,
`ceramic`, `plastic`, `rubber`, `cushion`, `fruit`, `paintedmetal`, the
order of `EV_LANDING_*` (`cod4-netfields.md` 9). VERIFIED.

What each event plays follows. The arms are `CG_EntityEvent`'s, INFERRED. That every name below is a stock alias is VERIFIED (the
replay gate resolves each it meets).

- `EV_FOOTSTEP_RUN` and `EV_JUMP`: `step_run_<surface>` on the entity,
  the surface the event's parm, and `gear_rattle_run`; `_SPRINT`,
  `_WALK` and `_PRONE` likewise (`gear_rattle_walk` for the last two).
  The capture's parms are 17 (rock) and 22 (asphalt) and play
  `step_run_rock` and `step_run_asphalt`. VERIFIED (the replay gate).
- `EV_LANDING_<surface>`: `land_<surface>`; the pain ones add
  `land_damage`.
- Dead Silence: `CG_EntityEvent` reads the entity's `clientNum` (0 when
  outside 0..63, 0x435dc7..0x435dce) and adds 29 to the surface index
  when that client's `clientinfo.perks` carries bit 8 (0x435de9..0x435dfc);
  `CG_RegisterSounds` fills those slots from `qstep_sprint`,
  `qstep_run`, `qstep_walk`, `qstep_prone` (and `_plr`), `qland` and
  `qland_plr` (0x43e370..0x43e3fc), and the gear from
  `qgear_rattle_<kind>` (0x43e425..0x43e4dc), which the gear arm (0x435980)
  picks by the same flag. `land_damage` has no quiet one. VERIFIED (the
  code). vcod reads the snapshot's client states (`Fired::perks`); live
  on vcod-server our own steps with `offline_class2_mp` play
  `qstep_run_plr_rock` and `qgear_rattle_plr_run` and the enemy's own
  plain ones. VERIFIED (the gate
  `cod4_live_dead_silence_steps_quiet_and_bomb_squad_shows_the_trigger`).
- The player's own view (the playerstate's ring, vcod's rule; retail
  tests `otherFlags` and the client number) plays the `_plr` names:
  `step_run_plr_<surface>`, `land_plr_<surface>`,
  `gear_rattle_plr_run`, a weapon's `*SoundPlayer`.
- `EV_FIRE_WEAPON` / `_LASTSHOT` / `_MG42`: the weapon's `fireSound`
  (`fireSoundPlayer` for the player, `lastShotSound*` on the last
  shot): `weap_m16_fire_npc` for the walker's shots. VERIFIED (the
  replay gate).
- The reload, raise, putaway, pullback, rechamber, melee, empty and
  detonate events: the weapon's matching slot; pickups the picked
  weapon's (`eventParm`).
- `EV_MELEE_HIT` (a swing's contact with a body, on its event entity):
  `melee_knife_hit_body` on the struck entity (`otherEntityNum`) when
  the parm carries the knife bit, else the weapon's `meleeHitSound`,
  else `melee_hit`; `EV_MELEE_MISS` (the world) `melee_knife_hit_other`,
  `meleeMissSound` or `melee_hit_other` at the point. The four names
  are `CG_RegisterSounds`' strings at 0x6cba98, 0x6cbaa4, 0x6cbab4 and
  0x6cbacc in `iw3mp.exe`, and the zones' aliases. VERIFIED (the strings,
  `cod4_audio::tests::a_knife_contact_plays_its_hit_sound_on_the_body`);
  the arms are INFERRED. Of `common_mp`'s weapons with an
  `meleeDamage`, 101 carry the knife model (the M16 among them) and 10
  do not. VERIFIED (`weapon_dump`). vcod-server sends the bit as the
  parm: a live knife swing at a `cod4_probe` target sent `EV_MELEE_HIT`
  parm 1, `otherEntityNum` 0 (cod4-combat.md 10.6's recipe). VERIFIED
  live. Before this vcod played only the swipe.
- `EV_BULLET_HIT`: by the weapon's `impactType` (`WeaponDef` +312, 1
  small, 2 large, 3 AP, 4 shotgun, 5 grenade bounce, 6 grenade explode,
  7 rocket explode, 8 dud): `bullet_small_<surface>`,
  `bullet_large_...`, `bullet_ap_...`, `bulletspray_small_...`, the
  `_exit` ones under impact flag 4 (`un1`). The offset is INFERRED
  and fits every MP weapon: pistols and SMGs 1, rifles 2, the
  Barrett 3, the frag 6. VERIFIED (`fx_census`).
- `EV_BULLET_HIT_CLIENT_SMALL` / `_LARGE`: `bullet_small_<surface>` /
  `bullet_large_<surface>` at the hit: `bullet_large_flesh` in the kill
  captures. VERIFIED (the replay gate).
- `EV_GRENADE_BOUNCE`: the weapon's `bounceSound[surface]`
  (`grenade_bounce_asphalt`, `_concrete`); `EV_GRENADE_EXPLODE` and the
  rocket and custom explodes the impact type's sound
  (`grenade_explode_concrete`) and `projExplosionSound`. VERIFIED (the
  replay gate's names).
- `EV_SOUND_ALIAS` and `_AS_MASTER` (a script `playSound`,
  `playSoundAsMaster`) play configstring 1342 + the parm on the entity,
  the second through `SND_PlaySoundAliasAsMaster`, whose voice is a
  master whatever its row's flags say (`treatAsMaster`), so it ducks the
  slaves while it lasts; an entity's `loopSound` plays 1342 + it at its
  drawn origin every frame (`CG_AddEntityLoopSound`), a brush model's
  (`solid` 0xffffff) at that plus the middle of its `GfxBrushModel`'s
  bounds, unturned; and the map's createfx sounds play on sound entities
  1024 on (cod4-effects.md 11). INFERRED. Every voice on an entity keeps the
  offset its start had from it, in the entity's axes, and follows it
  (`SND_SetChannelStartInfo`, `SND_GetCurrent3DPosition`). INFERRED. 1.7's server has `playsoundasmaster` (both binaries'
  strings) and the stock `_utility::play_sound_in_space` and
  `_hardpoints::playSoundinSpace` call it with their `master` argument.
  VERIFIED (the strings, `common_mp`'s rawfiles).
- `EV_STOPSOUNDS` stops every voice on its entity (`CG_StopSoundsOnEnt`,
  `SND_StopSoundsOnEnt`), loops included; a loop the entity still names
  starts again on the next frame's refresh. INFERRED. Nothing
  in 1.7 MP sends it: the name `EV_STOPSOUNDS` is in `iw3mp.exe`'s
  event names (0x6bfd78) but neither `iw3mp.exe` nor `cod4_lnxded`
  holds a `stopsounds` method name, and the server's method table
  (`cod4_names.rs`) lists none. VERIFIED (the strings). vcod plays all
  three arms so (`AudioSystem::play_as_master`, `stop_entity`, the
  loop's `Source::Tag` under CoD4's table, `cod4_audio::loop_origin`
  with the clip map's submodel bounds for the brush model's; gates
  `audio::tests::cod4_stops_an_entity_plays_a_master_and_offsets_a_loop`,
  `cod4_audio::tests::a_brush_models_loop_plays_at_its_middle`). VERIFIED
  (ours). The clip bounds stand in for the render bounds; no stock map
  script plays a loop on a brush model (`common_mp`'s and the maps'
  rawfiles). VERIFIED.
- `CG_FireWeapon` starts the fire sound at the shooter's `tag_flash`:
  the view weapon's for the player's view, else the drawn body's (or the
  gun's), its trajectory's point without one. INFERRED. vcod:
  the drawn tags `play::cod4_players` and the guns keep, our view
  weapon's for our own ring (`cod4_audio::place`), held at that offset.
  VERIFIED (ours, `events_place_their_voices_as_the_cgame_does`).
- `EV_PREP_OFFHAND` (32, 0x4367b9) and `EV_USE_OFFHAND` (33, 0x4367fa)
  sound for the thrower's own view alone (`otherFlags` 6 and the client's
  number): the `pullbackSound` (+360) of the weapon in the parm on the
  entity, and through 0x45a9d0 its `fireSound` (+368) at the view weapon's
  `tag_flash`, else at the entity. Neither reads the `*Player` twin. VERIFIED
  (the instructions). `play-1.7-throwback-shooter.txt` carries both with the
  rifle as the weapon and the frag in the parm. VERIFIED (the capture).
- The playerstate's own ring plays on the drawn client's entity. vcod
  played it on entity 0, so a client in any other slot heard its own
  steps and shots follow player 0; `cod4_audio::place` moves them to the
  playerstate's `clientNum`. VERIFIED (ours, the same gate). vcod hands the loops to the audio system's loop
  voices (`cod4_audio::loop_sounds`); the gate
  `cod4_audio::tests::loop_sounds_and_sound_aliases_read_their_configstrings`
  holds the reads. mp_crash's captures send no sound alias configstring
  and its createfx file places no sound, so nothing stock plays them.
  VERIFIED (cod4-handshake.md 5, cod4-effects.md 11).
- A client-side bullet's impact sound and `whizby`: cod4-effects.md 12.
- The footstep's surface is the ground trace's `surfaceFlags` bits
  20-24, 0 (silent) under 0x2000 (`PM_GroundSurfaceType`;
  INFERRED). Every footstep of the walk, spectator and kill-target
  captures but one names the surface a trace down from the event's
  origin meets in vcod's clip map (17 `rock`, 22 `asphalt`); the one
  reads caulk at a curb's edge. VERIFIED (the gate
  `play::cod4::tests::capture_bullets::footstep_surfaces_match_the_clip_map`). On a
  64-unit grid over mp_crash every floor's surface type is its clip
  material's: `me_floor_concrete` and `me_stonefloor01` 5, `ch_tile_floor03`
  16, `me_woodplanks01` 21, and the trash-strewn interiors'
  `me_trash01` 6 (`dirt`), which plays `step_run_dirt`, while `caulk`
  floors are 0 and silent. VERIFIED (a scratch survey over the clip
  map's 0x48-byte material rows).
- Configstring 821 (`n\ambient_crash\t\0`) names the map's ambient
  (`cod4-handshake.md` 5); `ambient_crash` is a looping streamed row on
  the `ambient` channel with a rear-speaker secondary,
  `ambient_crash_sur`. VERIFIED (the zone).

- `CG_StartAmbient` (iw3mp.exe 0x43f200) takes `n` and the ms left to `t`.
  With an alias it hands both to the ambient player (0x5c4850); with none
  (`ambientStop`) each of the four ambient streams, two tracks and their
  secondaries, falls to 0 over the fade, or stops for 0 (0x5c4770), where
  CoD2's stops nothing (cod2-sound.md 7.3). VERIFIED (the instructions).
- 0x5c4850 holds the new alias and its secondary against the current pair of
  streams (its first at 0xcc92ec0, 1 or 3), each on its own by CoD2's rules
  (cod2-sound.md 7.3): the same alias plays on, a row of the same file, loop
  flag, pitch and channel ramps its volume, anything else, no secondary
  included, fades the old stream out. A new primary starts on the other pair,
  which becomes the current one (0x5c4a72); its new secondary goes with it, or
  stays on its own stream where the primary played on (0x5c4a1e..0x5c4a5e).
  VERIFIED (the instructions). vcod: `AudioSystem::crossfade_ambient`, CoD2's
  too.

- The held breath is CoD2's (cod2-hud.md 16.2), rule for rule: 0x455700, which
  the view weapon runs each frame, drawn or not (0x456ed8). It reads `weapFlags`
  4 off the predicted playerstate (0x794484), so a followed player, a killcam's
  and a demo's sound off their snapshots, and it raises no event. The sounds are
  `weap_sniper_heartbeat`, `_breathin`, `_breathout` and `_breathgasp`, looked up
  at 0x43e64b..0x43e6c0 into 0x84db84..0x84db90; mp_crash's rows are loaded, on
  the `shellshock` channel, the heartbeat alone looping. The lengths are the
  mirrored dvars `player_breath_hold_time` (0x455809), `player_breath_snd_lerp`
  (0x45572d) and `player_breath_snd_delay` (0x455798). `perk_extraBreath` is not
  read: under Iron Lungs a breath let go past 4.5 s ends with the gasp. The mix
  (0x455620) is `hold_breath.shock`'s (0x43ef7b) at priority 1. `CG_Respawn`
  (0x445fa0) starts it over (0x44613f..0x446168): a new spawn count, another
  `clientNum` or a map restart. VERIFIED (the instructions, the rows by the
  gate `cod4_live_a_held_breath_sounds_and_dulls_the_rest`). vcod:
  `play::cod2_shock::HoldBreath`, both games'.
- The master volume is vcod's `mss_volume`: a CoD4 shell registers no
  `snd_volume`, and the frame once picked the cvar by the search path,
  which reads as CoD2's for `.iwd` files, so the master read 0 and every
  voice was silent. The gate
  `cod4_audio::tests::kill_capture_sounds_reach_the_mixer_audible`
  follows the kill capture's ambient and shots to the mixer with a gain
  and non-silent decoded frames. VERIFIED (the gate).

- The player's view plays a weapon arm's `*Player` field alone: an
  empty one plays nothing, with no fall back to the field for others
  (EV_RELOAD, 0x43625b: `reloadSoundPlayer` +0x1b4 or `reloadSound`
  +0x1b0 by the player-view flag; EV_NOAMMO, 0x43633b). VERIFIED (the
  code); the other plain arms are shaped alike, INFERRED. The fire arms
  differ: `fireSoundPlayer` when set, else `fireSound`, and the last
  shot's `lastShotSoundPlayer`, else `lastShotSound`. INFERRED (`CG_FireWeapon`). A stock gun's `reloadSoundPlayer` is empty and its
  `reloadSound` the whole NPC reload (`m16_mp`: `weap_m16_reload_npc`).
  VERIFIED (the zone). vcod fell back to it and played the NPC reload
  whole at the reload's start: the reload sounded early.
- The player's reload sounds through `notetrackSoundMap` (`WeaponDef`
  +232, 16 key script strings, and +264, 16 values):
  The notetrack step (0x454ae0) takes the view model's notetracks
  the frame's anim update crossed, skips `end`, plays the night vision's
  sounds on `NVG_on_powerup` and `NVG_off_powerdown`, and
  The notetrack sound step (0x454a70) plays each value whose key is
  the note's lower case as a client sound. VERIFIED (the code). `m16_mp`
  maps `weap_m16_lift_plr`, `_clipout_plr`, `_clipin_plr`,
  `_chamber_close_plr` and `melee_knife_stab` each to itself, and
  `viewmodel_m16_reload` (60 frames at 30) carries `weap_m16_clipout_plr`
  at 0.2 and `weap_m16_clipin_plr` at 0.633, so at its 2 s `reloadTime`
  the clip comes out 0.4 s in and goes in at 1.25 s. VERIFIED (the
  zone). vcod: `cod4_viewmodel::Cod4ViewFrame::sounds` over the main
  clip (the sight layers carry no notes), gate
  `an_m16_reload_sounds_its_clip_out_and_in_off_its_notetracks`.
- `playLocalSound` sends `s <index>`, and `stopLocalSound` `k <index>`:
  `CG_LocalSound` (0x44bc70, the `s` of `CG_DeployServerCommand`'s table
  at 0x44c530) wants exactly two arguments and an index in 1..256, and
  plays configstring 1342 + index on the drawn playerstate's client at
  its origin (0x44bcc1..0x44bcde); `k` (0x44bd10) stops it. VERIFIED (the
  code). Retail's prematch sends `d 1343 mp_spawn_usa` and `s 1`,
  `US_1mc_team_deathmtch` as `s 2` and `US_1mc_boost` as `s 3`: the
  spawn music and the leader dialog. VERIFIED (`play-1.7-prematch.txt`).
  vcod dropped them, so the announcer never spoke; it plays them as
  local voices (`Cod4Hud::take_local_sounds`), gate
  `prematch_leader_dialog_plays_as_local_sounds`.

- The master volume: `SND_Init` registers `snd_volume` (string
  0x6fa0f4, "Game sound master volume") through `Dvar_RegisterFloat`
  (0x56c350, called at 0x5c6c3e) at 0.8 (the float at 0x6cdd4c), range
  0 to 1, flags 1 (archived), and stores its dvar at 0xcc8e244. The
  master gain at 0xcc92274 is its value times the double 0.75 at
  0x70b0c8 (0x5c6ff0..0x5c7001 at start-up), and on each change times
  the master fade at 0xcc92278 as well (0x5c4fa4..0x5c4fbc). VERIFIED
  (the disassembly and the bytes; the gate
  `sound_census::master_volume_is_snd_volume_times_three_quarters` reads
  them off the install's `iw3mp.exe`). So 1.7's scale is CoD2's 0.75 and
  its default master 0.8, which vcod's shell gives `mss_volume`: a voice
  plays at `0.8 * 0.75` of its row's volume by default, as on retail.
  vcod names the scale `audio::COD4_VOLUME_SCALE` (gate
  `audio::tests::a_cod4_table_plays_at_the_1_7_master_scale`); the
  master fade (`soundFade`) is CoD2's. VERIFIED (the tests, ours).
- Looping voices live only while refreshed: `SND_UpdateLoopingSounds`
  stops every 3D, 2D and stream channel whose alias is looping (flag 1)
  and whose `looptime` the frame did not renew, and only
  `SND_ContinueLoopingSound` (an entity's `loopSound`, the ambient)
  renews it; a looping channel a one-shot path started plays one frame.
  INFERRED.
  A refresh (0x5c3550) sets the volume to `volMin` (+0x18,
  0x5c358c..0x5c35b2) and the pitch to `pitchMin` (+0x20,
  0x5c35c2..0x5c35da) of the row picked this frame, so a loop keeps what
  its start drew for one frame only; CoD2 leaves the pitch
  (cod2-sound.md 5.4). Then it plays the looping secondary through
  0x5c38a0 (0x5c395b..0x5c399f). A primary past its `distMax` is not
  refreshed, so it ends, and its secondary is still played (0x5c392b,
  0x5c3aaf). VERIFIED (the instructions). vcod:
  `AudioSystem::play_loop` and `refresh`; gates
  `audio::tests::loop_sounds_start_stop_with_entities` and
  `audio::tests::a_loops_secondary_ends_with_it`.
  Recorded on the 1.7 client, a loop of 0.1 to 1 in volume and 0.5 to 1 in
  pitch: it opens at up to -27 dB and 0.81 of its pitch, then holds -41.5 to
  -42 dB and 0.50. Moved past its 700 it stops, and its secondary, of 8000,
  plays on at -24.9 dB. VERIFIED (the recording). vcod plays the same levels
  and pitch.
  The stock rows this touches, all looping: `cobra_helicopter_dying_loop`
  (450..4500) names `cobra_helicopter_dying_layer` (500..8000) as its
  secondary, and the jets' run a chain, `veh_mig29_dist_loop`
  (8500..20000) to `veh_mig29_mid_loop` (4000..9000) to
  `veh_mig29_mid_loop2` (3500..8000) to `veh_mig29_close_loop`
  (2500..4500) to `veh_mig29_close_loop2` (2500..4500). VERIFIED (the
  zones' alias rows, `cod4_audio::table`). Retail walks the chain:
  `SND_PlaySoundAlias_Internal` follows the secondary's own secondaries
  up to 10 links (`cmp [esp+0x10],0xa` at iw3mp.exe 0x5c3b66), refuses
  one that leads back to the alias it started from with "Error: Infinite
  recursion in secondary aliases sequenced together." (0x6f9678, pushed
  at 0x5c3bf5), and else plays the secondary through itself (0x5c3bdb),
  which starts its own in turn. VERIFIED (the instructions). vcod: under
  CoD4's table (`AudioSystem::set_cod4_aliases`) `play_pair` starts every
  link of the chain from the same place, stops at an alias already
  started or past 10, and the loop keeps every link's voice and stops
  them with it; CoD2's rule (one secondary, refused when it names its
  own) stays for CoD2. So the jets' run plays all five loops, each to
  its own `distMax`, where vcod played `dist_loop` alone (`mid_loop` has
  its own and was refused). Gate:
  `audio::tests::a_cod4_loop_starts_its_whole_secondary_chain`. VERIFIED
  (ours). How the strike sounds is pending a hand check.
- Trap: a secondary voice has to stop with its loop. Left alone it rings on
  after its entity has gone (`cobra_helicopter_dying_layer` after the crash,
  `veh_mig29_close_loop2` after each strike).

- A looping voice tied to an entity stops once the entity is freed,
  leaves the snapshot or drops its `loopSound`, its secondaries
  with it, on that frame's reap. `hide` alone stops none: the server still
  sends the entity (cod4-gsc.md 9.5), and its loop follows it. VERIFIED live (the gate
  `cod4_audio::tests::cod4_live_entity_loops_stop_when_their_entity_goes`:
  vcod-server running `crates/cod4/tests/fixtures/gsc/loop_stop`, our
  client through `Cod4Client::pump`).

### 4.1 A voice on a turning entity

- `SND_SetChannelStartInfo` (iw3mp.exe 0x5c29b0) takes a voice's offset
  only for an entity voice (`sndEnt` not 0xffff, 0x5c29ca) on a 3D
  channel (`channels.def`'s `is3d` byte, 0x5c29e7): the start point less
  the entity's origin, dotted with each of its three axes, into the
  channel's offset (chaninfo at 0xcc94440, 0x8c a channel, offset at
  +0x78..+0x80); else the offset is 0. `SND_GetCurrent3DPosition`
  (0x5c28d0, six callers) puts the voice at the origin plus the offset
  along the axes each time it is placed. Both read the entity through
  0x43dd30 (`CG_GetSoundEntityOrientation`): below entity 1024 the
  centity's origin at +0x1c and `AnglesToAxis` (0x5635c0) of its angles
  at +0x28 (centity array 0x84f2d8, 0x1dc each); from 1024 (the
  createfx sounds) a point off the table at 0x739160 and the axes of the
  vector at 0xd8b2ed0. VERIFIED (the instructions). That +0x1c and +0x28
  are `pose.origin` and `pose.angles`, the drawn ones, is INFERRED
  (`CG_CopyEntityOrientation`).
- Our own centity stands at the predicted playerstate each frame
  (cod4-client-view.md 16.4), so a 3D sound of ours goes with us. vcod:
  `Cod4Client::entity_positions`. Gate:
  `cod4_audio::tests::cod4_live_voice_turns_with_its_entity`.

### 4.2 The output's speakers

- `snd_outputConfiguration` (0x6f4ac0, "Sound output configuration") is
  an enum dvar (`Dvar_RegisterEnum`, 0x56c600, called at 0x5738c4, its
  dvar stored at 0xcc120e0), default index 0, flags 0x21, over the names
  at 0x71fb7c: `Windows default`, `Mono`, `Stereo`, `4 speakers`,
  `5.1 speakers`. There is no 7.1 entry. VERIFIED (the instructions and
  the bytes). Options' Speaker Config row sets it (cod4-front-end.md 9);
  that it is that row's dvar is INFERRED.
- The driver open (0x573500..0x57354d) takes the Miles channel spec off
  the table at 0x71fb68 by that index: 0x10, 0x1, 0x20, 0x50, 0x60, and
  0x5733b0 hands it to `AIL_open_digital_driver` (import 0x69146c,
  0x5733c8) with the rate (`snd_khz` 11, 22 or 44 as 11025, 22050 or
  44100, 22050 for any other value, 0x5734d0..0x573506) and 16 bits.
  VERIFIED (the instructions and the bytes). In Miles' header 0x10 is
  `MSS_MC_USE_SYSTEM_CONFIG`, 0x20 headphones, 0x50 four discrete
  speakers and 0x60 5.1 discrete. INFERRED (no such names in the exe).
- At start-up (0x5733e2) 1.7 asks Miles for its speaker layout
  (`AIL_speaker_configuration`, import 0x691450) and sets the
  multichannel flag at 0xcc147b4 when it reports more than two channels
  or none (0x5733eb..0x5733fb). VERIFIED (the instructions). When the
  spec asked for was 0x10 and the layout Miles reports is 2, it shuts
  Miles down (`AIL_shutdown`, 0x57340e), starts it again (0x573413) and
  reopens the driver with spec 0x20 (0x573429..0x573439). VERIFIED (the
  instructions). So a stereo Windows layout under `Windows default`
  plays as `Stereo` does. In 1.7's `mss32.dll` (md5
  `548f39629f991713624527757afc5284`) spec 0x20 puts its two speakers at
  (-1, 0, 0) and (1, 0, 0), straight to the sides (0x2111332a, handed to
  `AIL_set_speaker_configuration` from 0x211134f6), where a plain
  two-speaker layout has them 45 degrees ahead with a third, silent
  receiver behind (0x211302f1, 0x21128290). VERIFIED (the instructions).
- The speaker numbers: the speaker map parser (0x568690) looks each
  keyword up in the table at 0x720154 (`MONOSOURCE`, `LEFTSOURCE`,
  `RIGHTSOURCE`, `LEFTSPEAKER`, `RIGHTSPEAKER`, `CENTERSPEAKER`,
  `LFESPEAKER`, `LEFTSURROUNDSPEAKER`, `RIGHTSURROUNDSPEAKER`) and turns
  the index into a number through the words at 0x7201ec (0, 0, 1, then
  0..5, 0x56877b..0x568783). So speaker 0 is front left, 1 front right,
  2 centre, 3 LFE, 4 left surround, 5 right surround. VERIFIED (the
  instructions and the bytes). Six is the most an `MSSChannelMap` holds
  (section 2).
- Every multichannel row (`[source][1]`) of the mp_crash zones lists
  the six speakers in that order. A mono source sends 0.5 to each front
  in the default map, 0.45 to each front and 0.1 to the centre in
  `radio`, and 0.3 front, 0.1 centre, 0.1 LFE and 0.15 surround in
  `ambience`, `music`, `amb_front` and `amb_rear`. A stereo source goes
  whole to the fronts (default, `amb_front`), 0.7 front and 0.3 surround
  (`ambience`, `music`), half front and half centre (`radio`), or whole
  to the surrounds with the fronts silent (`amb_rear`, the `_sur`
  ambients). VERIFIED (the census,
  `sound_census::mp_crash_falloff_and_speaker_fields`).
- `SND_ApplyChannelMap` (0x573d40) picks the speaker map's row
  `[source is stereo][flag]` (0x573d43..0x573d66: `(stereo * 2 + flag)
  * 0x64 + 8`), zeroes 18 levels (0x573d6e..0x573d77), sets each of its
  `speakerCount` speakers by position to the larger of its two levels,
  never reading an entry's `speaker` word, and hands `speakerCount` of
  them to `AIL_set_sample_channel_levels` (import 0x69149c, called
  0x573de3). VERIFIED (the instructions). How Miles splits a stereo
  source's two channels over those levels is inside `mss32.dll`.
  INFERRED.
- `SND_Apply3DSpatializationTweaks` (0x573df0) does nothing on a stereo
  output (0x573dff). On a multichannel one it reads the voice's levels
  (`AIL_sample_channel_levels`, 0x573e07), sets every one to 1, scales
  them by `1 - centre` when the row's centre send (+0x40) is not 0, then
  puts the centre send in level 2 and the LFE send (+0x3c) in level 3
  (0x573e60..0x573e75). VERIFIED (the instructions). So on a stereo
  output a 3D voice is Miles' own stereo pan of its position and a 2D one
  its map's stereo-output row, which is what vcod plays (section 2).
- The stereo pan of a 3D voice. The exe hands Miles the position as (right,
  up, forward) (0x573b36..0x573b50), a rolloff factor of 0 (0x573587), so
  the volume alone carries the distance, and a falloff power of 3
  (0x573599..0x5735ad, the float at 0x6c6310). A mono file's volume is
  halved first (0x574d50, 0x574d7f, a stream's 0x574e20..0x574e7a, the
  double at 0x70ace8), a stereo one's not. The panner (0x21128620) weighs
  each speaker by the angle away from its opposite, `w = pi - acos(dir .
  speaker)`, and gives it `sqrt(w^3 / sum of w)` over the root of 3, held
  to 1 (0x211288d1..0x21128912). VERIFIED (the instructions). Over the
  headphone mode's two speakers that is `min(1, pi / sqrt(3) * q^1.5)`, `q`
  going from 0 on the far axis over 0.5 ahead to 1 on the near one: a mono
  sound ahead at volume 1 plays at -9.9 dB on each side, one 45 degrees to
  the right at -18.9 and -6.0, and nothing changes behind.
- The mixer holds each side at 1 (0x2112d07d..0x2112d0df). VERIFIED (the
  instructions).
- A recording of a ring of eight directions, four distances, three guns'
  shots, a 2D sound and the stereo ambient fits all this within 0.4 dB.
  VERIFIED (the recording). How a stereo file on a 3D channel is panned was
  not recorded: vcod gives its two channels the two sides' gains. INFERRED.
- A voice within 0.0001 of the listener plays at `sqrt(1/2)` on each side
  (0x2112867c..0x2112869d), 0.9 dB over one ahead. VERIFIED (the
  instructions). vcod does not: it pins the followed player's own voices to
  the listener, which retail plays from his origin below the eye.
- vcod: `audio::spatial::Miles::sides`, row `Cod4`; gate
  `each_game_plays_a_voice_at_its_miles_gains`.
- How Miles pans a 3D voice over five or seven speakers is inside
  `mss32.dll`, not `iw3mp.exe`. INFERRED (no such code in the exe).

### 4.3 Night vision

- `CG_EntityEvent`'s switch takes the event less one through the table
  at 0x43740c (0x435f4c..0x435f58): `EV_NIGHTVISION_WEAR` (0x40) runs
  0x436963, `EV_NIGHTVISION_REMOVE` (0x41) 0x4369b9. VERIFIED (the
  instructions and the table's words).
- The player's own view (the flag at `[esp+0x14]`, set at
  0x435d42..0x435d50 when the entity is the drawn playerstate's client)
  plays the item sound when the drawn playerstate's `eFlags` has 0x300
  (on a gun) or the weapon's `nightVisionWearAnim` (+0xb8) is an empty
  string (0x43696a..0x436983), then the weapon's
  `nightVisionWearSoundPlayer` (+0x1dc) on the entity (0x43698f). Another
  entity plays the weapon's `nightVisionWearSound` (+0x1d8, 0x4369a4)
  alone. The remove arm is the same over `nightVisionRemoveAnim`
  (+0xbc), `nightVisionRemoveSoundPlayer` (+0x1e4) and
  `nightVisionRemoveSound` (+0x1e0). VERIFIED (the instructions).
- The item sounds are `item_nightvision_on` (the handle at 0x84db78) and
  `item_nightvision_off` (0x84db7c), registered from the strings at
  0x6cbae4 and 0x6cbaf8 (0x43e601..0x43e633). VERIFIED (the strings and
  the stores). 0x43f2e0 plays them on the drawn playerstate's client at
  its origin, 0x43f360 a weapon field on the event's entity, and both
  play nothing for an empty alias (0x43f2f2..0x43f2f9,
  0x43f361..0x43f36c). VERIFIED (the instructions); that the two places
  are the playerstate's `clientNum` and `origin` and the entity's drawn
  origin is INFERRED.
- A weapon that names the anims leaves the item sound to the view clip's
  `NVG_on_powerup` and `NVG_off_powerdown` notetracks (the notetrack
  step above, 0x454b3a..0x454b76). 1.7 MP never plays those clips: the server enters
  neither wear nor remove state (cod4-combat.md 10.2.3.1). INFERRED.
- Every weapon in `common_mp.ff` leaves both anims and the four sound
  fields empty, and `localized_common_mp.ff` holds both item aliases.
  VERIFIED (the zones). So a stock press sounds `item_nightvision_on` or
  `_off` on our own view and nothing on another player.
- The playerstate the gun bit is read from is the snapshot's: `[esp+0x2c]`
  is `cg.snap` (0x74e35c) plus 0xc (0x435d19..0x435d38), and `eFlags`
  sits at +0xb0 of it. VERIFIED (the instructions). That +0xc is the
  snapshot's `ps` is INFERRED (the same pointer's +0xdc compared with the
  entity's number at 0x435d45 as its `clientNum`).

## 5. What vcod does not do yet

- A multichannel output. vcod mixes through kira 0.12, whose mixer is
  stereo: `kira::Frame` is left and right, and `Renderer::process` writes
  them to the first two device channels and silence to the rest. kira's
  cpal backend opens the device's `default_output_config`. VERIFIED
  (kira 0.12.6's source). So a 5.1 or 7.1 device gets vcod's stereo
  mix on its front pair, as a stereo retail output does (4.2). Retail's
  multichannel arms are the map's `[source][1]` rows for a 2D voice,
  the centre and LFE sends of 4.2 for a 3D one, and a pan of a 3D voice
  over the speakers, which 1.7 leaves to Miles and so has no 1.7
  reference.

### 5.1 The options for a multichannel output

Each needs per-speaker gains per voice in place of the two sides the
voices carry now (`audio::voices`, `audio::handle`), the 2D rows off
the maps' `[source][1]` rows, and a pan law of vcod's own for 3D voices.

- **One kira renderer per speaker pair.** A backend of vcod's own
  (kira's `Backend` trait) opens cpal at the device's channel count and
  drives one `AudioManager` per pair (front, centre and LFE, surround,
  and the sides on 7.1), interleaving each renderer's two channels into
  its pair. Every voice starts on each manager at that pair's gains.
  About 800 to 900 lines. Costs: three or four kira voices, reverbs
  and stream decoders per voice; a lock so one voice's starts land in
  the same render chunk on every manager; the shellshock reverb runs
  per pair. Keeps kira's resampling, tweens, streaming and mock.
- **A mixer of vcod's own over cpal.** N-channel voices with a
  resampler, loops, start offsets, fades, the shellshock reverb and
  volume control, streams on the existing `audio::stream` decoder, and
  a mock for the tests, in place of kira. About 2000 to 2500 lines.
  One voice per sound, exact per-speaker levels.
- **No vcod change.** The sound server upmixes the stereo stream
  (PipeWire's `channelmix.upmix`), which fills the surrounds but
  routes nothing as retail does.

Chosen on 2026-12-07: no vcod change. The client stays stereo, and a
5.1 or 7.1 setup upmixes in the sound server. Either of the first two
can still be built later, and only a 5.1 or 7.1 device can check it by
ear. INFERRED (the sizes are estimates off the current audio code).
