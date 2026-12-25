# Measuring against retail

Retail is the oracle. This file covers running the retail servers, capturing
with the probe client, the committed fixtures, and the A/B gates that replay
them on vcod.

## Retail servers

- `tools/run_server.sh [map] [+set ...]` runs the retail 1.1d Linux dedicated
  server (setup in the script header). Anything after the map goes to the
  engine verbatim.
  - `COD_VERSION=1.5` runs the 1.5b server. Point `COD_DIR` at a directory
    whose `main/` holds only the stock 1.5 paks (pak0-pakb and the localized
    ones): third-party pk3s in a 1.5 install override the stock gametypes and
    break the script compile. `cargo run -p vcod-common --example stock_tree
    -- <install> <out>` links such a tree (`main/`, and `uo/` on a UO
    install) from the stock paks `--vanilla` keeps.
  - `COD_VERSION=uo` runs the United Offensive 1.51b server (default map
    `mp_cassino`). Its `COD_DIR` needs the 1.5 `main/` and the UO `uo/`. The
    net probe joins it with the UO install as `--game-dir` and `--mod-dir uo`.
- `tools/run_probe_cod2.sh` runs retail `cod2_lnxded` with the CoD2 movement
  probe gametype inside `unshare -rn` beside
  `crates/cod2/examples/move_probe.rs`, which writes a
  `crates/cod2/tests/fixtures/moves/` capture (`cod2-movement.md` 17).
  `RAND_TRACE=1` preloads `tools/re/cod2_rand_trace.c` (built with `gcc
  -m32`) and appends every `srand()` and `rand()` the server made to the
  capture: the seed and the draws a replay pins (`cod2-combat.md` 9.6).
- `tools/run_probe_cod2_gsc.sh <probe.gsc> [map]` is `run_probe.sh` for
  CoD2: it installs a gametype, boots `cod2_lnxded` inside `unshare -rn`
  with no client and prints its `PROBE` lines (`cod2-gsc-diff.md` 7).
  `RCON='<cmd>|<cmd>'` sends those console commands over rcon once the
  probe is done (`tools/rcon_lines.py`) and prints the replies after the
  `PROBE` lines; a `sleep:<s>` item waits, for a command that reloads the
  map, and an `oob:<packet>` item sends a connectionless packet
  (`oob:getstatus`). `CLIENT='<cmd>'` starts a client in the namespace
  ahead of the rcon commands (`spectate 127.0.0.1:$PORT --secs <n>`) and
  prints the server commands it got last, as `C <ms> <text>`
  (`cod2-protocol.md` 15.4.1.5). The server archives its dvars to `config_mp_server.cfg` in
  `COD2_HOME` and reads them back on the next run (`sv_maxclients`,
  `sv_hostname`), so a capture that sets one wants a fresh `COD2_HOME`. A long `SRV` can lose the `+map`, and the server never
  loads a level: an 834-byte command line did, a 749-byte one loaded.
- `tools/run_probe_cod4_gsc.sh <probe.gsc> [map]` is the same for CoD4 1.7
  (`mp_crash` by default). It reads `COD4_DIR` and `COD4_LNXDED_DIR` (the
  directory holding `cod4_lnxded` and its two libraries), installs the probe
  as `maps/mp/gametypes/war.gsc` in an `fs_game` iwd under `COD4_HOME`
  (default `tmp/cod4-gsc`) and links the install's `main/` and `zone/` into a
  scratch basepath. A CoD1 probe runs unchanged: the runner drops its
  `SetupCallbacks()` line and sets `level.script`. `DEVELOPER` and
  `PRE_MAP_ARGS='+set developer 0'` set the cvar (it must come before the
  map); a runtime error shows as `PROBE_FATAL` only at `developer 1`, below
  it the engine logs a stack trace and runs on. `PROBE_UNTIL`, `PORT` (28975),
  `SECS`, `RCON` (password `probe`) and `CLIENT` work as for CoD2. `CLIENT`
  takes `cod4_probe` by absolute path (the server's shell runs in its
  tree), its `server command <n>: <text>` lines printed as `C <n> <text>`,
  and needs `DEVELOPER=0`: at 1 the server refuses every connect
  (`cod4-handshake.md` 1, 2.1). `GDB_PY=<absolute path>` runs the server under
  gdb with that script; `tools/re/cod4_trace_gdb.py` logs each
  `physicsTrace`, `playerPhysicsTrace` and `bulletTrace` with its `trace_t`,
  the kernel arm that wrote its fraction last and what the builtin returns
  (cod4-collision.md 3.4, 3.4.1). 1.7 has no stance builtin:
  `tools/re/cod4_body_stance_gdb.py` holds a test client crouched or prone
  on a `PROBE body stance` log line (cod4-collision.md 3.4.1.7), and presses
  its melee or attack key on a `PROBE body press` line (3.4.1.8); with
  `CLONE_ANIMS=1` it also logs `level.time`, each struck clone's anims and
  a clone's first moves (3.4.1.8.1). Without
  it a test client's cmd is random: it turns, walks and may fire
  (`sv_botsPressAttackBtn`).
- Run the retail CoD2 and CoD4 Linux servers only inside `unshare -rn`.
  A new namespace's loopback is down: run `ip link set lo up` inside it
  before a probe client joins `127.0.0.1`.
- `tools/cod4x_capture.sh <server binary> <out dir> [client command]` runs
  a CoD4x release server (or 1.7's `cod4_lnxded`) on `$COD4_DIR`'s data in
  its own rootless namespace, the install read-only, every master and
  update name on 127.0.0.2, and logs every packet on `lo` through
  `tools/lo_capture.py` while the client command runs
  (`cod4x-protocol.md` 16). `python3 -I tools/cod4x_fixture.py` cuts a
  committed `crates/cod4/tests/fixtures/net/*-x21*.txt` fixture out of
  such a log: one client's lines up to a time, rebased, under a `#` recipe.
- `tools/run_probe.sh <probe> [map] [+set ...]` boots retail with a
  `crates/gsc/tests/fixtures/semantics/probe_*.gsc` (or
  `client-probes/probe_*`) installed as the gametype and prints its `PROBE`
  lines. `COD_VERSION` picks the server as `run_server.sh` does (UO's
  gametypes and log live under the homepath's `uo/`). The server runs for
  `SECS` (25) unless `PROBE_UNTIL` names an ERE for the probe's last line
  (`PROBE_UNTIL='late_survived'`): the run then ends when `games_mp.log`
  matches, about a second for most probes, and `SECS` stays the upper bound.
- The retail packages are not in the repo. `COD_LNXDED` names the server
  binary (`COD2_LNXDED` for CoD2); unset, the scripts look in the gitignored
  `private/retail/` (`cod-lnxded-1.1d/`, `cod-lnxded-1.5b/`,
  `coduo-lnxded-1.51b/`, each with its `lib/`).
- A worktree has no `private/` (it is gitignored): link the main checkout's
  in.
- Without `COD_LNXDED_HOME` both scripts run in a homepath of the port's own,
  `private/homes/<server>-<port>` (printed on stderr; `games_mp.log` is
  there), so two runs on two ports share no log. Its archived config is
  dropped each start.
- The retail engine splits its command line on `+`, so a homepath with a `+`
  in it truncates. From a worktree whose path holds one, point
  `COD_LNXDED_HOME` at an absolute path without it.
- `PRE_MAP_ARGS` holds `+set`s that must land before `+map`.
- `GDB_PY=tools/re/gdb_<name>.py` runs a CoD1 server under gdb with that
  script sourced, in both scripts (`tools/re/gdb_*.py` say what they log
  and which `GDB_*` they read). `run_probe_cod2.sh` has its own `GDB_PY`
  for the CoD2 scripts, which start the server themselves.
- The retail engine runs at most 32 `+` commands and folds the rest of the
  line into the 32nd's value. `run_probe.sh` spends twelve, so a recipe gets
  twenty `+set`s.
- `tools/capture_probes.sh > .../retail-captures.txt` reruns the top-level
  probes for `crates/gsc/tests/semantics_ab.rs`. Read that directory's
  `README.md` before writing a probe: six engine behaviours dictate a probe's
  shape.
- `tools/capture_cvars.py <port> <rconPassword>` prints a running retail
  server's cvar registry as the rows of
  `crates/server/src/cvars/registry.rs`.
- `tools/oob_poll.py <port> <secs> <packet>...` polls a running server with
  connectionless packets (`getstatus`, `rcon <pw> cvarlist <prefix>`) and
  prints each reply when it changes, for watching serverinfo or a cvar
  across a probe's loads (`probe_infocvar`).

## vcod's server for the same run

`cargo run -p vcod-server -- <map>` runs vcod's.

- `--gametype-script <file>` runs a gametype from disk (how a client probe
  runs against vcod).
- `--set NAME=VALUE` is retail's `+set`.
- `--bots N [--bots-peaceful]` adds clients.
- `--trace` logs per-snapshot timing.
- `--client-log <file>` logs each human client's usercmds, client commands,
  the events its cmds raised and the snapshots it was sent
  (`crates/server/src/client_log.rs` has the line format): how a retail
  client is measured ([Retail client captures](#retail-client-captures)).

## A retail client against vcod-server

A 1.1 `CoDMP.exe` joining vcod-server (the first pass is
`cod11-server-handshake.md`, "Retail client check"). Two shells:

```
RUST_LOG=debug cargo run -p vcod-server -- mp_carentan
CoDMP.exe +set r_fullscreen 0 +connect 127.0.0.1:28960     # from the 1.1 install
```

Pass: the server logs `connected`, `gamestate, N bytes` and `sent its first
move`, with no `usercmd not parsed` at debug level; the client loads the map;
neither side prints `EXE_SERVER_IS_DIFFERENT_VER`.

| Symptom | Suspect |
|---|---|
| `usercmd not parsed` at debug level | the full-field usercmd branch, INFERRED from disassembly only; table in `docs/protocol-1.1.md` |
| `Illegible server message N` right after the map loads | the missing `svc_EOF` terminator (`ServerNetchan::transmit`) |
| the client disconnects right after the gamestate with another error | the configstring table in `crates/server/src/configstrings.rs` |
| no `connectResponse` | `parse_connect` (`crates/common/src/net/connectionless.rs`) |

## Retail client captures

What only a retail client can show (the usercmds it builds, what it
draws) is captured against vcod-server, which records the client
through `--client-log`. `tools/capture/retail-client/wizard.sh` runs the
session: per step it boots vcod-server (`--vanilla`, `sv_pure` 1, so the
client loads stock paks only) with the step's `client-probes/probe_rc_*`
gametype, prints what to do in the client, waits, checks the capture with
`analyze.py` and goes on. Its header lists the options.

```
COD_DIR=<1.1 install> COD_UO_DIR=<stock 1.5 main/ + uo/ tree> \
    tools/capture/retail-client/wizard.sh [--addr <this box's LAN ip>] \
    [--shots-11 <1.1 install>/main/screenshots] [--shots-uo <UO install>/uo/screenshots]
```

- The client: CoD 1.1 `CoDMP.exe` for the first three steps, United
  Offensive 1.51 `CoDUOMP.exe` for the last two, under Wine here
  (`--addr` defaults to 127.0.0.1) or on a LAN PC. No cfg or binds: each
  step joins with `/connect <addr>:<port>` in the console (port 28963),
  and the probes answer the team and weapon menus for the client.
- Move third-party pk3s out of the client's `main/` and `uo/` for the
  session: on 2026-11-23 a client holding them failed the `--vanilla`
  server's `cp` check and was dropped with `EXE_UNPURECLIENTDETECTED`.
- Screenshots: the probe puts `screenshot rc_<phase>_1; wait 25; ...` in
  the client's `rc_shot` cvar (a server `v`, cod11-hud-protocol.md 0), so
  every phase's console line is the same, `toggleconsole; wait 60; vstr
  rc_shot`. With `--shots-*` the wizard picks the files up itself;
  without, it asks for the step's `rc_*.tga` to be copied over at its end.
- Output: `tmp/captures/retail-client-<date>/<n>-<step>/` holds
  `client.log`, `server.log`, the probe's `games_mp.log` (under `main/` or
  `uo/`), the `rc_*.tga` shots, `analysis.txt` and `DONE`. A rerun skips
  done steps; `--from <step>` redoes from one, `--only` runs one.
- Time: about 3 minutes a step with the client already running, 15 to 20
  for the session.
- `--standin` is the dry run: vcod's probe client joins in the retail
  client's place (`--probe-uo-weapon direct` where the step needs a held
  view or trigger taps from the probe's `PROBE_IN` lines, `--probe-flame`
  as the UO victim), so every server, probe and log step runs without the
  retail client; only the kick and the screenshots stay unmeasured.
- `python3 -m unittest discover -s tools/capture/retail-client` tests
  `analyze.py`'s readers (`tools/lint_tools.sh` runs it).

### Kick: usercmd angles around a shot (1.1)

`probe_rc_kick` spawns the client with the m1 carbine, view level; ten
single hip shots, mouse untouched. Measures which usercmd first carries
the view kick relative to the cmd that fired, and the kick's shape cmd by
cmd (`cod11-combat.md` 15.7, "The frame a shot kicks": the kick the cgame
steps in the frame it predicts the shot rides the next frame's cmd, so
offset 1). `analyze.py kick` prints each shot's cmd-by-cmd pitch and yaw
change from the cmd before it and the first-change offsets.

Fixture: `analyze.py kick-fixture client.log <capture name>` prints it,
per shot whose view comes back (a mouse count inside the kick drops it)
the `cmd` lines from 3 before the `ran` line's `st` (its `ev=159`) to 20
after the angles settle, deduplicated as `analyze.cmd_stream` does (a
packet repeats its predecessor's cmds). The 2026-11-24 take is
`crates/client/tests/fixtures/kick-1.1-retail-client.txt`; its gate,
`play::view::tests::the_retail_clients_kick_rides_its_cmds`, drives
`play::input::PlayInput` and `OnlineView`'s recoil at the cmds' `st`
steps and fires on the shot's cmd, and compares pitch, yaw and roll per
cmd exactly, fitting the yaw draw and the view's rest under a short,
which never reach the wire (`cod11-combat.md` 15.7.1).

### Intermission: hudelems at pm_type 5 (1.1)

`probe_rc_intermission` draws a level hudelem (magenta) and a client one
(green) outside the scoreboard's frame, then `rc_phase intermission` runs
dm's `spawnIntermission`. Three shots alive, three at intermission.
`analyze.py intermission` checks the snapshots' `pm_type` per phase and
samples both boxes on each shot; the alive shots prove the sampling. It
measures whether the 2D pass at `pm_type` 5 (`cod11-hud-protocol.md` 9.1)
draws either kind of hudelem.

Fixture: the verdict per box with the `snap` lines that carried the
elements (`hud=`), so a HUD test builds that frame and asserts the
elements drawn or not; the shots stay in `tmp/`. The 2026-11-24 capture's
is `crates/client/tests/fixtures/retail-client-intermission.txt`: neither
box at intermission (`cod11-hud-protocol.md` 9.1).

### Cursor hint width (1.1 and UO)

`probe_rc_hint` holds the client looking at a floor spot, owning the m1
carbine (`wideListIcon` 1) and the colt (0) with no reserve ammo, and puts
one hidden suspended weapon item there per phase: `none`,
`unowned_wide` (kar98k), `owned_wide` (carbine), `unowned_narrow` (luger),
`owned_narrow` (colt). The playerstate's hint (`snap ... hint=`) is what
the client draws whatever it shows of the item. `analyze.py hint` reads
the icon's left edge in the icon's rows under the hint text, left of where
the gun reaches: the first of 10 units of columns holding a lit grey pixel
the `none` shot lacks. A plain diff against `none` reads 1.1's grass, which
moves between shots, and the item lying in view. Narrow is 300, wide 280,
each plus the art's clear edge (`cod11-hud-protocol.md` 9.12). Measures
whether the owned (ammo icon) range draws wide too.

Fixture: the hint value and the edge per phase; a HUD test asserts the
icon rect for that hint and weapon table. The 2026-11-24 capture's is
`crates/client/tests/fixtures/retail-client-hint.txt`: wide only for the
unowned kar98k, on 1.1 and UO.

### fdc cadence (UO)

`probe_rc_flame` makes the first client (the retail one) the victim and a
second, vcod's `--probe-uo-weapon direct` client the wizard starts, the
flamethrower, pulsing 0.2 s of every 0.5 s, 100 units off; nobody takes
damage. 50 s of `fdc` client commands (`ccmd ... text=fdc`) with their
arrival (`w=`) and whether the flood window dropped them (`ok=0`), and the
`wbuttons` 0x1 flag on every `cmd` (`coduo-diff.md` 19.3, "The flame
report"). `analyze.py fdc` prints the arrival gaps.

Fixture: `analyze.py fdc-fixture CLIENT_LOG` cuts the victim's frames from
the first raised flag to the last `fdc`: each cmd's `serverTime` step, its
`wb` 0x1 and the frames whose packet carried an `fdc`
(`crates/client/tests/fixtures/uo_fdc_retail.txt`). The client test
`the_report_replays_a_retail_clients_flag_and_fdc_frames` runs
`FlameSystem::report` on that clock with fire in reach on the flagged
frames and expects the same flag and `fdc` frames (`coduo-diff.md` 19.3.1).

`client.log` has one line an event: a kind, then `key=value` fields.
`text=` (a client command) and `name=` come last and run to the end of the
line, escaped. `w` is wall milliseconds since the log opened, `svs` the
server's `svs.time`, `st` a usercmd's `serverTime`.

- `enter w svs slot proto addr name`: a client entered the world.
- `move w svs slot seq ack delta n`: a move op, its `n` cmds next.
- `cmd slot st b wb w fl a mv`: one usercmd as decoded (`a` the three
  angle shorts, `mv` forward, right, up).
- `ccmd w svs slot seq ok text`: a new client command; `ok=0` when the
  flood window kept it from the game.
- `ran slot st ev`: the events a cmd's pmove raised, `event:parm`.
- `snap svs slot msg time ct pm_type health weapon hint hud es ev`: a
  snapshot sent; `hint` is `serverCursorHint,Val,String`, `hud` the
  archived and current hudelem counts, `es` the eventSequence, `ev` the
  four event slots as `event:parm`.

## The CoD4 Windows client

The ragdoll and the rest of the cgame run only in the client, so they are
measured on 1.7's `iw3mp.exe` under Wine. `tools/cod4_wine/run.sh [game
args...]` (options in its header) runs it headless and torn off from the
host:

- `unshare -rnm`: no network (the client still joins its own listen
  server; the console logs `Sys_SendPacket: WSAENETUNREACH` once), tmpfs
  over `/tmp/.X11-unix` and `/dev/snd`,
  a KWin `--virtual` compositor with Xwayland of its own, its own D-Bus,
  and ALSA's null PCM as the only sound device (`alsa-null.conf`). The
  client needs a sound device: with every audio driver off it crashed at
  0x4ecf26 in the first runs.
- `COD4_DIR` is only read. The Wine prefix (`prefix/`, made on the first
  run, about 20 s) and the game root (`root/`: the exe and DLLs copied, the
  zones and iwds linked, `players/` and the logs its own) live under
  `COD4_WINE_DIR`, default `tmp/cod4_wine`. Each run's console log, gdb log,
  `SHOTS=1` window grabs land in its `run/`.
- The client gets `+set logfile 2 +set r_fullscreen 0` and then the args.
  From the start to the main menu takes about 15 s and `+devmap mp_crash`
  about a minute more on llvmpipe.
- `GDB_PY=<script>` attaches gdb to the client once its console log opens.
  Wine starts the game detached from `start.exe`, so the script finds it by
  name and a token it puts in the run's environment, waiting until the
  launcher exits or `SECS` runs out (30 s was too short on a loaded
  machine). The pid lands in `run/pid`. Inside the user namespace root holds `CAP_SYS_PTRACE` over
  its own processes, so `ptrace_scope` 1 lets gdb attach to a non-child.
  Wine 11 runs the 32-bit exe in a 64-bit process (new WoW64): gdb sees
  x86-64, breakpoints at the exe's addresses work, `$esp` and the other
  32-bit registers read as the low halves, and displaced stepping has to be
  off. A script's end, or the client's exit, ends the run.
- Traps paid for: `wineserver -w` never returns after `wineboot` (the
  script kills the prefix's server instead); a deep `XDG_RUNTIME_DIR`
  overflows KWin's socket paths and leaves the client with no display
  (the script uses a short one under `/tmp`); a `__iw3mp` file left by a
  crash brings up "Run In Safe Mode?" (the script deletes it); a cfg's
  `wait`s run out during the map load, and `kill` before the client is
  connected prints `Unknown command "kill"`, so commands go in from gdb.
- `fixedtime` pins every frame's msec (`Com_ModifyMsec`, 0x4ffce0) but is a
  cheat dvar: set it after `devmap`, which turns `sv_cheats` on.
- `PROBE_GSC=<probe.gsc>` packs a probe as `maps/mp/gametypes/war.gsc`
  into `root/mods/vcodprobe`, as `tools/run_probe_cod4_gsc.sh` packs it,
  and starts the client with `+set fs_game mods/vcodprobe`; the listen
  server runs it on `+devmap`. Under `fs_game` the console log and
  `games_mp.log` land in the mod's directory.

### A ragdoll from spawn to rest

`tools/re/cod4_ragdoll_gdb.py` drives the client's own player to a death
and dumps world 2 per step (`cod4-player-anims.md` 10.5):

```
COD4_DIR=<1.7 install> RAGDOLL_OUT=$PWD/tmp/ragdoll.txt \
    GDB_PY=$PWD/tools/re/cod4_ragdoll_gdb.py \
    tools/cod4_wine/run.sh +devmap mp_crash +set fixedtime 17
python3 -I tools/re/cod4_ragdoll_summary.py tmp/ragdoll.txt [another dump]
```

- From the first frame `cl_ingame` reads 1 it writes console commands into
  the command buffer by frame count: the team and class menus' answers, a
  `setviewpos` (`RAGDOLL_POS`), and `kill`. The corpse turns ragdoll
  `delayStartRagdoll`'s wait later (`cod4-combat.md` 5.1).
- It logs each body as the slot builds it and each world 2 step after it,
  until the slot goes idle or `RAGDOLL_STEPS` pass, then detaches: with
  `SHOTS=1` the grab shows the body at rest. About 5 minutes.
- The first ragdoll after the map load is the one to keep: each map load's
  `Phys_Init` resets the solver's seed to 0x89abcdef, and the dump's
  `world` line shows it.
- The death is at a known frame, not a known pose: the corpse's start pose
  and velocities change from run to run, so a fixture holds the start
  state with the steps.
- Each body's line is followed by a `bone` line: its length, its mass and
  the two pose snapshots the build read, what `ragdoll_ab` builds the
  port off. One run on a loaded machine timed its loopback connection
  out during the map load (`EXE_TIMEDOUT`, back at the menu); the rerun
  with `+set sv_timeout 600 +set cl_timeout 600 +set cl_connectTimeout
  600` before `+devmap` went through.
- `RAGDOLL_SKEL=1` also logs the corpse's DObj (its models' bone names),
  its entity at the build and its whole skeleton after each frame's
  last pose, from the frame its ragdoll is made (`cod4-player-anims.md`
  10.7.2). Add `+set scr_player_forcerespawn 0` before `+devmap`: with
  the default 1 the player respawned 2 s after the kill, the view left
  the corpse and the renderer stopped posing it, so the last pose of
  each later frame was the ragdoll's own partial one (30 bones of 116).
  The skeleton breakpoints arm once the corpse's DObj is known, as every
  DObj's pose stops at them. The first run, with them armed from the
  start, timed its loopback connection out during the map load; the
  rerun armed them late and added `+set sv_connectTimeout 600`.
- `RAGDOLL_TRACES=1` also logs each trace the ragdolls and the physics
  sweep run while the dump runs, its arguments and the `trace_t` it
  filled (`trace` lines), and the tunnel test's bone traces from the
  build on (step 0): before 2026-11-28 the driver logged from the first
  body, after them. A corpse killed standing on the ground sweeps
  without a hit; `RAGDOLL_POS="207 2291 1500 0"` drops it from 1200 up,
  and its sweeps meet the ground on steps 87 to 93. Killed facing -x 16
  units from a wall at +y (`980 -270 182 180`), its build pose reaches
  the wall's foot and one bone trace hits (the bone take). The build
  pose's joints lie 4 to 37 units to the player's right, from 16 behind to
  34 ahead (cod4-gsc.md 3.6.9's slope try): pick the spot with
  `ClipMap::trace_client` first.
- A fresh `COD4_WINE_DIR` starts its profile on `dm`: the first run on
  mp_carentan restarted the map as `war` after the connect, and the
  loopback connection timed out in the reload. Put `+set g_gametype war`
  before `+devmap`.
- The format and the committed takes: `crates/cod4/tests/fixtures/README.md`.

### Worlds 0 and 1 from the first push to rest

`tools/re/cod4_phys_gdb.py` is the ragdoll driver's twin for the other
two ODE worlds: 0 (the map's dynents) and 1 (launched parts and FX
models), `cod4-gsc.md` 3.6.2. One run, one world, one scenario:

```
COD4_DIR=<1.7 install> PHYS_OUT=$PWD/tmp/phys.txt PHYS_WORLD=0 \
    PHYS_SCENARIO=round PHYS_POS="1035 816.1 198.7 90" PHYS_PITCH=46.4 \
    GDB_PY=$PWD/tools/re/cod4_phys_gdb.py \
    tools/cod4_wine/run.sh +set sv_timeout 600 +set cl_timeout 600 \
    +set cl_connectTimeout 600 +set sv_connectTimeout 600 \
    +set scr_game_playerwaittime 1 +set scr_game_matchstarttime 1 \
    +devmap mp_crash +set fixedtime 17
python3 -I tools/re/cod4_phys_summary.py tmp/phys.txt [--trim OUT]
```

- The driver joins a team as `specops_mp,0` (the MP5: one round a frame),
  turns `god` on, puts the eye at `PHYS_POS` with `setviewpos`, adds
  `PHYS_PITCH` to the view's pitch by writing `cl.viewangles`
  (0xc84fd8), and at `PHYS_AT` (frame 700) fires one round (`round`),
  `PHYS_FIRE` frames of them (`burst`) or throws a frag held 30 frames
  (`frag`).
- `setviewpos x y z yaw` takes the eye's position, not the feet's, and
  sets the pitch to 0. A player in `noclip` cannot fire: the first takes
  floated with it and their rounds never reached `DynEntCl_EntityImpactEvent`
  (the driver's `# frame F round leg` line). Without the two
  `scr_game_*` dvars the round is still in its prematch at frame 700 and
  the weapon does not fire.
- `sv_connectTimeout` 600 as well: at its default 45 the loopback join
  timed out during the map load on a loaded machine. Two clients at once
  on one machine timed out even with it; run one at a time. At a load
  average past 70 one client timed out at 600 too; the four at 1800 held
  (the copy paper take).
- Pick a spot with `vcod_cod4::collision::ClipMap::trace` from the eye
  to the prop's centre before a run: a run costs 5 to 10 minutes here,
  and a blocked line costs a run.
- It dumps from the first body of the world to `PHYS_QUIET` (30) steps
  with every body asleep or gone, or `PHYS_STEPS` (600). The contact
  breakpoints log only the steps in `PHYS_CONTACTS` (default 1-40),
  counted from the first body or, with `PHYS_CONTACTS_FROM=launch` (any
  creator the `made` lines name), from that creator's first body.
  A world 0 body is destroyed the step after it sleeps, so its lines stop
  there. `PHYS_CONTACT_IDS` keeps only the named bodies' contact lines.
- `PHYS_PLACE="ID=W,...;..."` puts a body at a pose of its own before its
  first step: 19 hex words (position, quaternion with w first, the
  rotation's three rows of four), its velocities and accumulators zeroed
  and its geoms marked moved. The scenario only wakes it, so a prop drops
  where retail never puts one (the shards take: two barrel shards over a
  step edge). `part_edges`' drops give the words.
- `PHYS_TRACES=1` logs each after-frame sweep (the `CM_Trace` call at
  0x5a6aea) and the `trace_t` it filled, as the ragdoll driver's
  `RAGDOLL_TRACES`. A shard put flat over a terrain ridge's edge falls
  straight onto it, and the sweep that catches it ends on the client's
  edge kernel; `ragdoll_ab::sweeps_as_retails` replays the lines (the
  edges take, the fixture README).
- A long take's body lines thin out with `cod4_phys_summary.py --every
  K`: every Kth step, and each body's first and first asleep step.
- Every effect started from frame `PHYS_FX_FROM` (default `PHYS_AT`)
  gets a `# frame F fx NAME` line, and a run whose world has no body
  `PHYS_GIVEUP` (600) frames past the action ends there. A frag held 30
  frames explodes about 230 frames past its release. On mp_crossfire's
  upper floor at (5752, -1226, 160), wood by the clip map though drawn
  as tiles, no effect started in the 600 frames past the throw; the
  wood take's mp_backlot floor did (the fixture README).
- The format and the committed takes: `crates/cod4/tests/fixtures/phys/README.md`.

### A script trace on the client's own server

`iw3mp.exe`'s listen server runs the game's scripts in the client, so a
probe's `playerPhysicsTrace` runs the client's `CM_Trace` (0x4f4d30,
cod4-collision.md 3.6). `tools/re/cod4_trace_client_gdb.py` is
`cod4_trace_gdb.py`'s twin there:

```
COD4_DIR=<1.7 install> TRACE_OUT=$PWD/tmp/traces.txt TRACE_N=400 \
    GDB_PY=$PWD/tools/re/cod4_trace_client_gdb.py \
    PROBE_GSC=crates/cod4/tests/fixtures/gsc/border_take_client/probe.gsc \
    tools/cod4_wine/run.sh +set sv_timeout 600 +set cl_timeout 600 \
    +set cl_connectTimeout 600 +set sv_connectTimeout 600 \
    +set g_gametype war +devmap mp_crash
```

- The map loads and the probe runs before gdb is attached: the first
  tries logged nothing while `games_mp.log` read `PROBE done`. The
  script waits for `cl_ingame`, writes `map_restart` into the command
  buffer on the 30th frame in the game, and the probe runs again under
  the watch.
- Each call is one line, the arm the last store that changed the
  fraction lies in. gdb reports a write watchpoint only when the value
  changes, so a 0 stored over a 0 names no arm; `TRACE_WRITES=1` also
  logs each change of the normal's x, which names the arm that ended a
  sweep within reach.
- About 6 minutes for 400 sweeps on a loaded machine, the map load
  included.

## The CoD1 Windows clients

`WINE_GAME=cod1 tools/cod4_wine/run.sh [game args...]` runs 1.1's
`CoDMP.exe` from `COD_DIR` the same way: `unshare -rnm`, the KWin
`--virtual` compositor, ALSA's null PCM, GL on llvmpipe. Its state is
`COD1_WINE_DIR`, default `tmp/cod1_wine`. `WINE_GAME=cod15` runs 1.5's
`CoDMP.exe` (state `COD15_WINE_DIR`, default `tmp/cod15_wine`) and
`WINE_GAME=uo` UO's `CoDUOMP.exe` (`CODUO_WINE_DIR`, `tmp/coduo_wine`).

- `COD_DIR` names the paks: 1.5's `main/`, and for `uo` UO's `uo/` beside
  it, so the stock-only tree the 1.5/UO suites use works. The exe, its
  DLLs and the module DLLs in `main/` (`uo/`) come from `COD_EXE_DIR`,
  default `COD_DIR`.
- A `ddraw.dll` beside the exe stays out of the game root: none of these
  games ships one, and a third-party one stopped 1.5's client at an
  `Unsupported game` box.
- UO writes `uo/`: its config is `uo/uoconfig_mp.cfg`, its log
  `uo/console_mp.log`, its demos `uo/demos/`.

- The game root copies the exe and DLLs, `main/`'s module DLLs and
  `codkey`, and links the stock `pak*.pk3` and `localized_*.pk3`. The
  install's other pk3s and its `config_mp.cfg` stay out: the run writes a
  `config_mp.cfg` of its own (windowed, `r_mode 4`).
- `DEMOS=<file>...` copies demos into `main/demos/`. The console log is
  `main/console_mp.log`, copied into `run/`.
- `run.sh` sets `MESA_EXTENSION_MAX_YEAR=2003`: with Mesa's whole extension
  list the client's log stopped after `GL_VERSION` (`cod11-demos.md` 9.4.4).
- Offline the client logs `Sys_SendPacket: WSAENETUNREACH` for the
  auto-update server and `Couldn't resolve address` for the MOTD, then
  carries on. The main menu comes up in about 30 s.
- `tools/cod1_retail_demo.sh [1.1|1.5|uo]` plays a vcod-written demo in
  that build's client (`cod11-demos.md` 9.4).

### Retail screenshot diffs

`tools/retail_shot_diff.sh` holds one demo frame in 1.1's client and in
vcod and diffs the two `screenshot` TGAs with `tools/shot_diff.py`. Both
clients read the paks and the demo from run.sh's game root, so the view is
the same to the pixel. Options are in the script's header.

```
COD_DIR=<1.1 install> tools/retail_shot_diff.sh --mask 280,505,560,600 --mask 330,0,470,70
```

- Both run windowed (800 x 600 by default), so each shot is the framebuffer
  before the ramp (`cod11-demos.md` 10.4). Shots repeat byte for byte
  from run to run on both sides. A run takes one to two minutes.
- The default demo is the retail-server fixture `demo.dm_1`. Its first
  frame is a spectator over mp_carentan's trees. The masks leave out the
  HUD: vcod's CoD1 HUD has no `cg_draw2D`, and its spectator HUD differs
  from retail's.
- `shot_diff.py` prints each shot's mean colour, B minus A per channel,
  per-pixel spread, and a verdict over 16-pixel blocks of mean luma: more
  than 5% of blocks off by more than 6 steps fails. `--out` writes a map:
  red where vcod is brighter, blue where it is darker.
- A frame of a chosen spot needs a demo recorded there. `+devmap` with
  `setviewpos` stops at the team menu, which covers the view.
- Full screen, retail's shots carry the display ramp at any `r_gamma`
  under Wine (`cod11-demos.md` 10.4.1). vcod's full screen still needs a
  display of the shot's size. Inside a nested KWin `--virtual` output it
  hung before its first queued command, so the script compares windowed
  only.

## Public servers and the master

- vcod's browser and heartbeat use `master.cod.pm`, whose operator allowed
  it: ports 20510 (CoD1, protocols 1-6), 20610 (UO, 21 and 22), 20710 (CoD2,
  115-118), 20810 (CoD4).
- Ask `getservers <protocol> full empty` with one protocol, never 0 (all
  games), at most once a second (`net::master::master_send_allowed`). A list
  may come in several packets ending `\EOT`, the last `\EOF`.
- Retail's Activision masters are not asked for lists. The client's one
  packet to them is `getKeyAuthorize`, sent only with a key set
  (`VCOD_CDKEY`, 1.1's `main/codkey`) and only to a server off the LAN
  (`net::cdkey`). Tests and probes on loopback never send it, and no test may
  set `VCOD_CDKEY`.
- A 60-100 s spectator capture during a round shows every combat event.

## The probe client

`vcod --net-probe <ip:port>` is a headless client that joins, prints a
per-second snapshot summary, and dumps captures to `tmp/`. Each scripted mode
(`--save-*`, `--probe-*`) is documented on its flag in
`crates/client/src/probe.rs`, `ProbeArgs` (`vcod --help`, under "Probe flags"): what it does, which fixture it
writes, which gsc probe it pairs with. The fixture paths are fixed at build
time under the checkout the binary was built from, so the fixture modes need
a source build; a release binary writes to its build machine's path. A multi-shell recipe (gsc probe,
target client, shooter client, `+set` cvars, start order, `--probe-secs`) is
in the header of the fixture it produced. Some header text is fixed, not
read off the run: the "Retail CoD <build>" label (picked from the protocol
version, so a vcod-server gets it too), most `sv_maxclients 8, sv_pure 0`
lines, and the slope recipes' `<probe>`, `<script>` and `<type>`. Correct
them by hand before committing a fixture. `--net-probe --game cod2` and
`--game cod4` probe those servers through `play::cod2` and `play::cod4`.
Every probe flag needs `--net-probe` (clap rejects it alone), and a CoD2 or
CoD4 probe refuses one it does not read: CoD2 reads `--probe-team`,
`--probe-weapon` and `--probe-secs`, CoD4 `--probe-team` and `--probe-secs`
(plus `--team` and `--class`).

- Both servers treat loopback and private addresses as LAN and skip rate
  pacing for them. `tools/offlan_capture.sh retail|ours <dir>` runs a server
  and the probe in two rootless network namespaces with public test
  addresses and logs every datagram. `--probe-rate` / `--probe-snaps` set the
  probe's userinfo. `tools/cod4_offlan_capture.sh` does the same for CoD4,
  with a stand-in authorize server that accepts every client, one join per
  `sv_fps:snaps` pair (cod4-server-frame.md 12).
- Build a new mode on the probe's helpers, which encode retail's input rules:
  - the loop echoes `ps.weapon` in every cmd (a different byte reads as a
    holster request);
  - a weapon switch rides every cmd until `ps.weapon` carries it
    (`VehicleProbe::weapon`);
  - fire is tapped at least `fireTime` apart (`HitProbe::cmd`; stock rifles
    and pistols are semi-automatic);
  - joining goes through `JoinProbe`, which re-answers the team menu after
    every gamestate and `n`.

  Captures from before 2026-09-02 carry fake putaways at reload, stance
  changes and jumps.
- Space client commands past 800 ms yourself; nothing on the client enforces
  it. Retail silently drops non-exempt commands (including bare `score`)
  inside the flood window. `team `, `score ` and `mr ` (with the space) are
  exempt.
- An event lives four slots in the ring, so a transient needs a `!trace` per
  snapshot, not a settled sample.
- Two probes on one server see each other's entities, so a two-client
  question doesn't need two retail clients. The entity list is
  position-dependent (protocol-1.1.md, "Which entities a client is sent").

### Fixtures are retail evidence

Most modes write into `crates/server/tests/fixtures/` under a fixed name.
A write onto a file that is already there, tagged or not, is refused
without `--overwrite-fixture`, so a run against vcod cannot replace the
evidence by accident; the refused capture is kept under `tmp/` with the
fixture's file name. Retaking a fixture is `--overwrite-fixture`;
`--capture-tag` names a second run. A probe that ends on an error still
sends `disconnect`, so the server does not hold a ghost player.

A mode leaves the probe once a gate replays its captures. A recipe that names
such a flag runs at the commit that
`crates/gsc/tests/fixtures/semantics/client-probes/README.md` gives, "Modes
that left the probe".

`--save-fixture` / `--save-snapshots` rewrite the parser's byte-exact
captures in `crates/common/tests/fixtures/net/`.

- The `*-delta.bin` pair came from a lone spectator on `run_server.sh
  mp_carentan` with `SNAP_CAPTURE_TARGET` raised to 400 and the files renamed
  by hand. The gate in `net/snapshot.rs` pins the frame counts, so a refresh
  hits the same count or updates the assertions.
- `--capture-tag <tag>` writes the pair as `*-<tag>.bin` and captures for all
  of `--probe-secs`.

| Pair | Recipe |
|---|---|
| `*-1.5.bin` | two spawned probes on `COD_VERSION=1.5 tools/run_server.sh mp_carentan` |
| `*-uo.bin` | a following spectator beside an axis probe on `COD_VERSION=uo tools/run_server.sh` (recipe on `protocol_22_capture_reencodes_and_maps`) |
| `*-uo-tank.bin`, `*-uo-jeep.bin` | the driver of a `--probe-vehicle` crew (`coduo-diff.md` 18) |
| `*-uo-overheat.bin` | the same crew with a `--probe-vehicle overheat` gunner |
| `*-uo-quake.bin`, `*-uo-flame.bin`, `*-uo-arty.bin`, `*-uo-smoke.bin`, `*-uo-mg.bin`, `*-uo-satchel.bin`, `*-uo-bazooka.bin`, `*-uo-bazooka-draw.bin` (under gdb) | a spectator following a shooter under `client-probes/probe_uofx`; arty, smoke, mg and satchel with `--probe-uo-weapon`, the satchel with the smoke script (`coduo-diff.md` 19, 21) |
| `*-uo-turret.bin` | a spectator following a `--save-turret` gunner on `client-probes/probe_turret` (`coduo-diff.md` 19) |
| `*-uo-wreck.bin` | a spawned probe watching `client-probes/probe_vehwreck` kill a tank (`coduo-vehicles.md` 15) |
| `*-panzer.bin`, `*-panzer-wall.bin` | a spectator following a `--probe-weapsel` panzerfaust shooter on 1.1d under `client-probes/probe_panzer` (`cod11-combat.md` 13.6) |
| `*-sd-far.bin` | a spectator `client-probes/probe_lookat` holds out of bombzone_A's PVS (`probe_far 1`) while the `--probe-defuse` / `--probe-plant` pair plays the S&D round on 1.1d (`cod11-sound-system.md`, the playSound broadcast) |
| `*-15-turret.bin` | a spectator following a `--save-turret` gunner on 1.5b under `client-probes/probe_turret` (`cod11-turrets.md` 14.3) |
| `*-turret-hit.bin` | a 1.1d `--save-turret` gunner's own snapshots while a `--save-hit` probe shoots him off the gun (same section) |
| `*-follow-1.1.bin` | a 1.1d spectator following a `--save-hit` shooter under `client-probes/probe_passthru` (`cod11-spectator-follow.md` 11.1) |
| `*-demo.bin`, `*-demo-1.5.bin`, `*-demo-uo.bin`, `demo*.dm_<n>` | `--save-demo --probe-slope --probe-team allies` beside a `--probe-slope --probe-team axis` probe, on 1.1d and 1.5b mp_carentan and UO mp_cassino. The snapshot file holds every message, and the `.dm_<n>` is the probe's own `tmp/probe-<tag>.dm_<n>` (`cod11-demos.md` 9.2) |
| `*-doors-11.bin`, `*-doors-15.bin`, `*-doors-uo.bin` | a `--probe-uo-weapon direct` client under `client-probes/probe_doors` on mp_carentan with six submodels' entities replaced by `crates/server/tests/fixtures/doors/mp_carentan-doors.ent`, on 1.1d, 1.5b and UO; recipe in the headers of `crates/server/tests/fixtures/doors/mp_carentan-dm-doors*.txt` (`cod11-movers.md` 26) |
| `*-portals-11.bin`, `*-portals-15.bin`, `*-portals-uo.bin` | a `--probe-uo-weapon direct` client under `client-probes/probe_portals` on mp_carentan with four submodels' entities replaced by `crates/server/tests/fixtures/portals/mp_carentan-portals.ent` and its leafs split into two areas, on 1.1d, 1.5b and UO; recipe in the headers of `crates/server/tests/fixtures/portals/mp_carentan-dm-portals*.txt` (`cod11-movers.md` 26.11) |
| `*-dyingpose.bin`, `*-dyingpose-1.5.bin`, `*-dyingpose-uo.bin` | a `--probe-team axis --probe-yaw 90` client under `client-probes/probe_dyingpose` on mp_carentan, on 1.1d, 1.5b and UO; recipe in the headers of `crates/server/tests/fixtures/dyingpose/mp_carentan-dm{,-1.5,-uo}.txt` (`cod11-combat.md` 5.2, 16.4) |
| `*-corpseblast.bin`, `*-corpseblast-1.5.bin`, `*-corpseblast-uo.bin` | a `--probe-team axis --probe-uo-weapon throw` client under `client-probes/probe_corpseblast` on mp_carentan, on 1.1d, 1.5b and UO; recipe in the headers of `crates/server/tests/fixtures/dyingpose/mp_carentan-dm-corpseblast*.txt` (`cod11-combat.md` 5.2) |
| `*-follow-stance.bin`, `*-follow-stance-uo.bin` | a `--probe-follow --save-snapshots` spectator (client 1) following a `--probe-fall --probe-fall-prone 90` client 0 under `client-probes/probe_pronedrop` (`+set probe_teleport 1`) on mp_carentan, on 1.1d and UO (`cod11-mantle.md`, "The forced-stance events"; the probe's recipe in `client-probes/README.md`) |
| `*-skyrocket.bin`, `*-skyfrag.bin` | `client-probes/probe_skyshot`'s sky part on 1.1d mp_carentan by the recipe in the gsc's header: `+set probe_weapon panzerfaust_mp` with `--probe-uo-weapon aim` for the rocket, `fraggrenade_mp` with `throw` for the frag (`cod11-combat.md` 13.6) |
| `*-uo-blasttank.bin`, `*-uo-fragtank.bin`, `*-uo-blastjeep.bin`, `*-uo-fragjeep.bin` | the `--probe-uo-weapon direct` shooter under `client-probes/probe_vehblast`, a bazooka or a frag on an empty Panzer IV on mp_cassino or Willys on mp_peaks; recipe in the headers of `crates/server/tests/fixtures/vehicles/{mp_cassino-blast-tank,mp_peaks-blast-jeep}-{rocket,frag}-uo.txt` (`coduo-vehicles.md` 13) |
| `*-uo-mine.bin` | the watcher beside a `--probe-fall` victim under `client-probes/probe_minefield` (`+set probe_field 1`) on UO mp_pavlov; recipe in the header of `crates/server/tests/fixtures/triggers/mp_pavlov-uo-mine-victim.txt` |
| `*-uo-satchelshot.bin`, `*-uo-satchelchain.bin` | the `--probe-uo-weapon direct` shooter under `client-probes/probe_satchelshot` on UO mp_cassino, the chain with `+set probe_shoot 0 +set probe_turn 10`; recipe in the headers of `crates/server/tests/fixtures/missiles/mp_cassino-satchel{shot,chain}-uo.txt` (`coduo-diff.md` 21) |
| `*-uo-shellfuse.bin` | the `--probe-vehicle sit` driver under `client-probes/probe_shellfuse` on UO mp_kharkov; recipe in the header of `crates/server/tests/fixtures/vehicles/mp_kharkov-shell-fuse-uo.txt` (`cod11-combat.md` 13.7) |
| `*-uo-shellveh.bin` | the `--probe-vehicle sit` driver of a 2026-10-15 run of `client-probes/probe_vehicle_shell` on UO mp_kharkov; the header of `crates/server/tests/fixtures/vehicles/mp_kharkov-tank-shell-uo.txt` gives a later run's recipe, whose log repeats that run's (`coduo-vehicles.md` 13) |

`cargo run -p vcod-common --example event_dump` prints a capture's events in
the wire's numbering.

### Probe timing modes

- `--probe-uo-weapon` and `--probe-vehicle` send cmds at 60 Hz (0, 16 and 32
  or 33 ms past each frame's time; `ProbeHold::sixty` where a held trigger's
  fire rate matters, cod15-movement.md 6). Each holds the view of its first
  spawned snapshot (or of the use tap), rebased on `delta_angles`.
- Against a gsc `setPlayerAngles` every frame, that rebase lags by the link,
  so where the rounds go rides the client's timing and repeats neither on
  retail nor on vcod. In-process (`tests/common::ProbeHold`) only a frame's
  first cmd takes the gsc's view.
- `--probe-uo-weapon aim` (`ProbeHold::aim`) sends every cmd at the
  snapshot's view, which a gsc steers round for round: measure with that
  (`coduo-vehicles.md` 13).
- `--probe-uo-weapon direct` does the same and takes its buttons, lean and
  stance from the gsc's `iPrintLn("PROBE_IN ...")` lines, so a phase starts on
  the server's clock (`client-probes/probe_leanhit`). Take a new combat scene
  this way: the script places the players, turns their view and pulls their
  triggers. `client-probes/probe_ownline` mounts and sweeps a gunner.
- `--probe-vehicle seats|drive --save-slope` writes a seated capture whose
  snapshot lines carry the vehicle's whole entity state (`veh=`), what
  `vehicle_ab` replays on vcod (recipe in `coduo-vehicles.md` 8 and 14). It
  starts 3 s past the weapon pick, after the seat. `--slope-from-spawn` logs
  from the spawn, whose pick sets the seat's `legsAnim` toggle (13).

- `--probe-fall`, `--probe-ride`, `--probe-vehicle`, `--probe-uo-weapon`
  and `--probe-items` print `CMDS` lines (every cmd's time, input changes,
  each snapshot's `commandTime`) and one `SPAWNED` line (the first spawned
  snapshot's time, origin, view and velocity). A gate replays them on the
  capture's clock: ours runs alone until its spawn or placement lands on
  the capture's time (`vehicle_die_ab`, `vehicle_runover_ab`,
  `itemdrop_ab`), then sends the cmds through `ProbeHold::framed` with
  `times` and `ran`. A placement in the spawn's frame keeps the velocity
  the cmds run at the spawn point left, which the gate hands ours from
  `SPAWNED` (`Server::test_set_client_velocity`, cod11-combat.md 2.1).
  Each line logs the move too, `mv=<k>:<forward>:<right>` set on cmd `k`
  and kept by the cmds after it, like `in=`; `common::cmds_moves` reads
  it, and a gate replays it as logged. A capture from before `mv=` has
  none: `--probe-vehicle` times its steps on its wall clock from the
  spawn and `in=` logs no forward key, so a gate takes a step's keys on
  the cmds `common::cmds_script_ms` puts in it, never at a `serverTime`
  offset (coduo-vehicles.md 11.6.1).

### Receive order

Two probes on one server answer the same snapshot within microseconds, so
neither their stamps nor their send clocks (`w=`) say whose packet the
server ran first. Run it with `+set showpackets 1`: its console then has
one `recv` line per packet in the order the server ran them
(cod11-server-handshake.md, "Receive order", has the addresses and the
captures that checked it).

- The print names no client. Each probe's `CMDS` lines carry the netchan
  sequence of each cmd's message (`q=`), and the line's `s=` is that sequence; two clients joined seconds
  apart sit about 180 sequences apart. `Client <n> connecting` marks
  where slot n's sequences start.
- `tools/recv_order.sh <homepath>/<game dir>/console_mp_server.log`
  prints the order as the `RECV` lines a fixture carries, and
  `common::cmds_read` matches them to each client's cmds. Run the server
  and both probes inside one `unshare -rn` (the recipe in
  `mp_carentan-leanhit-turn.txt`'s header).

### On 1.5 and UO

On 1.5 (protocol 6) and UO (22) every mode reads through the connection's
protocol (`probe::wire()`): netfield tables, configstring blocks, the event
ring and temp entities, means of death.

- Event ids and means of death print in 1.1's numbering, as `pm_flags` and
  `eFlags` do once decoded. A UO-only event prints as `EV_FOREIGN | id`. UO's
  `EV_BULLET_HIT` and projectile explodes print as the client keeps them
  (`EV_UO_*`): as the small hit and the grenade and rocket no-marks explodes.
- `eType`, configstring slots and weapon indices stay the wire's.
- A fixture-writing mode refuses to run off 1.1 without `--capture-tag`. Both
  servers load mp_carentan, so give each its own tag.
- A fixture-writing mode also ends at the gamestate when the serverinfo's
  `mapname` or `g_gametype` holds anything but letters, digits and `_`: the
  two name the fixture file.
- Run on both retail servers: the join, `--save-playerstate`,
  `--save-configstrings`, `--probe-target` with `--save-hit`,
  `--probe-follow`, `--probe-compass`, `--probe-edge watch`. On 1.5 also `--probe-items` beside
  `COD_VERSION=1.5 tools/run_probe.sh client-probes/probe_itemdrop`.
- `run_probe.sh` takes `COD_VERSION=uo`. Of the modes that pair with a
  `client-probes/` gametype these have run there:
  - `--probe-flame` beside `probe_flame` (`coduo-diff.md` 19, "The flame
    report");
  - `--probe-items` beside `probe_itemdrop`, `probe_respawnsign` and `probe_fragcount`
    (`cod11-items.md` 4.1, 14.7);
  - `--save-scripted` beside `probe_dom`, `probe_hq`, the endings
    `probe_{ctf,dom,hq,bas}end`, `probe_ctftime`, `probe_tdmend`,
    `probe_tdmskip`, `probe_hqtime`, `probe_bastime`, `probe_domtime`,
    `probe_tdmrank` and
    `probe_menuclock`;
  - `--probe-say` beside `probe_threadorder`;
  - `--probe-uo-weapon direct` beside `probe_rise`.

## The A/B gates

`crates/server/tests/*_ab.rs` replay a retail fixture's inputs on vcod and
diff the result. CoD2's and CoD4's gates sit beside their code
(`crates/server/src/game/cod2_*_ab.rs`, `crates/server/src/cod4/*_ab.rs`)
and in their crates (`crates/cod2/tests/*_ab.rs`, `crates/cod4/tests/moves_ab.rs`).

- Where a gate tolerates rows, it names them in a `*GAPS` constant with the
  research section that explains each.
- A gate's assert prints both sides' values, so a gate has no print switch.
  The few left (`TURRET_REPORT`, CoD4's `MOVES_TRACE`) are named in a
  research doc beside what was measured with them.
- Gates that need paks skip without `COD_DIR`.
- A CoD1 gate boots through `common::Boot` (map, gametype or its own
  `common::cfg` config, a probe's gsc as the gametype script, cvars, the
  wire, and a `prep` hook for spawn pins, a seed or a start clock) and
  drives one probe client through `common::run_probe`, its per-frame cmds
  and server commands through `common::ProbeHooks` (`DirectInput` for
  `--probe-uo-weapon direct`). A capture recipe's `+set`s come from
  `common::recipe_sets`. The gates that patch the map's bytes, build their
  world by hand or drive two clients or a custom frame keep their own
  boot or loop.
- A gate on a client probe whose watcher sleeps before it polls runs the
  server alone for `common::PROBE_JOIN_MS` before its client connects, as
  retail's client joined late. A body's idle clip runs from the spawn, and a
  spawn before the first poll put `linkto_ab`'s bones a quarter second off
  retail's (`cod11-movers.md` 15).

### The client's gates

- `crates/client/src/play/replay.rs` replays slope captures as vcod's own
  body, one frame per cmd, and the committed snapshot captures as a follower,
  through the prediction, `play::events::frame_events`, the kick, the effect
  resolver and the sound cues, each shot played once. A new step in the
  frame's event path goes in `frame_events` so the replay runs it.
- `crates/client/src/play/loopback.rs` plays vcod-server itself, in process,
  through the same frame (clock, cmd packets, prediction, events, kick) and
  counts each round fired against the ammo the server took.
