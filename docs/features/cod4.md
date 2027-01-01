# Call of Duty 4

vcod plays and hosts Call of Duty 4: Modern Warfare multiplayer, patch 1.7
only (the wire's protocol 6, told apart from CoD1 1.5's by the game). It
needs a CoD4 install: `zone/<language>/*.ff` fastfiles beside `main/` and
its iwds. Put the binaries in it, or point `--game-dir` or `COD_DIR` at
it (`COD4_DIR` is only for tests and tools). The game is detected
from `zone/` or `iw3mp.exe`; `--game cod4` forces it. How to run each
mode is in [usage.md](../usage.md).

Research docs live in [docs/research](../research/); the links below name
the section that measured each claim.

## What works

### Client

**Front end** ([cod4-front-end.md](../research/cod4-front-end.md)). Bare
`vcod` opens 1.7's main menu, drawn and run from the `ui_mp` zone's menus
with its `mouse_over`, `mouse_click` and `music_mainmenu_mp` sounds.

- Join Game: the `pc_join_unranked` browser. Local (a `getinfo`
  broadcast to 28960-28963), Internet (`getservers 6 full empty` to
  `masterServerName`, `master.cod.pm` by default) and Favorites
  (`servercache.dat`; vcod writes only the favourites, and tells you when
  the file has to stay as it is: unreadable, damaged or another game's).
  Pings, the filter popup, column sorts, Server Info's status, New and
  Add To Favorites, Del. Favorite, the password popup. The master is asked only on Refresh List
  ([cod4-handshake.md](../research/cod4-handshake.md) 12).
- Start New Server starts `vcod-server --game cod4`; Dedicated No joins
  it. Server Name and Password are typed into it. In such a game the
  Graphics page greys as on 1.7's listen server.
- Mods runs a `mods/<name>` mod.
- Select Profile lists, creates, deletes and loads the profiles in
  `players/profiles/`. A fresh install asks for one first; the active
  profile holds the config and the stats.
- Ranks: a ranked match (`sv_pure 1`) earns XP and rank into the
  profile's stats, the XP bar fills, and Create a Class unlocks at rank 3
  as on 1.7. Rank & Challenges reads the same stats (4).
- Create a Class edits the five custom classes: weapon, attachment, camo,
  perks, special grenade, name and the default templates. The picks go
  into the profile's stats, which a join sends, so `custom1`..`custom5`
  spawn with them on vcod-server or a 1.7 server (4.1).
- Options and Controls set what vcod has a cvar or bind for; the rest
  draw greyed.
- Text fields have 1.7's cursor and edit keys, list boxes its keys, scroll
  bar and held arrows ([cod4-hud.md](../research/cod4-hud.md) 12.4.1,
  12.6.1).
- Esc on the connect screen, or `disconnect`, calls the join off. Leaving
  a game or a server's drop returns to the menu with the reason in
  `error_popmenu` (7).
- Aspect Ratio (`r_aspectRatio`, at `vid_restart`) projects at 4:3,
  16:10 or 16:9 over the whole window, as 1.7 does; fullscreen stretches
  the HUD with it (10).

**Mods, usermaps, downloads** ([cod4-fastfile.md](../research/cod4-fastfile.md)
13, [cod4-handshake.md](../research/cod4-handshake.md) 11):

- `--fs-game mods/<name>` or a joined server's `fs_game` loads the mod's
  `mod.ff` and iwds over the stock zones and `main/` in 1.7's order. The
  HUD and script menus read `mod.ff` too (ModWarfare's class menus).
  Prediction, the HUD and the guns' sounds and impacts use the mod's weapon
  files off its iwds, as the server does; their effects and models come from
  the zones.
- Loose files under a mod's directory read under its iwds, as 1.7 reads
  them; out of `main/` only `.cfg` files and `ban.txt` (cod4-handshake.md
  14.1).
- A map missing from `zone/<language>/` loads from `usermaps/<map>/`.
  `<map>_load.ff` gives the connect screen its levelshot.
- Missing mod or usermap iwds and fastfiles download before the map
  loads (`cl_allowDownload`, on by default), over UDP (on CoD4x its side
  channel) or a www redirect's
  `http://` under `cl_wwwDownload`; a failed fetch falls back to UDP, and
  on CoD4x so does a fetched file off the server's checksum. A server on
  the internet cannot redirect to an address on your own network, and an
  iwd made to unpack without end is refused. One join's limits are
  [CoD1's](cod1.md). A server's
  `sv_wwwDlDisconnected` leaves it, fetches and joins again. A
  file still different on the next gamestate ends the join, as on 1.7.
  On a pure server the client reads only the iwds the server lists, and an
  updated mod iwd always wins over its older copy.

**Joining and the script menus** ([cod4-hud.md](../research/cod4-hud.md) 12):

- `--connect` or the browser joins a stock 1.7 server (retail or
  vcod-server), stats phase and pure `cp` included, as a player or a
  spectator.
- The server's script menus draw from the zones as 1.7 draws them: the
  team menu, `changeclass`, `changeclass_offline`, with rects, materials,
  text and visibility expressions over the dvars, the profile's stats and
  the string tables. Every expression of the 288 menus the HUD's zones
  and mp_crash carry evaluates (12.2). Mouse, arrows and Tab move focus;
  click or Enter picks; Esc runs `onEsc`. The world behind a menu is
  blurred by the menu's `blurWorld` (12.8).
- With no menu up, Esc opens `g_scriptMainMenu`: the team menu, then the
  in-game `class` menu (Choose Class, Change Team, Controls, Options, Call
  Vote, Mute Players, Leave Game).
- B opens the quick message menu over a live game, as 1.7 does: 1, 2 and 3
  pick commands, statements or responses, then a number sends it (12.7).
  The mouse stays on the view and the movement keys keep working.
- `openscriptmenu <menu> <response>` answers a script menu off a key, the
  way mods open their own menus (`bind p openscriptmenu -1 <response>`).
  A server may put such a key there itself, but only one you have nothing
  bound to, only until you leave, and never in your config. No other `bind`
  of a server's runs.
- Controls rebinds a row on a click and the next key, saved to
  `vcod_mp.cfg`. Options sets sensitivity, invert, free look, smoothing,
  `r_gamma`, `sm_enable`, `cg_marks`, volume, downloads, name, video mode,
  refresh, anti-aliasing, sync, aspect, glow, specular, dynamic lights,
  model detail, water animation, texture filtering and quality,
  anisotropy, blood, console, depth of field, soft smoke edges and
  ragdoll (12.6). Optimal System Settings puts the graphics ones but the
  video mode back to their defaults.
- A menu out of a mod or a custom map changes these options only until you
  leave the server, also where it takes the place of one of the game's, and
  `vcod_mp.cfg` keeps your own values. What you change in the game's own
  pages stays. Such a menu may disconnect you but not quit vcod (12.3).
  The same goes for what the server itself writes over a saved setting
  (`setClientDvar`, a systeminfo).
- After a server with a mod the main menu is the game's own. A mod you
  picked in Mods or with `--fs-game` shows its main menu, with the rights of
  the game's, also after a server that runs the same mod. Stats, demos and
  screenshots stay in the server's mod folder until you pick another.
- Call Vote sends retail's `callvote` (restart, next map, a map, a game
  type and map, a temp ban). Mute Players mutes a player's chat and voice.
- `--team` and `--class` (e.g. `assault_mp,0`) answer the menus on their
  own.

**Input.** A cmd a frame off the binds: move, sprint, jump, the stance
binds (all but `+stance`), attack, the sight (`+speed`, `toggleads`,
`+toggleads_throw`), melee (V),
use, reload, lean, hold breath (`+breath_sprint`), frag and smoke,
`weapnext` / `weapprev`. `+actionslot` switches to the grenade launcher,
the slot's weapon or the night vision goggles. T and Y open the say field.
The weapon byte is the client's own pick
([cod4-client-view.md](../research/cod4-client-view.md) 9,
[cod4-hud.md](../research/cod4-hud.md) 12.6).

**Netcode and prediction**
([cod4-client-view.md](../research/cod4-client-view.md)):

- The snapshot view on retail's client clock (`CL_AdjustTimeDelta`) and
  lerp, with its teleport cuts.
- Our own body and a free spectator are predicted: cmds replayed through
  `vcod_cod4::pmove` over the map's clip map and the other players'
  capsules, a unit inside the server's as on 1.7. Corrections ease over
  `cg_errordecay`'s 100 ms, stair steps over `cg_viewZSmoothingTime`.
  Mantles and the weapon half predict too, so our own shots, reloads,
  switches and footsteps play the frame the predicted move raises them,
  and not again from the snapshot. Item pickups stay the snapshot's (5).
- A lean moves the eye sideways as 1.7's does (7).
- A packet every frame to a LAN or loopback server, `cl_maxpackets` a
  second (30) to any other, each repeating the last packet's cmds
  (`cl_packetdup` 1, [cod4-netfields.md](../research/cod4-netfields.md)
  14, 14.1), so one lost packet loses no press.

**Bodies and entities**
([cod4-player-anims.md](../research/cod4-player-anims.md)):

- Players and corpses posed from `legsAnim` / `torsoAnim` with heads and
  held weapons, their clips summed as 1.7's anim sampler sums them (11).
  Aim pitch, lean and prone pitches bend the spine and head as 1.7's
  controllers and skeleton do (8).
- Corpses go ragdoll on the server's `startRagdoll`: `ragdoll.cfg`'s
  capsules and joints on a port of the ODE 0.5 build 1.7 runs, gated on
  retail's own ragdolls. Grenade, rocket and script blasts push them;
  bullets do not, as on 1.7 (10, 10.7).
- Dropped weapons, grenades and movers on their trajectories. Script
  models without their `hidePart` parts, so a damaged car draws intact or
  cracked glass, never both (cod4-client-view.md 15).
- A `physicsLaunch`ed part (a blown-up car's doors, hood, bumpers,
  mirrors and wheels) flies off its launch on this client on the ODE
  port, 1.7's physics, matched step for step on retail captures: it
  bounces by its physics preset on its model's shape (brush, boxes or
  cylinders, else its bounds), plays its impact sounds, comes to rest on
  the world, and a later blast leaves it be and a round knocks it on, as
  on 1.7; one first seen more than a second after its launch stays where
  it stood, as on 1.7 ([cod4-gsc.md](../research/cod4-gsc.md) 3.6).
- The map's props, its dynamic entities (mp_crash's 516 bottles, cans,
  cinder blocks, crates, tyres and plates), draw where the map puts
  them. A grenade's, a rocket's or a script's blast, every round this
  client draws (each leg of a piercing one), a knife's swing and a
  script's `physicsJitter` knock them about on the same physics, with
  their impact sounds, and they settle again (a can or pail that lands
  across a step's edge can settle sunk into it, as on 1.7:
  [cod4-gsc.md](../research/cod4-gsc.md) 3.6.10); plates,
  televisions, watermelons and paper boxes break, into their effect
  where they have one. Each client runs its own, as on 1.7, and a map
  restart sets them back ([cod4-world.md](../research/cod4-world.md) 13).
- The airstrike's jets and the helicopter with turning rotors, rotor
  wash, damage-stage smoke and fire, and `playFxOnTag` effects on any
  model's and player's tags (11, 16.4).
- Mounted guns with barrels at the wire's gun angles and their fire anim.
  A gunner's eye sits at `tag_player`; other gunners sit on their guns.

**View weapon and view**
([cod4-client-view.md](../research/cod4-client-view.md) 4, 14, 16):

- The held weapon's view model at `cg_fov` (65 to 80) with the sight's zoom. Its
  clips follow `weapAnim` (idle, fire, reload, raise, drop, sprint, melee
  with the knife) under the sight layer. `hideTags` hides missing
  attachments. A reflex sight's dot projects off the view angle. The gun
  wears the camo `giveWeapon` gave it, as other players' guns and a
  dropped gun do (a pickup keeps it); the
  RPG shows its rocket while loaded, and Sleight of Hand and Double Tap
  speed the reload and rechamber clips.
- The view bobs with the walk and sways up a scope, until the breath is
  held, as the server's rounds do.
- Move offsets, idle drift, bob and sway; own flash and shell eject on
  `tag_flash` and `tag_brass`; recoil spring, damage kick, landing dip.
- Shot recoil kicks the view through the cmd's angles; a hit kicks it
  along its direction.
- Shellshock from the zones' `.shock` records: a flashbang's or
  concussion's white-out over a still of its first frame, the camera
  kick, the concussion's mouse caps, the flashbang's tinnitus and sound
  mix (8), which `cg_shellshock <secs> [file]` tries from the console.
  Earthquakes shake the view.
- Third person: `cg_thirdPerson 1` (cheat-protected, as are
  `cg_thirdPersonRange` and `cg_thirdPersonAngle`) draws our own body
  under a camera backed off and traced against the world as 1.7's;
  dying switches to it facing the killer until the killcam. Our own
  tracers then start 30 units along the shot from the eye
  ([cod4-effects.md](../research/cod4-effects.md) 12.3).

**Rendering** ([cod4-world.md](../research/cod4-world.md)):

- World and static models out of the map's zone: textures, lightmaps,
  the sun, the sky cube, blends and alpha tests, doorway lighteners and
  light shafts' angle falloff, culled by cells and portals. A census
  holds every world and static model material of the 21 stock maps to
  its retail state bits.
- Normal, specular and detail maps under the sun. Static models lit off
  the light grid as the `lp_*` techniques read it; specular sets add
  their reflection probe. A surface on a spot or omni primary light takes
  it in the sun's place.
- Light entities (a map's `light` with a `pl#` key, such as
  mp_cargoship's hallway lights and mp_broadcast's TV light): the server
  sends each as retail does, and the client lerps its light's colour,
  radius and cone from the entity and turns and moves it within the
  light's limits (cod4-world.md 3.5.2.1, 3.5.2.2).
- Sun shadows (`sm_enable`, default 1): world, static models,
  entities and the view weapon in retail's two-partition sun shadow map
  (3.6).
- Spot light shadows: up to four in view (`sm_maxLights`), fading in and
  out (`r_spotLightShadows`, `sm_spotEnable`; 3.5).
- Exp fog (`setExpFog`) and the vision set's film tweak and glow:
  `mpintro`'s grey easing to the map's over 2 s, and the night set under
  night vision. `r_glow 0` and `r_fog 0` are cheats, as on 1.7 (11).
- What a mod's `setClientDvar` does to the picture: the film and glow tweaks
  (`r_filmUseTweaks`, `r_glowUseTweaks`; 11.5), `r_fullbright` (9.12),
  `r_lightTweakSunLight` (9.6.3), `r_normalMap`, `r_specularMap` (9.6.4),
  `r_texFilterDisable` (9.11), `r_blur`, `fx_enable`, `cg_draw2D`,
  `cg_scoreboardHeight`, `cg_hudGrenadeIconMaxRangeFrag`, `Offset`,
  `Height` and `Width`, `bg_viewKickScale`, `Min` and `Max`, and the view
  weapon's laser with its light on the wall (`cg_laserForceOn`,
  `cg_laserLight`; cod4-effects.md 23). The values end with the server.
- `cg_drawFPS` (`Off`, `Simple`, `SimpleRanges`, `Verbose`) in the upper right
  corner, as 1.7 draws it ([cod4-hud.md](../research/cod4-hud.md) 28).
- The sun of the eleven maps that have one: its flare, and a screen that
  darkens in a look at it. A wall in front of the sun fades both out.
  `r_drawSun 0` hides them (14).
- Water as 1.7's `water_l_sun` over a moving height map. The world's
  distortion glass (mp_overgrown's bricks) and `zfeather` sets
  (floodlight beams, lens flares) (9).
- Depth of field down the sight (`r_dof_enable`), heat haze from
  explosions, fires and muzzle flashes (`r_distortion`), and `zfeather`
  sprite fades (`r_zFeather`)
  ([cod4-effects.md](../research/cod4-effects.md) 14, 17).
- `vc_windowAspect 1` (vcod's) projects at the window's own aspect
  instead (see Beyond retail).

**HUD** ([cod4-hud.md](../research/cod4-hud.md)):

- Hudelems in the zones' fonts with glow. Kill feed with weapon icons,
  `iPrintLn` and `iPrintLnBold` (`cg_gameMessageWidth`,
  `cg_gameBoldMessageWidth`), chat (`cg_chatHeight`, `cg_chatTime`,
  `cg_teamChatsOnly`), the obituary's centre print, `[{+cmd}]` key names.
  `cg_hudChatPosition`, `cg_hudChatIntermissionPosition`,
  `cg_hudSayPosition` and `cg_hudVotePosition` place the chat, the say
  field and the vote.
- Rotating minimap compass: teammates (kept 1.5 s after they drop out),
  `pingPlayer` flashes, talkers, radar enemies, the UAV sweep, shot
  flashes held for the fire sound, objectives, the tickertape, the
  helicopter and airstrike planes (15).
- Weapon HUD: the clip as bullets, weapon name, offhand icons and
  counts, a low clip's red pulse, a low reserve in red. The action slots
  (night vision, grenade launcher, earned hardpoints).
- Low-health overlay, red flash and direction icon of a hit (19), the night
  vision goggles overlay (25), cursor hints with key names (20), grenade
  indicators (21), mantle, hold breath and invalid command hints, "Prone
  Blocked", XP and score bars (23).
- The crosshair with the weapon's spread (Steady Aim's narrower), scope
  overlays, a mounted gun's reticle, `cg_crosshairDynamic`, the team
  colours over a player once `cg_friendlyNameFadeIn` or
  `cg_enemyNameFadeIn` has passed (17).
- Names over heads: the player under the crosshair and every teammate
  in sight, sized by distance, in team colours with the rank icon; a
  smoke grenade's cloud hides them (17.1). Signs over them: a script's head icon, YOU over our own body in
  the killcam, a teammate's talk balloon, a lost connection (17.2).
- World waypoints (Bomb Squad's icon over enemy claymores and C4) and
  offscreen ones with a pointer. The signs and the world waypoints are part
  of the scene: a wall hides those whose material tests the depth, and the
  vision set and the sight's blur take them (17.3).
- The killcam's letterbox and title; the prematch's countdown text. The
  compass and ammo counter hide under `ui_hud_hardcore`.
- The scoreboard on Tab and at intermission: header, team scores, game
  type, time left, talking icons, scrolling, `cg_scoreboardPingGraph`
  (7).
- The full map while picking an airstrike's location.
- The connect screen: levelshot, glowing titles, stage line, load bar,
  download rate and time left, a server's `print` and the CD key wait
  (18).
- The drop-down console in `consoleFont`; `say`, `cmd` and unknown
  commands go to the server, a line without a slash as chat.

**Sound** ([cod4-sound.md](../research/cod4-sound.md)). Zone and iwd
sounds through each alias's falloff curve and, on 2D rows, its speaker
map's stereo level: footsteps (Dead Silence's quiet ones), landings,
shots at the shooter's `tag_flash`, reloads, hits, bounces, explodes, the
knife, night vision, a scope's held breath (which dulls the rest), the map's
ambient, entity loop sounds (a brush model's at its middle), `playSound` and
`playSoundAsMaster`, `musicPlay`, `soundFade`, a script's `setReverb` (its wet
level) and `setChannelVolumes`. `EV_STOPSOUNDS` stops an entity's voices. A
voice started off its entity turns round it.

**Effects** ([cod4-effects.md](../research/cod4-effects.md)), on the
CoD2 effect path:

- Muzzle flashes and shell ejects on the posed weapon's tags, impacts,
  explosions, effects emitted along an element's flight, missile smoke
  trails on `tag_fx`. The killcam's start and end drop the smoke grenades'
  clouds, and each whose grenade the server still sends, as vcod's does,
  stands as thick as it was at that time, for a client who joins too
  ([cod4-effects.md](../research/cod4-effects.md) 22). Effect model
  elements (debris) draw the zones' xmodels at their visual scale, turning as 1.7 turns them. An element
  with its own physics body (a watermelon's chunks, a paper box's, a
  cluster bomb's, the splinters of a frag on wood) flies as a body on
  the same physics as the launched parts, spawned where 1.7 spawns it,
  looping ones on their interval, and its body goes when its life ends
  ([cod4-effects.md](../research/cod4-effects.md) 9.1.1).
- Elements that collide bounce off the world, and those that die on touch
  (casings, brick and mud chunks, burning wreckage) end there and play their
  impact effect. The trace is a point where 1.7 takes a small box
  ([cod4-effects.md](../research/cod4-effects.md) 2.1).
- Rain and snow stop at roofs, on the height map each map brings
  ([cod4-effects.md](../research/cod4-effects.md) 13.1).
- Looping effects for their whole life: `spawnFx`, `playLoopedFx` and
  the map's createfx ambience (mp_crash's fires start settled). Each
  element spawns inside its `spawnRange` and fades over its distances.
- The light of a flash, an explosion or a fire falls on the walls, the props,
  the players, the vehicles and the gun, from at most four of a frame's: the
  nearest, each distance taken in its light's own radius
  ([cod4-world.md](../research/cod4-world.md) 3.7).
- Client-side bullets: every round traced from the eye (ours) or the
  muzzle (others') with the server's seeded spread, stopping on players'
  boxes and script models, piercing the world with exit impacts (Deep
  Impact deepens it), with impact sounds, holes, `whizby` and 1.7's
  corkscrew tracers (12). A hole in a car, a door or a script model moves with
  it and goes with it (21.1); on a model turned off yaw 0 retail mostly leaves
  none. On a server set to `sv_clientSideBullets 0`
  the server's impact events carry every round instead, with their
  tracers, whizbys and prop pushes (12.4).

**Voice chat** ([cod4-voice.md](../research/cod4-voice.md)). `+talk` (Z)
sends the microphone through the system's libspeex (narrowband, 8000 Hz,
`sv_voiceQuality`); talkers play, and the talker list and scoreboard
show who talks. Without libspeex nothing is sent or played.

**Demos** ([cod4-demos.md](../research/cod4-demos.md)). `record` writes
1.7's typed records into `main/demos/` (the mod's under `fs_game`).
`demo <name>` and `timedemo <name>` load the map behind the connect
screen and play it unpredicted, the recorder's view off its archive rows;
`timedemo` writes 1.7's `demos/timedemo_<map>_mode_<r_mode>.csv`.
The `RECORDING` line draws where 1.7 draws it. `cl_avidemo <fps>` steps
the clock a fixed `1000 / fps` ms a frame and writes each as a TGA.

**Screenshots** ([cod4-demos.md](../research/cod4-demos.md) 10).
`screenshot` and `screenshotJPEG` write `screenshots/shotNNNN.tga` (top-down)
or `.jpg` (quality 90) under `main/` or the mod's folder, one count for
both; a lone argument names the file, `silent` drops the `Wrote` line. The
shot holds the frame before `r_gamma`, as 1.7's front buffer read does.
`screenshot levelshot` writes a resampled 128 x 128
`levelshots/<map>.tga`, `screenshot savegame <name>` a 512 x 512
`<name>.jpg`.

### Server

`vcod-server <map> --game cod4` runs `cod4::Cod4Server` over
`game::cod4::level::Cod4Level`. The level defaults to `war`
(`--gametype` or `--set g_gametype=` picks another).

**Handshake** ([cod4-handshake.md](../research/cod4-handshake.md)):

- `getinfo`, `getstatus`, the challenge, the connect and the seven stats
  packets as retail answers them; the gamestate with retail's engine
  configstrings and the script's; the pure `cp` check (9).
- Off the LAN it refuses on `sv_minPing` / `sv_maxPing` and holds a
  client out of the world to a message a second, as 1.7 does (15).
- `sv_floodprotect` (default 4) lets a client's game commands through
  four at a time and then one per 800 ms, as 1.7 does (16).
- `sv_fps` (10..1000, default 20) sets the frame, read every frame; the
  scripts' `wait` counts frames as on retail
  ([cod4-server-frame.md](../research/cod4-server-frame.md) 8).
- Mods (`--set fs_game=mods/<name>`) and their downloads over UDP
  (`sv_allowDownload`) or `sv_wwwBaseURL` (11). `--script-dir` reads
  loose `.gsc` files over the zones'.
- `--set dedicated=2` heartbeats `master.cod.pm` (or the master
  `sv_master1` names, plus any in `sv_master2`..`5`) every 180 s.

**Scripts** ([cod4-gsc.md](../research/cod4-gsc.md)). The stock gsc runs
on vcod's VM. Every builtin the stock scripts of the 21 stock maps call
has a handler (3.1).

- The connect, team and class menus (`mr`), the loadout off the
  client's stats block, the spawn, with retail's server commands in
  retail's order. A client on a team with no class follows a teammate (7).
- `setStat` sends 1.7's `N` to the client's profile.
- The script's HUD elements go out in the playerstate, matched element
  for element against retail captures
  ([cod4-hud.md](../research/cod4-hud.md) 5.1).
- Every perk acts: the scripts' damage, loadout and Last Stand ones, and
  the engine's (spread, reload, fire rate, breath, sprint, Deep Impact,
  Martyrdom's dropped grenade, Last Stand's down state, Eavesdrop)
  ("The perks").
- Looping and triggered map effects go out as `ET_LOOP_FX` and `ET_FX`.
- Hardpoints: the airstrike's three `ET_PLANE` jets and their bombs; the
  helicopter (`ET_HELICOPTER`) levels and holds until its first goal,
  flies its path, turns to its goal yaw, target yaw or look-at entity,
  aims and fires its cannon and rockets, pitches and rolls off its
  acceleration, wanders in the hover (its flight and gun match
  retail captures word for word), notifies `script_vehicle_collision` when
  it flies into the world, takes hits on its turned gun, and smokes and
  crashes when shot down (3.2).
- `bulletTrace` scores bodies' posed hit boxes, script models' and
  grenades' collision (a C4; a claymore has none), a `clonePlayer` corpse's
  box (which stops `bulletTracePassed` too) and the helicopter,
  passing what the pass entity and its owner own as retail does
  (cod4-collision.md 3.4.1.3);
  `getTagOrigin` reads a player's posed bone (3.3). Bones compose as 1.7's
  skeleton composes them (3.2, "The skeleton").
- The use key and touch pass reach game object triggers, `trigger_use`
  and dropped weapons (swap the gun in hand, which stays where the taken
  one lay, matching the retail mp_crash capture). A planter raises the
  briefcase (9).
- The six stock mounted SAWs (`misc_turret`, `ET_MG42`) show their hint,
  mount on use, hold the view in their arcs, fire off the turret's weapon
  file and let go on a second press, matching the retail mp_backlot
  capture (9.2). A live frag lying near a player shows its hint, and the
  frag key throws it back on its own fuse (9.3).

**Movement** ([cod4-pmove.md](../research/cod4-pmove.md)). Each cmd runs
1.7's pmove as it arrives, over the clip map and the other bodies. A
walker replaying a retail capture moves as on retail bit for bit over
40 s, on 1.7's float model of the trace kernels (15). Mantles over
`MANTLE_ON` and `MANTLE_OVER` walls on 1.7's clips and timing, leaving
1.7's blockage for other players (17). Sprints start, run out, recharge
and break on the jump, the crouch, the melee and frag keys, a busy weapon
and a second press as in two retail sprint captures, with `sprint_begin`
and `sprint_end` on retail's frames (11.1, 11.2). Bodies carry the legs and torso
anims 1.7's anim script picks, the mantle's included, with view angles,
lean and prone pitches. A brush model a script moves carries, shoves and
stops at players, takes dropped weapons, grenades and corpses along, and
carries the players linked to it (21). No stock map moves one. A moved
script model takes along a grenade that rests on it (21.4).
The server and the prediction move by the movement dvars a script sets
(`jump_height`, the sprint, the speeds, the fall heights), so Old School
mode jumps 64 units and falls 256 unhurt (12); the console sets them only
under `sv_cheats 1`, as on 1.7. Its guns hang where the map has them, are
swapped for with the use key and come back
([cod4-combat.md](../research/cod4-combat.md) 6.1.1).
Spectators follow as `scr_game_spectatetype` allows: attack to the next
player, the sight to the one before, melee to fly free (15); the
`follownext` and `followprev` commands step too. The name of the player and
the keys stand over his view ([cod4-hud.md](../research/cod4-hud.md) 26).

**Combat** ([cod4-combat.md](../research/cod4-combat.md)), matched
against a retail kill capture, entity numbers included:

- Bullet weapons fire, burst, reload and sight as `PM_Weapon` runs them.
- A round leaves the eye with walk bob and lean along the gun's angles
  (sway, movement tilt, idle drift, recoil spring), through retail's line
  on every round of a strafing, leaning capture (3.2).
- Rounds trace posed hit boxes through the antilag and penetrate walls
  and bodies by 1.7's depth table (a round through a mp_crash wall takes
  retail's damage). They meet script models' collision triangles and
  brush models, and go on past them (13.1).
- Under `sv_clientSideBullets 0` the rounds' impacts on the world, the
  exits included, go out as 1.7's server sends them
  ([cod4-effects.md](../research/cod4-effects.md) 12.4).
- Rounds and the knife meet a corpse until its death anim ends, by its
  hit boxes as the anim poses it; rounds raise its flesh impacts, and a
  corpse stuck in a clip brush stays up as on retail
  ([cod4-combat.md](../research/cod4-combat.md) 5.2, 5.3;
  [cod4-collision.md](../research/cod4-collision.md) 3.4.1.8). A round
  through a fresh corpse carries retail's damage on from the first frame
  after the death (3.4.1.8.1, 3.4.1.8.2).
- Destructible cars and barrels break under rounds and blasts (13).
- The stock damage and killed callbacks, the obituary, the corpse (death
  anim, set down on the ground or a placed brush model such as a bomb
  site's crate, `startRagdoll` at retail's moment), the
  dropped weapon (its ammo handed to a player holding the same gun or
  one on its ammo slot who touches it, falling or at rest, within 1.7's
  reach, with its `touch` and `trigger` notifies (6.2)), and
  the killcam with the world as it was.
- A script's `spawn("weapon_...")` lays or hangs a gun with retail's
  ammo draws, to be taken like a dropped one; an unknown class is
  retail's script error (6.1.1).
- Frag, smoke and flash grenades are pulled, cooked, thrown and bounce,
  off static models and script models too, a C4 sticks to a car, and a
  missile flies on through the windows of a car that takes damage and of a
  helicopter (10.2.4). A replayed frag matches retail word for word,
  spin included: the server draws glibc `rand()` as 1.7's one stream
  (10.9). Blasts do radius damage; flashbangs blind and concussions shock
  and slow (10.8). The grenade launcher and the rocket launcher fire.
  Rounds meet any C4 by its collision, and a flying grenade meets
  another player's: a round or a grenade's knock sets it off, and the
  grenade bounces off it (cod4-collision.md 3.4.1.4). A blast or another
  player's knife sets off a C4 or claymore, and a C4 or a car lying in a
  blast's line stops it; a knife meets a car and damages one open to
  damage (3.4.1.5, 3.4.1.5.2). A script's `radiusDamage` (a bomb's, a car's
  explosion) runs 1.7's walk with its attacker, means of death and
  weapon; its victims come in the order of retail's area list
  (cod4-collision.md 3.4.1.5.1).
- Rockets wobble, curve and accelerate as 1.7's do; an RPG bends toward
  the helicopter's attractor; the helicopter's guided rockets steer.
- Melee swings and hurts; `kill` works under `sv_cheats` (10.4, 10.5).
- Night vision goes on and off on the action slot's press, at once and
  with its notifies and `item_nightvision_on` / `_off`, as 1.7's does; a
  press inside a burst is lost, and a respawn takes the goggles off
  (10.2.3.1, 10.2.3.2).
- A fall past `bg_fallDamageMinHeight` hurts by 1.7's share of max
  health (16).
- Retail captures gate a rocket's flight, a grenade's throw back, a
  prone death and a killcam on a helicopter-style kill (15). A hit's push
  and timers land a frame late (12, 15). A dropped weapon leaves the
  hand, falls and comes to rest on its side as 1.7's does (6.1), and
  `g_maxDroppedWeapons` frees the one farthest from the players past its
  cap. A thrown grenade strikes a body's head where retail's does (15).

**Voice** ([cod4-voice.md](../research/cod4-voice.md) 3). Relayed under
`sv_voice 1` (off by default, as retail): team, dead to dead,
`voice_global`, `voice_deadChat`, `voice_localEcho`, Eavesdrop's 400
units, mute lists, `isTalking()`.

**Map cycle** ([cod4-map-cycle.md](../research/cod4-map-cycle.md)).
`map`, `devmap`, `map_restart`, `fast_restart` and `map_rotate` over
`sv_mapRotation` (`server_map.cfg` fills it with the stock maps). A match
that ends rotates or restarts through the intermission's scoreboard,
ranked (`sv_pure 1`) included. A map that is missing or does not load is
passed over ([usage.md](../usage.md)). `callvote` and `vote` run 1.7's engine
vote. A client that leaves or reconnects into its own slot leaves no
stale player in the scripts.

**Admin and logs** ([cod4-handshake.md](../research/cod4-handshake.md)
14, [cod4-server-gaps.md](../research/cod4-server-gaps.md)):

- `score` gets retail's `b` board ([cod4-hud.md](../research/cod4-hud.md) 7).
- `sv_privateClients` slots for those who send `sv_privatePassword`.
- rcon: `status`, `serverinfo`, `systeminfo`, `dumpuser`, `say`, `tell`,
  `clientkick`, `kick` (bans for `sv_kickBanTime`; `kick all`),
  `onlykick`, `tempBanClient`, `tempBanUser`, `banUser`, `banClient`,
  `unbanUser` (`ban.txt`), `heartbeat`, `killserver`, the
  dvar commands (`set`, `seta`, `sets`, `setu`, `toggle`, `togglep`, `reset`,
  `setfromdvar`, `dvar_bool`/`int`/`float`, `setdvartotime`),
  `writeconfig`, `vstr`, `exec` (a zone's rawfile, then iwds and files
  in 1.7's order), `cmdlist`, and the map commands. Each runs from
  stdin too (cod4-handshake.md 14.4).
- `g_log` writes 1.7's `games_mp.log`: `InitGame`, `ShutdownGame`,
  `ExitLevel`, chat and weapon lines and the scripts' `J;`, `Q;`, `D;`,
  `K;`. `g_inactivity` warns and drops idle players.

### Bots

Bots play every stock gametype ([bots.md](../bots.md#cod4)).

### Tools and test gates

Most need `COD4_DIR` and pass vacuously without it.

| Tool | What it checks |
|---|---|
| `moves_ab` (`crates/cod4/tests`) | pmove against retail move captures ([cod4-pmove.md](../research/cod4-pmove.md)) |
| `cod4_combat_ab`, `shot_aim_ab` | shots, damage and kills against a retail capture ([cod4-combat.md](../research/cod4-combat.md)) |
| `cod4::wire_ab` | the server's walk replay and follow against retail |
| `cod4_movers_ab` | a script mover under, beside and over a player (cod4-pmove.md 21) |
| `cod4_items_ab` | weapons a script spawns beside and on a player (cod4-combat.md 6.1.1) |
| `hardpoint_ab`, `planefx_ab`, `prematch_ab`, `oob_ab` | hardpoints, plane effects, the prematch HUD, connectionless replies |
| census tests (`crates/cod4/tests`) | every stock map's materials, clip, cull, sun shadow, sounds, effects, HUD assets |
| `cod4_live_*` | a vcod-server and client in process on a simulated clock |
| `client_tools cod4_map_sweep` | every stock map under war, dm, sd, sab, dom and koth with bots and a playing client ([cod4-map-sweep.md](../research/cod4-map-sweep.md)) |
| `tools/cod4_soak.sh` | the client playing a whole match per map through `main`'s frame |
| `tools/cod4_perf.sh` | client frame time, `SWEEP=1` per setting ([cod4-client-perf.md](../research/cod4-client-perf.md)) |
| `GAME=cod4 bot_match`, `nav_build` | seeded bot matches and the bots' graph ([bots.md](../bots.md#cod4)) |

## Missing compared to retail

Ranked by how much a player notices.

1. **CoD4x servers.** Most public CoD4 servers run CoD4x, which parks a
   1.7 client and hands it to CoD4x's own update backend. vcod joins a
   CoD4x server as a CoD4x protocol 21 client: its stats, the gamestate,
   the team and class menus, the spawn and play. That works only on a
   server running without client authentication (`sv_noauth 1`, or no
   Steam library), 2 of 40 public ones sampled; vcod does not do the
   authentication. On one that does, the join ends at once with `This
   CoD4x server requires CoD4x client authentication, which vcod does
   not support.` The browser lists CoD4x servers, their names marked
   `[CoD4x]`, but cannot tell which ones authenticate: only a join shows
   it. `ui_browserShowCoD4x 0` hides them. A CoD4x server's mod files
   download as a stock server's do, over its www redirect or its own
   side channel, which runs at about 16 KB/s. `record` is refused there.
   Details: [cod4x-protocol.md](../research/cod4x-protocol.md) 18.3 to 18.5.
2. **Ranks start fresh.** vcod keeps its own stats file per profile
   (`vcod_mpdata`) and never reads retail's `mpdata`: your retail rank
   and custom classes are safe, and no use here. Create a Class opens at
   rank 3 and edits classes as 1.7 does
   ([cod4-front-end.md](../research/cod4-front-end.md) 4).
3. **Stereo only.** A 5.1 or 7.1 device gets the stereo mix on its front
   pair. To fill the rear speakers, turn on the sound server's upmix
   (PipeWire's `channelmix.upmix`). It does not route sounds the way
   1.7's 5.1 mode does
   ([cod4-sound.md](../research/cod4-sound.md) 5.1).
4. **Demos not yet swapped with a retail client.** The file layout is
   gated both ways against `iw3mp.exe`'s and a retail capture, but no
   retail client has played a vcod demo or recorded one for vcod
   ([cod4-demos.md](../research/cod4-demos.md) 8).
5. **Small menus.** Single Player's Yes does nothing (this is a
   multiplayer client). Of the `winvoice_*` voice settings the record
   level scales the captured voice (1.7 sets the Windows mixer) and the
   scaler applies as 1.7's; the playback mute (the mixer's speaker monitor, which vcod
   does not play) does nothing; `voice.wav` and the record level meter work
   as 1.7's, the file in the base directory
   ([cod4-voice.md](../research/cod4-voice.md) 4.1). The
   CD key menu saves a verified key in vcod's config directory, where 1.7
   writes the registry ([usage.md](../usage.md), "CD keys").
6. **List boxes.** A held scroll bar thumb moves from row to row, where
   1.7's stays under the cursor. The last page has no empty row at its end,
   as 1.7's has ([cod4-hud.md](../research/cod4-hud.md) 12.6.1).
7. **Server-side differences.** vcod-server never asks the authorize
   server, so it answers an off-LAN challenge at once where 1.7 waits on
   the authorize server (cod4-handshake.md 15); in its place one public
   address holds at most `vc_maxClientsPerIP` slots (4). No PunkBuster (a stock
   dedicated server runs none either; [cod4-server-gaps.md](../research/cod4-server-gaps.md) 2).

- The moving texture of the single-player `scroll` sets (tank treads, a
  ship's wake) on a custom map: vcod lights them and the texture stands still
  ([cod4-world.md](../research/cod4-world.md) 4).

Pending human checks: pixel and by-ear comparisons with retail.

## Beyond retail

- Bots (above). Retail has none.
- `vc_windowAspect 1` projects at the window's own aspect, Hor+ off the
  4:3 view, with the HUD unstretched: compass, score and weapon info at
  the window's edges, centred pieces in the middle
  ([cod4-front-end.md](../research/cod4-front-end.md) 10).
- `vc_sunShafts` draws on the maps with a sun, as on CoD1.
- Esc on the connect screen calls the join off. 1.7's Esc does nothing
  there, which never made sense.
- The view of a rider on a turning mover turns with the mover as it is
  drawn. 1.7 draws the snapshot's yaw, which steps once a snapshot
  ([cod4-client-view.md](../research/cod4-client-view.md) 5.5).
- `fast_restart` after a changed `g_gametype` loads the map again under the
  new gametype. 1.7 restarts it in place, and only its `map_restart` loads
  the new one ([cod4-map-cycle.md](../research/cod4-map-cycle.md) 2).
- A script's `map()` loads the map. On a retail server it does nothing,
  because 1.7 looks for a map file that no map in a fastfile has
  ([cod4-gsc.md](../research/cod4-gsc.md) 9.5.3).
- The browser's Internet list comes from `master.cod.pm`.
- The wheel scrolls a menu's list and leaves the selection. 1.7's moves
  the selection.
- `r_vc_depthprepass` (default 1): a depth-only pass first, which also
  writes the feathered effects' `floatZ`, so the frame needs no depth
  copy ([cod4-client-perf.md](../research/cod4-client-perf.md) 12, 35).
  `r_vc_normalMaps` and `r_vc_film` are debug switches for the perf sweep.
- `VCOD_FRAME_PROFILE` and `tools/cod4_perf.sh` measure the frame.

## Debug and developer modes

- `vcod <map> --game cod4` flies a stock map offline: the world, the
  map's createfx effects (settled as on a level a minute old), its
  `ambientPlay` loop, fog and vision set. It runs no game.
- `vcod --game cod4 --capture <file>` replays a `cod4_probe` datagram
  capture; the fly keys move the camera.
- `vcod --net-probe ip:port --game cod4 [--team T] [--class C]` joins
  headless and prints the menus the server opens and the spawn.
