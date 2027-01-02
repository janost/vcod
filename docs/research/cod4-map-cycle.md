# Call of Duty 4 1.7: the map cycle, votes and the menu answers

How a 1.7 server ends a level and starts the next one (`map`, `devmap`,
`map_restart`, `fast_restart`, `map_rotate`), how a client follows it, the
engine vote (`callvote`, `vote`, `CheckVote`), and one rule of the menu
answers. vcod-server's CoD4 side is `crates/server/src/cod4/cycle.rs`,
the vote `crates/server/src/game/vote.rs` under `VoteRules::COD4`; the
client's half is `vcod_cod4::net::conn` and `play::cod4`.

## Sources

- `cod4_lnxded`, md5 `bf8448740b3f4cb74c2254f01af14cdd` (the binary of
  `cod4-handshake.md`), read in `objdump -d`. Addresses are virtual (file
  offset plus 0x8048000). Names are the Q3 lineage's. A claim labelled
  INFERRED that names no 1.7 address is not yet confirmed on 1.7.
- Two live runs on loopback mp_crash `war` inside `unshare -rnm`
  (`cod4-handshake.md` 7) with `cod4_probe` joined: `fast_restart` then
  `map mp_backlot` over rcon (the cycle run), and the menu answers of
  section 5 (`play-1.7-menus-together.txt`).

## 1. The spawn: `map`, `devmap`, `map_rotate`'s map

- `SV_SpawnServer` is 0x81748da. It sends `loadingnewmap\n%s\n%s` (the
  map, `g_gametype`; 0x82319ed, xref 0x81751f0) to every client past
  `CS_CONNECTED` through `NET_OutOfBandPrint` (0x813d066), sleeps
  `NET_Sleep(250)` (0x817525a) whether or not a client was told, loads,
  and sends `requeststats\n` (0x82310a8, xref 0x8174ee7) to every client
  still connected. VERIFIED (the strings and xrefs).
- The order around them (clients put back to `CS_CONNECTED` through
  `ClientConnect`, `statPacketsReceived` zeroed, `sv_serverid`'s high
  nibble stepped) is INFERRED (`SV_SpawnServer`).
- Live, `map mp_backlot` under a playing probe: `loadingnewmap\nmp_backlot
  \nwar` at 31065 ms, then `requeststats` nine times at 31448 ms (one a
  client message while the stats are missing), the seven stats packets
  answered `statResponse` down to 0, then a new gamestate. VERIFIED (the
  cycle run).
- vcod-server writes the lines to the socket and waits the 250 ms before
  the load, as every game's server does (`EngineCore::net_now`); a test's
  server without a socket leaves them in its outbox. VERIFIED
  (`cod4_a_map_change_sends_loadingnewmap_then_sleeps`).
- `SV_Map_f` lowers the name, refuses one without a zone with `Can't find
  map "%s".` (0x8230410), spawns, then sets `sv_cheats` to 1 for `devmap`
  and 0 for `map`. The string is VERIFIED; the rest INFERRED.
- `savePersist` carries `game[]` and every `pers[]` into the spawned
  level, as on CoD1 (`cod11-map-cycle.md` 1). INFERRED
  (`G_GetSavePersist` in `SV_SpawnServer`).
- vcod-server walks the five common zones once and only the map's zone
  on a spawn, and resumes the last gametype's script compile when its
  files read the same (`Carry::gametype`). vcod's choice, not retail's.
- `SV_SetGametype` (0x817bffc) lowers the gametype and asks 0x80c25a2, a
  case-blind search of the gametype list, for it. A miss prints `g_gametype
  %s is not a valid gametype, defaulting to dm` (0x8232dd4, xref 0x817c092)
  and sets `dm`. `SV_SpawnServer` calls it first (0x8174910),
  `SV_MapRestart` at its head (0x816c33d). VERIFIED (the instructions).
  It first registers `g_gametype` (0x817c023), which takes a latched value,
  and on a level that keeps its persistence sets the running gametype
  instead (0x817c033..0x817c0de), so the latched one is lost. VERIFIED (the
  instructions).
  vcod asks whether the script loader reads
  `maps/mp/gametypes/<name>.gsc`, once the map's zones are up
  (`Cod4Server::load_level`), so a script under `--script-dir` counts; the
  `loadingnewmap` line ahead of the load still names what was asked for.
- `SV_SpawnServer` registers `sv_maxclients`, which takes a latched value,
  and clears its modified byte (0x8174a68..0x8174a7c); the client array is
  fixed and nothing counts the clients in use. VERIFIED (the
  instructions). A client past the new value is then never visited: he
  hears nothing until he times out. INFERRED (the `loadingnewmap` loop
  stops at the value, 0x81751c4). vcod's choice: the value is raised to the
  highest slot in use, as CoD2 1.3 does (`Engine::change_max_clients`,
  cod2-protocol.md 15.4.1.3).
- A spawn or restart whose load fails (a script that does not compile)
  leaves no level, and retail raises `Com_Error`. vcod keeps the dvar
  table and goes on to another map, on purpose, as CoD1's and CoD2's
  servers do (cod11-map-cycle.md 5.4.1).

## 2. The restart: `fast_restart`, `map_restart`

`SV_MapRestart` is 0x816c306 (`fast_restart` passes 1, `map_restart` 0).
Its arms:

| Case | What it does | Label |
|---|---|---|
| argument 0 (0x816c3d8) | spawns the map instead (section 1) | VERIFIED |
| `sv_maxclients` modified (0x816c36f) | drops `savePersist` and spawns the map | VERIFIED |
| level already started or restarted this frame (`com_frameTime` against `sv.start_frameTime`, 0x816c3dc) | nothing | VERIFIED |
| otherwise | OOB `fastrestart` (0x822ffec) to every client past `CS_ZOMBIE`; flips the snapshot's server-count bit (`xorl $4`, 0x816c45f); steps `sv_serverid`'s low nibble, keeps the high one (0x816c466); restarts the game; runs three frames 100 ms apart; per client past `CS_ZOMBIE` queues `n` (`savePersist`) or `B` (`0x6e` / `0x42`, 0x816c540), runs `ClientConnect`, and for one in the world (state 4) `SV_ClientEnterWorld` | VERIFIED |

- The gametype compare at 0x816c3cf never differs: 0x816c34a..0x816c35d
  has just copied `g_gametype` into the name it compares with. VERIFIED
  (the instructions). So a `fast_restart` with a new `g_gametype` restarts
  in place; that the running script then runs under the new value, as on
  CoD2 (`cod2-protocol.md` 15.4.1.3), is INFERRED. vcod spawns the map
  under the new gametype instead.
- A latched `sv_maxclients` leaves the modified byte clear
  (cod4-handshake.md 14.5). `G_InitGame` registers it again (0x80b47e6),
  which takes the value, except on a restart that keeps its persistence
  (0x80b5705..0x80b5719). VERIFIED (the instructions). So on retail a
  `fast_restart` takes it in place and the next one spawns, and a round
  restart leaves it waiting. INFERRED. vcod spawns at the first
  `fast_restart` and leaves it waiting through a round restart.
- Live, rcon `fast_restart` under a playing probe: `fastrestart`, then
  `B` and `d 1 <systeminfo>` with the new id. VERIFIED (the cycle run).
- A message whose `serverId` shares the high nibble with the running id
  is from before a `fast_restart`: nothing in it is read, and a loading
  client enters the world. One from another level runs its opening
  client commands as from the old server, then gets the gamestate again
  once it acknowledges past the last one. INFERRED
  (`SV_ExecuteClientMessage`).
- vcod reads only the opening commands of such a message: its usercmds
  are keyed to the last level's checksum feed and decode as garbage
  (reading them dropped the client with `EXE_LOSTRELIABLECOMMANDS`).
- `SV_RestartGameProgs` keeps the configstring table and the registered
  weapons; the new level's writes that change a slot go out as `d`.
  VERIFIED (the instructions, cod4-handshake.md 2.1.3). vcod hands the old
  table and weapons to the new script host, whose indexers find the same
  names in the same slots.

## 3. `map_rotate`

- `SV_MapRotate_f` is 0x816dae2. It prints `map_rotate...`, then
  `"sv_mapRotation" is:"%s"` and `"sv_mapRotationCurrent" is:"%s"`;
  refills `sv_mapRotationCurrent` from `sv_mapRotation` when it is empty
  and again when its first word reads none; sets `g_gametype` on each
  `gametype <g>` (`Setting g_gametype: %s.`, dropping `savePersist` when
  it changes); skips any other word with `Unknown keyword '%s' in
  sv_mapRotation.`; and on `map <m>` prints `Setting map: %s.` and runs
  `map <m>`. A walk that ends without a map prints one of its three
  `... - forcing map_restart.` lines and calls `SV_MapRestart(1)`
  (0x816c306), a `fast_restart`. VERIFIED (the code and every string).
  The walk and the strings are CoD2's (`cod2-map-cycle.md` 1.3); vcod
  runs `crate::engine::rotation`'s.
- The intermission writes the team scores as configstrings: 0x80a4cd6 and
  0x80a706d print `level.teamScores` (0x836f8c0, 0x836f8c4) with `%i` into
  slots 4 and 5. The client stores them as axis's and allies' score
  (`iw3mp.exe` 0x44afa0..0x44afc6, 0x79dbe8 and 0x79dbec), the words `G` and
  `H` write. VERIFIED (the instructions; `d 4 0` and `d 5 0` live with the
  commands that start the intermission). vcod writes neither; its `G` and `H` carry the
  same scores.
- The stock script's intermission ends in `exitLevel(false)`
  (`_globallogic.gsc` `endGame`, 30 s past the intermission's start at
  `scr_intermission_time` 30), which queues `map_rotate`. INFERRED (the
  script).
- On ours a one-minute `war` match ends, rotates to the next map (or,
  with a rotation naming no map, restarts in place), and both players
  hurt each other again there. VERIFIED
  (`cod4_ranked_match_ends_with_the_scoreboard_and_rotates` and
  `cod4_damage_survives_the_time_limit_restarted`).
- `default_mp.cfg` (in `localized_english_iw00.iwd`) execs
  `server_map.cfg` (in `iw_00.iwd`), which sets `sv_mapRotation` to 15
  stock maps (`map mp_backlot map mp_bloc ...`, no `gametype`), so a
  server with no rotation of its own rotates through them under its
  gametype. VERIFIED (the iwds). vcod-server runs the same config.

## 4. The votes

`Cmd_CallVote_f` (0x80adbf2), `Cmd_Vote_f` (0x80ada2a) and `CheckVote`
(0x80b423a) are CoD2's (`cod2-protocol.md` 3.4.2): `g_oldVoting` (the
dvar at 0x84bc36c, its name VERIFIED in the binary) picks the engine
vote or the script's notifies (0x80bf8b0, 0x80bf87e), as on CoD2. The
engine vote differs from CoD2's in three ways (code and strings at
0x8219321..0x8219b7b):

- A call needs two clients connected (`level.numConnectedClients < 2`
  answers `GAME_VOTINGNOTENOUGHPLAYERS`), tested right after
  `g_allowVote` under either `g_oldVoting`. Then, under the engine vote,
  a running vote, `voteCount > 2` (`GAME_MAXVOTESCALLED`) and a
  spectator caller are refused, in that order. VERIFIED. That nothing
  writes the count is INFERRED.
- The `map` and `typemap` kinds test the map only when the dvar at
  0x88a53f0 is 0. VERIFIED. That dvar is `useFastFile` (the fast file
  test), on in every 1.7 build, so any map name passes the call and a bad
  one fails at the `map` command. INFERRED. That the call passes is
  VERIFIED live: `callvote map mp_nosuch` started the vote and set slot 14
  to `GAME_VOTE_MAP\x15mp_nosuch`. vcod refuses a name no zone
  file answers to, and one that is not `mp_...` or ends in `_load`, with
  CoD2's `e "\x15the server doesn't have that map"`
  (`Install::has_mp_map`): `map` on a zone without a map ends the level.
  Its `map` command loads the zone before it gives the running level up,
  and prints `Can't find map "<map>".` when that fails, as it does for a
  single-player map's.
- Configstring 13 is `%i %i`, the vote's end in `level.time` and
  `sv_serverId`; 14 the display string, 15 and 16 the counts. VERIFIED.

The verdict at the end is CoD2's: `yes > no + ceil((voters - yes - no) *
g_voteAbstainWeight)` (the `frndint` under rounding control 10b at
0x80b42a8, then a truncating `fistp`). While it runs, a majority of
`voters / 2 + 1` passes and a `no` count past `voters - majority` fails
it. VERIFIED.

The kinds and their commands (`map_restart` runs `fast_restart`,
`map_rotate`, `map %s`, `g_gametype %s; map_restart`, the three `typemap`
forms, `clientkick "%d"` and `tempBanClient "%d"`), the display strings
(`GAME_VOTE_MAPRESTART`, `GAME_VOTE_NEXTMAP`, `GAME_VOTE_MAP\x15%s`,
`GAME_VOTE_GAMETYPE\x14%s`, `GAME_VOTE_KICK\x15(%i)%s`) and the usage
line are CoD2's. VERIFIED (the strings). The gametypes are
`maps/mp/gametypes/_gametypes.txt`'s, each named by the first token of
its `<name>.txt`. INFERRED (`Scr_ParseGameTypeList_FastFile`).
`ClientCommand` takes only `say`, `say_team` and `score` while the
client's `pm_type` is `PM_INTERMISSION`. INFERRED.

`tempBanClient` and `tempBanUser` drop with `EXE_PLAYERKICKED`, print
`%s (guid "%s") was kicked for cheating` and hold the GUID out for
`sv_kickBanTime` seconds (300) with `You are temporarily banned from this
server`. The strings are VERIFIED. Where 1.7 tests the ban is not read;
vcod tests it at the connect (`Cod4Game::temp_bans`). INFERRED
(`SV_BanGuidBriefly`, `SV_IsTempBannedGuid`).

On ours a `map_restart` vote that the second client's yes passes sends
`GAME_VOTEPASSED` and restarts 3 s on, and a `map` vote spawns the map
with both back in. VERIFIED (`cod4::vote_tests`).

## 5. A team and a class answer in one packet

The team menu's answer and the class menu's in one client message lose
the class: the player stays on the team as a spectator and never spawns.
Seen live on a first join (`mr 16 8 axis` and `mr 16 15 assault_mp,0` in
one packet), back from the spectators (`allies` and `specops_mp,0`) and
on a team swap (`axis` and `sniper_mp,0`). VERIFIED (the menus run;
`play-1.7-menus-together.txt` holds the second and third).

The team answer's notify moves `_menus.gsc`'s `onMenuResponse` thread
into the time array for the next thread pass, so the class answer, read
in the same message, finds no thread waiting on `menuresponse`. INFERRED
(`VM_Notify`; threads run only from `G_RunFrame`). Ours does the same
(`cod4_a_class_answered_with_the_team_is_lost`). A client clicking the
two menus sends them apart.

## 6. The client

- `CL_ConnectionlessPacket` answers `loadingnewmap` by closing the menus
  and re-sending its stats, `requeststats` by starting `CA_SENDINGSTATS`
  unless already sending, and `fastrestart` by marking the server as
  restarting. INFERRED.
- On retail the probe took the new gamestate after `map mp_backlot`. VERIFIED
  (the cycle run).
- A gamestate naming another map makes vcod load it as the start-up does
  (`cod4_fly::load` over the gamestate's models and weapons) and start
  the level's prediction, event rings and menus over; one for the same
  map keeps the world as long as it names no model or weapon the level was
  not loaded with. A gametype that precaches others (dom's flags, sd's
  bomb) loads the map again, the zones out of the cache. VERIFIED on ours
  (`cod4_live_map_change_names_the_new_map_and_spawns_there`,
  `cod4_live_a_new_gametype_loads_the_same_map_again`). How the
  drawn map looks across the change is pending a hand check.
- Every new gamestate, and an `n` or a `B`, ends the round's effects, marks
  and sounds (cod4-world.md 13.7).
- The zones, the world and the level's search path load on a worker
  (`cod4_loading::Loader::start_map`) while the window draws the loading
  screen over the new map's levelshot and load bar; the world's GPU state
  and the prewarm wait for it on the window's thread. As when the window's
  thread loaded the map, the session is not read until the load lands:
  what it sends after the gamestate goes out in the same order, once the
  map is in. VERIFIED on ours
  (`cod4_map_change_loads_off_the_window_thread`). 1.7 loads zones on a
  database thread too (cod4-client-perf.md 34).
- Any new gamestate also starts the HUD's level state over, as the cgame
  restart does: the last level's `d` strings, scores, message windows,
  centre print, compass pings, damage overlay and hints go. VERIFIED on
  ours (`cod4_hud::tests::a_new_gamestate_drops_the_last_levels_d_strings`).

### 6.1 What the cgame keeps over a new level

`CG_Init` (0x43fad0, called at 0x45c008) starts with nine `memset`s to 0,
0x43faec to 0x43fba8. VERIFIED (the instructions). What vcod keeps from
frame to frame, against them:

| State | On 1.7 | Label |
|---|---|---|
| The shellshock: its end sound's time 0x79e814, the kick 0x79e818 | zero, in `cg`'s 0xfe7f0 bytes from 0x74e338 (0x43faff) | VERIFIED |
| The crosshair's client, start and last time, 0x79e630 to 0x79e638 | zero, in the same block | VERIFIED |
| The depth of field, 0x797668 to 0x79767c | zero, then the hip's 0, 0, 5000, 5000, 6, 0 (0x43fbaf..0x43fbdc) | VERIFIED |
| The friendly names' sightings, 0x7439d0 | zero, a `memset` of their own (0x43fba8) | VERIFIED |
| The missiles' trail flags, in the entities at 0x84f2d8 | zero, 0x77000 bytes (0x43fb3d) | VERIFIED |
| The sounds a script started | every voice stops: 0x5c6220, as in `CG_MapRestart`, called at 0x44032a unless the byte 0xd5ec421 is set | INFERRED |
| The four earthquakes, 0x24 bytes each from 0x7380c0 | kept by `CG_Init`, zeroed by `CG_Respawn` (0x445fa0, the `memset` at 0x4460b8) | VERIFIED |

`CG_Respawn` runs on a level's first snapshot, and when `stats[4]` or
`clientNum` changes (0x44de56..0x44de91). VERIFIED (the instructions). So a
quake ends with a level, with a life and with a change of the player
watched. CoD2 1.3's `CG_Respawn` (Mac 0x1e3c56) clears its four slots too
(`cg` + 0x2c50c, 0x90 bytes). VERIFIED (the `memset`).

vcod holds these in `cod4_client::LevelState`, which any new gamestate
replaces, and the trail flags and the scripts' sounds in `Round`, which an
`n` or a `B` replaces too.
