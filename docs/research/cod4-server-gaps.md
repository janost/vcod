# CoD4 1.7: what vcod-server's CoD4 side still lacks

What a retail 1.7 dedicated server (`cod4_lnxded`) does that `vcod-server
--game cod4` lacks or fakes, ranked. The player-facing summary is
`docs/features/cod4.md`; the client's list is `cod4-gaps.md`. Sources:
the open sections of the `cod4-*.md` docs, the builtin handlers in
`game/builtins/cod4*.rs` against the stock scripts' calls, the console
commands 1.7 registers (their strings in `cod4_lnxded`) against
`cod4::oob`'s `exec`, and the dvars 1.7 reads against what `cod4/` and
`game/cod4/` read. First audit 2026-10-26 at b5311fc8; rechecked against
the code 2026-10-30, edited as items close since. Open items lead; closed
ones are kept at the end for the causes they name.

## 1. Open

By how much a player notices.

- A blast walks its victims in entity order where retail walks its area
  list's world sector tree: the `damage` notifies and the callbacks come
  in another order (cod4-collision.md 3.4.1.5). A script trace meets no
  model-less script model's link box (cod4-combat.md 10.10.1).

## 2. Not gaps

- The authorize round trip, out on purpose: with its authorize
  server silent, 1.7 answers no off-LAN challenge for its first 20
  minutes, then each after 7 s; vcod-server answers at once, and bans
  an off-LAN client by its address beside its GUID (cod4-handshake.md
  14 and 15).
- PunkBuster: `sv_punkbuster` reads 0 and no `pb_sv_*` command runs.
  1.7's PunkBuster is a separate download (`pbsetup.run`) a stock install
  of the dedicated server does not run either.
- Every builtin the stock scripts of the 21 stock maps call has a
  handler (cod4-gsc.md 3.1); the ones that return a constant
  (`getAssignedTeam`, `buttonPressed`, `sendRanks` and kin) do so on 1.7
  too, VERIFIED there.
- A `physicsLaunch`ed part stays where it stood on the server: 1.7's
  `BG_EvaluateTrajectory` (0x80536ba) reads `TR_PHYSICS` at `trBase`
  too. VERIFIED (cod4-gsc.md 3.2). Each client flies it off the
  launch's contact and force (cod4-gsc.md 3.6).

## 3. The retail run

`cod4_lnxded` 1.7 in `unshare -rnm` (cod4-handshake.md 7), stock `war`
on mp_crash, `+set g_log games_mp.log +set g_logSync 1 +set
g_inactivity 30 +set sv_pure 0 +set rcon_password ...`. Two
`cod4_probe` clients joined 40 s after the start: `alpha` (axis, idle,
`--cmd "5 say hello log" --cmd "6 say_team team log" --cmd "8 kill"`)
and `bravo` (a spectator); the console commands went over rcon, then
`kick bravo`, `killserver` and queries.

## 4. games_mp.log

- `G_LogPrintf` (0x80b43c4) does nothing without the open file
  (0x836f6d8); else it formats the text and writes `%3i:%i%i %s`
  (0x8219b90) with the minutes and the two digits of the seconds of
  `level.time` (0x836f8ac). VERIFIED. It prints nothing to the console.
  INFERRED (no print call in it).
- `G_InitGame` (0x80b563a) sets `level.time` to its `levelTime`
  argument, the server's clock (0x80b56cb), so stamps run on across
  levels: the run's first `InitGame` read `0:00`, `J;` `0:43`, and a
  logged rotation's eighth level started at `74:21`. VERIFIED live.
- `g_log` (default `games_mp.log`, archived, 0x80b4830) empty prints
  `Not logging to disk.` (0x821a330); else the file opens in the home
  path's game directory, `FS_APPEND` (mode 2) or `FS_APPEND_SYNC` (mode 3)
  as `g_logSync` reads (0x80b5793..0x80b57b5); a failure prints `WARNING:
  Couldn't open logfile: %s` (0x821ae24). VERIFIED. The run's file was
  `<home>/main/games_mp.log`, a mod run's `<home>/mods/<mod>/games_mp.log`.
  VERIFIED live.
- On opening it writes the 60-dash separator (0x821ae48) and `InitGame:
  %s` (0x821a322) with `Dvar_InfoString(0x400)` (0x80b5aab). VERIFIED.
  The run's line was configstring 0's pairs without the empty `fs_game`:
  `\g_compassShowEnemies\0\g_gametype\war\gamename\Call of Duty 4\...\ui_maxclients\32`.
  VERIFIED live.
- `G_ShutdownGame` (0x80b5ce8) writes `ShutdownGame:` (0x821a36a) and the
  separator, then closes the file. VERIFIED. `killserver` wrote both.
  VERIFIED live. A `fast_restart` runs both functions again. INFERRED.
- The engine's other lines: `ExitLevel: executed` (0x80b4585), `say;%s;%d;%s;%s`
  and `sayteam;%s;%d;%s;%s` from `G_Say` (0x80ae9d5, 0x80aeb51; GUID,
  client number, the name `I_CleanStr`'d, the text), and
  `Weapon;%s;%d;%s;%s` (0x8092183, the weapon's internal name last).
  VERIFIED. A team line from a client on no team goes out and is logged
  as `say` (0x80aea99); a tell writes none (0x80ae9ab). INFERRED. The
  `Weapon` line sits past the held-weapon bit test of the pickup
  (0x80920b9), so it is a weapon not held being taken. INFERRED.
- The run's `say` lines read `say;<guid>;1;alpha;hello log` and
  `sayteam;<guid>;1;alpha;team log`. VERIFIED live.
- `logPrint` (`GScr_LogPrint`, 0x80bd1ac) joins its arguments up to 1023
  bytes (0x80bd216) and hands them to `G_LogPrintf` as the format.
  VERIFIED. The stock `_globallogic.gsc` writes `J;`, `Q;`, `D;` and
  `K;` with `self getGuid()` (VERIFIED, the rawfile); the run's `J;`
  and `Q;` lines carried the client's GUID. VERIFIED live. `kill` was
  refused with `GAME_CHEATSNOTENABLED`, so no `K;` line came. VERIFIED
  live.
- vcod (`engine::gamelog`, shared with CoD1 and CoD2, cod11-map-cycle.md
  9): the game queues each line with `level.time`
  (`GameHost::log_printf`), the engine writes them after each frame,
  packet and command; `vcod-server` fills `fs_homepath` with the game
  directory, and a server with none (a test's) writes no file.

## 5. g_inactivity

- `g_inactivity` is an int, 0..INT_MAX, default 0 (0x80b4a3c).
  VERIFIED. 1.7 has no `g_inactivitySpectator` (no such string in
  `cod4_lnxded`). VERIFIED.
- `ClientSpawn` sets the deadline `level.time + 1000 * g_inactivity`
  (0x80a7e05). VERIFIED.
- `ClientThink_real` (0x80a5c1a) calls `ClientInactivityTimer`
  (0x80a4d56) only for a session state other than 2 and 3, spectating
  and the intermission (0x80a5cb4..0x80a5ccf), and thinks no further when
  it returns 0. INFERRED.
- The timer: `g_inactivity` 0 puts the deadline 60 s ahead and clears
  the warning; a cmd with a move (the `forwardmove`/`rightmove` word at
  +0x2fa6) or buttons 0x401 puts it `g_inactivity` seconds ahead; a local
  client (`pers.localClient`, +0x2fd0, a bot or loopback address per
  0x813b1b0) is never dropped; past the deadline
  `SV_GameDropClient(.., "GAME_DROPPEDFORINACTIVITY")` (0x8217d59);
  within 10 s of it, once, `c "GAME_INACTIVEDROPWARNING"` (0x8217d73) to
  the client. INFERRED (the branches; the strings VERIFIED).
- The run: `alpha` spawned about 5.5 s after its first snapshot, was
  sent `c "GAME_INACTIVEDROPWARNING"` 20 s later and `w
  "GAME_DROPPEDFORINACTIVITY"` 30 s after the spawn, its `Q;` line
  logged; `bravo`, a spectator as long, was never warned. VERIFIED live.
- vcod (`Cod4Level::inactivity_timer`) runs the timer for the network
  clients' cmds only, so its bots, like retail's, are never timed.

## 6. Closed

- The mounted SAW's barrel is 1.7's to the bit: the unmanned walk home on
  the x87 stack with its roll residues, the aim's clamp on the kept
  delta, and the gunner's view folded at 64 bits over the float 1/360
  (cod4-gsc.md 9.2.1). Before it the barrel read 1 to 70 ulps off retail's
  on 92 frames. The watcher's spawn view off a spectator's matched once
  the gate pinned the spot's yaw off `delta_angles` and the held cmd.
  The gunner's placed origin is 1.7's too: `tag_weapon` off the zone
  skeleton and the rows' blend on the x87 stack (cod4-gsc.md 9.2.2), where
  `origin[1]` read an ulp off on 9 frames. The gate holds no `GAPS`.
- `cod4_use_key_swap_ab`'s killcam read the shooter's `delta_angles` and
  yaw coded twice where retail's read them once: 1.7's archive caches a
  keyframe raw every `sv_fps + 1` frames and codes the frames between
  against it (cod4-combat.md 7.2). The gate holds no `GAPS`.
- The use key's weapon swap is 1.7's `Touch_Item` arm: the gun in hand
  set at rest where the taken one lay with its angles and ground,
  `EV_ITEM_PICKUP` with the new weapon, `weapon` 0 on the pickup frame
  and the item freed at once (cod4-gsc.md 9.1.2). Before it ours launched
  the old gun from the taker and rang nothing.
- Fall damage: `Cod4Level::client_events` takes `EV_LANDING_PAIN_*` to
  1.7's landing arm (`cod4_lnxded` 0x80a5841), `G_Damage` with
  `MOD_FALLING` and no parties, 1.1 of max health past 99, else the
  percent's share stored once as a float (cod4-combat.md 16). Before it a
  CoD4 fall took no health, only the landing stun. The bots' graph and
  followers judge drops by 1.7's 128 and 300 rather than CoD1's 256 and
  480 (bot-navigation.md 3.14).
- The helicopter's flight is 1.7's `VEH_UpdateMoveToGoal` (0x809e38a)
  with its float model: what the x87 keeps on its stack and what it
  stores. The flight keeps its own angles apart from `r.currentAngles`,
  which alone the link snaps. Its yaw takes `setGoalYaw`'s and
  `setLookAtEnt`'s arms as 1.7 does. Every think of three gdb runs
  replays word for word, and `hardpoint_ab`'s four captures match with no
  tolerance (cod4-gsc.md 3.2.8 and
  3.2.9).
- Every CoD4 link snaps `r.currentAngles` with 1.7's flooring snap
  (`SV_LinkEntity` 0x817e3f0): movers, script models and the rest of the
  host's links (cod4-gsc.md 3.2.6).
- A -100 angle field under half a unit, or -0, goes out with its zero bit
  set and a short 0, which the client reads as the smallest float above
  zero, as 1.7's writer sends it (cod4-gsc.md 3.2, "The flight's float
  model").
- The server builds a DObj's bones as 1.7's `DObjCalcSkel` does
  (`vcod_cod4::skel`: the base locals, the controller's tags, the
  composition's float model): a helicopter's tags, a player body's tags
  and hit boxes, and `getTagOrigin` on any other model. The idle
  helicopter's gun and the dropped weapons match retail word for word; a
  gdb dump of the cobra's skeleton gates the port (cod4-gsc.md 3.2, "The
  skeleton").
- A helicopter with no goal runs 1.7's no-goal think (0x808ba22, its
  player-helicopter step with the stick zeroed): from rest it levels
  pitch and roll and normalises its yaw, as a stock helicopter does for
  its first 2 s. The turret is `VEH_UpdateAim` read off the binary: from
  the posed `tag_barrel`, in the frame of bone 0's angles, the step and
  the spans as 1.7 rounds them, and `turret_rotate_stopped`,
  `turret_no_vis` and `turret_on_vistarget`. A retail capture of an idle
  helicopter gates both (cod4-gsc.md 3.2.3, 3.2.4
  and 3.2.7).
- The helicopter's think runs 1.7's move trace (`script_vehicle_collision`
  with the normal on a world contact, the DObj radius' box) and its touch
  (a sticky missile resting on it rides along); its collision and tags
  are posed by the controller (`tag_turret`, `tag_barrel`), and a posed
  surface's contact keeps its bind pose normal. The collision capture
  matches retail line for line (cod4-gsc.md 3.2.2).
- `setStat` sends a changed stat as 1.7's reliable `N <index> <value>`
  (`SV_SetClientStat`), with `GScr_SetStat`'s index and byte checks;
  `getStat` and `setStat` refuse as 1.7's do, receiver and
  `developer_script` included (cod4-gsc.md, "The stats, the loadout, the
  perks"). A `fast_restart` keeps what the scripts wrote; a map change
  takes the client's block again. The client keeps the profile's stats in
  a plain file of its own (cod4-netfields.md 10.2).
- `status` and `getstatus` read the script's `score`; `status` has the
  separator line, the `^7` after the name, a right-aligned GUID, pings
  past 999, and `lastmsg` as `svs.time` less `lastPacketTime`
  (cod4-handshake.md 14).
- The console: `say`, `tell`, `kick` with no name and `kick all`,
  `kick`'s brief ban, `banUser`, `banClient`, `unbanUser` with
  `ban.txt` (`--ban-file`) read at the `getchallenge`, `dumpuser`,
  `killserver`, `heartbeat`, the dvar commands, `vstr`, `exec`, `wait`,
  `cmdlist` (14, 14.1).
- `games_mp.log`: `g_log`, `g_logSync`, `logPrint`, the engine's own
  lines and `getGuid` ("games_mp.log" below).
- `g_inactivity` warns and drops ("g_inactivity" below).
- `sv_floodprotect`: 1.7's count of game commands per 800 ms
  (cod4-handshake.md 16).
- Rounds, throws and rockets leave from the eye with its walk bob and
  lean, along the angles the last cmd's aim block left: sway, movement
  tilt, idle drift, gun spring, and `P_DamageFeedback`'s damage kick, in
  the client's prediction too (cod4-combat.md 3.2).
- Rounds meet every solid script model's collision triangles and its
  attachments' (hidden parts skipped, the part named in the notify) and
  brush models, and go on past them at the damage left; `notSolid` and
  `solid` write a script model's contents; glass needs only
  `Bullet_FireExtended`'s contents bit (cod4-combat.md 13.1, 13.2). The
  stock destructible cars and barrels break under rounds and blasts
  (13, `game::cod4::entity_damage`); a script's `radiusDamage` runs the
  missiles' walk (10.10.1, `game::cod4::radius`).
- Rounds and a missile's step meet grenades by their projectile model's
  collision, the shooter's own included, and a missile's knock damages an
  entity open to damage, so a C4 goes off under fire
  (cod4-collision.md 3.4.1.4).
- `setPlayerAngles` sets the view and `delta_angles`.
- A hit's playerstate half lands when the `finishPlayerDamage` call
  returns, the push on what the killed callback's `clonePlayer` reads, so
  a pushed corpse leaves at retail's velocity; a dead client's cmds keep
  the weapons `dropWeaponForDeath` took. The capture gates replay a
  frame's packets in retail's arrival order, which closed the prone run's
  damage rows: what read as damage at the end frame was the shooter's
  packet arriving first (cod4-combat.md 4, 15).
- Retail captures gate a rocket's flight, the live grenade's throw back,
  a prone death's torso and a `killcamentity` killcam (cod4-combat.md
  15). They brought `flinchYawAnim`, the dead yaw (`stats[1]`), a spawn
  that drops the last blow, `takeWeapon` and `dropItem` taking the alt
  chain and its ammo, the body's dead and sighted `eFlags`, a level
  vector's +0 pitch, a killcam's entities shifted by the look back
  without the victim's own flesh event, and its playerstate asked
  `psoffsettime` younger than its entities (cod4-combat.md 7.1).
- Entity numbers follow retail's: `delete()` frees inside the call, so
  the free list keeps the scripts' delete order (cod4-combat.md 14).
- `sv_fps` is read every frame (cod4-server-frame.md 8).
- `g_maxDroppedWeapons` caps the dropped weapons: past it the item
  farthest from the playing clients is freed (cod4-combat.md 6.1).
- Hit poses: 1.7's controllers and broad box, eased once a frame; a tag
  read later in the frame reads that pose (cod4-combat.md 3.3). The six
  control bones turn in `tag_origin`'s frame through `DObjCalcSkel`'s
  second arm, and the controls ease, fold and swing on the x87 stack as
  1.7's, all word for word with a gdb dump of two moving players
  (cod4-gsc.md 3.2, cod4-combat.md 15.1).
- A client in the world more than 28 messages past its last acknowledge
  is due a random `irand(0, 2^n)` snapshot intervals on, n climbing to 8,
  as 1.7's `SV_SendMessageToClient`: a retail capture of a probe stopped
  for 20 s saw the same eight messages (cod4-server-frame.md 12).
- Off the LAN (cod4-handshake.md 15): bans answer the `getchallenge`;
  `sv_minPing` / `sv_maxPing` are read; a client out of the world waits
  a second between messages as on 1.7 (the gamestate's second fragment
  went 336 ms after the first, against retail's 957). `requeststats`
  after a map change matched retail packet for packet.
- Traces take 1.7's set-up, the shifted end kept on the x87 stack
  (cod4-collision.md 2): a dead body's slide off a push matches retail's
  bit for bit, and the walk replay's exact rows went from 73 to 410
  (cod4-combat.md 15, cod4-pmove.md 15.1).
- The brush kernel and the triangle arm's capsule kernels keep 1.7's
  float model too (cod4-collision.md 2, 3): the walk replay matches on
  all 789 rows, and `placeSpawnPoint`'s drop onto mp_crash's terrain
  lands on retail's z, the walker's and the killcam capture's shooter's.
- `ClientImpacts` notifies `touch` both ways after each cmd, another
  client clips as a capsule, and `SetClientViewAngle` keeps its turns on
  the x87 stack: a retail capture of a body pushed into another and a free
  spectator's flight gates them (cod4-pmove.md 15, 15.3).
- `player_die` writes `pm_type` 8 for a linked body, and the damage timer
  reads `player_dmgtimer_timePerPoint` and `_maxTime` (cod4-combat.md 4).
- A mantle plays its clips' movetypes and, over a wall, the jump event at
  its end, so others see the mantle; the mantle capture's `legsAnim`,
  `torsoAnim` and both timers replay exactly (cod4-pmove.md 17.5).
- A dropped weapon starts at the hand placed at the body's
  `r.currentOrigin` as the drop reads it, past the dying body's own cmds
  and inside a round's antilag (cod4-combat.md 6.1).
- A script's tag read on a player places the pose where the body's cmds
  left it, eases its controls once a frame and reads the end frame's new
  blend weights a step on; `FireWeapon` notifies `weapon_fired`; a
  weapon file's milliseconds round as 1.7's parser stores them
  (`cod4_tag_read_ab`, cod4-combat.md 6.1).
- A killcam follower's archived temp entities pass by the mask they were
  archived with alone (cod4-combat.md 7).
- A body's torso faces the view while it moves and its legs swing past 20
  degrees, 1.7's `player_move_factor_on_torso` and `bg_legYawTolerance`;
  a prone body's legs lie along the view; the spawn swings the angles
  twice; a tag read places the bone through 1.7's `AnglesToAxis` on the
  x87 stack (cod4-player-anims.md 8, cod4-combat.md 6.1).
- The end frame's swing reads the `MOVETYPE` the frame's cmds wrote, so a
  strafe's legs start their swing on retail's frame; `cod4_tag_read_ab`'s
  last two `GAPS` frames, the head 0.05 off on a strafe's start and a
  back-off's (cod4-player-anims.md 8.1). The hip spread steps on the x87
  stack, `cod4_trace_read_ab`'s eleven `aimSpreadScale` rows
  (cod4-combat.md 2.3).
- A script's `bulletTrace` meets a player as its capsule where its last
  cmd linked it, under 1.7's capsule dispatch, and poses no body
  (`cod4_trace_read_ab`, cod4-gsc.md 3.3).
- the helicopter's flight and its gun match retail word for word
  (Fixed above; `hardpoint_ab` `GAPS` gone).
- the five capture gates (`cod4::capture_ab`, cod4-combat.md 15)
  tolerate nothing. The second rocket's number was a battle chatter
  temp entity off `reload_start`, which `ClientEvents` notifies on
  `EV_RELOAD_START_NOTIFY`; the wobble's `trDelta` and the free
  spectator's turn were glibc's `sinf` and `cosf` in 1.7's
  `AngleVectors`; the killcam's view was the view rows going out only
  when they differ from the server's base. Closed: the
  thrown back frag's bounce off the shooter's head: the torso pitch's
  swing folds in floats, the control bones take 1.7's control arm and
  controller, and the hit poses sample their clips through 1.7's
  `DObjCalcAnim`, each word for word with a gdb dump (cod4-combat.md
  15.1, cod4-player-anims.md 11). Closed: the dropped weapon's hit
  `trDelta`, prone and standing: the bodies' tags
  and hit boxes compose through 1.7's skeleton (cod4-gsc.md 3.2, "The
  skeleton"). Closed: the grenade's strike on a
  standing body and the dying prone body's `tag_weapon_right`, 0.11 high:
  the server's bodies ran CoD2's controllers, met traces inside half
  1.7's broad box, and eased per trace where 1.7 eases once a frame
  (cod4-combat.md 3.3). Closed: the dropped weapon's start at
  the hand's tag, its fall, its 50 ms move and its rest on its side
  (`Drop_Weapon`, `G_RunItem`, cod4-combat.md 6.1). Closed: the spawn's
  `delta_angles` the rocket and touch gates listed after a `setviewpos`
  were the gates' replay, not the server; the prone killcam's trim was
  `psoffsettime`, which 1.7 takes off the playerstate's look back and
  not the entities' (cod4-combat.md 7.1).
- off the LAN `sv_fps` and `snaps` set the rate together,
  `ceil(snapshotMsec / frame)` frames a message, and vcod-server matched
  retail at nine pairs (cod4-server-frame.md 12). Its own public address
  was off the LAN because `cod4_lnxded` runs at `dedicated 2` only, so
  the challenge takes the subnet-blind test (cod4-handshake.md 15, "The
  server's own address"). A client 28 messages behind on its acks backs
  off as 1.7's (Fixed above).
- an empty `sv_master1` heartbeats `master.cod.pm:20810` at
  `dedicated 2`, as CoD1's and CoD2's servers do (`Cod4Server::heartbeat`).
- under `sv_clientSideBullets` 0 vcod-server raises the world's
  and the exits' `EV_BULLET_HIT`s as `cod4_lnxded` does (0x808a05c),
  gated word for word on a retail capture (cod4-effects.md 12.4).
- a round meets a fresh corpse, its capsule before its first
  anim update and then its hit boxes as its anims alone pose them, the
  head included, and raises its flesh's entry and exit; the highest
  priority box crossed takes the hit in any bone order. The clone keeps
  the live body's box, and a fall stuck in solid sweeps again from 32 up
  without playerclip: the plate run's corpse falls again in place every
  frame, `trTime` the frame's (cod4-combat.md 3, 5.2, 5.3). The
  knockback's ulp was the round's direction, now normalized as
  `Bullet_Endpos` does; an exit's impact carries that direction
  (cod4-effects.md 12.4). `cod4_corpse_rounds_ab` and
  `cod4_corpse_drag_ab` match every corpse word and impact.
- the two corpse captures' `GAPS`. The killcam's pitch: the
  follow and killcam copies read a playerstate `SV_ArchiveSnapshot` sent
  through the delta codec once already (cod4-combat.md 7). The second
  spawn's `delta_angles`: 1.7 keeps a follower's and a killcam's cmds for
  the next spawn's view, and the gates' replay now sends a twin's own cmd
  angles before its spawn and a packet after the frame its client had
  already read (cod4-gsc.md 7). The floor run's dropped rifle: the hand's
  tag is placed at `r.currentOrigin` when the killed callback reads it,
  which the target's own cmd had carried 1.8 units past the last end
  frame's (cod4-combat.md 6.1). The plate run's killcam impact 348: the
  killcam's archived entities pass by their archived mask alone, never a
  live temp entity's (cod4-combat.md 7).
