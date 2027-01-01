# The front end: main menu and server browser (CoD 1.1 MP)

The retail main menu, server browser and the master query behind the list.
Sources: the stock menu files in the 1.1 paks (`pak0.pk3`,
`localized_english_pak0.pk3`), `ui_mp_x86.dll` 1.1 (base `0x40000000`),
`CoDMP.exe` 1.1 (base `0x00400000`; md5s in `cod11-events-and-fx.md`), and
live captures against `codmaster.activision.com` and the retail 1.1d server
(2026-10-08, 2026-10-09). Addresses are virtual. Unexported function names
are this doc's, after the Quake III functions of the same shape. vcod's side
is `crates/client/src/frontend/`, `crates/common/src/ui_menu.rs` and
`crates/common/src/net/master.rs`.

Contents: 1 files; 2 main menu; 3 menu scripts; 4 browser; 5 master query;
6 sources and display list; 7 local servers; 8 favourites; 9 password
popup; 10 server info popup; 11 filter and favourite popups; 12 vcod's
front end; 13 Esc in a game; 14 options screens; 15 error popup text;
16 modded servers; 17 Mods menu; 18 Start New Server; 19 list boxes;
20 focus, edit fields and menu keys; 21 video modes; 22 message of the day.

## 1. Which files

- `ui_mp/menus.txt` lists the menu files the UI loads at startup, in order:
  `ui_mp/main.menu`, the options set (`ui_mp/options.menu`, eleven
  `ui/options_*.menu`, `ui_mp/options_multi.menu`), the restart popups,
  `ui/quit.menu`, `ui/error.menu`, `ui_mp/multi.menu`,
  `ui_mp/joinserver.menu`, `ui_mp/createserver.menu`, `ui_mp/cdkey.menu`,
  `ui_mp/mods.menu`, `ui_mp/connect.menu`, `ui_mp/password.menu`,
  `ui_mp/single_player.menu`, `ui_mp/serverinfo.menu`,
  `ui_mp/createfavorite.menu`, `ui_mp/filter.menu`, two more popups and the
  five `settings_<gametype>.menu`. VERIFIED (the file in `pak0.pk3`).
- `UI_LoadMenus` (`0x400085b0`) reads the list `ui_menuFiles` names
  (vmCvar row `0x40036c9c`: default `ui_mp/menus.txt`, flags 0). A missing
  list prints `^3menu file not found: %s, using default` and falls back to
  `ui_mp/menus.txt`. If that is missing too it is fatal (`^1default menu
  file not found: ui_mp/menus.txt, unable to continue!`). VERIFIED (strings
  `0x4002f1a8`, `0x4002f160`, xrefs `0x400085e9`, `0x4000860c`).
- The list is read token by token until a bare `}`. A `loadmenu` token hands
  the next `{ ... }` block to `0x40008480`, which loads each file name until
  its `}`. Other tokens (the opening `{`) are skipped. A `loadmenu` not
  followed by `{` ends the list. Then it prints `UI menu load time = %d
  milli seconds`. VERIFIED (asm: the `0x7d` test at `0x4000864e`, the
  `loadmenu` compare at `0x40008653`).
- Each name is tried first under a `cl_language` path, then as given
  (`0x400084f7..0x40008566`). VERIFIED (asm). `atoi` (0x40019b68) reads the
  cvar. Non-zero calls UI syscall 2 (CoDMP.exe 0x4a9a00), which returns the
  name from the table at 0x571b30: `english`, `french`, `german`,
  `italian`, `spanish`, `british`, `russian`, `polish`, `korean`,
  `taiwanese`, `japanese`, `chinese`, `thai`, `leet`; index 14 or more reads
  `english`. The path is the name's directory with its trailing `/`
  (0x400058b0), the language and `/` (`%s%s/` at `0x4002f1d4`), then the
  file name (0x40005870): `ui_mp/main.menu` under 2 is
  `ui_mp/german/main.menu`. If that load (0x40008240) fails the name loads
  as given. `cl_language` is registered `"0"`, flags `0x21` (CoDMP.exe
  0x4a99b0), and English is 0, so a stock install never tries the localized
  path. VERIFIED.
- `cl_language` latches. Flag `0x20` is Q3's `CVAR_LATCH`. `Cvar_Set2`
  (0x439650) tests it at `0x4397db`, compares the new value with the
  pending one (`+0xc`) if any, else the live one (`+0x4`), returns on a
  match, else prints `%s will be changed upon restarting.` (0x5622e4) and
  stores it as pending. `Cvar_Get` (0x439350) takes a pending value for an
  existing cvar (`0x439489..0x4394ac`). `Cvar_WriteVariables` (0x43a100)
  writes the pending value over the live one for an archived cvar
  (`0x43a148`). VERIFIED (the disassembly).
- The registrations: startup (`0x42d210` calls 0x4a9a60, which registers it
  at `0x4a9a6c`), `CL_Vid_Restart_f` (0x40fbe0, the `vid_restart` command at
  `0x41262f`; `Cvar_Get` at `0x40fd14`, then the language check 0x4a9b10 at
  `0x40fd6e`) and that check itself (`0x4a9b1f`). `snd_restart` (0x40fdf0)
  calls `CL_Vid_Restart_f` (`0x40fe9d`). VERIFIED (the calls). So a session
  `cl_language` reaches the menus at the next `vid_restart`, `snd_restart`
  or start.
- `CL_Vid_Restart_f` always shuts the UI down (`0x418e30` at `0x40fc9b`) and
  clears the UI's started flag (`0x155f3d4`). `CL_StartHunkUsers`
  (`0x4115c0`) restarts it through `CL_InitUI` (`0x418f10`: load the VM,
  check API version 7, `UI_INIT`). With no game up `SCR_DrawScreenField`
  (`0x416dd0`) then sends `UI_SET_ACTIVE_MENU` 1 (main), after
  `S_StopAllSounds`, whenever the UI is not full screen and the state is 0.
  VERIFIED (the calls). So every `vid_restart` reloads every menu under the
  new directory and leaves none open. While `sv_running` is set the command
  refuses with `Listen server cannot video restart.` VERIFIED (the test
  before the print).
- The language check 0x4a9b10 sets each language's flag (the table's
  second dwords at `0x571b34`) itself: 1 when a search path entry is
  localized (`+0xc` non-zero) for that language (`+0x10` its index), else
  0, counting the hits (`0x4a9b4c`..`0x4a9b7f`, `0x4a9c76`). VERIFIED. The
  pk3 scan (`0x42bd30`) makes such an entry for a file starting
  `localized_`, the language parsed off the name (`0x42bb40`) and matched
  against the table (`0x44aa90`); a missing or unknown name warns
  (`0x5642c8`, `0x564230`, then `Supported languages are:` once).
  VERIFIED. `0x42c250` makes them for directories. VERIFIED.
- The check then, VERIFIED (asm): with no hit it prints `^1ERROR: No
  languages available because no localized assets were found` (`0x5590a0`);
  it sets `cl_languagesavailable` to the count; it loads the current
  `cl_language`'s strings (`0x4a9d00`, `localizedstrings` for that
  language, flag not read); if that fails it walks the flagged languages in
  table order, forcing `cl_language` to each (`0x439650` with force 1) and
  loading again, stopping at the first that loads; if none does it forces
  `"0"` without loading. Each set refreshes the Asian flag `0xca26c0`
  (languages 8 to 12). `0x4a9d00`'s failures print only with
  `fs_ignoreLozalized` (`0x16318a4`) 0 and `cl_languagewarnings` on:
  `^3WARNING:` lines, or `Com_Error(7, ...)` (`No language string
  information available for %s`, `Could not load localization strings for
  %s: %s`) under `cl_languagewarningsaserrors`. Its callers:
  `FS_InitFilesystem` (`0x42d1c0`), `FS_Restart` (`0x42d2b0`), `Com_Init`
  (`0x437778`) and `CL_Vid_Restart_f` (`0x40fd6e`). VERIFIED (calls).
  That a table "loads" when `localizedstrings/<language>/` holds a `.str`
  is INFERRED from the message.
- A script menu (`ui_mp/scriptmenus/<name>.menu`, 0x40008330) takes the same
  two tries (`0x400083d6..0x4000844d`). VERIFIED (asm).
- `UI_LoadMenus`' second argument, when non-zero, zeroes the menu count
  before the list loads (0x40018ac0 stores 0 to 0x401bf400, the count
  `Menus_FindByName` reads at 0x40010561). 0 appends. VERIFIED (asm).
- The UI holds 64 menus, the lists' and the script menus' together, of 128 items
  each: `Menu_New` (0x40018960) skips a menu with `83 f8 40` at 0x40018974 on
  the count at 0x401bf400, `MenuParse_itemDef` (0x400186e0) an item with
  `cmp [ebx+0xc0], 0x80` at 0x400186e5. Neither prints. 1.5 has the same two
  (0x40019754, 0x400194c5). UO 1.51 holds 100 of 192 (`cmp eax, 0x64` at
  0x4001ca74, `cmp [ebx+0xc0], 0xc0` at 0x4001c655). VERIFIED (asm). Neither
  reads the block it skips, whose words then go to the block around it; vcod
  skips it whole.
- The lists bring 44 menus in 1.1, 47 in 1.5 and 51 in UO, off 47, 50 and 54
  files; the most items are 90, 112 and 139, each in the
  `weapon_americangerman` script menu. A zombie mod for 1.5 fills the 64: 45
  and the 19 script menus it precaches. VERIFIED (a count of the paks). vcod
  drops what retail drops (`ui_menu::Limits`); its own popup and the two rows
  it adds to the server page come on top. It reads 256 files of a list.
- `GetMenuBuffer` (0x40007c30, 1.5 the same) reads no list of 0x8000 bytes or more:
  `^1menu file too large: %s is %i, max allowed is %i`. CoD2's (Mac 0x14f276)
  has the same limit. VERIFIED (decompile). The game type names (section 6.1) go
  through it too. The longest list has 1986 bytes, and the files of one list
  538 KB of text and expanded words, both in a UO mod. VERIFIED (a count of the
  paks). vcod takes the limit, and the files of a list up to 16 MB.
- `_UI_Init` (0x4000d310, `vmMain` case 1 at `0x400076be`) sets
  `ui_menuFiles` back to `ui_mp/menus.txt` (`trap_Cvar_Set` at
  `0x4000d324`) before reading it at `0x4000d624`, so the UI always starts
  off the stock name. It then loads `ui_mp/ingame.txt` with reset argument
  0 (`0x4000d64c`). VERIFIED (asm).
- `ui_load` (string `0x4002fafc`, `UI_ConsoleCommand` at `0x40006d55`) runs
  `UI_Load` (0x400086c0): copy the name (field `+0x20`) of the menu
  `0x40016970` returns, read `ui_menuFiles` (empty reads
  `ui_mp/menus.txt`), reload that list with reset 1, then call `0x40010660`
  and `0x400134b0` with the saved name. VERIFIED (asm). INFERRED from Team
  Arena's `UI_Load`: `0x40016970` is `Menu_GetFocused`, the two calls are
  `Menus_CloseAll` and `Menus_ActivateByName`, so the focused menu reopens
  off the new files and `ingame.txt` is not reloaded.
- Stock `menus.txt` names three files no 1.1 pak ships:
  `ui/options_view.menu`, `ui/options_defaults.menu`,
  `ui_mp/in_rec_restart.menu`. Each costs a `^1menu file not found` line.
  VERIFIED (pak listings).
- The `ui/` files (`quit.menu`, `error.menu`, `options*.menu`) ship in
  `localized_english_pak0.pk3`, not `pak0.pk3`. VERIFIED (pak listings).
- `main.menu` opens with an `assetGlobalDef` naming the six fonts the UI
  registers (font slots in `cod11-hud-protocol.md` section 8) and the cursor
  `ui/assets/3_cursor3`. VERIFIED.
- Two `menudef.h` files exist: `ui/menudef.h` (included by `main.menu` and
  `ui/*.menu`) and `ui_mp/menudef.h` (included by `joinserver.menu`).
  `UI_SHOW_NOTFAVORITESERVERS` is `0x40` in the first and `0x1000` in the
  second; `UI_SHOW_FAVORITESERVERS` is `0x4` in both. VERIFIED. A parser
  resolves `#define`s per including file.
- `menu_background.menu` is not a menu. It is two `itemDef`s
  (`ui_mp/assets/main_back_top_mp.tga` over `0 0 640 320`,
  `main_back_bottom_mp.tga` over `0 320 640 160`) and a right-aligned
  `cvar "shortversion"` text at `630 472`, `#include`d inside the `main` and
  `joinserver` menuDefs. VERIFIED.

## 2. The main menu (`ui_mp/main.menu`, menuDef `main`)

`fullScreen 1`, rect `0 0 640 480`, `focusColor UI_FOCUS_COLOR`
(`.98 .96 .39 1`). `onOpen` closes `mods_menu` and `options_multi`, plays
`music_mainmenu` and runs `uiScript stopRefresh`. `onESC` closes the same
two and runs `ingameclose main`. VERIFIED.

Buttons, all `ITEM_TYPE_BUTTON`, `textscale .4`, `textaligny 14`, x 385,
15 tall, in rect order (VERIFIED):

| y | text | shown when | action |
|---|---|---|---|
| 190 | `@MENU_BACKTOGAME` | `cl_ingame` 1 | `ingameclose main; close ...; close main` |
| 190 | `@MENU_JOIN_GAME` ("Join a Game") | `cl_ingame` 0 | `close mods_menu; close options_multi; close main; open joinserver` |
| 220 | `@MENU_DISCONNECT` | `cl_ingame` 1 | `exec "disconnect"` |
| 220 | `@MENU_START_NEW_SERVER` | `cl_ingame` 0 | `close main; ...; open createserver` |
| 250 | `@MENU_MULTIPLAYER_OPTIONS` | always | `close mods_menu; open options_multi` |
| 280 | `@MENU_OPTIONS` | always | `close main; ...; open options_menu; open options_look` |
| 310 | `@MENU_MODS` | always | `open mods_menu; close options_multi` |
| 340 | `@MENU_SINGLE_PLAYER` | always | `open single_popmenu` |
| 370 | `@MENU_QUIT` | always | `open quit_popmenu` |
| 430 | `@MENU_AUTO_UPDATE` | `cl_updateavailable` 1 | `open auconfirm` |

Every action starts with `play "mouse_click"`; every `mouseEnter` plays
`mouse_over`. Both aliases are in `iw_sound.csv` with loadspec `menu`, as is
`music_mainmenu` (`music/mainmenu1.mp3`, streamed, looping). VERIFIED
(`pak1.pk3`).

`quit_popmenu` (`ui/quit.menu`, popup at `204 160 235 135`): Yes runs
`close main; close quit_popmenu; uiScript "quit"`; No and Esc run `close
quit_popmenu; open main`. `error_popmenu` (`ui/error.menu`, popup at `158 80
320 320`) shows `cvar "com_errorMessage"` as `autowrapped` centred text at
`textscale .25`, runs `uiScript clearError` on close and returns to `main`
on Esc. VERIFIED.

## 3. Menu scripts

Script words in the front-end files: `play`, `open`, `close`, `show`,
`hide`, `setitemcolor`, `setcvar`, `exec`, `ingameclose`, `uiScript`.
VERIFIED (the files). `setcvar`, `exec`, `ingameclose`, `execKey` and the
`execOnCvar*Value` family are strings in `ui_mp_x86.dll` (`0x4002dbe0`,
`0x4002dbd8`, `0x4002dc5c`, `0x4002d280`, `0x4002db94`). VERIFIED.
INFERRED from RTCW-MP's `ui_shared.c` `Item_RunScript`: a script is a token
stream, each command takes a fixed argument count, `;` is optional, and a
word the table lacks goes to `UI_RunMenuScript` with the rest of the stream.
Stock files rely on that: `joinserver`'s `onEsc` is `uiScript closeJoin`
and `close joinserver` with no `;` between. VERIFIED (the file).

`uiScript` names the stock browser and main menu use, each a string in
`ui_mp_x86.dll` (VERIFIED):

| name | string | note |
|---|---|---|
| `RefreshServers` | `0x4002eb24` | compared at `0x4000aa43` |
| `RefreshFilter` | `0x4002eb14` | |
| `UpdateFilter` | `0x4002ea40` | |
| `ServerSort` | `0x4002e988` | |
| `JoinServer` | `0x4002ea00` | compared at `0x4000ad6c`; formats `connect %s` (`0x4002e9f4`, pushed at `0x4000adc8`, `0x4000ae04`) |
| `closeJoin` | `0x4002ea70` | |
| `addFavorite` | `0x4002e8cc` | |
| `quit` | `0x4002e9cc` | |
| `StopRefresh` | `0x4002ea50` | the menu spells it `stopRefresh` |
| `clearError` | `0x4002eb64` | |

A script, and a `showCvar` or `hideCvar` list, is one text of at most 1023
characters. `PC_Script_Parse` (UI 0x4000f6c0, 1.5 0x4000fee0, UO 0x40012310;
cgame 0x300408b0, 0x30042250, 0x300507f0) joins the words up to the first `}` in
a buffer of 0x400 bytes, each as `"word" ` and one of a single character bare,
and drops what does not fit, the rest of a word too; the text is split again when
it runs. A `cvarStrList` or `cvarFloatList` holds 32 entries (`cmp eax, 0x20` at
0x40017cfa and 0x40017e29, UO 0x4001ba87 and 0x4001bbed) and the 32nd fails the
menu. VERIFIED (asm). The engine's botlib reads no file past a word over
`MAX_TOKEN` 1024 (`string longer than MAX_TOKEN = %d`). VERIFIED (string). The
longest script is 537 characters in 1.1 (`ui_mp/vid_restart.menu`) and 910 in 1.5
and UO (`ui_mp/createserver.menu`, `onClose`), no mod I have has a longer one; the
longest list has 13 entries, the longest word 166 characters. VERIFIED (a count).
vcod holds the same text (`menu::Script`) and keeps all 32 entries.

An unknown name logs `unknown UI script %s` (`0x4002e7bc`, pushed at
`0x4000b4d7`). VERIFIED.

## 4. The browser (`ui_mp/joinserver.menu`)

- The list is an `ITEM_TYPE_LISTBOX`, `feeder FEEDER_SERVERS` (2), at
  `19 145 600 302` in a menu at `1 0`: `elementheight 15`, `textscale .25`,
  `textaligny -1`, `outlinecolor .19 .3 .2 .45`, six columns at x 2, 21,
  286, 400, 464, 548 with character caps 20, 40, 20, 10, 10, 20,
  `doubleClick { uiScript JoinServer }`. VERIFIED.
- Column headers are buttons running `uiScript ServerSort 0` .. `5`.
  `Refresh List` runs `uiScript RefreshServers`, `Quick Refresh`
  `RefreshFilter`, `Join Server` (at `510 453`) closes four menus then runs
  `uiScript JoinServer`. VERIFIED.
- Owner draws: `UI_NETSOURCE` (220), `UI_SERVERREFRESHDATE` (247),
  `UI_JOINGAMETYPE` (253). The `UI_SERVERMOTD` item and both `mappreview`
  items (`UI_NETMAPCINEMATIC` (246) at `497 3 100 80`, and a filled rect on
  the same spot) sit inside `/* */`, so the stock browser draws no map
  preview. VERIFIED (`ui_mp/joinserver.menu` in `pak0.pk3`; no other 1.1
  menu names `UI_NETMAPPREVIEW` or `UI_NETMAPCINEMATIC`).
- Their strings are in `exe.str`: `EXE_NETSOURCE` "Source:     %s",
  `EXE_INTERNET`, `EXE_ALL`, `EXE_WAITINGFORMASTERSERVERRESPONSE`,
  `EXE_GETTINGINFOFORSERVERS` "Getting info for %d servers (ESC to cancel)",
  `EXE_REFRESHTIME` "Refresh Time: %s". VERIFIED (the `.str` file; key
  strings at `0x4002f058`, `0x4002f884`, `0x4002f86c`, `0x4002efb0`,
  `0x4002efd4`, `0x4002efa0`).
- The rate picker is an `ITEM_TYPE_MULTI` on `rate`, `cvarFloatList` 2500,
  3000, 4000, 5000, 25000. VERIFIED.

### 4.1 Server list columns

The feeder's text function switches on the column through the jump table at
`0x4000cb58` (`jmp [esi*4+0x4000cb58]` at `0x4000c8ad`, six entries). Before
the switch it reads the server's `ping` key as an integer
(`0x4000c88c`..`0x4000c89c`). VERIFIED. Per column, INFERRED off the
branches:

| col | text |
|---|---|
| 0 | `X` (`0x4002e44c`) when `pswrd` (`0x4002e764`) is non-zero, else nothing |
| 1 | `hostname` when the ping is above 0, else `addr` |
| 2 | `mapname` (`0x4002e7b4`) |
| 3 | `%s (%s)` (`0x4002e444`) over `clients` and `sv_maxclients` |
| 4 | `gametype` (`0x4002f9c0`), `?` when empty |
| 5 | the ping when above 0, else `...` (`0x4002e43c`) |

1.5's menu has nine columns with hardware, PunkBuster and mod icons and
marks; its feeder is in `cod15-protocol-diff.md` section 11.

The 1.2-1.4 patch pak `pak8.pk3` ships a `joinserver.menu` with eight
columns (`columns 8`, positions 2 22 41 306 420 484 548 568) under tabs
password, hardware, server, map, players, type, mod, ping. VERIFIED off the
asset. That this is its feeder's order is INFERRED off the header.
`paka.pk3` (1.5) keeps the eight-column block commented out above its nine.
vcod lays out only six and nine (`columns_for`), so an eight-column list
draws in 1.1's order with its last two columns empty, as 1.1's feeder
does: its jump table takes columns 0 to 5 and any other returns `""`
(`cmp esi,5; ja 0x4000cb3d` at `0x4000c8a4`, the empty string
`0x4002dfb9`). VERIFIED. 1.5's takes 0 to 8 (`cmp esi,8` at `0x4000cf09`).
VERIFIED. The eight-column file loads only under a 1.2-1.4 UI module,
which no supported install has: on 1.5 `paka.pk3`'s `joinserver.menu`
replaces `pak8.pk3`'s by name (both ship in 1.5's `main/`). VERIFIED (the
paks). The cells follow the UI module, not the menu's column count, on
retail; vcod picks by the count, which differs only for a mod's nine-column
list on 1.1 or six on 1.5. INFERRED.

## 5. Master query

- `RefreshServers` with source 1 (Internet) runs `globalservers 0 %s full
  empty` (`debug_protocol` when set, `0x4000ebb9`) or `globalservers 0 %d
  full empty` (`0x4002e02c`, pushed at `0x4000ebe4`) with the `protocol`
  cvar read at `0x4000ebd2`. Source 0 runs `localservers` (`0x4000eb5b`).
  VERIFIED for the strings and pushes. INFERRED for the source branch (`cmp
  eax,1` at `0x4000eb8b` on `0x401c146c`).
- `CL_GlobalServers_f` (`0x413890`, `globalservers`) prints its usage under
  three arguments, resolves `codmaster.activision.com` (`0x566120`, pushed
  at `0x4138d6`) on port `0x501e` (20510, pushed at `0x4138e4`), and formats
  `getservers %s` (`0x566110`, pushed at `0x41392c`). VERIFIED. No cvar
  picks the master name. INFERRED from the push. The arguments after the
  master number go into the request, giving
  `\xff\xff\xff\xffgetservers 1 full empty`. INFERRED from the format and
  the argument loop. The live master answers exactly that request.
- Live, 2026-10-08: `getservers 1 full empty` to `codmaster.activision.com`
  port 20510 returned one 378-byte packet:
  `\xff\xff\xff\xffgetserversResponse\n\0`, 50 entries of `\`, four address
  bytes and a big-endian port, then `\EOF`. VERIFIED by capture.
- `CL_ServersResponsePacket` (`0x4107b0`) is called from the connectionless
  dispatch after an 18-character compare against `getserversResponse`
  (`0x566e34`, loaded at `0x410e9c`). VERIFIED. INFERRED off its loop: it
  skips to each `\`, takes six bytes as address and port, needs a `\` after
  them, and stops at 256 entries, at `\EOT`, or with fewer than seven bytes
  left. The whole list caps at `0x800` servers. The length check, not the
  `EOT` compare, catches the master's `\EOF`.
- Each server is then sent `getinfo xxx` (`0x5660e0`, pushed at `0x413da7`
  and `0x413fcb`). VERIFIED. The `infoResponse` handler reads `clients`,
  `hostname`, `sv_maxclients`, `gametype`, `game`, `nettype`, `minping`,
  `maxping`, `sv_allowAnonymous` and `pswrd` (string refs at
  `0x412aa1`..`0x412b0d`). A packet of another protocol logs `Different
  protocol info packet: %s` (`0x566354`, pushed at `0x412c7a`). VERIFIED.
- Live `infoResponse`, 2026-10-08: `\challenge\xxx
  \protocol\1\hostname\...\mapname\...\clients\N\sv_maxclients\N\gametype\...
  \pure\0\sv_allowAnonymous\0\pswrd\0|1`, some with a `codextended\v20` pair
  after `pure`. Hostnames carry `^N` colour codes and raw bytes below 0x20
  and above 0x7f; one gametype was `^7dm`. `getstatus` returns the full
  serverinfo and player lines (the `serverinfo` popup's data). VERIFIED by
  capture.
- The retail 1.1d server on a local port answered vcod's `getinfo`, listed
  among the master's 50, and `JoinServer` on it connected and loaded the
  map. VERIFIED 2026-10-08.

## 6. Sources and the display list

- `ui_netSource` picks the list: 0 Local, 1 Internet, 2 Favorites. The
  `UI_NETSOURCE` owner draw prints `EXE_LOCAL`, `EXE_INTERNET` or
  `EXE_FAVORITES` from the pointer table at `0x40036ad8`. VERIFIED. The cvar
  is archived, default `0` (cvar table entry `0x40036c8c`: name
  `0x4002f710`, default `"0"`, flags 1), so a first run opens on Local.
  VERIFIED. A retail `config_mp.cfg` has `seta ui_netSource "0"` and the
  four `ui_browserShow*` cvars at `"1"`. VERIFIED (the file).
- `UI_NetSource_HandleKey` (`0x40009b90`) steps the source up on keys 200,
  `0xd`, `0xbf` and down on 201, wraps to 0..2, rebuilds the display list,
  starts a refresh unless the new source is Internet (`cmp` against 1 before
  the call to `0x4000ea90`), and writes `ui_netSource`. INFERRED off the
  branches. That 200 and 201 are the mouse buttons is INFERRED from the
  click handling.
- `UpdateFilter` (compared at `0x4000ac82`, run by `joinserver`'s `onOpen`)
  starts a refresh only on Local (`test eax,eax` on `0x401c146c` at
  `0x4000ac97`), then rebuilds the display list. INFERRED.
- The refresh starter (`0x4000ea90`) dates the refresh (below), then sends
  `localservers` for source 0 (`0x4000eb5b`) with 1000 ms
  (`DAT_401ea684 = now + 1000`), or `globalservers` with 5000 ms for source
  1. Source 2 sends nothing. VERIFIED for the strings. INFERRED for the
  timings, off the stores.
- `UI_SERVERREFRESHDATE` (`0x40008fc5`): during a refresh it prints
  `EXE_WAITINGFORMASTERSERVERRESPONSE` while `LAN_GetServerCount` (trap
  `0x4f`) is negative, else `EXE_GETTINGINFOFORSERVERS` with that count
  (`0x4000905d`..`0x4000906e`). After it, `EXE_REFRESHTIME` with
  `ui_lastServerRefresh_<source>` (`0x400090fa`..`0x4000913b`). INFERRED
  off the branches.
- `UI_BuildServerDisplayList` (`0x4000b800`) lists a server only when the
  engine has it visible and its ping is above 0, except on Favorites, which
  lists every entry (`0x4000b957`). INFERRED off the branches: the drops
  then run in this order, each a `LAN_MarkServerVisible(source, n, 0)` (trap
  `0x52`):

  | drop | when | at |
  |---|---|---|
  | address | `addr` is `000.000.000.000` (`0x4002e76c`) | |
  | empty | `ui_browserShowEmpty` 0 and `clients` 0 | `0x4000b9d4` |
  | full | `ui_browserShowFull` 0 and `clients` = `sv_maxclients` | `0x4000b9f5` |
  | password | `ui_browserShowPassword` 0 and `pswrd` non-zero | `0x4000ba2d` |
  | no password | `ui_browserShowNoPassword` 0 and `pswrd` 0 | `0x4000ba65` |
  | game type | `gametype` against the `ui_joinGameType` entry | |
  | game | `game`; its table at `0x4002d700` holds only `EXE_ALL` | |

  The four `ui_browserShow*` vmCvars sit at `0x401c3980`, `0x401ef3c0`,
  `0x401efcc0`, `0x401c3860` (table entries `0x40036ddc`, `0x40036dcc`,
  `0x40036dec`, `0x40036dfc`), archived, default `"1"`. VERIFIED (the
  table).
- Display flags: `UI_SHOW_FAVORITESERVERS` (4) shows an item only on
  Favorites, `UI_SHOW_NOTFAVORITESERVERS` (`0x1000`) only off it
  (`0x40009780`, the `& 4` and `& 0x1000` tests on `ui_netSource`).
  INFERRED. A bit it does not test counts as passed. An item with any
  `ownerdrawFlag` has its visible bit written from that test on every paint
  (1.1 `0x400166f5`..`0x4001671e`, 1.5 `0x40017385`, UO `0x4001a048`), over
  the file's `visible` and a script's `show` or `hide`. VERIFIED (the
  instructions). Only two stock items carry the key, both in
  `joinserver.menu`, the same in 1.1, 1.5 and UO: `addFavorite` (`0x1000`,
  `visible 0`) and `delfavorite` (4, `visible 1`), on one rect. VERIFIED (a
  grep of every `.menu` in the stock paks). So Add To Favorites shows on
  Local and Internet and Delete Favorite in its place on Favorites. VERIFIED
  (pictures, retail 1.1 and UO, Local and Favorites). `createFavorite`
  (`showCvar { "2" }` on `ui_netSource`) shows on Favorites. The button runs
  `uiScript addFavorite` and opens `fav_message_popmenu`; its hover item
  `message_addFavorite` has its text commented out and shows none. VERIFIED
  (the file). vcod: `Ui::shown`.

### 6.1 The game type filter

- `UI_LoadGameTypes` (`0x4000cf80`) builds two lists: the join list (count
  `0x401e33ec`, 8-byte entries from `0x401e33f0`: script name, display
  name) and the game type list Start New Server reads (count `0x401e32e8`,
  entries from `0x401e32ec`). Join entry 0 is `All` (`0x4002f0c8`) with an
  empty display name (`0x4002dfb9`). Then
  `trap_FS_GetFileList("maps/mp/gametypes", "gsc")` (`0x40019000`, strings
  `0x4002e3f4`, `0x4002e408`) fills both: a name starting `_` is skipped
  (`cmp byte [esi],0x5f` at `0x4000d030`), `.gsc` (`0x4002e3ec`) is cut, and
  the script name goes into both lists. VERIFIED (asm).
- A full list stops the loop with `Too many game type scripts found! Only
  loading the first %i` and 31 (`push 0x1f` at `0x4000d152`). The join
  list's cap of 32 (`cmp ...,0x20` at `0x4000d05a`, `0x4000d062`) bites
  first, as it holds `All` too. VERIFIED (asm). None found prints `No game
  type scripts found in maps/mp/gametypes folder` (`0x4002e358`). VERIFIED.
- The display name is the first token (`0x400054f0`, `COM_Parse`'s shape)
  of `maps/mp/gametypes/<script>.txt` (`0x4002e390`). A missing file names
  the entry after its script. The loader `0x40007c30` prints `^1menu file
  not found: %s, using default` (`0x4002f344`) on a miss. VERIFIED for the
  strings and the branch at `0x4000d0b6`. INFERRED that `0x40007c30` is
  Team Arena's `GetMenuBuffer`.
- Stock: `pak5.pk3` holds `maps/MP/gametypes/` with `bel`, `dm`, `re`,
  `sd`, `tdm` and the four `_` helpers. The `.txt` files read
  `"BEL_BEHIND_ENEMY_LINES"`, `"DM_DEATHMATCH"`, `"RE_RETRIEVAL"`,
  `"SD_SEARCH_AND_DESTROY"`, `"TDM_TEAM_DEATHMATCH"`, keys into
  `localizedstrings/english/<script>.str` (`dm.str`'s `DEATHMATCH` is
  "Deathmatch"). VERIFIED (the paks).
- The list runs in `FS_GetFileList`'s order. `FS_ListFilteredFiles`
  (CoDMP.exe `0x42b2a0`) walks the search path from `0x1407420`, newest pak
  first, and each pak's file table (`pak+0x31c`, 24-byte entries, count at
  `pak+0x30c`) in order, adding through `0x42b200`, which skips names
  already listed. It never sorts. VERIFIED (decompile). That the file table
  keeps the zip's central-directory order is INFERRED (Q3's
  `FS_LoadZipFile`). A loose directory is listed through `0x460770` only on
  an unpure path. VERIFIED (the branch). So a mod pak's game types come
  ahead of pak5's five, which are alphabetical in the zip (`unzip -l`).
  VERIFIED. `UI_LoadArenas`' `.arena` files list the same way. vcod reads
  both off `Pk3Fs::file_list`, each directory's loose files after its paks
  on an unpure path (cod11-server-handshake.md, "Loose files").
- 1.1 `CoDMP.exe` calls `FS_ListFilteredFiles` from four places:
  `FS_GetFileList` (`0x42b750`, which hands `$modlist` to `FS_GetModList`
  `0x43b030`), the sound alias loader (`0x4028e0`, `soundaliases`/`csv`),
  and `0x4afb10` (two calls). VERIFIED (decompile, the calls). Of the lists vcod takes, only the game types, the arenas,
  UO's `vehicles/` (`coduo-vehicles.md` 10.1) and the alias csvs read
  `Pk3Fs::file_list`; the order of the csvs settles only rows tied on name
  and sequence (`cod11-sound-system.md` 1a, 1e). Script menus, levelshots
  and effects load by name on retail, so vcod's sorted listings of them
  change nothing. INFERRED (no list call reaches them). An unpure path's
  loose game types, arenas and csvs are in vcod's lists too.
- The UI also runs the loader from `UI_Load` (`0x4000871d`) and the
  `loadGameInfo` menu script (`0x4002eb40`, call at `0x4000aa25`). VERIFIED
  (the calls).
- `ui_joinGametype` (vmCvar row `0x40036cbc`, integer at `0x401c374c`):
  archived, default `"0"`. VERIFIED (the table). `UI_DrawJoinGameType`
  (`0x400088b0`) resets it to `0` when it reads below 0 or above the join
  count, then prints the entry's display name through the localize call
  (`0x4000ec20`), or `EXE_ALL` (`0x4002f86c`) when the name is empty.
  VERIFIED (asm). The bound test is `jle` against the count, so a value
  equal to the count reads one past the list. INFERRED. vcod reads it as
  All.
- `UI_JoinGameType_HandleKey` (`0x40009b10`) steps up on keys 200, `0xd`,
  `0xbf` and down on 201, wraps to `0 .. count-1`, writes the cvar (`%i`,
  `0x4002fa84`) and rebuilds the display list (`0x4000b800` with 1). It
  starts no refresh. VERIFIED (asm).
- In `UI_BuildServerDisplayList` the filter runs only when the selected
  entry's display name is non-empty (`0x4000baaa`). The server's `gametype`
  (`0x4002f9c0`) is compared to the entry's script name with `0x40005e00`,
  which calls `0x40005d60` with limit 99999 (Q3's `Q_stricmp` over
  `Q_stricmpn`). A mismatch hides the server. VERIFIED for the calls.
  INFERRED from the Q3 shape that the compare folds case. It keeps colour
  codes, so a server reporting `^7dm` (section 5) passes only All.
- The localize call (`0x4000ec20`) returns the key itself for a missing
  reference. With `cl_languagewarnings` (vmCvar row `0x40036e48`, default
  `"0"`) set it prints `^3WARNING: Could not translate ui string "%s"`
  (`0x4002dfd8`) and wraps the key in `^1UNLOCALIZED(^7` .. `^1)^7`.
  `cl_languagewarningsaserrors` (`0x40036e58`) makes it an error. VERIFIED
  (branches `0x4000ec30`..`0x4000ed0f`, the table rows).

### 6.2 The refresh date

- `UI_StartServerRefresh` (`0x4000ea90`) reads `trap_RealTime`
  (`0x40019770`) and stores `ui_lastServerRefresh_<source>` (`0x4002f000`)
  as `%s %i, %i   %i:%02i` (`0x4002e07c`; three spaces before the hour):
  the month's localized abbreviation (table `0x40036aa8`, by `tm_mon`), the
  day, `tm_year + 1900` (`0x76c`), hour, minute. VERIFIED (asm). Its
  argument then picks a full refresh or a re-ping (`0x4000eaf9`); both are
  dated. VERIFIED. That the time is local is INFERRED from Q3's
  `Com_RealTime` (`localtime`).
- The month table runs `EXE_MONTH_ABV_JANUARY` .. `_DECEMBER`, but June is
  `EXE_MONTH_ABV_JUN` while `exe.str` defines `MONTH_ABV_JUNE` ("Jun").
  Every other month matches. VERIFIED (the table,
  `localized_english_pak1.pk3`). So a June refresh reads `Refresh Time:
  EXE_MONTH_ABV_JUN 11, 2026   14:05` with `cl_languagewarnings` 0.
  INFERRED from the localize call.
- The cvar is not in the vmCvar table and a retail `config_mp.cfg` holds
  none, so it lives for one run. VERIFIED (the table, the file). A source
  not refreshed this run prints `Refresh Time: ` alone. INFERRED.
- At the end `UI_StopServerRefresh` (`0x4000e9b0`) prints to the console
  `%d servers listed in browser with %d players.` (`0x4002e0d0`) and, when
  the source holds more than it lists, `%d servers not listed (filtered out
  by game browser settings)` (`0x4002e090`). Neither is drawn. VERIFIED
  (the strings and pushes).

### 6.3 The map preview

- `UI_FeederSelection` for `FEEDER_SERVERS` (`0x4000ccee`) reads the
  selected server's info, registers `levelshots/<mapname>` (`0x4002f9cc`,
  `0x4000cd2a`, through `0x400191c0` with 2,
  `trap_R_RegisterShaderNoMip`'s shape) into `0x401ec6b0`, and stops a
  running server cinematic (`0x401ec6b4`). It never starts one; Team Arena's
  `<map>.roq` call is gone. VERIFIED (asm).
- `UI_OwnerDraw`'s jump table (`0x40009700`, index bytes `0x40009740`, base
  200) sends 221 (`UI_NETMAPPREVIEW`) to `0x40008b60` and 246
  (`UI_NETMAPCINEMATIC`) to `0x40008bb0`. `0x40008bb0` clamps
  `ui_currentNetMap` (`0x4002f5bc`), draws a running server cinematic, else
  falls through to `0x40008b60`, which draws the registered levelshot when
  its handle is above 0, else `menu/art/unknownmap` (`0x4002f078`), over
  the owner draw's rect. VERIFIED (asm). INFERRED from Q3: a missing image
  registers as 0, so a map without a levelshot draws `menu/art/unknownmap`.
- The 1.1 paks hold `levelshots/<map>.dds` (1024x1024 DXT1) for the twelve
  stock maps and `levelshots/unknownmap.jpg`, all in
  `localized_english_pak1.pk3`. No pak holds `menu/art/unknownmap`.
  VERIFIED (pak listings, the DDS header).
- Only a mod's menu shows any of this (section 4).

### 6.4 The sort

- `ServerSort <n>` (1.1 `0x4000aeab`) parses its column and does nothing
  without one; a column equal to the sort key (`0x401ea68c`) flips `sortDir`
  (`0x401ea690`), then the key is stored and the display list re-sorted
  (`0x40009de0` with 1: qsort `0x4001a230` through the trap compare
  `0x40009db0`). VERIFIED (asm). `sortDir` is never reset, so a new column
  sorts in the direction the last one was left in. VERIFIED (no other
  store). The UI init sorts on key 1, the name (`0x4000d667`), `sortDir` 0.
  VERIFIED (asm).
- A server joins the display list by binary insertion (`0x4000b790`..
  `0x4000b7d3`, TA's `UI_BinaryServerInsertion`: a compare of 0 inserts at
  the probe, only a 1 moves right). VERIFIED (asm).
- `LAN_CompareServers` (trap `0x62`, CoDMP.exe `0x417d40`, arguments source,
  key, `sortDir`, the two entries) takes keys 0..5, the six columns: 0 a
  `pswrd` after none (`+0xb4`), 1 the hostname and 2 the mapname by
  `Q_stricmp` (`0x44ab30` to `0x44aa90`, 99999: a-z folded to upper over
  signed chars, so `[`, `^` and `_` come after the letters), 3 `clients`
  (`+0x98`) and 5 the ping (`+0xa8`) as ints, 4 the game type (`+0x78`) by
  `Q_stricmp`'s sign. A tie returns 0; `sortDir` negates the result
  (`0x417dfa`..`0x417e16`). VERIFIED (asm). The strings are the raw 32-byte
  fields, colour codes kept. INFERRED (the field layout, section 8).
- 1.5's and UO's compare add a tie chain and the alphanumeric name compare
  (`cod15-protocol-diff.md` 11).
- vcod's sort is stable: entries that compare equal keep the list's order,
  where retail's insertion and qsort put them at their probes.

## 7. Local servers (`localservers`)

- `CL_LocalServers_f` (CoDMP.exe `0x413710`, registered at `0x428840` as
  `localservers`) prints `Scanning for servers on the local network...`
  (`0x5661b0`) and zeroes the Local count (`0x155f400`) and its 128
  `0xb8`-byte entries from `0x155f404`, except the `int` at `+0xac` (the
  loop at `0x413750` saves and restores it). It sends
  `\xff\xff\xff\xffgetinfo xxx` (`0x5661a0`) through `NET_SendPacket`
  (`0x4493e0`) to a type 3 netadr (`NA_BROADCAST`, stored at `0x4137ac`) on
  port `htons(0x7120 + j)` for `j` 0..3 (`0x413792`, `cmp ebp,4`), in two
  rounds (`mov [esp+0x10],2`, `dec`/`jne` at `0x413872`): eight packets,
  28960..28963 twice. VERIFIED (the string, the port base, both loop
  counts). That `NA_BROADCAST` goes to `255.255.255.255` is INFERRED from
  Q3's `NetadrToSockadr`. The socket sets `SO_BROADCAST` (the `UDP_OpenSocket:
  setsockopt SO_BROADCAST` warning string). VERIFIED for the string.
- Live, 2026-10-09, in a network namespace with only a dummy interface (a
  host firewall can drop a broadcast's local copy): one `getinfo xxx`
  broadcast to `255.255.255.255:29661` and `:29662` was answered by the
  retail 1.1d server and by vcod-server with their usual `infoResponse`.
  The retail one, run with `g_password secret`, sent `pswrd\1`. VERIFIED by
  capture (`lan_scan_live` in `crates/client/src/frontend/browser.rs`
  reruns it on vcod's scan).
- An answer no ping slot waits on, while the last ping source is Local,
  goes into the Local list with ping -1 and empty fields; past 128 it
  prints `MAX_OTHER_SERVERS` (1.5 stores `0xffff` at `0x414580`).
  VERIFIED. The next `CL_UpdateVisiblePings` sends it a `getinfo` of its
  own, whose answer brings the info and the ping. INFERRED (the ping -1
  is what that loop picks).

### 7.1 Pings

- 16 ping slots at `0x15ca660`, `0x41c` bytes each (address, its port at
  `+0x12` marking the slot used, start `+0x14`, time `+0x18`, info
  `+0x1c`): the bounds `0xf`/`0x10` and the 2 x 8 loops in `0x413b60` and
  `0x413de0`. VERIFIED. 1.5 has 16 too (`0x1895720`). VERIFIED.
- `CL_UpdateVisiblePings` (`0x413de0`, UI trap `0x53`): with fewer than 16
  waiting it fills free slots with the source's visible entries whose ping
  is -1 and that no slot holds, start `cls.realtime` (`0x155f3e0`), and
  sends each `getinfo xxx` (`0x413fcb`). Then it runs `CL_GetPing` on every
  used slot and frees the ones with a time. It returns true when anything
  waited, went out or finished. VERIFIED.
- `CL_GetPing` times a slot out past `cl_maxPing` (registered at
  `0x41228d`, default `"800"`, archived; floor 100 at `0x413a7d`): the
  entry takes the slot's stored time, 0, and the slot's info buffer, which
  nothing clears at send time (`0x413a8d`, `0x413fac`). VERIFIED. A ping
  of 0 hides it and nothing pings it again. INFERRED.
- A reply's ping is `cls.realtime - start + 1` (near `0x412d4a`); 1.1 drops
  a reply whose `protocol` is not 1. VERIFIED. 1.5 times it off
  `timeGetTime()` less a base (`0x41582e`, `0x41524b`, `inc` at
  `0x41445f`). VERIFIED.
- `UI_DoServerRefresh` (`0x4000ea00`, every UI frame from `0x40001970`)
  waits on Local while the list is empty and on Internet while its count
  is negative; Favorites never waits. Before the refresh time it returns
  only while waiting; otherwise trap `0x53` true sets the refresh time a
  second on, false with no wait rebuilds the list and stops the refresh
  (`0x4000e9b0`). VERIFIED. So no time limit ends a refresh: a Local one
  nobody answers or an Internet one whose master never answers runs until
  Esc, and a Local answer that lands after the stop stays hidden.
  INFERRED.

## 8. Favourites (`servercache.dat`)

- `LAN_LoadCachedServers` (CoDMP.exe `0x417490`) reads `servercache.dat`.
  `LAN_SaveServersToCache` (`0x417570`) writes the same seven fields.
  VERIFIED:

  | field | address | size |
  |---|---|---|
  | Internet count | `0x1565004` | `int` |
  | favourites count | `0x15c400c` | `int` |
  | third count | `0x15c1008` | `int` |
  | size, must be `0x64c00` (else counts zeroed) | | `int` |
  | Internet entries | `0x1565008` | `0x5c000` |
  | favourites | `0x15c4010` | `0x5c00` |
  | third block | `0x15c100c` | `0x3000` |

  The file is 16 + `0x64c00` = 412688 bytes. A 1.1 install's copy beside
  `CoDMP.exe` is that size with all counts 0. VERIFIED (the file). The
  Local list is never cached. VERIFIED (not among the fields). The third
  block is the master's overflow: `CL_ServersResponsePacket` (`0x4107b0`)
  fills the 2048 Internet entries, then keeps up to `0x800` more six-byte
  addresses there (`0x410944`..), and `CL_UpdateVisiblePings` takes them
  back from its end for an Internet entry whose ping is 0 (`0x410750`,
  `0x4140a7`). VERIFIED.
- Load copies the blocks raw and save writes the entries as they stand:
  last hostname, map, counts and ping; nothing resets a ping or the
  visible flag. VERIFIED. Opening the browser on Internet starts no
  refresh (`UpdateFilter`), and `BuildServerDisplayList(1)` marks every
  entry visible (trap `0x52` with -1, 1 at `0x4000b8f5`). VERIFIED. So the
  last run's Internet list shows with its saved pings, unpinged, until a
  refresh. INFERRED. `RefreshFilter` (Quick Refresh) runs `0x4000ea90(0)`
  (the push at `0x4000aa7c`). VERIFIED. That runs `LAN_ResetPings` (trap
  `0x54`, ping -1 on all 2048), then pings the cached list. INFERRED.
- An entry is `0xb8` bytes. `LAN_GetServerInfo` (`0x417a10`) reads it into
  an info string with keys `hostname`, `mapname`, `clients`,
  `sv_maxclients`, `ping`, `minping`, `maxping`, `game`, `gametype`,
  `nettype`, `addr`, `sv_allowAnonymous`, `pswrd` (string refs
  `0x5663d0`..`0x566378`). VERIFIED. The layout, read off the load order,
  is INFERRED:

  | offset | field |
  |---|---|
  | `0x00` | 20-byte netadr: `int` type (4 `NA_IP`, 2 loopback per `NET_AdrToString` `0x449150`), IP at +4, big-endian port at +18 |
  | `0x14`, `0x34`, `0x54`, `0x74`, `0x78` | `hostname`, `mapname`, `game`, `nettype`, `gametype` (32-byte strings) |
  | `0x98`, `0x9c` | `clients`, `sv_maxclients` |
  | `0xa0`, `0xa4`, `0xa8` | `minping`, `maxping`, `ping` (`LAN_ResetPings` `0x417600` writes -1) |
  | `0xac` | visible flag (`LAN_AddServer` sets 1) |
  | `0xb0`, `0xb4` | `sv_allowAnonymous`, `pswrd` |
- The UI reaches the lists through traps (syscall pointer `0x40036030`):
  `0x55` loads the cache, `0x56` saves it (CoDMP.exe dispatch `0x418314`,
  cases at `0x4187a0`, `0x4187ac`). The UI loads from its init
  (`0x40007c30`) and saves from its shutdown (`0x40007c20`). VERIFIED (the
  cases and call sites). So retail writes the file at UI shutdown, not on
  each change.
- `LAN_AddServer` (trap `0x57`, `0x417640`) returns -1 when the list is
  full (128 for favourites), -2 when `NET_StringToAdr` (`0x449690`) fails, 0
  when the address is listed (`NET_CompareAdr` `0x449230`), else copies the
  address and name (`strncpy` of `0x1f` bytes) and returns 1. INFERRED off
  the branches. `LAN_RemoveServer` (trap `0x58`, `0x4177d0`) parses the
  address and closes the gap with `0xb8`-byte moves. INFERRED.
- `UI_RunMenuScript`'s favourite scripts (VERIFIED for the string
  compares):

  | script | at | acts on | adds or removes |
  |---|---|---|---|
  | `addFavorite` | `0x4000b01b` | off Favorites | adds the selection's `hostname`, `addr` (`0x4002e8c0`, `0x4002e8b8`) |
  | `deleteFavorite` | `0x4000b0af` | Favorites | removes the selection's `addr` when non-empty |
  | `createFavorite` | `0x4000b13c` | Favorites | adds `ui_favoriteName`, `ui_favoriteAddress` (`0x4002e888`, `0x4002e874`) |

  The add (`0x4000a4a0`) sets `ui_favorite_message`: an empty name
  `@EXE_FAVORITENAMEEMPTY`, an empty address `@EXE_FAVORITEADDRESSEMPTY`,
  then `LAN_AddServer(2, ...)`'s 0, -1, -2, 1 give `@EXE_FAVORITEINLIST`,
  `@EXE_FAVORITELISTFULL`, `@EXE_BADSERVERADDRESS`, `@EXE_FAVORITEADDED`.
  Each also prints the localized text with `%s\n` (`0x4002ede4`). VERIFIED:
  the strings and their pushes. INFERRED: the order of the checks.
  `fav_message_popmenu` shows `ui_favorite_message`.
- Retail writes the whole file at UI shutdown. vcod writes the favourites
  block after every add and delete and at the end of a Favorites refresh, and
  the Internet block at the end of an Internet refresh, and keeps every other
  byte of an existing file. An entry it cannot address (IPX, loopback) stays
  as read.

### 8.1 The other games' caches

- 1.5 (`CoDMP.exe` load `0x4190d0`, parse `0x419000`, save `0x419140`),
  UO (`CoDUOMP.exe` `0x41a5b0`, `0x41a4e0`, `0x41a620`) and CoD2 1.3
  (`CoD2MP_s.exe` `0x4b56e0`, `0x4b5610`, `0x4b5750`) share a shape 1.1
  has not. VERIFIED (asm). In file order: an int that must be 1, the
  Internet count (below `0x4e20`), the favourites count (below `0x80`),
  the blocks' size (`0x2d7480` on 1.5 and CoD2, `0x2eaf00` on UO), the
  Internet list (20000 entries: `0x2d2a80`, UO `0x2e6300` bytes), then
  the favourites (128: `0x4a00`, UO `0x4c00`). Any short read or failed
  test zeroes both counts. No Local list and no overflow block. VERIFIED.
  UO names its file `uoservercache.dat` (`0x5956d8`); 1.5 and CoD2 read
  `servercache.dat`, as 1.1 does. VERIFIED (the pushes). A retail UO
  install's empty file is 3059472 bytes, version 1, counts 0. VERIFIED
  (the file).
- Entries are `0x94` bytes on 1.5 and CoD2, `0x98` on UO, read off 1.5's
  `LAN_GetServerInfo` (`0x4196d0`) and UO's (`0x41ac2c`..): the 20-byte
  `netadr_t` at 0 (type 2 loopback, 4 IP, `0x44bf30`), then bytes
  `nettype` `+0x14`, `clients` `+0x15`, `sv_maxclients` `+0x16`, the
  visible flag `+0x17` (`LAN_AddServer` `0x4193eb`, UO `0x41a8dc`),
  `sv_allowAnonymous` `+0x18`, `pswrd` `+0x19`, `pure` `+0x1a`, `ff`
  `+0x1b`, `kc` `+0x1c`, `con_disabled` `+0x1d`, `hw` `+0x1e`, `mod`
  `+0x1f`, `pb` `+0x20`, shorts `minping` `+0x22`, `maxping` `+0x24`,
  `ping` `+0x26`, `timeoutsallowed` `+0x28`; then on 1.5 `hostname`
  `+0x2a`, `mapname` `+0x4a` (32 each), `game` `+0x6a` (24), `gametype`
  `+0x82` (16); UO adds shorts `jps` `+0x2a`, `tnk` `+0x2c` and moves the
  four strings 4 on (`+0x2e`, `+0x4e`, `+0x6e`, `+0x86`). VERIFIED (asm).
  `LAN_AddServer` copies the address, `Q_strncpyz`s the name into
  `hostname` (31 bytes) and sets the visible byte; favourites cap at
  `0x80` (`0x4192bb`, the favourites arm `0x4192cc`). VERIFIED. So a 128th favourite saves a file the
  loader then drops whole. INFERRED (the `jae` against the `LAN_AddServer`
  cap). CoD2's entry is `0x94` with the address at 0, `hostname` `+0x2a`,
  `mapname` `+0x4a`, `game` `+0x6a`, `gametype` `+0x82` and the visible
  byte `+0x17` (its server-slot reset at `0x4b3bd4`..`0x4b3c03`, and
  `CL_SetServerInfo`'s stores from `0x4b332d`). VERIFIED. Its shorts at
  `+0x24`..`+0x28` hold other fields than 1.5's (the reset writes -1 to
  `+0x28`). INFERRED.
- vcod writes only over a file that passes that game's loader, and keeps at
  most 127 favourites so that the loader takes the file. A 1.1-shaped
  `servercache.dat` on 1.5 or CoD2, which older vcod builds wrote for every
  game, gives its favourites to a file of the game's own shape.

## 9. Password popup

- `password_popmenu`: an `ITEM_TYPE_EDITFIELD` on `password`, `maxchars
  12`, and an OK button that only closes it. VERIFIED
  (`ui_mp/password.menu`). CoDMP.exe registers `password` with flags 2
  (`CVAR_USERINFO`), default `""` (push at `0x4123ea`, between
  `cl_anonymous` and `cg_predictItems`). VERIFIED. vcod sends
  `\password\<value>` after `cg_predictItems`, the newest-first cvar walk's
  place (INFERRED from the registration order), and omits the key when
  empty.
- Live, 2026-10-09, retail 1.1d with `g_password secret`: vcod's
  `NetClient` with no password and with `wrong` was dropped with
  `GAME_INVALIDPASSWORD` (`game_mp_x86.dll` string `0x5b780`); with
  `secret` it got the gamestate and went active. VERIFIED by capture.

## 10. Server info popup

- `serverinfo_popmenu`'s `onOpen` and Refresh run `uiScript ServerStatus`
  (compared at `0x4000acc0`), which copies the selected server's address
  (trap `0x50`) and rebuilds the status. VERIFIED for the compare. The list
  is `FEEDER_SERVERSTATUS` (13), `notselectable`, `elementheight 16`, four
  columns at 2, 60, 110, 155 capped at 20, 10, 10, 25 characters. VERIFIED
  (`ui_mp/serverinfo.menu`).
- The engine sends `getstatus` with no argument (CoDMP.exe push of
  `0x566250` at `0x4133eb`) every `cl_serverStatusResendTime` (default
  `"750"`, `0x566938`). VERIFIED. The UI gives up after
  `ui_serverStatusTimeOut` (default `"7000"`, table entry `0x40036e0c`).
  VERIFIED for the default. INFERRED for its use.
- `UI_GetServerStatusInfo` (`0x4000bcc0`) builds rows of four strings: an
  `address` row with the address in the last column; one row per
  serverinfo pair (key first, value last); then, under 125 rows, a blank
  row, a header of `@EXE_SV_INFO_NUM`, `_SCORE`, `_PING`, `_NAME`, and one
  row per player (index `%d`, score and ping split at spaces, the rest of
  the line with its quotes). At most 128 rows. INFERRED off the loop.
- `UI_SortServerStatusInfo` (`0x4000bbb0`) walks the table at `0x40036ec8`
  (key, label, yes/no flag), VERIFIED: `sv_hostname`, `address`, `pswrd`
  (yes/no), `gamename`, `g_gametype`, `sv_pure` (yes/no), `mapname`,
  `shortversion`, `protocol`, `sv_maxping`, `sv_minping`, `sv_maxrate`,
  `sv_floodprotect`, `sv_allowanonymous`, `sv_maxclients`,
  `sv_privateclients`. For each row with an empty second column whose key
  matches case-insensitively, it swaps key and value into the next row from
  the top, puts the label in the key column, and for a yes/no key prints
  `@EXE_YES` or `@EXE_NO` by the value's `atol`. INFERRED off the loop.

## 11. Filter and favourite popups

- `filter_popmenu`: five `ITEM_TYPE_YESNO` items on `ui_browserShowEmpty`,
  `ui_browserShowFull`, `ui_browserShowPassword`, `ui_browserShowNoPassword`
  and `ui_browserShowTourney` (`visible 0`); OK closes it. VERIFIED
  (`ui_mp/filter.menu`). A yes/no item draws `EXE_YES` or `EXE_NO` (pushed
  at `0x4001491b`, `0x40014922`). VERIFIED for the pushes. The filters apply
  at the next display list build (section 6).
- `createfavorite_popmenu`: edit fields `ui_favoriteName` and
  `ui_favoriteAddress` (`maxchars 30`). OK runs `uiScript CreateFavorite`,
  closes the popup and opens `fav_message_popmenu`. VERIFIED
  (`ui_mp/createfavorite.menu`).

## 12. vcod's front end

- Menu files: vcod loads the files `ui_mp/menus.txt` names off the search
  path, in order, so a mod's list and menus replace the stock ones
  (`vcod_common::ui_menu::menu_list`). `ui_load` reloads off the list
  `ui_menuFiles` names (a missing one falls back with retail's warning) and
  reopens the focused menu. A front-end restart resets the cvar, as
  `_UI_Init` does. A start or restart adds `ui_mp/ingame.txt`'s menus after
  the first list's; `ui_load` drops them, as retail's reset does.
- Language: every menu file and script menu is tried under `cl_language`'s
  directory first. The cvar is registered `"0"`, archived and latched: a
  set prints retail's line, the config gets the pending value, startup or
  `vid_restart` applies it. Then the language check runs as retail's
  (section 1, `ui_menu::check_language`): `cl_languagesavailable` counts
  the `localized_<language>_*` paks, and a `cl_language` whose
  `localizedstrings/<language>/` holds no `.str` is forced to the first
  language with a pak whose strings do, else `0`. vcod makes no localized
  directory entry, so `0x42c250`'s never count. The strings then load from
  that language's directory (`localize::Localized::load`): a reference's
  `LANG_<LANGUAGE>` line, else its `LANG_ENGLISH` one, which the value
  `#same` stands for. A file that is not UTF-8 reads as one byte a
  character.
- Restarts: every `vid_restart` restarts the UI closed and rebuilds the
  script menu cache (section 1). With no game up the main menu comes back.
  The server lists carry over, as retail's survive in `servercache.dat`.
  `snd_restart` restarts the sound, then runs `vid_restart`, as retail's
  does. While the server Dedicated No started runs, both print retail's
  refusal. `mp_QuickMessage` opens `quickmessage` (`cod11-quick-chat.md`,
  "The quick message menu").
- Menus drawn from the stock files with their layout: the main menu, the
  browser and its popups (sections 6-11), the options set (section 14), the
  quit and error popups, the main menu over a game (section 13), the Mods
  menu (section 17) and Start New Server with its game type pages (section
  18), the credits page and the driver info page (section 14, "Driver
  Info"). Stock menus it cannot run (single player, the language and
  record restarts, `multi_menu`,
  `Connect`, `auconfirm`; `frontend::UNSUPPORTED`) are refused with a
  console line. Any other menu the list loaded opens, a mod's included. A
  button whose script would close its own menu and open a refused or
  unknown one is refused whole, so the main menu stays up.
- Ping pacing is retail's (section 7, "Pings"): 16 `getinfo`s in flight,
  a reply's ping the round trip plus one, an unanswered one past
  `cl_maxPing` (registered `"800"`, archived, floor 100) left with no ping
  and off the list, the refresh over once a frame finds nothing to send or
  wait on. Local waits while nobody answered. The master's 5 s is vcod's
  own: retail waits as long as the refresh runs.
- The Internet source asks `master.cod.pm` (its operator allowed it), not
  Activision's host: `getservers <protocol> full empty` with the install's
  protocol alone (1 on 1.1, 6 on 1.5, both port 20510; 22 on UO, port
  20610), never 0 (every game). One request a refresh, at most one a second
  per master host, process-wide (`net::master::master_send_allowed`). A
  list in several packets is read whole, not asked again. A server whose
  `infoResponse` names another protocol is dropped. Live, 2026-10-22:
  `getservers 1` listed 49 servers in one packet, `6` 50, UO's `22` 131 in
  two (the first ending `\EOT`, the last `\EOF`). VERIFIED capture. The
  1.5 query's format is `cod15-protocol-diff.md` 1.
- Text sits where RTCW's `Item_SetTextExtents` puts it: baseline at
  `rect.y + textaligny`, x at `textalignx` less the width (right aligned)
  or half of it (centred). An owner draw with no label draws at
  `textalignx` whatever its alignment. INFERRED from RTCW; screenshots
  match the stock layout by eye.
- The game type filter, refresh date and preview owner draws follow section
  6. A refresh sets `ui_lastServerRefresh_<n>` with `set`, as a console
  cvar nothing archives, and the date line reads it back, so a console
  `set` of it shows too. A right click acts as a left click and
  steps the game type and source owner draws back (section 19). A missing
  `menu/art/unknownmap` draws nothing.
- The Internet list stops at retail's size: 2048 entries plus the `0x800`
  overflow addresses on 1.1, 20000 on 1.5, UO and CoD2 (section 8).
- Not done: `focusColor`'s pulse (section
  20). The server, map
  and Mods lists draw retail's scroll bar (section 19).

## 13. Esc in a game

### 13.1 The client's key handler

`CL_KeyEvent` (`0x40dc30`) handles an Esc (`0x1b`) press at `0x40ddca`,
ahead of the binds. VERIFIED (disassembly `0x40ddca`..`0x40deb2`):

| address | holds |
|---|---|
| `0x155f2c4` | key-catcher word: bit 1 console, 2 UI, 4 message field, 8 cgame |
| `0x155f2c0` | connection state |
| `0x1617348`, `0x161747c` | cgame VM, UI VM |
| `0x460480` | the VM call, VM in `eax` |

The branches, in order, each INFERRED off its test and jump:

1. Message field (bit 4): `0x40d380` with the key drops the chat line.
2. cgame catcher (bit 8): clears the bit, calls the cgame with 8, 0 (Q3's
   `CG_EVENT_HANDLING`, `CGAME_EVENT_NONE`).
3. UI catcher (bit 2): the UI gets 3, `0x1b`, down (`UI_KEY_EVENT`), so
   the open menu's `onEsc` runs.
4. State 6 (`CA_ACTIVE`, set at `0x404d00`): `UI_SET_ACTIVE_MENU` (7) with
   1 when a demo plays (`0x15ef004`), else 2 when `cl_serverloadwaiting`
   (`0x566684`, registered at `0x412566`, held at `0x1617304`) is 0, else 1.
5. States 7 and 8 (cinematics): `0x40f5f0`, `0x44fa40(0)`, then 7, 1.
6. Any other state: 7, 1 when the UI VM is loaded. No disconnect on this
   path, unlike Q3's.

The console bit is not tested, so with the console down in a game Esc
still reaches step 3 or 4. The UI's `Key_SetCatcher` trap (UI syscall
`0x31`, jump table `0x418c68` entry `0x418730`) calls `0x4180a0`, which ORs
the console bit back in. VERIFIED. So the menu opens under the console,
which stays down and keeps the keys (bit 1 is tested before bit 2 for other
keys at `0x40dfd2`). INFERRED.

VERIFIED, `CL_Frame` (0x4112b7..0x4112e9): in state 0 (disconnected) with
the UI catcher bit clear and `sv_running` 0, the client calls 0x44fa40 with
0 (its sounds stop) and `UI_SetActiveMenu` 1 every frame. So with no game
up a menu is always open: Esc with the console down reaches the UI (step
3), whose `main` runs its `onEsc` (closes `mods_menu` and
`options_multi`; `ingameclose main` does nothing out of a game), and the
console stays down over it. A menu closed some other way comes back the
next frame. vcod: `App::cod1_front_end` routes Esc and reopens `main`
(`Ui::set_active_main`) on a CoD1 install with no game up; a CoD2 or CoD4
front end keeps its own.

`cl_ingame` is set to `1` at `0x411220` in state 6, else `0` (VERIFIED, two
`Cvar_Set` calls). The UI's `ingameclose` and `ingameopen` (`0x40010930`,
`0x40010900`) act only when the display context's `+0xa8` call returns
non-zero (VERIFIED). That call is syscall `0x65` (`0x40019830`), which
returns `cls.state == 6` (`0x418c1b` in `CoDMP.exe`). VERIFIED.

### 13.2 `UI_SetActiveMenu` (`ui_mp_x86.dll` `0x4000d810`)

`vmMain` (`0x400076a0`) sends command 7 here (jump table `0x400077a8`,
entry 7 is `0x4000770f`), which switches through the table at `0x4000dbcc`
(VERIFIED). Each case, INFERRED off its calls and pushes:

| id | case | does |
|---|---|---|
| 0 | `0x4000d861` | clears the UI catcher bit, sets `cl_paused` `0`, closes every menu |
| 1 | `0x4000d8a9` | sets the UI catcher, opens `main`, then `error_popmenu` when `com_errorMessage` is not empty |
| 2 | `0x4000d9c3` | sets the UI catcher, closes every menu (`0x40010660`), opens the menu the cvar `g_scriptMainMenu` (`0x4002e2dc`) names |
| 3, 4 | `0x4000d95d`, `0x4000d990` | `needcd`, `badcd` |
| 5 | `0x4000d92a` | `team` |
| 8 | `0x4000da11` | `quickmessage` |
| 9 | `0x4000da62` | `autoupdate` |
| 10, 11 | `0x4000da8b` | the server's script menu (`ui_newScriptMenu`) |

So Esc in a live game opens the gametype's script menu, not `main`. The
stock scripts keep it in `g_scriptMainMenu` through `setClientCvar`
(`tdm.gsc` sets the team menu on connect, a weapon menu once a team is
picked). Case 2 does not write `cl_paused` (`0x4002e9b4`); case 0 sets it
to `0` (VERIFIED, push at `0x4000d878`).

VERIFIED, every `cl_paused` writer (registered `0`, flag 0x40, next to
`sv_paused` and `sv_running` in 0x4375c0):

| Module | Address | Writes | In |
|---|---|---|---|
| `CoDMP.exe` | 0x40fbe0 | `0` | `vid_restart`, before the renderer restarts |
| `CoDMP.exe` | 0x40ffb0 | `1` | the load after the downloads, state 4, before `CL_InitCGame` |
| `CoDMP.exe` | 0x411920 | `0` | the renderer's start, after the refexport copy |
| `CoDMP.exe` | 0x416050 | `0` | the gamestate parse, after the downloads start |
| UI | 0x4000d878 | `0` | `UI_SetActiveMenu` 0 |
| UI | 0x4000d772 | `0` | `_UI_KeyEvent` with no focused menu |
| UI | 0x4000b2a4 | `0` | `uiScript orders`, after its commands, with the UI catcher cleared |
| UI | 0x4000ae43 | `1` | `uiScript Controls` (with the UI catcher, closing every menu, opening `setup_menu2`) |
| UI | 0x4000d1ad | `1` | `UI_Pause(1)`, `0` at 0x4000d1db for `UI_Pause(0)` |

`UI_Pause` (0x4000d1a0) sits in the display context at 0x401c3da4 and no
code calls through that slot (no `+0xc4` call in the module). VERIFIED
(asm). No stock menu runs `uiScript Controls`. INFERRED: the snapshot that
puts the UI to `UIMENU_NONE` (`UI_SetActiveMenu` 0, `CoDMP.exe` 0x407b95)
clears the load's `1`.

VERIFIED, the readers: `CL_SendCmd` (0x40bf30) and the cgame time
(0x404d60) skip while `sv_running`, `sv_paused` and `cl_paused` are all
set; `CL_CheckTimeout` (0x411130) does not time out while `cl_paused` and
`sv_paused` are; `CL_CheckUserinfo` (0x4111c0) holds a changed userinfo
while `cl_paused` is not 0; the sound system pauses its channels while it
is not 0 (0x44da00, 0x44f920); `SV_CheckPaused` (0x45af70). INFERRED: on a
remote server only the userinfo hold and the sound pause act, and only
while the load's `1` stands. vcod has no listen server and keeps no
`cl_paused`. The server's game runs on either way. An empty
or unknown `g_scriptMainMenu` opens nothing: `0x400134b0` looks the name up
(`0x40010560`) and returns when missing. VERIFIED.

### 13.3 The script menu's cursor

- Cases 10 and 11 run only when no menu has the focus or the focused one
  came from case 10 or 11 (`0x401bf42c` is 10 after either). Case 11 writes
  639, 479 into the display context's cursor (`+0xf4`, `+0xf8`;
  `0x4000dae7`, `0x4000daf1`), case 10 writes 320, 240 (`0x4000dafd`,
  `0x4000db07`). Both then set the UI catcher, close every menu and open
  `ui_newScriptMenu`. Case 8 writes 639, 479 too. VERIFIED (asm).
- cgame's `t` handler (`cgame_mp_x86.dll` `0x3002dae0`) sets
  `ui_newScriptMenu` and `ui_newScriptMenuIndex` and asks for
  `UIMENU_SCRIPT_POPUP_NO_MOUSE` when the command has a non-empty third
  argument, else `UIMENU_SCRIPT_POPUP`. VERIFIED (decompile). The game's
  `openMenuNoMouse` (`game.mp.i386.so` `0x454b4`, builtin row 28) sends `t
  %i 1`; `openMenu` (`0x453f4`) sends `t %i`. VERIFIED (the builtin table,
  the format strings, decompile of 0x454b4: `openMenu`'s body with the
  other format). That case 10 is `openMenu` and case 11 `openMenuNoMouse`
  is INFERRED (the names' order). No stock script calls `openMenuNoMouse`.
  VERIFIED (the pak scripts). vcod-server has both builtins
  (`builtins::client::open_menu_no_mouse`).
- `UI_Refresh` (`vmMain` case 5, `0x40007b20`) paints the menus, then the
  cursor shader (`0x401e1f9c`) 32 by 32 at the cursor less 16 when the
  menu count (`0x400189a0` answers `0x401bf400`) is not 0, after
  `0x40007090(0)` and through `0x40006e30`, which sets no colour. VERIFIED
  (decompile). `0x40007090(0)` is Q3's `UI_SetColor(NULL)`, so the cursor
  draws white. INFERRED (Q3's `_UI_Refresh` order). The shader is the
  `assetGlobalDef` keyword `cursor` (string `0x4002f280`): `0x40008060`
  registers its name through `0x400191c0` (UI syscall `0x19`) into
  `0x401e1f9c`. VERIFIED (asm). Stock `main.menu` names
  `ui/assets/3_cursor3`, a 32 by 32 `.tga` with alpha in `pak0.pk3`.
  VERIFIED (the file).
- `SCR_DrawScreenField` (CoDMP.exe `0x416dd0`) calls UI `vmMain` 5 at its
  end whenever the UI catcher is set, whatever the state and the console.
  `CL_MouseEvent` (`0x40b0a0`) tests only the UI catcher and the bypass,
  not the console bit, so the mouse moves the cursor under the console
  too. The mouse event (`vmMain` case 4, `0x4000d790`) moves the cursor by
  the delta, clamped to 0..640 and 0..480, and runs `Display_MouseMove`
  there. VERIFIED (decompile, asm).
- INFERRED (the combination): the cursor shows over every menu (front end,
  script menu, quick message menus). A script menu shows it at the centre;
  the no-mouse form and case 8 park it in the bottom-right corner, three
  quarters off screen. `CL_MouseEvent` sends the mouse to the cursor while
  the UI catcher is set, unless `cl_bypassMouseInput` is 1
  (`cod11-quick-chat.md`). So a team or weapon menu holds the mouse, and
  the quick message menus, whose `onOpen` sets the bypass, leave it on the
  view with the cursor parked.
- The deltas, CoDMP.exe. VERIFIED (decompile): `IN_Frame` (`0x461a80`)
  keeps the mouse active (`0x461730`) and reads it each frame (`0x461850`),
  unless the console bit is set while `r_fullscreen` is 0, or the window is
  inactive (`0x16bdd98`). Then it deactivates it (`0x4616b0`:
  `ClipCursor(NULL)` when windowed, `ReleaseCapture`, `ShowCursor(1)`).
  Activating (`0x4615e0`) centres the pointer, `SetCapture`s, clips it to
  the window when windowed and hides it. `0x461850` reads `GetCursorPos`,
  recentres the pointer and queues event 3 with the offset from the centre.
  `CL_MouseEvent` hands that offset to UI `vmMain` 4 unchanged. INFERRED
  from those three: the menu cursor moves one 640x480 unit per pixel the OS
  pointer would have moved, whatever `sensitivity`, `m_yaw` or `m_pitch`
  say (they scale only the view, `0x40b130`). With the console down in a
  window it does not move at all.
- The focus, CoDMP.exe. VERIFIED (the instructions, `0x466b20`..`0x466b6b`):
  the window's activation handler calls `Key_ClearStates` (`0x40e260`)
  and stores 1 in `0x16bdd98` only when it is activated and not minimized
  (`0x16c35f4`). Otherwise it stores 0, clears the mouse's active flag
  (`0x8e2520`) and deactivates it (`0x4616b0`) at once rather than on the
  next `IN_Frame`. INFERRED (Q3's `VID_AppActivate` and `WM_ACTIVATE` shape): the
  next `IN_Frame` after the focus comes back captures the mouse again.
  vcod (`App::sync_capture`): a window without the focus lets the pointer
  go, keeps the view's grab and captures again on the focus's return.

### 13.4 The menus it reaches

- `ui_mp/ingame.txt` (`pak0.pk3`) lists `ui_mp/ingame.menu` and five more
  `ingame_*` files, none in any 1.1 pak, then `ui_mp/wm_quickmessage.menu`,
  which `pak0.pk3` ships: menuDef `quickmessage`, `UI_SetActiveMenu` case 8,
  whose `execKey` 1-3 close it and open the `quickcommands`,
  `quickstatements` and `quickresponses` script menus. VERIFIED (pak
  listings, the files). The cgame command `mp_QuickMessage` reaches case 8
  (`cod11-quick-chat.md`, "The quick message menu").
- Every stock team and weapon script menu has a `button_mainmenu` tab,
  `@MPMENU_MAIN_MENU`: `play "mouse_click"; close <self>; open main`. Their
  `onEsc` is `scriptMenuResponse "close"; close <self>`. `callvote.menu`
  has an `open main` too; `viewmap` and the quick-chat menus do not.
  VERIFIED (the files in `pak0.pk3`).
- `main` with `cl_ingame` 1 shows Back to Game (`ingameclose main` and
  closes) and Disconnect (`exec "disconnect"`) in place of Join a Game and
  Start New Server. Its `onEsc` is `ingameclose main`, so Esc closes it in a
  game and does nothing with no game up. VERIFIED (the file, section 2).
- The `menu` loadspec rows (`mouse_click`, `mouse_over`, `music_mainmenu`)
  are left out of a map's alias set (`cod11-sound-system.md` section 1d).
  The UI plays from alias set 0 (section 20, "Keywords"), which `CL_InitUI`
  (`0x418f10`) loads as `menu` before the UI module (`0x433e90` with set 0,
  then `0x4602e0` with dispatcher `0x418300`). The only code freeing set 0
  (base `0x893dd8`, count `0x893de4`, buckets `0x8931d8`) is the function
  just before it, ending at `0x418f00`. VERIFIED (asm). So the menus'
  `play` finds `mouse_over` and `mouse_click` over a game too. INFERRED
  (that function is the UI shutdown). `main`'s `onOpen` plays the looping
  `music_mainmenu` there too, but the cgame's end-of-frame call (syscall
  `0xd2`, `0x44e600`, `cod11-sound-system.md`) ends every looping voice not
  replayed that frame, so over a game the music ends the frame it starts.
  INFERRED (not heard).

### 13.5 Where the script menus come from

- At start the cgame loads every script menu the server precached:
  `0x3002c060` walks configstrings `0x49c..0x4bb` (1180..1211) and passes
  each non-empty name to syscall `0x79`. On 0 it fails with `Could not load
  script menu file '%s'` through `0x30020750` (the function `CG_ConfigString:
  bad index` errors through). VERIFIED (decompile). Syscall `0x79` reaches
  UI `vmMain` 15 (`0x40008330`), which reads
  `ui_mp/scriptmenus/<name>.menu`, under `cl_language`'s directory first,
  into the UI's menu list. INFERRED (the jump table, the path built). So a
  script menu is a UI menu like `main` (same parser, painter, focus, mouse
  and key code), and a missing file ends the game.
- `vmMain` 15 hands the file to `UI_ParseMenu` (`0x40008240`), the parser
  `UI_LoadMenus` uses. Each top-level token is compared with
  `assetGlobalDef` (`0x4002f20c`; block to `Asset_Parse` `0x40007cc0`, call
  at `0x400082bb`), then `menudef` (`0x4002f204`; block to `Menu_New`,
  `0x400082dc`). VERIFIED (asm). So a script menu's `assetGlobalDef`,
  `cursor` included, overrides the list menus' global assets. vcod merges a
  script menu's `cursor` and `itemFocusSound` into the UI's assets
  (`Ui::load_script_menus`).
- `0x30020750` formats its message and calls cgame syscall 1 (`CG_ERROR`).
  VERIFIED (decompile). CoDMP.exe's cgame dispatcher (`0x401df0`, jump
  table `0x4041f0`) sends case 1 to `Com_Error(1, "%s", message)`
  (`0x401e3f`; format `0x568b30`). VERIFIED (asm). Code 1 is `ERR_DROP`,
  section 15's second path: `com_errorMessage` gets the text as written (it
  is no localization key) and the game drops to `main` with
  `error_popmenu`. INFERRED (section 15, case 1). The text is `Could not
  load script menu file '<name>'` with a trailing newline (`cgame_mp_x86.dll`
  file offset `0x62c64`). VERIFIED.
- `scriptMenuResponse` sends `mr` with the menu's index looked up by name
  (`cod11-quick-chat.md`). Every stock team, weapon, `viewmap` and
  `callvote` menu sends `open` from `onOpen` and `close` from `onClose`, so
  a pick sends its response then `close`. The stock gametypes skip both
  (`tdm.gsc:257`, `if(response == "open" || response == "close")
  continue;`). VERIFIED (the files).

### 13.6 When a `t` opens its menu

- `UI_SetActiveMenu` records the id it ran in `0x401bf42c` for every case
  but 10 and 11, which write 10 (`0x4000dadb`). `vmMain` 8 (`0x4000d800`)
  returns it. Cases 10 and 11 go on only when `Menu_GetFocused` finds no
  menu or the recorded id is 10 or 11 (`0x4000da8b`..`0x4000da9e`), else
  return 0. With a focused menu whose name (`+0x20`) matches
  `ui_newScriptMenu` (`0x40005e00`) they return 1 and change nothing
  (`0x4000dacd`). VERIFIED (asm). So a menu Esc (case 2), the main menu
  (case 1) or `mp_QuickMessage` (case 8) put up refuses a `t`; one a script
  popup's own `open main` brought up does not. INFERRED (the combination).
- cgame's `t` handler (`0x3002dae0`) asks the UI through syscall `0x7a`. On
  0 it stores the menu in `ui_waitingScriptMenu`,
  `ui_waitingScriptMenuIndex` and `ui_waitingScriptMenuNoMouse`, first
  sending `cmd mr %s noop` with `ui_waitingScriptMenuIndex` for a menu
  already waiting. `0x3002dd10` offers the waiting menu again and clears it
  once the UI takes it; the server command pass `0x3002e580` calls it
  first. VERIFIED (decompile). When the waiting menu's name matches the new
  one under `Q_stricmpn` (`0x3003e8f0`, length 99999) the handler returns
  at once (`0x3002dc3d`..`0x3002dc4f`): no `noop`, and the first `t`'s
  index and no-mouse flag stay. VERIFIED (asm). The `noop` line carries the
  index where the server id goes: `mr <index> noop`. INFERRED (the format's
  one argument).
- A `t` with an index outside 0..31, or an empty configstring, prints
  `Server tried to open a bad script menu index: %i` or `... a non-loaded
  script menu index: %i` through `0x30020890` and sends `cmd mr %i bad`.
  VERIFIED (decompile). Like `noop`, the line has three words where the
  server reads four. INFERRED (the format).
- `u` (`0x3002de60`) calls syscall `0x7b` with `UIMENU_SCRIPT_POPUP`, again
  with `UIMENU_SCRIPT_POPUP_NO_MOUSE`, then empties the six script menu
  cvars. VERIFIED (decompile). CoDMP.exe's `0x7b` case
  (`0x4035d5`..`0x40367a`) sends the UI a down Esc (`vmMain` 3, `0x1b`, 1)
  when `vmMain` 8 answers 10, either way. VERIFIED (asm). So `u` closes a
  script popup as Esc would, and nothing else.

### 13.7 Esc and the fullscreen menus

`_UI_KeyEvent` (`0x4000d6f0`) takes an Esc ahead of `Menu_HandleKey`
(`0x4000d72d`): when `0x40016ab0` finds no menu on the stack with its
visible bit (`+0x48` & 4) and a non-zero `+0xbc`, it runs `Menus_CloseAll`
and returns. VERIFIED (asm). `+0xbc` is `fullscreen`
(`MenuParse_fullscreen` `0x40018270`, keyword table entry `0x40036940`).
VERIFIED (asm, the table). No script menu sets `fullscreen 1`, so Esc on
one never runs its `onEsc`; every menu closes through its `onClose`.
`main` is `fullScreen MENU_TRUE`, so over it Esc reaches the focused menu's
`onEsc`. VERIFIED (the files). Which of `ebx`/`edi` is the key and which the
down flag is INFERRED (the `0x1b` compare).

### 13.8 `cl_bypassMouseInput` and the keys

`CL_KeyEvent` (`0x40dc30`) passes a press to the binds instead of the UI
while `cl_bypassMouseInput` is not 0 (`0x40dfd2` on): `MOUSE1`..`MOUSE3`
(200..202) only when it is 1; any other key when UI `vmMain` 14
(`0x4000a170`, called from `0x418fb0`) answers 0. That answers 1 while
`0x401bf3f4` is set, else whether the focused menu has an `execKey` slot
(`+0xe8 + key * 4`) for the key. With no focused menu it answers 0 and sets
`cl_bypassMouseInput` back to 0. VERIFIED (decompile). Esc is taken earlier
(`0x40ddca`) and always reaches the UI. INFERRED (control flow). So under
the quick message menus only their digit keys go to the menu; every other
key, mouse buttons included, reaches the binds. INFERRED (the combination).

### 13.9 vcod

- Script menus load into the front end's `Ui` once the map is up
  (`Ui::load_script_menus` after the lists' menus; the cgame's start),
  again after a `vid_restart` or a mod switch in a live game, and `ui_load`
  drops them with the rest. A missing file drops the game with `Could not
  load script menu file '<name>'` (no newline): the connection ends and
  the main menu opens with the error popup. The first missing name is the
  one reported, as retail's longjmp stops there.
- `t` opens its menu through `Ui::open_script_popup` (cases 10 and 11):
  refused while a menu Esc, the main menu or the quick message menu opened
  has the focus; a no-op for the focused menu's own name; else the cursor
  moves, every menu closes and the menu opens. A refused `t` waits in
  `play::join::Join`, offered again each frame; a `u` drops it. A refused
  `t` of another name replaces the waiting one and sends `mr <index> noop`
  for it; one of the same name changes nothing (`Join::wait`). A `t` naming
  no menu sends `mr <index> bad`. vcod-server hands either to the script
  as menu `""` and response `"bad"`, as any argument count but four does
  in `Cmd_MenuResponse_f` (`parse_menu_response`, gsc language doc 6). `u`
  is an Esc to the UI when the last open came from a `t`
  (`Ui::close_script_popup`).
- A map restart closes the menus as `CG_MapRestart` does
  (`Ui::map_restart`; `cod11-events-and-fx.md` 9.8): the popup twice with
  its responses held back, then three Escs, skipped on 1.1 while the
  active type is `UIMENU_MAIN` and on 1.5 and UO while a fullscreen menu
  is up.
- `scriptMenuResponse` is `UiEffect::ScriptMenuResponse`. The app sends
  `mr <sv_serverid> <index> <response>` with the index looked up by name
  (`play::join::script_menu_response`), so `open` and `close` go out as on
  retail. Cvar tests read the server's `v` cvars and the 140/204 mirror
  (`Ui::set_server_cvars`) before the console's, until the main menu or a
  drop clears them.
- `WINDOW_STYLE_CVAR_SHADER` items paint their window with the shader their
  cvar names and nothing else (`viewmap`'s layout image), as `Item_Paint`
  (`0x40016470`) does. For style 6 it reads the cvar (display context
  `+0x68`), registers it as the window background (`+0xb4`,
  `0x4001674e`..`0x40016785`), paints the window (`0x4000f8f0`, style 6
  down style 3's shader path), and skips the per-type switch (the second
  `cmp [esi+0x34], 6` at `0x40016809`), so no text prints. VERIFIED (asm,
  decompile).
- A cvar shader naming no image draws nothing, in retail and vcod.
  `RE_RegisterShaderNoMip` (CoDMP.exe `0x4fcae0`, refexport slot `0x14`)
  finds the shader as 2D (`0x4fc5c0` with -4) and returns 0 when it came
  back as the default shader (flag 1 at `+0x4c`, set after `Couldn't find
  image for shader %s`). VERIFIED (decompile). `Window_Paint`
  (`0x4000f8f0`) takes style 6 to the stretch pic only when the background
  is not 0 (`cmp $0x6` at `0x4000fb18`, `test` of `+0xb4` at `0x4000fb23`,
  `je` past the draw). VERIFIED (asm). Style 3 jumps to the same draw with
  no test (`0x4000fa79`), and `RE_StretchPic` (`0x4ddd80`) takes handle 0
  as `tr.shaders[0]`, so a style 3 window with a missing image draws the
  default shader. INFERRED (handle 0 as default, as in Q3). The default
  shader (`<default>`, built at `0x4fd780`) has one stage on the `*default`
  image (`0x16c4d58`, `R_CreateDefaultImage` `0x4f0380`) and no blend bits.
  VERIFIED (decompile). INFERRED: it draws the image opaque whatever the
  stretch pic's colour.
- vcod draws a style 3 window with no background, or whose image resolves
  to nothing, as that: the `*default` image, alpha forced to 255,
  uncoloured (`hud::DEFAULT_SHADER`, `hud::default_if_missing`,
  `HudTex::Default`). Every other HUD quad with a missing image is dropped.
  No stock 1.1 menu hits the case: every style 3 window names an image the
  paks hold (`multi.menu`'s `menu_select` window, whose shader does not
  exist, is commented out). VERIFIED (pak scan, 2026-10-15).
- Esc in a live game with no menu up opens `g_scriptMainMenu`
  (`Ui::open_script_main`, case 2), whose Main Menu tab brings up `main`
  with `cl_ingame` 1. When the server named no script menu vcod opens the
  in-game `main` directly; retail opens nothing. M does what Esc does there
  (vcod's own).
- Esc while connecting or loading opens `main` with `cl_ingame` 0, as case
  1 does.
- Esc with the console down in a game opens the same menus under it and
  leaves the console down. With no game up vcod closes the console on Esc;
  retail reopens `main` under it.
- The mouse is released while a menu is up and captured again when Esc or
  Back to Game closes the last one. Usercmds keep going out with no keys
  held, and no bind fires while the menu has the keys.
- Any menu over a game takes the mouse unless `cl_bypassMouseInput` is 1:
  the view does not turn and held keys let go. A `t` puts the cursor at the
  centre, or the bottom-right corner for `t <index> 1`. Esc and a menu's
  own `open` leave the cursor alone. With the bypass on (the quick message
  menus' `onOpen`) the mouse stays on the view, its buttons and wheel reach
  the binds, and only the focused menu's `execKey`s and Esc go to the menu
  (`Ui::wants_key`). vcod resets the bypass to 0 whenever no menu is up.
  Closing the last menu recaptures the mouse unless the console is down.
- With a menu up the UI draws the `assetGlobalDef` `cursor` shader 32 units
  square, centred on the UI cursor, last, white (`Ui::build`). While a menu
  takes the mouse the OS pointer stays captured and hidden and its raw
  motion moves the UI cursor unscaled, clamped to 0..=640 and 0..=480
  (`App::sync_capture`, `Ui::mouse_delta`). The OS pointer never moves it,
  so nothing warps and a `t` works on Wayland. With the console down in a
  window the pointer is released and shown and the UI cursor stays put;
  fullscreen keeps it captured. Only where the platform refuses capture
  does the OS pointer's position drive the cursor (`Ui::mouse_move`).
  winit's raw motion is device counts where retail read accelerated pointer
  pixels, so the speed can differ by the OS acceleration curve.

## 14. The options screens

### 14.1 Files and layout

- `menus.txt` loads `ui_mp/options.menu` (not `ui/options.menu`, which
  differs only in 130-wide button rects), eleven `ui/options_*.menu`,
  `ui_mp/options_multi.menu`, `ui_mp/vid_restart.menu` and
  `ui/snd_restart.menu`. Two of the eleven, `ui/options_view.menu` and
  `ui/options_defaults.menu`, are in no pak. VERIFIED (pak listings). vcod
  loads every file that exists except `options_credits` and
  `options_driverinfo`.
- `options_menu` is full screen with the main backdrop. Its right-hand
  buttons (Controls: Look, Move, Shoot, Interact, Set Default Controls;
  System: Graphics, Sound, Performance, Optimal System Settings; Back) each
  close every page and open one. `Interact` and `Save & Interact` share a
  rect and split on `ui_multiplayer` 1 / 0. `Driver Info` shows only with
  `developer` 1. The main menu's Options runs `open options_menu; open
  options_look`; Multiplayer Options opens `options_multi` over the main
  menu without closing it. VERIFIED (the files).
- Every page is a 360 x 325 window at `OPTIONS_WINDOW_POS` 5 75 (from
  `ui/menudef.h`; `ui_mp/menudef.h` has the same position with
  `OPTIONS_CONTROL_SIZE` 350 12 instead of 350 13). Controls are right
  aligned at `textalignx` 165. VERIFIED.
- Both menus are open and both take clicks. INFERRED from RTCW's
  `Menus_HandleOOBClick`: a click outside the focused menu goes to the open
  menu whose item it lands on. vcod routes clicks and moves as section 20,
  "Which menu takes the mouse", reads them.

### 14.2 Item types

`ui/menudef.h` numbers them: editfield 4, ownerdraw 8, slider 10, yes/no
11, multi 12, bind 13. VERIFIED. The stock options files use 49 binds, 24
multis, 16 yes/nos, 6 sliders and one edit field. VERIFIED (counted).

- Bind: a bind item can change the commands in the 50-record `g_bindings`
  table at `0x40036130` (24 bytes each: command, two default keys, the two
  current keys, a spare), `+scores` through `screenshotJPEG`; vcod's
  `options::BIND_COMMANDS` copies it. VERIFIED. `BindingFromName`
  (`0x40014cf0`) answers `KEY_UNBOUND` for a command not in the table or
  with no key, else the first key's translated name, and for a second key
  `" %s "` (`0x4002d6d8`) around the translated `KEY_OR` and the second
  name: "W or Up Arrow". VERIFIED. Key names come from `key.str`
  (`KEY_SPACE` "Space", `KEY_MOUSE1` "Left Mouse"). VERIFIED (the file).
  With more than two keys bound, the two shown follow the key-number order
  of the scan that fills the table. INFERRED from Q3's
  `Controls_GetKeyAssignment`.
- `Item_Bind_HandleKey` (`0x40015410`), VERIFIED off the compares and
  stores. Enter (`0x0d`) or `K_MOUSE1` (`0xc8`) over the item starts the
  wait. While waiting: a character event is ignored, Escape (`0x1b`) ends
  the wait, `` ` `` (`0x60`) is ignored, Backspace (`0x7f`) unbinds both
  keys. Any other key is first removed from every entry (a second slot
  cleared, a first slot taking the second's key). It then becomes the
  command's first key if it has none, else its second if the first differs
  and the second is free, else both old keys are unbound (`setBinding` with
  `""`, `0x4002dfb9`) and it becomes the only key. `0x40014c30`
  (`Controls_SetConfig`) writes the table back and the wait ends.
- `UI_KEYBINDSTATUS` (250) prints `EXE_KEYWAIT` ("Waiting for new key.
  Press ESCAPE to cancel or BACKSPACE to clear") while waiting, else
  `EXE_KEYCHANGE` ("Press ENTER or CLICK to change")
  (`0x40008e21`..`0x40008e43`). VERIFIED. The pages show it only while a
  bind is hovered (`show keyBindStatus` / `hide`). VERIFIED (the files).
- Slider: `cvarFloat "name" default min max`. `Item_Slider_Paint`
  (`0x400150a0`) draws `ui/assets/slider2.tga` 96 x 16 at the item's top, 8
  past the label's end (the rect's left with no label), and
  `ui/assets/sliderbutt_1.tga` 10 x 20, 2 above it, centred on
  `x + 6 + 84 * (clamp(value) - min) / (max - min)` (`0x40011740`; 6.0 at
  `0x4002fec4`, 84.0 at `0x4002fec8`). VERIFIED. `Item_Slider_HandleKey`
  (`0x40012f40`) on a click sets `(cursor - x) / 96 * (max - min) + min`,
  formatted `%f` (`0x4002db50`), unclamped. The drag function
  (`0x40012d30`) clamps the cursor to the bar first. VERIFIED. The click's
  hit rect is INFERRED from Q3 (half a thumb left of the bar to its right
  end).
- Yes/no: the value shows as `EXE_YES` / `EXE_NO` (`0x4002db30`,
  `0x4002db28`). VERIFIED. A click sets `!value`. INFERRED from Q3.
- Multi: `cvarFloatList` or `cvarStrList` (comma-separated pairs in the
  stock files). It shows the matching entry's label, nothing when none
  matches. A click moves to the next entry, the second when none matched.
  INFERRED from Q3's `Item_Multi_Setting` and `Item_Multi_FindCvarByValue`
  (0 for no match).
- Edit field: `maxChars` 32, `maxPaintChars` 18 on the name. The cvar is
  written on every key. An edit starts at position 0 in overstrike mode,
  as Q3's does (20.5.1). VERIFIED (asm).

### 14.3 Scripts and cvars

- `uiScript` names the options files call (strings in `ui_mp_x86.dll`):
  `loadControls` (`0x4002eb70`), `update` (`0x4002e844`), `getLanguage`
  (`0x4002e7f4`), `verifyLanguage` (`0x4002e7e4`). VERIFIED. `update
  ui_mousePitch` (`0x4000a377`) sets `m_pitch` to 0.022 (`0x3cb43958`) when
  the toggle is 0, else -0.022. At load the UI sets `ui_mousePitch` to "1"
  when `m_pitch` is below 0.0, else "0" (`0x4000d66c`..`0x4000d697`).
  VERIFIED. vcod derives `ui_mousePitch` from `m_pitch` the same way on
  every read.
- `execOnCvarIntValue` / `execOnCvarFloatValue` (section 3) take a cvar, a
  value and a command. `options_performance` uses them to map `r_lodscale`
  to `ui_lod` on open and back to `r_lodscale` / `r_lodbias` on close.
  VERIFIED (the file). Their semantics are INFERRED from the names and that
  use.
- `setfromcvar` is a CoDMP.exe command (registered at `0x43a670`, handler
  `0x43a070`). Under three arguments it prints `usage: setfromcvar
  <variable> <variablein>` (`0x56216c`), else sets the first cvar to the
  second's string, `""` when the second does not exist. VERIFIED. The
  pages copy live cvars into `ui_*` shadows on open (`ui_name` from
  `name`, `ui_r_mode` from `r_mode`) and back on close or on the restart
  popups' Yes. VERIFIED (the files).
- `vid_restart` and `snd_restart` are CoDMP.exe commands (`0x40fbe0`,
  `0x40fdf0`); `exec` prints `execing %s` / `couldn't exec %s`. VERIFIED
  (registration, strings). Reset Controls runs `exec default_mp.cfg`, which
  ships in `localized_english_pak0.pk3` and opens with `unbindall`.
  VERIFIED.
- Reset System Defaults (`options_graphics_defaults`) runs `exec
  "setRecommended"` on Yes and shows `MENU_YOUR_SETTINGS_ARE_NOW_SET`
  whatever the command does; UO's and CoD2's files do the same. VERIFIED
  (the files). `setRecommended` (handler `0x411450`) calls the autoconfigure
  `0x436db0` with a 1: it runs `exec configure_mp.cfg`
  (`0x4374fe`..`0x437508`), sets each cvar column of the
  `configure_mp.csv` row nearest the machine without going over it and
  marks it archived (`0x437529`), then queues `snd_restart`
  (`0x437566`). VERIFIED (the instructions). The columns are `r_picmip`,
  `r_picmip2`, `r_mode`, `r_texturebits`, `r_dynamiclight`,
  `r_dlightQuality`, `r_lodscale`, `r_lodbias`, `r_swapInterval`,
  `r_textureMode`, `cg_brass` and `mss_khz`, on UO also
  `cg_vehicletrails`, `fx_cullscale`, `fx_cullbias` and `com_hunkmegs`.
  VERIFIED (the files). CoD2's `Com_SetRecommended` (Mac `0x2f086`) does the
  same with a CPU and a GPU row, whose columns add `sc_enable` and
  `cg_marks`, and queues `snd_restart` only while a latched dvar is
  pending. VERIFIED (the decompile, the file).
- Defaults, VERIFIED at their registrations:

  | cvar | default | flags |
  |---|---|---|
  | `mss_volume` | "0.8" | 1 |
  | `mss_khz` | "44" | 0x21 |
  | `mss_3d_provider` | "Miles Fast 2D Positional Audio" | |
  | `r_mode`, `r_fullscreen` | "3", "1" | 0x21 |
  | `r_picmip`, `r_picmip2`, `r_texturebits` | "1", "2", "0" | |
  | `r_textureMode` | "GL_LINEAR_MIPMAP_NEAREST" | |
  | `r_gamma`, `r_ignorehwgamma` | "1.0", "0" | |
  | `r_lodscale`, `r_lodbias` | "1", "0" | |
  | `r_dynamiclight`, `r_dlightQuality` | "1", "1" | |
  | `r_swapInterval`, `r_nv_fog_dist` | "0", "1" | |
  | `cl_freelook`, `m_filter` | "1", "0" | |
  | `cl_languagesavailable` | "0" (set to the language count later) | |
  | cgame `cg_drawCrosshair`, `cg_drawStatus`, `cg_marks`, `cg_brass`, `cg_blood` | "1" | 1 (rows `0x30074aa0`, `0x30074a40`, `0x30074c80`, `0x30074c70`, `0x30075430`) |

### 14.4 How retail applies the Graphics, Performance and Sound pages

All CoDMP.exe 1.1 unless named. Which page writes which cvar is VERIFIED
from `ui/options_graphics.menu`, `ui/options_performance.menu`,
`ui/options_sound.menu`, `ui_mp/vid_restart.menu` and `ui/snd_restart.menu`
in `localized_english_pak0.pk3`:

| page | writes | applied by |
|---|---|---|
| Graphics | `ui_r_*` shadows, copied by the restart popup's Yes into `r_mode`, `r_fullscreen`, `r_picmip2`, `r_picmip`, `r_texturemode`, `r_texturebits`, `r_nv_fog_dist` | `vid_restart` |
| Sound | `ui_mss_khz`, `ui_mss_3d_provider`, copied into `mss_khz`, `mss_3d_provider` | `snd_restart` |
| Performance | `cg_marks`, `cg_brass`, `r_dynamiclight`, `r_dlightQuality`, `r_swapinterval`, `cg_blood`, `ai_corpsecount` directly; `ui_lod` into `r_lodscale` / `r_lodbias` on close | |

The Graphics page's lighting (`r_vertexlight`) and geometric detail items
are commented out, so no stock page offers vertex lighting. VERIFIED (the
file).

- Flags. VERIFIED, `R_Register` (0x4b3300): `r_picmip` "1", `r_picmip2`
  "2", `r_texturebits` "0" and `r_nv_fog_dist` "1" register 0x21 (archive
  and latch); `r_textureMode`, `r_dynamiclight`, `r_dlightQuality`,
  `r_swapInterval`, `r_lodbias`, `r_lodscale` and
  `r_ext_texture_filter_anisotropic` "0" register 1. VERIFIED, the Miles
  start-up (0x44fe60) registers `mss_khz` "44", `mss_bits`, `mss_stereo`
  and `mss_3d_provider` 0x21 and `mss_volume` 1. A latched value takes
  effect when its registration runs again: `vid_restart` re-runs
  `R_Register`, only `snd_restart` re-runs 0x44fe60. INFERRED from the call
  order below.
- `r_picmip` / `r_picmip2`. VERIFIED, 0x4ea380: an image's picmip is 0
  unless its flags carry 2, then `r_picmip2` with flag 4 and `r_picmip`
  without, clamped to 0..3. VERIFIED, the stage `map` parser (0x4f3410)
  builds image flags from shader flags: 4 from 0x200, 2 unless 0x100, 1
  (mipmapped) unless 0x80. The keywords set 0x80 for `nomipmaps`, 0x100
  for `nopicmip`, 0x200 for `picmip2` (0x4fad13, 0x4fad32, 0x4fad51), so
  unlike Q3 `nomipmaps` leaves picmip on. VERIFIED, `R_FindShader`
  (0x4fc6f3): a lookup with lightmap index -1 starts with flag 0x200, so
  model shaders read `r_picmip2` ("Character Textures") and world ones
  `r_picmip` ("General Textures"). No stock shader uses `picmip2` or the
  per-map `picmip`/`nopicmip` tokens; HUD, menu and a few effect shaders
  say `nopicmip`. VERIFIED (shader scripts in `pak0`-`pak6`).
- How picmip shrinks an image. VERIFIED, 0x4ebf20 (uncompressed): upload
  size is `width >> picmip` by `height >> picmip`, at least 1; 0x4eb1d0
  halves the image until it fits. VERIFIED, 0x4eb1d0's branch for S3TC
  (0x83f0..0x83f3) returns the pointer past the current level (plus
  0x4eaba0's size), so on that path a compressed image drops whole stored
  levels down to `width >> picmip`, at least 1. VERIFIED, 0x4ef590 drops
  levels only while both sides are 5 or more; it is the texture-sheet path
  (images packed into a `*sheet%03i` image, 0x4ef8e0, through 0x4ef800).
  VERIFIED, 0x4ec730 takes that path only for an image with flag 0x80
  whose sides are both above 3 or whose format is `GL_RGBA`, and 0x4eeae0
  clears 0x80 unless `r_optimize` ("1", 0x4b3300 block) and
  `r_optimizeTextures` ("2") are both non-zero. VERIFIED: the stage `map`
  parser's flag writes (0x4f342c..0x4f3639) set 1, 2, 4, 0x10, 0x20, 0x40
  and 0x100 only, 0x4f38c2 clears 0x80, and the implicit-shader path
  passes 3 or 0x30 (0x4fc82f..0x4fc83e). INFERRED: shader-stage and
  implicit images take 0x4ebf20's path. VERIFIED: 0x80 is set at 0x4eee2d
  (in 0x4eed80, for an image without flag 0x100); which images reach it is
  not traced.
- The sheet candidates. VERIFIED (the instructions), 0x4eed80's only
  caller is the shader-type path's image loop (0x4fc2ce, 0x4fc0c0), which
  loads a typed skin's `$texturename` image (bundle slot `+0x50 == 10`)
  with `edi = (0x16c4e68 == 0)`; 0x4eed80 sets 0x80 at 0x4eee2d only when
  that is 0 (a model number is set, so a model registration is running),
  `r_optimizeTextures` (0x16c3854) and `r_optimize` (0x16c383c) are both
  non-zero and flag 0x100 is clear, else clears it (0x4eee34). 0x4ed9f0,
  called first, parses a `:` suffix of the name (`strchr` 0x526200 with
  0x3a) into four floats compared against 1.0 (0x568e60). VERIFIED,
  0x4ec730: an image keeping 0x80 is created (0x4ec310) and, when its
  format is `GL_RGBA` (0x1908) or both sides are 4 or more, not uploaded:
  0x4ec79e stores its format and the model number (0x16c4e68 into `+0x6c`)
  and returns it for the sheet build; else 0x80 is cleared and the image
  goes up through 0x4ec490. VERIFIED, 0x4f0d20 sets a shader's 0x800 when
  a stage image kept 0x80 (0x4f0db3). INFERRED: so with the defaults the
  typed skins (`type@image`) of the models registered before the precache
  ends draw from `*sheet%03i` atlases, with the sheet path's picmip
  (0x4ef590) and remapped texture coordinates. vcod uploads each such
  image alone, with the levels a sheet gives it. The surface class gate, the
  packer and the coordinate remap are 14.4.2 to 14.4.4; what vcod does of
  them is 14.4.5.
- `r_texturebits`. VERIFIED, 0x4ebe30, uncompressed only (a compressed
  format returns at once): an image with any alpha below 255 goes up as
  `GL_RGBA4` (0x8056) with 16, `GL_RGBA8` with 32, else generic `GL_RGBA`;
  an opaque one as `GL_RGB5` (0x8050), `GL_RGB8` or `GL_RGB`. Two branches
  by image flag 0x200 (the desktop depth) are not traced to their images.
  INFERRED. VERIFIED, 0x4ebffc: 0x4ebf20 calls 0x4ebe30 before its branch
  at 0x4ec004, so the internal format applies on the straight upload too.
  INFERRED: HUD and menu images take `r_texturebits` like world ones.
- Texture gamma on 2D images. INFERRED from `cod11-gamma.md` section 3
  (0x4eaa90 is called at 0x4ec124 on the resample and mip path only): a 2D
  image with flag 1 (a weapon icon without a type, a `CG_RegisterGraphics` name, a
  scripted block without `nomipmaps`) or one picmip shrinks takes the
  texture gamma; one uploaded unmipped at its own size keeps its bytes.
  0x4ebf20 applies the rule to every image.
- Compressed images without mipmaps. VERIFIED, 0x4ebdc0: a level goes up
  through `glCompressedTexImage2D` (pointer 0x16c426c) for 0x83f0..0x83f3,
  else `glTexImage2D`. VERIFIED: 0x4ebf20's level loop after the first
  upload (0x4ec193) runs only with flag 1. INFERRED: a DDS image without
  flag 1 (`nomipmaps`) goes up as level 0 alone, whatever levels the file
  has, and samples `GL_LINEAR` (0x4ec07e). VERIFIED, 0x4eeae0: an image
  with flag 1 whose file has no levels (0x4edf20's out-flag) prints `image
  '%s' requested mipmaps, but they aren't available` and fails.
- `r_textureMode`. VERIFIED, `GL_TextureMode` (0x4ea530): the name is
  looked up case-insensitively in the six-row table at 0x5712f8
  (`GL_NEAREST`, `GL_LINEAR`, the four `GL_*_MIPMAP_*`), each row a min and
  a mag filter. A miss prints `bad filter name` and changes nothing; a hit
  sets both on every image with flag 1. VERIFIED, 0x4de1db..0x4de1f8: the
  frame start calls it whenever the cvar is modified, so a change is live.
  VERIFIED, 0x4b2a40 (Q3's `GL_SetDefaultState` by shape) calls it per
  texture unit, so every renderer start applies it. VERIFIED, 0x50abf0:
  `GLimp_Init` resets it to `GL_LINEAR_MIPMAP_NEAREST` when the renderer
  string changed since the last run.
- Mipmaps. INFERRED, 0x4ebf20's control flow: a flag-1 image uploads level
  0, then, while either side is above 1, builds the next level in place
  through 0x4eb1d0 and uploads it; without flag 1 only level 0 goes up.
  INFERRED, the branch at 0x4ec07e: a flag-1 image's filters are the
  current `GL_TextureMode` pair (0x5712f0, 0x5712f4), any other image's
  `GL_LINEAR` (0x2601) both.
- Mip filter cvars. VERIFIED, `R_Register` (0x4b3300): `r_simpleMipMaps`
  "1" flags 0x21, `r_weightMipMaps` "0" flags 0x20, `r_colorMipLevels` "0"
  flags 0x20.
- Mip filter. INFERRED, 0x4eb1d0's branches for `GL_RGBA`:
  `r_simpleMipMaps` 0 calls 0x4eac90 (Q3's `R_MipMap2` by place), else
  `r_weightMipMaps` at or below 0 or above 1 takes the plain branch, so the
  defaults take it. VERIFIED, that branch's arithmetic: each channel of a
  next-level texel is its 2x2 block's four bytes summed and shifted right
  by 2, truncating. When a side halves to 0 it averages consecutive pairs
  instead, summed and shifted right by 1. Picmip halving calls the same
  0x4eb1d0, so it truncates too.
- The weighted branch. VERIFIED, 0x4eb3a0..0x4eb3d1: it reads
  `r_weightMipMaps`' float and takes the plain branch when it is at or
  below 0.0 (0x568e64) or above 1.0 (0x568e60). VERIFIED,
  0x4eb3d9..0x4eb446: else `k = (1.0 - w) * 0.25` (0x568ed0) is stored as a
  float, and each channel is `_ftol` (0x538be0, truncating) of `sum * k +
  top_left * w`, `sum` the 2x2 block's four bytes, `top_left` its first.
  INFERRED from the branch order: a side that halves to 0 averages pairs as
  the plain branch does.
- `r_simpleMipMaps 0`. VERIFIED, 0x4eb32f: the cvar's integer at 0 sends
  the level to 0x4eac90. VERIFIED, 0x4eac90's arithmetic: each texel of a
  `(w >> 1)` by `(h >> 1)` level is the 4x4 block from row and column `2i -
  1` to `2i + 2`, weighted 1 2 2 1 by 1 2 2 1, coordinates masked by `w -
  1` and `h - 1` (wrapping), summed and divided by 36 unsigned; the result
  is copied over the input. INFERRED: with a side of 1 the level has no
  texels, the copy is empty, and the next level is the leading texels of
  the one above.
- `r_colorMipLevels`. VERIFIED, `R_Register` stores it at 0x16c36e4
  (0x4b364a; name 0x5580e4, default "0" 0x56871c, flags 0x20). VERIFIED
  (the instructions), 0x4ebf20's mip loop (0x4ec1c0..0x4ec291): the table
  pointer starts at 0x571370 and steps 4 bytes before each level is built,
  so level `n` (the first uploaded level is 0, after any picmip) reads
  entry `n`; while the cvar's integer (`+0x20`, read at 0x4ec256) is
  non-zero, 0x4ebd60 tints the level in place after 0x4eb1d0 built it and
  before its upload, so the next level filters the tinted one down (a `#N`
  file level is tinted as loaded). Level 0 is never tinted. VERIFIED, the
  table (`.data` 0x571370, 16 entries of r, g, b, weight): 0 0 0 0, then
  red, green, blue, yellow, cyan, magenta, red, green, blue, ff8000,
  00ff80, 8000ff, red, green, blue, each weight 0x80.
- VERIFIED, 0x4ebd60 by format: `GL_RGBA` (0x1908) goes to 0x4ebb90, which
  sets each texel's r, g and b to `(c * (255 - w) + tint * w) >> 8` over
  `width * height` texels and leaves alpha. DXT1 (0x83f0, 0x83f1) and
  DXT3/5 (0x83f2, 0x83f3, colour half at block `+8`) go to 0x4ebc00 with a
  block size of 8 or 16: over the first `(width * height - 1) / 16 + 1`
  blocks it blends each 565 endpoint per field, `((c & mask) * (255 - w) +
  (tint field) * w) >> 8 & mask`, the tint cut to 5:6:5 bits first. Only
  for size 16, when the two new endpoints' order differs from the old
  ones', it stores them swapped and rewrites the index word as `i ^ ((~i
  >> 1) & 0x55555555)`, which trades indices 0 and 1 and keeps 2 and 3.
  vcod (`texture_settings::prepare`, `TextureSettings::color_mips`):
  registered latched, read at `vid_restart` on CoD1 only, both paths as
  above.
- Address modes. VERIFIED, 0x4ec490: after the upload it sets
  `GL_TEXTURE_WRAP_S` (0x2802) to `GL_CLAMP_TO_EDGE` (0x812f) with image
  flag 0x10, else `GL_REPEAT` (0x2901), and `GL_TEXTURE_WRAP_T` (0x2803) by
  flag 0x20 the same way.
- Sky box. VERIFIED, `skyParms` (0x4fa320): each of the six far and six
  near sides loads `%s_%s.tga` through 0x4eeae0 with flags 0x33 (pushes at
  0x4fa3cd, 0x4fa52a), so sky images are mipmapped, take `r_picmip` and
  clamp whatever the block says.
- Sun. VERIFIED, 0x4e7930 (sprite, `r_sunsprite_shader`) and 0x4e7be0
  (flare, `r_sunflare_shader`, pushes at 0x4e7c34..0x4e7c38): both register
  with lightmap index -3, raw-image mip argument 0 and image type 4
  (0x4e7933..0x4e7937). INFERRED, 0x4fc5c0: the mip argument picks only an
  implicit shader's flags, so a scripted one takes its stage flags from its
  keywords. VERIFIED, `pak4.pk3 scripts/sun.shader`: all eight blocks say
  `nomipmaps`, `nopicmip` and `map clamp`, so the stock sun disc and flares
  sample `GL_LINEAR`, unmipped.
- 2D registrations. VERIFIED, CoDMP.exe's cgame syscall table (0x401df0,
  jump table 0x4041f0): trap 0x30 goes to 0x402b99, which calls refexport
  +0x10 (`RE_RegisterShader`, mipmapped); trap 0x58 to 0x402bd9, which
  calls +0x14 (`RE_RegisterShaderNoMip`). VERIFIED, cgame 0x30030d81: the
  loading-screen wrapper 0x30030b70 ends in trap 0x30. VERIFIED (cgame
  decompilation), through 0x30030b70:
  - `CG_RegisterGraphics` (0x30020da0): `gfx/2d/net.tga`, `gfx/2d/select`,
    `gfx/2d/backtile`, `gfx/hud/hud@objective_friendly.tga` and its
    `_chat` twin, and every scripted HUD material it names (stances, hints,
    kill icons, objectives);
  - `CG_RegisterWeapon` (0x30034cf0): each weapon's `hudIcon` (+0x18c),
    `modeIcon` (+0x190), `ammoIcon` (+0x194), `killIcon` (+0x2e0);
  - configstrings 29..43 (head icons).

  Trap 0x58 takes `black`, `white`, the scoreboard arrows, levelshots,
  configstrings 21..28 (status icons) and 1501 on (script
  `precacheShader`). So an implicit 2D image (flags 3, or 0x30 for
  `NoMip`) is mipmapped, picmipped and repeating when it is a weapon icon
  or one of the `CG_RegisterGraphics` names, else unmipped, unpicmipped and
  clamped. A scripted 2D shader is mipmapped unless it says `nomipmaps`,
  and so is a typed one (`hud@`, 14.4.1), which every stock weapon icon is.
- VERIFIED (cgame decompilation): `CG_RegisterWeapon` returns at once for
  index 0 and for a weapon already registered (0x301a69dc). It is called
  with an index into configstring 7's table from the item walk 0x30036080
  (an item of type 1 registers its weapon, 0x30036132), which 0x30036150
  runs over configstring 8's bits, and from 0x30036cf0 (0x30036d71) and
  0x300371f0 (0x30037289), which take a player's and the playerstate's
  weapon. INFERRED (by shape): the last two are the third-person and view
  weapon draws. So every mipmapped weapon icon belongs to a weapon of
  configstring 7, and one not marked in configstring 8 registers when first
  drawn. VERIFIED (shader scripts in `pak4`): the 2D blocks without
  `nomipmaps` are the four head icons (`hud.shader`), `lagometer` and the
  rest of `gfx.shader`, and `ui/assets/hudbar`, `hudbarlarge`,
  `hudbarmedium` and `sprites/destroy` (`ui_hud.shader`).
- Custom mip levels. VERIFIED, 0x4eb1d0's string use: it finds `#`
  (0x5611b4) in the image name, reads the digits after it, prints the
  number plus one and the rest of the name back with `"%i%s"` (0x54bf78),
  and loads that name through 0x4edf20. VERIFIED (0x4edf20): a name longer
  than four characters whose fourth-last is `.` loses those four, then
  `.dds`, `.tga` and `.jpg` are tried in that order whatever extension the
  name gave. VERIFIED: 0x4eeae0, the lookup that prints `requested mipmaps,
  but they aren't available`, loads an uncached 2D (`0xde1`) image through
  it. INFERRED: so a script's `.tga` name loads a `.dds` of the same base
  when one exists (`assets::resolve_bundle_image`).
- VERIFIED, 0x4eb1d0: the `"%i%s"` print writes over the name's digits in
  place (0x4ebf20's local copy, shared by its picmip and mip loops) before
  the load, so the next level looks for the next number whether this one
  was found or not. VERIFIED, the branches after the load: found at `(w +
  1) >> 1` by `(h + 1) >> 1`, it is copied in as the level; found at
  another size, it prints `WARNING: custom mipmap image '%s' should have
  dimensions %i x %i instead of %i x %i, refusing to load` and returns 0;
  not found, the box filter runs. VERIFIED, the refusal's path up: 0x4ebf20
  returns 0 on a 0 from either loop, so does 0x4ec490, and 0x4ec730 frees
  the image (0x4ec430) and returns 0. 0x4eeae0 hands that 0 to the shader
  stage, which prints `Couldn't load image '%s' in shader %s` and fails
  (0x4f3410); a deferred load (0x4ee8a0) copies the `*default` image
  (0x16c4d58) over the image instead. INFERRED: so on 1.1 the image draws as
  the default image or its shader as `<default>`.
- VERIFIED: 1.5's CoDMP.exe (0x50ba60) has the same refusal. United
  Offensive's CoDUOMP.exe (0x505520) prints the warning and falls through
  to the filter for that level, with the name stepped as 1.1 steps it.
  VERIFIED (pak listings): 158 stock files carry a `#` (foliage and wood
  skins, wire and fence textures, `...#0` with `#1`, `#2` and up beside
  them), each level half the size of the one above. VERIFIED (pak
  listings): UO's `uo/pakuo01.pk3` ships
  `skins/foliage_masked@bushwallfill#01`, `bushwallsparse#01`,
  `deadtreehoriz#01` and `deadtreevert#01` at 1.1's level 0 size, and their
  next name `#2` is 1.1's `#2` in `main/pak3.pk3`, a quarter of the size:
  UO warns on each and filters all four whole chains, since level 2 looks
  for `#3`. No 1.1 or 1.5 stock image reaches the refusal. INFERRED: the
  level is copied as loaded, so the texture gamma (`cod11-gamma.md` section
  3) reaches only level 0 and the levels filtered from it.
- Model skins. VERIFIED: the xmodel surface registration (CoDMP.exe
  0x504200's loop) formats `skins/%s` with the surface's skin name and calls
  `R_FindShader` (0x4fc5c0) with -1, 1 and 7. VERIFIED: 0x4fc5c0 copies the
  name up to its first `.`. With no `@` and no script of that name it
  copies the full name, adds `.tga` (0x44a5f0, 0x546a94) when it has no
  extension, and loads it through 0x4eeae0 as a 2D (`0xde1`) image. With an
  `@` it passes the extensionless name to 0x4fc0c0, whose template stages
  load through 0x4eed80, which calls 0x4eeae0 too. INFERRED: so a skin
  loads like any image, `.dds` first over the extension the model gives
  (`assets::load_skin_image`). VERIFIED (pak listings): no stock skin ships
  under two extensions in the 1.1 paks or in UO's `main/` and `uo/`
  together, so the probe changes only third-party models.
- Effect images. VERIFIED: the efx parser's `shaders` field (0x49d8b0
  compares the name) goes to 0x49c8b0, which calls `[0x1432870]` with the
  name and 9 (0x49c8db). VERIFIED: 0x1432860 is the client's refexport
  copy, 0x39 dwords filled by `rep movs` at 0x411ac5, and the table
  0x4b4a6a fills at 0xca26c8 holds 0x4fca80 (`RE_RegisterShader`) at +0x10
  (store at 0x4b4aa6) and 0x4fcae0 (`RE_RegisterShaderNoMip`) at +0x14.
  VERIFIED: 0x4fca80 passes lightmap index -4 and 1 to 0x4fc5c0, 0x4fcae0
  -4 and 0. INFERRED, 0x4fc5c0's implicit-shader branch: that argument
  picks image flags 3 (mipmapped, picmipped) or 0x30 (clamped, neither),
  and index -4 leaves the `picmip2` shader flag clear. So an effect image
  is mipmapped and takes `r_picmip` unless its shader says `nomipmaps` or
  `nopicmip`.
- Anisotropy. VERIFIED, `GLW_InitExtensions` (0x509260, its last test,
  which prints `...ignoring GL_EXT_texture_filter_anisotropic` on one
  branch): both branches set `r_ext_texture_filter_anisotropic` to "0", and
  no stock page writes it.
- `r_dynamiclight`, `r_dlightQuality`: read every frame (light grid doc,
  "r_dynamiclight"; shader doc 3).
- `r_swapInterval`. VERIFIED, `GLimp_EndFrame` (0x50a610): when modified it
  calls `wglSwapIntervalEXT` with the value, so it is live.
- `cg_blood`. VERIFIED, cgame 0x30039679: `CG_BulletHitWall` reads it (row
  0x30075430, storage 0x30298120); 0 swaps a flesh hit's effect (events
  doc, the surface type table). `cg_brass`. VERIFIED, cgame 0x30038a30: the
  brass function returns at once with it 0.
- `mss_khz`. VERIFIED, 0x44ba30: 11, 22 and 44 open Miles' output at
  11025, 22050 and 44100 Hz. Any other value prints `invalid value %i for
  mss_khz, using 22 khz instead` and takes 22050.
- `snd_restart`. VERIFIED, 0x40fdf0: refused with `Listen server cannot
  sound restart.` (0x5672f0) while `sv_running`, else 0x40fe0c fills a
  buffer through 0x4510f0, then calls 0x450130, the Miles start-up
  0x44fe60, `vid_restart` (0x40fbe0) and 0x451330 with that buffer.
  INFERRED from the order: playing sounds saved, Miles shut down and
  started, video restart, sounds restored. The stream half is VERIFIED in
  the sound doc, section 10 ("Mixer rate and `snd_restart`"): streams
  resume at their position, the ambient is not saved.
- `configure_mp.csv` (`pak0.pk3`). VERIFIED, the string: 0x436d40 reads it.
  INFERRED from Q3's auto-config: it runs at the first start. VERIFIED, the
  file: per CPU MHz, system and video MB it lists `r_picmip`, `r_picmip2`,
  `r_mode`, `r_texturebits`, `r_dynamiclight`, `r_dlightQuality`,
  `r_lodscale`, `r_lodbias`, `r_swapInterval`, `r_textureMode`, `cg_brass`
  and `mss_khz`. Its top row (2000 MHz, 256 MB, 256 MB) is `r_picmip` 0,
  `r_picmip2` 0, `r_swapInterval` 1, bilinear, `mss_khz` 44.

#### 14.4.1 Weapon and item icons

- INFERRED, by shape: cgame 0x30036080 is `CG_RegisterItemVisuals`.
  VERIFIED (the instructions), 0x30036080: for row `n` of the item
  table at 0x300762f0 (0x30 bytes a row) it registers the two world models
  (`+0x8`, `+0xc`) through 0x30030920, then the icon at `+0x10` through
  the loading-screen wrapper 0x30030b70 (0x300360f8..0x300360fe), which
  ends in trap 0x30 (`RE_RegisterShader`, mipmapped; 14.4, "2D
  registrations"). For an item of type 1 it then registers that item's
  weapon through `CG_RegisterWeapon` (0x30036132). Callers: the item walk
  over configstring 8 (0x30036150), an item entity's first draw
  (0x3001ae1d) and `CG_RegisterWeapon` (0x30034d7b).
- VERIFIED, the table as stored in `.data`: rows 1..64 are
  `emptyitem_"wNN"` with an empty icon string. Rows 65 and 66,
  `item_ammo_stielhandgranate_open` and `_closed` (type 2), hold
  `gfx/icons/hud@steilhandgrenate` (0x30067170) at `+0x10` and `+0x14`
  (0x30076f30, 0x30076f60), and rows 67..69 hold the health items'
  `icons/iconh_small`, `_med` and `_large`. VERIFIED, `pak0.pk3`
  `weapons/mp/stielhandgranate_mp`: its `hudIcon` and `ammoIcon` are
  `gfx/icons/hud@steilhandgrenate.tga`. 0x4fc5c0 cuts a name at its first
  `.` (14.4, "Model skins"), so the item icon and the weapon's two icons
  are one shader, and both paths register it through trap 0x30.
- INFERRED: nothing draws the item icon. The handle lands at `+0xc` of
  the item's 0x24-byte row at 0x301dc3e0, and neither the item draw
  (0x3001adf2..0x3001ae5a) nor the pickup sound path (0x3001e0b4, which
  reads `+0x1c` and `+0x20`) reads it. No wider search was made.
- A typed 2D name takes its flags from its type, not from the trap.
  VERIFIED (the instructions), 0x4fc0c0: lightmap index -4, which both 2D
  traps pass, builds `@2d/<type>` (0x2f6432 stored as the directory), and
  the template's `$texturename` stage loads the image with the template's
  flags. VERIFIED, `shadertypes/2d/` (1.1 pak4, UO pakuo01): `hud`,
  `hudadd`, `menu`, `cursorhint`, `scope` and `warning` say `nomipmaps`,
  `headicon` does not; all say `nopicmip`; all but `warning` clamp.
  VERIFIED, census of the stock `weapons/mp/` files: every icon that is no
  reticle is `hud@`. So no stock weapon icon has mipmaps, and only a mod's
  icon without an `@` takes the trap's flag.
- VERIFIED, the weapon list in retail 1.1, 1.5 and UO at 800 x 600: the
  icons have the texels of level 0. With a mip chain they draw one level
  down and soft.
- VERIFIED, the same files: `hud`, `menu`, `cursorhint` and `headicon`
  blend by alpha with `rgbGen vertex`. UO's `hudadd` says `blendFunc add`.
  `scope` and `warning` have no `rgbGen`, so the quad's colour and alpha do
  not count. 1.5's five files are 1.1's byte for byte. VERIFIED, retail UO,
  a `dom` flag being taken: `hudadd@dom_ring` (DXT1, black around the ring)
  adds its ring to the flag under it, and nothing in its black half blink.
- vcod: `renderer::world_load::image_type` reads the type. `hud_pass`
  uploads and draws by it, and `Renderer::fx_texture` keeps `r_picmip` off
  a head icon. `hud_pass::hud_mip_names` holds the names that a trap 0x30
  registers, for those without a type.

#### 14.4.2 The texture sheets: which images

All CoDMP.exe 1.1. These subsections extend 14.4, "The sheet
candidates".

- VERIFIED (the instructions), refexport 0x503540 (cgame trap 0x2e, the
  end of the precache; `cod11-shader-scripts.md` 8, "A model registered
  after the precache"): it calls 0x4f0060 (the image packer, 14.4.3),
  sets 0x16c4e64, calls 0x4fcf70 (the shader merge, 14.4.4), 0x5050a0
  (the static model bake), 0x502e50 (the entity model remap), then jumps
  to 0x5031e0.
- VERIFIED (the instructions), 0x4f0d20 (0x4f0d2f..0x4f0d4b): a shader
  holding a candidate image loads that image alone (argument 1 to
  0x4eea60, which calls the deferred load 0x4ee8a0) when no model number
  is set, or when the surface class at 0x16c4e70 is not below
  `r_optimizeTextures` (0x16c3854). VERIFIED, 0x502bf0
  (0x502d4a..0x502d66): while a model number is set, each surface's
  first byte goes to 0x16c4e70 and its short at `+4` to 0x16c4e6c, which
  the image create adds to the image's `+0x70` (0x4ec7b1).
- VERIFIED (the instructions), 0x48a260 (the `xmodelsurfs` surface
  read): the file's first byte of a surface goes to `+0`, the vertex count
  to `+2` and the triangle count to `+4`. That first byte is the one
  `xmodel-v14-format.md` 4 lists as `skip 1`.
- VERIFIED, census of every surface of every LOD of the 1012 stock 1.1
  xmodels (9172 surfaces). Byte 0 on 7359 surfaces, all with texture
  coordinates inside 0..1. Byte 1 on 281, whose coordinates leave 0..1 by
  at most 0.0475 (median 0.0085). Byte 2 on 1532, out to 62 (tiling).
  INFERRED: the byte is the exporter's tiling class, and the default
  `r_optimizeTextures` "2" admits classes 0 and 1.
- VERIFIED (the instructions), 0x4eea60: a candidate image whose first
  shader (`+0x68`) is another shader that 0x4f1280 finds different loads
  alone. When the image's model number (`+0x6c`) differs from the current
  one, every candidate image still carrying the old number takes the
  current one. INFERRED: models that share an image share one group.
- VERIFIED (the instructions), 0x4eed80: with `r_optimizeTextures` or
  `r_optimize` at 0 no image keeps 0x80, so every skin loads alone.

#### 14.4.3 The packer

- VERIFIED (the instructions), 0x4f0060: it gathers the images in the
  image table (0x16c9840, count 0x16c983c) that still carry 0x80, sorts
  them by format (`+0x60`) and then by flag 1 (comparator 0x4f0030), and
  passes each run of one format and mip flag to 0x4efdc0.
- VERIFIED (the instructions), 0x4efdc0 (0x4efe41..0x4efeea): each image
  becomes a node, longer side by shorter side. The node halves once per
  picmip level (`r_picmip2` with image flag 4, else `r_picmip`, clamped
  to 0..3; none without flag 2) while both sides are above 4, then halves
  while its longer side is above 0x16c3a74. The node keeps the image's
  model number (`+0x6c`) and triangle count (`+0x70`).
- VERIFIED (the instructions), 0x4b0be6..0x4b0c3a: 0x16c3a74 is
  `GL_MAX_TEXTURE_SIZE` (0xd33) capped at 8192. When `r_maxTextureSize`
  (0x16c388c, registered at 0x4b333a with "0" and flags 0x20) is 1024 or
  more, 0x16c3a74 is halved until it is no larger than that cvar.
- INFERRED, the arithmetic of 0x4efbb0, 0x4efb10 and 0x4efd00: the nodes
  are sorted by model number and then by 0x4efa60 (comparator 0x4efab0).
  Within one model group two nodes of equal size pair into a node twice
  as wide or twice as tall (0x4efb10 picks which), and pairing stops at a
  node as tall as 0x16c3a74. 0x4efd00 then relabels a group whose node
  matches the size of another group's node, so that the two can pair. The
  pairing repeats until no group merges. Each node left over is a sheet,
  or a lone image when it has no children. Power-of-two images give
  power-of-two slots, each aligned to its own size.
- VERIFIED (the instructions), 0x4ef8e0: a node without children prints
  `image %2i: %4i x %4i from %4i x %4i -- %s` under `r_debugOptTex` and
  loads alone (0x4ee8a0). Any other node creates `*sheet%03i` (0x4ec310,
  `0xde1`, the run's mip flag, image type 7). It allocates level 0, or
  every level for a compressed mipmapped run, then walks the node tree
  through 0x4ef800. Each child sits at its parent's offset plus the width
  or height of the siblings before it, and `r_debugOptTex` prints
  `  %-36s(%4i,%4i)%4i x %4i from %4i x %4i` for each. The sheet uploads
  through 0x4ec490 in the run's format. INFERRED: so an uncompressed
  sheet's lower levels are box-filtered from the whole sheet (14.4,
  "Mipmaps").
- VERIFIED (the instructions), 0x4ef590 (0x4ef590..0x4ef7fc), one image
  into its slot. It stores the sheet at the image's `+0x68`, the slot's x
  and y at `+0x6c` and `+0x6e`, and `+0x40 < +0x42` (taller than wide) at
  `+0x70`, then loads the file again through 0x4edf20 with a last
  argument of 2. The load drops the game (code 1) with `image '%s' got
  deleted between initial scan and actual load` (0x54b700) when the file
  is gone, and with `image '%s' changed between initial scan and actual
  load` (0x54b6c4) when its sides, format or levels differ from the scan.
  Picmip then drops levels through 0x4eb1d0 while both sides are 5 or
  more (0x4ef690..0x4ef6db). A refused `#N` level drops with `tried to put
  image '%s' on a texture sheet, but it has an invalid custom mipmap`
  (0x54b670). The copy goes by format: rows through 0x4ef530 for
  `GL_RGBA`, and 0x4ef020 (DXT1), 0x4ef220 (DXT3) and 0x4ef420 (DXT5)
  level by level while the level's sides stay multiples of 4. INFERRED,
  from the size test at 0x4ef633..0x4ef64f, which takes the scan's sides
  in either order, and from the slot being wider than tall: argument 2
  loads a taller image transposed.

#### 14.4.4 The merge and the coordinate remap

- VERIFIED (the instructions), 0x4fcf70 and 0x4fcdf0 (the flags are in
  `cod11-shader-scripts.md` 8, "A model registered after the precache"):
  the 0x800 shaders whose image went onto a sheet are sorted by sheet
  and then by 0x4f1280 (comparator 0x4fcf20). Each run that shares one
  sheet and equal state becomes one shader. A run of one keeps its own
  shader. A longer run gets a new `*sheet%03i` shader (0x4fcc00,
  0x4fb850). The loop over each stage's 8 bundles rewrites the bundles
  that named the image to name the sheet. A shader whose image did not go
  onto a sheet has its `+0x184` cleared.
- VERIFIED (the instructions), 0x4fd0b0..0x4fd192: the scale is 1 over
  the sheet's side on each axis, and the offset is the slot's x and y
  times that scale. Each coordinate scale is the image's own side,
  shifted right by its picmip (the cvar clamped to 0..3, or 0 without flag
  2), times the scale. When `+0x40 < +0x42`, the width scales v into the
  sheet's y and the height scales u into its x. VERIFIED, 0x4fd1a0 and
  0x503073..0x503098: `u' = su * c[a] + ou` and `v' = sv * c[1 - a] + ov`,
  where `a` is the transposed flag.
- VERIFIED (the instructions), 0x502e50: it walks every registered model
  (table 0x16c5818, count 0x16c7818), every LOD and every surface. For
  each surface whose shader carries 0x1000 it collects the (surface,
  shader) pair. Past 0x10000 pairs it drops with `More than %i xmodel
  surfaces need to be remapped`, which tells the player to set
  `r_optimizeTextures` to 0 (0x5465a0). Each pair gets one copy of the
  surface record (0x34 bytes, 0x502fdb..0x502ff5) and of its coordinates,
  and the copy is remapped (0x50303c..0x503098). Each surface's shader
  handle then becomes the sheet shader's (`+0x180`, then its `+0x44`;
  0x50314d..0x503163). VERIFIED, 0x504200 (the static model bake, from
  0x5050a0): it remaps its baked copy through 0x4fd1a0 (0x50468f) when the
  shader carries 0x1000.

#### 14.4.5 What the sheets change on screen

- INFERRED, from 14.4.2 to 14.4.4: a sheet holds each image's texels in
  its slot, unchanged or transposed, and the remap sends a surface's 0..1
  onto that slot. An aligned power-of-two slot keeps the box filter's
  levels inside itself down to the image's 1x1 level. A class 0 surface
  therefore samples the same texels it would from its own image. Two
  things differ. At the image border the filter's half texel reads the
  neighbouring slot, where the image alone wraps to its other edge under
  `GL_REPEAT`. And the levels past the image's 1x1 differ (for a
  compressed image, the levels under 4x4, which 0x4ef020 leaves
  unwritten).
- An uncompressed image on a sheet loses its `#N` levels. VERIFIED (the
  instructions), 0x4ef590: only the picmip loop calls 0x4eb1d0 with the
  image's name, and a `GL_RGBA` image then copies one level into its slot
  (0x4ef530). VERIFIED, 0x4ef8e0: 0x4ec490 builds the sheet's chain under
  the name `*sheet%03i`, which has no `#`. So each level below the first is
  the box filter's. VERIFIED, retail at 800 x 600 (mp_brecourt 1.1, mp_foy
  UO): the trees are smooth with the defaults and as grainy as their `#1`
  and `#2` files with `r_optimizeTextures 0`, and nothing else changes.
- VERIFIED, `r_debugOptTex 1` on the 12 MP maps of the 1.1 paks and on 21
  of UO's: the `#N` skins of the leaves are on sheets, but for one skin that
  found no partner of its size on mp_chateau, mp_hurtgen and mp_rocket
  (1.1), and mp_hurtgen, mp_kharkov, mp_peaks, mp_rhinevalley and
  mp_uo_hurtgen (UO). That one loads alone (0x4ee8a0) and keeps its levels.
  VERIFIED, census: the trunks' `#N` skins are class 2 and load alone, but
  for `wood@firtrunk#0` (class 0), whose `#5` has the wrong size. On its
  sheet nothing asks for it; alone, 1.1 would refuse the image.
- INFERRED: on a class 1 surface, the coordinates past 0..1 (at most
  0.0475 of the image) read the neighbouring slot, or the far side of the
  sheet, where the image alone wraps onto itself. VERIFIED, census: that
  is 281 stock surfaces over 75 skins, among them `body@air_crotch.dds`
  (u from -0.029), `metal@flakvcylinders.dds` (u to 1.041) and
  `wood@pine1.TGA` (v to 1.047). Which slot is the neighbour depends on
  every candidate the level registered and on `GL_MAX_TEXTURE_SIZE`.
- INFERRED, 0x4efdc0 against 0x4fd0b0: the slot stops halving at a side
  of 4 and the remap does not. With `r_picmip2` at `p` of 1 or more, an
  image whose shorter side is at most `4 << (p - 1)` draws its top-left
  part stretched over the surface. VERIFIED, census: five stock typed
  skins on class 0 or 1 surfaces are that small: `body@default.jpg` and
  `viewhands@default.jpg` (4x4 placeholders), `glass@lightbulb_off.dds`
  and `metal@black.dds` (8x8), and `metal@rifle_low_lod.jpg` (16x8).
- INFERRED: the sheets save texture memory, binds and draw calls. vcod
  builds no sheets. It uploads each skin alone, and a typed one that no
  surface tiles without its `#N` levels (`ImageRule::skin`), so a class 0
  surface draws the same texels. The packer is not ported, so the few skins
  that retail leaves without a partner are smooth in vcod. What it would add
  is the border filtering, the
  class 1 slivers and the small-image picmip quirk at a non-default
  `r_picmip2`. Each depends on how the whole level packs, and each is an
  artifact of the packing, not something the art asks for. With no
  sheets, the 0x1000 remap of a model registered after the precache
  (`cod11-shader-scripts.md` 8) has nothing to act on.

### 14.5 What vcod backs

- Live: every bind, `sensitivity`, invert mouse (`m_pitch`), `name` (on
  closing Multiplayer Options), `rate`, `mss_volume` (master volume, read
  every frame), `r_mode` / `r_fullscreen` (applied to the window at start-up
  and `vid_restart`, section 21), `r_gamma` (read every frame, retail's
  gamma ramp in a final pass), and `r_ignorehwgamma` (latched at start-up
  and `vid_restart`; moves `r_gamma` into the TGA and JPG textures at each
  map load, `cod11-gamma.md` section 4). `cg_drawCrosshair` and
  `cg_drawStatus` gate the HUD as the cgame does (`cod11-hud-protocol.md`,
  "Which views draw it"). vcod registers `r_mode` -1 (its own window size)
  and `r_fullscreen` 0 instead of retail's 3 and 1.
- Image settings (`crate::texture_settings`):
  - `r_picmip`, `r_picmip2` and `r_texturebits` latch to `vid_restart`,
    which rebuilds the renderer when any of them (or `vc_hdr`) moved.
  - World surfaces, world shader stage images, marks, the sky and the sun
    flare drop `r_picmip` levels; prop, player, weapon and viewmodel skins
    and entity shader stages drop `r_picmip2`; `nopicmip` exempts either. A
    path two shaders share keeps the first one's levels, as retail's image
    cache does.
  - HUD and menu images take the 2D registration rules above: a weapon icon
    or a `CG_RegisterGraphics` image is mipmapped, takes `r_picmip` and
    repeats; a scripted shader follows its keywords and its first stage's
    `clampmap`; any other image is unmipped and clamped. vcod's weapon
    icons are configstring 7's at each gamestate (none without one). It
    registers them all up front where retail registers a weapon at its item
    or first draw, so an icon another path registers first (a
    `precacheShader`) is mipmapped where retail's cache may keep it
    unmipped. A changed table or texture gamma reloads the HUD images.
  - `r_texturebits 16` quantizes every uncompressed image, HUD and menu
    included, to 4:4:4:4 or 5:5:5 after the texture gamma, rounding to
    nearest (the driver's rounding is not in the binary). The texture gamma
    (`r_ignorehwgamma 1`) reaches an image only when it is mipmapped or
    picmip shrank it, as 0x4ebf20.
  - `r_textureMode` picks the filters of two shared samplers (repeat,
    clamp) for every mipmapped world, model, viewmodel, effect, sky box and
    sun disc image. A one-level image draws through a fixed `GL_LINEAR`
    pair, picked in the shader by level count. Images bind no sampler of
    their own, so a change seen at a frame start swaps the samplers and
    rebuilds the camera, viewmodel and HUD bind groups in place, as retail
    does. vcod's 16x anisotropy is on only under `GL_LINEAR_MIPMAP_LINEAR`,
    the one mode wgpu allows it with; retail has none.
  - Uncompressed images upload with retail's mip chain (the truncating box
    and the `#N` levels) unless their shader says `nomipmaps`. A DDS image
    without mipmaps uploads level 0 alone and samples `GL_LINEAR`, as on
    retail. A compressed image's picmip stops while a side is 4 or less
    (the sheet path's rule): wgpu needs whole 4x4 blocks in level 0, where
    retail's plain path would go down to `width >> picmip`.
  - A `#N` level of the wrong size falls back to the box on UO (logged at
    debug, since stock UO skins hit it). On a 1.1 or 1.5 install
    (`TextureSettings::refuse_bad_levels`) it prints retail's `custom
    mipmap image ... refusing to load` warning and the image goes up as
    `*default`, as a missing image draws; no stock 1.1 or 1.5 image
    reaches it.
  - `r_simpleMipMaps 0` and `r_weightMipMaps` in (0, 1] swap the box for
    the kernel and the weighted step, latched to `vid_restart`.
    `r_colorMipLevels`, latched the same way, tints each level below the
    first as 0x4ebd60 does (section 14.4).
  - Effect images take `r_picmip` and the chain like world ones. The sky
    box takes flags 0x33 whatever its block says; the sun disc and flare
    follow their own blocks. The flare samples `GL_LINEAR` when unmipped
    (every stock flare), else `r_textureMode`'s clamp sampler.
- `r_dynamiclight` (0 none, 1 world and models, other: models only) and
  `r_dlightQuality` (0 projects the dlight on the model's axes) are read
  every frame, as is `r_swapInterval` (vsync). `cg_blood` swaps the flesh
  hit for `flesh_hit_noblood.efx`; `cg_marks` gates impact marks.
- `mss_khz` latches to `snd_restart`, which stops every voice, restarts the
  ambient, decodes sounds again and runs `vid_restart`. kira mixes at the
  device's rate, so vcod resamples each file above `mss_khz`'s rate down to
  it, linearly, at decode, and each stream (music, ambients, dialog) as it
  plays, since retail's streams mix through the same driver (sound doc,
  section 10). The ambient and menu music start over as on retail; a dialog
  or quick-chat line playing at the restart ends instead of resuming.
- vcod registers `r_picmip` 0, `r_picmip2` 0 and `r_swapInterval` 1
  (`configure_mp.csv`'s top row) instead of 1, 2 and 0. An older
  `vcod_mp.cfg` may still carry 1 and 2.
- `setRecommended` puts the `r_` cvars and the CSV's other columns back to
  vcod's registered defaults, which stand for the CSV's top row, and runs
  `snd_restart` when one of them latched. `configure_mp.cfg` is not run: it
  also sets the HUD, `com_maxfps` 85 and `cl_allowDownload` 0.
- `r_lodscale` / `r_lodbias` (Model Detail) feed the xmodel LOD pick every
  frame, as `RE_RenderScene` reads them (`xmodel-v14-format.md`, "LOD
  selection").
- `cl_freelook` and `m_filter` drive the mouse as `CL_MouseMove` reads
  them, with `+mlook` and `+strafe` (`cod11-console.md` section 5).
- Stored but inert (archived, so a choice survives): `r_nv_fog_dist`
  (vcod's fog is always its default's, the radial one),
  `mss_3d_provider`, and Multiplayer Options' Show Compass
  (`cg_drawCompass`) and Team Overlay (`cg_drawTeamOverlay`), which no
  retail binary reads either (`cod11-hud-protocol.md`, "Which views draw
  it"). A shown row of these is grey and takes no mouse and no key
  (`frontend::load::grey_unread`). Binds to commands vcod lacks (`messagemode3`, `scoresUp`) are stored and do nothing when pressed.
- Not shown: the language picker (`cl_languagesavailable` reads 1, so its
  `hideCvar` hides it), NVIDIA fog (no `r_nv_fog_available`), Driver Info
  (no `developer`). The CD key button opens `cdkey_menu` (section 23). `cl_language` latches to
  `vid_restart` and picks the menu files' language directory (section 1),
  but a stock install ships only the English localized paks.

### 14.6 Driver Info

- `options_driverinfo` (`ui/options_driverinfo.menu`) is a popup whose
  Driver Info button on `options_menu` shows only under `developer 1`
  (`cvartest "developer"`, `showCvar { "1" }`); its `UI_GLINFO` owner draw
  (249) sits at `10 80 545 400`, `textscale .2`, white. VERIFIED (the
  files). `options_credits` is a page of `autowrapped` text items whose
  only opener in `options.menu` is commented out. VERIFIED.
- `UI_OwnerDraw` sends 249 (index byte 10 at `0x40009771`, table entry
  `0x400096b4`) to `UI_DrawGLInfo` (`0x400091c0`) over the rect moved by
  the text offsets (`0x400094a0`). VERIFIED. It draws through the text
  syscall `0x45` (wrapper `0x400190c0`) with the owner draw's font, scale,
  colour and style, adjust 0. VERIFIED. That those are the item's
  `textfont`, `textscale` and `forecolor` is INFERRED. The strings come
  off the glconfig at `0x401e2010` (`trap_GetGlconfig`, syscall `0x34`,
  called once at `0x4000d331`): renderer `+0`, vendor `+4`, version `+8`,
  extensions `+0xc`, colour, depth and stencil bits `+0x20`, `+0x24`,
  `+0x28`. VERIFIED.
- Lines, limit 80 characters each, VERIFIED: `VENDOR: %s` (`0x4002ef94`)
  at `(x + 2, y)`; `VERSION: %s: %s` (`0x4002ef84`), version then
  renderer, at `y + 15`; `PIXELFORMAT: color(%d-bits) Z(%d-bits)
  stencil(%d-bits)` (`0x4002ef4c`) at `y + 30`. The extension string is
  copied into a 4096-byte buffer and split on spaces, at most 256
  (`0x40009325`); from `y + 45` they draw three to a row at `x + 2`,
  `x + w / 3` and `x + 2w / 3` (the third at `0x4002ff88`), limit 36, the
  row 10 lower each time, stopping once the row passes `y + h - 11`.
  VERIFIED. On the stock rect that is 35 rows, 105 names. INFERRED.

## 15. The error popup's text

`error_popmenu` prints cvar `com_errorMessage`. How a drop reason gets
there:

- `Com_Error` is `0x435ad0`. VERIFIED: one path calls
  `SEH_LocalizeTextMessage` (`0x4aa040`) on the formatted message with
  label `"error message"` and copies the result back; the other calls
  `0x435a40`. INFERRED, off its compares on the code: codes 3, 4 and 5 take
  the first path, any other the second.
- `0x435a40`. VERIFIED: it registers `com_errorMessage` and passes the
  message to `0x4aa040` with the label at `0x562e84` and a last argument of
  1. INFERRED, off the null test after the call: `com_errorMessage` gets
  the result, or the raw message when the result is null. INFERRED, off
  `0x4a9f80`: with that argument 1, a part the table lacks makes the call
  return null, so a message that is not a key, or holds one unknown key,
  shows as sent.
- The `w` server command (case `0x77` of the server-command switch,
  `0x40168b`). VERIFIED: one branch pushes `0x568c0c`
  (`"EXE_SERVER_DISCONNECTED"`) and code 2 to `Com_Error`; the other passes
  the first argument and `0x568c24` (`"EXE_SERVERDISCONNECTREASON"`)
  through the exe-string translator `0x4a9e50`, formats with `0x44ace0`
  (`va`) and calls `Com_Error` with code 2. INFERRED, off the argument
  count compare: a bare `w` takes the first branch. INFERRED, off
  `0x4a9e50`: a key the table lacks comes back as itself when
  `loc_warnings` is 0. VERIFIED, `localizedstrings/english/exe.str`:
  `SERVERDISCONNECTREASON` is "Server Disconnected - %s",
  `SERVER_DISCONNECTED` "Server Disconnected". So `w "EXE_TIMEDOUT"` reads
  "Server Disconnected - Timed out", and a plain-text reason fills in as
  sent.
- An OOB `error`. VERIFIED (`0x410df4`..`0x410e5d`; `0x561c08` is
  `"error"`, `0x566e58` `"server error"`): the handler passes the text to
  `0x4aa040` with label `"server error"` and 0, then calls `Com_Error(1,
  "%s", result)`. INFERRED, off the tests ahead of it: only while
  connecting or connected, and only from the server's address. The text
  opens on a key, so `GAME_INVALIDPASSWORD` reads "Invalid Password.".
  VERIFIED, cod_lnxded's bytes: the version refusal is
  `error\nEXE_SERVER_IS_DIFFERENT_VER\x15%s\n`, the version a literal part.
- An OOB `disconnect`. VERIFIED (`0x410620`..`0x410676`): the handler calls
  `Com_Error(1, "EXE_SERVER_DISCONNECTED")`. INFERRED, off its compares:
  only while the client state at `0x155f2c0` is not 0, from the server's
  address, and when the clock at `0x155f3e0` is at least 3000 ms past the
  stamp at `0x15ce868`. What writes the stamp: handshake doc, "Out-of-band
  `disconnect`".

vcod differs in two places. Where a message mixes a known key with an unknown
one, vcod shows the known part translated; retail shows the whole raw. And
vcod-server sends `EXE_SERVER_IS_DIFFERENT_VER 1.1` with a space, not `\x15`,
so that reason shows unlocalized.

## 16. Modded servers

What a public 1.1 server sends a joining client beyond the stock set, and
what the client does with it. Sources: `CoDMP.exe` 1.1, the cgame for the
HUD side (`cod11-hud-protocol.md` section 9, "Mod items"), and a survey of
`codmaster.activision.com:20510` on 2026-10-09: `getservers 1 full empty`
listed 49 servers, all answered `getstatus`, and vcod joined 13 as a
spectator for 10-25 s each.

### 16.1 What the survey found

- 36 of 49 serverinfos carry `codextended` (CoDExtended v20/v21), 6 carry
  `iw1x`, the rest neither. `mod` reads 1 on three. Eleven carry
  `psv_powerserver`. VERIFIED (`getstatus` replies).
- Mods ride `main/zzz_*.pk3` and similar names in `sv_referencedPakNames`:
  CoDaM (`___CoDaM__CoD1.1__`, `__CoDaM_PowerServer`, ...), MiscMod, a fun
  mod (`zzz_zfunmod`: gametype scripts, `ui_mp/hud.menu`,
  `mp/playeranim.script`), a weapon menu (`zzz_nexus_weaponmenu_v2`: one
  script menu, `nexus_weapons`), zombies, jump and gungame maps. VERIFIED
  (systeminfos, the downloaded paks).
- Two of the 13 put `fs_game` in the systeminfo and name their paks
  `<fs_game>/<pak>`. The second ships a replacement front end
  (`ui_mp/main.menu`, `joinserver.menu` and twelve more). VERIFIED.
- A nested `fs_game` goes out as it was set: retail 1.1d, 1.5b and UO
  1.51b with `+set fs_game mods/x` and `mods/x/nest_a.pk3` send `fs_game`
  `mods/x` and list the pak as `mods/x/nest_a`; `mods/x/` gives
  `mods/x//nest_a`. All three serve `download mods/x/nest_a.pk3`. VERIFIED
  (live, loopback). 1.1d leaves a pak named `zz_*` out of its search path.
  VERIFIED (live).
- All 13 systeminfos carry `cl_allowDownload`: 0 on six (three servers of
  one host, the first `fs_game` server, an iw1x jump server, a pure
  LAN-party server), 1 on the rest. A server with 0 answered vcod's
  `download` with `EXE_AUTODL_SERVERDISABLED<pak>` and dropped it. VERIFIED
  (live).
- Two set `sv_wwwBaseURL` (HTTP downloads for patched clients). The stock
  1.1 client has no HTTP download and fetches over UDP. VERIFIED (no
  `sv_wwwBaseURL` string in `CoDMP.exe`).
- UDP downloads ran at 25-40 KB/s, about the `rate` 25000 the client
  sends. The busiest server references 20 non-stock paks. VERIFIED (live).
- Localized-string configstrings (1245..) on modded servers hold literal
  text (`"Press ^1FIRE ^7to vote"`), not keys; the client prints a key the
  table lacks as itself. VERIFIED (configstrings).
- Two CoDaM servers had `ET_ITEM` entities with `index` 68, the
  `item_health` row of `bg_itemlist` (`cod11-items.md`), which stock maps
  never place: mod health drops. vcod draws rows 65-69 with their world
  models. VERIFIED (snapshots, two public servers).
- One server answered `connect` with two OOB `print`s (an advertising URL)
  and sent `connectResponse` 4 s after the challenge. VERIFIED (live).

### 16.2 The systeminfo sets client cvars

- `CL_SystemInfoChanged` (`0x415eb0`) reads `sv_serverid`, then returns
  while a demo plays (`clc.demoplaying`, `0x15ef004`). VERIFIED (the
  compare). Otherwise a systeminfo `sv_cheats` whose `atol` is 0 (missing
  included) runs `Cvar_SetCheatState` (`0x439bd0`), which resets every
  `CVAR_CHEAT` (0x200) cvar to its reset string. VERIFIED. The pure and
  referenced pak lists go to the filesystem next.
- Then, when `sv_running` is 0, it walks the systeminfo with an inline
  `Info_NextPair` (one leading `\` skipped per pair, an empty key ends the
  walk, a key with no value reads `""`) and calls `Cvar_Set2` (`0x439650`)
  on each pair with `force` 1 (`mov eax, 1` at `0x415ff9`). VERIFIED (asm).
  `force` skips `Cvar_Set2`'s read-only (0x40), write protect (0x10), cheat
  (0x200, against `sv_cheats`) and latch (0x20) branches and drops a
  pending latched string. A cvar the client never registered is made with
  flags 0, not `CVAR_USER_CREATED` (0x80). VERIFIED (`0x439650`'s body).
  The set ORs the cvar's flags into `cvar_modifiedFlags` (`0x163b40c`).
  VERIFIED (the OR). So a forced userinfo cvar goes back to the server and
  an archived one into the config. INFERRED (the readers, Q3's). No key is
  refused: `fs_game`, `cl_allowDownload`, `rate`, `snaps`, `sv_serverid`,
  `sv_paks` and the rest all become client cvars.
- 1.5 and UO keep the function: CoDMP.exe 1.5 `0x4176f0` (`Cvar_Set2`
  `0x43bbb0`, `mov eax, 1` at `0x417839`), CoDUOMP.exe 1.51 `0x418b80`
  (`Cvar_Set2` `0x43dc50` takes `force` as a third argument, `push 0x1` at
  `0x418cad`). VERIFIED (asm).
- `sv_cheats` is registered `"0"`, flags 0x48 (`CVAR_SYSTEMINFO |
  CVAR_ROM`), in `Com_Init` (call at `0x437636`), so only a systeminfo
  moves it. VERIFIED.
- `fs_game` is registered with flags 0x18 (`CVAR_SYSTEMINFO | CVAR_INIT`)
  at `0x42cdb0`. VERIFIED. After `CL_SystemInfoChanged` the gamestate parse
  (`0x416050`) restarts the filesystem (`0x42d2b0`) when no local server
  runs and `fs_game` was modified or the checksum feed changed, then runs
  `CL_InitDownloads` (`0x410240`). INFERRED (call order).
- `CL_Disconnect` (`0x40ef90`) leaves `fs_game`, and the systeminfo sets
  only keys it carries, so retail stays in a mod until another server names
  one. INFERRED (its body).
- `cl_allowDownload` is registered "0", flag 1 (archive), at `0x412152`.
  VERIFIED. `CL_InitDownloads` prints `WARNING: You are missing some files
  referenced by the server:\n%sYou might not be able to join the game\nGo
  to the settings menu to turn on autodownload, or get the file
  elsewhere\n\n` (string `0x5670b9`, xref `0x41039b`). VERIFIED (string,
  xref). INFERRED (branches): with `sv_running` 0 and `cl_allowDownload`
  set, `FS_ComparePaks` (`0x43b830`) lists the missing paks and the first
  download starts; otherwise `FS_ComparePaks` gives the names only for
  that warning and the load goes on.
- `FS_ComparePaks` compares checksums, not names: a local pak with the
  right name and wrong checksum is listed with ` (local file exists with
  wrong checksum)`, and the download is saved as `%s.%08x.pk3`. VERIFIED
  (strings in the function).
- No stock menu sets `cl_allowDownload`; `configure_mp.cfg` and
  `safemode_mp.cfg` in `pak0.pk3` set it "0". VERIFIED.

### 16.3 vcod

- Every systeminfo key is forced into the client's cvars at the gamestate
  and at each `d 1`, except during a demo (`Shell::apply_systeminfo`).
  vcod's client never runs a server in process, so the `sv_running` test
  always passes. A server's `cl_allowDownload 0` lands in the archived
  cvar and stays after leaving on retail; in vcod the player's value comes
  back then (cod11-console.md 12), and vcod's own default is 1. With
  downloads off it logs the missing paks and loads the map if it resolves.
- The search path follows `fs_game`, registered `""` and write-protected
  (`CVAR_INIT`) as on retail. At the gamestate the forced value layers
  `<game_dir>/<fs_game>` over the base directory (`game_dir::Home::search`),
  before the download check. A value is one folder or more (`mods/x`), each
  part a plain name; any other loads no mod. Downloads land in either
  directory and never overwrite a file. A disconnect leaves the cvar, so
  the server's mod stays, as on retail; only the pure list is dropped.
- Paks match by checksum, with retail's `<name>.%08x.pk3` name when a
  same-named pak is in the way, and a pure server's `sv_paks` limits the
  search path (`cod11-server-handshake.md`, "Pak checksums and pure
  servers"). That name sorts under the old pak's, so on an unpure path
  retail reads the old one. INFERRED (from the sort). vcod keeps the one
  `sv_referencedPaks` lists (`pk3::ServerPaks`).
- A server's `fs_game` rebuilds the front end off the new search path at
  the gamestate, so Esc in that game opens the mod's menus, and the mod's
  `ui_mp/menus.txt` decides which files load.
- Retail's search path keeps a downloaded pak from then on, so its
  `ui_mp/main.menu` and `default_mp.cfg` replace the stock ones on every later
  start. INFERRED (from the sort above). vcod reads the list menus, what
  `exec` runs and, with no game up, every 2D image past such paks
  (`pk3::sent`, `Pk3Fs::trusted`), unless the server's `fs_game` or
  `sv_referencedPaks` names them.
- Script menus run the front end's precompiler (section 24: `#include` off
  the search path, `#define`s with or without parameters, conditionals),
  so `visible MENU_TRUE` and `#define`d responses resolve.

## 17. The Mods menu

Sources: `ui_mp/mods.menu` and `ui_mp/main.menu` in `pak0.pk3`,
`ui_mp_x86.dll` 1.1 (base `0x40000000`), `CoDMP.exe` 1.1.

### 17.1 The menu

- `mods.menu` defines `mods_menu`: `onOpen { hide grpfinish; hide accept;
  uiScript loadMods }`, `onEsc { close mods_menu; open main }`, a list box
  `modlist` (`feeder FEEDER_MODS`, 9 in `menudef.h`; `elementheight 20`;
  `action { show accept }`; `doubleClick { play "mouse_click"; uiScript
  RunMod }`) and a hidden `@MENU_LAUNCH` button `accept` running `uiScript
  RunMod`. VERIFIED (asset).
- `main.menu`'s `@MENU_MODS` button runs `open mods_menu; close
  options_multi` with no `cvarTest`, so it shows in a game too. VERIFIED
  (asset).
- `UI_RunMenuScript` (`0x4000a4a0`): `LoadMods` (`0x4000ab0a`) calls
  `UI_LoadMods` (`0x40009e10`); `RunMod` (`0x4000ab6a`) sets `fs_game` to
  the selected entry's directory and appends `vid_restart;`; `Quake3`
  (`0x4000abca`) sets `fs_game` to `""` and appends `vid_restart;`. No stock
  menu calls `Quake3`. VERIFIED (asm).
- `UI_LoadMods` asks `trap_FS_GetFileList("$modlist", "", buf, 0x800)` and
  keeps at most 64 `name\0description\0` pairs. The feeder shows the
  description when non-empty, else the directory. VERIFIED (asm).

### 17.2 The engine

- `FS_GetModList` (`0x43b030`, reached through `$modlist` at `0x5644d8`)
  lists the subdirectories of `fs_basepath` and `fs_cdpath`, deduplicated,
  except `main` and `.`, that hold at least one `.pk3` in the base, CD or
  home path. The description is the first 48 bytes of
  `<dir>/description.txt`, else the directory name. VERIFIED (strings, the
  `fread` size). INFERRED (the loop).
- `fs_game` is `CVAR_SYSTEMINFO | CVAR_INIT` (0x18) everywhere it is
  registered. A console `set` refuses it (`%s is write protected.`); the
  UI's `trap_Cvar_Set` and `CL_SystemInfoChanged` pass `force`. VERIFIED
  (asm).
- `vid_restart` (`CL_Vid_Restart_f`, `0x40fbe0`) refuses with `Listen
  server cannot video restart.` while a local server runs. Otherwise it
  shuts down the cgame and UI, restarts the filesystem when `fs_game`
  changed (`FS_Restart` `0x42d2b0`, which reads `default_mp.cfg` off the
  new path and, unless the game is the last one it ran, `config_mp.cfg`),
  restarts the renderer and reloads the UI (`CL_InitUI` `0x418f10`).
  VERIFIED (strings, calls). So the menus come off the mod's paks.
  INFERRED (the order's effect).
- `FS_Startup` adds `main`, then `fs_game`, the later directory searched
  first, so a mod's `ui_mp/*.menu` replaces the stock file by name. A mod's
  `ui_mp_x86.dll` inside a pk3 is written out beside it and loaded
  (`Sys_LoadDll` `0x4633a0`). INFERRED (structure).
- A remote connect reloads the UI too: `CL_DownloadsComplete` (`0x40ffb0`)
  shuts it down and restarts it with the hunk users. INFERRED (calls).
- In a game `vid_restart` keeps the connection. With no local server it
  restarts the filesystem when `fs_game` was modified or the checksum feed
  changed (`FS_Restart` at `0x40fd66`, so a pure server's list still
  applies), reloads the UI, and when the state is past challenging and not
  7 or 8 (`0x40fda5`..`0x40fdaf`) runs `CL_InitCGame` (`0x4049c0`) and
  `CL_SendPureChecksums` (`0x40fac0`). VERIFIED (calls). INFERRED (the
  state numbering, CoD's own). So a mod switch from the in-game main menu
  reloads the menus and the cgame's assets under the new mod and re-sends
  `cp`; a pure server that does not list the mod's paks keeps them off the
  search path.
- Before the restart `vid_restart` clears the hunk (`Hunk_Clear`
  `0x432090`, `Hunk_Clear: reset the hunk ok`). `CL_InitCGame` builds
  `maps/mp/%s.bsp` off the serverinfo's map and calls the cgame's `CG_Init`
  (`0x30022f90` in `cgame_mp_x86.dll`), which loads the `collision map`
  (syscall 0x1f), then the world (syscall 0x2c) under their `LOADING... %s`
  lines, and parses configstring 7's weapons again (`0x3000ef10`). VERIFIED
  (strings, calls).
- `CM_LoadMap` (`0x419c90`, `CM_LoadMap( %s, %i )`) reuses the loaded map
  for a client load only while a local server runs (the cvar `vid_restart`
  refuses on). VERIFIED (asm). Otherwise it zeroes the collision state
  (0xa15c bytes) and rereads the file through `0x42a8b0`, a `(name,
  &buffer) -> length` read off the search path. INFERRED (its shape). So an
  in-game mod switch reads the map off the mod's paks, and a mod shipping
  its own `maps/mp/<map>.bsp` replaces the stock geometry and collision.
  INFERRED (the two together).

### 17.3 A mod switch during a download

- `CL_Vid_Restart_f` holds no download test. With no listen server it
  stops the sound, shuts the cgame, UI and renderer down, sends `vdr`
  (the server's `0x454d60` only zeroes the client's `+0x528ac`), clears
  the pak references (`0x42d170`) and the hunk, runs `FS_Restart` when
  `fs_game` (`0x16318a8`) was modified or the checksum feed moved, then
  the language check, `cl_paused 0`, `CL_InitRef` (`0x411920`) and
  `CL_StartHunkUsers`. VERIFIED (calls). `CL_InitCGame` and
  `CL_SendPureChecksums` need the state above 3 and not 7 or 8. VERIFIED
  (asm). A download runs in state 3 (`CL_DownloadsComplete` sets 4).
  INFERRED.
- `FS_Shutdown` (`0x42ccd0`) closes a handle only when its `+0x10` is
  set, which `FS_SV_FOpenFileWrite` (`0x43a7e0`) never sets, and only
  `0x40efe0`, `0x416486` and `0x41652f` write `clc.download`
  (`0x15ee9a8`). VERIFIED. So a Mods pick mid-download restarts the search
  path and the menus, starts no cgame, and the file keeps downloading,
  blocks written (`FS_Write` `0x42a560`) and acked with `nextdl`; at its
  end (`0x416516`, close and rename) `CL_DownloadsComplete` runs a second
  `FS_Restart` on whatever `fs_game` holds then. INFERRED.

### 17.4 The cgame restart

- `CL_Vid_Restart_f` (`0x40fbe0`), while a cgame runs (`0x1617348`), calls
  its export `0x11` to save state into the hunk before the restart and,
  after `CL_InitCGame`, export `0x12` (`0x404fb0`) to hand it back.
  VERIFIED (calls). The cgames answer 0 and save nothing. VERIFIED (calls
  and switches):

  | version | engine | exports | cgame `vmMain` |
  |---|---|---|---|
  | 1.1 | `0x40fbe0` | `0x11`, `0x12` | `0x300203b0` |
  | 1.5 | `CoDMP.exe` `0x4107f0` | `0x12`, `0x13` | `0x30021650` |
  | UO | `CoDUOMP.exe` `0x411560` | `0x13`, `0x14` | `0x3002af00` |

  So on all three nothing of the old cgame carries over. INFERRED.
- `CL_ShutdownCGame` (`0x401a20`, called twice by the restart)
  `FreeLibrary`s the cgame and zeroes its VM slot. `CL_InitCGame`
  (`0x4049c0`) loads it again and calls `CG_Init` (export 0) with
  `0x15de99c`, `0x15de9a4` and `0x15ce860`. VERIFIED (calls). Those are the
  current server message number, command sequence and client number, as
  Q3's `CL_InitCGame` passes. INFERRED. A freshly loaded DLL starts from
  its image, so all cgame state starts over: the chat ring (cod11-chat.md
  3.2), the kick and landing dip, the prediction and its error, every
  entity's state (the first snapshot resets it as a load's does), and the
  weapon selection. INFERRED (the module reload).
- `CG_Init` parses configstring 7's weapons as the configstring stands
  then, not as the gamestate sent it. INFERRED (the parse at `0x3000ef10`
  runs under `CG_Init`, and `CG_ConfigStringModified` has no case for 7).
- The restart opens with `0x44fa40(1)`, which ends every 2D and 3D sample
  and closes every stream: flags 2, 4 and 8 keep the music slot, the
  ambient slots or the samples, and 1 sets none. VERIFIED (decompilation).
  `CG_Init` starts the ambient again (cod11-sound-system.md,
  `snd_restart`). INFERRED. `snd_restart` restores its saved streams after
  the restart (`0x40fea7`), so they outlive this stop. VERIFIED (calls).
- The stop runs whether or not a game is up: the call sits after the
  listen server refusal and the save block, unconditional, so a
  `vid_restart` from the main menu ends its music and clicks too, before
  the reloaded UI reopens the main menu. VERIFIED (decompilation). 1.5's
  restart calls `0x452c50(1)` and UO's `0x454dd0(1)` at the same spot.
  VERIFIED (calls). That they are the same stop is INFERRED by position.
- `CL_InitCGame` and `CL_SendPureChecksums` run only past `CA_LOADING`
  (`0x40fda5`), so a `vid_restart` during a load restarts no cgame.
  VERIFIED (asm). 1.5 (`0x404ab0`, `0x4106d0`) and UO (`0x405310`,
  `0x411450`) keep the same tail; `0x404ab0` and `0x405310` carry
  `maps/mp/%s.bsp` and `CL_InitCGame: %5.2f seconds`. VERIFIED (calls,
  strings).

### 17.5 A map change reloads the cgame

- Every gamestate goes through the same reload. VERIFIED (calls):
  `CL_ParseGamestate` (`0x416050`) ends in `CL_InitDownloads` (`0x410240`),
  which reaches `CL_DownloadsComplete` (`0x40ffb0`) once downloads are
  done. That sets state 4 and, with no local server (the cvar at
  `0x163a23c` that `vid_restart`'s listen check reads), calls `0x40ee30`:
  `CL_ShutdownCGame` (`0x401a20`), the UI shutdown (`0x418e30`, the
  `FreeLibrary` of the UI module at `0x161747c`) and the renderer's
  shutdown with 0; then `0x432140`, which runs both shutdowns again,
  `0x457970`, `0x404fe0`, `Hunk_Clear` (`0x432090`) and `0x460420`; then
  `CL_InitCGame` (`0x4049c0`), `CL_SendPureChecksums` (`0x40fac0`) and
  three packets (`0x40ba50`). With a local server and a cgame already up it
  returns before `CL_InitCGame`. VERIFIED (the branch on `0x1617348`). This
  is Q3's `CL_DownloadsComplete` with `CL_FlushMemory` inlined. INFERRED.
- 1.5's `CL_DownloadsComplete` (`CoDMP.exe` `0x410bc0`: `0x40fb00`, whose
  first call is the cgame shutdown `0x401b70`, `0x434320`, then
  `CL_InitCGame` `0x404ab0`) and UO's (`CoDUOMP.exe` `0x411940`:
  `0x4104a0`, first call `0x401b70`, `0x435d20`, then `0x405310`) have the
  same shape. VERIFIED (calls; `0x401b70` `FreeLibrary`s the module at
  `0x18e2a28` on 1.5 and `0x4e19990` on UO).
- So a map change starts the cgame over as a `vid_restart` does. `CG_Init`
  takes the current command sequence (`0x15de9a4`), so commands parsed
  while the map loaded, a chat line among them, never reach the new cgame.
  INFERRED (Q3's `CL_InitCGame` passes it, and the cgame starts its command
  walk there). A `map_restart` sends no gamestate (cod11-map-cycle.md
  section 4) and reloads nothing.

### 17.6 A disconnect frees the cgame

- `0x4358a0`, the error handler's arm for codes 1, 2, 3 and 5 (a
  `disconnect`, a drop, a server `error`), calls `CL_Disconnect(1)`
  (`0x40ef90`), `CL_ShutdownCGame` (`0x401a20`), the UI shutdown
  (`0x418e30`) and the renderer's shutdown with 0, then `SV_Shutdown`
  (`0x459600`), both shutdowns again, `0x457970`, `0x404fe0`, `Hunk_Clear`
  (`0x432090`), `0x460420` and `CL_StartHunkUsers` (`0x4115c0`). VERIFIED
  (calls). So leaving a server unloads the cgame and its chat ring, as a
  map change does. INFERRED (the module unload).
- `0x4358a0` is shared: the error handler `0x435910` reaches it for codes
  1 to 5. VERIFIED. 1.5's is `0x437cf0` (handler `0x437d60`): `0x40fc80(1)`,
  `0x401b70`, `0x41ad20`, the renderer's `[0x148baa0](0)`, two flags
  cleared (`0x15b8bb4`, `0x15b8bac`), `0x45ddd0`, `0x401b70`, `0x41ad20`,
  `0x45bef0`, `0x4054a0`, `0x434270`, `0x465710`, then `0x412ac0`. UO's is
  `0x439da0` (handler `0x439e10`): `0x4109f0(1)`, `0x401b70`, `0x41c230`,
  `[0x49580a0](0)`, `0x4ad3e74`, `0x4ad3e6c`, `0x4609a0`, `0x401b70`,
  `0x41c230`, `0x45ea60`, `0x405d10`, `0x435c70`, `0x4687f0`, then
  `0x413c30`. The handlers' branches for each code match 1.1's. VERIFIED
  (calls). That each call is 1.1's counterpart in the same place is
  INFERRED.

### 17.7 `snd_restart` with no game up

- `snd_restart`'s body (`0x40fe0c`) saves the streams (`0x4510f0`), shuts
  the sound system down and starts it (`0x450130`, `0x44fe60`), runs
  `CL_Vid_Restart_f`, then restores the streams (`0x451330`). VERIFIED
  (calls). The restart's UI shutdown clears `KEYCATCH_UI` (bit 2 of
  `0x155f2c4`, `0x418e30`'s first store). VERIFIED (the store).
- The client frame's check at `0x411280`: with no `0x155f2c8` pending,
  state 0, no `KEYCATCH_UI` and no local server, it calls
  `S_StopAllSounds(0)` (`0x44fa40`, which closes every stream), then UI
  export 7 with 1, `UI_SetActiveMenu(UIMENU_MAIN)`. VERIFIED (decompile).
  This is Q3's `CL_Frame` check. INFERRED.
- 1.5's `CL_Frame` (`0x412710`, check at `0x412767`) and UO's (`0x413870`,
  at `0x4138c4`) make the same check: a pending flag (`0x15b8aa8`,
  `0x4ad3d68`) clears and sends UI export 7 with 3, else state 0
  (`0x15b8aa0`, `0x4ad3d60`), no `KEYCATCH_UI` and `com_sv_running` 0
  (`0x191191c`, `0x4927ed4`) stop the sound (`0x452c50`, `0x454dd0`) and
  send export 7 with 1 (`VM_Call` `0x465770`, `0x468890`). VERIFIED. Both
  run two steps ahead of it that 1.1 has not: in state 6 a non-empty
  `cl_executeString` runs and is set to `""`, then the team colour update
  (1.5 `0x405440`, reading `g_TeamColor_Allies` and `_Axis`). VERIFIED.
- So from the main menu the restored streams live until the next frame,
  which stops them and opens the main menu, whose `onOpen` restarts its
  music from the top. INFERRED (the order of the two; no code read between
  them sets bit 2 again). vcod's `enter_menu` stops every sound
  (`AudioSystem::on_gamestate("menu")`) before opening the main menu, so it
  ends the same way, a frame earlier.

### 17.8 Alt+Enter's release

- The window procedure sends `WM_SYSKEYUP` (0x105) through the byte table
  at `0x467050` (index 0) and the jump table at `0x467040` (entry 0) to
  `0x466f1c`, the `WM_KEYUP` (0x101) arm, which maps the key (`0x466b70`)
  and queues a key up (`0x463580` with 1, the key, 0). VERIFIED (the
  tables' bytes, asm). Only the down at `0x466e52` is swallowed.
- `CL_KeyEvent` (`0x40dc30`) runs a key up whatever `keys[key].down` says:
  the `-` half of a `+` bind, then with `KEYCATCH_UI` the UI's key event
  (export 3) with down 0. VERIFIED (decompile). So the Enter's release
  reaches the menu on retail too, and vcod's `Ui::key_up`
  (`Menu_HandleKey`'s focus pass at the cursor) matches.

### 17.9 vcod

- `mods_menu` opens from the stock button, lists
  `vcod_common::pk3::mod_list` (the install's directories other than `main`
  and `--mod-dir` with a pk3, sorted by name, at most 64) and draws each
  row's description or name. A click selects and shows Launch; Launch or a
  double click switches.
- The switch sets `fs_game`, reopens the search path with the mod over the
  base directory, rebuilds the front end off it and opens the new main
  menu, as `vid_restart` brings retail's back.
- In a game the switch keeps the connection: the search path reopens under
  the server's pure list; shaders, HUD, sounds, effects and viewmodels
  reload; the front end is rebuilt closed and the game has the mouse again;
  a live map sends `cp` again. The map is reread off the new search path
  (`reread_live_map`): world, collision, ambient and configstring 7's
  weapons, with a fresh entity scene and the first snapshot's resets, as
  the restarted cgame's. A `vid_restart` with the mod unchanged keeps the
  loaded map. The next gamestate restores a server's own `fs_game`.
- Every `vid_restart` in a live game, the Mods switch's included, restarts
  the cgame half (`App::restart_cgame`, `restart_live_cgame`): the live
  state starts fresh over the kept collision map and `cl.serverTime`;
  configstring 7 is parsed again; the view (`OnlineView::restart_cgame`:
  kick, landing, quake, shellshock; the `cg_shellshock` file the cvars hold
  stays), the selection, the prediction, the HUD (`Hud::restart_cgame`:
  message windows, chat, scoreboard, kill icons, vote and timeout lines),
  the effects and the marks start over; every sound stops and the ambient
  restarts from the top (not after `snd_restart`, whose restored streams
  play on); `cp` goes out again. Before the game is live nothing restarts.
- Leaving a server drops the chat ring with the rest of the HUD's game
  state (`leave_server_hud`), as retail's disconnect frees the cgame.
- A map load runs the same reset (`fresh_cgame`) once the new map is up,
  where `CL_DownloadsComplete` loads the cgame: chat ring, view and
  prediction start over and lines received during the load are dropped.
  The gamestate parse keeps the chat, so the loading screen still shows it.
- Every `vid_restart` but `snd_restart`'s stops every sound first, game up
  or not (the Mods pick's included); the offline viewer keeps its ambient.
- The pick forces `fs_game`, as `RunMod`'s `trap_Cvar_Set` does. A server
  naming no `fs_game` keeps the cvar; one naming another replaces it, and
  leaving keeps the server's until the Mods menu or another server names
  one.
- While the server Dedicated No started runs, a pick prints `Listen server
  cannot video restart.` and only records the mod, as `RunMod`'s `fs_game`
  set before the refused `vid_restart`. Leaving the game, or the next
  `vid_restart` with no game up, switches to it.
- vcod has no UI DLL, so a mod's `ui_mp_x86.dll` does nothing; only its
  menu files count.

## 18. Start New Server (`ui_mp/createserver.menu`)

### 18.1 The menus

- `createserver.menu` holds three menuDefs: `createserver` (full screen,
  the backdrop), `createserver_op` (server settings, Back, the Game Type
  Settings / Server Settings toggle, Start) and `createserver_maps` (map
  preview and map list). `createserver`'s `onOpen` runs `uiScript
  loadArenas`, opens `createserver_op`, then `createserver_maps`; its
  `onClose` closes both. The five `ui_mp/settings_<gametype>.menu` files
  hold each game type's page. VERIFIED (the files in `pak0.pk3`).
- Server settings (VERIFIED, the files):

  | label | item | cvar |
  |---|---|---|
  | Game Type | owner draw `UI_NETGAMETYPE` (245) | |
  | Server Name | edit field, 32 chars | `sv_hostname` |
  | Dedicated | multi: No 0, LAN 1, Internet 2 | `ui_dedicated` |
  | Pure Server | yes/no | `sv_pure` |
  | Maximum Players, Minimum Ping, Maximum Ping, Maximum Rate | `ITEM_TYPE_NUMERICFIELD` (9) | `sv_maxclients`, `sv_minping`, `sv_maxping`, `sv_maxrate` |
  | Password | edit field | `g_password` |

  The game type pages edit `scr_<gt>_scorelimit`, `scr_<gt>_timelimit`
  (for `sd` / `re` also the round limit, round length and grace period),
  `scr_drawfriend`, `scr_friendlyfire`, `scr_forcerespawn`, `g_allowvote`,
  `scr_allow_panzerfaust`, `scr_re_showcarrier`, and a
  `ui_allow_sniperrifles` shadow whose actions `setcvar` the three
  `scr_allow_*sniper*` / `scr_allow_springfield` cvars.
- Game Type Settings runs `openForGameType "settings_%s"`, Server Settings
  `closeForGameType "settings_%s"`; both buttons carry `cvar
  "ui_netGametypeName"`. VERIFIED (the file). The handlers (`0x40010770`,
  `0x400107f0`, names at `0x4002dca0` / `0x4002dc8c`, table at
  `0x40036068`) read the item's cvar (`item+0x114`) through the cvar string
  import, `va` it into the argument and open / close that menu
  (`0x400134b0` / `0x40010640`). VERIFIED (asm).
- `origin x y` adds to the rect parsed so far; a later `rect` replaces the
  whole rect. The game type item puts `origin` before `rect 10 158` and
  lands at 10 158; the fields after it put `origin 20 8` after `rect -10
  165` and stack 15 apart from 173. INFERRED from RTCW's `ItemParse_origin`
  and the stock layout it produces.

### 18.2 The game type and map lists

- The game type list is `UI_LoadGameTypes`' second list (section 6, "The
  game type filter"): the same scripts without `All`. vcod reads both off
  `vcod_common::ui_menu::game_types`.
- `UI_LoadArenas` (`0x40007400`) reads every `.arena` under `mp`
  (`0x4002fa38` `mp`, `0x4002fa30` `.arena`), each whole (over 8191 bytes
  refused, `0x400072f0`), parsed as `{ key value }` blocks into one info
  list of at most 64 (`0x40007170`, "Max infos exceeded"). Per info: `map`,
  `longname`, `levelshots/<map>`, and a game type bit mask from the words
  of `gametype` matched against the list with `Q_stricmp`; a missing or
  empty `gametype` sets every bit. VERIFIED (decompile). The stock list is
  `mp/CoDmaps.arena` in `pak4.pk3`; `mp_chateau`'s entry leaves out `sd`.
  VERIFIED.
- `loadArenas` (handler `0x4000a98f`) runs `UI_LoadArenas`; `0x4000b510`
  (sets `ui_netGameType` and `ui_netGameTypeName` to the entry for
  `g_gametype`, untouched when none matches); `0x4000b5c0` (marks the maps
  whose mask has the current game type's bit); selects row 0 of
  `FEEDER_ALLMAPS` (4); then `0x4000b610` (picks the running server's map
  in state 6). VERIFIED (asm, decompile). The stock arena file lists eleven
  maps and the map list shows six rows, so it scrolls (section 19).
  VERIFIED (the files).
- `UI_NETGAMETYPE`'s paint (`0x40008820`) draws the localized display name
  of entry `ui_netGametype` (vmCvar `0x401c3620`, integer `0x401c362c`),
  `EXE_ALL` when empty; an index past the count resets to 0. VERIFIED
  (decompile). Its key handler (`0x40009a60`) steps forward on `K_MOUSE1`
  (200), Enter and 0xbf, back on `K_MOUSE2` (201), wrapping, then sets
  `ui_netGameType`, `ui_netGameTypeName` (the short name) and
  `ui_currentNetMap` "0", re-marks the maps and selects row 0. VERIFIED
  (decompile).
- `FEEDER_ALLMAPS` rows are the marked maps' `longname`s in load order
  (`0x4000c6c0` returns the n-th marked info's `longname`). A selection
  (`0x4000cc40`) sets `ui_mapIndex` and `ui_currentNetMap` to the info's
  index. VERIFIED (decompile).
- Cvars, rows `{vmCvar, name, default, flags}` in the table at
  `0x40036c28`..: `ui_dedicated` "0" flags 1, `ui_netGametype` "0" flags
  1, `ui_netGametypeName` "" flags 1. VERIFIED. CoDMP.exe registers the
  server's cvars in the client too (`0x459130`): `g_gametype` "dm" (0x24),
  `sv_hostname` "CoDHost" (5), `sv_maxclients` "20" (0x24), `sv_maxRate`,
  `sv_minPing`, `sv_maxPing` "0" (5), `sv_pure` "1" (0xc). VERIFIED
  (decompile, strings at `0x55dda8`, `0x5667b0`, `0x56871c`, `0x5685e4`).

### 18.3 `uiScript StartServer` (`0x4000a62b`)

- Sets `cg_thirdPerson` (`0x4002f380`) to "0", `dedicated` (`0x4002ecb8`)
  to `ui_dedicated`'s integer (`0x401eed0c`) clamped to 0..2
  (`0x40005840`), `g_gametype` to the selected game type's short name, and
  appends `wait ; wait ; map %s\n` (`0x4002eca0`) with the map of the info
  `ui_currentNetMap` selects. VERIFIED (asm). The menus already set
  everything else the server reads (`sv_hostname`, `scr_*`) in the shared
  console. The Start button's script closes `createserver`, `joinserver`
  and `multi_menu` first. VERIFIED (the file).

### 18.4 vcod

- Retail first. `dedicated` is registered latched (flags 0x20) by
  `Com_Init` (`0x4375c0`). `Com_Frame` (`0x437f40`) applies a latched
  change at the top of its next frame: non-zero runs `CL_Shutdown`
  (`0x4127f0`, "----- CL_Shutdown -----") and shows the dedicated console
  window; zero while a non-dedicated game runs prints "cannot become
  non-dedicated, since a non-dedicated game is already running" and puts
  the old value back. The client frame (`0x411280`) runs only while
  `dedicated` is 0. VERIFIED (decompile). StartServer's `wait ; wait`
  gives that frame room, so retail's Dedicated LAN and Internet turn the
  game into a dedicated server in the same process that the player does
  not join; Dedicated No is an in-process listen server the player joins
  over loopback. INFERRED (the order).
- vcod has no listen server, on purpose: the server is always a separate
  `vcod-server` process. `StartServer` launches it from the running
  `vcod`'s directory with: the map; `--gametype`; `--game-dir` /
  `--mod-dir` as the client has them; `--set fs_game=<dir>` for the Mods
  menu's choice (retail's in-process server shares the client's
  `fs_game`); `--set dedicated=<1..2>` (No runs as 1, so no heartbeat);
  `--hostname` and `--max-clients` from `sv_hostname` and `sv_maxclients`;
  `--set name=value` for every other cvar the `createserver_op` and
  `settings_*` items edit or `setcvar` (`ui_` shadows left out, empty
  values skipped). The port is the first free one from 28960. Output goes
  to `vcod-server.log` in the mod folder (`main/`, UO `uo/`). A missing binary or failed
  start shows the error popup.
- Dedicated LAN and Internet: the client stays in the front end (retail's
  window turns into the dedicated console). The child runs until the
  client exits or starts another; vcod kills it then.
- Dedicated No: the client sends the child a `getinfo` every 250 ms and
  connects to `127.0.0.1:<port>` as `connect` does once an `infoResponse`
  comes back. If the child exits first, or 60 s pass, the error popup names
  the status and the log. The host is an ordinary client: it takes the
  first free public slot and needs `g_password` like anyone, where
  retail's loopback client is exempt (handshake doc, "`g_password`").
- Dedicated No's child is killed when the client exits, starts another,
  connects elsewhere or disconnects. The last matches retail:
  `CL_Disconnect_f` (`0x40f5f0`) raises `Com_Error(3,
  "EXE_DISCONNECTED_FROM_SERVER")`, and the frame's error handler
  (`0x435910`) sends codes 1, 2, 3 and 5 alike through `0x4358a0`, which
  runs `CL_Disconnect` (`0x40ef90`), then `SV_Shutdown` (`0x459600`, "-----
  Server Shutdown -----"). VERIFIED (decompile). A connection that fails
  after the child died names the exit status and the log in the popup.
- `cg_thirdPerson` is not set (vcod has none). The map preview
  (`UI_STARTMAPCINEMATIC`, 255) draws the selected map's
  `levelshots/<map>` as the browser's preview does (section 6), as
  retail's does (18.4.1). A left click steps the game type forward, a
  right click back, as `0x40009a60` does. The map list has retail's scroll
  bar and keys (section 19); the wheel scrolls it (vcod's own, section 19).
- A game type page's `onEsc` (`open main; close createserver`) leaves any
  page but `settings_dm` open under `main`, since `createserver`'s
  `onClose` names only that one. vcod draws open menus in open order from
  the topmost full-screen one (`Ui::painted`, 18.4.1), so the page stays
  hidden until it opens again; its items still take the mouse under
  `main`, as retail's do (section 20, "Which menu takes the mouse").
- `vcod-server` takes `--set fs_game=<dir>` as retail takes `+set
  fs_game`: the directory's paks go over the base's, the systeminfo
  carries `fs_game` after `bg_fallDamageMinHeight`, and `getinfo` adds
  `game` after `pure`. A retail 1.1d server with `+set fs_game mymod` and
  one pak in `mymod/` answered the same `getinfo` and sent the same
  systeminfo, byte for byte, as `vcod-server` with the same mod and
  `sv_pure 1` (2026-10-11). VERIFIED (live). Retail loaded its game module
  from `<fs_homepath>/mymod/` (`Sys_LoadDll` in its log). VERIFIED (live).
- A numeric field takes digits only; any other character ends its edit
  (20.5.1). VERIFIED (asm).

#### 18.4.1 Paint order and the map preview

Sources: `ui_mp_x86.dll` 1.1, 1.5 and `uo_ui_mp_x86.dll`, read with
`objdump` (2026-11-23).

- `Menu_PaintAll` (1.1 `0x400189b0`, from `UI_Refresh` `0x40007ba5`) runs
  the capture function, then paints every loaded menu (array `0x401f0700`,
  `0x70c` bytes each) that is not on the stack (`0x40010530` walks the
  stack `0x4020d300`, count `0x401bf404`) in load order, through
  `Menu_Paint` (`0x40016cf0`), which skips one without the visible flag
  (`+0x48 & 4`) (`0x400189c8`..`0x400189fe`). Then it walks the stack from
  the top for the first menu with `fullscreen` (`+0xbc`) set, visible or
  not, and paints the stack from there up in stack order
  (`0x40018a00`..`0x40018a46`). VERIFIED (asm). 1.5 is the same code
  (`0x400197a8`..`0x40019826`, stack `0x40220320`), and UO's has
  `Menu_Paint` inlined in both loops (`0x4001caf8`..`0x4001cc4a`, stack
  `0x401f9220`, the same `+0xbc` scan at `0x4001cc60`). VERIFIED (asm).
- So a menu under the topmost fullscreen one paints nothing, and the
  stack paints in its own order, not Q3's load order. INFERRED (the
  combination). The first loop paints a menu only
  when its file sets it visible and it was never opened or closed: no
  stock 1.1 UI menu does (`hud.menu`'s are the cgame's). VERIFIED (pak0).
  vcod has no such menus and paints only the stack (`Ui::painted`), for
  CoD2 too, whose `Menu_PaintAll` is the same (cod2-fonts-menus.md 4.2).
- `UI_OwnerDraw` (`0x400094a0`) moves the rect by the text offsets and
  switches on `ownerDraw - 200` (bytes `0x40009740`, targets
  `0x40009700`): 255 (`UI_STARTMAPCINEMATIC`) reaches `0x400095e3`, which
  calls `0x40008aa0` for the net list. That resets a `ui_currentNetMap`
  (`0x401c28ac`) under 0 or past the map count (`0x401e4610`, `jle`, so
  the count itself passes) to 0 and sets the cvar `"0"`, then draws the
  map's levelshot (registered once into `+0x90` of its `0xa4`-byte record
  from the name at `+0x0c`) over the rect, or `menu/art/unknownmap`
  without one (`0x400089e0`..`0x40008a9e`). VERIFIED (asm). That the
  selection is `ui_currentNetMap` is INFERRED (Q3's `UI_FeederSelection`);
  vcod draws the selected row's map (`Ui::start_map_preview`).

### 18.5 What the rows show before a player sets them

- Retail's client runs `default_mp.cfg` ahead of its config, so the pages show
  that file's values: killcam 1 on 1.5 and UO, `scr_drawfriend` and
  `scr_friendlyfire` 1 on UO alone, every game type's limits, UO's
  `scr_allow_*`. VERIFIED (the paks, and shots of a retail client with no
  config). The rest is registered: `g_allowvote` 1 in the UI's cvar table on
  1.1, and on UO with `g_allowVoteMapRestart`, `MapRotate`, `TypeMap`, `Map`
  and `GameType` 1, the kick and ban kinds 0. VERIFIED (the tables).
- 1.5's UI and executable name no `g_allowvote*` cvar; its game module
  registers them at the first level. VERIFIED (the strings). So a fresh 1.5
  client shows its vote rows as No.
- 1.5's and UO's `createserver` copies the game type, kick and ban votes into
  `ui_allow_vote_*` in `onOpen` and back in `onClose`, both with
  `execOnCvarIntValue`, which reads an unset cvar as 0. VERIFIED (the files).
  A fresh 1.5 client therefore shows Allow Vote Game Type as No, where UO's
  shows Yes. VERIFIED (retail shots). When the page closes 1.5 sets
  `g_allowvotegametype` and `g_allowvotetypemap` to 0, against the module's 1.
  INFERRED (the script).
- The `onOpen` line is `exec "set ui_allow_vote_gametype 1\n"`. The script
  reader turns `\n`, `\r`, `\t`, `\"`, `\\` and the C escapes in a quoted
  string into the character (CoDMP.exe 0x4425c0). VERIFIED (decompile). vcod
  does it for the five named.
- CoD2's `default_mp.cfg` sets `g_gametype random`, which no list entry
  matches, so its page starts on the first game type (`tdm`); it also sets
  killcam, forced respawn and friendly indicators to 1. `SV_Init` (Mac
  0x141d62) names the server `CoD2Host`, `UI_Init` (0x1506ba) registers
  `g_allowvote` 1. VERIFIED (the iwd, the decompile, a retail shot).
- vcod reads the same file and the registered votes as the pages' defaults
  (`create::server_defaults`), under the console's cvars. They are not
  cvars: `vcod-server` runs `default_mp.cfg` too, so Start passes only what
  somebody set. 1.5's vote rows show the module's values, not retail's No.

## 19. List boxes

Sources: `ui_mp_x86.dll` 1.1. Function names are RTCW's, matched by shape.

### 19.1 The scroll bar

- `Item_ListBox_Paint` (`0x400159b0`) draws a vertical list's bar on every
  list box, with no flag to turn it off: the up arrow at `x + w - 17`, `y +
  1`, 16 square; the bar 16 wide and `h - 31` tall from 15 below that; the
  down arrow at the bar's foot less 1; then the thumb at
  `Item_ListBox_ThumbDrawPosition`, kept 17 above the down arrow.
  `AssetCache` (`0x400077f0`) registers `ui/assets/scrollbar_arrow_up_a.tga`,
  `scrollbar.tga`, `scrollbar_arrow_dwn_a.tga` and `scrollbar_thumb.tga`
  into the display context at `0x1e2c4`, `0x1e2d4`, `0x1e2c8`, `0x1e2d8`.
  VERIFIED (asm, the float table at `0x4002ff70`).
- `Item_ListBox_MaxScroll` (`0x400115a0`): row count less `h /
  elementHeight` (truncated) plus 1, at least 0, so the last first row
  shows an empty row under the last. `Item_ListBox_ThumbPosition`
  (`0x400115f0`): `y + 17 + first * (h - 50) / max`, truncated, `y + 17`
  when `max` is 0. While the thumb is held `Item_ListBox_ThumbDrawPosition`
  (`0x400116a0`) draws it at the cursor less 8 inside its travel. VERIFIED
  (asm).
- `Item_ListBox_OverLB` (`0x40011840`) names the part under the cursor,
  each 16 wide at `x + w - 16`: up arrow (`0x800`), down arrow (`0x1000`),
  thumb (`0x2000`), bar above the thumb (`0x4000`), below it (`0x8000`).
  VERIFIED (asm).
- `Item_ListBox_HandleKey` (`0x40011da0`) acts only with the cursor inside
  the list and the item focused. VERIFIED (decompile):
  - `K_MOUSE1` or `K_MOUSE2`: an arrow moves the first row by one, the bar
    above or below the thumb by a page (`h / elementHeight`), clamped to 0
    and `MaxScroll`; a click on the thumb does nothing; anywhere else
    selects the row under the cursor (a second click inside 300 ms runs
    `doubleClick`).
  - Keys move the selection and keep it in view: up and down (`0x9a`,
    `0x9b`, keypad `0xb7`, `0xbd`) by one, Page Up and Page Down (`0xa4`,
    `0xa3`, keypad `0xb8`, `0xbe`) by a page, Home and End (`0xa5`,
    `0xa6`, keypad `0xb6`, `0xbc`) to the ends.
  - On a `notselectable` list (list box data `+0xe4`), as the server info's,
    the same keys move the first row: by one, by a page, to 0 and to
    `MaxScroll`.
- `Menu_HandleKey` (`0x400136b0`) sends the wheel (`0xcd`, `0xce`), with
  the down and up arrows and Tab, to the next and previous focus item
  (`0x40013240`, `0x40013160`) when the focused item's handler did not take
  the key. The list box handler takes neither, so the wheel never scrolls a
  list. VERIFIED (decompile).

### 19.2 The capture: held arrows and the thumb drag

- `Item_HandleKey` (`0x40013040`): with no capture item (`0x401bf3e8`), a
  press of `K_MOUSE1`..`K_MOUSE3` (200..202) runs `Item_StartCapture`
  (`0x40012dd0`) before the item's key handler. With one, any key event
  (the button's release included) clears the item, the function
  (`0x401bf3e0`) and its data (`0x401bf3e4`) and starts no new capture;
  the item's key handler still runs on a press. VERIFIED (decompile).
- `_UI_KeyEvent` (`0x4000d6f0`) hands every key event (press or release,
  keyboard, mouse button or wheel) to `Menu_HandleKey` (`0x400136b0`),
  which calls `Item_HandleKey` for the focused item. VERIFIED (decompile).
  `CL_KeyEvent` (CoDMP.exe `0x40dc30`) drops a key repeat unless the
  catcher holds the console (1) or message line (4) bit (`test 5`), so a
  repeat never reaches the UI. VERIFIED (decompile). `CL_CharEvent`
  (`0x40e200`) has no repeat test and hands the UI `key | 0x400`
  (`K_CHAR_FLAG`), so typed characters and Backspace (char 8, which
  `Item_TextField_HandleKey` deletes on) repeat in an edit field, while
  the arrows, Home, End and Del there do not. VERIFIED (decompile). So a
  keyboard key pressed or released during a held arrow ends the hold, as
  does the wheel or the other button; a key already held when the arrow
  was pressed does not, through its repeats. INFERRED (the combination).
- `Item_StartCapture` for a list box: over an arrow (`0x1800`) it fills the
  scroll info at `0x401be340` with `nextScrollTime = realTime + 500`,
  `nextAdjustTime = realTime + 150` (`0x96`), `adjustValue = 500`, the key
  and the item, and captures with `0x40012b20`. Over the thumb (`0x2000`)
  it stores the cursor as `xStart` / `yStart` and captures with
  `0x40012b90`. The page areas capture nothing. VERIFIED (asm). RTCW sets
  `nextAdjustTime` 500 on; 1.1 sets 150.
- The capture function runs once a frame at the head of the paint
  (`0x400189b0`). VERIFIED (decompile).
- `Scroll_ListBox_AutoFunc` (`0x40012b20`): when `realTime >
  nextScrollTime` it calls `Item_ListBox_HandleKey` with the stored key and
  force set and puts `nextScrollTime` `adjustValue` on; then when
  `realTime > nextAdjustTime` it puts that 150 on and takes 40 off
  `adjustValue` while it is over 20 (`cmp 0x14`, `add -0x28`). VERIFIED
  (asm). So a held arrow steps on the press, again past 500 ms (the gap is
  380 by then), and the gap shrinks to 20 ms about 1.8 s in. INFERRED (the
  arithmetic).
- `Menu_HandleMouseMove` (`0x40016b20`, from `Display_MouseMove`
  `0x40018b40`) skips the items' mouse handling while a capture item is
  set. VERIFIED (its `0x401bf3e8 == 0` test). So the part flags (`0x48`)
  stay as at the press, and the repeat steps that arrow wherever the cursor
  goes; force skips the cursor-inside test. INFERRED (the effect).
- `Scroll_ListBox_ThumbFunc` (`0x40012b90`), vertical: when the cursor's y
  differs from `yStart`, `startPos = ftol((cursorY - (y + 17) - 8) *
  MaxScroll / (h - 34 - 16))` clamped to 0..MaxScroll, and `yStart` takes
  the cursor (floats 17, 32, 2, 8, 16 at `0x4002ff70`, `0x4002ff78`,
  `0x4002feb8`, `0x4002fecc`, `0x4002ff74`). It then runs the same timed
  `HandleKey` as the arrows off the scroll info's stale times; with the
  flags frozen on the thumb that call returns at the `0x2000` test. VERIFIED
  (asm). This is RTCW's mapping with the same constants.

### 19.3 The wheel

- `Menu_HandleKey` (`0x400136b0`) runs `Menu_HandleMouseMove`
  (`0x40016b20`) at the cursor first, then the focused item's key handler,
  which takes neither `0xcd` nor `0xce`: only `Menu_HandleKey`'s own
  switch cases name them. `0xcd` (wheel down) goes with Tab, the down and
  right arrows to `Menu_SetNextCursorItem` (`0x40013240`); `0xce` (wheel
  up) with the up and left arrows to `Menu_SetPrevCursorItem`
  (`0x40013160`). VERIFIED (decompile).
- `Menu_SetNextCursorItem` walks the menu's `cursorItem` (`+0xc8`) up,
  wrapping once, and stops at the first item `Item_SetFocus` (`0x40011410`)
  takes; with `cursorItem` -1 it starts at 1. It then runs
  `Menu_HandleMouseMove` at the item's `rect.x + 1`, `rect.y + 1` (float
  1.0 at `0x4002feb4`), not at the cursor. VERIFIED (asm). `_Prev` walks
  down the same way, from `count - 2` when -1. VERIFIED (decompile).
- `Item_SetFocus` refuses an item with flag `0x10` (decoration) or `0x2`
  (already focused), one without `0x4` (visible), and one its show or
  enable cvar test hides. A text item (type 0) takes the focus only with
  the cursor in it; otherwise the old focus comes back, yet it answers 1
  and moves `cursorItem`. Any other type takes it with `Menu_ClearFocus`
  (`0x4000fe70`), its `onFocus` and the focus sound (`0x124`, else the
  display context's `0x1e2fc`, `itemFocusSound`, which stock `main.menu`
  comments out). VERIFIED (decompile).
- `Menu_HandleMouseMove` leaves (`0x40011cb0`, `mouseExit`) every item with
  the mouse-over bit (`0x1`) that does not hold the point, and enters
  (`0x40011b80`, `mouseEnter` once per entry) and focuses every visible
  item that holds it, last item first. VERIFIED (decompile).
- `Menu_HandleKey` runs `Menu_HandleMouseMove` at the cursor for every key
  event, press or release, first (the first call in `0x400136b0`); the
  switch that steps the focus runs only on a press (`param_3 != 0`). Tab
  (9), down (`0x9b`), right (`0x9d`), keypad down (`0xbd`) and wheel down
  go to `_Next`; up (`0x9a`), left (`0x9c`), keypad up (`0xb7`) and wheel
  up to `_Prev`. Shift does not reverse Tab. The menu's own key table
  (`+0xe8 + key * 4`, `execKey`) is tried first. VERIFIED (decompile).
- `Menu_HandleMouseMove` ends with `Menu_ClearFocus` when it focused
  nothing and a focused item was found that does not hold the point;
  `Menu_ClearFocus` leaves `cursorItem` alone. VERIFIED (decompile). That
  the point test reads the focused item's rect is INFERRED (the decompile
  lost the `this`). So a Tab press focuses and enters the next item, which
  stays focused while the key is down; the release takes the focus back to
  the item under the cursor or clears it, and with the cursor on no item
  the next press walks on from there. INFERRED (the combination).
- `Item_ListBox_HandleKey`'s vertical half takes up and down but not left
  or right (`0x9c`, `0xb9`, `0x9d`, `0xbb` are the horizontal half's), so
  left and right over a list step the focus. It takes its keys with an
  empty list too: nothing checks the row count first. Page Up and Page
  Down (`0xa4` / `0xb8`, `0xa3` / `0xbe`) move `cursorPos` by `h /
  elementHeight`, clamp it to the rows, pull `startPos` to keep it in view
  and run the feeder's selection (`+0x9c`); they never scroll without
  moving the selection. VERIFIED (decompile). The server list is a plain
  list box on `FEEDER_SERVERS`, so this is its Page Up / Down.
- `Item_TextField_HandleKey` (`0x40012690`) steps the focus itself on Tab,
  down and keypad down (`_Next`) and up and keypad up (`_Prev`), and moves
  the edit to the target when it is an edit field (types 4, 9, 15); else
  the edit stays on the old field. VERIFIED (decompile).
- So a wheel notch over a list neither scrolls it nor moves its selection.
  It enters the next (or previous) item: that item's `mouseEnter` runs and
  the hovered item's `mouseExit`. The release then runs
  `Menu_HandleMouseMove` at the cursor again, which leaves that item and
  re-enters and refocuses the hovered one, so its `mouseEnter` runs a
  second time and `cursorItem` comes back. INFERRED (the combination; that
  Windows queues the wheel's press and release together is RTCW's
  `IN_MouseEvent`, not read in CoDMP.exe). Over the stock server list the
  next item is the `password` column header, whose `mouseEnter` plays
  `mouse_over`.

### 19.4 Right click

- `Menu_HandleKey` takes `K_MOUSE2` (201) wherever it takes `K_MOUSE1`
  (200): the item under the cursor gets its key handler, then its action
  (the switch at `0x400138b6`). The owner draw key handlers for
  `UI_NETGAMETYPE` (`0x40009a60`), `UI_JOINGAMETYPE` (`0x40009b10`) and
  `UI_NETSOURCE` (`0x40009b90`) step back on 201 and forward on 200, Enter
  and `0xbf`. A yes/no item (`0x400122b0`) toggles and a multi item
  (`0x40012550`) steps forward on either. VERIFIED (decompile).

### 19.5 vcod

- Every fed list (`List` in `crates/client/src/frontend/feeder.rs`: maps,
  servers, mods, players, CoD2's mute list and profiles, the server info)
  draws the bar and scrolls on its arrows, its page areas and a thumb drag
  (`crates/client/src/frontend/listbox.rs`). A held
  arrow repeats on `Scroll_ListBox_AutoFunc`'s clock, checked once a frame,
  until either button comes up. The thumb maps the cursor as `0x40012b90`
  does, on each mouse move. Any non-repeat key event ends the hold or the
  drag (a slider's too), and a press during one starts no new one.
- With the cursor over a list, the arrows, Home, End and the page keys
  (keypad too) move its selection, on the server info its first row;
  elsewhere up and down step the focus. On the server list an arrow with nothing selected picks
  the first row, and Enter joins the selected server anywhere in the
  browser (both vcod's own; section 20).
- The wheel scrolls a list, unlike retail, on purpose: a row over any list
  but the server list, half a page in a menu with that one
  (`Ui::wheel_scroll`). Anywhere else a notch steps the menu's cursor item
  as `Menu_SetNextCursorItem` and `_Prev` do and runs the scripts above:
  the hovered item's `mouseExit`, the target's `mouseEnter` and
  `mouseExit`, the hovered item's `mouseEnter` (`Ui::wheel`). The top open
  menu takes it, as it takes keys.
- Tab, the arrows and keypad up and down step the same way when no list
  takes them (`Ui::key`), but the return to the cursor waits for the next
  key event, release or mouse move (`Ui::settle_focus`), so the target
  draws in the focus colour while the key is down. The focus scripts, the
  focus sound and Tab in an edit field follow section 20.
- vcod's menus drop key repeats as `CL_KeyEvent` does; in an edit field
  typed text and Backspace still repeat (`Ui::key_repeat`).
- A right click runs the left click's path, the three owner draws stepping
  back.

## 20. Focus, edit fields and menu keys

Sources: `ui_mp_x86.dll` 1.1 (base `0x40000000`). The display context the
module calls through sits at `0x401c3ce0`; `_UI_Init` (`0x4000d310`) fills
it. VERIFIED (asm).

### 20.1 Keywords

- Item keyword table (VERIFIED, asm):

  | keyword | string / entry | handler | stores |
  |---|---|---|---|
  | `onFocus` | `0x400367d8` | `0x40017930` | script at item `+0x10c` |
  | `leaveFocus` | `0x400367e4` | `0x40017950` | script at `+0x110` |
  | `focusSound` | `0x40036874` | `0x40016fd0` | at `+0x124`, what display context `+0xcc` (`0x400193b0`, UI syscall `0x26`) answers for the name |
  | `maxCharsGotoNext` | string `0x4002d414`, entry `0x4003685c` | `0x40017b10` | validates the type data, sets its `+0x14` to 1 (pointer at item `+0x250`) |

- Menu keyword table: `execKey` (`0x40036a84`) pairs with `0x40018780`,
  which reads one character and stores the script at menu `+0xe8 + c * 4`;
  `execKeyInt` (`0x40036a90`) with `0x400187c0`, which reads an integer for
  the same slot. VERIFIED (asm). A second block for a key replaces the
  first. INFERRED (one slot per key).
- `itemFocusSound` is an `assetGlobalDef` keyword (`0x40007fe8`, string
  `0x4002f298`): the name goes through the same `0x400193b0` into display
  context `+0x1e2fc` (`0x401e1fdc`). VERIFIED (asm). Stock
  `ui_mp/main.menu` comments it out.
- UI syscall `0x26` is case `0x26` of CoDMP.exe's UI dispatcher
  (`0x418300`, jump table `0x418c68`, `"Bad UI system trap: %i"` at
  `0x565614`): `0x432a80` with set 0, the sound alias lookup in the menu
  alias set (`cod11-sound-system.md` 1a), which answers the alias record's
  name pointer or 0. Case `0x27`, the play, is `0x44d9c0` with set 0:
  `0x434160` picks a row of the named alias in the menu set and `0x44d670`
  starts it on the listener's entity with no origin. VERIFIED (asm).
  INFERRED (the combination): `focusSound` and `itemFocusSound` name
  aliases, not files, and play as `play` does; a name the menu set lacks
  registers as 0, and `Item_SetFocus` then falls back to `itemFocusSound`
  (its `+0x124 != 0` test). The stock commented-out `itemFocusSound
  "sound/misc/menu2.wav"` is a file path, so it would register as 0 even
  uncommented. INFERRED (no alias has a path as its name).
- Stock use: no front-end menu (`ui_mp/menus.txt`) has `onFocus`,
  `leaveFocus`, `focusSound` or `execKey`. The script menus carry `onFocus
  { play "mouse_over"; }` and `execKey` rows, and `wm_quickmessage.menu`
  three `execKey`s; vcod draws those menus in the HUD
  (`cod11-quick-chat.md`). VERIFIED (the pak files).

### 20.2 Taking the focus

- `Item_SetFocus` (`0x40011410`, section 19), once it accepts an item,
  calls `Menu_ClearFocus` (`0x4000fe70`) first, which clears the focus bit
  on every item of the menu and runs every item's `leaveFocus`, focused or
  not. A text item under the cursor takes the focus with no `onFocus`; a
  text item away from it gives the focus back to the item
  `Menu_ClearFocus` returned and runs that item's `onFocus` again, with no
  sound. Any other item runs its `onFocus`. The sound is the item's
  `focusSound`, else `itemFocusSound`, played through display context
  `+0x84` (`0x400193d0`, UI syscall `0x27`). VERIFIED (decompile). `play`
  (`0x40011030`) hands its alias to the same `+0x84`, so the focus sound
  plays as `play` does. INFERRED (what syscall `0x26` answers was not read
  in CoDMP.exe).
- `Menu_HandleMouseMove` (`0x40016b20`) calls `Item_SetFocus` for each
  shown item holding the point after its `mouseEnter`, so the mouse
  focusing an item runs `onFocus` and the sound too. An item already
  focused is refused, so moving inside it runs nothing. VERIFIED
  (decompile). A Tab press and its release each focus an item: the
  target's `onFocus` and sound, then the hovered item's. INFERRED (with
  section 19).
- `Menu_HandleMouseMove` makes two passes over the items, last first,
  skipping any without the visible or forced flag (`0x100004`) or failing
  its cvar test. In both, an item off the point with the mouse-over flag
  runs `Item_MouseLeave` (`0x40011cb0`) and loses the flag. In the second,
  every item on the point runs `Item_MouseEnter` (`0x40011b80`) when
  visible and not fading out (`0x4000fed0`), which runs `mouseEnter` only
  when the flag was clear and sets it, and calls `Item_SetFocus` until one
  call answers 1. VERIFIED (decompile). INFERRED (the combination): every
  overlapping item under the cursor has the mouse at once, decorations
  included (`Item_SetFocus` refuses those only for the focus); of two
  overlapping focusable items, the one without the focus takes it on every
  move, so the focus swaps between them as the mouse moves inside both.
- `Item_SetFocus` writes the item's index into the menu's `cursorItem`
  (menu `+200`) whenever it answers 1, the text item that hands the focus
  back included; the mouse entering an item does not. VERIFIED (decompile,
  `0x40011554`).
- `Menu_HandleMouseMove` returns at once while a capture item
  (`0x401bf3e8`), a bind waiting for its key (`0x401bf3f0`) or an edit
  (`0x401bf3f4`) is set. VERIFIED (decompile).

### 20.3 Which menu takes the mouse

- `Display_MouseMove` (`0x40018b40`), called with no menu from the mouse
  event (`0x4000d790`), takes the focused menu (`0x40016970`: the topmost
  open menu with flags `0x2` and `0x4`). When that menu has the popup flag
  (`0x200000`) only it runs `Menu_HandleMouseMove`; otherwise every open
  menu runs it from the top of the stack down until one answers 1.
  `Menu_HandleMouseMove` answers 1 only when `Item_SetFocus` took an item;
  it walks a visible menu, full screen or not, and never tests a menu's
  rect. VERIFIED (decompile).
- So under a non-popup top menu, the mouse reaches lower menus wherever no
  item above takes the focus, including a menu a full-screen menu hides:
  the paint starts at the topmost full-screen menu (`0x400189b0`) but the
  walk does not. With `main` over a game type page left open (section 18),
  the page's buttons under `main`'s background still run their
  `mouseEnter` (`play "mouse_over"`) and take the focus. An item that
  already has the focus answers 0 too, so a move inside the top menu's
  focused item reaches the menus under it. INFERRED (the combination).
- A click goes to the focused menu through `Menu_HandleKey` (`0x400136b0`)
  unless the menu is no popup and the cursor is off its rect
  (`0x4000fef0`). Then `Menus_HandleOOBClick` (`0x40013500`) gives the
  focus and the key to the first open menu from the top for which
  `Menu_OverActiveItem` (`0x40018d70`) holds: the menu's rect holds the
  cursor and so does a visible non-decoration item. VERIFIED (decompile).
  `main`'s rect is the whole screen, so no click reaches the page under
  it. INFERRED (the combination).

### 20.4 The focused menu

- Menu flag `0x2` is the focus. `Menus_Activate` (`0x40013400`) clears it
  on every stack menu, pushes the menu (`0x400104f0` takes it out first,
  `0x400104a0`), sets `0x6` on it, runs `onOpen` (`+0xdc`), then runs
  `Display_MouseMove` at the cursor. VERIFIED (decompile). So a menu opening
  under a still cursor runs the mouse pass at once: the item there takes
  the mouse and the focus.
- `Menus_Close` (`0x40010600`) runs `onClose` (`0x400105c0`, while the menu
  is still visible), takes the menu off the stack and, only when it had the
  focus, sets the focus on the new top; then it clears `0x6` on the menu.
  VERIFIED (decompile).
- `_UI_KeyEvent` (`0x4000d6f0`) hands every key to `Menu_HandleKey` of
  `Menu_GetFocused` (`0x40016970`), the topmost menu with `0x2` and `0x4`,
  not the top of the stack. VERIFIED (decompile).
- `Menus_HandleOOBClick` (`0x40013500`) runs from `Menu_HandleKey` for a
  press of `K_MOUSE1..3` (200..202) off a focused non-popup menu (guard
  `0x401bf418` against recursion). With the menu's `outOfBoundsClick` flag
  (`0x20000`) it first runs its `onClose` and clears `0x6` without taking
  it off the stack. Then, for the first menu from the top for which
  `Menu_OverActiveItem` holds, it clears `0x2` on every stack menu, sets
  `0x6` on that one, runs `Display_MouseMove` and that menu's
  `Menu_HandleMouseMove` at the cursor, and hands it the key through
  `Menu_HandleKey`. Nothing writes the stack (`0x4020d300`). VERIFIED
  (decompile). So the lower menu takes the focus where it stands, stays
  drawn under the top one, and takes the keys (Esc runs its `onEsc`) until
  a menu opens or the click goes back. INFERRED (the combination).
- No stock menu sets `outOfBoundsClick` (`vid_restart.menu` comments it
  out). VERIFIED (the pak files). Menu keyword entry `0x40036a18` pairs
  `outOfBoundsClick` (`0x4002d2a4`) with `0x40018620`, which ORs `0x20000`
  into the menu's flags (`+0x48`) and takes no argument. VERIFIED (asm).

### 20.5 Edit fields

- `Menu_HandleKey` (`0x400136b0`) hands an edit's press to
  `Item_TextField_HandleKey` (`0x40012690`) for the edit item
  (`0x401bf3fc`) ahead of anything else. A 0 back ends the edit. A 1 back
  returns, except for `K_MOUSE1..3` (200..202), which end the edit, run
  `Display_MouseMove` (`0x40018b40`) at the cursor and go on to the normal
  key path. VERIFIED (decompile).
- `Item_TextField_HandleKey` answers 0 for Enter (`0xd`, keypad `0xbf`)
  and Esc (`0x1b`), 1 for every other key. Tab (9), down (`0x9b`) and
  keypad down (`0xbd`) call `Menu_SetNextCursorItem` (`0x40013240`); up
  (`0x9a`) and keypad up (`0xb7`) `_Prev` (`0x40013160`). When the item it
  lands on is an edit field (types 4, 9, 15) that item becomes the edit
  item; otherwise the edit stays. The target's cursor position is not
  reset. Left and right move the edit cursor. VERIFIED (decompile).
- Since `Menu_HandleMouseMove` returns at once during an edit, the step's
  mouse pass at the target's corner and every mouse move do nothing: only
  `Item_SetFocus` runs (`leaveFocus`, `onFocus`, sound), the target keeps
  the focus colour, and the item under the cursor stays as it was until a
  click ends the edit. INFERRED (the combination).
- A typed character that brings the cursor to `maxChars`, or one typed
  there in overstrike mode, steps to the next item the same way when the
  edit data's `+0x14` is set, carrying the edit when that item is an edit
  field. VERIFIED (decompile). That this flag is the one `maxCharsGotoNext`
  sets is INFERRED (the keyword's pointer at item `+0x250` was not traced
  to the edit data the handler reads); only stock `cdkey.menu` uses the
  keyword. Outside overstrike a character typed into a full field is
  dropped (`maxChars <= len` returns 1 before the insert). VERIFIED
  (decompile).

#### 20.5.1 The cursor and overstrike

Sources: `ui_mp_x86.dll` 1.1 and `CoDMP.exe` 1.1, read with `objdump`
(2026-11-23).

- State: the item's `cursorPos` (`+0x24c`, the field list boxes use for
  their selection) and the edit data's (`+0x250`) `maxChars` `+0x10`,
  `maxCharsGotoNext` flag `+0x14`, `maxPaintChars` `+0x18` and
  `paintOffset` `+0x1c`. Overstrike is the engine's `key_overstrikeMode`
  (`CoDMP.exe` `0x142f628`): UI trap `0x2d` reads it (`0x418700`,
  through `0x40019480`), `0x2e` sets it (`0x41870a`, `0x40019490`), and
  the console's `Field_KeyDownEvent` flips it too (`0x40ca38`..`0x40ca45`).
  VERIFIED (asm).
- Starting an edit (`Item_HandleKey` cases off the jump table at
  `0x40013a88`): a click inside the field's rect (case 6, rect test
  `0x4000fef0` at `0x40013a1b`) zeroes `paintOffset` and `cursorPos`
  (`0x40013a27`..`0x40013a36`); Enter (case 1, `0x40013a3e`) zeroes
  `cursorPos` only (`0x40013a5b`). Both then store the edit item
  (`0x401bf3fc`), set the editing flag (`0x401bf3f4`) and turn overstrike
  on (`push 1; call [dc+0x7c]`, `0x40013a65`..`0x40013a77`). VERIFIED
  (asm). So every edit starts at the front over the first character, and
  a Tab step into another field keeps that field's old cursor.
- `Item_TextField_HandleKey` (`0x40012690`) reads the cvar into a zeroed
  1024-byte buffer and takes `len` as its length held to `maxChars`
  (`0x400126c6`..`0x40012706`). With no cvar it answers 0. VERIFIED
  (asm). A character (`K_CHAR_FLAG` `0x400` set, `0x4001270b`):
  - char 8 (Backspace, Ctrl+H): with the cursor past 0, `memmove` the rest
    one left, the cursor one back and `paintOffset` one back when the
    cursor went under it; the cvar is set either way
    (`0x4001271a`..`0x40012771`). VERIFIED (asm).
  - under `0x20`, or no cvar: nothing (`0x40012776`..`0x40012785`).
    Type 9 (numeric): anything but `0`..`9` (`0x40005ca0`) answers 0, so
    the edit ends (`0x40012798`). Type 15: through the CRT's `toupper`
    (`0x4001a0eb`). VERIFIED (asm). `toupper` INFERRED (the CRT's shape).
  - insert (trap `0x2d` 0): `len` 255 or `len >= maxChars` drops it
    (`0x400127ca`..`0x400127df`); else `memmove` from the cursor one right
    (`0x400127e5`..`0x400127fb`). Overstrike: a cursor at or past
    `maxChars` drops it, stepping to the next item when the flag is set
    (`0x40012958`..`0x400129ab`). VERIFIED (asm).
  - the character goes at the cursor, the cvar is set, and when the
    cursor is under `len + 1` it steps on, `paintOffset` with it once it
    passes a non-zero `maxPaintChars` (`0x40012803`..`0x40012845`). Then
    a cursor at `maxChars` steps on when the flag is set (`0x40012848`).
    VERIFIED (asm).
  - the character code then falls into the key compares below, so a
    Latin-1 `0xbf` (inverted question mark) typed ends the edit like
    keypad Enter, and `0x9a`, `0x9b`, `0xb7`, `0xbd` step the focus.
    INFERRED (the fall-through at `0x40012887` with the flag cleared);
    vcod does not do this.
- Keys (`0x400129b0`..`0x40012a24`), each answering 1:
  - Del `0xa2` / keypad `0xc1`: under the cursor, `memmove` the rest one
    left and set the cvar (`0x40012ac6`..`0x40012af7`).
  - Right `0x9d` / `0xbb`: with a non-zero `maxPaintChars`, a cursor at
    or past it and under `len` steps with `paintOffset`; else a cursor
    under `len` steps (`0x40012a92`..`0x40012abe`).
  - Left `0x9c` / `0xb9`: the cursor one back down to 0, `paintOffset`
    one back when the cursor is under it (`0x40012a70`..`0x40012a8d`).
  - Home `0xa5` / `0xb6`: cursor and `paintOffset` 0 (`0x40012a62`).
  - End `0xa6` / `0xbc`: cursor `len`, and `paintOffset` `len -
    maxPaintChars` when `len` passes it (`0x40012a47`..`0x40012a5a`). With
    `maxPaintChars` 0 that is `len`, and the field paints nothing until
    Home or a click (below).
  - Insert `0xa1` / `0xc0`: overstrike flips (`0x40012a29`..`0x40012a3d`).
  - Enter and keypad Enter run the item's `accept` script (`+0x108`,
    `ItemParse_accept` `0x40017a10`, keyword `0x4003682c`) through
    `Item_RunScript` (`0x400111d0`) before answering 0 (`0x40012907`..
    `0x4001291f`).
  VERIFIED (asm). The key numbers' names INFERRED (vcod's key table).
- `Item_TextField_Paint` (`0x40014600`, Item_Paint's jump table
  `0x40016884` for types 4, 9 and 15) paints the label, then the buffer
  from `paintOffset`, at most `maxPaintChars` (no limit at 0), at the text
  rect's right plus 8 when the item has text (`0x40014719`..`0x40014737`).
  With the item focused (flags `& 2`) and an edit running (`0x401bf3f4`,
  any field's) it calls `drawTextWithCursor` (`dc+0x78`, `0x40019120`,
  trap `0x46`) with `cursorPos - paintOffset` and `_` in overstrike, `|`
  else (`and al,0xe3; add al,0x7c`, `0x40014745`..`0x400147ac`); else plain
  `drawText` (`0x400147b4`..`0x400147f7`). VERIFIED (asm).
- Trap `0x46` (`0x4189da`) queues render command 6 (`0x4dfc10`, refexport
  `+0xe0`) whose backend (`0x4d82b0` into `0x4d7d60`) draws the text and,
  at the glyph whose index equals the cursor, or after the last one when
  it equals the count, the cursor glyph at that pen spot over the
  character, only while `((Sys_Milliseconds() - base) >> 8) & 1`, `base`
  the time of the first cursor ever drawn (`0x4d8110`..`0x4d81a3`,
  `0x4d81ea`..`0x4d822d`). VERIFIED (asm). So it blinks 256 ms off, 256
  on, and a cursor left of `paintOffset` or past the painted text draws
  nothing. The cursor glyph's x offset (`0x4d8194`..`0x4d819f`) is not
  ported; vcod puts it at the character's pen x. INFERRED.

### 20.6 Menu keys

- `Item_HandleKey` (`0x40013040`) starts a capture for `K_MOUSE1..3` and
  hands the key to the item's type handler only for list boxes (6), owner
  draws (8), sliders (10), yes/no (11), multi (12) and binds (13); every
  other item answers 0. A handler's 1 runs the item's `action`. VERIFIED
  (decompile).
- The keys each handler takes, VERIFIED (decompile of each):

  | handler | takes |
  |---|---|
  | list box (`0x40011da0`) | `K_MOUSE1`, `K_MOUSE2` (200, 201) and its navigation keys; not Enter or `K_MOUSE3` |
  | owner draw, via display context `+0x88` (`0x40011d70`) | the browser's game type and source handlers (`0x40009a60`, `0x40009b10`, `0x40009b90`): 200, 201, Enter (13), keypad Enter (191) |
  | slider (`0x40012f30`), yes/no (`0x400122b0`), multi (`0x40012550`) | 200, 201, 202 and Enter (not keypad Enter), only with the cursor on the item and its focus flag set |
  | bind (`0x40015410`) | answers 1 to every key; starts waiting on 200 or Enter with the cursor on the item |

- `Menu_HandleKey` works on the menu's focused item (the last item with
  flag `0x2` in the item list at menu `+0x50c`), not the item under the
  cursor. Past the handler and `execKey`: `K_MOUSE1` and `K_MOUSE2` on a
  text item (type 0) run its `action` when its text rect (`0x40013630`)
  holds the cursor; on an edit field (4, 9, 15) start the edit when the
  item's rect holds it; on anything else run the `action` when the rect
  holds it. Enter, keypad Enter (`0xbf`) and `K_MOUSE3` (`0xca`) share a
  case: an edit field starts its edit, anything else runs its `action`,
  with no cursor test. With no focused item all of them do nothing.
  VERIFIED (decompile, the switch at `0x400138b6`). So the middle button
  is Enter, and the menu's own mouse pass at the top of `Menu_HandleKey`
  decides the item a click acts on: of two overlapping items, the one that
  takes the focus on that pass. INFERRED (the combination).
- That mouse pass notes the focused item only among items it does not skip
  (the cvar test on item `+0x120`, `0x400112d0`), and clears the focus only
  through that note. So an item a cvar test hides after it took the focus
  keeps it, and a click on its rect runs its `action` though it is not
  drawn. INFERRED (with "Taking the focus").
- After the focused item's handler declines a press, `Menu_HandleKey` runs
  the menu's `execKey` script for keys 1..255 when one is set, through
  `Item_RunScript` (`0x400111d0`) with a stack item whose parent is the
  menu, and returns; the switch with Tab, the arrows, Enter and Esc
  (`onEsc`) comes after. VERIFIED (decompile). A character event reaches
  the UI as `key | 0x400` (section 19), above 255, so an `execKey` fires on
  the key number, letters lower case. INFERRED (`execKey "A"` can never
  fire).
- Key numbers, CoDMP.exe's keynames table (`0x57b8d0`, name and number
  pairs). VERIFIED (the table):

  | key | number |
  |---|---|
  | Tab, Enter, Esc, Space, Backspace | 9, 13, 27, 32, 127 |
  | `SEMICOLON` | 59 |
  | Caps Lock, Pause | 151, 153 |
  | up, down, left, right | 154..157 |
  | Alt, Ctrl, Shift | 158, 159, 160 |
  | Ins, Del, Page Down, Page Up, Home, End | 161..166 |
  | F1..F12 | 167..178 |
  | keypad (`KP_HOME` .. `KP_EQUALS` in table order) | 182..199, `KP_ENTER` 191 |
  | `MOUSE1..5` | 200..204 |
  | `MWHEELDOWN`, `MWHEELUP` | 205, 206 |

- `Item_ListBox_HandleKey` (`0x40011da0`) without force returns 0 unless
  the cursor is inside the list (`0x4000fef0`) and the list has the focus
  bit. `Menu_HandleKey` calls only the focused item's handler, after
  `Menu_HandleMouseMove` at the cursor focuses the list under it. VERIFIED
  (decompile). So the server list takes its keys only with the cursor over
  it. INFERRED (the combination). The list box handler does not take
  Enter, and Enter on a focused non-edit item runs its `action`
  (`0x40013140`). The stock server list has none, only `doubleClick {
  uiScript JoinServer }`, so Enter over it does nothing on retail.
  VERIFIED (decompile, `joinserver.menu`).

### 20.7 Text rects and the focus colour

- `Item_Text_Paint` (`0x400144d0`, item types 0 and 1) takes the item's
  text, or its cvar's value when it has no text, localizes an `@` key
  through display context `+0x20`, runs `Item_TextColor` (`0x40013df0`) and
  `Item_SetTextExtents` (`0x40013bb0`), and draws at the text rect's x and
  y (item `+0xb8`, `+0xbc`). VERIFIED (decompile).
- `Item_SetTextExtents` keeps the text rect at item `+0xb8..+0xc4` (x, y,
  w, h). VERIFIED (decompile):
  - w: the text's width (display context `+0x14`, UI syscall `0x43`);
  - h: the font's height at the item's scale (`+0x18`, syscall `0x44`);
  - x: `textalignx` (`+0xd8`) less the width (right aligned) or half of it
    (centred), an owner draw's width adding its own (`+0xc8`,
    `UI_OwnerDrawWidth` `0x40008d40`): the shown text's for ids 200, 205, 220,
    222 and 250, the refresh date cvar's for 247, and 0 for every other, the
    game types 245 and 253 among them. 1.5 (`0x40009155`) has the same six
    cases, UO (`0x4000a1a5`) 251 too, CoD2 (Mac 0x1534e8) no 200. VERIFIED
    (the jump tables; CoD2's decompile);
  - y: `textaligny` (`+0xdc`).

  `ToWindowCoords` (`0x40013b70`) then adds the border size (`+0x44`) to
  both when the item has a border (`+0x38`), and the rect's x and y. It
  returns at once when the rect's width (`ftol` of `+0xc0`) is not 0,
  unless the alignment is 3 or it is centred (1) on an owner draw (type 8)
  or an item with a cvar (`+0x114`). Type 4, 9 and 15 items centred on a
  cvar add the cvar's text width to the one the alignment subtracts.
  VERIFIED (decompile). `Item_SetScreenCoords` (`0x4000fd00`) zeroes the
  width and height (`mov %ecx,0xc0(%eax)` at `0x4000fd38`); it runs only
  from `Menu_PostParse` (`0x4000fe30`) and the item move and transition
  commands. VERIFIED (asm). INFERRED (the combination): a plain text item
  keeps the rect, and the spot it draws at, of its first paint for the
  rest of the load, whatever its text becomes; the rect stands on the
  baseline, holds the text alone and is set only by a paint, so an item
  never painted keeps a zero rect. What syscall `0x44` measures in
  CoDMP.exe was not traced past the renderer table (`0x418990` calls
  through `0x1432930`).
- `Item_Text_Paint` runs `Item_SetTextExtents` on the whole text, then
  sends window flag `0x40000` to `0x40014250` (lines split at `\r`) and
  `0x80000`, `autowrapped`, to `0x40014000`. VERIFIED (decompile).
  `0x40014000` measures the whole text W. Past the rect's width it aims
  each line at `ftol(W / ceil(W / rect.w))` (`0x4001a800` runs under
  control word `0x1b3f`, rounding up, data at `0x40035254`), else at
  `ftol(rect.w)`. VERIFIED (asm, data). It walks the text a character at a
  time: a space, tab, `\n` or the end marks a break point and takes the
  width measured on the step before as the line's width; then the buffer
  is measured. The line goes out at the last break point when the buffer
  is past the rect's width with a break point in it, at `\n` or the end,
  or at a space with the buffer past the aim. A `\r` is stored as a space.
  Each line writes the text rect's x (`textalignx`, less the line width or
  half of it) and y (`textaligny` plus the font height and 5 a line), runs
  `ToWindowCoords` and draws there; width and height stay
  `Item_SetTextExtents`'. VERIFIED (decompile). So a long text's lines come
  out about even, and an autowrapped item's text rect is the last line's
  spot with the whole text's width. INFERRED (the combination).
- Which paints set the rect. `Item_Paint`'s switch (`0x40016470`,
  `0x40016746`..) calls `Item_Text_Paint` for types 0 and 1. The edit field
  paint (`0x40014600`, types 4, 9, 15) calls it first whatever the item
  holds. The yes/no (`0x40014820`, 11), multi (`0x400149d0`, 12), slider
  (`0x400150a0`, 10), bind (`0x40015230`, 13) and owner draw (`0x400160a0`,
  8) paints call it only when the item has text (`+0xe8` non-zero).
  `Item_Text_Paint` returns before `Item_SetTextExtents` when the item has
  neither text nor a cvar. VERIFIED (decompile).
- The numbers in `Item_SetTextExtents` are ints. The text width (display
  context `+0x14`) is stored with `fildl` into `+0xc0`, and the centred and
  alignment 3 shift is `cltd; sub; sar 1` (`0x40013dab`..`0x40013db0`), a
  halving rounded toward zero. VERIFIED (asm). CoDMP.exe's `R_TextWidth`
  (`0x4df310`, refexport `+0xcc`, stored at `0x4b4c68`) takes the widest
  line's advance sum times the scale and ends in `jmp _ftol` (`0x4df52d` to
  `0x538be0`), a truncation. VERIFIED (asm). That the UI's text width trap
  reaches it is INFERRED (the cgame's text draw `0x4df9a0` calls it too).
- Alignment 3. The keep test lets it through (`cmpl $0x3` at
  `0x40013c28`), and its measure (`0x40013cf2`..`0x40013d1c`) adds the
  width of the text argument (`[esp+0x11c]`, the string `Item_Text_Paint`
  passes) to the text's own, then halves the sum as for a centred item.
  VERIFIED (asm). So a `textalign 3` item sits like a right-aligned one and
  is measured at every paint. INFERRED (the arithmetic). `ui_mp/menudef.h`
  names 3 `ITEM_ALIGN_CENTER2` and 15 `ITEM_TYPE_UPREDITFIELD`; the one
  stock use of either in the 1.1 paks is `ui_mp/cdkey.menu`'s key fields,
  an `ITEM_TYPE_UPREDITFIELD` with `ITEM_ALIGN_CENTER2` and empty text.
  VERIFIED (pak0).
- `Item_SetFocus` (`0x40011410`) tests a text item (type 0) against that
  rect moved up by its height (`0x40011494`: `lea edx, [esi+0xb8]`, then
  `y - h`), not the item's rect. VERIFIED (asm). `Item_CorrectedTextRect`
  (`0x40013630`) hands out the same rect, moved up only when its width is
  not 0, for `Menu_HandleKey`'s click on a text item. VERIFIED (decompile).
- `Item_TextColor` draws an item with the focus flag (`0x2`) in the menu's
  `focusColor`, pulsing by `sin(realTime / 75)`. Without it, a blinking
  text style pulses and anything else takes its `forecolor`. A
  cvar-disabled item takes `disableColor` (menu `+0x4fc`). VERIFIED
  (decompile). So the focus colour follows the focus flag, not the mouse:
  of two overlapping items, the one the last move focused is lit while the
  cursor stays on both, and a focus step lights its target. INFERRED (the
  combination).
- `Menus_HandleOOBClick` ends with display context `+0xc4` called with 0
  when no menu is visible (`0x400134d0`). `_UI_Init` fills `+0xc4`
  (`0x401c3da4`) with `UI_Pause` (`0x4000d1a0`): with 0 it clears the UI
  catcher bit (syscall `0x30` read, `and eax, 0xfffffffd`, syscall `0x31`
  write), runs `Key_ClearStates` (syscall `0x2f`) and sets `cl_paused` 0;
  with 1 it sets `cl_paused` 1 and the catcher to 2. VERIFIED (asm). So a
  click that closes the last visible menu through `outOfBoundsClick` hands
  the keys and the mouse back to the game. INFERRED (the combination).
- `Key_ClearStates` (`0x40e260`, UI syscall `0x2f` at `0x41871a`; the
  other caller `0x466b25` is INFERRED to be the window's activate handler)
  zeroes `anykeydown` (`0x142f75c`), and for each of the 256 keys
  (`0x142f780`, `0xc` bytes: down, repeats, binding) that is down calls
  `CL_KeyEvent` (`0x40dc30`) with down 0 and time 0, then zeroes down and
  repeats. VERIFIED. That key up offers the key to a loaded cgame first
  (`VM_Call(6, key, 0)` at `0x40dec4`, returning when it takes it), then
  runs a `+` bind's `-%s %i %i` (`0x567854`) and, under `KEYCATCH_UI`, the
  UI's key event with down 0. VERIFIED. This is Q3's. vcod's
  `App::clear_held_keys` (grab release, focus loss, the console, a
  menu taking the mouse, the quick menu's stray key) resets the game's
  held buttons and runs the release of every bound key still down, in
  key number order, so a `+` alias's `-` half runs; the cgame's turn is
  not modelled.

### 20.8 vcod

- `crates/common/src/ui_menu.rs` parses `onFocus`, `leaveFocus`,
  `focusSound`, `maxCharsGotoNext`, `execKey`, `execKeyInt` and
  `assetGlobalDef`'s `itemFocusSound` (`parse_menu_file`; the last file
  that sets it wins).
- The front end keeps each menu's focused item (`Ui::focus`), the items
  with the mouse (`Ui::over`, every overlapping one) and the focused menu
  (`Ui::focus_menu`, set by an open, an off-menu click and a close as "The
  focused menu" says; the stack keeps its order). A mouse move walks the
  open menus as `Display_MouseMove` does (`Ui::track_cursor`,
  `Ui::menu_mouse_move_at`'s two passes), as does every menu open, after
  its `onOpen`. A key event runs the focused menu's pass alone and goes to
  that menu. A Tab step's target takes the focus on the press, then the
  pass runs at its corner. A click goes where "Which menu takes the mouse"
  sends it (`Ui::click_menu`), moving the focus first when that is another
  menu.
- Taking the focus runs `Menu_ClearFocus`'s `leaveFocus` pass, the item's
  `onFocus` (not a text item's) and `UiEffect::FocusSound`: the client
  plays the item's `focusSound` when the menu set has that alias, else
  `itemFocusSound` when it has that one. `play` and the focus sounds pick
  from the menu set (`AudioSystem::play_menu`, aliases filtered for
  `menu`) in the front end and over a game alike; over a game a looping row
  is dropped, as the reaper (section 13) ends it.
- A close runs `onClose` with the menu still open, then takes it off the
  stack (`Ui::close_menu`). An `onClose` that closes its own menu again does
  nothing there, where retail would recurse. A menu with `outOfBoundsClick`
  closes on a click off its rect (`onClose`, then hidden where it stands on
  the stack, `Ui::hidden`) before the click goes on. A hidden menu draws and
  takes nothing, gets no `onClose` from a later close or `Menus_CloseAll`,
  and an `open` shows it on top again.
- When a focused menu closes and the stack's top is a hidden menu, the
  focus goes there (`Menus_Close` sets bit `0x2` on the top whatever its
  flags), and `Menu_GetFocused` finds no menu with both bits, so no menu
  takes the keys. On retail the next key then takes the UI down
  (`_UI_KeyEvent` `0x4000d6f0` with no focused menu: catcher bit off,
  `Key_ClearStates` unless the bypass set its flag, `cl_paused` 0) with the
  menus still flagged visible. VERIFIED (decompile). vcod does the same
  (`Ui::unfocused_key`, from a key, a button or a release): the key goes
  nowhere, the UI stops drawing and taking input, the stack stays, and the
  next menu open brings the UI back with those menus still up. When a close
  leaves no menu up the UI is inactive and the app takes the mouse back for
  the view. Keys pressed while the menu was up never reached the binds, so
  `Key_ClearStates` has nothing to release.
- A press works on the focused menu's focused item (`Ui::press`), after
  the menu's mouse pass: the item's type handler where retail's takes the
  key (`Ui::item_takes`, the table above), else the menu's `execKey`, else
  the first two buttons act on the item when the cursor is on its rect (a
  text item's text rect), and Enter, keypad Enter and the middle button act
  on it anywhere: an edit field starts its edit, anything else runs its
  `action`. A focused item a cvar test now hides keeps the focus and still
  takes the click.
- An `execKey` runs on retail's key number (`console::keys::number`, which
  the bind lists sort by too): for a key, after the list keys and before
  Esc, Enter and the focus keys; for `MOUSE1..5` (200..204) when the
  focused item's handler declines the button, in place of the click; for
  `MWHEELDOWN` and `MWHEELUP` (205, 206) after vcod's list scroll, in place
  of the focus step.
- The server's script menus are UI menus too (cases 10 and 11, section
  13), so their `play` lines (`onFocus { play "mouse_over"; }` and `play
  "mouse_click"` in each `action` and `execKey` of the team and weapon
  menus) go through the same `+0x84` into the menu set. INFERRED (the
  combination). vcod runs them in the same `Ui` (section 13, "Where the
  script menus come from"), so focus, clicks, `execKey`s and their sounds
  are the front end's.
- Each paint records a text item's text rect (`Ui::text_rect`) where it
  draws the text; the focus and the click test it, and an unpainted item
  has none, so it takes neither. The rect keeps its first paint's width and
  spot under retail's rule (cleared at a load). An autowrapped item breaks
  its lines as `0x40014000` does (`Painter::wrap_lines`) and leaves the
  rect on its last line. vcod takes the font's tallest glyph as the height,
  truncated. Every item whose paint runs `Item_Text_Paint` keeps a rect
  (`paints_text`, `text_extents`): text items and buttons, edit fields, and
  a slider, yes/no, multi, bind or owner draw with text; their value or
  slider bar follows the kept rect's width. Every item's text moves by the
  border size when it has a border. An item draws in the focus colour when
  it has the focus (`Ui::focus`), not when hovered, pulsing as 20.12
  says.
- In an edit field Tab, down and up step the focus and carry the edit to
  an edit field (`Ui::edit_step`); the keypad arrows do so only with Num
  Lock off, since with it on they type digits. Mouse moves change nothing
  during an edit; a click ends it, runs the held-back mouse pass, then
  clicks. With `maxCharsGotoNext` the character that fills the field steps
  on the same way.
- The edit cursor and overstrike follow 20.5.1 (`Ui::edit_key`,
  `Ui::start_edit`, `options::Field`, `Ui::edit_cursor`): the cursor,
  paint offset and overstrike outlive an edit, the field paints from its
  offset, and the cursor blinks on the 256 ms steps of a clock started at
  the first cursor drawn (the drawn `serverTime` under `VCOD_FRAME_DIGEST`). The overstrike flag is the UI's own: vcod's
  console has no overstrike mode, so Insert there changes nothing. CoD2
  keeps vcod's own edit, since its handler moves the cursor otherwise
  (cod2-fonts-menus.md 4.2).
- The server list takes the arrows, Home, End and the page keys only with
  the cursor over it. Enter joining the selected server anywhere in the
  browser (unless the focused item's handler takes Enter), and an arrow
  with nothing selected picking the first row, are vcod's own.

### 20.9 `textfont`

- `textfont` is an item keyword in every CoD1-family UI and in CoD2: the
  item table's record pairs the string with a handler that reads one
  integer into the item (1.1 `ui_mp_x86.dll`: record `0x40036790`, string
  `0x4002d4bc`, handler `0x40017750`, item `+0xd0`; 1.5 record
  `0x40037790`, handler `0x400184f0`; UO `uo_ui_mp_x86.dll` record
  `0x40040d88`, handler `0x4001b410`; CoD2 `CoD2MP_s.exe` record
  `0x5dd4b8`, handler `0x544c50`). VERIFIED (the tables, 1.1's handler).
- Every 1.1 text call of an item passes `+0xd0` as the font: the width
  (display context `+0x14`) and height (`+0x18`) in `Item_SetTextExtents`
  (`0x40013c3b`..`0x40013d55`), the draw (`+0x10`) in `Item_Text_Paint`
  (`0x400141d9`), the autowrap measure (`0x40014012`), the field, yes/no,
  multi and bind values (`0x400145af`..`0x400153cb`), the list rows
  (`0x40015f32`, `0x40015fb5`) and the owner draw call (`0x400163c1`).
  VERIFIED (asm). Whether each UI owner draw uses its font argument is
  INFERRED.
- The renderer asks the UI for the font by handle and scale (`vmMain` case
  `0x10`, cod11-hud-protocol.md 8.2). `0x400079e0` answers: handle 2
  `bigFont`, 3 `smallFont`, 5 `consoleFont` whatever the scale; for the
  rest `s` is the scale times the display context's `yscale`
  (`0x401c3dc0`), and handle 4 gives `smallFont` for `s <= ui_smallFont`,
  `font` below `ui_bigFont`, `boldFont` from it, any other handle
  `smallFont`, `font`, `bigFont` from `ui_bigFont` and `extraBigFont`
  from `ui_extraBigFont`. VERIFIED (asm). CoD2's `0x532410` is the same
  picker over its registered `$bigfont` (`0x1979110`), `$smallfont`
  (`0x1979114`), `$consolefont` (`0x1979118`), `$boldfont` (`0x197911c`),
  `$font` (`0x1979120`) and `$extrabigfont` (`0x1979124`), stored in that
  order at `0x531fb6`..`0x53202a`, against the same three dvars' values
  and a placement scale (`0xc94c0c`). VERIFIED (asm).
- `menudef.h` names the handles `UI_FONT_DEFAULT` 0, `NORMAL` 1, `BIG` 2,
  `SMALL` 3, `BOLD` 4, `CONSOLE` 5 (1.1 `pak0.pk3`, 1.5, UO, CoD2's
  `ui/menudefinition.h`). Every stock CoD1-family front-end item says
  `UI_FONT_NORMAL` or nothing, so the stock menus draw as before; CoD2's
  `ui_mp` front end too. UO's `hud.menu` uses 1 and 2 (the cgame's
  vehicle keys, coduo-diff.md). VERIFIED (the paks).

### 20.10 Borders

- `border`, `bordersize` and `bordercolor` are item keywords (1.1
  `ui_mp_x86.dll` records `0x40036718`, `0x40036724`, `0x400367b4`,
  handlers `0x400175f0` to item `+0x38`, `0x40017610` to `+0x44`,
  `0x40017820` four floats to `+0x94`) and menu keywords (`0x40036994`,
  `0x400369a0` spelled `borderSize`, `0x400369c4`, handlers `0x40018350`,
  `0x40018370`, `0x40018440`, the same offsets of the menu's window).
  VERIFIED (the tables, the handlers). 1.5, UO and CoD2 have the same
  pairs (1.5 `0x40037718`.., UO `0x40040d10`.., CoD2 `0x5dd440`..).
  VERIFIED (the tables).
- `Window_Paint` (`0x4000f8f0`) with a border insets the window's fill or
  shader by the size at the left and top and by the size plus 1 at the
  right and bottom (`0x4000f97a`..`0x4000f9b9`), then draws the border in
  `bordercolor` by its type (`0x4000fb64`..`0x4000fcf2`). VERIFIED (asm):
  - 1, full: the display context's `drawRect` (`+0x38`, `0x40007990`),
    which runs `drawTopBottom` (`0x40007910`) then `drawSides`
    (`0x40007890`). A style 4 (team colour) window takes a fixed colour
    instead (`0x4000fb70`).
  - 2, horizontal: `drawTopBottom` alone (`+0x40`), between its own set
    colour calls.
  - 3, vertical: `drawSides` alone (`+0x3c`).
  - 4, `WINDOW_BORDER_KCGRADIENT`: `GradientBar_Paint` (`0x4000f810`)
    twice over the window's width, `bordersize` tall, at the top and at
    `y + h - 1`: the display context's gradient bar shader (`+0x1e2c0`,
    `0x401e1fa0`, registered from `ui/assets/gradientbar2.tga`,
    `0x4002f48c`, at `0x400077f0` and replaced by `assetGlobalDef`'s
    `gradientBar`, `0x40007f66`) in `bordercolor`.
- `drawTopBottom` scales the size by `yscale` (`0x401c3dc0`) and draws
  `(x, y, w, size)` and `(x, y + h - size, w, size)`; `drawSides` by
  `xscale` (`0x401c3dc4`), `(x, y, size, h)` and `(x + w - size, y, size,
  h)`, both through `0x400192f0` with the white shader (`0x401e20b0`).
  VERIFIED (asm). So a full border's sides run the whole height and its
  corners draw twice. INFERRED (the arithmetic).
- 1.5 (`0x40010387`..) and UO (`0x400128c5`..) have the same four types.
  CoD2's `Window_Paint` (`0x539e40`) has 1 (`0x532200`, running
  `0x532120` then `0x532040`), 2 (`0x532120`) and 3 (`0x532040`), and no
  4 (`0x53a2df`..`0x53a316`). VERIFIED (asm). That `0x532120` is the top
  and bottom and `0x532040` the sides is INFERRED (the call order matching
  1.1's `drawRect`).
- A border moves what is inside it. The menu's placement (`0x4000fd50`; cgame
  `0x30041060`) adds the menu's `bordersize` to its origin when the menu has a
  border, and `Item_SetScreenCoords` (`0x4000fd00`; cgame `0x30041010`) adds
  the item's when the item has one. CoD2 does the same (Mac `Menu_UpdatePosition`
  0x192720 and `Item_SetScreenCoords` 0x192612). VERIFIED (decompile). So a
  stock bordered button in a bordered menu sits 2 units right of and below the
  sum of the two rects.
- `Menu_PostParse` (`0x4000fe30`) gives a menu with `fullscreen` the rect
  `0 0 640 480` whatever its own says, before the placement. CoD2 does the same
  (Mac 0x1a8c56). VERIFIED (decompile). `joinserver.menu` (1.1, 1.5, UO) says
  `rect 1 0 640 480` and shows at 0.
- Stock menus use types 0 and 1 (1.1 `pak0.pk3`; `UI_BUTTON_BORDER` is 1);
  the one `border 4` sits in `ui_mp/multi.menu` inside a comment. 1.5 and
  UO add `UI_TAB_BORDER`, also 1. VERIFIED (the paks).

### 20.11 The menu's own window

- `Menu_Paint` (`0x40016cf0`) paints a fullscreen menu's background
  (`+0xb4`) over 640x480 when its `fullscreen` (`+0xbc`, handler
  `0x40018270`) is set (`0x40016d40`..`0x40016d65`), then `Window_Paint`
  on the menu's own window (`0x40016d8d`), then the items. VERIFIED (asm).
  The menu keywords `style` (`0x400182b0`), `forecolor` (`0x400183e0`),
  `backcolor` (`0x40018390`), `background` (`0x40018550`) and the border
  ones (20.10) fill that window. VERIFIED (the table). CoD2's
  `Menu_Paint` calls its `Window_Paint` (`0x539e40`) the same way
  (`0x542660`, `0x542891`, `0x542b95`). VERIFIED (asm).
- Stock windows that show: `joinserver.menu`'s `del_fav_popmenu` and
  `fav_message_popmenu` (1.1, 1.5, CoD2: `backcolor .1 .15 .1 1`,
  `border 1`, `bordercolor .5 .5 .5 .5`) and `vid_restart.menu`'s popups
  (1.1, 1.5: `backcolor 0 0 0 0.5`, `bordercolor 1 1 1 .5`); every other
  stock menu window has a zero alpha or style 0. VERIFIED (the paks).
- vcod does not draw the fullscreen background: no stock fullscreen menu names
  one, and the items' backdrops cover the default shader handle 0 would draw.
  INFERRED (the stock files).

### 20.12 The focus pulse

- `Item_TextColor` (`0x40013df0`) with the focus flag sets the low colour
  to the menu's `focusColor` (`+0x4ec`) times 0.8 (`0x40030010`) and lerps
  from `focusColor` toward it by `(sin(realTime / 75) + 1) * 0.5`
  (`0x40013e3b`..`0x40013ec4`): `realTime` is the display context's
  (`+0xec`, `0x401c3dcc`, stored by `UI_Refresh` `0x40007b20`), the
  division an int's (`imul 0x1b4e81b5; sar 3`), 1.0 at `0x4002feb4`, 0.5
  at `0x4002febc`. `LerpColor` (`0x4000f160`) clamps each channel to
  0..1. VERIFIED (asm). So a focused item breathes between its focus
  colour and 0.8 of it about every 0.47 s (2 pi times 75 ms). INFERRED
  (the arithmetic).
- The values pulse the same way while the item has the focus, else take
  the item's `forecolor`: the edit field's text (`0x4001464e`..`0x40014719`),
  yes/no (`0x4001484e`..), multi (`0x400149d0`..), slider
  (`0x400150c2`..`0x40015179`, the colour the bar and thumb draw in), bind
  (`0x4001526f`..) and owner draw (`0x400161cc`..). VERIFIED (asm).
- 1.5 (`ui_mp_x86.dll` `0x40014990`, constants `0x40031538`,
  `0x400313dc`, `0x400313e4`), UO (`uo_ui_mp_x86.dll` `0x40017493`..,
  `0x40035a3c`, `0x400358c4`, `0x400358cc`) and CoD2 (`CoD2MP_s.exe`
  `0x53f1e0`, the focus test `0x53f27e`..`0x53f29c` on flags 4 and 2,
  `focusColor` at menu `+0x25c`, `0x5c4158`, `0x5c3d0c`, `0x5c3d30`) do
  the same. VERIFIED (asm).
- The bind paint (`0x40015230`) takes a different low colour when the item
  is `g_bindItem` (`0x401bf3f8`): `0.8 0 0 0.8` (`0x40015287`..`0x4001529f`),
  so its keys pulse from `focusColor` toward dark red. `g_bindItem` is
  stored once, when a wait starts (`0x40015464`), and never cleared; the
  wait flag is `0x401bf3f0`. VERIFIED (asm, every reference). So the last
  bind to wait keeps the red pulse whenever it has the focus, after the
  wait too. INFERRED (the combination). The paint draws `BindingFromName`'s
  text whether or not a wait runs (`0x40015367`). VERIFIED (asm). CoD2's
  bind paint has the same colour (`0x540a12`..`0x540a32`) and its
  `g_bindItem` (`0x19a1c98`) one store (`0x540bfb`). VERIFIED (asm).
- Without the focus, `Item_TextColor` pulses `forecolor` the same way when
  the item's `textstyle` (`+0xe4`) is 1 and `(realTime / 256) & 1` is 0
  (`0x40013ed1`..`0x40013f73`), else takes `forecolor`
  (`0x40013f75`). VERIFIED (asm). Style 1, `ITEM_TEXTSTYLE_BLINK`,
  breathes for 256 ms and holds for 256 ms; style 2, `PULSE`, has no
  case in it nor in the renderer (cod11-hud-protocol.md 6.2), so it draws
  as style 0. INFERRED (the combination). Of the value paints only the
  owner draw has the style 1 case (`0x4001623f`); the others take
  `forecolor`. VERIFIED (asm, the two `cmp [+0xe4], 1` in the module).
  1.5 (`0x40014a71`, style at `+0xe8`), UO (`0x4001752d`) and CoD2
  (`0x53f32d`, `0x5416ce`, style at `+0x290`) have the same cases.
  VERIFIED (asm). Every stock style 1 item has its text commented out
  but `cdkey.menu`'s `demo_only` line. VERIFIED (the paks).

## 21. Video modes, fullscreen and wide windows

Retail's:

- `R_Register` (CoDMP.exe 0x4b3300) registers `r_mode` "3", `r_fullscreen`
  "1", `r_customwidth` "1600", `r_customheight` "1024" and
  `r_customaspect` "1", each flags 0x21 (archive, latch). VERIFIED, the
  calls at 0x4b3718..0x4b3786 and the defaults at 0x568730, 0x5685e4,
  0x558064, 0x55804c.
- The mode table at 0x5716c0 holds 13 rows of name, width, height and
  pixel aspect (count at 0x571790): 320x240, 400x300, 512x384, 640x480,
  800x600, 960x720, 1024x768, 1152x864, 1280x1024, 1600x1200, 2048x1536,
  856x480 "(wide)", 1920x1200 "(wide)", every pixel aspect 1.0. VERIFIED,
  the table's bytes.
- `R_GetModeInfo` (0x4b0ec0) fails a mode below -1 or past the table and
  takes mode -1's size from `r_customwidth` / `r_customheight` and its
  aspect from `r_customaspect`. INFERRED, its branches.
- The Video Mode list is stock `ui/options_graphics.menu`
  (`localized_english_pak0.pk3`), a `cvarFloatList` on `ui_r_mode`, so its
  rows are the menu file's, not the engine's. VERIFIED, the menu file.
- Alt+Enter: the window procedure's `WM_SYSKEYDOWN` (0x104) arm tests
  `wParam` 0xd at 0x466e52. VERIFIED, the compares at 0x466c65 and
  0x466e52. Unless `cls.state` (0x155f2c0) is 4 (a map loading), it sets
  `r_fullscreen` to `!r_fullscreen->integer` (`Cvar_SetValue` 0x439960, name
  at 0x55cd5c) and queues `vid_restart\n` (0x55bc8c). INFERRED, the branch
  and the call order.
- `gfxinfo` (0x4b2e40) prints "fullscreen" only when `r_fullscreen` is
  exactly 1. INFERRED, its index expression. Retail's fullscreen is a
  display mode change to the `r_mode` size.

vcod's (`crate::video`, `apply_video_mode` in `lib.rs`):

- `r_mode` reads the same 13 rows. vcod registers `r_mode` -1 and
  `r_customwidth` / `r_customheight` 0; -1 with either at 0 keeps the
  window's own size (1600x900 logical at first start), so a wide size is
  `r_mode -1` with the custom pair (`r_customaspect` is registered and
  ignored). On a CoD1 install the five latch as retail's do
  (`Shell::latch_video_mode`): a set waits for `vid_restart`, Alt+Enter's
  included, and a command-line `+set` takes at start. CoD2's and CoD4's
  stay live.
- `r_fullscreen 1` is a borderless window over the window's monitor at the
  desktop resolution, whatever `r_mode` says. `r_fullscreen 2` is
  exclusive: the monitor switches to its video mode closest to the
  `r_mode` size (the monitor's own size when `r_mode` names none): the same
  size at its highest refresh and colour depth, else the least difference
  in area, then in aspect. Wayland has no exclusive mode, so 2 is
  borderless there. Any other non-zero value reads as 1.
- At start-up the window opens windowed at the asked size and goes full
  screen once it knows its monitor.
- Alt+Enter runs `r_fullscreen <!r_fullscreen>; vid_restart`, so 2 goes to
  windowed and windowed to 1, as retail's boolean flip.
- The 3D view, HUD and menus on a non-4:3 window are `vc_widescreen`'s
  (cod11-hud-protocol.md section 10, `camera::view_fov_x`).
- A menu rect spanning the 640 grid's width or height spans the window's.
  A bordered one stretches as a whole: its fill and four border pieces are
  cut out of the stretched rect (`Painter::window`). Retail scales every
  rect by `vidWidth / 640` (0x416810), which stretches it the same way. No
  stock 1.1, 1.5 or UO menu has a bordered item or menu that spans the
  grid, so only a mod's menus show this (VERIFIED, a scan of their menu
  files).

## 22. The message of the day

A server has two motds; a retail client draws one. 1.1 is
`cgame_mp_x86.dll` and `ui_mp_x86.dll` from the 1.1 install, 1.5 their 1.5
builds, UO `uo_cgame_mp_x86.dll` and `uo_ui_mp_x86.dll`.

- `g_motd` goes out as configstring 14 (UO 15), written by `SP_worldspawn`
  (`cod11-map-cycle.md` 4.5). No client module reads it. 1.1's cgame keeps
  the configstring offsets at `0x301cc0a0`; slot 14's word `0x301cc0d8`
  appears in no instruction (objdump) and nowhere in the decompile.
  VERIFIED. Every call to the getter `0x30021b00` takes a computed range
  index (`+0x20c`, `+0x4bc`, `+0x1c`), and `CG_ConfigStringModified`
  (`0x3002c6b0`) has cases for 0, 3, 5, 6, 8, 11, 12, 13, 15..18 and
  ranges, none for 14. VERIFIED (decompile). 1.5's table is at `0x301cfb20`
  and its slot 14 word `0x301cfb58` appears in no instruction. VERIFIED.
  UO's `CG_ConfigStringModified` (`0x30038e70`) reads 14 as its start time
  and has no case for 15. VERIFIED (decompile).
- The UI reads configstrings through syscall `0x35` only for 0 (the
  serverinfo) and the script menu names. VERIFIED (objdump):

  | version | index 0 callers | getter, its one call, range |
  |---|---|---|
  | 1.1 | wrapper `0x40019510` at `0x40008f12`, `0x4000b657`, `0x4000e6cc` | `0x4000ec00` (slot `0x401c3d54`, +0x74), at `0x4001115d`, `0x49c + i` |
  | 1.5 | `0x40009322`, `0x4000bad7`, `0x4000eebc` | `0x4000f450`, at `0x4001197d`, `0x49c + i` |
  | UO | pushed at `0x4000a42a`, `0x4000d6d3`, `0x40011063` | at `0x400141be`, `0x535 + i` |

  So nothing draws configstring 14 (UO 15), and neither does vcod.
- `g_motd` registers with no flags (`crates/server/src/cvars/registry.rs`,
  `tools/capture_cvars.py`), and the retail `-motd` configstring captures
  (`crates/server/tests/fixtures/configstrings/*-motd*.txt`) hold no motd
  key in serverinfo (0). VERIFIED. So `getinfo` and `getstatus`, built off
  the serverinfo cvars, carry none, and the server info popup (section 10)
  cannot show one. INFERRED.
- The motd a player reads is the server's `scr_motd`, through the 140/204
  cvar mirror (`cod11-hud-protocol.md`, the table's 140..203 row):
  - 1.1's `_teams.gsc` runs `makeCvarServerInfo("scr_motd", "")`, so the
    mirror carries `scr_motd` (180, value 244 in the capture). The four
    team menus (`ui_mp/scriptmenus/team_americangerman.menu`,
    `team_britishgerman`, `team_russiangerman`, `team_germanonly` in
    `pak0.pk3`) draw it in `text_motd`: rect `208 24 216 216`,
    `ORIGIN_MENUWINDOW`, `autowrapped`, `cvar "scr_motd"`,
    `UI_FONT_NORMAL`, `textscale .24`, `textaligny 20`, white,
    `decoration`. VERIFIED (the files, the capture).
  - 1.5's `_teams.gsc` (`pak9.pk3`) copies `scr_motd` into `ui_motd`,
    mirrors that (186, value 250), and re-copies it when `scr_motd` changes
    in its cvar loop; UO's (`pakuo01.pk3`) does the same (225, value 353).
    The menu is `serverinfo_<gametype>.menu` (1.5 `pak8.pk3`, UO
    `pakuo03.pk3`), which the gametypes open before the team menu:
    `text_motd` at `12 66 190 213`, `ORIGIN_MENUWINDOW`, `autowrapped`,
    `cvar "ui_motd"`, `UI_FONT_NORMAL`, `textscale .24`, `textalignx 8`,
    `textaligny 16`, white, `decoration`, below `ui_hostname`. VERIFIED
    (the files, the captures).
  - The cgame's `0x3002bc60` (UO `0x30038430`) sets the mirror and stops at
    the first empty name. VERIFIED (decompile). An empty `scr_motd` still
    has its name, so it mirrors as an empty value and the item prints
    nothing. vcod's `ClientCvars::get` and `::all` stop there too.
- The connect screen (`UI_DrawConnectScreen`, 1.1 `0x4000e4e0`) prints
  `Info_ValueForKey(updateInfoString, "motd")` (key `0x4002e148`,
  `uiClientState_t` field +0x40c, `0x4000e75b`) centred at x 320, y 460,
  scale 0.5, white (`0x4002d7dc`), in every connection state. VERIFIED
  (asm). That string is the Activision motd service's reply, not the game
  server's: `CoDMP.exe` sends `getmotd` to `codmotd.activision.com`
  (`0x40f110`), and `CL_MotdPacket` (`0x410680`) copies the reply into
  `updateInfoString` and its `motd` into `cl_motdString`. VERIFIED
  (decompile). 1.5's and UO's executables carry no `getmotd` string
  (`cod15-protocol-diff.md`), so their connect screens (1.5 key ref
  `0x4000ef4b`, UO `0x400110f1`) print an empty line. INFERRED.
- `UI_SERVERMOTD`'s owner draw (1.1 `0x4000b800`) scrolls `cl_motdString`,
  but every stock `joinserver.menu` (1.1 `pak0`, 1.5 `pak8`, `paka`) keeps
  the item inside `/* */` (section 4). VERIFIED (the files).

vcod sends no `getmotd`, so its connect screen (22.1) draws neither the
Activision motd nor `cl_motdString`.

### 22.1 The connect screen

- `UI_DrawConnectScreen` (`ui_mp_x86.dll` 1.1 `0x4000e4e0`) paints the menu
  `Connect` (`ui_mp/connect.menu`: `menu/art/unknownmap` over 640 x 480), then
  its lines, each centred on x 320 (`0x4000de50`) at scale 0.5 in text style 6.
  VERIFIED (asm). By the connection state:

  | State | y 55 | y 85 |
  |---|---|---|
  | 1, `getchallenge` out | `EXE_CONNECTINGTO` with the address as typed | `EXE_AWAITINGCONNECTION` with the packets sent |
  | 2, `connect` out | the same | `EXE_AWAITINGCHALLENGE` with the packets sent, from 1 again |
  | 3, `connectResponse` in | the same | `EXE_AWAITINGGAMESTATE`, or the download's lines while `cl_downloadName` holds one |

  VERIFIED (asm, and 1.1 filmed against a server that answers late: 1 for 3 s,
  then 2). For the address `localhost` the first line is `EXE_COD_MULTIPLAYER`
  and the version, and there is no second. VERIFIED (asm).
- The server's message (`0x15ce888`: a `print`, or `EXE_AWAITINGCDKEYAUTH` after
  `needcdkey`) stands below state 3 in yellow from y 265, a line each 22,
  broken after a space past the 41st character or after the 59th. VERIFIED
  (asm, the film). A message that is no `exe.str` name shows inside retail's
  red `UNLOCALIZED( )`; vcod draws the text alone.
- 1.5 (`0x4000f0b5` and before) and UO (`uo_ui_mp_x86.dll`, `0x400112d2`) use the
  same places, scale and names. VERIFIED (asm). Not filmed: both refuse a
  `connect` without a CD key in the registry. UO's `menu/art/unknownmap` is a
  picture of its own. VERIFIED (the paks).
- `SCR_DrawScreenField` (0x416dd0) draws the screen in states 1 to 3 while no
  fullscreen menu is up (`UI_IS_FULLSCREEN`). Esc opens `main` (13.1, step 6),
  which is fullscreen, so `main` shows and the join goes on under it. In
  states 4 and 5 the cgame draws the map's picture and the screen goes over it
  without the menu's (argument 1). VERIFIED (decompile).
- vcod: `Ui::connect_screen` over `NetClient::join_stage`.

### 22.2 The loading screen

- `CG_DrawInformation` (`cgame_mp_x86.dll` 1.1 `0x3001fa10`, argument 0) draws
  `levelshots/<mapname>.tga` over 640 x 480 in white, `menu/art/unknownmap`
  for a map without one. Its load bar (`0x30019090`) has the rect 200, 468,
  240, 10 and is drawn one unit inside it: the ground 0.5 grey at alpha 0.3,
  the share done white at 0.3. The same in 1.5 (`0x30020ca0`) and UO
  (`uo_cgame_mp_x86.dll`, `0x3002a530`). VERIFIED (decompile).
- `UI_DrawConnectScreen` with argument 1 goes over it: a black band 0, 0, 640,
  100, the game type's name (6.1; the bare word for one that is not in the
  list) at y 55 and the serverinfo's `mapname` as it is at y 85, both centred,
  scale 0.5, style 6. VERIFIED (decompile, the film).
- The bar's share is the hunk memory in use over `com_expectedhunkusage`, which
  comes from `hunkusage.dat`, the record of an earlier load of that map. A map
  that has no record gets no bar. VERIFIED (decompile). The cgame draws the
  screen again (trap `0x19`) between its `LOADING... %s` steps; about 28
  different pictures on mp_carentan, the first bar at a third. VERIFIED (film,
  1.1 joining a 1.1d server).
- `CG_DrawActiveFrame` (`0x30033980`) goes on drawing it until the first snapshot
  is in. VERIFIED (decompile).
- Every gamestate brings it, so a map change and a demo do too. VERIFIED (film;
  1.5 and UO by a demo of mp_carentan, which has no record and so no bar).
- vcod: `Ui::loading_screen` and `load_bar`. The load holds the frame, so
  `LoadSteps` draws the screen between its steps: at its start, after the
  collision map, the world, the view weapons and the models. The share is the
  time those steps take, not the memory, and the bar always shows.

### 22.3 The download's lines

- `0x4000dea0` in 1.1's UI, below the first line of state 3, whose second line
  it replaces. Three black bands at alpha 0.2 over the whole width: y 239, 240,
  241, heights 85, 83, 81. In each the share done in red at alpha 0.15,
  `int(got / size * 640)` wide and 2, 1 and 0 more. Text at scale 0.5, style 3,
  0.75 grey. VERIFIED (asm, the film):

  | What | x | y |
  |---|---|---|
  | `EXE_DOWNLOADING`, `EXE_EST_TIME_LEFT`, `EXE_TRANS_RATE` | 24 | 265, 290, 315 |
  | the pak with its percentage | 192 | 265 |
  | the time left | 264 | 290 |
  | the rate, a second | 200 | 315 |
  | `EXE_ESTIMATING` until there is a time | centred | 290 |
  | the bytes in brackets | centred | 375, before 4096 bytes 395 |

- Retail cuts the first 8 letters off `main/<pak>`, so `bonneville.pk3` reads
  `neville.pk3`. vcod shows the whole name.
- vcod: `Ui::download_lines`. The rate and the time left are CoD4's code
  (`cod4_hud/connect.rs`, `rates`).

### 22.4 The server's next map

- `loadingnewmap\n<map>\n<gametype>` (out of band) sets `cl_serverloadmap` and
  `cl_serverloadgametype`. Once the snapshots go silent, by the test of
  Connection Interrupted (`cod11-hud-protocol.md` 9.16), `CG_DrawActiveFrame`
  (`0x30033980`) draws `CG_DrawInformation` with argument 1 and nothing else:
  the new map's picture at 0.75, the titles of 22.2 in 0.75 grey, style 3 and
  without the band, and `CGAME_WAITINGFORSERVERLOAD` at y 435. The line is
  centred without its dots, which are `Milliseconds / 750 & 3` in number.
  VERIFIED (decompile; film of a 1.1d server stopped for 6 s after its `map`).
- The first such frame closes the script popups with their responses off and
  sends Esc to the open menu, the closes of `CG_MapRestart`. VERIFIED
  (decompile).
- vcod: `Ui::server_loads_screen`, from `live_frame`.

## 23. The CD key menu

- `ui_mp/cdkey.menu` (`cdkey_menu`, opened from `options_multi`'s
  `cdkeybt`) holds five `ITEM_TYPE_UPREDITFIELD` (15) fields on cvars
  `cdkey1` to `cdkey5`, `maxchars 4` and `maxCharsGotoNext` on the first
  four; `onOpen` runs `uiScript getCDKey`, `onClose` and the Verify button
  `uiScript verifyCDKey`, and `finish_message` shows `ui_cdkeyvalid`.
  VERIFIED (pak0).
- `Item_HandleKey` edits types 4, 9 and 15 alike (`ui_mp_x86.dll`
  0x400139da, 0x40013a42), and `Item_TextField_HandleKey` upper-cases a
  typed character in a type 15 field (`toupper` at 0x400127aa). VERIFIED
  (asm).
- `getCDKey` (0x4000a72c): `trap_GetCDKey` (0x400196f0) into a 17-byte key
  and a 5-byte check, the five cvars set to `""`, then `cdkey1`..`cdkey4`
  from the key's four quarters when it has 16 characters and `cdkey5`
  from the check when it has 4. VERIFIED (asm).
- `verifyCDKey` (0x4000a87e): the first four cvars concatenated are the
  key, the fifth the check; `trap_VerifyCDKey` (0x40019810) decides, and
  `ui_cdkeyvalid` takes the translated `EXE_CDKEYVALID` (0x4002ebc0) and
  `trap_SetCDKey` (0x40019710) runs, or `EXE_CDKEYINVALID` (0x4002eb9c).
  VERIFIED (asm).
- `CL_CDKeyValidate` (`CoDMP.exe` 0x414260): over the key's first 16
  bytes, each sign-extended (`movsx`) and xored into a sum that then runs
  8 rounds of `sum ^= 0x14002` when odd and `sum >>= 1`; the sum printed
  `%04x` (0x5660a8) must equal the check under `Q_stricmpn` (0x44aa90,
  limit 99999). VERIFIED (asm). 1.5 and UO hold the same loop
  (`xor eax, 0x14002` at file offsets 0x15ad4 and 0x16f64). VERIFIED
  (bytes). INFERRED: the same function in both.
- `CLUI_SetCDKey` (0x418170) copies the key and check into `cl_cdkey`
  (0x57ac78, check at 0x57ac9c) and calls `Com_WriteCDKey` (0x436bc0)
  with `main` (a mod's own folder when its UI asks for a unique key),
  which validates again and writes `codkey`: the key and check upper
  cased, then `\r\n// generated by CoD, do not modify\r\n`, `// Do not
  give this file to ANYONE.\r\n` and the Activision line. VERIFIED
  (decompile, strings). 1.5's binary has no such comment strings
  (VERIFIED, bytes); INFERRED: it keeps the key in the registry.
- CoD2's `ui_mp/cdkey.menu` (`iw_06.iwd`) works alike: its exe holds the same
  loop (`CoD2MP_s.exe` file offset 0xb3b44, VERIFIED bytes; INFERRED the same
  function). vcod writes no registry.

## 24. The menu precompiler

VERIFIED, the strings: `CoDMP.exe` 1.1 holds Q3's botlib precompiler
(`l_precomp`) whole: `unknown precompiler directive %s`, `#ifdef without
name`, `misplaced #else`, `define parameters not terminated`, `two the same
define parameters`, `define with misplaced ##`, `stringizing operator
without define parameter`, `recursive define (removed recursion)`,
`define %s missing parms`, `define %s has too many parms`, the `#if/#elif`
evaluator's errors and the `__LINE__`, `__FILE__`, `__DATE__`, `__TIME__`
names, in that file's order. The UI module reads every menu file through it
(Q3's `PC_*` traps), so a menu file gets `#include`, object-like and
function-like `#define`, `#`, `##`, `#undef`, `#if`, `#ifdef`, `#ifndef`,
`#elif`, `#else` and `#endif`, with defines kept per file and its includes.

INFERRED, off botlib's source shape behind those strings:

- A define takes parameters only when its `(` touches the name; `#define G
  (a) b` is an object-like `G` whose body starts with `(`.
- A body loses every token naming its own define ("removed recursion"),
  and a second define of a name replaces the first.
- A call reads its arguments past whitespace and newlines to the `(`,
  splits them at commas outside nested parentheses, and a call with no `(`
  is an error that leaves the name. `#param` is the argument's tokens joined
  with nothing between them, quoted; `a ## b` joins the two tokens. The
  expansion is read again, so the defines it names expand.
- Comments are whitespace to the lexer, so a define's body ends before a
  trailing `//` or `/* */`. A line ending in `\` carries the directive on.
- A `#` token anywhere outside a string or comment starts a directive.

Neither the stock 1.1, 1.5 and UO menus nor the third-party pk3s on hand use
a function-like define or a conditional (a census of every `.menu`, `.txt`
and `.h` under `ui`, 2026-11-17); CoD2's `ui/menudefinition.h` ends its
defines with `//` comments. Every stock `.menu` of 1.1, UO and CoD2 (191 with 1.1, 199 with UO) gives the same tokens through `menu_precomp` as through the object-define expander it replaced (a one-off census, 2026-11-17).

vcod differs on purpose. `vcod_common::menu_precomp` does not split
punctuation into tokens and does not read `$evalint`, `$evalfloat`, `#pragma`
and the `__LINE__` family. Retail stops the file at an error (`#error`, a call
with the wrong argument count); vcod warns and goes on. It bounds a hostile
file (`MAX_OUTPUT`, `MAX_INCLUDES`, `MAX_EXPR_DEPTH`), far above any stock
menu.

