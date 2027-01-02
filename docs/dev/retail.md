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
- `tools/run_probe_cod2_gsc.sh <probe.gsc> [map]` and
  `tools/run_probe_cod4_gsc.sh <probe.gsc> [map]` are `run_probe.sh` for CoD2
  and CoD4: they boot the server inside `unshare -rn` with no client and print
  the `PROBE` lines. Their headers have the variables: console commands over
  rcon (`RCON`), a client started in the namespace (`CLIENT`), a gdb script
  (`GDB_PY`), and what a run trips over. A CoD1 probe runs unchanged on CoD4.
- CoD4 1.7 has no stance builtin, and a test client's cmd is random: it turns,
  walks and may fire (`sv_botsPressAttackBtn`).
  `tools/re/cod4_body_stance_gdb.py` holds its stance or presses its keys on a
  `PROBE body` line; `tools/re/cod4_trace_gdb.py` logs each trace builtin
  (cod4-collision.md 3.4).
- Run the retail CoD2 and CoD4 Linux servers only inside `unshare -rnm`, with
  its own hosts file and an empty `/run/systemd/resolve` (cod4-handshake.md 7):
  in a bare `unshare -rn` the master server's name still goes to the resolver.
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

Each step's probe header says what it sets up, `analyze.py <step>` prints the
verdict and exits 1 when the capture cannot answer. `hint` runs on 1.1 and UO,
`fdc` on UO, the others on 1.1.

| Step, probe | Measures | Fixture (`crates/client/tests/fixtures/`), made by |
|---|---|---|
| `kick`, `probe_rc_kick`: ten hip shots, the mouse untouched | which usercmd carries the view kick, and its shape (`cod11-combat.md` 15.7.1) | `kick-1.1-retail-client.txt`, `analyze.py kick-fixture client.log <capture name>` |
| `intermission`, `probe_rc_intermission` | which hudelems the client draws at `pm_type` 5 (`cod11-hud-protocol.md` 9.1) | `retail-client-intermission.txt`, by hand off `analyze.py intermission` |
| `hint`, `probe_rc_hint` | how wide the cursor hint's icon is for an owned and an unowned weapon (`cod11-hud-protocol.md` 9.12) | `retail-client-hint.txt`, by hand off `analyze.py hint` |
| `fdc`, `probe_rc_flame`: 50 s, a vcod client as the flamethrower | the flame report's cadence (`coduo-diff.md` 19.3) | `uo_fdc_retail.txt`, `analyze.py fdc-fixture client.log` |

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
- `DEMOS=<file>...` copies demos into the same mod folder, because 1.7 opens
  no loose file under `main/` (`cod4-demos.md` 11).
- A profile whose `sys_configSum` or `com_recommendedSet` is not this run's
  brings up "Set Optimal Settings?" in a box and waits. Delete
  `root/players/profiles/<profile>/config_mp.cfg` before a run that must not
  stop there. A fresh profile takes `configure_mp.csv`'s settings, 1024x768
  and four samples among them, and the command line's sets come after those.
- `DVARS_OFF=<address>...` clears bool dvars in the client's memory, for a
  cheat dvar in a demo, which turns no cheats on.

The three gdb drivers below run the client's own player or script from the
first frame in the game. Each one's header has the command and its variables.
What has cost runs:

- The loopback join times out during the map load on a loaded machine
  (`EXE_TIMEDOUT`, back at the menu). Put `+set sv_timeout 600 +set cl_timeout
  600 +set cl_connectTimeout 600 +set sv_connectTimeout 600` before `+devmap`,
  1800 at a load average past 70, and run one client at a time: two timed out
  all the same.
- A fresh `COD4_WINE_DIR` starts its profile on `dm`. The map then restarts as
  `war` after the connect, and the join times out in the reload: put `+set
  g_gametype war` before `+devmap`.
- `setviewpos x y z yaw` takes the eye's position, not the feet's, and sets the
  pitch to 0. A player in `noclip` cannot fire. Without `+set
  scr_game_playerwaittime 1 +set scr_game_matchstarttime 1` the round is still
  in its prematch at frame 700, and the weapon does not fire.
- A run takes 5 to 10 minutes, and a blocked line costs one: trace from the eye
  to the target with `vcod_cod4::collision::ClipMap` first.

### A ragdoll from spawn to rest

`tools/re/cod4_ragdoll_gdb.py` drives the player to a death and dumps world 2
per step until the slot goes idle (`cod4-player-anims.md` 10.5);
`cod4_ragdoll_summary.py` reads the dump. The format and the committed takes:
`crates/cod4/tests/fixtures/README.md`.

- Keep the first ragdoll after a map load: each load's `Phys_Init` resets the
  solver's seed to 0x89abcdef, which the dump's `world` line shows.
- The death is at a known frame, not at a known pose: the corpse's start pose
  and velocities change from run to run, so a fixture holds the start state
  with the steps.
- With `RAGDOLL_TRACES=1` a corpse killed standing on the ground sweeps without
  a hit. `RAGDOLL_POS="207 2291 1500 0"` drops it from 1200 up, and its sweeps
  meet the ground on steps 87 to 93. For a bone trace that hits, kill it by a
  wall: the build pose's joints lie 4 to 37 units to the player's right, from
  16 behind to 34 ahead (`980 -270 182 180`, the bone take).

### Worlds 0 and 1 from the first push to rest

`tools/re/cod4_phys_gdb.py` is the ragdoll driver's twin for the other two ODE
worlds, 0 (the map's dynents) and 1 (launched parts and FX models),
`cod4-gsc.md` 3.6.2: one run, one world, one scenario. `cod4_phys_summary.py`
reads and trims the dump. The format, each take's variables and the full
argument line: `crates/cod4/tests/fixtures/phys/README.md`.

- A world 0 body is destroyed the step after it sleeps, so its lines stop
  there.
- `part_edges`' drops give the words of a `PHYS_PLACE` pose.
- A frag held 30 frames explodes about 230 frames past its release. On
  mp_crossfire's upper floor at (5752, -1226, 160), wood by the clip map though
  drawn as tiles, it started no effect.

### A script trace on the client's own server

`iw3mp.exe`'s listen server runs the game's scripts in the client, so a probe's
`playerPhysicsTrace` runs the client's `CM_Trace` (0x4f4d30, cod4-collision.md
3.6). `tools/re/cod4_trace_client_gdb.py` logs each call, a line with the arm
that ended it, on a `PROBE_GSC` probe with one `playerPhysicsTrace(start, end)`
a line. About 6 minutes for 400 sweeps.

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

### A live 1.1 client off the LAN

Only 1.1 connects without more: 1.5 stops at "CD Key is not valid" and sends
no packet, as CoD2's does (`cod2-protocol.md` 16.1).

- `COD4_WINE_INNER=1` starts `run.sh`'s inner half in a namespace you made, so
  the client can share a veth pair with a server or a relay. It needs its own
  mount namespace (`unshare -m`) and an existing `/tmp/.X11-unix`.
- On public test addresses with no /24 shared (`tools/lib.sh`, `offlan_veth`)
  neither side counts the other as LAN, and both pace their packets.
- Keys without a keyboard: append a console line (`+forward`, `-forward`) to
  the command buffer through `/proc/<pid>/mem`: the text at `*0x1625620` plus
  the length at 0x1625628, then the length. Write while the length reads 0.
- Its state, read the same way once `cl.cmdNumber` (0x143afb0) moves: `cg.time`
  0x30207148, the predicted playerstate 0x3020715c, `cg.predictedError`
  0x3020948c and its time 0x30209488, the eye 0x30209594, `cg.snap` and
  `cg.nextSnap` 0x301e2160 and 0x301e2164, `cg_entities` 0x3020db80 (0x228
  apart, `lerpOrigin` +0x1f8).
- A key that a menu must see goes into the event ring: 256 entries of 24 bytes at
  0x16bdda0 (time, type 1 for a key, key, down, 0, 0), written before the head at
  0x16bdd9c goes up by one.
- The server commands it got are 64 strings of 1024 bytes at 0x15de9a8, the count
  at 0x15de9a0; the configstrings are 2048 offsets at 0x1434a7c into the text at
  0x1436a7c.
- To compare two servers, drive both clients on the server's clock
  (0x1434a70 + 0x155f3e0) and set each act's time from the round's start. Two
  runs on one server tell chance from a difference.
- `snaps` and `rate` are archived: a run that sets them leaves them to the next.
- On a loaded machine the server can end the level with `potential infinite loop
  in script`, in a probe that waits in nested loops. Every client then shows
  Connection Interrupted.

### The CoD2 Windows client

`WINE_GAME=cod2 tools/cod4_wine/run.sh [game args...]` runs CoD2 1.3's
`CoD2MP_s.exe` from `COD2_DIR` the same way, Direct3D 9 through wined3d on
llvmpipe. Its state is `COD2_WINE_DIR`, default `tmp/cod2_wine`. A demo's
first frame is up in about 10 s.

- `screenshot` writes a black file: wined3d's front buffer reads as zeros.
  The window itself holds the frame, so `SHOTS=1` with
  `UNTIL='Wrote screenshots/<name>'` grabs it when the command has run.
- The profile must not set `com_recommendedSet`: with it the client asks
  "Set Optimal Settings?" in a box and waits. Without it, it runs
  `configure_mp.csv`. Wine's GTX 470 matches that table's `GeForce 4*` row,
  which turns off the glow, the soft particles and the distortion and sets
  four samples. That row has the players' shadow cookies off too (`sc_enable` 0).
  `retail_shot_diff.sh` sets back what the `GeForce` row gives.
- About one start in 150 ends with `Direct3D 9 failed to initialize` in the
  console log, cause not found. The spot then has no shot: run it again.
- With no key the client plays demos and hosts, but does not `connect`
  (`cod2-protocol.md` 16.1).

### One round on two servers, in retail's client

To see what a retail client shows of vcod's server, record one scripted round
on retail's dedicated server and one on vcod's with the same vcod client and
cvars, then play both demos in the retail client and compare console, decoded
snapshots and pictures on the round's own clock. Take two recordings off each
server: what differs between two of retail's own is chance.

- Drive both players from the gametype script at fixed times, and log the
  round's base time with `logPrint`. Compare by that clock, not by
  `serverTime`.
- A client command sent through a cvar (`setClientCvar`) is lost when a second
  write of the same cvar reaches the server's queue first: give each command
  the next of several cvars.
- On CoD1 and UO a menu that the script answered by itself stays open on the
  client, and its keys do nothing: call `closeMenu()`.
- CoD4's client wants the demo under the `mods/` folder it was recorded with.
- Run UO's server with `developer 0`: with 1 the stock scripts' read of the
  undefined `level.teamkill_penalty` ends the map.

### Retail screenshot diffs

`tools/retail_shot_diff.sh [1.1|1.5|uo|cod2|cod4] [fp] [spot]...` holds one demo frame
in the build's client and in vcod for each spot, and diffs the two TGAs
with `tools/shot_diff.py`. Both clients read the paks and the demo from
run.sh's game root, so the view is the same to the pixel. No spot named
runs them all. Options are in the script's header.

```
COD_DIR=<1.1 install> tools/retail_shot_diff.sh
COD_DIR=<1.1 install> tools/retail_shot_diff.sh carentan_square harbor_water
COD_DIR=<UO paks> COD_EXE_DIR=<UO install> tools/retail_shot_diff.sh uo
COD2_DIR=<CoD2 install> tools/retail_shot_diff.sh cod2
COD4_DIR=<CoD4 install> tools/retail_shot_diff.sh cod4
COD2_DIR=<CoD2 install> tools/retail_shot_diff.sh cod2 fp
```

- It prints a line a spot: the verdict, the share of blocks off, the mean
  colour of retail (A) and vcod (B). `tmp/shot_diff/<build>/<spot>/` gets
  both TGAs, `side.png` (retail left, vcod right), `diff.png` and `diff.txt`. A spot
  takes about 40 s, on CoD4 about 90 s.
- `RETAIL=<dir>` takes retail's pictures from an earlier run, `<spot>.tga` each, and
  starts no Wine for them. They show the game's art: never commit one.
- `shot_diff.py`'s verdict is over 16-pixel blocks of mean luma: more than
  5% of blocks off by more than 6 steps fails. In `diff.png` red is where
  vcod is brighter, blue where it is darker.
- Both run windowed (800 x 600 by default), so each shot is the framebuffer
  before the ramp (`cod11-demos.md` 10.4). Retail's shots repeat byte for
  byte from run to run. vcod's do too: `cl_freezeDemo` holds its shaders'
  clock. Its effects run on.
- vcod runs on a nested `kwin_wayland --virtual`, retail on run.sh's.
- The spots are the demos in `crates/common/tests/fixtures/shots/`, whose
  README has the eye and the recipe of each (CoD2's and CoD4's in
  `crates/cod2/tests/fixtures/` and `crates/cod4/tests/fixtures/`), and `carentan_trees`, the fixture
  `demo.dm_1`. An own demo goes in by its path. Each is
  the retail server's view of a spectator that `client-probes/probe_shotspot`
  holds. (`+devmap` with `setviewpos` stops at the team menu, which covers
  the view.)
- CoD2's spectator HUD is masked. On CoD1 and UO the HUD is compared too.
- `fp` takes the spots in `shots/fp/`, demos of a living player: gun and
  hands, sights, scope, prone, low health. The whole HUD is compared.
  CoD2's `salon_sights` fails, 9.4% off: down the sights retail lights the furniture
  flat and vcod keeps its shading. The rest of that picture is 0.2% off.
- A held first frame is no frame of the running demo: on CoD1, UO and CoD2 the
  view weapon has not moved yet (`cod2-hud.md` 18), on CoD4 it is in its place.
- CoD4's `fp` compares the 25th picture of a `cl_avidemo 20` run, not a held first
  frame: a held one has retail's `Connection Interrupted`. vcod's picture `n - 2` has the moment of retail's `n`, for its
  effects picture `n`. The effects are off, the HUD is on. Two runs of retail
  differ in 0.2% of blocks, but the red of `crash_prone_hurt` pulses: 12% and 32%
  off in two runs.
- UO's client picks `r_picmip 1` on its first start under Wine and draws near
  textures at half their size. The script sets 0.
- Mesa gives retail `GL_ATI_fragment_shader`, whose stock water program reads
  a register nothing wrote: `harbor_water`, `ship_deck`, `sicily_shore` and any
  film of mp_italy's water show a colour no card is known to have drawn. A pak
  with the program made whole gives the water to compare with (`cod11-shader-scripts.md` 7.1);
  run.sh links the paks named `pak*`, so `COD_DIR` can be a folder of links
  with it.
- CoD4's shots are without the effects and the HUD: the effects start at random,
  so two runs of retail differ in them, and with them off the two are equal to
  the pixel. The script clears `fx_draw` and `cg_draw2D` in the client's memory
  and sets `VCOD_SCENE_ONLY`. So rain, snow, smoke and fire are not compared.
- On CoD2 and CoD4 a level or upright edge can still be a row or a column off:
  Wine moves the 3D picture a little less than Direct3D 9's half pixel
  (`cod2-materials.md` 9.17).
- CoD4 writes a picture a frame under `cl_avidemo` too, and they are not black, so
  its scenes (`shots/scenes/`) play whole: `DEMOS=<demo> SECS=240
  tools/cod4_wine/run.sh +set r_mode 800x600 +set r_gamma 1 +set r_aaSamples 1 +set
  r_smp_backend 0 +set cl_avidemo 20 +set nextdemo quit +demo <name>` leaves them in
  `<COD4_WINE_DIR>/root/mods/vcodprobe/screenshots/`. Two runs at once need a
  `COD4_WINE_DIR` each.
- Trap: without `r_smp_backend 0` the picture is taken while the render thread
  still draws. One in five then repeats the one before it, at random, so a film
  shows a blast one or two pictures late. With it retail's picture `n` has the
  moment of vcod's `n - 1`, effects too, or of its `n - 2` when that run of
  vcod started a picture off.
- What a frozen first frame cannot show: anything that fades or moves with
  the time (the sun's flare, effects, sounds). For effects play a whole
  demo, such as `shots/fp/street_scene`, with `+set cl_avidemo 20` in both
  clients: every frame is a screenshot, 50 ms apart. Retail's frames repeat
  byte for byte from run to run (1.1), effects too, but vcod draws other
  random numbers: compare size, colour, height and lifetime by eye. vcod's
  picture `n + 2` shows the moment of retail's `n` on CoD1 and UO.
- CoD4's retail client draws other effects in each play of a demo, vcod the same
  ones each time under `cl_avidemo`: its effects' seed is a constant
  (`FxSystem::new`). For a mean and a spread, build vcod with other seeds.
- Several plays of retail count as one while its cgame's `rand` starts at 1.
  For a mean and a spread give each play a seed of its own in the state dir's
  copy of the module: UO's `uo_cgame_mp_x86.dll`, file offset 0x5e27a, `c7 46
  14 <seed, 4 bytes> 90 90 90` over the ten bytes of `_mtinit`'s thread id.
- CoD2's own screenshots are black under wined3d, so `retail_shot_diff.sh cod2
  film <demo>` grabs the window at each picture of a `cl_avidemo 20` run, and
  films vcod the same way. 400 pictures take 2 to 3 minutes a client. Retail's
  picture `n` is vcod's `n`, or its neighbour: a run of vcod can start a picture
  off, so check at a cut. A grab of retail now and then shows the next picture.
- Trap: retail draws no props from some eyes in mp_brecourt's bunker
  (1118 -900 20) and all of them a step away (1180 -860 10). Before a new
  spot is committed, look at retail's shot from a second eye near it.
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

`vcod --net-probe <ip:port>` is a headless client that joins and prints a
per-second snapshot summary. Each scripted mode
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
Every probe flag needs `--net-probe` (clap rejects it alone), and a run takes
one mode (clap rejects two). A CoD2 or CoD4 probe refuses a flag it does not
read: CoD2 reads `--probe-team`, `--probe-weapon` and `--probe-secs`, CoD4
`--probe-team` and `--probe-secs` (plus `--team` and `--class`).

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
  - a new aim goes out a cmd ahead of the press, because the shot leaves along
    the view of the cmd before it (`HitProbe::cmd`; `cod11-combat.md` 15.1);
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

A run the server drops exits 1 and keeps what it has, under a `# BROKEN` line
in a text fixture. It replaces no file, even with `--overwrite-fixture`: the
capture is then in `tmp/`. An interrupted run writes nothing.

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
| `*-follow-stance.bin`, `*-follow-stance-uo.bin` | a `--probe-follow --save-snapshots` spectator (client 1) following a `--probe-fall --probe-fall-prone 90` client 0 under `client-probes/probe_pronedrop` (`+set probe_teleport 1`) on mp_carentan, on 1.1d and UO (`cod11-mantle.md`, "The forced-stance events"; the probe's recipe in its header) |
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
  and kept by the cmds after it, like `in=`; `common::Cmds::moves` reads
  it, and a gate replays it as logged. A capture from before `mv=` has
  none: `--probe-vehicle` times its steps on its wall clock from the
  spawn and `in=` logs no forward key, so a gate takes a step's keys on
  the cmds `Cmds::script_ms` puts in it, never at a `serverTime`
  offset (coduo-vehicles.md 11.6.1).
- The keys of a `CMDS` line, `<k>` a cmd's index into it: `st` the first
  `serverTime` and `d` the steps after it; `yaw` the yaw words;
  `in=<k>:<buttons>:<wbuttons>:<up>` and `mv` where they change;
  `snap=<k>:<serverTime>` the cmds sent on a newer snapshot;
  `ct=<serverTime>:<commandTime>` for every snapshot parsed, the last cmd
  the server ran before that frame; `w` each cmd's wall clock at the send
  and `q` its message's netchan sequence, both the first absolute, then
  steps (`w` in microseconds since the epoch).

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
  research section that explains each. A gap table is written with its first
  row and deleted with its last; a gate without a known difference compares
  directly.
- A gate's assert prints both sides' values, so a gate has no print switch.
  The few left (`TURRET_REPORT`, CoD4's `MOVES_TRACE`) are named in a
  research doc beside what was measured with them.
- Gates that need paks skip without `COD_DIR`.
- A CoD1 gate boots through `common::Boot` (map, gametype or its own
  `common::cfg` config, a probe's gsc as the gametype script, cvars, the
  wire, a seed, and a `prep` hook for spawn pins or a start clock). A gate
  that replays a client probe drives it with `common::Lobby` (`probe` for one
  client), whose `Peer`s hold a `ProbeHold` for the cmds and a `DirectInput`
  for `--probe-uo-weapon direct`. A capture recipe's `+set`s come from
  `common::recipe_sets`. A gate that patches the map overlays its paks before
  the boot; one that patches the world alone builds its server itself.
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
