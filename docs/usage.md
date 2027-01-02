# Using vcod

Command lines, controls, the console and the menus, for all four games.
New here: [getting-started.md](getting-started.md) is shorter, with the
install layout, a quick start per game and recipes. Bots:
[bots.md](bots.md). What each game supports:
[docs/features/](features/) ([CoD1](features/cod1.md),
[UO](features/uo.md), [CoD2](features/cod2.md), [CoD4](features/cod4.md)).

- [Install and game](#install-and-game)
- [Client](#client)
- [CD keys](#cd-keys)
- [Server](#server)
- [Controls](#controls), [console](#console), [window](#window-and-fullscreen), [menus](#main-menu-and-browser)
- Per game: [CoD 1.1 and 1.5](#cod-11-and-15), [United Offensive](#united-offensive), [CoD2](#cod2), [CoD4](#cod4)
- [Debug and developer modes](#debug-and-developer-modes)
- [Environment variables](#environment-variables)

## Install and game

Both binaries share these flags.

| Flag | Does |
|---|---|
| `--game-dir <dir>` | The install. Default: `$COD_DIR`, else the executable's directory. |
| `--home <dir>` | Write here instead of into the install, and read here first. Default: the install, or a folder of your own when it takes no file (below). |
| `--game cod1\|uo\|cod2\|cod4` | The game to run. Default: detected. `zone/` or `iw3mp.exe` is CoD4, `main/iw_*.iwd` or `CoD2MP_s.exe` CoD2, anything else CoD1. `uo` is United Offensive: `uo/` searched over the `main/` beside it, as UO does. A program whose file name contains `uo` (`vcoduo`) starts it without the flag; `--game` and `--mod-dir` win over the name. |
| `--mod-dir <dir>` | CoD1 and CoD2: the install's folder to read, `main` by default. `--mod-dir uo` starts United Offensive as `--game uo` does. |
| `--vanilla` | CoD1 and UO: only the patch's stock paks (`pak0`..`pak8` on 1.1, `pak0`..`pakf` on 1.5, UO's `pakuo*` and `uomappack00`, and their `localized_*` paks). Every other pk3 in `main/` and `uo/` is ignored, and so is every loose file. |

`COD_DIR` is the only install variable the binaries read, for every game.
`COD2_DIR` and `COD4_DIR` point tests and tools at those installs. The
other variables are in [Environment variables](#environment-variables).

The home folder is laid out as the install (`main/`, `uo/`, `mods/<name>/`,
`players/`) and lies over it: a mod, pak or demo in either is found, the home
folder's first. Without `--home` vcod uses one only when the install or its
`main/` (`uo/`) refuses a new file:
[which folder](getting-started.md#point-vcod-at-the-install). The first start
copies your `vcod_mp.cfg`, player profiles and favourites there from the
install, a server its `ban.txt`. Start New Server hands the folder on.

With `--vanilla` the client downloads nothing: a server on a non-stock
map fails the load with a popup naming its paks, and one that only adds
files plays with the stock ones. `fs_game` is ignored (the Mods menu
lists none), Start New Server starts a `--vanilla` server, `vc_vanilla`
reads 1 and the start-up log says `(vanilla)`. The server's `--vanilla`
lists only stock paks in `sv_paks` and `sv_referencedPakNames`, will not
load a third-party map and refuses `fs_game`.

## Client

| Command | Does |
|---|---|
| `vcod` | Main menu and server browser, in the install's game. |
| `vcod --connect <host[:port]>` | Join through the server's menus. The port is 28960 when left out. |
| `vcod <map>` | Fly around a map offline. Map names are case-insensitive. |
| `vcod --list` | CoD1: every `.bsp` in the search path. |

| Flag | Does |
|---|---|
| `--team <allies\|axis\|autoassign\|spectator>` | Answer the team menu without showing it, for `--connect` and every console `connect`. CoD4 answers it once per level. |
| `--weapon <file>` | CoD1, UO, CoD2: answer the weapon menu, e.g. `kar98k_mp`. If the menu refuses it, you pick by hand. |
| `--class <response>` | CoD4: answer the class menu, e.g. `assault_mp,0`, once per level. |
| `--fs-game mods/<name>` | CoD4: start under a mod: the map or the main menu, the stats, screenshots and demos are the mod's. A joined server's `fs_game` wins; after it the main menu is the game's own, unless the server runs the mod you started under. |
| `--debug-overlay` | Start with the F3 overlay up. |
| `--pos "x y z yaw [pitch]"` | Fly mode (needs a map): start there instead of at the first spawn, in the F3 camera line's order and degrees. |
| `--rtx-on` | Turn on every beyond-retail extra for this run, unsaved: `vc_bicubic`, `vc_bloom`, `vc_shadows`, `vc_ssao`, `vc_sunShafts`, `vc_softParticles`, `vc_hdr`, `vc_grade`, `vc_vignette`, `vc_grain`. No rays are traced. |
| `--no-audio` | Run silent. Without it vcod looks for an output device again when there is none or it goes away. |
| `--volume <0..1>` | Master volume (`mss_volume`, default 0.8, kept in the config). |
| `--window WxH` | A window of that size for this run, over `r_mode` and `r_fullscreen` (a `vid_restart` keeps it). Sets no cvar. |
| `--exec "<line>"` | A console line to run once the window is up. Repeatable, in order. |
| `--exec-in-game "<line>"` | As `--exec`, after the first frame that draws a game: `--connect ADDR --exec-in-game "record x"` records from the join. |
| `--exec-after "<secs> <line>"` | A queue of console lines, each `secs` after the one before. |

Start New Server in the menu runs `vcod-server` from beside `vcod` and,
with Dedicated No, joins it; build both. A line over the menu says that it
starts, and Esc calls it off. A dedicated server that is up, or one that
stopped, is told with the path of its log. The client stops that server when it exits: it
sends `quit`, so players get their disconnect, and kills it only if it is
still up 2 s later. A client that dies takes its server with it (the
server reads the client's pipe as stdin). `rcon` works on it with no password
typed: the client gives it a random one, and sends that one to no other
server. vcod has no listen server.

### Paks that servers sent

What you download from a CoD1, United Offensive or CoD2 server stays in
`main/` or the server's mod folder. Its maps, models and sounds count
everywhere: in demos, in Start New Server and on other servers. Its menus, the
images they draw and its configs (`default_mp.cfg` and what `exec` runs) count
only while you are on a server that uses the pak, your own included. In retail one such pak can
replace the main menu for good.

`main/vcod_downloads.txt` names these paks, a line for each:
`<folder>/<file> <checksum> <server> <date>`. The console says at the start how
many there are.

- To take a pak's menus and configs everywhere, delete its line and start vcod
  again. Do that too for a pak you copy in yourself that is the same file under
  the same name. Another name or another version is yours at once.
- A mod that a server sent runs from the Mods menu with the game's own menus,
  until you delete its lines.
- A pak downloaded before vcod kept this list counts as yours. If the main menu
  is not the game's, look for it in `main/`; such paks are often called `zzz_*`.

## CD keys

Many public servers check CD keys. Until the game's authorize server has
seen your key, such a server answers `needcdkey` and vcod shows the
game's own "key not valid" or "awaiting key authorization" message.

Give vcod the key one of three ways:

- `VCOD_CDKEY="XXXX-XXXX-XXXX-XXXX"`: the key's 16 characters (dashes,
  spaces and case don't matter; anything past the 16th is ignored), for
  whichever game the install is.
- CoD 1.1 and 1.5 only: the retail file `main/codkey`, which the 1.1
  installer writes. A key saved from the menu beats it. 1.5, UO, CoD2 and
  CoD4 keep the key in the Windows registry, which vcod does not read; use
  the variable or the menu there.
- The game's own CD key menu: Verify checks the key against the check
  characters as retail does, and a valid key serves at once, ahead of the
  other two. vcod saves it in `cdkeys` in your own vcod
  folder (`%LOCALAPPDATA%\vcod`, `~/Library/Application Support/vcod`,
  `$XDG_DATA_HOME/vcod` or `~/.local/share/vcod`), not in the registry, and
  reads it back on the next run, after `VCOD_CDKEY` and ahead of
  `main/codkey`. On CoD 1.1 Verify also writes `main/codkey`, as retail does.
  Keys an older vcod saved in `~/.config/vcod` or `%APPDATA%\vcod` are copied
  over once.

With a key set, before each challenge to a server off the LAN, vcod sends
what the retail client sends to the game's authorize host:

| Game | Host | Sent |
|---|---|---|
| CoD 1.1, 1.5 | `codauthorize.activision.com:20500` | the key |
| UO | `coduoauthorize.activision.com:20600` | the key |
| CoD2 | `cod2master.activision.com:20700` | the key and its MD5 |
| CoD4 | `cod4master.activision.com:20800` | the key and its MD5 |

Without a key nothing is sent. vcod never logs or prints the key, and
stores it only where 1.1's own menu does and in that config file.
A server that checks no keys (LAN, vcod-server, most local retail
servers) joins without one. vcod-server checks no keys.

## Server

```
vcod-server <map> [--port 28960] [--hostname vcod] [--max-clients 8] [--gametype <gt>]
vcod-server --config server.cfg
```

| Flag | Does |
|---|---|
| `--port <n>` | UDP port, default 28960; `--set net_port=<n>` does the same, and two that differ are refused. Binds every interface, or the address in `--set net_ip=<ip>`. |
| `--hostname <name>` | `sv_hostname`, default `vcod`. |
| `--max-clients <n>` | `sv_maxclients`, default 8, 1 to 64. Bots count: more `--bots` than slots is refused. |
| `--gametype <gt>` | The script under `maps/mp/gametypes/`. Default `dm` (CoD4 `war`). A name the install has no script for ends the start with the list it has. |
| `--set NAME=VALUE` | Retail's `+set`, repeatable. |
| `--config <file>` | Read a server config before the first level loads, repeatable ([below](#config-file)). |
| `--bots <n>`, `--bots-peaceful` | Start with `n` bots, which fight; with `--bots-peaceful` they never fire ([bots.md](bots.md)). |
| `--ban-file <path>` | Keep `banUser`/`banClient` bans in another file than `<home>/main/ban.txt` (below). |
| `--nav-cache <dir>` | Where the bots' navigation graphs are kept between runs, keyed by the map file and the server binary. Default `navcache/` in the home folder, else beside the binary, or none when the binary sits inside the game dir. |
| `--gametype-script <file>` | CoD1, UO, CoD2: run a gametype from disk instead of the paks. |
| `--script-dir <dir>` | CoD4: loose `.gsc` files read over the zones' scripts each level, as retail reads a mod's. |
| `--vanilla` | See [Install and game](#install-and-game). |
| `--no-console` | Don't read stdin ([below](#stdin-console)). |

A flag the game does not read is refused at start, as are a `--set`
without a value or whose name is not one word, more bots than slots, a
port in use and a map the install does not have, all before the level
loads: `--vanilla` is CoD1 and UO only, `--mod-dir` and
`--gametype-script` are not read on CoD4, `--script-dir` is CoD4 only,
`--client-log` is CoD1 and UO only.

The server answers `getinfo`, `getstatus` and `getchallenge` from
anyone, rate limited per address and server-wide where retail is not
([protocol-1.1.md](protocol-1.1.md), the last section). Keep it on a
LAN or behind a firewall you control. Admin goes through the stdin
console or rcon, so set `rconPassword` before you need rcon.

### Config file

`vcod-server --config server.cfg` starts as retail's `+exec server.cfg
+map_rotate` does: the file's cvars are set before the first level loads,
and the map is the first of `sv_mapRotation`. It works the same for every
game, and keeps the passwords out of the process list and the shell history.
[examples/server](../examples/server) has one to start from for each game.

```
// server.cfg
set sv_hostname "my server"
set sv_maxclients 20
set rconPassword "<pw>"
sets _Admin "me"
set scr_friendlyfire 1
set sv_mapRotation "gametype sd map mp_carentan gametype tdm map mp_brecourt"
```

- The file is looked for in the working directory, then in the `fs_game`
  folder given with `--set` and in the game's own (`uo/`, `main/`), the home
  folder ahead of the install. One that cannot be read ends the start.
- `set`, `seta`, `sets` and `setu` lines, and `<cvar> <value>` for a cvar of
  the engine, count before the load wherever they stand. What `--set` does
  below, a line can do, `fs_game` and `net_port` included.
- `--set` and the other flags outrank the file, whatever their order. Only a
  `gametype` word in the rotation outranks `--gametype`, as in `map_rotate`.
- `<map>` on the command line outranks the file's map, and the rotation then
  starts with its first entry. Without it, a `map <map>` line in the file
  names the first map in place of the rotation. The start runs a `map_rotate`
  line itself, so the file may end with one.
- A first map that the install does not have ends the start, and so does no
  map at all.
- `exec <file>` reads that file in its place. Every other line, such as `say`
  or `addbot 4`, runs on the console once the level is up.
- A `;` ends a command in a `//` comment too, as on retail: what stands behind
  it runs.
- `seta` is not saved: a `set` or `seta` from rcon is gone after a restart
  unless you write it into the file too.

### `--set`

Each `--set` is applied once, before the scripts load. One written after
the map (`vcod-server mp_carentan --set ...`) runs again once the level
is up, as retail's `+map x +set ...` does, so it outranks a script's
load-time `setCvar`. A later level never puts it back. Upper and lower
case in a name do not matter.

The server warns once the level is up of each `--set` that does nothing:
a name that no cvar, stock config or script has, with the nearest one that
exists (`g_pasword`: `g_password`), and a cvar that vcod keeps for queries
and does not act on. A `set` of the latter from the console or rcon gets
the same line, and one of `sv_fps` on CoD1, UO and CoD2, whose servers always
run 20 frames a second, is refused with it. Under `fs_game`, whose scripts
may build cvar names, an unknown name is warned of only when it is close to a
cvar of the engine.

Common ones:

| Cvar | Does |
|---|---|
| `rconPassword` | Turns rcon on (refused until set). CoD2 and CoD4 call it `rcon_password`; either name works. |
| `g_password` | Private server, checked at connect, `map_restart` and map change. |
| `sv_privateClients`, `sv_privatePassword` | Reserve the first N slots for clients that send that password. |
| `sv_mapRotation` | The map cycle `map_rotate` walks: `gametype <g>` and `map <m>` words, plus UO's three (below). |
| `fs_game` | Run a mod: its folder in the game dir goes over `main/` and clients are told to load it. CoD4: `mods/<name>` (below). A folder that is not there ends the start with the mods beside it; upper and lower case do not matter. |
| `dedicated` | 1 by default (retail's is 2), so dev runs stay off the master list; the server says so at startup. 2 sends heartbeats (below). |
| `protocol` | CoD1: `1`, `6` or `22` overrides the install's protocol. No way to host another patch than the install's ([below](#cod-11-and-15)). |
| `g_log`, `g_logSync` | `games_mp.log` (below): empty `g_log` turns it off, `g_logSync 1` flushes every line. A `g_log` holding `..` or a colon, or starting at the root, logs nothing. |
| `fs_homepath` | Where `games_mp.log` and `ban.txt` go. Default the home folder, else the `--game-dir`. CoD2 serves downloads from here first, then the game dir. Like `fs_game` and `fs_basepath`, set at start only, by `--set` or a config file: rcon and scripts cannot move it. |
| `sv_allowDownload` | On by default: serve the server's non-stock files to a client that lacks them. CoD1 and UO serve the paks they loaded, CoD2 any `.iwd` under `fs_homepath` or the game dir, CoD4 any `.iwd` and the fastfiles in `usermaps/` and the mod's folder. The game's own files are refused, with or without a redirect. `sv_wwwDownload 1` with `sv_wwwBaseURL` redirects instead. |
| `sv_pure` | 1 by default, as on retail: clients must pass the pure `cp` check. 0 turns it off. |
| `vc_maxClientsPerIP` | vcod's own, all games: the most slots one public address may hold, connected or connecting. Slots its clients left in the last 2 s count too, against twice the number (or half the server where that is less). Default 4; 0 turns it off. Loopback, private (10/8, 172.16/12, 192.168/16) and link-local addresses are never capped. |

### Log

`games_mp.log`, retail's format, goes to `<home>/main/` (`<home>/uo/` on
UO, `<home>/<fs_game>/` under a mod), `<home>` being the home folder, else
`--game-dir`, unless `fs_homepath` says otherwise. All four games write it.

Set `g_logSync 1` when another program follows the file.

A disk that another program keeps busy does not hold the game: a thread of
its own writes this file and the log on stderr. Only when 1 MiB of lines
waits for the disk does the game wait too; no line is dropped.

### Master server

At `dedicated 2` the server sends a heartbeat to `master.cod.pm` every
three minutes, at most one packet a second to a master host:

| Game | Master |
|---|---|
| CoD1 | `master.cod.pm:20510` |
| UO | `master.cod.pm:20610` |
| CoD2 | `master.cod.pm:20710` |
| CoD4 | `master.cod.pm:20810` |

Every game sends a flatline on `quit`, `killserver`, Ctrl-C or, on
Windows, the console window's X, and when the server ends on an error.
CoD1 1.5, UO and CoD2 also send each master a status every ten minutes,
as retail does.

A master whose name does not resolve is logged and looked up again at the
next heartbeat.

`sv_master1` replaces the default master and `sv_master2`..`5` add
more, in every game; each gets the game's master port.

vcod's browser lists `master.cod.pm`'s servers. A retail client's
Internet list comes from Activision's master, which hears from a vcod
server only when one of `sv_master2`..`5` names it:

| Game | Add |
|---|---|
| CoD1 | `--set sv_master2=codmaster.activision.com` |
| UO | `--set sv_master2=coduomaster.activision.com` |
| CoD2 | `--set sv_master2=cod2master.activision.com` |
| CoD4 | `--set sv_master2=cod4master.activision.com` |

A retail CoD1 or UO server answers the master's `getchallenge` through
Activision's authorize server; vcod-server answers it directly, so a master
that waits for that round may not list it.

### Bans

Bans are kept in retail's `ban.txt`, beside `games_mp.log` (above) unless
`--ban-file` names another file: a guid and the cleaned name a line. A
change by hand counts at the next connect. An off-LAN client's guid is
its IPv4 address as a signed integer (CoD4: the client's GUID, and off
the LAN its address beside it), so the lines of a retail CoD4 server hold
here and those of a retail CoD1, UO or CoD2 server, whose guids come from
Activision's authorize server, match nobody. A file in vcod's older
`<ip> <name>` shape is rewritten into guid lines the first time the
server opens it, after a copy is kept as `<path>.old`.

The server logs the file and its count of bans at the start, and warns
when it cannot write there: bans then last until the process exits.

### Stdin console

As on the retail Linux servers, each line on stdin runs as a server
command: every command in the rcon table below, with no password. The
output goes to the log on stderr; the line is not echoed back. At EOF the
server stops reading for good and keeps running, so `</dev/null` and a
service manager are fine. Started in the background from a shell, it does
not stop on its read. A hangup (SIGHUP) runs `quit`; a server started with
`nohup` ignores it and stays up when its terminal closes. After `killserver`
the server answers nothing until a `map` typed here loads a level.
`--no-console` leaves stdin alone.

CoD1 (1.1, 1.5, UO) on a terminal runs retail's line editor: up and down
walk the last 32 lines, tab completes the first word against the commands
and cvars (several matches print and the line grows to what they share),
and log lines print above what you are typing. Left and right do nothing.
Up, down and any other control key also throw away keys typed ahead, and a
non-ASCII character is dropped. The terminal is put back on exit. `--set
ttycon=0` turns the editor off and the terminal edits the line, as on CoD2
and CoD4, whose retail servers turn it off too.

### rcon

From any client's console (`/rcon <command>` after `/rconPassword <pw>`,
or `/rcon login <pw>` on CoD2 and CoD4) or a retail one. Each address gets
one request per 500 ms, and one that sends 8 wrong passwords in a burst is
ignored until its count drains (one per 30 s). Every answered request is
logged with its sender, a command that ran with its whole line; what
follows a name that contains `password` is logged as `***`. A command the
server does not know answers `Unknown command "<word>"`.

| Game | Commands |
|---|---|
| all | `status`, `serverinfo`, `systeminfo`, `dumpuser`, `say`, `kick`, `clientkick`, `banUser`, `banClient`, `map`, `devmap`, `map_restart`, `map_rotate`, `killserver`, `set`, `seta`, `setu`, `sets`, `toggle`, `reset`, `vstr`, `exec`, `wait`, `cmdlist`, `heartbeat`, `quit`, `addbot`, `removebot`, `kickbot`, `listbots`, a bare cvar name to read it |
| 1.5, UO, CoD2, CoD4 | `tell`, `unbanUser`, `tempBanUser`, `tempBanClient` |
| CoD1, UO | `cvarlist`, `setfromcvar`, `echo`, `gamecompletestatus`, `scriptusage`, `stringusage` |
| 1.5, UO | `setdrawfriend`, `setfriendlyfire`, `setkillcam` |
| CoD2, CoD4 | `onlykick`, `fast_restart`, `togglep`, `setfromdvar`, `dvar_bool`, `dvar_int`, `dvar_float`, `touchfile`, `writeconfig` |
| CoD4 | `setdvartotime` |

On CoD2 and CoD4 `kick` also keeps the player out for `sv_kickBanTime`
seconds; `onlykick` and `clientkick` do not.

`devmap` sets `sv_cheats 1` after the load and `map` sets it back.

`writeconfig <file>` saves the archived dvars, and those a `seta` named, as
`seta` lines for `exec`: under the home path in `main/` or the `fs_game` folder
on CoD2, in `players/` on CoD4. It replaces only files it wrote.

`exec <file>` runs a config's lines after the command that ran it, as
retail's does. The file is looked up through the paks and the game
directories (`.cfg` is added when the name has none). On CoD2 and CoD4 it can
be new since the start, and rcon answers with what the lines print, too.
`vstr <cvar>` runs the commands a cvar holds the same way, so `set nextmap2
"map mp_harbor"` and `vstr nextmap2` load a map. On CoD1 and UO what they
print goes to the server's log. `wait <n>` holds the lines after it for `n`
frames of 50 ms. `sets <cvar> <value>` on CoD1 and UO shows the cvar in the
server's info (`sets _Admin me`).

### Per-map configs (UO)

On UO every `map`, the first one and a rotation's included, first runs
`exec <map>_<gametype>.cfg` (`mp_cassino_tdm.cfg`), both names in lower
case. The gametype is the one running when the `map` runs: after `set
g_gametype sd` the next `map` still reads the old gametype's file,
while a rotation's `gametype` takes effect at once. The file's lines run
once the level has loaded, before the first frame and before any `--set`
written after the map, so its values reach the level's frames but not
its load. Put it in `uo/` (or `main/`) of the game directory or in a
pk3; a pk3 in a directory wins over a loose file beside it. A missing
file prints `couldn't exec mp_cassino_tdm.cfg` and nothing else
happens. `map <map> noautoexec` skips it; `map_restart` never runs it.
A loose file added while the server runs is not seen until the next
start, and `--vanilla` reads none.

### A map that does not load

Retail stops on a failed load, and a missing map in `sv_mapRotation`
leaves its players on the last scoreboard. vcod goes on instead, on
purpose, so that one bad map does not end a public server:

- `map_rotate` skips an entry whose map the server does not have and
  tries the next. A skipped entry's `gametype` still counts. If the server
  has none of the maps, the current one restarts.
- An entry whose map or scripts fail to load is skipped the same way.
  After three of those in a row the server goes back to the last map that
  ran, under its gametype.
- A `map`, `map_restart` or vote that fails keeps the running map where it
  can, and otherwise goes back to the last map that ran.
- A panic inside a load, over rcon too, does the same. The fourth panic in
  a minute ends the server.

The log says each time what failed and what loads instead, and so does
rcon's reply to a `map` that failed. At start, and
whenever `sv_mapRotation` changes, the server also warns about each entry
it cannot run: `sv_mapRotation entry 26: no map "ship"`. An entry is a
`map` word with the words before it.

When the last map that ran does not load either, the players are told that
the server quit, the master gets its flatline, and the process ends.

| Exit code | When |
|---|---|
| 0 | `quit`, Ctrl-C, SIGTERM, SIGHUP (not under `nohup`) or the console window's X |
| 1 | A failed start, or no map left to load |
| 130 | Ctrl-C, SIGTERM or SIGHUP (not under `nohup`) before the first map is up, or a second one during the shutdown |

### As a service

[examples/server](../examples/server) has a systemd unit for all four games and
the steps to install it. The map, `dedicated 2` and `rconPassword` go into the
[config file](#config-file). With `--no-console` the only admin is rcon. The
file holds its password, so make it readable for the service's user only.

Ctrl-C, SIGTERM and SIGHUP run `quit`: the players are disconnected and, at
`dedicated 2`, the master gets its flatline. A second signal exits at once.
The exit codes are [above](#a-map-that-does-not-load). The log of the program
goes to the journal.

### Several servers on one machine

Give each its own `--port` and `--home <dir>`. The home folder takes that
server's `games_mp.log`, `ban.txt` and bot navigation graphs.
`--set fs_homepath=<dir>` moves only the log and `ban.txt`. The servers can
share the install, and the graphs with one `--nav-cache <dir>`.

### Coming from a retail server

| Retail | vcod-server |
|---|---|
| `+set net_port N` | `--port N` |
| `+set sv_maxclients N` | `--max-clients N` |
| `+set g_gametype X` | `--gametype X` |
| `+set fs_game X` | `--set fs_game=X` |
| `+set dedicated 2` | `--set dedicated=2` |
| `+exec server.cfg +map_rotate` | `--config server.cfg` |
| `+map X` | `X`, the map argument |

Any other `+set name value` is `--set name=value`.

### Rotation words (UO)

UO's `sv_mapRotation` takes three words besides `gametype` and `map`,
each followed by one value:

- `exec <file>` runs the config at once, as the console's `exec`; its
  lines run after the next map has loaded, and that map skips its own
  `<map>_<gametype>.cfg`, even when the file is missing.
- `allow_jeeps <v>` and `allow_tanks <v>` set `scr_allow_jeeps` and
  `scr_allow_tanks` at once, past their latch.

`allow_tanks 0 exec tankless map mp_arnhem gametype tdm map mp_foy`
loads mp_arnhem without tanks, then `tankless.cfg`'s lines, and mp_foy
with its `mp_foy_tdm.cfg`; tanks stay off until a word or a `set` turns
them back on. A word with no value after it prints `No value specified
after '<word>' keyword in sv_mapRotation` and restarts the map. 1.1 and
1.5 skip all three as unknown, as their retail servers do.

### Bots

The flags `--bots` and `--bots-peaceful`, the rcon commands and the
`vc_bot_*` cvars are in [bots.md](bots.md).

### Other cvars

- `scr_motd` is the message of the day: on the team menu (1.1) or the
  server info screen before it (1.5, UO), in vcod and the retail clients.
  `g_motd` reaches the client as configstring 14 (UO 15), which no retail
  client draws.
- `g_inactivity <secs>` drops a player who neither moves nor fires that long,
  with a warning 10 seconds ahead. 0, the default, is off. Bots and
  spectators stay; UO's `g_inactivityspectator <secs>` drops idle spectators.
- `sv_maxclients` is latched: `/rcon set sv_maxclients 32` then `/rcon
  map_restart`. Everyone keeps his slot: a value under the highest slot in
  use is raised to it. `--set sv_maxclients=32` is `--max-clients 32`.
- `g_gametype` is latched too: `/rcon set g_gametype sd` then `/rcon
  map_restart` or `/rcon map`. A restart the gametype script asks to keep its
  persistence for (S&D's round restart) runs the old gametype again and
  leaves the `set` waiting. On 1.5 and UO that restart, or a map change
  under the same request, drops the `set`, as retail does. A name with no
  script loads `dm` and logs the names there are, from the console and
  from `sv_mapRotation` alike.
- On CoD2 both latch the same way, and `fast_restart` takes them too,
  keeping the running gametype. A `fast_restart` that takes
  `sv_maxclients` stops using the slots past it, and the next restart
  resizes them; a client in a slot past the new count is cut. The console
  refuses a read-only, write-protected or (without `sv_cheats`) cheat cvar
  with retail's line, `dedicated is read only.` and kin.
- CoD4's console latches and refuses the same way; `fast_restart` loads the
  map again when `g_gametype` or `sv_maxclients` changed.
- One command runs at most 64 `exec`s and `vstr`s, so a config that execs
  itself ends with a line in the log.

## Controls

vcod has no gamepad support.

### Playing

A first start takes over the keys of your retail config, if there is one
([Console](#console)), else the game's own `default_mp.cfg` binds, but
for one key. The sight on the right mouse button is held (`+speed`) on CoD1 and
UO, where `/bind MOUSE2 "toggle cl_run"` makes it a toggle. Once `vcod_mp.cfg`
is there its keys stay as they are; Reset Controls in the options takes the
game's file. The table is CoD1's and UO's; the changes of CoD2 and CoD4 are
below it.

| Input | Action |
|---|---|
| W / A / S / D | Move |
| Space | Stand up; jump when standing |
| C / Ctrl | Crouch / prone |
| Q / E | Lean (held) |
| LMB | Fire (semi-autos fire once per click) |
| RMB | Aim down the sight (held) |
| R | Reload |
| Shift | Melee |
| F | Use: pick up, mount an MG, plant, defuse, respawn |
| 1 / 2 / 3 / 4 | Primary, second primary, pistol, grenade |
| 5 / 6 / 7 | UO: smoke grenade, satchel, binoculars |
| M | Fire mode, or the rifle grenade (`weapalt`) |
| Scroll | Next / previous weapon |
| Tab, F4 | Scoreboard (held); Page Up / Page Down or the wheel scroll a long one |
| T / Y | Chat to everyone / your team |
| V | Quick message menu |
| G | UO: the map's layout (`mp_quickmap`); any key closes it |
| F1 / F2 | Vote yes / no |
| F12 | Screenshot (`screenshotJPEG`) |
| Esc | Script menu, as retail (team, or weapon once you have a team); its Main Menu tab opens the main menu (Back to Game, Disconnect, Quit) |

CoD2 changes: the right button toggles the sight, 1 and 2 are the next
weapon, G or the middle button throws a frag and 4 a smoke, B is the
binoculars, X the weapon menu, Z the microphone, Shift melee and hold
breath. CoD4 is CoD2 but for Shift (sprint, hold breath), V (melee), B
(quick messages), N, 5, 6 and 7 (the action slots) and X, which is free.
In both 3, M and the wheel are free: `/bind MWHEELDOWN weapnext` and
`/bind MWHEELUP weapprev` switch weapons with it.

A script menu works as in the game: the cursor shows, the item under it
takes the focus, a click or its digit picks it, Tab and the arrows step
the focus, Esc closes every script menu, and the stock menu sounds play.
A menu keeps the mouse captured and moves its cursor by the mouse's
motion; in a window the console lets the pointer go. The quick message
menus leave the mouse and every key but their digits on the game. As a
spectator, Space rises and C sinks; as on retail, E (lean right) sinks at
512 and Q (lean left) rises at 256.

### Fly mode

Click to capture the mouse, Esc to release it. The keys go through the binds,
as in a game, while it is captured.

| Input | Action |
|---|---|
| `+forward` / `+back` / `+moveleft` / `+moveright` (W / S / A / D) | Move |
| `+gostand`, `+moveup` (Space) | Up while held; stands from a stance |
| A stance bind (C, Ctrl) | Down until Space stands, as a spectator; `+movedown` / `+prone` while held |
| `+sprint` (Alt), CoD4's `+breath_sprint` (Shift) | Speed boost |
| Scroll | Fly speed |

### Everywhere

| Input | Action |
|---|---|
| `` ` `` / ~ | Console |
| F3, while no command is bound to it | Debug overlay (`toggle_overlay`) |
| F4, while no command is bound to it | Culling: on, locked, off (`cycle_cull`) |
| Alt+Enter | Windowed / borderless fullscreen |

## Console

`` ` `` or `~` toggles it; while it's down the game gets no keys. Up /
Down walk history, Tab completes, Page Up / Page Down scroll. Ctrl+V or
Shift+Insert pastes the clipboard's first line, in the chat field and the
menus' fields too. In game, a line without a leading `/` or `\` is chat, as
in retail; vcod holds back one that starts with `rcon`. `;` separates
commands.

The console, the chat field and CoD4's menu fields take the letters of
western European layouts on CoD2 and CoD4 and ASCII on CoD1 and UO;
Cyrillic letters cannot be typed on any game.

| Command | Does |
|---|---|
| `connect <host[:port]>` | Join a server; the port is 28960 when left out |
| `disconnect`, `reconnect`, `quit` | What they say |
| `say`, `say_team` | Chat |
| `cmd <text>` | Send a raw client command |
| `rcon <command>` | CoD1, UO: run a server command with `rconPassword`, on the connected server, else on `rconAddress` (`ip[:port]`, port 28960 by default). The reply prints in the console |
| `rcon login <pw>`, `rcon logout`, `rcon host <ip[:port]>` | CoD2, CoD4: these have no `rconPassword` or `rconAddress`. Log in once; then `rcon <command>` goes to the server joined, else to the host |
| `bind`, `unbind`, `unbindall`, `bindlist` | Binds |
| `set`, `seta`, `toggle`, `<cvar> [value]` | Cvars; `seta` also saves |
| `cmdlist`, `echo`, `clear` | The usual |
| `cvarlist [prefix]` | The cvars and their values. A retail one that vcod does nothing with says `no effect in vcod` and why |
| `exec <file>` | Run a config from the paks or `main/`. `.cfg` is added to a name without an extension. A menu's `exec` reads only a `.cfg` |
| `vstr <cvar>` | Run the cvar's text as commands: `set hi "say hello; toggle cl_run"; bind x vstr hi` |
| `wait [n]` | Hold the rest of the line or file for n/2 frames (1 without a number), as retail does. The rest is dropped when the game ends |
| `reset <cvar>` | Back to the default |
| `writeconfig <name>` | Save binds and settings to `<name>.cfg` beside `vcod_mp.cfg`, for `exec`. It replaces only files it wrote |
| `togglemenu` | What Esc does in a game. An older vcod had it on M; the config of one keeps it there |
| `toggle_overlay`, `cycle_cull` | F3's debug overlay; the culling's next mode (on, locked, off). A first start has F4 on the scoreboard: `/bind F4 cycle_cull`, or any free key |
| `ui_load` | Reload the menus off the list `ui_menuFiles` names |
| `record [name]`, `stoprecord` | Record a demo to `demos/` in the game directory (the mod's first) |
| `demo <name>` | Play one back (`.dm_1`, `.dm_2` or `.dm_3`, found without the extension). `cl_freezeDemo 1` pauses it; `nextdemo` holds a command to run at its end |
| `screenshot [silent\|name]`, `screenshotJPEG [silent\|name]` | Write the next frame to `screenshots/` in the game folder: `shotNNNN.tga` or `.jpg`, or `<name>.tga`/`.jpg`. `silent` prints no `Wrote` line |
| `screenshot levelshot` | Write `levelshots/<map>.tga` (128 x 128) |
| `screenshot savegame <name>` | Write `<name>.jpg` (512 x 512) |
| `set timedemo 1` | CoD1, UO: the next `demo` is timed |
| `timedemo <name>` | CoD2, CoD4, as retail's: play `<name>.dm_1` 50 ms a frame and print the frame count and fps, and write `demos/timedemo_<map>_mode_<r_mode>.csv`, a `<frame>,<ms>` line a frame |

Anything else goes to the server while connected (`callvote`, `kill`,
`follownext`). Bindable commands and key names are retail's (`+attack`,
`+speed`, `weaponslot pistol`, `MOUSE1`, `MWHEELUP`). Binds act only
while connected.

Client cvars:

| Cvar | Notes |
|---|---|
| `name`, `cl_run`, `sensitivity`, `m_yaw`, `m_pitch`, `m_filter`, `m_forward`, `m_side` | As retail |
| `cl_goStandJumpTime` | CoD1 and UO: above 0, `+gostand` stands, and jumps only on a second press within that many ms |
| `cl_freelook` | 0 moves with the mouse's vertical motion unless `+mlook` is held (`m_forward`; `m_side` under `+strafe`) |
| `cg_fov` | Cheat-protected: 80 unless the server runs `sv_cheats 1`. CoD4: yours to set, 65 (the default) to 80 |
| `r_flares`, `r_flareSize`, `r_flareFadeIn`, `r_flareFadeOut` | CoD1, cheat-protected: `r_flares 0` hides the sun's flare, 2 or 3 adds one on every dynamic light, `r_flareSize` (96) 640-wide pixels either side, fading in and out over the two fades' seconds (0.2) |
| `r_zfar` | CoD1, cheat-protected: above 0 culls the world past that distance along the view and ends linear fog there |
| `r_highLodDist`, `r_mediumLodDist`, `r_lowLodDist`, `r_lodViewDist` | CoD1, cheat-protected: `r_highLodDist` 0 or more replaces every model's LOD distances with the three; `r_lodViewDist` above 0 reads every model's LOD at that distance |
| `cg_thirdPerson`, `cg_thirdPersonRange`, `cg_thirdPersonAngle` | CoD4, cheat-protected: 1 draws the third-person view, the camera `cg_thirdPersonRange` (120) behind and turned `cg_thirdPersonAngle` (0) degrees about the eye |
| `rate`, `snaps` | `rate` defaults to 25000; retail's first-run 5000 starves snapshots |
| `com_maxfps` | Retail's frame cap, `timedemo` included (`1000 / com_maxfps` whole ms a frame). vcod's default is 0, no cap past vsync, and 250 on CoD4; retail's is 85. CoD4 sends a command a frame and keeps the last 128, so at a higher cap or 0 your own movement is predicted over a lower ping only: 128 frames at 500 fps are 256 ms. `Connection Interrupted` comes when it does in retail at 85, whatever the cap. A minimised window (not on Wayland, which does not report it) is drawn only for a `screenshot` or `cl_avidemo` picture and runs at 60 at most |
| `cl_avidemo`, `cl_forceavidemo` | `cl_avidemo <fps>` moves the clock `1000 / fps` ms a frame, whatever the frame takes, and writes each frame in a game or demo as `screenshot silent` (UO: a negative count writes JPEGs). `cl_forceavidemo 1` writes outside a game too |
| `cg_autoscreenshot` | 1.5, UO: 1 writes `<date-time>-<name>.jpg` when the server's script calls `autoScreenshot` |
| `scr_conspeed`, `mss_volume` | Console slide speed, master volume |
| `con_scale` | The size of the console's and the F3 overlay's text. 0, the default, follows the window: retail's size to 1080p, 1.5 times at 1440p, twice at 2160p. 0.5 to 8 sets it, 1 is retail's at any resolution |
| `r_mode`, `r_fullscreen`, `vc_window`, `r_aaSamples`, `vc_widescreen` | [Window and fullscreen](#window-and-fullscreen) |
| `password`, `rconPassword`, `rconAddress` | The last two are not saved |
| `ui_netSource`, `ui_joinGametype`, `ui_browser*` | The browser's filters |
| `hud_enable`, `con_restricted` | CoD2: 0 hides most of the HUD; 1 keeps the console shut unless Shift is held |

The config is `vcod_mp.cfg` (CoD1 and UO in `main/` or `uo/`, CoD2 and
CoD4 in the active profile). A config an older vcod wrote loads with
each cvar still at an old vcod default (`r_aaSamples 4`, `name vcod`)
reset to the current one; any other value stays. To keep an old
default, set it again (`/set r_aaSamples 4`).

On the first start, with no `vcod_mp.cfg` there, vcod takes your keys, name,
mouse settings, volume and crosshair from the retail game's own
`config_mp.cfg` beside it (UO: `uoconfig_mp.cfg`; CoD2: also for a profile
you pick later) and says so in the console. Video settings, `rate` and
`com_maxfps` stay at vcod's defaults. On CoD4 the profile's whole
`config_mp.cfg` is read. The retail file is never written.

A change is written within a second, and before vcod leaves a game, loads
another profile or quits. What a server changes in your settings is never
written, and your own values are back when you leave the server. The file is
replaced whole, so a full disk or a crash leaves the old one. A config that is there but cannot be read is
never written over: a message says so, and that run's changes are lost.
The same goes for a file marked read-only.

## Window and fullscreen

- `r_fullscreen 0` is a window, `1` a borderless window over the monitor
  the window is on, at the desktop's resolution, `2` exclusive
  fullscreen at the monitor mode closest to the `r_mode` size (the
  desktop's size when `r_mode` names none). Wayland has no exclusive
  mode, so `2` is borderless there. Alt+Enter flips between windowed and
  `1` and runs `vid_restart`. While the game is in the background the
  desktop has its own resolution back (Windows and X11).
- `r_mode` picks retail's 13 sizes (0 is 320x240, 3 640x480, 6 1024x768,
  11 856x480, 12 1920x1200). `r_mode -1` takes `r_customwidth` x
  `r_customheight`, or keeps the window's own size while either is 0
  (the default); the first start's is 1600x900, or smaller on a small
  screen. `r_customwidth 3440; r_customheight 1440; r_mode -1;
  vid_restart` asks for a 21:9 window or, with `r_fullscreen 2`, that
  mode.
- The next start opens the window where it was and at its last size,
  kept in `vc_window` (`WxH+X+Y`), and full screen comes up on that
  monitor. A size from `r_mode` or `r_custom*` wins over the kept one. A
  maximized window's size is not kept. Wayland tells no program where its
  window is, so there only the size is.
- `vid_restart` applies `r_mode` and `r_fullscreen` and reloads the
  menus closed. On CoD1, 1.5 and UO these and the `r_custom*` cvars latch
  as retail's do: a set waits for `vid_restart`.
- `r_ignorehwgamma 1` drops the display ramp and bakes `r_gamma` into the
  textures as they load, as retail does without device gamma. It and
  `r_intensity` latch; `vid_restart` reloads the map's textures when
  either moved, or `r_gamma` did under `r_ignorehwgamma 1`.
- `r_aaSamples` is the scene's MSAA, 1 (none, the default) or 4 (any
  value above 1), latched to `vid_restart`. Blended smoke costs about
  four times the fill at 4.
- `vc_widescreen 1` (default) draws a window wider than 4:3 Hor+:
  `cg_fov` and the zoom fovs are a 4:3 view's width, so 16:9 at
  `cg_fov 80` is about 96 degrees wide and 21:9 about 111, and the HUD's
  side pieces sit at the window's edges. `vc_widescreen 0` keeps
  retail's horizontal fov and the whole HUD in the centred 4:3 box.
  Menus draw in that box either way.
- CoD4 instead: `r_aspectRatio` (`auto`, `standard`, `wide 16:10`,
  `wide 16:9`; `vid_restart`) is the aspect the view is drawn at and
  stretched over the window, as 1.7 does. `vc_windowAspect 1` draws at
  the window's own aspect, for ultrawide displays: wider at the sides,
  the HUD unstretched with its compass, score and weapon info at the
  screen's edges.

## Main menu and browser

- Mouse to pick, double-click or Enter to join. With the cursor over a
  list, the arrows, Home, End and Page Up / Down move the selection; the
  wheel or the scroll bar scrolls it. The wheel is vcod's: CoD1's and
  CoD2's wheel scrolls no list, CoD4's moves the selection.
- Tab and the arrows no list takes move the menu's focus while the key
  is down. Held keys do not repeat, except in CoD4 and except typing and
  Backspace in a text field. Enter and the middle button act on the item under the cursor.
- Esc goes back.
- Click Source to cycle Local, Internet and Favorites, and Game Type to
  cycle All and the installed game types; right-click steps either back.
  Internet lists `master.cod.pm`'s servers for the install's game. The
  last list stays up until the new one comes; the refresh line says when
  no answer came.
- A bind: click or Enter, then press the new key (Esc cancels, Backspace
  clears); a third key replaces both old ones.
- A text field: click to type; Enter or Esc finishes, Tab and the up and
  down arrows move to the next field. As in retail, the edit starts in
  overstrike (`_` cursor), at the front, in CoD4 at the end: Insert
  switches to inserting (`|`), and Left, Right, Home, End, Del and
  Backspace work at the cursor.
- Start New Server: click Game Type to cycle it (right-click goes back);
  every other list scrolls and selects as a server list does.
  Fill With Bots and Bot Skill are vcod's rows, in every game
  ([bots.md](bots.md#quick-start)).

## Per game

### CoD 1.1 and 1.5

- The client joins 1.1 (protocol 1) and 1.5 (protocol 6) servers. It
  connects with its install's protocol and switches when refused.
- A 1.5 install works as the client's asset source for 1.1 servers, but
  its `pak0` differs from 1.1's, so a pure 1.1 server drops it.
- The server speaks its install's protocol only: 1.1, or 1.5 when
  `main/pak0.pk3` is 1.5's. To host the other patch, point `--game-dir` at an
  install of it.
- `protocol` (`--set` or in a config file) changes only what the server speaks.
  The maps, scripts and paks stay the install's, so a mismatch goes wrong:
  - `protocol 1` on a 1.5 install does not start. 1.5's scripts call functions
    that 1.1 does not have (`unknown (builtin) method 'allowspectateteam'`).
  - `protocol 6` on a 1.1 install starts, but every 1.5 client is dropped as
    unpure, because its paks are not the server's. With `sv_pure 0` they get in
    and play by 1.1's scripts, without 1.5's killcam, game types and maps.
- Bots, rcon and the cvars above all apply.

### United Offensive

- Add `--game uo` to every command, with `--game-dir` (or `COD_DIR`)
  at the install that holds 1.5's `main/` and UO's `uo/`. A copy or link
  of the program named `vcoduo` needs no flag.
- `vcod --game uo` opens UO's menu; `vcod mp_cassino --game uo`
  flies a UO map; `--connect` plays a UO server, vehicles included.
- A 1.1 or 1.5 client starts again as UO from the United Offensive row of
  its Mods menu, and from the question it asks when a UO server refuses it,
  which joins that server. A UO client asks the same about Call of Duty when
  it meets a 1.1 or 1.5 server. The restart keeps the command line's flags
  but for `--game`, `--mod-dir`, `--connect`, `--pos` and the map.
- `vcod-server <map> --game uo` speaks UO (protocol 22) and runs UO's
  gametypes (`ctf`, `dom`, `hq`, `bas` beside the 1.5 ones) and vehicles.
  `vc_bot_vehicles 0` keeps bots out of vehicles.

### CoD2

Client:

- Bare `vcod` opens CoD2's stock main menu. Its browser lists LAN
  servers, `master.cod.pm`'s CoD2 list (protocol 118) and favourites.
  Start New Server runs `vcod-server --game cod2`. Esc in a game opens
  the server's `ingame` menu.
- `vcod --connect host[:port]` joins a CoD2 1.3 server, pure or not, through
  its team and weapon menus, or spectates. `--team` and `--weapon`
  (e.g. `thompson_mp`) answer them. X or Esc's menu picks another weapon
  for the next spawn. A map change loads the new map.
- Voice chat on a server with `sv_voice 1`: hold Z (`+talk`) to talk
  (needs the system's libspeex and a `rate` of 5000 or more); `cl_voice 0`
  turns it off both ways. On Windows put `libspeex-1.dll` (or `libspeex.dll`,
  `speex.dll`) beside `vcod.exe`; only that directory and System32 are
  searched. On macOS vcod looks in `/opt/homebrew/lib`, `/usr/local/lib` and
  `/usr/lib`. The library loads the first time voice is sent or heard.
  With no libspeex or no microphone the talk key says so once and the talk
  icon stays off.
  The scoreboard marks talkers and muted players, the talker list shows
  at the top left, and Esc's Mute Players menu mutes a player for the
  session. `VCOD_VOICE_INPUT=tone` sends a test tone (below).
- `vcod <map>` flies a map.
- A flag that CoD2 does not read (`--list`, `--vanilla`) is
  refused at start.

Server (`vcod-server <map> --game cod2`, or a CoD2 install):

- Runs the stock gametype scripts (`--gametype` or `--set g_gametype=`;
  `--gametype-script` as on CoD1). Players join through the team and
  weapon menus, move, fight, chat and vote.
- Checks the pure `cp` (`sv_pure 0` turns it off). Takes `g_password`,
  `sv_privateClients` with `sv_privatePassword`, `sv_minPing`,
  `sv_maxPing`, `sv_maxRate`, `sv_timeout` and `sv_floodProtect` as
  retail does.
- Serves a non-stock iwd in its `main/` to a client that lacks it.
- Runs the cheat commands under `sv_cheats 1`.
- Relays voice chat under `sv_voice 1` (default 0) at `sv_voiceQuality`
  (0-9, default 1) to the talker's team; `voice_global 1` to everyone,
  `voice_deadChat 1` across the living and the dead, `voice_localEcho 1`
  back to the talker.
- Bots play every stock gametype ([bots.md](bots.md#cod2)).

### CoD4

Client:

- Bare `vcod` opens 1.7's main menu from the `ui_mp` zone (mouse,
  arrows, Tab, Enter, Esc). The first start asks for a profile.
  - Start New Server runs `vcod-server --game cod4` and, with Dedicated
    No, joins it.
  - Join Game lists LAN servers (Source: Local), favourites and, on
    Refresh List, `master.cod.pm`'s CoD4 list. Password sets a server's
    password. CoD4x servers are listed with `[CoD4x]` before their
    names; vcod plays only on those that run without client
    authentication, and a join of any other ends with that reason.
    `ui_browserShowCoD4x 0` (vcod's own cvar) leaves them out.
  - Mods runs a `mods/<dir>` mod. Options and Controls set the options
    and binds vcod has.
  - Select Profile creates, deletes and loads a profile in
    `players/profiles/`. A load resets the cvars to their defaults and
    runs `default_mp.cfg` before the profile's config, as 1.7 does. The
    active profile's `vcod_mp.cfg` is the
    config, its `vcod_mpdata` the stats a join sends and the main menu
    reads (rank, unlocks, the Create a Class picks), stored plain and
    written back as they change. A damaged one is kept as
    `vcod_mpdata.bad` and you start fresh; one that cannot be read is left
    alone, and that session's stats are not kept.
    Retail's `mpdata` is left alone. The
    custom classes' names are the archived cvars `customclass1`..`5`.
  - `connect host[:port]` on the console joins a server. Esc or `disconnect`
    on the connect screen calls the join off.
- `vcod --connect host[:port]` joins a 1.7 server, or a CoD4x server that
  runs without client authentication, through its team and class menus,
  drawn as the zones give them. The mouse or the arrows and Tab move the
  focus, a click or Enter picks, Esc runs the menu's `onEsc` or,
  with none up, the server's `g_scriptMainMenu`. `--team` and
  `--class` answer them unseen.
- `vcod <map>` flies `zone/<language>/<map>.ff` (`english`, or the one
  language a localized install holds). A map missing from
  `zone/<language>/` loads from `usermaps/<map>/<map>.ff`; under a mod
  that directory's iwds load too.
- Joining downloads the mod and usermap files the server references and
  the install lacks, into the install at the server's path. A file
  larger than the server announced, off its listed size or checksum, or
  that the install's folder does not take, ends the join and is not kept. With `cl_allowDownload 0` the join is
  refused instead.
- Other modes exit with an error.

Server (`vcod-server <map> --game cod4`, or a CoD4 install):

- Loads the map's zone and the five common ones, runs `default_mp.cfg`
  from the iwds under the `--set`s, then the gametype's scripts (`war`
  unless `--gametype` or `--set g_gametype=` says otherwise; the `--set`
  wins).
- Takes the stats and the pure `cp` as retail does (`sv_pure 0` turns
  the check off).
- Clients answer the team and class menus, spawn with their class's
  loadout, play, and call and cast votes (`g_allowVote 0` turns votes
  off). A match that ends rotates to the next map; `server_map.cfg`
  fills `sv_mapRotation` with the stock maps.
- `fs_game mods/<name>`: the mod's `mod.ff` loads after the common zones,
  its iwds go over `main/`'s (a usermap's between them), and
  configstrings 0 and 1 name it, as retail does. A client lacking the
  mod's files downloads them.
- `sv_maxRate` starts at 1.7's own 5000 bytes a second, which leaves
  internet players 7 to 10 snapshots a second in a full round. `--set
  sv_maxRate=25000` lifts it. The LAN is not capped.
- Bots: [bots.md](bots.md#cod4).

## Debug and developer modes

- To walk a map alone, run `vcod-server <map>` and `vcod --connect
  127.0.0.1`, or use Start New Server.
- `vcod --net-probe <host[:port]>` is a headless client that joins, prints a
  line a second and writes captures. `vcod --help` documents its modes
  under "Probe flags"; each needs `--net-probe`.
  Bare, on CoD1 and UO, it holds forward for 2 s in every 30 once in
  play, which shows moves still apply; it sends no chat unless
  `--probe-say` asks.
  `--probe-secs` sets how long it stays (default 65). On CoD2
  `--probe-team` / `--probe-weapon` make it join and play a scripted
  loop; `VCOD_PROBE_RECORD` records the run (below). On CoD4 `--team` and
  `--class` make it join.
- `vcod --game cod2 --probe-demo <file.dm_1> [--probe-timedemo]` plays a
  CoD2 demo headless and prints what it parsed and drew.
- `cargo run -p vcod-common --example demo_dump -- <file.dm_N>` prints a
  CoD1 or UO demo record by record. `--net-probe --save-demo` records one
  from a server alongside every message it sent.
- `vcod --game cod4 --capture <file>` replays a `cod4_probe` capture
  (`crates/cod4/tests/fixtures/net/play-1.7-*.txt`) on its own clock.
- F3 (`--debug-overlay`) shows frame, draw, vis, audio, clock, net and
  prediction counters; `cycle_cull` cycles culling on, locked (the visible set
  frozen) and off.
- Server: `--trace` logs every snapshot per client and a per-second tick
  summary; `--client-log <file>` (CoD1 and UO) writes every human
  client's usercmds, client commands, the events its cmds raised and the
  snapshots it was sent, a line each
  ([retail.md](dev/retail.md#retail-client-captures)).

## Environment variables

| Variable | Read by | Does |
|---|---|---|
| `COD_DIR` | both | The install, for every game (`--game-dir` wins). |
| `VCOD_CDKEY` | `vcod` | The CD key ([CD keys](#cd-keys)). |
| `VCOD_VOICE_INPUT=tone` | `vcod` | CoD2 and CoD4 voice: a 440 Hz tone in place of the microphone. |
| `VCOD_NETSIM="ping=100,jitter=20,loss=2"` | `vcod` | A simulated bad link. |
| `VCOD_FRAME_PROFILE=<path>` | `vcod` | Each frame's CPU and GPU time by stage. |
| `VCOD_PROBE_RECORD=<dir>/<name>` | `vcod --net-probe` on CoD2 and CoD4 | Records the probe's run as `<name>.dm_1`. |
| `VCOD_TICK_TRACE=<path>` | `vcod-server` | The tick's step log. |
| `VCOD_TICK_PROFILE_MS=<ms>` | `vcod-server` | Logs every tick slower than that. |
| `VCOD_BOT_THREADS=<n>` | `vcod-server` | The threads the bots think on: the cores up to 4 by default, `1` on the tick's own thread. |
| `RUST_LOG` | both | The log level, default `info`. |
| `WGPU_BACKEND` | `vcod` | Narrows the graphics backend (`vulkan`, `dx12`, `metal`). |

The developer variables (profiling switches, test knobs) are in
[docs/dev/running.md](dev/running.md#every-env-var).
