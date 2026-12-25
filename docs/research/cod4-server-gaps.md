# CoD4 1.7: `games_mp.log`, `g_inactivity` and what the server does not do

What `cod4_lnxded` 1.7 writes into `games_mp.log` and how it drops an idle
player, read off the binary and one live run.

## 2. What 1.7 does not do either

- PunkBuster: `sv_punkbuster` reads 0 and no `pb_sv_*` command runs. 1.7's
  PunkBuster is a separate download (`pbsetup.run`) a stock install of the
  dedicated server does not run.
- A `physicsLaunch`ed part stays where it stood on the server:
  `BG_EvaluateTrajectory` (0x80536ba) reads `TR_PHYSICS` at `trBase`.
  VERIFIED (cod4-gsc.md 3.2). Each client flies it off the launch's contact
  and force (cod4-gsc.md 3.6).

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
  and `sayteam;%s;%d;%s;%s` (0x821957d, 0x821958e) from `G_Say` (0x80ae9d5,
  0x80aeb51; GUID,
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
  within 10 s of it, once, `c "GAME_INACTIVEDROPWARNING"` (0x8217d73,
  sent at 0x80a4e10) to the client. INFERRED (the branches; the strings VERIFIED).
- The run: `alpha` spawned about 5.5 s after its first snapshot, was
  sent `c "GAME_INACTIVEDROPWARNING"` 20 s later and `w
  "GAME_DROPPEDFORINACTIVITY"` 30 s after the spawn, its `Q;` line
  logged; `bravo`, a spectator as long, was never warned. VERIFIED live.
- vcod (`game::inactivity`, shared with the other games, cod11-map-cycle.md
  11) runs the timer for the network clients' cmds only, so its bots, like
  retail's, are never timed.
