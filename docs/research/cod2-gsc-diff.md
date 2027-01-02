# CoD2 1.3 gsc against CoD 1.1: builtins, fields, language, callbacks

How CoD2 1.3's gsc differs from 1.1's, and how vcod's compiler and VM
(`crates/gsc`, `cod11-gsc-language.md`, `cod11-gsc-object-model.md`) and
the server's builtin families (`crates/server/src/game/builtins/*`) run
CoD2 1.3's stock MP scripts.

Sources. `cod2_lnxded` is the retail Linux 1.3 dedicated server (md5
fefed4c4909fb7c5c13b13a003f5ccf7, version string `pc_1.3_1_1`), stripped, the
game module linked in, ET_EXEC with real pointers in `.data`. Addresses are
its own unless a claim says `mac`: the fully symbolized Mac 1.3 MP build's
i386 slice, used for names and for the compiler, whose Linux functions carry
no symbol. CoD 1.1 is `game.mp.i386.so` 1.1d (md5
de8947beb6f86fbfb46f5adfaab3d3ed) and the 1.1d `cod_lnxded`. Tools:
`tools/re/dump_cod2_gsc.py` (every table in sections 1 and 2, CoD2 only),
`tools/re/dump_builtins.py` and `dump_script_fields.py` (the 1.1 side),
`crates/gsc/examples/gsc_census.rs` (section 3.6).

The live probes in section 3 ran on retail `cod2_lnxded` on 127.0.0.1:28971
inside a network namespace with only loopback up (`unshare -rn`), because a
1.3 server at `dedicated 1` still resolves and heartbeats
`cod2master.activision.com` (VERIFIED, the console's `Sending heartbeat to
cod2master.activision.com`; the namespace refused the send). Each probe is a
gametype in the homepath's `maps/mp/gametypes/`, run with `+set developer 1
+set developer_script 1 +set g_gametype <probe> +map mp_toujane`, logging
through `logPrint`; the server warns `Could not load GameType description
file maps/mp/gametypes/<probe>.txt` and runs it anyway (VERIFIED). A compile
error ends the run with `Sys_Error: Error during initialization: script
compile error` after printing the file, line and message, which is how each
compile-time row below was read.

## 1. Builtin tables

### 1.1 Layout and lookup

- VERIFIED: `Scr_GetFunction` (0x8117cb2) walks `functions` at **0x8188040**
  (not 0x8187040, which holds unrelated 12-byte records), 145 records
  (loop bound 0x90), 12 bytes each `{name, fn, developer}`, as 1.1's.
- VERIFIED: every method record is now 12 bytes too (1.1's were 8). The four
  method tables: player 0x8158a40 (59, walked by 0x80fddac), scriptent
  0x815e3a0 (12, 0x811a1fa), generic entity 0x8188720 (59, 0x8117d50),
  hudelem 0x815a180 (18, 0x81047fe). The mac build names the first, second
  and fourth walker `Player_GetMethod`, `ScriptEnt_GetMethod` and
  `HudElem_GetMethod`; the Linux ones are matched by their table's first
  name (`giveweapon`, `moveto`, `settext`).
- VERIFIED: `Scr_GetMethod` (0x8117dea) calls the player, scriptent, generic
  and hudelem lookups in that order. INFERRED from its control flow: it calls
  all four and keeps the first non-null, and only the generic lookup writes
  the developer out-parameter. 1.1 searched player, scriptent, hudelem, then
  generic (`cod11-gsc-object-model.md` section 9); 1.5's order is CoD2's. No
  method name sits in two CoD2 tables (VERIFIED, the dump), so the order
  decides nothing for stock names.
- VERIFIED: a `developer` 1 record in CoD2: `print`, `println`, `print3d`,
  `line`, `assert`, `assertex`, `assertmsg`, `getentbynum`. 1.1 flags only
  `print`, `println`, `assert`. Every method record's third word is 0.

### 1.2 The diff against 1.1

1.1 has 106 functions and 110 methods (`dump_builtins.py`); CoD2 145 and 148.
Names compared case-folded, methods across all four tables. VERIFIED, both
dumps:

- Functions removed (1): `getweaponclassname`.
- Functions added (40): `spawnturret`, `precacheturret`, `assertex`,
  `assertmsg`, `isstring`, `bullettracepassed`, `sighttracepassed`,
  `physicstrace`, `getnorthyaw`, `int`, `issubstr`, `getsubstr`, `tolower`,
  `strtok`, `precacherumble`, `playrumbleonpos`, `playlooprumbleonpos`,
  `stopallrumbles`, `issplitscreen`, `soundexists`, `map`, `kick`, `ban`,
  `mapexists`, `isvalidgametype`, `matchend`, `allclientsprint`,
  `clientprint`, `setplayerteamrank`, `sendranks`, `endparty`,
  `setvotestring`, `setvotetime`, `setvoteyescount`, `setvotenocount`,
  `openfile`, `closefile`, `fprintln`, `freadln`, `fgetarg`.
- Methods removed (4): `allowcomplaint` (player); `lockdoor`, `unlockdoor`,
  `isdoorlocked` (generic).
- Player methods added (14): `getcurrentoffhand`, `switchtooffhand`,
  `getplayerangles`, `playerads`, `closeingamemenu`, `disableweapon`,
  `enableweapon`, `deactivatereverb`, `setchannelvolumes`,
  `deactivatechannelvolumes`, `setweaponclipammo`, `istalking`,
  `allowspectateteam`, `getguid`.
- Generic entity methods added (24): `getattachignorecollision`,
  `getammocount`, `getclanid`, `getclanname`, `getclandescription`,
  `getclanmotto`, `getclanurl`, `setstablemissile`, `playsoundasmaster`,
  `playrumble`, `playlooprumble`, `stoprumble`, `showtoplayer`,
  `setrightarc`, `setleftarc`, `settoparc`, `setbottomarc`,
  `enableaimassist`, `disableaimassist`, `updatescores`,
  `setteamfortrigger`, `clientclaimtrigger`, `clientreleasetrigger`,
  `releaseclaimedtrigger`.
- Hudelem methods added (4): `setplayernamestring`, `setmapnamestring`,
  `setgametypestring`, `setwaypoint`.
- Scriptent methods: unchanged.
- No method moved table: every CoD2 method 1.1 also has sits in the table
  1.1 had it in. No rename: the cvar builtins keep 1.1's script names
  (`getcvar`, `setcvar`, `makecvarserverinfo`) though the mac build's
  handlers are `GScr_GetDvar` and kin, and the fog pair keeps `setcullfog`
  and `setexpfog`.

### 1.3 The full CoD2 lists

Table order. `+` marks a name 1.1 lacks, `*` a `developer` 1 record.

**functions** (145): print\*, println\*, iprintln, iprintlnbold, print3d\*,
line\*, getent, getentarray, spawn, +spawnturret, +precacheturret,
spawnstruct, assert\*, +assertex\*, +assertmsg\*, isdefined, +isstring,
isalive, getcvar, getcvarint, getcvarfloat, setcvar, gettime, getentbynum\*,
getweaponmodel, getanimlength, animhasnotetrack, getbrushmodelcenter,
objective_add, objective_delete, objective_state, objective_icon,
objective_position, objective_onentity, objective_current, bullettrace,
+bullettracepassed, +sighttracepassed, +physicstrace, getmovedelta,
getangledelta, +getnorthyaw, randomint, randomfloat, randomintrange,
randomfloatrange, sin, cos, tan, asin, acos, atan, +int, distance,
distancesquared, length, lengthsquared, closer, vectordot, vectornormalize,
vectortoangles, anglestoup, anglestoright, anglestoforward, +issubstr,
+getsubstr, +tolower, +strtok, musicplay, musicstop, soundfade, ambientplay,
ambientstop, precachemodel, precacheshellshock, precacheitem, precacheshader,
precachestring, +precacherumble, loadfx, playfx, playfxontag, playloopedfx,
setcullfog, setexpfog, grenadeexplosioneffect, radiusdamage,
setplayerignoreradiusdamage, getnumparts, getpartname, earthquake,
newhudelem, newclienthudelem, newteamhudelem, resettimeout, isplayer,
isplayernumber, setwinningplayer, setwinningteam, announcement,
clientannouncement, getteamscore, setteamscore, setclientnamemode,
updateclientnames, getteamplayersalive, objective_team, logprint,
worldentnumber, obituary, positionwouldtelefrag, getstarttime, precachemenu,
precachestatusicon, precacheheadicon, map_restart, exitlevel, addtestclient,
makecvarserverinfo, setarchive, +allclientsprint, +clientprint, +mapexists,
+isvalidgametype, +matchend, +setplayerteamrank, +sendranks, +endparty,
+setvotestring, +setvotetime, +setvoteyescount, +setvotenocount, +openfile,
+closefile, +fprintln, +freadln, +fgetarg, +kick, +ban, +map,
+playrumbleonpos, +playlooprumbleonpos, +stopallrumbles, +soundexists,
+issplitscreen

**player** (59): giveweapon, takeweapon, takeallweapons, getcurrentweapon,
+getcurrentoffhand, hasweapon, switchtoweapon, +switchtooffhand,
givestartammo, givemaxammo, getfractionstartammo, getfractionmaxammo,
setorigin, setplayerangles, +getplayerangles, usebuttonpressed,
attackbuttonpressed, meleebuttonpressed, +playerads, isonground, pingplayer,
setviewmodel, getviewmodel, sayall, sayteam, showscoreboard, setspawnweapon,
dropitem, finishplayerdamage, suicide, openmenu, openmenunomouse, closemenu,
+closeingamemenu, freezecontrols, +disableweapon, +enableweapon, setreverb,
+deactivatereverb, +setchannelvolumes, +deactivatechannelvolumes,
getweaponslotweapon, setweaponslotweapon, getweaponslotammo,
setweaponslotammo, getweaponslotclipammo, setweaponslotclipammo,
+setweaponclipammo, iprintln, iprintlnbold, spawn, setentertime,
cloneplayer, setclientcvar, islookingat, playlocalsound, +istalking,
+allowspectateteam, +getguid

**scriptent** (12): moveto, movex, movey, movez, movegravity, rotateto,
rotatepitch, rotateyaw, rotateroll, rotatevelocity, solid, notsolid

**generic entity** (59): attach, detach, detachall, getattachsize,
getattachmodelname, getattachtagname, +getattachignorecollision,
+getammocount, +getclanid, +getclanname, +getclandescription, +getclanmotto,
+getclanurl, linkto, unlink, enablelinkto, getorigin, geteye, useby,
+setstablemissile, istouching, playsound, +playsoundasmaster, playloopsound,
stoploopsound, +playrumble, +playlooprumble, +stoprumble, delete, setmodel,
getnormalhealth, setnormalhealth, show, hide, +showtoplayer, setcontents,
setcursorhint, sethintstring, shellshock, stopshellshock, viewkick,
localtoworldcoords, +setrightarc, +setleftarc, +settoparc, +setbottomarc,
getentitynumber, enablegrenadetouchdamage, disablegrenadetouchdamage,
enablegrenadebounce, disablegrenadebounce, +enableaimassist,
+disableaimassist, placespawnpoint, +updatescores, +setteamfortrigger,
+clientclaimtrigger, +clientreleasetrigger, +releaseclaimedtrigger

**hudelem** (18): settext, +setplayernamestring, +setmapnamestring,
+setgametypestring, setshader, settimer, settimerup, settenthstimer,
settenthstimerup, setclock, setclockup, setvalue, +setwaypoint,
fadeovertime, scaleovertime, moveovertime, reset, destroy

### 1.4 Against vcod's builtin families

The 26 CoD2 builtins the stock MP scripts call (section 3.6's census, MP
subset) that 1.1's families lack: `assert`, `assertex`,
`print`, `line`, `int`, `vectordot`, `bullettracepassed`, `precacherumble`,
`playrumble`, `stoprumble`, `issplitscreen`, `endparty`, `sendranks`,
`setplayerteamrank`, `updatescores`, `closeingamemenu`, `getcurrentoffhand`,
`switchtooffhand`, `getplayerangles`, `setweaponclipammo`, `getammocount`,
`setnormalhealth`, `setteamfortrigger`, `clientclaimtrigger`,
`clientreleasetrigger`, `setwaypoint`. vcod answers all 26
(`builtins::cod2`, `BuiltinSet::cod2()`; 5.1, 5.2); `vectordot` is now
1.1's too (`builtins::math`, cod11-gsc-object-model.md 9.1). `print`, `line` and the
asserts sit in developer blocks or are compiled out (section 3.3); the
rumble, splitscreen, rank and party builtins are console features a PC
server answers with nothing (5.1).

### 1.5 The string, file, print and console functions

No stock script calls the file, print and console ones. Addresses are
`cod2_lnxded` 1.3's.

- VERIFIED (the instructions): `isString(v)` (0x8110cfe) tests type 2.
  `isSubStr(s, sub)` (0x81143de) is `strstr`. `getSubStr(s, start[, end])`
  (0x8114422) copies bytes `start..end`, to the string's end at most.
  `toLower(s)` (0x811452a) is C's `tolower` a byte. `strTok(s, delims)`
  (0x81145c4) splits at any byte of `delims` and drops empty runs. A result
  past 1023 bytes is `string too long`; vcod's strings stop at 8192.
- VERIFIED (the instructions): `playerADS()` (0x80fac4a) is `ps.fWeaponPosFrac`
  (`ps+0xdc`).
- VERIFIED (the instructions): `openFile(name, mode)` (0x8117120), `mode`
  `read`, `write` or `append`, opens `scriptdata/<name>` through
  `FS_FOpenFileByMode`: a write lands under `fs_homepath`'s `fs_game`. It
  answers the file's number, always 0 (one slot for writing, 0x864f988), or -1
  for a second writer, another mode or a file that does not open.
- VERIFIED (the instructions): `fPrintLn(file, text, ...)` (0x811749c) writes
  each text and a `,` (0x815d25a), no line end, and answers how many.
  `closeFile(file)` (0x81173b4) answers 1, or -1 for a file not open.
- VERIFIED (the instructions): `fReadLn(file)` (0x81175c0) goes to the next
  line, the first on its first call, and answers its field count; -1 when no
  field that is not empty follows. `fGetArg(file, n)` (0x8117778) is field `n`
  of that line, `""` past the last. Fields are `Com_Parse`'s in csv mode
  (0x80b6664): split at `,`, `"` quoting with `""` for a quote, `\r` dropped,
  and an empty field ends the line.
- VERIFIED (the instructions): `clientPrint(player, text)` (0x81170ae) and
  `allClientsPrint(text)` (0x8116d4c) send `e "<text>"`.
- VERIFIED (the instructions): `kick(n)` (0x8117022) and `ban(n)` (0x8117068)
  append `tempBanClient n` and `banClient n` to the console. `map(name[,
  savePersist])` (0x8116ab4) does nothing for a map the server lacks
  (`SV_MapExists` 0x8092302), else takes the latch `map_restart` and
  `exitLevel` share (`map already called`) and appends `map <name>`.

vcod refuses a file name that would leave `scriptdata/` (`home_file`), and
turns a `"` in a printed text into `'`, as in every reliable command.

## 2. Fields and spawn classnames

### 2.1 Entity fields

VERIFIED, `GScr_AddFieldsForEntity` (0x811ac48) over 0x815e820, 16-byte
records `{name, offset, type, setter}`, `type` the `fieldtype_t` 1.1 uses
(the mac stabs spell it `F_INT 0, F_FLOAT 1, F_LSTRING 2, F_STRING 3,
F_VECTOR 4, F_ENTITY 5, F_VECTORHACK 6, F_OBJECT 7, F_MODEL 8`): 10 fields
where 1.1 has 34.

| field | type | setter |
|---|---|---|
| classname | string | read-only |
| origin | vector | 0x8117e62 (`G_SetOrigin`, links) |
| model | model | read-only |
| spawnflags | int | read-only |
| target, targetname | string | |
| count, dmg | int | |
| health | int | `Scr_SetHealth` |
| angles | vector | 0x8117ea6 (`G_SetAngle`) |

Gone from the engine table: `speed`, `closespeed`, `message`, `teamname`,
`wait`, `random`, `light`, `duration`, `rotate`, `degrees`, `time`,
`_color`, `color`, `key`, `harc`, `varc`, `delay`, `radius`,
`missionlevel`, `start_size`, `end_size`, `shard`, `spawnitem`, `track`.
Several return as Radiant keys: CoD2's `radiant/keys.txt` (in `iw_07.iwd`,
256 lines) declares `float delay` and `int radius` among its typed keys
(VERIFIED). `GScr_AddFieldsForRadiant` (0x811ac96) passes `"radiant"` and
`"txt"` to 0x807facc, which builds `radiant/%s` for each name a listing
returns and parses it (VERIFIED, the strings at 0x815e682 and the
`sprintf`); that the listing is every `radiant/*.txt`, where 1.1 read the
one `radiant/keys.txt`, is INFERRED from that call shape (0x80a19bc, the
listing, is unnamed).

### 2.2 Client fields

VERIFIED, 0x80f84be over 0x8157ce0, 20-byte records `{name, offset, type,
setter, getter}`, 13 fields: `name` (lstring, read-only), `sessionteam`,
`sessionstate`, `maxhealth`, `score`, `deaths`, `statusicon`, `headicon`,
`headiconteam`, `spectatorclient`, `archivetime` (float), `psoffsettime`
(int, new), `pers` (object). Against 1.1: `handicap` is gone,
`psoffsettime` is new; the ids stay tagged `| 0xc000` (the walker ORs
0xffffc000 into the index, VERIFIED).

### 2.3 Hudelem fields

VERIFIED, 0x8103dca over 0x8159ee0, 28-byte records `{name, offset, type,
mask, shift, setter, getter}`, 15 fields, registered as class 1:

| field | type | offset | mask/shift |
|---|---|---|---|
| x, y, z | float | 4, 8, 12 | |
| fontscale | float | 16 | |
| font | int | 20 | |
| alignx / aligny | int | 24 | 3 << 2 / 3 << 0 |
| horzalign / vertalign | int | 28 | 7 << 3 / 7 << 0 |
| color, alpha | int | 32 | |
| label | int | 48 | |
| sort | float | 120 | |
| foreground | int | 124 | |
| archived | int | 136 | |

Against 1.1 (11 fields, 20-byte records): `x` and `y` turn from int to float,
`z`, `horzalign`, `vertalign` and `foreground` are new, and the align pairs
pack into bitfields of one word. The `font`, align and `color`/`alpha`
fields have getters and setters (string names in, INFERRED from 1.1's
equivalents; the CoD2 handlers are unread).

### 2.4 Spawn classnames

VERIFIED, `G_CallSpawn`'s loop over 0x8188a00 (8-byte `{name, fn}`, null
ended), 21 classnames: `info_null`, `info_notnull`, `func_group`,
`trigger_multiple`, `trigger_radius`, `trigger_disk`, `trigger_hurt`,
`trigger_once`, `light`, `misc_model`, `misc_mg42`, `misc_turret`, `corona`,
`trigger_use`, `trigger_use_touch`, `trigger_damage`, `trigger_lookat`,
`script_brushmodel`, `script_model`, `script_origin`, `script_struct`.
Against 1.1's 27: `func_bobbing`, `func_door`, `func_door_rotating`,
`func_pendulum`, `func_rotating`, `func_static`, `misc_spawner`,
`misc_teleporter_dest`, `mp_target_location` and `target_location` are gone;
`script_struct`, `trigger_disk`, `trigger_radius` and `trigger_use_touch`
are new. INFERRED, `G_CallSpawn`'s control flow: an item classname still
goes to `G_GetItemForClassname` before this table.

`script_struct` (0x811ee50) builds no entity: the load runs
`codescripts/struct::initstructs` (`level.struct = []`) and each
`script_struct` calls `codescripts/struct::createstruct`, which appends a
`spawnstruct()` to `level.struct` and returns it; 0x811a828 then writes the
map entity's keys onto that struct (VERIFIED, the handles at 0x884e7b0 and
0x884e7b4 bound in 0x811041e, the `createstruct` call at 0x811a828, and
`codescripts/struct.gsc` in the stock iwds; the key copy is INFERRED from
0x811a828's loop over the parsed spawn pairs).

## 3. Language and compiler

The compiler is a yacc parser over a flex lexer; the keywords live in the
flex DFA tables, so there is no keyword string table to dump (VERIFIED: no
`waittillframeend`, `waittill` or `endon` string in the binary). The
statement and expression node kinds are read off the mac `EmitStatement`
(mac 0x971e2) and its callees instead.

### 3.1 `#include`

- VERIFIED, 1.1d's `cod_lnxded` has none of the strings `Duplicate
  #include` or `function '%s' already defined in '%s'`; CoD2 has both
  (0x8144445, 0x8143be0). `%s recursively included`, in both, belongs to
  the menu preprocessor (INFERRED: its CoD2 user, 0x804aa0e, sits among the
  `PC_*` source functions beside `SourceError`).
- VERIFIED, probe `probe_c2b`: `#include maps\mp\gametypes\_c2one;` makes
  `_c2one`'s functions callable unqualified (`one_fn()` returned
  `one+two`, its own call into a file it includes working inside it).
- VERIFIED, `probe_c2c`: inclusion is not transitive. The probe includes
  `_c2one`, which includes `_c2two`; calling `two_fn()` from the probe is
  `unknown function`, a compile error.
- VERIFIED, `probe_c2b`: a builtin beats an included function of the same
  name. `_c2one` defines `getcvar(a)`; the probe's unqualified
  `getcvar("sv_hostname")` returned the cvar (`CoD2Host`), and
  `maps\mp\gametypes\_c2one::getcvar("x")` the script's string.
- VERIFIED, `probe_c2e`: a function defined in the same file beats a
  builtin: a local `getcvar(a)` answered the unqualified call. The mac
  `EmitCall` (mac 0x9575c) tries the builtin table only when the name is
  absent from the file's own function object (INFERRED, control flow).
- VERIFIED, `probe_c2d`: a local function with the name of an included one
  is a compile error, `function 'one_fn' already defined in
  'maps/mp/gametypes/probe_c2d.gsc'`, reported at the `#include` line.
- INFERRED, the include pass in `ScriptCompile` (Linux 0x8075a26, the one
  function holding `Duplicate #include`; mac 0x9a0ca): includes are 12-byte
  records `{u16 canonical name, u8 first, int source position}`; after the
  file's own functions are emitted each included file is loaded through
  `Scr_LoadScript`, a second include of the same file in one script is
  `Duplicate #include`, and each function the included file defines is
  bound into the including file through `SpecifyThreadPosition` (0x80711ce)
  and `LinkThread`, which is where the duplicate-name error comes from.
- Stock use: 243 `#include` lines in 159 of the 622 scripts; in MP 4 files
  (`maps/mp/_createfx.gsc`, `_fx.gsc`, `_shutter.gsc`,
  `gametypes/_weapons.gsc`), all `#include maps\mp\_utility;` (VERIFIED,
  grep). The MP functions reached only through it: `abs`,
  `array_levelthread`, `exploder`, `vectorscale`.
- VERIFIED, `compile::tests` and `load::tests` (`a_cod2_include_*`,
  `an_include_imports_*`, `a_builtin_beats_*`): under `Dialect::Cod2` the
  lexer makes `#include` a directive and
  `compile::compile_file_with` resolves an unqualified call against the
  file's own functions, then the host's builtin table
  (`CompileOptions::is_builtin`, `Loader::set_builtins`), then the
  included files' functions, reading each included file's names through
  `CompileOptions::include_funcs`. A bare `::name` pointer resolves
  local first, then included, never to a builtin (INFERRED: unprobed on
  retail). Two includes that define one name are refused with the
  local-duplicate message (INFERRED from `LinkThread` being the one
  check; no stock script does it). `Loader` loads every included file
  whether or not anything calls into it, as the include pass does.

### 3.2 `waittillframeend`

- VERIFIED: statement node 0x39 compiles to opcode 0x4d through Linux
  0x8072858 (mac `EmitStatement` case 0x39), which writes no operand.
- INFERRED, the mac `VM_Execute` (mac 0x8393a), op 0x4d: the thread's stack
  is archived and appended with `GetNewObjectVariableReverse` to the list of
  threads due at the current time, where `wait` (the op with `negative wait
  is not allowed`) uses `GetNewObjectVariable` at now plus the wait. A
  frame-end waiter therefore runs after every `wait 0` due that frame and in
  the order the waits were reached.
- VERIFIED, probe `probe_c2a` at `getTime()` 1200: `main` starts, in order,
  `fe1` (`waittillframeend`), `w0a` (`wait 0`), `fe2`, a `w05` (`wait
  0.05`), a `waiter` on `level waittill("go")`, `w0b`; notifies `go`; then
  itself reaches `waittillframeend`. Logged order: `waiter_woke`, `w0b_end`,
  `w0a_end`, `fe1_end`, `fe2_end`, `main_after_fe`, `waiter_fe`, then the
  two threads `fe1` and `fe2` started after waking (each one more
  `waittillframeend`), all at 1200; `w05` at 1250, after `main`'s own
  `wait 0.05`. So `wait 0` resumes newest first in the frame it was reached
  (as 1.1, `cod11-gsc-language.md` section 9), frame-end waiters resume
  oldest first after them, and a frame-end wait reached while the frame-end
  list runs still runs that frame.
- Stock MP use: 12 sites, in all five gametypes (`ctf`, `dm`, `hq`, `sd`,
  `tdm`) (VERIFIED, grep).
- VERIFIED, probe `probe_c2n` (`fe1` and `fe2` each reach
  `waittillframeend`, then `fe1` takes a `wait 0`): logged `fe1_end`,
  `fe1_w0_end`, `fe2_end`. A `wait 0` reached off the frame-end list
  resumes ahead of the frame-end waiters still queued, as the head-insert
  model predicts.
- VERIFIED, a 1.1d probe on `cod_lnxded` (the c2a shape cut to `fe`, `w0`
  and `main` each reaching `waittillframeend;`): `******* script compile
  error *******` / `bad syntax`, the marker under the `;`. `x = 1; x;` on
  its own line gives the same `bad syntax`, so 1.1d has no
  `waittillframeend` keyword and a bare local is no statement there.
  INFERRED, 1.1d `VM_Execute` (0x80a45f0 and its twin at 0x80c8634):
  each has two calls to the thread-archive function 0x80a9224, under the
  `wait` case (0x24) and the `waittill` cases (0x4f, 0x50), where CoD2's
  has three (op 0x4d's the third); the 1.1d switch runs ops 0..0x59, CoD2's
  0..0x86.
- VERIFIED, the tests named here: under `Dialect::Cod2`
  `waittillframeend` is a keyword compiling to
  `Op::WaitTillFrameEnd`; the scheduler parks the thread as
  `ThreadState::FrameEnd(now)`, picked after every thread due at that
  clock reading and oldest first (`sched::Turn`), so the c2a and c2n
  orders replay (`sched::tests::waittillframeend_runs_behind_the_frame_s_wait_0s`,
  `a_wait_0_inside_the_frame_end_list_runs_before_the_rest_of_it`). No
  host hook is needed. Under `Dialect::Cod1` vcod still parses the line as
  an expression statement reading a local of that name (`LoadLocal, Pop`),
  where 1.1d refuses it and any bare local as `bad syntax`; no stock 1.1
  script has one, so the divergence is kept (`cod11-gsc-language.md`
  section 10).

### 3.2.1 Notify wake order

- VERIFIED live (cod2-protocol.md 15.5): a notify resumes its waiters
  newest `waittill` first, where 1.1 resumes them in start order. The
  stock `connecting` waiters show it on retail's first two connects.
  INFERRED: the waiters sit on a list the newest `waittill` heads. vcod:
  `VmProfile::newest_waiter_first`, on in `VmProfile::COD2`.

### 3.2.2 Writing undefined into an array

- VERIFIED live (`probe_array_undef`, `probe_undef_into_unset`,
  `probe_undef_call_into_unset` on `cod2_lnxded` 1.3): the
  same lines as 1.1d. The literal `x[k] = undefined` removes the key and
  is fatal (`undefined is not an array`) on a never-set local; an
  undefined value from a call is stored and counted by `.size`.
  `cod11-gsc-language.md` section 9 has the measurement and vcod's ops.

### 3.3 Developer builtins and `/# #/`

- VERIFIED, `probe_c2f`: `x = getEntByNum(0);` outside a `/# #/` block is a
  compile error, `return value of developer command can not be accessed if
  not in a /# ... #/ comment` (raised in Linux 0x8070b42 and 0x8070d66). 1.1d's `cod_lnxded` carries the same rule worded `developer
  command can only be used as a statement if not in a /# ... #/ comment`
  (VERIFIED, the string).
- VERIFIED, `probe_c2g` with `developer_script 1`: a `/# #/` block runs and
  a bare `assertEx(false, "boom")` is a runtime error (`assert fail:
  boom`); with `developer_script 0` the block does not run and the same
  `assertEx` is skipped, the next statement logging. INFERRED from mac
  `EmitCall`: a developer builtin used as a statement is compiled as if
  wrapped in `/# #/`.
- INFERRED, mac `ScriptCompile`: `/#` and `#/` may also bracket whole
  function definitions at file scope (nodes 0x45, 0x46 around 0x44); such
  functions are compiled only under `developer_script`, and a normal
  function that calls one is `normal script cannot reference a function in
  a /# ... #/ comment`. `#using_animtree` inside such a block is `cannot put
  #using_animtree inside /# ... #/ comment` (Linux 0x80757fc, VERIFIED the
  string). No stock MP script brackets a function that way (VERIFIED,
  census passes without it).

### 3.4 Compile-time typing of `self`, `level`, `game`

1.1 refuses `level[k]` and `self[k]`, read or written, at compile time with
`not an array, string, or vector`, and `game.x` with `not an object`
(`cod11-gsc-language.md` section 9; vcod's `Compiler::check_array`,
`check_object`). CoD2:

- VERIFIED: the string `not an array, string, or vector` is absent from
  `cod2_lnxded`.
- VERIFIED, `probe_c2a`: `arr thread selfidx()` with `selfidx()` reading
  `self.size` and `self[1]` logs `2 one`: a bracket read on `self`
  compiles and works when `self` is an array.
- VERIFIED, `probe_c2m`: `level["k"]` read compiles and fails at run time,
  `struct is not an array`.
- VERIFIED, `probe_c2k` and `probe_c2m`: `level["k"] = "v"` and
  `self[0] = "written"` are compile errors, `not an lvalue` (Linux
  0x8072352, 0x80721e8, 0x80725ce).
- VERIFIED, `probe_c2i`: `game.x = 1` is still `not an object` (Linux
  0x8071772, 0x80723da, 0x80724b2). The mac object emitter
  (`EmitPrimitiveExpressionFieldObject`, mac 0x96ad2) accepts three keyword
  nodes (0x20, 0x22, 0x24; opcodes 0x26, 0xd, 0xe), a variable, a call and
  a parenthesised one of those, and nothing else (VERIFIED, the switch).

Stock SP scripts read `self[i]` (`maps/_tankai.gsc:49`, `maps/toujane.gsc`,
`maps/toujane_ride.gsc`). vcod under `Dialect::Cod2` compiles a bracket
read on `self`, `level` and `anim` and refuses the write as `not an
lvalue` (`Compiler::check_index_write`); `Dialect::Cod1` keeps 1.1's
refusal of both (VERIFIED,
`compile::tests::cod2_reads_self_and_level_by_index_but_refuses_the_write`).

### 3.5 Other compiler changes

- VERIFIED, `probe_c2h` and `probe_c2l`: reading a local that is not
  assigned on every path to the read is a compile error, `uninitialised
  variable 'y'` (the local assigned under one `if` arm) and the same for a
  local never assigned (`isDefined(x)`), from `Scr_FindLocalVarIndex`
  (0x806e9b2). Assigned in both arms of an `if`/`else` it compiles
  (`probe_c2m`). 1.1d has no such string (VERIFIED); there an unassigned
  local reads undefined. VERIFIED, `compile::tests::cod2_refuses_*` and
  `definite_assignment_*`: vcod under `Dialect::Cod2` runs a forward
  definite-assignment pass (`crates/gsc/src/definite.rs`): sets meet at
  joins, a loop body is checked against its entry set, a constant-true
  loop leaves only by `break`, code past `return`, `break` or `continue`
  reads nothing, `waittill`'s binds assign, and `x[i] = v` assigns the
  `x` it creates (`probe_autoviv`). How retail's pass treats loops and
  constant conditions is not established; the stock corpus passes vcod's
  (3.6).
- VERIFIED, `probe_c2a`: `x = thread retfn();` compiles, and `x` is
  undefined though `retfn` returns 5 after a wait. VERIFIED live
  (retail 1.3, a `dm.gsc` that stored each result in a dvar
  read back over rcon): a thread that returns before it suspends hands its
  value over, `r = thread f()` with `f() { return 7; }` read 7 and a
  `spawnstruct()` return its field; with a `wait 0.05` first it read
  undefined. Stock `_fx::soundfx` writes `ent.delay` on such a return
  (`createfx_showOrigin`'s struct); without the return a script error
  there ends mp_burgundy's level script. vcod: `VmProfile::thread_returns`,
  on for CoD2. VERIFIED,
  `compile::tests::cod2_assigns_a_thread_call_s_undefined`: vcod under
  `Dialect::Cod2` parses a receiverless `thread` call as an assignment's
  right side; a threaded call pushes undefined. Under `Dialect::Cod1` it
  stays a parse error (`expected an expression, found Thread`).
- VERIFIED live: no casts. `(int)x` and the like are `bad syntax`, `(int)` is
  a variable in parentheses; `int()` is a builtin. A statement before the
  first label of a `switch` is `missing case statement`. Both, and what CoD2
  takes as CoD1 does: cod11-gsc-language.md 4.1.
- VERIFIED, compiler and VM error strings only one side carries (each
  binary's `strings`, filtered to those messages): CoD2 adds `uninitialised variable '%s'`, `unreachable code`,
  `conditional expression cannot be always false`, `not an lvalue`, `not an
  entity`, `self field in assignment expression not currently supported`,
  `self field can only be used in the script debugger`, `$ can only be used
  in the script debugger`, `bad expression`, `type %s is not a float`,
  `missing case statement`, `/# has no matching #/`, `#/ has no matching
  /#`, `VALUE_STACK_SIZE exceeded`, and the `#include` pair; 1.1d's
  `waittill not allowed in /# ... #/ comment (call as a thread to fix)`,
  `waittill not allowed in developer script` and `waittillmatch not allowed
  in developer script` are gone, as are its `cannot cast %s to ...` family.
  Which of these a stock script can reach is not established.
- VERIFIED, the trace probe on the live server (`cod2-d3dbsp-format.md`,
  "The trace A/B"): `==` between floats has a tolerance, `0.00000001 == 0`
  true and `0.000001 == 0` false, and a float becomes a string through
  `%g` (0x08079e74), so a probe that needs a float's last bits prints them
  as an integer built by exact halvings and doublings.
- VERIFIED, `SL_GetStringForVector` (lnxded 0x8079f00, Mac's same
  string): a vector becomes a string as `(%g, %g, %g)`, where 1.1 prints
  two decimals; the combat captures' `PROBE` lines read `(1936, 1783,
  65)` and `(1928.99, 1766.65, 120.048)` (cod2-combat.md 9). vcod:
  `Interner::vectors_g`, set for a CoD2 level.
- VERIFIED, `Scr_EvalDivide` (Mac 0x9012c): two ints divide as floats
  (`(float)a / (float)b`, the result a float), where 1.1 truncates to an
  int; a zero divisor is the divide-by-zero error either way. The killed
  gunner capture's `wait 1500 / 1000` waited 1.5 s on retail
  (cod2-turrets.md 14). vcod: `Op::DivFloat`, which the compiler emits
  for `/` and `/=` under `Dialect::Cod2`.
- VERIFIED (the instructions), lnxded 0x807dd52: `<` casts the pair
  through 0x807d7aa, then compares two ints (type 6) with `cmp`/`setl`
  and two floats (type 5) with `fucompp`; `>` at 0x807de00 has the same
  shape with `setg`/`seta`. Two ints order exactly past 2^24, as on 1.1
  (cod11-gsc-language.md 9, "Ordering").
- VERIFIED (the instructions), `Scr_EvalEquality` (Mac 0x9084a, lnxded
  0x807dac0): two numbers are equal when `|a - b| < 1e-6` with the
  difference stored as a float first, as on 1.5b and UO, where 1.1d keeps
  it at 80 bits; `!=` is its negation (Mac 0x90a70, lnxded 0x807dd26).
  VERIFIED live, `probe_eq_tol` on `cod2_lnxded` 1.3. Addresses, the
  capture and vcod's `NumberEq::Stored`: cod11-gsc-object-model.md 9.3.1.
  So `!=` is true on a NaN, where 1.1d's, 1.5b's and UO's is false
  (VERIFIED live, `probe_nan`; the same section, with `switch` on a
  float, fatal here at `developer 1`).
- VERIFIED live: `==` and `!=` take no string beside a number and no
  array at all (cod11-gsc-language.md 9.1.4).
- VERIFIED, `Scr_EvalMultiply` (lnxded 0x807e290): `*` takes two numbers
  only, an int promoted to a float beside a float (0x807d7aa); a vector
  operand is `pair '(1, 0, -0)' and '200' has unmatching types 'vector'
  and 'int'`, which stopped retail's server live (cod2-protocol.md 16.8).
  vcod: `Op::MulNumber` under `Dialect::Cod2`; CoD1's VM scales.
- VERIFIED live: a string literal running over a line break is a compile
  error, `bad token '"'` at the opening quote (cod2-protocol.md 16.8).
  vcod's lexer refuses it under `Dialect::Cod2` only.
- VERIFIED live (cod2-protocol.md 16.8): a thread an `endon` ends while
  it sits under a `thread` call whose new thread notifies runs no further
  instruction; stock tdm's killed callback never logs its `K;` line at
  the score limit. vcod: `VmProfile::kill_mid_step`, on for a CoD2 level;
  1.1's VM runs such a thread on (cod11-gsc-language.md section 10).
- VERIFIED: `#using_animtree("...")` and `#animtree` keep 1.1's spelling (200
  and 62 uses in the stock iwds); `animtrees/%s.atr`, `#using_animtree was
  not specified` and `type %s is not an animtree` are in the binary.

### 3.6 The stock corpus through vcod's compiler

`gsc_census` over every `.gsc` the stock iwds hold (622 after later iwds
override earlier ones: `iw_07`, `iw_08`, `iw_13`, `iw_15`), under 1.1's
grammar (`Dialect::Cod1`). MP
subset: `maps/mp/**`, `codescripts/`, `mptype/`, `character/mp_*`,
`xmodelalias/mp_*`, 131 files. VERIFIED, the run:

| failure | all | MP | first site |
|---|---:|---:|---|
| `unknown directive '#include'` (parse) | 159 | 4 | `maps/mp/gametypes/_weapons.gsc:1` |
| `self[i]` read, `not an array, string, or vector` | 3 | 0 | `maps/_tankai.gsc:49` |
| `x = thread f()`, `found Thread` | 1 | 0 | `maps/silotown_assault.gsc:3233` |
| retail rejects it too (`bad syntax`) | 2 | 0 | `animscripts/traverse/stairs_down.gsc:20`, `stairs_up.gsc:29` |

With every `#include` line blanked the other 616 compile (6648 functions)
and pass `stack_depth`. The two `stairs_*` scripts are broken in the
shipped data: retail's compiler stops on them with `bad syntax` when a
gametype references them (VERIFIED, probes `probe_c2_stairs_down` and
`_up`). Silent miscompiles the census cannot see, under 1.1's grammar:
`waittillframeend` (3.2), and any read of an unassigned local (3.5);
`Dialect::Cod2` handles both (below).

The same 622 files through `DIALECT=cod2 gsc_census` with `BUILTINS` set to
CoD2's 290 builtin names (section 1.3) (VERIFIED, the run): 620
compile (7067 functions) and pass `stack_depth`, all 131 MP files among
them; the two failures are the `stairs_*` pair above. No MP call is left
unresolved (`UNKNOWN` lines: none in MP), so `abs`, `array_levelthread`,
`exploder` and `vectorscale` reach `maps/mp/_utility`. The SP files'
`UNKNOWN` lines are SP builtins (`getnode`, `getaiarray`, `setgoalnode`,
...) the MP table lacks. No stock script trips vcod's definite-assignment
pass or the `not an lvalue` rule.

### 3.7 VM limits: the call stack, the loop check, string length

Read off `cod2_lnxded` 1.3's disassembly (`objdump -d`; addresses are the
binary's own).

- VERIFIED: every script-call arm of the op loop (0x8081128, 0x8081194,
  0x8081231, 0x80812ac, 0x808133c, 0x80813d7, 0x808149b, 0x8081545) does
  `cmpl $0x1e,0x83d8a88` and on `jg` pushes 0x8145000, `script stack
  overflow (too many embedded function calls)`, to the error call at
  0x80853fc.
- VERIFIED: 0x83d8a88 is incremented at 0x80820ec, 0x8082c1e and
  0x8082c80, each beside `addl $0x18,0x83d8a8c`, and decremented at
  0x8080203, 0x80802a7, 0x80821c0, 0x8082b34 and 0x8082b94. The init at
  0x807fe8a stores 0 into 0x83d8a88, 0x83d8aa0 into 0x83d8a8c and 0x83d8da0
  into 0x83d8a90.
- INFERRED, from the init and the stride: 0x83d8a88 counts the frames in
  flight on one 0x18-byte frame stack of 32 entries (0x83d8aa0 to
  0x83d8da0), and a call is refused once 31 are in use. The increments at
  0x8082c1e and 0x8082c80 sit at a thread's entry, so a thread a running
  one starts with `thread` counts its spawner's frames too.
- VERIFIED: the loop check at 0x8081759 calls 0x80d5d98, subtracts
  0x83dce9c and compares against 0x9c3; past it, the warning 0x8145060
  (`script runtime warning: potential infinite loop in script.`) when
  0x83dce94 is set, the error 0x81450a0 (`script runtime error: potential
  infinite loop in script - killing thread.`) when 0x83d8a95 is clear.
  0x8085628 stores 0x80d5d98's answer into 0x83dce9c and is called at
  0x8080f83, 0x80817ce, 0x8081808 and 0x8082d7a among others. INFERRED:
  0x80d5d98 is the millisecond clock, so the check is 2.5 s of wall time
  since the run last resumed, as 1.1's (cod11-gsc-language.md, "The script
  clock").
- VERIFIED: `string too long` (0x815c0ee) is pushed only from one
  function's 0x3ff-byte copy loop (0x81144a9..0x81146e3). INFERRED: that
  function is a builtin copying a substring, not the VM's `+`; no length
  limit on a concatenated string was found.

vcod (all three games):

- A call or a `thread` call with 31 frames in flight, the thread's own and
  those of every thread under it on the native stack, ends the thread with
  `ErrorKind::StackOverflow` (`interp::MAX_FRAMES`). Stock scripts reach 12,
  every CoD4 map's load included.
- A step's instruction budget (`Vm::budget`, 1,000,000) covers the threads
  it spawns and runs mid-step: each draws on what its spawner has left and
  hands back what it did not use. The heaviest stock step, a CoD4 map's
  load with the threads it starts, runs 394,000. A pass stops taking steps
  past `MAX_PASS_INSTRUCTIONS` (10,000,000; the heaviest stock pass runs
  1.43 million) or `MAX_THREADS_PER_FRAME`. Every thread still due then
  turns runnable and the next pass runs those first, in the order this one
  would have picked them (`Vm::deferred`), so a `wait 0` spin cannot
  starve the other threads due beside it; the clock moves on to
  `level.time` as usual. The log names the file, function and line of the
  thread stepped last (`ErrorKind::PassCap`), once and then as a count
  every 10 s. Retail has neither ceiling; a count, not wall time, keeps the replays deterministic.
- A concatenation past 8192 bytes is a script error (`string too long`,
  `interp::MAX_STRING_LEN`); stock scripts build at most 138.
- Retail counts references and frees a variable at zero (INFERRED,
  cod4-gsc.md 10); vcod sweeps instead. At the end of a frame, once as
  many objects as the last sweep kept (and at least 16,384) have been
  allocated since, `Vm::collect` marks what the threads' locals and stacks, their endon and `waittill`
  targets, `level`, `game`, `anim` and the host (`Host::roots`: each
  object's script struct and engine fields, the queued notifies) reach, and
  frees the rest for the next allocations (`Heap::collect`), the built
  strings too (below). The level is
  still capped: past 8,000,000 variables (every struct and array the last
  sweep kept or allocated since, with their fields and elements,
  `Heap::vars`, plus eight a live thread; `interp::MAX_VARIABLES`) or 256
  MiB of interned strings (`MAX_STRING_BYTES`, on `Interner::memory`'s
  count: four copies of the text and 256 bytes a string), the op that
  allocates ends its thread with `ErrorKind::TooManyVariables`. At half of
  either the log warns once, with both counts and the line that allocated.
  Retail's counterpart is its
  fixed pool's terminal `exceeded maximum number of script variables`
  (cod11-gsc-language.md, "Runtime errors below developer 1"). Measured
  on vcod-server before the sweep, CoD4 `war` on mp_crash with 12 shooting
  bots, one 5.8-minute round: 97,340 variables (37,788 arrays, 3,616
  structs), 852 threads at most, 379,460 bytes of strings: about 8 hours
  to the ceiling for a level that never rotates. VERIFIED, vcod
  measurement 2026-11-19 (`bot_match`, `GAME=cod4`, mp_crash `war`, 12
  bots, `scr_war_timelimit` and `scr_war_scorelimit` 0, 14,400 ticks, seed
  1): without the sweep the heap ended at 80,189 array and 7,169 struct
  slots and 194,749 variables, about 6,500 arrays more a minute; with it
  the slots held at 17,135 and 2,202 from tick 7,200 on and the variables
  ran between 19,000 and 48,000. Both runs printed the same `DIGEST=1`
  line. In both runs the interner's strings grew from 159,483 bytes at
  tick 1,200 to 630,845 at 14,400, about 43 KB a minute. A script
  allocating in one step reaches the variable ceiling within seconds, since
  no sweep runs inside a frame. VERIFIED, vcod measurement 2026-12-24
  (`Vm::vars` and `Interner::memory` at every allocating op, their highest
  value a run): 278,913
  variables on CoD2 (mp_brecourt `hq`), 157,414 on CoD4 (mp_citystreets
  `koth`), 93,682 on UO (mp_uo_depot `dom`), 30,219 on 1.1 (mp_rocket
  `sd`), 18,256 on 1.5 (mp_harbor `sd`); 7.1 MB of strings and 5,188
  threads at most, both CoD4. Every stock map of 1.1, UO, CoD2 and CoD4 ran
  with 32 bots for 4,800 ticks, the fullest CoD2 and CoD4 maps with 60 bots
  for 12,000 in their other gametypes, four 1.5 maps with 32 bots for five
  minutes. A 1.1 mod that rewrites `tdm` reached 350,318.
  The resident memory of a script that leaks one kind of thing up to the
  ceiling, the same day: 1.04 GB for arrays with one string key, 630 MB for
  structs with one field, 590 MB for waiting threads, 390 MB for array
  elements under new string keys, 380 MB for arrays with one int key.
- The growth was strings built with `+`. The 7,465 atoms added after
  tick 1,200 were nearly all `_globallogic`'s `D;` and `K;` `logPrint`
  lines, the `logString` damage lines and every prefix the left-to-right
  `+` built on the way. VERIFIED, vcod measurement 2026-11-19 (the same
  run, the interner's texts dumped). So
  the sweep frees strings too, the built ones only. A concatenation takes
  a temporary atom (`Interner::intern_temp`); the compiler's atoms, and
  every one the host interns, are permanent. A temporary atom turns
  permanent the moment the host is handed it (`Interner::pin`): as a
  builtin's argument, an entity field's new value, a value or key read
  through `Cx`, or `call_now`'s result. The server keeps atoms in Rust
  structs (attachments, trigger origins, per-atom caches keyed on
  `Interner::id`), and none of them can then name a freed atom. The one
  exception is a builtin the host lists in `Host::reads_text_only`
  (GameHost: the print, log and assert names and `isDefined`, whose
  handlers only render their arguments). `Vm::collect` marks the atoms
  the walk reaches (values, array keys, field names, the events threads
  wait on or end on, and the atom owning each one's folded key), frees
  the unmarked temporary ones and reuses their numbers. It also runs once
  1 MiB of temporary text, or as much as the last sweep kept, has been
  built since (`Interner::collect_due`). Same run, 2026-11-19: the
  strings ran between 107,259 and 247,115 bytes, 141,838 at tick 8,400
  and 159,881 at 14,400, with the same `DIGEST=1` line
  (`35f679116907ed0d`). VERIFIED, vcod measurement. What still turns
  permanent there is a bounded set: dvar, tag, weapon, sound and table
  names (`precacheItem`, `toLower`, `getDvar`, `playLocalSound`, about
  4 KB). A built string's atom number is no longer its interning order,
  so `ArrayKey`'s `Str` order is not either. It stays deterministic.
  Retail frees a string at a zero `refCount` (INFERRED, cod4-gsc.md 10).

## 4. Callbacks, engine notifies, script loading

### 4.1 CodeCallbacks

VERIFIED, 0x8110286 binds five handles in
`maps/mp/gametypes/_callbacksetup`, the same five names 1.1 uses:
`CodeCallback_StartGameType`, `CodeCallback_PlayerConnect`,
`CodeCallback_PlayerDisconnect`, `CodeCallback_PlayerDamage`,
`CodeCallback_PlayerKilled`, plus `main` in `maps/mp/gametypes/<g_gametype>`;
0x811037a binds `maps/mp/<mapname>::main`, optional. Two signatures grew:

- `Scr_PlayerDamage` (0x81183b8) runs the damage callback with 10
  arguments (1.1: 9): `eInflictor, eAttacker, iDamage, iDFlags,
  sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc, timeOffset`, the last an
  int (VERIFIED, the `Scr_Add*` calls and the count 10).
- `Scr_PlayerKilled` (0x8118492) runs the killed callback with 9 (1.1: 7):
  `... sHitLoc, timeOffset, deathAnimDuration`, both ints (VERIFIED, count
  9). The stock `_callbacksetup.gsc` names the extra parameters so.
- Means of death passed as strings off 0x8187c40, 15 names (VERIFIED):
  `MOD_UNKNOWN`, `MOD_PISTOL_BULLET`, `MOD_RIFLE_BULLET`, `MOD_GRENADE`,
  `MOD_GRENADE_SPLASH`, `MOD_PROJECTILE`, `MOD_PROJECTILE_SPLASH`,
  `MOD_MELEE`, `MOD_HEAD_SHOT`, `MOD_CRUSH`, `MOD_TELEFRAG`, `MOD_FALLING`,
  `MOD_SUICIDE`, `MOD_TRIGGER_HURT`, `MOD_EXPLOSIVE`; out of range is
  `badMOD`.

`codescripts/delete::main` (bound in 0x811041e, run on an entity by
0x811ef90, which a trigger with spawnflag 0x10 and `Activate_trigger_damage`
call) and the struct pair (2.4) are the other engine-bound scripts
(VERIFIED, the bindings and the call sites).

### 4.2 Engine notifies

VERIFIED: every `Scr_Notify` in `cod2_lnxded` with a constant event name,
read off `GScr_LoadConsts` (0x81224f8, which assigns each `scr_const` slot
from `GScr_AllocString`):

| event | args | raised by |
|---|---:|---|
| `touch` | 1 | `ClientImpacts` 0x80f4ab6 (below), `Player_UseEntity` 0x8121054 |
| `trigger` | 1 or 2 | `Pickup_Ammo`, `Pickup_Weapon`, `Pickup_Health`, `G_RunFrame` (the trigger queue), `ScrCmd_UseBy`, 0x811c45c (the queue append, notifying on the spot only when 0x100 entries are queued, as 1.1's `G_Trigger`), `Player_UseEntity` |
| `damage` | 2 | `PlayerCmd_finishPlayerDamage`, `G_CheckHitTriggerDamage`, 0x811d096 |
| `death` | 0 or 1 | `player_die` 0x810175a (the attacker), `ScrCmd_Delete` |
| `movedone`, `rotatedone` | 0 | `Reached_ScriptMover` |
| `begin` | 0 | `ClientBegin` 0x80f90ae |
| `menuresponse` | 2 | 0x8100d16 (the `mr` command); `ClientDisconnect` 0x80f94ce as (`"-1"`, `"disconnect"`) |
| `binocular_enter`, `_exit`, `_fire`, `_release`, `_drop` | 0 | the client event switch in 0x80f52da, events 0xa8..0xac |
| `call_vote` | 3 | 0x8118562 |
| `vote` | 1 | `Scr_PlayerVote` 0x81185aa |

`ClientImpacts` (Mac 0x1a2556) walks the move's touch list (`pm+0x40` count,
`pm+0x44` numbers), skips a number listed earlier (0x80f4af1..0x80f4b1f) and
notifies `touch` on the client with the entity (0x80f4b7e), then on the entity
with the client (0x80f4ba7), then calls the entity's touch handler and the
client's (table 0x8187d00, 40 bytes a row, touch at +0xc). The rows with one
are 1 and 3 (`Touch_Multi`, `hurt_touch`) and 15 to 17 (items). VERIFIED (the
instructions). `ClientThink_real` calls it at 0x80f65c0, after
`G_TouchTriggers` and before the use key (0x8121314). VERIFIED. INFERRED:
no trigger or item is in the player's clip mask, so no handler runs.

New against 1.1: the binocular five, `call_vote` and `vote` (votes went to
script, with the `setvote*` builtins, where 1.1 ran them in the engine,
`cod11-votes.md`), and `menuresponse` from `ClientDisconnect` (INFERRED new:
the 1.1 side of that call is not read here). `GScr_LoadConsts`'s table
itself changed (1.1d's `GScr_LoadConsts` allocates 128 names, CoD2's 89): 1.1's
RTCW leftovers (`team_CTF_*`, `zombiespit`, `mp_team_*`, `func_door` and
more) are gone; new are the bone and tag names (`tag_flash`, `tag_weapon`,
`j_head`, `back_low`, ...), the `snd_*prio_*` names, `freelook`,
`call_vote` and `vote` (VERIFIED, both lists).

## 5. The CoD2 dialect in vcod, by size

`ScriptRuntime::load_cod2` passes `Dialect::Cod2` and
the CoD2 builtin table to the `Loader` (5.1).

1. `#include` (3.1): directive, per-file import set, non-transitive,
   local then builtin then include for an unqualified name; 4 MP files,
   every gametype through `_weapons.gsc`. `crates/gsc`.
2. `waittillframeend` (3.2): `Op::WaitTillFrameEnd`,
   `ThreadState::FrameEnd`. `crates/gsc`.
3. The 26 MP-called builtins (1.4), the 10- and 9-argument damage and
   killed callbacks (4.1), the new notifies (4.2), `script_struct` and the
   `codescripts/struct` calls, the shrunken entity field table with
   Radiant keys, the float, bit-packed hudelem fields. vcod-server, 5.1 and
   5.2.
4. The compile-time typing of `self[k]`/`level[k]` (3.4). `crates/gsc`.
5. Definite assignment and `x = thread f()` (3.5). `crates/gsc`.

### 5.1 The bootstrap in vcod-server

VERIFIED, `game::cod2_boot` (`COD2_DIR`): `ScriptRuntime::load_cod2`
takes mp_toujane's entities off `vcod_cod2::world`, compiles under
`Dialect::Cod2` with `BuiltinSet::cod2()` (section 1.3's tables) handed to
the `Loader`, and runs `dm`'s and `tdm`'s `main`, the map's `main` and
`CodeCallback_StartGameType` to their first wait with no unknown call and
no script error, then 200 empty frames with none. No name the closure
calls is left unanswered (`ScriptRuntime::unimplemented_builtins` is
empty for both).

CoD2-only handlers (`builtins::cod2`): `isSplitScreen` pushes 0
(`Scr_IsSplitscreen` 0x8117918, VERIFIED); the rumble, rank, party and
`matchEnd` builtins listed there have empty handlers (VERIFIED, each
address); `assert`, `assertEx`, `assertMsg`, `print` and `line` do
nothing, as a developer statement below `developer_script 1` (1.1, 3.3;
`GScr_line` 0x8110c02 is empty besides, VERIFIED). `precacheItem` registers
a weapon by name in first-use order, CoD2 having no fixed weapon list
(`G_FindItem` 0x80df226, `G_GetWeaponIndexForName` 0x8120dd0, VERIFIED);
its static items, item bits and model indexes are not done.

The empty handlers: `Scr_PrecacheRumble` 0x8114a36, `Scr_PlayRumbleOnPos`
0x8117906, `Scr_PlayLoopRumbleOnPos` 0x811790c, `Scr_StopAllRumbles`
0x8117912, `ScrCmd_PlayRumble` 0x8111e90, `ScrCmd_PlayLoopRumble` 0x8111e96,
`ScrCmd_StopRumble` 0x8111e9c, `GScr_MatchEnd` 0x811792c,
`GScr_SetPlayerTeamRank` 0x8117932, `GScr_SendXboxLiveRanks` 0x8117938,
`GScr_EndXboxLiveLobby` 0x811793e. VERIFIED (each address).

### 5.2 A CoD2 level in vcod-server

`game::cod2::Cod2Level` is the game half of a CoD2 level: it owns the
`ScriptRuntime` (`load_cod2_in`, which also takes the level's collision,
`game::cod2::level_world` over `vcod_cod2::collision::collision_world`),
one `vcod_cod2::pmove::PlayerState` per client, and takes the engine's
calls in order: `connect`, `begin`, `menu_response`, one `client_think`
per cmd (pmove over the level's collision, then the origin, aim, ground,
`pm_type`, offhand and view angles written back for the script, the
binocular notifies off the new events, the touch pass and the move's
`touch` notifies), one
`run_frame` per frame (threads, entity pass, the frame's spawns put on
the playerstates, `setOrigin` and `setPlayerAngles`, then
`ClientEndFrame`'s playerstate stores). CoD2's engine,
`cod2::Cod2Server`, drives it (cod2-protocol.md 14.1); CoD1's
`server.rs` never does. VERIFIED (`COD2_DIR`,
`cod2_dm_plays_two_clients_on_mp_toujane` and its `tdm` twin): two
clients connect, answer the team and weapon menus, spawn, and run 30 s on
mp_toujane with no script error at `developer 1`; the menus land at 1246,
the weapons the level named in configstring 7, each loadout's frag
grenade in the offhand.

The level runs on CoD2's tables where vcod has them:

- The configstring blocks are `vcod_cod2::net::CS_LAYOUT_118`'s (the
  host's `Cod1Wire` is `PROTOCOL_118.as_cod1_shim()`) and `Defs` is `defs::COD2`: 15
  means of death (4.1, VERIFIED), no fixed weapon list. A weapon's index
  is the order the level first named it (`GameHost::weapon_index`, which
  on CoD2 loads the weapon file and appends it; VERIFIED, 1.3).
  Configstring 7 carries the list as it grows; the live gamestate holds
  the list there (cod2-protocol.md 9), and when retail writes it is
  INFERRED. The weapon table (`WeaponTable::cod2`) parses each file as
  1.1's does.
- Fields: the ten entity fields of 2.1 keep 1.1's storage; a name CoD2
  dropped is a script field (`fields::route_entity_cod2`). The client table
  is 1.1's without `handicap`, with `psoffsettime` in `handicap`'s cell.
  The HUD table is 2.3's: float `x`/`y`, `z`, `horzalign` and `vertalign`
  (names VERIFIED off the pointer tables at 0x8187cc0 and 0x8187ce0: `subleft`,
  `left`, `center`, `right`, `fullscreen`, `noscale`, `alignto640`,
  `center_safearea`; `subtop`, `top`, `middle`, `bottom`, `fullscreen`,
  `noscale`, `alignto480`, `center_safearea`) and `foreground`. The `font`,
  `alignx` and `aligny` tables hold 1.1's names: `default`, `bigfixed`,
  `smallfixed` (0x8187c80); `left`, `center`, `right` (0x8187c8c); `top`,
  `middle`, `bottom` (0x8187c98). VERIFIED (the pointer tables). Radiant
  keys come from the paks' `radiant/keys.txt` (`fields::parse_radiant_keys`).
- Spawns (2.4): `trigger_radius` is a box `(-r, -r, 0)..(r, r, height)`
  with `svFlags` 0x21, `trigger_disk` `(-(r + 64), .., -100000)..(r + 64,
  .., 100000)` with 0x41, both `Touch_Multi` triggers with 1.1's contents
  rule (`SP_trigger_radius` 0x811c6e0, `SP_trigger_disk` 0x811c880,
  VERIFIED); a missing `radius` or `height` is retail's `Com_Error`, a
  failed load (VERIFIED, the strings).
  The contact is 5.2.0's.
  `trigger_use_touch` runs `SP_trigger_use`'s function (0x8110052 and
  0x811003e both call 0x810fe50, VERIFIED), so it registers as a `trigger_use`; its
  use rule is 5.3's. `script_struct`'s spawn function
  is `G_FreeEntity` (0x811ee50, VERIFIED); vcod keeps the block and, after the spawn
  pass, runs `InitStructs` and one `CreateStruct` per block, writing the
  keys onto the struct (typed by the Radiant list, INFERRED). mp_toujane
  spawns its ten `trigger_radius` and three `trigger_use_touch`.
  `func_bobbing`, `func_pendulum` and `misc_spawner` have no arm on CoD2.
- 1.1's rules everywhere else: `profile::COD2` sets each `HostProfile`
  rule 1.5 or UO turns on (`speed_off_maxspeed`, `maxspeed_and_squads`,
  the vote's, `missiles.falls` and the rest) to 1.1's value.

The fourteen builtins later frames call, and what else a joining client
reached, each row read off its handler (VERIFIED):

| builtin | handler | behaviour |
|---|---|---|
| `bulletTracePassed(a, b, chars, ignore)` | `Scr_BulletTracePassed` 0x8113a4a | `G_LocationalTracePassed`, mask 0x2802831 or 0x802831 without characters. Its trace is 0x809dbbe (through 0x810a622), not `bulletTrace`'s 0x809d884 (cod2-combat.md 9.3) |
| `closeInGameMenu()` | `PlayerCmd_CloseInGameMenu` 0x80fbed2 | reliable `K` |
| `getAmmoCount(w)` | `GScr_GetAmmoCount` 0x8111104 | `BG_WeaponAmmo`: reserve plus clip, 0 for no weapon |
| `getCurrentOffhand()` | `PlayerCmd_getCurrentOffhand` 0x80fa030 | ps+0xd0's name; `"none"` unless playing with one |
| `getPlayerAngles()` | `PlayerCmd_getAngles` 0x80fa9ec | `ps.viewangles` |
| `int(x)` | `GScr_CastInt` 0x811400a | float truncated (`fistp` under `\| 0xc00`), string `atoi`, int as is, else `cannot cast %s to int` |
| `setNormalHealth(f)` | `ScrCmd_SetNormalHealth` 0x8111fd2 | `f` capped at 1; a player `floor(0.5 + maxhealth * f)` and `I "0"`, another entity `maxhealth * f` truncated; below 1 an error print and no change |
| `setWaypoint(b)` | `HECmd_SetWaypoint` 0x81044c0 | hudelem type 13, the flag as a float at `+0x70` |
| `setWeaponClipAmmo(w, n)` | `PlayerCmd_SetWeaponClipAmmo` 0x80fc91e | clip clamped to `0..=clipSize` |
| `switchToOffhand(w)` | `PlayerCmd_switchToOffhand` 0x80fa2ac | unknown name a parameter error; held: `C <index>` (0x8120e44) and true; else false |
| `updateScores()` | `GScr_UpdateScores` 0x81169a2 | `H <allies>` then `G <axis>` to the client |
| `vectorDot(a, b)` | `Scr_VectorDot` 0x8114240 | the dot, stored as a float |
| `setTeamScore(t, n)` | `GScr_SetTeamScore` 0x8115dda | no configstring: `H <n>` (allies, `level+0x204`) or `G <n>` (axis, `level+0x200`) to every client, ranks flag set (`allies` is 0x8853222 in `GScr_LoadConsts`) |
| `giveWeapon(w)` | `G_GivePlayerWeapon` 0x8120b26 | an `offhandClass` weapon becomes ps+0xd0 when it is 0, sent as `C <index>`; vcod adds that to 1.1's give, the two primary slots at ps+0x555/0x556 and the `Add_Ammo` of `startAmmo` (cod2-combat.md 6.3). Not done: the next offhand when one runs dry |

`print` and `line` are developer statements above. `getCurrentWeapon`
reads CoD2's list.

The callbacks' extra arguments (4.1), VERIFIED off the call sites:
`timeOffset` is `G_Damage`'s tenth argument. The bullet path passes
`level.time` minus the shot's time (0x811fe90's `DAT_0864c56c -
param_9`), and `FireWeaponAntiLag` (0x8120870) is handed the client's lag
time under `g_antilag` 1, its default, else `level.time`, so 0. The lag
time is `gclient+0x289c`, which `SV_ClientThink` (0x8090dac) moves to each
cmd's `serverTime` through 0x80f5614: at most 1000 ms behind
`level.time`, and only forward unless the cmd is at or past `level.time`
(`game::cod2::lag_time`, `time_offset`). Every other `G_Damage` caller
(melee, blasts, falls, `trigger_hurt`, `finishPlayerDamage`) passes 0.
`deathAnimDuration` is `player_die`'s `BG_AnimScriptEvent(ps,
ANIM_ET_DEATH, 0, 1)`, the death anim's length. `Cod2HostState::callback`
holds both; vcod's CoD2 shot and death path sets them
(`cod2-combat.md`).

Notifies (4.2): `menuresponse` ("-1", "disconnect") from
`ClientDisconnect` is 1.1's too (1.1d 0x42ad9), and vcod already raises
it. The binocular five come off playerstate events 168..172
(`game::cod2::binocular_notify`, raised by `Cod2Level::client_think`).
Votes: `g_oldVoting` (default 1, `Dvar_RegisterBool("g_oldVoting", 1,
..)`) keeps the engine's vote; at 0, `Cmd_CallVote_f` (0x80ffbb2) refuses
under `g_allowVote` 0 or on a `;` in its three arguments and otherwise
notifies `call_vote` with them, and `Cmd_Vote_f` (0x8100960) notifies
`vote` with `"yes"` when the first letter is `y` or the second `Y` or `1`
(Q3's test), else `"no"` (`ScriptRuntime::vote_command`).

### 5.2.0 The round triggers, and `spawn`'s arguments

`SV_EntityContact` (0x8091ad6) under `svFlags` 0x20, a `trigger_radius`:
with `o` the trigger's origin and the other box's half width `w` and middle `m`,
a contact is `box.hi.z > o.z`, `box.lo.z < o.z + height` and
`|m - o|^2 < (radius + w)^2` in the plane, all strict. VERIFIED (the
instructions). `isTouching` runs it whichever of the two is the receiver.

Under `svFlags` 0x40, a `trigger_disk`, the contact is `|m - o|^2 >= (w +
maxs.x - 64)^2` at any height (0x8091be0..0x8091c5a; CoD4 0x817c8b4..0x817c914):
outside the circle of its `radius`, where the link's box holds the trigger pass
to 64 past it. VERIFIED (the instructions). Live on CoD2 1.3, a copy of
mp_toujane with a disk of 200 for a script model (not kept): a `script_origin`
`isTouching` it at 200 off and out to 375, not at 199 and nearer, where a
`trigger_radius` of 200 reads the reverse. VERIFIED (the run). That the
`"trigger"` notify follows the same contact is INFERRED. In the stock maps only
two single player ones have a disk.

VERIFIED (live, CoD2 1.3 on mp_toujane, CoD4 1.7 on mp_countdown, the same
answers; the probe is not kept): `spawn("trigger_radius", origin, flags, radius,
height)` at an offset from a standing player.

| radius, height | `isTouching` |
|---|---|
| 64, 64 | at 78.9 off and not at 79.1; not at (57, 57), 80.6 off; 40 up, 63.9 down, not 75 up |
| 30.5, 64 | at 40, not at 56.6 |
| 0, 64 | on him, not at 40 |
| -64, 64 | at 40, not at 56.6: the sum is -49 and its square counts |
| 64, 0 | only over his feet: 40 up, not at his origin |
| 64, -64 | at none of them, but 69.9 up |

The `"trigger"` notify comes with each of these but under a negative radius,
whose link box is inside out and is never listed, and on CoD2 at 69.9 up.
CoD2's `G_TouchTriggers` lists what meets 40, 40 and 52 about the player's origin
(cod11-gsc-object-model.md 22). CoD4 1.7's takes his link box, `r.absmin` and
`r.absmax` (+0x124, +0x130), less and plus 20 (0x80a5378..0x80a53b9, the float at
0x8209654), and the link grew it by 1 (cod4-combat.md 6.2.1): 91 up for a standing
player, 71 crouched, 51 prone. VERIFIED (the instructions). Either way the contact
decides then. vcod: `SpawnRules::touch_grows_link_box`.

`GScr_Spawn` (0x81112bc) reads the class, the origin and the flags and ignores
what follows; only `SP_trigger_radius` reads two more. VERIFIED (live):

| Call | Answer |
|---|---|
| `trigger_radius` with fewer than five | `USAGE: spawn( "trigger_radius", <origin>, <spawnflags>, <radius>, <height> )`, CoD2 and CoD4 |
| a string radius, `"64"` too | `type string is not a float`, CoD2 and CoD4 |
| `trigger_disk` from a script | CoD2 drops the level: `radius not specified for trigger_radius at (0 0 0)`; CoD4 has no such class |
| `trigger_cylinder` | `unable to spawn "trigger_cylinder" entity`, CoD2 and CoD4 |
| `script_origin` with two numbers more | spawned, on 1.1d, 1.5b, UO 1.51b, CoD2 and CoD4 |
| `trigger_radius` with five on CoD1 | no such class: a script error on 1.1d, `undefined` on 1.5b, UO's server aborts after `trigger_radius doesn't have a spawn function` |

### 5.2.1 What a method does to its player

Read off the handlers and their readers in `cod2_lnxded`. VERIFIED (the
stores):

| method | handler | behaviour |
|---|---|---|
| `disableWeapon()`, `enableWeapon()` | 0x80fd286, 0x80fd306 | `ps.pm_flags` 0x4000000 on (0x80fd2fb) and off (0x80fd37b). `PM_Weapon` puts the gun away (cod2-combat.md 1.7), and its offhand check returns at once (0x80efd0d): neither the frag key nor the cmd's offhand is read |
| `freezeControls(b)` | 0x80fd204 | the bool at `gclient+0x27b4`, which `ClientThink_real` turns into `pm_flags` 0x8000 on every cmd, ahead of its session arms (0x80f5de9) |
| `pingPlayer()` | 0x80fad52 | `ps.eFlags` 0x400000 and `gclient+0x283c` = `level.time` + 3000; `ClientEndFrame` takes the bit off once that time is reached (0x80f76d3) |
| `shellShock(s, t)` | 0x81162a2 | `ps+0x5d8`, `+0x5dc`, `+0x5e0`: the 1-based slot, `level.time`, the ms (0x8116396..0x81163bc); on a player with health the forced `shellshock` anim event (0x81163c5..0x81163fc) |
| `stopShellShock()` | 0x811642a | the three back to 0 |
| `playSound(s)` | 0x8111d2c | a temp entity of event 179 at `r.currentOrigin`, `svFlags` 8, the alias in `eventParm`, for a player as for anything else |
| `playSoundAsMaster(s)` | 0x8111d9c | the same with event 180. No stock MP script calls it |
| `getWeaponModel(name)` | 0x8111078 | the def's `worldModel` (+0x1b4), `""` for a weapon the level has not. `G_GetWeaponIndexForName` (0x8120dd0) registers it while the level starts, so a call then adds the weapon |
| `mapExists(name)` | 0x8116da2 | `SV_MapExists` (0x8092302): 1 for `mp_toujane` in any case, for `maps/mp/mp_toujane` and `mp_toujane.d3dbsp` (`FS_GetMapBaseName`), 0 for `mp/mp_toujane`, `../mp/mp_toujane` and `""`; nothing without an argument. VERIFIED live. vcod takes the bare name only |
| `ambientStop([fade])` | 0x8114b14 | configstring 3 to `t\<level.time + fade ms>`; a negative fade and a second argument are errors. The client: cod2-sound.md |
| `<hudelem> reset()` | 0x81047ba | a new element's defaults (0x81032ae): type 1, x, y, z 0, `fontscale` 1, white, `archived` 1, everything else 0. The client (+0x80) and the team (+0x84) stay. VERIFIED live, each field read back |
| `suicide()` | 0x80fbbb4 | god and demigod off (0x80fbc20), health 0, `player_die` with 100000 and `MOD_SUICIDE`, which draws the death anim |

`ClientSpawn` (0x80f910e) zeroes the whole `gclient` (0x28a4 bytes,
0x80f928f) and puts back only `+0x26a8..0x27a8`, the spawn count and the
teleport and vote bits of `eFlags`. VERIFIED. So all of it ends with the
life; vcod keeps it in `game::host::ClientLife` and the playerstate, and a
spawn replaces both. `game::cod2_methods` asks the playerstate, the body or
the commands after every method the stock scripts call on a player.

### 5.2.2 What a mod's script calls

Builtins whose rule is not CoD1's, read off the handlers in `cod2_lnxded`.
VERIFIED (the instructions):

| builtin | handler | behaviour |
|---|---|---|
| `bulletTrace(a, b, chars, ignore)` | `Scr_BulletTrace` 0x8113818 | the mask 0x2802831 loses the bodies' bit only for a false `chars` (0x811386b..0x8113874); `position` is `Vec3Lerp` at the stored fraction, hit or not (0x811391f); `surfacetype` is bits 20..24 of the surface flags through 0x80b948a (0x81139ab..0x81139ca), `none` on a miss, where `normal` is `Vec3Normalize(b - a)` (0x80a4424) |
| `solid()`, `notSolid()` | `ScriptEntCmd_Solid` 0x811a004, `ScriptEntCmd_NotSolid` 0x811a106 | a `script_model`'s `r.contents` (+0x11c) becomes 0x2080 (0x811a0ef) or 0 (0x811a1c0), a brush model's 1 or 0, then `SV_LinkEntity` 0x809c63a; a `script_origin` gets a console line and nothing else |
| `delete()` | `Scr_Delete` 0x8111ea2 | a client (+0x158) is the error `Cannot delete a client entity` (0x815b7b9); `death` is notified and `G_FreeEntity` (0x811ee50) runs inside the call; what script sees of it from there: cod4-gsc.md 11.1 |
| `hide()`, `show()`, `showToPlayer(player)` | 0x8112130, 0x81120e8, 0x8112178 | `ent->flags` 0x800 and both `r.clientMask` words (+0xf4): all bits on; off; `showToPlayer` takes the flag and the player's bit off, an error for an entity number over 63 (`showToClient error: param must be a client entity`). On an entity that is not hidden it changes nothing. The spawn (0x80f910e) leaves the mask alone, so a hidden player stays hidden over it. A live `r.broadcastTime` goes ahead of the mask (0x8098c3f; live: cod4-gsc.md 9.5). vcod: `GEntity::hidden_from` |
| `linkTo(player, tag[, origin, angles])` | 0x811181a | the player's DObj has the tag as a model's has. The link pass places the child at the bone through `r.currentOrigin` and `r.currentAngles` (0x811dfca), building his skeleton under the frame's stamp. In the frame of his first spawn he has no DObj: `failed to link entity since parent model '%s' is invalid` |
| `playFxOnTag(fx, ent, tag)` | 0x81152d6 | the tag in lower case (`Scr_GetConstLowercaseString`), looked up in the DObj; the event goes on a player's playerstate ring (`G_AddEvent` 0x811f232) |
| `earthquake(scale, t, origin, r)` | 0x81161ba | a scale at or under 0, then a duration under 1 ms, then a radius at or under 0 is an error: `Scale must be greater than 0` (0x815cd89), `duration ...` (0x815cdc0), `Radius ...` (0x815cde0) |
| `attach(model, tag, ignore)` | 0x8111458 | `G_EntAttach` 0x811d900 looks for a free one of seven slots (`<= 6` at 0x811d90e), then `maximum attached models exceeded`; `clientState_t` and `ClientEndFrame`'s walk (0x80f739c) hold six |
| `viewKick(force, origin)` | 0x811648e | `damage_blood` (`gclient+0x27e0`) is set to `(force * maxHealth + 50) / 100`, an error under 0; `damage_from` (+0x27e4) to `ps.origin - origin`, not normalized. `damage_fromWorld` (+0x27f0) and the health stay. `maxHealth` is the entity's own (+0x198), which `Scr_SetHealth` (0x8117ed4, the store 0x8117f1b) writes on an entity without a client alone: on a player it is 0 and so is the damage. The call moves nothing in his view (live), and a hit ahead of it in the frame goes unfelt (live on UO: coduo-diff.md 20.1) |
| `setPlayerAngles(a)` | 0x80fa964 | `SetClientViewAngle` 0x80f85d8 writes `ps.viewangles` at once, so `getPlayerAngles` in the same thread reads `a`. On a prone player (`pm_flags` 1, no `eFlags` 0x300) `a` is first held within 45 of `proneDirection` (ps+0x584) and from 45 up to 15 down off `proneTorsoPitch` (+0x58c) (0x80f85f1..0x80f8866; 0x8157e00, 0x8157e04, 0x8157e0c, 0x8157e10), CoD1's cone |

The spine marker of AWE's stance check on retail: a probe gametype on
mp_toujane links a `script_origin` to `J_Spine4` of a standing test client with
zero offsets, and each frame it reads 3.28 out from his origin and 52.7574 up,
pitch 272.777, roll -90.0354; one linked without offsets 100 above him keeps
its place. It holds once he is dead. VERIFIED live. vcod's server on a bot:
3.29, 52.7578, 272.695, -90.0366, at another moment of the idle clip. vcod
poses the linked players ahead of the entity pass
(`Cod2Level::pose_linked_tags`), so a link made without offsets takes its place
on the tag there, and takes the bind pose where retail finds no DObj.

### 5.2.3 What only a mod's script calls

Read off the handlers in `cod2_lnxded`; the wire and the numbers live on
mp_toujane, the `spectate` example as the client. VERIFIED (the instructions),
VERIFIED live where a row says so.

| builtin | handler | behaviour |
|---|---|---|
| `setVoteString(text)`, `setVoteTime(ms)`, `setVoteYesCount(n)`, `setVoteNoCount(n)` | 0x8116e3a, 0x8116ee2, 0x8116f72, 0x8116fdc | nothing without an argument; else configstring 16, 15, 17 or 18. The first three then write `level`'s own vote into the later ones: `setVoteString` the time (0x864ce9c), and it and `setVoteTime` the yes count (0x864cea4), all three the no count (0x864cea8). So under a script's vote, where those are 0, `setVoteYesCount(8)` after `setVoteNoCount(9)` leaves 8 and 0. VERIFIED live |
| `setWinningPlayer(ent)`, `setWinningTeam(team)` | 0x8115a82, 0x8115b40 | the key `winner` of configstring 22: the entity's number + 1; -2 allies, -1 axis, 0 none, each in lower case only, else `Illegal team string '%s'. Must be allies, axis, or none.` VERIFIED live |
| `getClanId()`, `getClanName()`, `getClanDescription()`, `getClanMotto()`, `getClanURL()` | 0x81105c0, 0x81105d4, 0x81105fc, 0x81105e8, 0x8110610 | `"0"` for the first, `""` for the rest, on any entity. VERIFIED live |
| `getMoveDelta(anim[, start, end])`, `getAngleDelta(...)` | 0x8114d74, 0x8114e8c | `end time must be between 0 and 1`, then the start's. `XAnimGetRelDelta` (0x80c1664) hands the corpse's leaf (0x80bde02, cod2-combat.md 6.2) a last argument of 0 for `XAnimCalcDelta`'s 1, so the travel is in the clip's frame at `start`, not at `end`. The rotation goes through `RotationToYaw` (0x80a7ad8), in degrees; a loop's wrap adds travel and no turn. A branch of the tree and a clip with no root track give zeros. VERIFIED live, 7 clips by 4 spans |
| `getAnimLength(anim)` | 0x811116c | `(float)numframes / framerate`; a branch is `non-primitive animation has no concept of length`. VERIFIED live |
| `animHasNotetrack(anim, note)` | 0x81111ee | the note's own case; the loader ends every list with an `end` (0x80c3e62). VERIFIED live |
| `getBrushModelCenter(ent)` | 0x811125c | half the sum of `r.absmin` and `r.absmax`, for any entity: a `script_origin`'s and a `script_model`'s origin, a player's 35 above his origin as snapped to whole units. VERIFIED live |
| `getNumParts(model)`, `getPartName(model, i)` | 0x81160e0, 0x8116112 | the xmodel's bones in the file's order, `index out of range (0 - %d)`. A model with no file is the default one, a part with no name, and its name is the error `bad model`. A name that does not start with `xmodel/`, in any case, is a `Com_Error` that ends the server (`bad model name '%s'`, 0x814acfa): vcod fails the script's thread. VERIFIED live |
| `getNorthYaw()` | 0x8114fac | `atof` of configstring 11 |
| `isValidGameType(name)` | 0x8116dee | 1 or 0 off `Scr_ParseGameTypeList`'s names (0x81182ca), in any case; undefined without an argument. VERIFIED live |
| `soundExists(alias)` | 0x8111cfa | `Com_FindSoundAlias` (0x80acc42): the rows the level's `loadspec` admits (cod2-sound.md 6), in any case. VERIFIED live. vcod reads them at the first call (`vcod_cod2::soundalias`) |
| `getFractionStartAmmo(name)`, `getFractionMaxAmmo(name)` | 0x80fa5a4, 0x80fa6de | the reserve over `startAmmo` (def+0x1c0) or the ammo type's `maxAmmo`; 1 for a weapon he does not hold and for an amount of 0 or less, 0 for no reserve. 50 rounds for the mp40 are 0.260417 both ways. VERIFIED live |
| `getNormalHealth()` | 0x8111f60 | a player's health over `maxHealth`, any other entity's health as it is. VERIFIED live |
| `setRightArc(d)`, `setLeftArc(d)`, `setTopArc(d)`, `setBottomArc(d)` | 0x81165f6, 0x811666a, 0x81166d2, 0x8116746 | `pTurretInfo` (+0x15c): -d at +0x10, d at +0x18, -d at +0xc, d at +0x14, a negative d 0; `entity is not a turret` |
| `disableGrenadeBounce()`, `enableGrenadeBounce()` | 0x81126e8, 0x81126ba | `ent->flags` 0x8000 on and off. `G_RunMissile` traces a grenade's move again with the struck one's contents 0 when it is set (0x810e35b..0x810e39d), the ground snap after it not |
| `enableAimAssist()`, `disableAimAssist()` | 0x8112716, 0x8112756 | `s.eFlags` 0x800; `Currently only supported on entities with brush models` without `r.bmodel`. No test of the bit was found in the client. INFERRED (a scan of the Mac build's `eFlags` tests) |
| `setReverb(priority, room[, dry, wet, fade])` | 0x80fd386 | `r <1, 2> "<room>" <dry> <wet> <fade>` through `%g`, 1, 0.5 and 0 unless given. VERIFIED live. vcod turns a `"` in the room into `'` |
| `setChannelVolumes(priority, shock[, fade])` | 0x80fd642 | `E <1..3> <index> <fade>`, the 1-based slot of the precached shellshock, 0 for one that is not. VERIFIED live |
| `deactivateReverb(priority[, fade])`, `deactivateChannelVolumes(...)` | 0x80fd518, 0x80fd7c0 | the format is `setReverb`'s, `%c %i "%s" %g %g %g` (0x8158150), with the fade as its one argument: `D 2 "(null)" 4.77449e-314 2 6.16971e-297`. The client wants three words and refuses it, so neither does anything. A fade whose double has a low word other than 0 (0.1) is read as the `%s` pointer and crashes the server. VERIFIED live. vcod checks the arguments and sends nothing |
| `setEnterTime(ms)` | 0x80fcbc6 | `gclient+0x272c`, which nothing reads. VERIFIED (a scan of the offset) |

The capture is `crates/cod2/tests/fixtures/builtins/toujane.txt`; vcod prints
the same digits (`builtins::script_mods`).

### 5.3 The stock gametypes

The iwds carry five gametypes, `dm`, `tdm`, `sd`, `ctf` and `hq`
(`maps/mp/gametypes/*.gsc` in `iw_07` and `iw_15`). VERIFIED. Every one
loads on each of the 15 stock maps, two clients join allies and axis
through the stock menus, spawn on one of the gametype's spawn classes and
play 10 s with no script error and no builtin
unanswered (`game::cod2_gametypes`, the ignored `cod2_gametype_census`,
and a 20 s run of all five on mp_toujane and mp_breakout in the default
suite; `COD2_DIR`). VERIFIED. The census runs at `developer 0`, the
server's default. Without the thread return (3.5) a map with a `soundfx`
line loses the rest of its `main` at `developer 1`, game[] team names
included.

`_gameobjects::main` deletes what the gametype does not name, and it is gone
at once: on retail mp_toujane stock `dm` and `tdm` count 10 `trigger_radius`
and 3 `trigger_use_touch` ahead of the call, 8 and 0 on the line after it and
a second later. VERIFIED (a probe run of both).

`sd`'s bomb zones call four builtins on a `trigger_use` or
`trigger_use_touch` (any other entity is the handlers' `trigger entity
must be of type ...` error). VERIFIED, each handler:

| builtin | handler | behaviour |
|---|---|---|
| `setTeamForTrigger(team)` | `GScr_SetTeamForTrigger` 0x8117944 | `allies` 2, `axis` 1, `none` 0 into `ent+0x167`; another string an error |
| `player clientClaimTrigger(t)` | `GScr_ClientClaimTrigger` 0x8117a72 | `ent+0x1b4` (0x3ff unclaimed) takes the player's number when unclaimed or his |
| `player clientReleaseTrigger(t)` | `GScr_ClientReleaseTrigger` 0x8117b5a | back to 0x3ff when the claim is his |
| `releaseClaimedTrigger()` | `GScr_ReleaseClaimedTrigger` 0x8117c28 | back to 0x3ff |

The use key reads both bytes through the one use list (5.4). The round
flows these drive (`sd`'s plant and defuse, `ctf`'s capture, `hq`'s radio)
are gated in `cod2/cycle_tests.rs` (cod2-map-cycle.md 3).

### 5.4 The use key: one list for items, guns and use triggers

Retail has one use path. `Player_UpdateCursorHints` (Mac 0x1ccebe, lnxded
0x8121bc6, from `ClientEndFrame`) picks the cursor hint and its entity off
`Player_GetUseList` (Mac 0x1cc8fc, lnxded 0x8121494), and
`Player_UpdateActivate` (Mac 0x1cc628, lnxded 0x8121314, last in
`ClientThink_real`) uses that entity on the press. vcod-server runs the
three as `game::cod2_use` (`Cod2Level::use_list`, `update_cursor_hints`,
`update_activate`) for the weapon items, the guns and the use triggers
alike. Addresses below are Mac's; the constants are lnxded rodata.

`Player_GetUseList`. VERIFIED, the decompile and the rodata:

- `CM_AreaEntities` over the view origin +- (192, 192, 96)
  (0x815ee4c..0x815ee54) under contents 0x200000; the player is skipped,
  and an entity is kept when its `eType` is 3 (item) or its contents hold
  0x200000.
- A `trigger_use_touch` scores -256 (`0xc3800000`) when the player's
  absolute box overlaps its bounds and `SV_EntityContact` meets it, and is
  dropped otherwise, however near.
- Anything else: `to = (absmin + absmax) * 0.5 - eye`, `dist` its length
  (`Vec3Normalize`); past 128 (0x815ee60) it is dropped. The score is
  `((dot(to, view forward) + 1) * -0.5 + 1) * 256` (0x815ee58,
  0x815ee5c), less 256 for a `trigger_use`, plus 10000 (0x815ee64) for an
  item `BG_CanItemBeGrabbed` refuses, plus `dist`.
- `qsort` by `compare_use` (0x1cc8e2: the score difference truncated to
  an int); the refused items, sorted last by their 10000, are cut.
- Each entry left but a `trigger_use_touch` is traced to from the eye
  (lnxded 0x8121a18 into 0x810a57e, zero box, the player passed, mask
  0x11), at its bounds centre, a gun (`eType` 9) at its `tag_aim`; one the
  trace does not reach takes 10000. Sorted again, the blocked ones are cut.
  0x810a57e is `SV_TracePassed` with its ninth argument 0 (0x810a584): the
  world and the entities with no 1/8 off a brush, no static model
  (cod2-combat.md 9.3).
- Live, mp_toujane and mp_carentan: a client with no weapon beside 64 walls,
  an mp40 spawned at five places on each face's normal, the call at 0x8121a18
  and its answer read in gdb. 0.01, 0.065, 0.11 and 0.2 off the face it
  answers 1 on all 64, 0.2 behind it 0 on 60 and 1 on four, which
  `sight_clear` does too. VERIFIED (the runs). vcod asks
  `builtins::cod2::sight_clear`.

No kind outranks another: an item and a gun compete by score alone, and
the use triggers win by their 256. VERIFIED (capture,
`crates/cod2/tests/fixtures/turret/probe_usehint.gsc`, the `turret`
script of `move_probe` on mp_carentan's gun 295): with an mp40 hung 30
ahead of the player at eye height the first snapshot carries `cursorHint`
9 (the mp40, weapon 5, `+ 4`) and `cursorHintString` -1, the first use
press takes the mp40, and the hint turns to 6 with string 0 (the gun);
with it 30 behind the hint is 6 and the press mounts the gun, and turning
toward the mp40 after the release hints 9 again.

`Player_UpdateCursorHints`. VERIFIED, the decompile: the hint, its string
and its entity reset to 0, -1 and 0x3ff (ps+0x598, 0x59c, 0x5a0); with
health above 0 and off weapon states 17..22:

- Off a gun (busy byte 0) and not mantling (`pm_flags` 0x4), the list is
  walked in order and the first entry that hints wins:
  - an item whose row is a weapon (`giType` 1), not a grenade
    (`weaponType` 1, def+0x78) and not held (`ps+0x544`): hint `weapon +
    4`, string -1. Any other item is passed over;
  - a gun `G_IsTurretUsable` accepts: hint `weapon + 4`, its
    `useHintString`'s index (def+0x574) when the string is not empty, else
    -1. A refused gun is passed over;
  - an `eType` 0 entity: a `trigger_use` or `trigger_use_touch` of another
    team (`ent+0x167`) or claimed by another client (`ent+0x1b4`) is passed
    over; otherwise its cursor hint (`ent+0xdc`) and string (`ent+0xd8`,
    0xff read -1) win. Any other `eType` 0 entity, or a trigger with hint
    0, ends the walk with no hint.
- A gunner (busy byte set, `eFlags & 0x300`) takes the drop hint
  (`Player_SetTurretDropHint`, cod2-turrets.md 6).

`Player_UpdateActivate`. VERIFIED, the decompile: `pm_flags` 0x8 (the
reload request `PM_Weapon` reads) is cleared; then, off weapon states
17..22 (`gclient+0x27bc` read as this cmd's buttons, `+0x27c0` the last
cmd's and `+0x27c4` the new presses: INFERRED, the Q3 layout):

1. With a use target pending (`gclient+0x2830` not 0x3ff), `+usereload`
   (0x20) down on the last cmd and up on this one sets `pm_flags` 0x8 and
   returns: a usereload let go before the hold time is a reload.
2. A press of 0x28 clears the target. A player on a gun (busy byte set)
   takes busy byte 2 when `eFlags & 0x300` (the release), else 0. Anyone
   else not mantling takes the hint's entity as the target and the level
   time as the press time (`gclient+0x2834`); with no hint entity nothing
   is activated.
3. With a target or an activation, 0x28 held, the target set,
   `g_useholdspawndelay` ms since the spawn (`gclient+0x28a0`) and
   `g_useholdtime` ms since the press: an item is notified `touch` with
   the player, its busy byte set to 1 and its touch handler run with
   `touched` 0 (the swap); a gun `G_IsTurretUsable` refuses is left; else
   `trigger` is notified with the player and the use handler runs
   (`turret_use` for a gun). The target is cleared.
4. With neither, a press of `+usereload` sets `pm_flags` 0x8.

INFERRED, off `Dvar_RegisterInt` at 0x8111853 (`g_useholdtime` 0,
`g_useholdspawndelay` 1): on a stock server the press uses its target on
its own cmd.

vcod: the item, the gun and the trigger arms above, the 0x8 reload
request, `g_useholdtime`. Not done: `g_useholdspawndelay` (no spawn time
is kept), the item's busy byte, the hint walk's stop on an `eType` 0
entity that is not a use trigger (vcod leaves such entities out of the
list), and the sight line meets the world and brush models only, a brush
model 1/8 early. INFERRED, that no stock map has an entity the last two
would change.
vcod's `spawn("weapon_<name>")` makes no item on CoD2, so the in-process
replica of the check above (`an_item_and_a_gun_share_one_use_list`)
launches the mp40 with `item::launch`. Tests in `game::cod2_use`.

## 6. Open

- How the stock gametypes use `timeOffset` and `deathAnimDuration`
  (5.2 has what retail passes).
- The handlers of the new builtins past 5.2's table are unread.
- The contact test behind `svFlags` 0x20 and 0x40.

## 7. The math builtins' rounding

CoD 1.1d, 1.5b and UO round these differently from each other
(cod11-gsc-object-model.md 9.3); this is CoD2 1.3's rule. The handlers,
VERIFIED (`tools/re/dump_cod2_gsc.py`, `functions`):

| Builtin | Handler | Callee |
|---|---|---|
| `sin`, `cos`, `tan` | 0x8113e16, 0x8113e48, 0x8113e7a | `tan`: sine and cosine 0x811861c |
| `asin`, `acos`, `atan` | 0x8113ede, 0x8113f58, 0x8113fd2 | |
| `int` | 0x811400a | |
| `distance`, `distanceSquared` | 0x81140ce, 0x8114116 | 0x80a40ea, 0x80a4116 |
| `length`, `lengthSquared` | 0x811415e, 0x811418c | 0x81187f0, 0x81187bc |
| `vectorNormalize` | 0x8114288 | copy 0x8118698, then 0x80a4424 |
| `vectorToAngles` | 0x81142ce | 0x80a4fe2 |
| `anglesToUp`, `anglesToRight`, `anglesToForward` | 0x8114306, 0x811434e, 0x8114396 | 0x80a5226 |

CoD2 has no `sqrt`, `abs`, `floor` or `ceil` builtin (VERIFIED, the same
table). Every handler reads a float through `Scr_GetFloat` (0x8084968),
which converts an int argument with `fildl` and stores it as a float
(0x80849ac..0x80849ae), and returns one `fstps` into `Scr_AddFloat`
(0x8085188) or a vector through `Scr_AddVector` (0x8085306). Where each
rounds:

- VERIFIED (the instructions), 0x8113e28..0x8113e38: `sin` multiplies the
  float by the double `M_PI / 180` (0.017453292519943295, `.rodata`
  0x815c078) on the stack, stores the product as a double for libm's `sin`
  and stores the result. `cos` (0x815c080, libm's `cos`) is the same.
- VERIFIED (the instructions), 0x8113e8c..0x8113ed4: `tan` stores the same
  product (0x815c098) as a float, 0x811861c hands it to libm's `sin` and
  `cos` as a double and stores each as a float, and the handler divides
  the sine by the cosine on the stack. A cosine of 0 is `divide by 0`
  (0x815c088).
- VERIFIED (the instructions), 0x8113ef0..0x8113f47: `asin` refuses a
  value under -1 (the float at 0x815c0b0) or over 1 with `%g out of range`
  (0x815c0a0), stores libm's `asin` as a float, multiplies it by the
  double `180 / M_PI` (57.29577951308232, 0x815c0b8) on the stack and
  stores that. `acos` (0x8113f6a..0x8113fc1, 0x815c0c8) is the same, and
  `atan` (0x8113fe4..0x8113ffa, 0x815c0d0) without the range check.
- VERIFIED (the instructions): `int` stores a float with `fistp`, CoD4's
  with `cvttss2si` (0x80c1fbb). INFERRED (x86's rule): both give the integer
  indefinite, 0x80000000, for a value out of range.
- VERIFIED (the instructions), 0x80a40ea, 0x80ab14c, 0x80ab2fe, 0x80aaebe:
  `distance` stores each difference as a float, sums the squares on the
  stack, stores the sum as a float and returns libm's `sqrt` of it,
  stored as a float. `length` (0x81187f0, then 0x811882e) roots its sum
  the same way. 1.5b and UO hand the sum to `sqrt` unrounded, as a double.
- VERIFIED (the instructions), 0x80a4116 and 0x81187bc: `distanceSquared`
  and `lengthSquared` leave the sum on the stack; the handler's store is
  the one rounding, 1.5b's shape.
- VERIFIED (the instructions), 0x80a4424..0x80a44b4: `VectorNormalize`
  stores the squares' sum, the length and `1 / length` each as a float and
  multiplies each component by the stored reciprocal, the shape of 1.5b's
  0x32f73. A length that stores as 0 leaves the vector as it went in
  (0x80a4475), so a vector whose squares underflow a float comes back
  unnormalized.
- VERIFIED (the instructions), 0x80a4fe2..0x80a511f: `vectoangles` checks
  `y` and then `x` against 0; both 0 gives yaw 0 and pitch 270 when `z > 0`,
  else 90 (0x43870000, 0x42b40000). Otherwise each angle is libm's `atan2`
  times 180 (-180 for the pitch, 0x814d0b0, 0x814d0c8) over the double pi
  (0x814d0b8) on the stack, stored as a float, and 360 (0x814d0c0) added
  when it is negative; a -0 stays -0. The flat length is 0x80aaebe's root
  of `x*x + y*y` stored as a float (0x80a50ae).
- VERIFIED (the instructions), 0x80a5226..0x80a539b: `AngleVectors` turns
  each angle to radians by the double at 0x814d0e8 (`M_PI / 180`), stores
  them as floats, and takes each sine and cosine from libm through
  0x80aaf80, stored as floats. Each component's products and sum stay on
  the stack until one store (`-sr * sp * cy + cr * sy` at
  0x80a52fc..0x80a530f), the rounding `x87::angle_vectors` models for the
  CoD1 Linux builds.
- VERIFIED (the instructions), 0x811405d..0x8114072: `int` of a float is
  `fistpl` under the control word `| 0xc00` (truncate). A float at or
  past 2^31 in size, an infinity or a NaN stores the integer indefinite,
  -2147483648.

INFERRED: which libm answers is the host's 32-bit glibc, loaded at run
time; the capture below is the libm of the machine it ran on, and its
`sin(180)` matches 1.5b's and UO's libm to the bit. The process runs the
x87 at its default 64-bit precision: the binary's `fldcw` sites are the
truncation idiom above (INFERRED, a sample of them read).

VERIFIED, live (retail `cod2_lnxded` 1.3 on mp_toujane, 2026-11-26,
`crates/server/tests/fixtures/cod2/probe_math.gsc` through
`tools/run_probe_cod2_gsc.sh`, 61 lines in
`crates/server/tests/fixtures/cod2/probe_math.txt`): the lines of CoD1's
`probe_math` plus the CoD2 cases. Against a float at every step, what vcod
ran before:

| Line | Call | CoD2 | Every step a float |
|---|---|---|---|
| `dsq_one_round` | `distanceSquared((0,0,0), (4096,1,1))` | 2^24 + 2 | 2^24 |
| `norm_a` | `vectorNormalize((0,0,1234.5))[2]` | 1 - 2^-24 | 1 |
| `norm_tinier` | `vectorNormalize((1e-23,0,0))[0]` | 1e-23 | 0 |
| `right_a` | `anglesToRight((30,45,60))[0]` | 12715019p-28 | 12715016p-28 |
| `asin_small` | `asin(0.001)` | 15380221p-28 | 15380222p-28 |
| `int_huge` | `int(3000000000.0)` | -2147483648 | 2147483647 |
| `int_inf` | `int(inf)` | -2147483648 | 2147483647 |
| `int_nan` | `int(inf - inf)` | -2147483648 | 0 |

`dist_one_round` and `len_one_round` log 4096 where 1.5b and UO log
4096 + 2^-11: the sum 2^24 + 2.25 stores as 2^24 + 2 before the root.
`sin`, `cos` and `tan` logged the bits 1.5b and UO log for every shared
line, `sin(36000)` and `sin(1e24)` included. `len_tinier` and
`dist_tinier` (a component of 1e-23) log 0, where 1.5b's double sum would
root to 1e-23 (INFERRED from 1.5b's instructions, not run).

vcod: `MathRounding::Cod2` on the CoD2 profile (`builtins::math`):
`root` takes the float sum, `vcod_cod2::pmove::aim::vectoangles`, `cod2_radians` and
`cod2_degrees`, `x87::normalize_stored` and `x87::angle_vectors`;
`builtins::cod2::cast_int` stores the integer indefinite. `semantics_ents`'s
`probe_math_matches_retail_cod2` replays the capture.
