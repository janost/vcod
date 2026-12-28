# Getting started

vcod is a client (`vcod`) and a dedicated server (`vcod-server`) for four
games: Call of Duty 1.1 and 1.5, United Offensive 1.51, Call of Duty 2 1.3
and Call of Duty 4 1.7. Both binaries read the game's own files from a
retail install, so you need to own the game: vcod ships no game files
and never will. Every flag, cvar and command is in [usage.md](usage.md);
bots are in [bots.md](bots.md).

## Point vcod at the install

Each binary looks for the install in this order:

1. `--game-dir <install>`
2. the `COD_DIR` environment variable
3. the directory the executable sits in

So either copy `vcod` and `vcod-server` into the install directory, beside
`CoDMP.exe` (`CoD2MP_s.exe`, `iw3mp.exe`), or set `COD_DIR` once. A release
archive holds a folder: it is the two files that go there. `COD_DIR` is the
one variable the binaries read for every game; `COD2_DIR` and `COD4_DIR`
are read only by tests and tools.

vcod keeps your settings (`vcod_mp.cfg`), the CoD2 and CoD4 player profiles
with CoD4's stats, the server favourites, downloads, demos and screenshots in
the install folder. When you may not write there, as in `Program Files` on
Windows, they go to a folder of your own instead, and the install stays as it
is:

| System | Folder |
|---|---|
| Windows | `%LOCALAPPDATA%\vcod\<game>` |
| macOS | `~/Library/Application Support/vcod/<game>` |
| Linux | `$XDG_DATA_HOME/vcod/<game>`, else `~/.local/share/vcod/<game>` |

`<game>` is `cod1` (United Offensive too), `cod2` or `cod4`. `--home <dir>`
picks another folder, also for an install you can write to. The log names
both folders at the start ([usage.md](usage.md#install-and-game)).

The game is detected from the install's files. `--game cod1|uo|cod2|cod4`
overrides the guess.

| Game | Install holds | Detected by | Extra flag |
|---|---|---|---|
| CoD 1.1 / 1.5 | `CoDMP.exe`, `main/pak*.pk3` | anything not CoD2 or CoD4; 1.5 by its `main/pak0.pk3` checksum | none |
| United Offensive 1.51 | 1.5's `main/` and `uo/pakuo*.pk3` | as CoD1 | `--game uo`, or a program named `vcoduo` ([below](#united-offensive)) |
| CoD2 1.3 | `CoD2MP_s.exe`, `main/iw_*.iwd` | `main/iw_*.iwd` or `CoD2MP_s.exe` | none |
| CoD4 1.7 | `iw3mp.exe`, `zone/`, `main/` | `zone/` or `iw3mp.exe` | none |

## Windows and macOS

- Windows: if SmartScreen stops the start, click More info, then Run anyway.
- A double-click on `vcod.exe` also opens a console window. Closing it ends vcod.
- Copying files into `Program Files` needs an administrator. vcod then [writes elsewhere](#point-vcod-at-the-install).
- To set the install once: `setx COD_DIR "C:\Games\CoD"`, then open a new terminal.
- macOS: the build is for Apple silicon, and the client needs macOS 13 or newer (Metal 3).
- After unpacking run `xattr -d com.apple.quarantine vcod vcod-server`.
- The microphone permission for voice chat belongs to the terminal that starts vcod.
- Both: `WGPU_BACKEND` picks the graphics interface (`vulkan`, `dx12`, `metal`).
- A [bug report](https://github.com/janost/vcod/issues/new/choose) needs the version line and [`vcod-error.log`](#send-an-error-log).

The public server [below](#host-a-public-server) in PowerShell, with the
config file recommended there for the password:

```
.\vcod-server mp_carentan --gametype sd --hostname "my server" --max-clients 20 `
    --set dedicated=2 --set rconPassword=<pw>
```

## Quick start per game

The examples assume `COD_DIR` is set or the binaries sit in the install.
Hosting and joining work on one machine: the server answers on
`127.0.0.1:28960`. They are written without a path: in a terminal in the
folder of the binaries type `./vcod` on Linux and macOS, `.\vcod` in
PowerShell.

### CoD 1.1 and 1.5

```
vcod                                                    # main menu and server browser
vcod --connect 1.2.3.4:28960                            # join through the team and weapon menus
vcod --connect 1.2.3.4:28960 --team axis --weapon kar98k_mp
vcod-server mp_carentan --gametype tdm --bots 6
```

A 1.1 install hosts 1.1 (protocol 1), a 1.5 install hosts 1.5 (protocol 6).
The client tries its install's protocol and switches between 1.1 and 1.5
when a server refuses it.

### United Offensive

```
vcod --game uo
vcod --game uo --connect 1.2.3.4:28960 --team allies
vcod-server mp_cassino --game uo --gametype tdm --bots 6
```

Without `--game uo` the install reads as plain 1.5. To start UO with a
double-click, copy or link `vcod` in the same folder under a name that
contains `uo`, such as `vcoduo` (`vcoduo.exe` on Windows); `vcoduo-server`
does the same for the server. From 1.5's menu, pick United Offensive under
Mods: vcod closes and starts again as UO.

UO and Call of Duty do not play on each other's servers. A client that meets
a server of the other one asks whether to start that game and joins it there.

### CoD2

```
vcod                                                    # CoD2's main menu and browser
vcod --connect 1.2.3.4:28960 --team allies --weapon thompson_mp
vcod-server mp_toujane --gametype tdm --bots 6
```

### CoD4

```
vcod                                                    # 1.7's main menu; the first start asks for a profile
vcod --connect 1.2.3.4:28960 --team allies --class assault_mp,0
vcod-server mp_crash --bots 6                           # war unless --gametype says otherwise
```

Stock classes: `assault_mp,0`, `specops_mp,0`, `heavygunner_mp,0`,
`demolitions_mp,0`, `sniper_mp,0`, and the custom ones as `customN,0`.

## Recipes

### Play with friends on a LAN

1. On one machine: `vcod-server <map> --gametype tdm --max-clients 16`.
   It binds `0.0.0.0:28960`; `--port` picks another port and `--set net_ip=<ip>` one interface.
2. On each player's machine, open `vcod` and pick the server from the
   browser's Local source, or run `vcod --connect <host-ip>:28960`.

Start New Server in the main menu does step 1 for you: it runs
`vcod-server` from beside `vcod`, so build or copy both. The client stops
that server when it exits. Its Fill With Bots row adds [bots](bots.md).

Loopback and private addresses count as LAN: no rate limit, no CD key.

### Host a public server

```
vcod-server mp_carentan --gametype sd --hostname "my server" --max-clients 20 \
    --set dedicated=2 --set rconPassword=<pw>
```

- For a server that stays up, I recommend a config file over that line:
  `vcod-server --config server.cfg` takes the same settings and a map
  rotation, and keeps the password out of the process list
  ([Config file](usage.md#config-file)). A sample for each game and a systemd
  unit are in [examples/server](../examples/server).
- `dedicated=2` sends a heartbeat to `master.cod.pm` every three minutes
  (port 20510 for CoD1, 20610 for UO, 20710 for CoD2, 20810 for CoD4).
  All four also send a flatline on shutdown. The default, 1, sends
  none.
- On CoD2 and CoD4 the rcon password cvar is `rcon_password`;
  `--set rconPassword=` sets it too.
- On CoD4 add `--set sv_maxRate=25000`. The default is 1.7's own 5000 bytes
  a second, which leaves internet players 7 to 10 snapshots a second in a
  full round; the LAN is not capped.
- `banUser` and `banClient` write `ban.txt` into the game's folder (`main/`,
  `uo/`), where the next start reads it. In a read-only install it goes to
  [your own folder](#point-vcod-at-the-install).
- The server answers `getstatus` from anyone. Open the UDP port on your
  firewall and nothing else.
- There's no anti-cheat. A public server runs on the honour system, and
  you know how that goes.

### Add and remove bots

From a client's console on a CoD1 or UO server:

```
/rconPassword <pw>
/rcon addbot 4
/rcon addbot axis 2 skill 3
/rcon removebot all
/rcon set vc_bot_minplayers 10
```

In a game a line without / is sent as chat.

On CoD2 and CoD4, log in first: `/rcon login <pw>`, then the same
`/rcon ...` lines. The full guide is [bots.md](bots.md).

### Record and play a demo

```
/record mydemo        # in the console, while connected
/stoprecord
/demo mydemo          # plays demos/mydemo.dm_N back
```

Demos go to `demos/` in the game directory (the mod's, if one runs).
`timedemo` times playback: on CoD1 and UO `/set timedemo 1` before
`/demo`, on CoD2 and CoD4 `/timedemo mydemo`. To play one from the command
line and quit at its end:

```
vcod --exec "set nextdemo quit" --exec "demo mydemo"
```

### Send an error log

vcod adds an entry to `vcod-error.log` for each start that fails, each crash
and each error that ends a game: the time, the version, the error, a crash's
stack (its bare addresses are enough), the game, map, last server and
graphics card, and the last 30 console lines, without those that name a
password, rcon or a CD key. The file is beside the
executable, or, when that folder is read-only (`Program Files` on Windows),
in `%LOCALAPPDATA%\vcod` (`~/Library/Application Support/vcod` on macOS,
`~/.local/share/vcod` on Linux), else in the temp folder. It keeps the
newest 256 KB. Read it before you send it: chat and player names are in it.

### Troubleshooting

| Symptom | Cause and fix |
|---|---|
| vcod closes at start (a double-click, a launcher) | A box says why. The same text is in `vcod-error.log`, see [Send an error log](#send-an-error-log). |
| A game ends in the main menu with `vcod error: ...` or `loading <map> failed: ...` | vcod hit a bug, or a map file it cannot read, and left the server. [`vcod-error.log`](#send-an-error-log) has the details for a bug report. |
| `No Call of Duty found in <dir>` | The install is not where the message says vcod looked. Pass `--game-dir` or set `COD_DIR` to the directory that holds `main/` (`zone/` for CoD4). |
| `This looks like <game> with another patch` | vcod speaks to one patch of each game (two of CoD1). Install that patch; the text in brackets says what gave the other one away. |
| `--<flag> works with <games> only; this folder holds <game>` | The flag does nothing on the detected game. Drop it, or pass the right `--game`. |
| `map '<name>' not found; similar: ...` | UO's maps need `--game uo`. Map names are case-insensitive; `vcod --list` prints every CoD1 map in the search path. |
| `This server runs United Offensive, which is not installed here` | The folder vcod runs from has no `uo/pakuo*.pk3`. Point `--game-dir` at one that has. |
| `United Offensive is not installed in <dir>` | `--game uo`, or a program name with `uo` in it, on a folder without `uo/pakuo*.pk3`. |
| `This is a CoD 1.1 server: run vcod with --game cod1` (or 1.5) | UO cannot join it. Start vcod with that flag, or answer Yes when the menu asks to start Call of Duty. |
| The main menu or your keys changed after you played on a server | An old download: [Paks that servers sent](usage.md#paks-that-servers-sent). |
| A third-party pak breaks a map or the menus (CoD1, UO) | `--vanilla` on either binary loads only the patch's stock paks. |
| `<address> does not answer` | The server is down, the address is wrong, or a firewall blocks the server's UDP port (28960 by default). |
| `Server is full.` | Try later, or pick another server. The host raises the limit with `--max-clients`. |
| `Your graphics card ... cannot run vcod` | Update the graphics driver or try another `WGPU_BACKEND`. If neither helps, the card is too old. |
| A server refuses you and names PunkBuster | vcod has no PunkBuster. Pick a server that does not require it. |
| A server rejects the CD key | See [usage.md, CD keys](usage.md#cd-keys). LAN servers and vcod-server never ask. |
| A CoD4 join is refused for missing mod files | The client downloads the server's mod and usermap files unless `cl_allowDownload` is 0. |
