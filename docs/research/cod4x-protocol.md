# CoD4x 21.3: what its server speaks to a client

What a CoD4x dedicated server sends a 1.7 client and a protocol 21 client,
measured on loopback against the project's release binary, and what vcod's
client would need to play on one. `cod4-handshake.md` 13 holds the first
pass (October 2026); this doc extends it with the release binary and goes
past the challenge.

## Sources

- The binary: `cod4x18_dedrun` from the CoD4x server project's GitHub
  release 21.3 (published 2026-11-14), 4764524 bytes, md5
  `543d59bdc5109556460d4562a7481681`, sha256
  `e23593123e84631a31b0324012e806feb49c7fc1e161c3086ac80545062ed02f`.
  ELF i386 PIE, not stripped (symbol names are the binary's own). Banner
  `CoD4 X - linux-i386-custom build 1231 Nov 14 2026`; its `getstatus`
  names revision `63f3e6ac9abf15528a002249e66e9f9d0505f08c`. VERIFIED.
- Addresses are the ELF's link-time virtual addresses (base 0). Code holds
  absolute data addresses (`R_386_RELATIVE` text relocations); only libc
  calls go through `R_386_PC32`, which `tools/re/annotate_func.py`
  resolves. VERIFIED.
- Evidence rule for this doc: the release binary, its disassembly and
  loopback captures of clients against it; section 19 adds one live run
  against public servers. No CoD4x source code in any form was read. The project's user-facing README (features, setup) was read.
- Captures: `tools/cod4x_capture.sh` (section 16), each line
  `<ms> <c2s|s2c|udp|tcp> <peer> <hex>` (`tools/lo_capture.py`). The
  captures stay under the gitignored `tmp/cod4x/`; section 16 says how to
  remake each. A claim marked "VERIFIED live" names the capture.

## 1. Running the release

- Data: the 1.7 install's `main/*.iwd` and `zone/` beside the binary, as
  for `cod4_lnxded` (`cod4-handshake.md` 1). It needs no other library
  than 32-bit `libc`, `libm` and `libstdc++` (`readelf -d`). VERIFIED.
- At boot it tries HTTPS for its `globalconfig.cfg` URL (0x2a7b6c) on
  `raw.githubusercontent.com` (the console logs `mbedtls_ssl_handshake
  returned NET - Connection was reset by peer`), prints its auto-update
  banner (`Current version: 1.8`, `Current subversion: 21.3`, `Current
  build: 1231`) and sends `heartbeat COD-4\n` to
  `cod4master.activision.com`:20810. VERIFIED live (`cap-noauth1`'s
  console and capture; the namespace's hosts file maps every name to
  127.0.0.2).
- It looks for `steam_api.so` (0x2bb092) and for a zone
  `cod4x_patchv2` (0x2c8b9c, loaded by `R_Init` 0x12f4de beside
  `common_mp` unless the mod has its own `mod.ff`). The release ships
  neither; the server logs both missing and runs on. VERIFIED live. Under
  a `fs_game` with no `mod.ff` it stops on the zone instead (7.2.4).
- `sv_pure` defaults to 0 (`getinfo`'s `pure\0`), where 1.7's is 1.
  VERIFIED live.
- A server whose update host or Steam library is reachable may behave
  differently from this one (sections 5 and 15). INFERRED.

## 2. getinfo, getstatus, getchallenge

The answers, each VERIFIED live (`cap-oob-noauth1`, `run-oob-auth`):

- `getinfo xxx`: `infoResponse` with `voice mod hw od hc ki ff pswrd
  shortversion build pure gametype sv_maxclients g_humanplayers clients
  mapname hostname protocol challenge`, in that order. `protocol` is `6`,
  `shortversion` is `x21`, `build` is `1231`. 1.7 sends `kc` where CoD4x
  sends `ki`, and no `shortversion` (`cod4-handshake.md` 2).
- `getstatus xxx`: serverinfo with `version\CoD4 X - linux-i386-custom
  build 1231 Nov 14 2026`, `shortversion\-`, `build`, `branch\master`,
  `revision`, `_CoD4 X Site\http://cod4x.ovh`, `protocol\21`,
  `g_mapStartTime` and `uptime`, then the players.
- `getchallenge 0 "<hex>"`: `challengeResponse <c> <n> 0 xproto 18`. `c`
  is `NET_CookieHash` of the sender's address, so a second request from
  the same address gets the same value; `n` is the request's first
  argument through `strtol`. Format `challengeResponse %d %d 0 xproto 18`
  at 0x10e700, in `SV_GetChallenge` 0x10e6b0. VERIFIED (the instructions
  at 0x10e6dc..0x10e708) and live.
- The answers are the same with `sv_noauth` 0 and 1 (`cap-oob-noauth1`
  against `run-oob-auth`, all keys equal but the start time). Nothing in
  them says whether the server authenticates clients. VERIFIED live.

## 3. connect: what each protocol number gets

`SV_DirectConnect` (0x111580) checks the challenge cookie (0x111606,
`error\nNo or bad challenge for address.\n`), reads `protocol` (0x11164b)
and compares it with the dvar `protocol` (registered at 0x11dff0 by
`Cvar_RegisterInt`, pointer 0xe7e21c0; its value off
`Sys_GetCommonVersion`, live 21). VERIFIED (the instructions at
0x1117bd..0x1117e1, 0x111dd0..0x111dec, 0x1120bb..0x1120c8).

| protocol | Path | Reply |
|---|---|---|
| 21 | the game | `connectResponse ` (with `fs_game`), `Going from CS_FREE to CS_CONNECTED` |
| 7 or less | "Have to fix up old client" (0x2c1484): a zombie relayed to the update host (section 4) | none, then after 18 s the update-backend error |
| 8 | refused | `error\nThis server requires protocol version: 21\nPlease install the unofficial CoD4X-update ...` (0x2c14b8) |
| 9..20 | refused | `... To update to protocol version 21 please look in CoD4X serverlist ...` (0x2c15e0) |
| 22 and up | refused | `... Please restart CoD4 ... {OOBErrorParser protocolmismatch CoD4X- 21}` (0x2c1538) |

The rows for 6, 7, 8, 20 and 21 are VERIFIED live (`run-oob-auth`); the
22 row is VERIFIED (the instructions) only.

- Retail `cod4_lnxded` answers a protocol 21 connect with
  `error\nEXE_SERVER_IS_DIFFERENT_VER\x151.7\n`. VERIFIED live
  (`cap-retail`).
- Password, bans and the full-server queue (`Server is full. %i players
  wait before you.`) answer protocol 21 and old clients alike. INFERRED
  (the strings in `SV_DirectConnect`).

## 4. A 1.7 client on a CoD4x server

- A protocol 6 connect makes a zombie slot (`Going from CS_FREE to
  CS_ZOMBIE`, 0x111d22) and calls `SV_ConnectWithUpdateProxy` (0x11b7f0),
  which resolves `sv_updatebackendname` (default `cod4update.cod4x.ovh`,
  registered at 0x11e833) and sends it `updgetchallenge <n> noguid`, then
  `updconnect "<info>"` with the keys `challenge`, `rtnchallenge`,
  `clchallenge`, `name`, `clremote`, `qport`, `protocol`. VERIFIED (the
  strings and the calls at 0x11b915..0x11bb02). One `updgetchallenge`
  went to 127.0.0.2:27953 for each connect the client resent, 3 s apart.
  VERIFIED live (`cap-legacy`).
- From then on the zombie's packets go to the update host prefixed with a
  long (`SV_PassToUpdateProxy` 0x11b740) and the host's come back through
  `SV_ReceiveFromUpdateProxy` (0x11b670, a packet whose first long is -2,
  0x121eb7). VERIFIED (the instructions). What the host sends the 1.7
  client (the CoD4x client update) was not observed: no host answered.
- With no answer for 18 s (`cmp ecx,0x4650` at 0x111d74) the next connect
  gets `error\nCan not connect to server because the update backend is
  unavailable\nTo join this server you have to install the required
  update manually.\nPlease visit www.cod4x.ovh/clupdate` and the slot is
  freed. VERIFIED live (`cap-legacy`: the error at 18.02 s).
- So a retail 1.7 client does not play on a CoD4x server as 1.7: it is
  handed to the update host or refused. INFERRED (the bullets above).
- Before stage 2, vcod's join (`vcod_cod4::net::conn`, the client's own,
  run as the `cod4_probe` example) stopped at the challenge: `This server
  runs CoD4x (xproto 18) ...`. VERIFIED live (`cap-vcod`). Since 18.3 it
  joins an `xproto 18` server as a protocol 21 client and never as 1.7.

## 5. Client authentication

Scope: this doc records where the server enforces authentication, enough
to detect it. It does not describe or reimplement the exchange.

- `SV_InitSApi` (0x100184) registers `sv_noauth` (bool, default 0, flags
  0x10, `Start the server without client authentication. Unofficial
  clients will be able to join.`). Set, it prints `Running without client
  authentication` and loads nothing; clear, it loads `steam_api.so` and
  takes its `Init` entry. VERIFIED (the instructions at
  0x10019b..0x1003ba). Flag 0x10 is `DVAR_INIT` (command line only), not
  serverinfo. INFERRED.
- The gamestate waits on `SV_ConnectSApi` (0x10049f): with no library
  entry it returns 1, otherwise the library's answer for the slot.
  `SV_SendClientGameState` sends nothing past that call while it returns
  0. VERIFIED (the instructions at 0x10049f..0x1004cd and
  0x11091f..0x110937). So the enforcement lives in a library the release
  does not ship, and an unauthenticated client on such a server would see
  its stats request (7.1) and then no gamestate. INFERRED.
- The side channel (section 7) carries the library's traffic (`cmd` 8,
  0x35448) and an anti-cheat module's (`cmd` 12, `SV_PassNETMessageXAC`)
  and screenshots (`cmd` 0x866). VERIFIED (the dispatch in
  `SV_ExecuteReliableMessage` 0x110fc0). Out of scope.
- This run had no `steam_api.so`, so `sv_noauth` 0 and 1 behaved the same
  past the console line. VERIFIED live (`cap-noauth0`, `cap-noauth1`).

## 6. The protocol 21 join

`cap-noauth1`, a `cod4x_probe` client from `getchallenge` to its spawn.
The rows, each VERIFIED live:

| ms | Dir | What |
|---|---|---|
| 4002 | both | `getchallenge`, `challengeResponse`, `connect` (protocol 21), `connectResponse ` |
| 4011 | s2c | netchan message 1: the two `v` server commands 1.7 also sends |
| 4022 | c2s | side channel: a bare acknowledge |
| 4052 | c2s | netchan message 1: the 16-byte header (section 8) and `clc_EOF` |
| 4061 | s2c | side channel fragment 0: the stats request (7.1) |
| 4322 | c2s | side channel fragments 0..6: the stats, mode 2 |
| 4711..7011 | s2c | side channel fragments: the gamestate, 52112 bytes in 44 fragments of 1200, about one per 50 ms |
| 7062 | s2c | the first snapshot message |

- The client is in the world after its first move with the current
  `sv_serverid`, as on 1.7 (`cod4-netfields.md` 5): the team and class
  answers (`mr`) spawned it and `say` came back. VERIFIED live.
- Past the gamestate every message of the 20 s capture (461) went through
  vcod's 1.7 parser to its last byte with the change of section 10.
  VERIFIED live.

## 7. The reliable side channel

Protocol 21 adds a second sequenced stream beside the netchan, on the same
socket, that carries the stats, the gamestate, downloads and the
authentication and anti-cheat traffic.

- Packet: `long -16`, `short qport`, `long sequence` (-1 for a bare
  acknowledge), `long acknowledge` (the next sequence the sender expects),
  `byte 0`, a selective-acknowledge list (`byte n`, at most 3, then `n`
  pairs of shorts), `short window`, `short length`, then the data. Written
  by `ReliableMessagesTransmitNextFragment` (0xd56b4), read by
  `ReliableMessagesReceiveNextFragment` (0xd5918) after `SV_PacketEvent`
  routes a -16 (0x121ee2). VERIFIED (the instructions) and live: the bare
  acknowledge is the 20 bytes `f0ffffff a40f ffffffff 00000000 00 00
  1400 0000`.
- A fragment holds at most 1200 bytes (0x4b0, 0xd5aca). The window was 20
  both ways. With nothing in flight the sender repeats a bare
  acknowledge 350 ms (0x15e, 0xd57ec) after its last packet; an
  unacknowledged fragment goes again on its window's next lap, not on a
  timer (7.4). VERIFIED (the instructions) and live.
- The stream holds messages, each `long length` then that many bytes
  (`SV_SendReliableServerCommand` 0x10eea0 writes `size - 4` over the first
  long). A message's body opens with `long cmd`. The data is plain: no
  Huffman code and no scramble. VERIFIED (the instructions at
  0x10eea0..0x10eed2, 0x1114fc..0x111520) and live.

| cmd | Direction | Body |
|---|---|---|
| 1 | s2c | the gamestate (section 9) |
| 5 | both | a download (7.2) |
| 9 | s2c | stats request: `byte 0` (`SV_RequestStats` 0x10eef0) |
| 9 | c2s | stats (7.1) |
| 8, 0x35448 | c2s | authentication library data (section 5) |
| 12 | c2s | anti-cheat module data |
| 0x866 | c2s | a screenshot |
| 0x2c49 | c2s | ignored |

The c2s rows are `SV_ExecuteReliableMessage`'s dispatch (0x110fed..0x1110ab),
VERIFIED (the instructions); any other cmd prints `Unknown clientcommand`.
The s2c 1 and 9 rows are VERIFIED live.

### 7.1 Stats

- `SV_SendClientGameState` asks for stats once (`SV_RequestStats`, state
  byte at client +0xa33a1 set to 0xff) and sends no gamestate until they
  came. VERIFIED (the instructions at 0x10ef09..0x10ef6f, 0x11092d).
- The answer, `SV_ReceiveStats_f` (0x10f5b0): `long 9`, `byte mode`.
  Mode 0 marks the stats received with none. Modes 1 and 2 carry `long
  0x2000` and 0x2000 bytes; mode 1 is read and dropped, mode 2 is
  AES-128-CBC (libtomcrypt's `rijndael_*`), the key the connection's
  challenge as four little-endian copies, the IV the four words
  0xeb62114f 0x66996144 0x7341cfa4 0xb9551299. A length other than
  0x2000 drops the client (`Received stats data of invalid length`).
  VERIFIED (the instructions at 0x10f5eb..0x10f81a).
- Mode 0 joined, and the stock scripts kicked the client at connect
  (`Player kicked by scriptadmin`) on its empty stats. A fresh 1.7
  profile's block (`net::stats::Stats::fresh`, `cod4-netfields.md` 10.1)
  in mode 2 played. VERIFIED live (`cap-noauth1`; the mode 0 run is not
  kept).
- The 1.7 out-of-band `stats` packets still get `statResponse`
  (`SV_ReceiveStats` 0x10ece0). INFERRED for a protocol 21 client: the
  capture sent none.

### 7.2 Downloads

- Client to server, `cmd 5` then a sub-op byte through the table at
  0x2c1e60: 0 begin (`SV_BeginDownloadX_f`), 1 done, 2 stop, 3 the blocks
  received (`SV_SelectDownloadBlocksX_f`), 4 www failed, 5 www done, 6
  `SV_WWWDownload_BBL8R_f`, 7 www checksum failed. VERIFIED (the table and
  `SV_ExecuteDownloadCmd` 0x110ef0).
- Server to client, `cmd 5` then: 1 begin (`long` size and
  `SV_WriteChecksumInfo`), 3 an error string, 0 a block (`long` position,
  `short` length, the bytes), 2 a www redirect (`SV_WWWRedirect`: the
  `%s/%s` URL string and two longs). VERIFIED (the writes in
  `SV_WriteDownloadToClient` 0x1102c0 and `SV_WWWRedirect`).
- No download ran in the stage 1 to 3 captures; `cap-dl1` and `cap-dl2`
  hold two (7.2.3). 1.7's netchan download commands (`cod4-handshake.md`
  11) do not appear in this path. INFERRED.

### 7.2.1 The client's asks

Each `cmd 5`, the op byte, then the fields. Each bullet VERIFIED (the
instructions at the addresses named):

- 0, begin: a string, read into client +0x20fc8, 64 bytes
  (0x110c18..0x110c1e). `SV_FileStillActive` (0x1220f0) compares it
  case-blind with each `sv_referencedIwdNames` entry plus `.iwd` and each
  `sv_referencedFFNames` zone's `DB_GetQPathForZone` path. A match marks
  the client downloading (+0x20fc4 = 1); a miss clears the name and sends
  the gamestate again, with no refusal (0x110c26..0x110c53).
- 1, done (`SV_DoneDownload_f` 0x110bc0): the file closed, the mark
  cleared and `SV_SendClientGameState` (0x110bdf..0x110bf1).
- 2, stop (`SV_StopDownload_f` 0x10e9d0): the file closed.
- 3, the bytes wanted (`SV_SelectDownloadBlocksX_f` 0x10ea80): `long`
  position, `long` length, the position held to the file's size and the
  length to what is left past it, the file sought there and the server's
  wait (+0x2102c) cleared (0x10ea98..0x10eb0e). With no file open it is
  ignored, a developer print only (0x10ea8b, 0x10eb28).
- 4, www failed, and 7, www checksum failed (0x110d50, 0x110e20): with
  the redirect marks (+0x21138, +0x2113c) set, both cleared, +0x21140
  set and `SV_SendClientGameState`; without them the client is dropped
  with `Unexpected www download message.` (0x110d5a..0x110e0c,
  0x110e2a..0x110ed4).
- 5, www done (0x110cb0): the marks cleared and the file closed, nothing
  sent (0x110cba..0x110cfb).
- 6 (`SV_WWWDownload_BBL8R_f` 0x110c60): the client dropped with `Client
  dropped to download files` (0x110c98).

### 7.2.2 The server's messages

`SV_WriteDownloadToClient` (0x1102c0) writes each as `long 0` (the length
word `SV_SendReliableServerCommand` fills), `long 5`, the op, the fields.
Each bullet VERIFIED (the instructions at the addresses named):

- Its first call for a name: `FS_VerifyPak` (0xbb3e4) returning 0 drops
  the client with `illegal download request` (0x110350..0x110411); what it
  tests was not read. `sv_allowDownload` off refuses with op 3 and
  `EXE_AUTODL_SERVERDISABLED_PURE\x15%s` under `sv_pure`, else
  `EXE_AUTODL_SERVERDISABLED\x15%s` (0x11039e..0x1105d9); a file
  `FS_SV_FOpenFileRead` opens at size 0 or less refuses with
  `EXE_AUTODL_FILENOTONSERVER\x15%s` (0x110520..0x110567). Otherwise it
  logs `clientDownload: %d : begining "%s"` and sends op 1; with
  `sv_wwwDownload` set, the client's www mark (+0x21134) set and no www
  failure since (+0x21140 clear) it sends op 2 after it in a second
  message (0x11046d..0x110654). On the side channel path it clears
  +0x21140 and waits for op 3 (0x110483..0x11050c).
- Op 1, begin: `long` size, then `SV_WriteChecksumInfo` (0x1201b0): a
  `long 0` and `FS_WriteChecksumInfo`'s (0xbeb82) 0x448-byte record for
  the name, or nothing when it has none (0xbeba6..0xbec83).
- The record, `FS_CalculateChecksumForFile`'s (0xbea14): the name, 64
  bytes (0xbeb1f); the size at +0x40 (0xbeb02); at +0x44 a CRC of each
  2 MiB read, at most 256 (`crc32_16bytes` from 0, 0xbead1..0xbeaf4); at
  +0x444 the CRC run over the whole file (0xbeb0d).
  `SV_CalculateChecksums` (0x120050) makes one at the map's start for
  each `sv_referencedIwdNames` entry (`%s.iwd`) and `sv_referencedFFNames`
  zone and logs `CRC32 for %s is %x Len %d`.
- Op 0, a block: `long` position, `short` length, the bytes
  (0x1107ed..0x110830). Op 3, a refusal: the string (0x110567..0x110583).
  Op 2, the redirect (`SV_WWWRedirect` 0x10e8e0): `%s/%s` of
  `sv_wwwBaseURL` and the name in 256 bytes (0x10e8ef..0x10e90f), `long`
  size, `long` `sv_wwwDlDisconnected` (0x10e938..0x10e967); then the file
  closes and the download mark clears.
- `SV_UserinfoChanged` sets the www mark when `Info_ValueForKey` of
  `cl_wwwDownload` is not null (0x10f990..0x10f9af), and that function
  returns the empty string 0x2ea8d3 for a key the userinfo lacks
  (0xfbc03, 0xfbc33). So every client is marked, and a `sv_wwwDownload`
  server redirects a client whatever its `cl_wwwDownload`. Live in
  `cap-dl2`: the second client's `connect` carried no `cl_wwwDownload` and
  got the redirect. VERIFIED live.
- The records' last word is zlib's CRC-32 of the file: `z_vcodx.iwd`'s
  `1545e8a7` (size 30263) and `mod.ff`'s `b144581c` (89196), as the
  console's `CRC32 for` lines and `zlib.crc32` of the files read, with the
  first chunk's CRC the same (one chunk). VERIFIED live (`cap-dl2`,
  `dl_walk.py`).

### 7.2.3 The transfer

- `SV_EndClientSnapshot` (0x1238b7) calls `SV_WriteDownloadToClient` for
  a client whose state is not 1 once per message it sends it
  (0x1238c6..0x1238f7). Each call sends at most one block: from the
  position held, up to the block size, read off the file; past the bytes
  asked for, or on a failed read, an empty block at the position reached
  and the wait set again (0x110763..0x1107ca, 0x110894). VERIFIED (the
  instructions).
- No block goes while the side channel's unacknowledged fragments hold
  more than twice the larger of the window's bytes (20 × 1200) and 10000,
  48000 bytes (0x1106bc..0x1106eb). The block size is
  `sv_maxDownloadRate` × 1024 over a count of clients and `sv_fps`, held
  under that 48000 over `sv_fps`, at least 1200 and at most 0xffff
  (0x1106a0..0x11075d). VERIFIED (the instructions). At `sv_fps` 20 the
  blocks were 2400 bytes. VERIFIED live.
- `cap-dl2`'s second client, `www` off, each row VERIFIED live:

  | ms | Dir | What |
  |---|---|---|
  | 18350 | c2s | op 0 `mods/vcodx/z_vcodx.iwd` |
  | 18420, 18469 | s2c | op 1 (30263 bytes and the record), op 2 |
  | 19452, 19502 | c2s | op 3 (0, 30263), ignored; op 4 |
  | 21719 | s2c | the gamestate again, no stats request before it |
  | 22762, 22819 | both | op 0, op 1 with no op 2 |
  | 23865 | c2s | op 3 (0, 30263) |
  | 24020..25769 | s2c | 13 blocks, 12 of 2400 bytes and one of 1463, about 150 ms apart |
  | 25819 | s2c | the empty block at 30263 |
  | 26871..32331 | both | `mod.ff` the same way, redirected again |
  | 32520..37970 | s2c | 38 blocks, 37 of 2400 and one of 396 |
  | 38020 | s2c | the empty block at 89196 |
  | 39049 | c2s | op 1 |
  | 41270 | s2c | the gamestate, no stats request before it |

- A 2400-byte block is a 2415-byte stream message, three fragments, so
  about 16 KB a second at 20 fragments a second (7.4). VERIFIED live
  (the arithmetic on the table's sizes and times).
- Most of the rest is the side channel's laps (7.4): an ask or answer
  queued behind the sender's cursor waits up to a lap, about a second, at
  each end (op 0 at 22762 a second after the gamestate; op 3 at 23865 a
  second after the begin). VERIFIED live. The first client, over HTTP,
  took 10.0 s from `connect` to its session, the second 27.2 s. VERIFIED
  live.

### 7.2.4 A mod on the release

- Under `fs_game mods/vcodx` with no `mod.ff` the release stopped on
  `Could not find zone '<basepath>/usermaps/cod4x_patchv2/cod4x_patchv2.ff'`
  after `common_mp`. With a stock fastfile copied in as `mod.ff` it
  loaded `mod` and ran, and logged `CRC32 for` lines for
  `mods/vcodx/z_vcodx.iwd` and `mods/vcodx/mod.ff` from the homepath's
  mod directory: both are referenced at `sv_pure` 0. VERIFIED live
  (`dl-try1`, which keeps the second boot; the first's log is not kept).
- The command line reads `//` as a comment: `+set sv_wwwBaseURL
  http://127.0.0.1:28991` set `http:`, and the redirect read
  `http:/mods/vcodx/z_vcodx.iwd` (`cap-dl1`); quoted, the URL stayed whole
  (`cap-dl2`). VERIFIED live.
- `SV_DirectConnect` refuses a connect with `Connection refused: An
  uncompleted connection from %s has been detected` (0x2c139c) when a
  slot of the same address, with neither the same qport nor the same
  port, is in state 1 or 2 (0x111690..0x1116d1). VERIFIED (the
  instructions). A second client from 127.0.0.1 right after the first's
  `disconnect` got it (a first run of the gate, not kept). VERIFIED live.

### 7.2.5 vcod

- `vcod_cod4::net::download` reads the server's messages
  (`XDownloadMsg`, to the body's last byte) and writes ops 0 to 7
  (`XAsk`). The 1.7 queue (`Downloads`) runs them under
  `with_dialect(Dialect::X21)`: its file rules (`missing_in`, the paths,
  the spool, the checks) as on 1.7, each ask on the side channel, and on
  op 1 one op 3 for every byte of the file. A file whose begin carried a
  record also has to match its CRC-32. A gamestate in place of op 1 ends
  the queue with `The server does not serve <name>`. CoD4x has no ask for
  1.7's `wwwdl ack`, so none goes; `www done` and `www failed` are ops 5
  and 4. The client sends op 3 on a begin that a redirect follows, which
  the server ignores (7.2.1). A file fetched over HTTP that fails those
  checks gets op 7 in place of op 5 (7.2.6).
- `Conn` keeps the server's download messages for `take_side_downloads`
  and sends an ask through `side_download`. The gamestate `Done`,
  `WwwFail` and `WwwChecksumFail` bring gets no `cp` of its own: the
  `cp` goes once, when the cgame is up (`Conn::cgame_up`,
  cod4-netfields.md 14.3.1). Under `sv_wwwDlDisconnected` the joins the
  fetches leave send none; only the last join's cgame sends one
  (`cap-wwwdis-cp`, a run with the `cp` printed). VERIFIED live.
- The netchan's send gate while a file is in flight (`set_downloading`,
  `CA_CONNECTED`, none within 50 ms of the last packet, then
  `cl_maxpackets`; `cod4-netfields.md` 14.1, 14.3) is 1.7's client's and
  runs on a protocol 21 join as well, since the netchan is 1.7's (8). That
  CoD4x's client paces its netchan the same is INFERRED: no CoD4x client
  binary was read. 1.7's two packets at a file's empty block
  (`DownloadEvent::Flush`) answer a block over the netchan; on CoD4x the
  blocks and the asks ride the side channel, which the netchan's packets
  do not hurry (7.4), so the queue sends none there. INFERRED (7.2.3 and
  7.4).
- The gate, `cod4x_live_download_fetches_the_mods_files` (capture
  `cap-dl2`): see 18.5.

### 7.2.6 Op 7, a bad file over HTTP

- `SV_WWWDownload_ChkFail_f` (0x110e20) is `SV_WWWDownload_Fail_f`
  (0x110d50) with its own warning. With both redirect marks set, it
  prints `Client '%s' reports that the redirect download for '%s' had
  wrong checksum.` (0x2c11e0), clears the download mark, closes the
  file, clears the name and both marks, sets the www failure mark
  +0x21140 and calls `SV_SendClientGameState` (0x110e70..0x110ed4);
  without them it drops the client with `Unexpected www download
  message.` (0x110e2a..0x110e5b). VERIFIED (the instructions).
- The marks: +0x21138 set by `SV_WWWRedirect` (0x10e92b), +0x2113c once
  the redirect's message went (0x110654). Op 5 clears both
  (0x110cf1..0x110cfb), so an op 7 after op 5 drops the client: op 7
  goes in op 5's place. VERIFIED (the instructions).
- The next op 0 gets op 1 and no redirect, the failure mark being set
  (0x110476), and clears it (0x1104d3), so the file after it is
  redirected again. VERIFIED (the instructions).
- vcod: a file fetched over HTTP on a connected join that fails
  `Current::check` (the announced size, the listed size or iwd checksum,
  the record's CRC-32) gets op 7, its spool is removed and it goes back
  on the queue for the gamestate. 1.7's client has no such ask, and a
  1.7 join still ends on it. A disconnected fetch (7.2.8) has no server
  to tell and ends the join as before.
- Live, `cap-dl4`'s third client `vcodxc`, whose HTTP root held the iwd
  with one byte flipped, each row VERIFIED live:

  | ms | Dir | What |
  |---|---|---|
  | 43976 | c2s | op 0 `mods/vcodx/z_vcodx.iwd` |
  | 44049, 44096 | s2c | op 1, op 2 |
  | 45024, 45074 | c2s | op 3 (ignored), op 7; the server's warning |
  | 47298 | s2c | the gamestate again |
  | 48274, 48348 | both | op 0, op 1 with no op 2 |
  | 49326 | c2s | op 3 (0, 30263) |
  | 49499..51297 | s2c | 13 blocks and the empty block at 30263 |
  | 52268..53376 | both | `mod.ff` redirected, fetched over HTTP, op 3, op 5, op 1 |
  | 55597 | s2c | the gamestate |

  The client was in the world 15.8 s after `connect`, its files byte for
  byte the server's, and the HTTP server saw two GETs from it.

### 7.2.7 A refusal

- Under `sv_allowDownload 0` the client's first op 0 got op 3,
  `EXE_AUTODL_SERVERDISABLED\x15mods/vcodx/z_vcodx.iwd` (`sv_pure` 0),
  and the console `clientDownload: 0 : "mods/vcodx/z_vcodx.iwd" download
  disabled` with no newline (0x2c0f94). VERIFIED live (`cap-refused1`:
  op 0 at 8852, op 3 at 9295).
- After op 3 the server clears the download mark and the name, closes
  the file and drops no one (0x110592..0x1105ba): the client stays
  connected until it leaves. VERIFIED (the instructions).
- vcod ends the join with the refusal as `JoinError::Refused`, which the
  front end puts in the install's words, and sends `disconnect`; it asks
  for no other file. The server logged one `download disabled` line and
  `Player vcodxr^7, 0 dropped: EXE_DISCONNECTED` at once, 5.3 s after
  the join began. VERIFIED live (`cap-refused1`).
- Before that, the download step dropped the connection without
  `disconnect`, and the slot stayed until the server's exit dropped it
  (`cap-refused0`). VERIFIED live. Any end of the download step now sends
  `disconnect` (`play::cod4::join`'s `fetch_missing`), as `CL_Disconnect`
  (`iw3mp.exe` 0x469776..0x46978d) sends it; that 1.7's error drop goes
  through it is INFERRED.

### 7.2.8 `sv_wwwDlDisconnected`

- With `sv_wwwDlDisconnected 1` the redirect's last long is 1, and the
  client answers with op 6 after op 3. VERIFIED live (`cap-wwwdis1`).
- Op 6 (`SV_WWWDownload_BBL8R_f` 0x110c60) drops the client with `Client
  dropped to download files` (0x2c1138), after an `unexpected wwwdl`
  warning when the redirect marks are clear (0x110c6a..0x110c9e).
  VERIFIED (the instructions). The server answered the client's next
  packets with an out-of-band `disconnect`, five in `cap-wwwdis1`.
  VERIFIED live.
- `SV_DirectConnect`, for each slot of the connect's address
  (0x111690..0x111731): the same qport or the same port in state 2 is
  rejected with no answer (`Rejected connection from %s. DoS attack
  detected by emulating client 1.8`, 0x2c1350, a developer print); in any
  other state the slot is dropped silently and `reconnected: %s` printed.
  Neither the same qport nor port, in state 1 or 2, refuses the connect
  (7.2.4). VERIFIED (the instructions). That a dropped slot sits in
  state 1 until `sv_zombieTime`, 2 s, frees it (18.4) is INFERRED.
- `cap-wwwdis0`, before the fix: the HTTP fetch landed before op 6 left
  the side channel's queue, vcod sent `disconnect` (`dropped:
  EXE_DISCONNECTED`) and connected again on a new qport, refused with
  `Connection refused: An uncompleted connection from 127.0.0.1:42599
  has been detected`. VERIFIED live.
- vcod now waits, up to 3 s, until the side channel has every message
  acknowledged, op 6 among them, then sends `disconnect` and joins again
  on the qport of its first connect (`play::cod4::join`'s `new_qport`,
  one per connect, as `Netchan_Init`'s is one per process). In
  `cap-wwwdis1`, each row VERIFIED live:

  | ms | Dir | What |
  |---|---|---|
  | 7804 | c2s | op 0 `mods/vcodx/z_vcodx.iwd` |
  | 8218, 8268 | s2c | op 1, op 2 with flags 1 |
  | 8852, 8902 | c2s | op 3, op 6; the server drops the client |
  | 10861..11294 | s2c | five out-of-band `disconnect`s |
  | 11294 | c2s | `getchallenge` from a new port; `reconnected: 127.0.0.1:59154` |
  | 15500..16604 | both | `mod.ff` the same way, dropped again |
  | 18634 | c2s | the third join; all files in, the gamestate at 21818 |

  The client was in the world 18.9 s after the first `connect`, its
  files byte for byte the server's. The 1.7 client's `reconnect` on the
  same qport is INFERRED (the Q3 lineage's `net_qport`).

### 7.3 The packets in the captures

- None of the 487 side channel packets of `cap-noauth1` and `cap-two`
  carries a selective acknowledge, and the byte after the acknowledge is 0
  in each. VERIFIED live. vcod's reader (`net::reliable::Packet`) still
  takes up to 3 pairs, as section 7 reads the writer.
- Each direction numbers its fragments from 0: the stats request is the
  server's fragment 0 and the gamestate its 1..44; the client's mode 2
  stats are its 0..6, of which it resent 4..6 after the server
  acknowledged 4. VERIFIED live (`handshake-x21.txt`).
- Every packet re-encodes to its datagram from its fields, and the
  stream's messages (`long` length, body) reassemble from the fragments in
  sequence order. VERIFIED live (`x21_join_decodes_and_reencodes`).

### 7.4 The sender and the receiver

The release's own side channel code, which `vcod_cod4::net::reliable::Link`
ports. Each bullet VERIFIED (the instructions at the addresses named):

- `ReliableMessageSetup` (0xd5f09) sets the window `+0x14` to 20
  (0xd5f7b), the send ring `+0x4` and the receive ring `+0x51c` to 32
  fragments (0xd5f8c, 0xd5f93) and `+0x52c` to 4 (0xd5f82).
- `ReliableMessageSend` (0xd5d98) cuts a message into fragments of 1200
  bytes and a last shorter one (0xd5e37..0xd5ebf), each marked unsent
  (`+0x4b4` -1, 0xd5e6e), and grows the send ring when the message does
  not fit (`ReliableMessageChangeSendBufferSize`, 0xd5e24).
- `SV_SendClientMessages` (0x1250d5) calls `ReliableMessagesFrame` with
  the server time for each client every frame (0x125188), then
  `SV_ReceiveReliableMessages`. `ReliableMessagesFrame` (0xd621b) skips a
  frame more than 250 ms after the last (`cmp ecx,0xfa` at 0xd623c) and
  otherwise calls `ReliableMessagesTransmitNextFragment` once per 1000
  of `elapsed ms * window` plus the remainder it keeps at `+0x514`
  (0xd6244..0xd6291): 20 packets a second.
- `ReliableMessagesTransmitNextFragment` (0xd56b4) sends one packet a
  call. With nothing in flight it sends a bare acknowledge once 350 ms
  passed since the last packet (0xd574a..0xd57f1). Otherwise it sends the
  fragment at its cursor unless that one was selectively acknowledged
  (0xd5710), then moves the cursor on by one, back to the oldest
  unacknowledged fragment once it reaches that plus the window
  (0xd571c..0xd572f). There is no per-fragment timer: an unacknowledged
  fragment goes again on the cursor's next lap, about a second later.
- `ReliableMessagesReceiveNextFragment` (0xd5918) drops a packet whole,
  its acknowledge too, when its sequence is 4 or more past the next one
  expected (0xd5960..0xd5971), or when its acknowledge is past the oldest
  unacknowledged plus the window (`Illegible reliable acknowledge`),
  behind it (`Too old reliable acknowledge`) or past the newest sent
  (`Invalid reliable acknowledge`, 0xd5977..0xd59f8). It reads the
  window short and ignores it (0xd5ab4), refuses a fragment over 1200
  bytes (0xd5aca), and a selective acknowledge is (offset from the
  acknowledge, count), refused past the window (0xd5a59..0xd5a86).
- The cursor does not go back when a message is queued, so the first lap
  of a new message can start past its first fragment: in a first run of
  18.3's gate (not kept) the gamestate's fragments came 2..20 and 1 a lap
  later, and the receiver's limit of 4 dropped 5..20 until then. In
  `cap-join1` the cursor started at 1 and the last of 44 fragments was
  acknowledged 2.7 s after the challenge. VERIFIED live. That the CoD4x
  client runs this same code, its limit of 4 included, is INFERRED.
- Owner decision, 2026-11-25: vcod's receiver keeps the limit of 4
  (`reliable::RECEIVE_AHEAD`), as the server's code has it, though after a
  skipped fragment it drops the rest of that lap and so can slow a join
  by a lap, about a second.

## 8. Netchan, scramble, Huffman, the client header

- Server to client: 1.7's netchan, scramble and static Huffman code
  (`cod4-handshake.md` 4). Every server message of `cap-noauth1` and
  `cap-two` unscrambled and Huffman-decoded with vcod's 1.7 code.
  VERIFIED live.
- `Huffman_InitMain` (0xcb50a) stores a finished 513-node tree as
  constants, as 1.7's builder does. VERIFIED (the instructions). Its
  weights are not compared row by row; the live decode is the check.
- Client to server: `long sequence`, `short qport`, then a plain header of
  four longs, `serverId`, `messageAcknowledge`, `reliableAcknowledge`,
  `configDataAcknowledge` (16 bytes where 1.7 has 9 with a one-byte
  `serverId`), then the scrambled Huffman block. `SV_PacketEvent` reads
  the four (0x121f1b..0x121f7c) and keeps the largest config acknowledge.
  VERIFIED (the instructions) and live: the server took the probe's
  messages, spawned it and echoed its `say`.
- The block's scramble is 1.7's: the low bytes of `serverId`, the
  challenge and `messageAcknowledge` XORed for the seed, keyed on the
  server command the client acknowledges (`SV_Netchan_Decode` 0x122711).
  VERIFIED (the instructions at 0x122726..0x12278b).
- `SV_ExecuteClientMessage` (0x112b70) tests `(sv.serverId ^ header
  serverId) & 0xffffff00` (0x112bea..0x112bf5): non-zero means the
  client still holds an old gamestate, and the gamestate is sent again
  once its `messageAcknowledge` passes the one it came in. VERIFIED (the
  instructions). The ops are 1.7's: 3-bit `clc_move`, `clc_moveNoDelta`,
  `clc_clientCommand`, `clc_EOF` (0x112c0a..0x112c73). VERIFIED (the
  instructions) and live.

## 9. The gamestate

- It goes as side channel `cmd 1`, not as a netchan message. Before it
  the netchan carries the pending server commands and `svc_EOF`. VERIFIED
  (`SV_SendClientGameState` 0x110a99..0x110b6e) and live.
- Body after `long 1` (`SV_WriteGameState` 0x11eb70), each VERIFIED (the
  instructions) and live in `cap-noauth1`:
  - `byte 1`, `long serverCommandSequence`;
  - `byte 2`, `long count`, then `count` times `long index` and a big
    string. Every slot of 0..4882 (0x1313 slots) is sent, empty ones too:
    4883 in the capture;
  - `byte 3` and an entity delta per baseline, 1.7's format but for
    section 10 (62 baselines);
  - `byte 11` client config per connected client (section 11);
  - `byte 7`, then `long configDataSequence`, `long clientNum`, `long
    checksumFeed`, `long 0`. The feed equalled the console's
    `SV_SpawnServer checksum feed`.
- 1.7 sends a `short` count with a 1-bit or 12-bit index and leaves out a
  slot holding its `constantConfigStrings` default (`cod4-handshake.md`
  5.1). Its mp_crash gamestate also holds 62 baselines. VERIFIED
  (`handshake-1.7.txt`).
- The gamestate was 52108 bytes against 12730 decompressed on 1.7.
  VERIFIED live. It goes through a 0x20000-byte buffer (`MSG_Init` at
  0x110aaf). VERIFIED (the instructions).

### 9.1 The strings and the trailer

- A slot's string goes out whole: slot 2258, the weapon list, is 1486
  bytes on mp_crash. A reader that keeps 1024 bytes of a string (the
  research probe's first `MSG_ReadString`) drops its tail; read to its NUL,
  the gamestate re-encodes byte for byte. VERIFIED live (`cap-noauth1`'s
  `rel-2-1.bin`, `handshake-x21.txt`).
- The `long` after `checksumFeed` was 0 for both clients of `cap-two`, and
  the second client's gamestate held `byte 11` entries for clients 0 and 1
  and `configDataSequence` 2, the first's 1. VERIFIED live (`cap-two`).

## 10. The delta codec

- The netfield tables are 1.7's: every row of the entity (all 18 eType
  tables through `netFieldList` 0x364b80), player, client, objective,
  hudelem and archived-entity tables has 1.7's offset, bits and change
  hint. Only names differ (`netname` for `name`,
  `lerp.u.vehicle.team` for `teamAndOwnerIndex`). VERIFIED (each table
  dumped by its symbol and diffed against `tools/re/cod4_netfields.py
  --rows` of `cod4_lnxded`).
- The origin codes -92, -91, -90 (entity `lerp.pos.trBase`, hudelem x, y,
  z) are a whole float off the byte cursor: `MSG_WriteOriginFloat`
  (0xd26d8) and `MSG_WriteOriginZFloat` (0xd26ee) call `MSG_WriteFloat`
  (0xd1786, four bytes at `cursize`), and the field writer's table at
  0x2b761c sends `bits + 100` = 8, 9, 10 there (0xd2bf5, 0xd2c0b). 1.7
  sends 7 or 16 bits against `CS_MAPCENTER` (`cod4-netfields.md` 2).
  VERIFIED (the instructions). Baseline 77 on mp_crash reads -235.1,
  1394.7, 230.2 where 1.7's rounds to -235, 1395, 230. VERIFIED live
  (`cod4x_probe --gamestate` on `cap-noauth1`'s `rel-2-1.bin`,
  `--baseline17` on `handshake-1.7.txt`; `play_dump --baselines` prints
  the same words as hex, with `--x21` for the first).
- Every other code reads as 1.7's: with only the origin arm changed,
  vcod's 1.7 reader took all 461 messages of `cap-noauth1` to their last
  byte. VERIFIED live. The change used for that measurement, in
  `delta.rs`'s `Code::read`, was one arm reading the long:
  `Code::Origin(_) if origin_floats() => r.read_long() as u32,` with
  `origin_floats()` an env switch. The codec now reads and writes the long
  by dialect (18.1).
- `MSG_WriteAngle16` (0xd1c89) truncates `f * 65536 / 360`
  (`cvttss2si`), where 1.7's server adds 0.5 first; the reader is the
  same. VERIFIED (the instructions); baseline 77's yaw 101.7609 against
  1.7's 101.7664 shows it live.

### 10.1 The origin's equality test

- `MSG_ValuesAreEqual` (0xd25b4) takes the codes -92..-90 (`bits + 100`
  in 8..10, `cmp edx,0x7` / `jg` at 0xd25dc) to `cvtss2si` of both floats
  (0xd2669..0xd267b): rounded under the MXCSR mode, half to even by
  default, where 1.7 compares `floor(f + 0.5)` (`cod4-netfields.md` 2).
  VERIFIED (the instructions). So the server skips an origin whose two
  values round alike and otherwise sends the whole new float. INFERRED
  (with section 10's writer).
- vcod's writer in the 21 dialect sends the float but picks the fields
  with 1.7's test, so a snapshot it writes need not match this server's
  choice of fields. vcod-server speaks only 1.7 (18).

## 11. Client config data (svc 11)

- `SV_WriteClientConfigInfo` (0x1234e2): `byte 11`, `long
  configDataSequence` (left out in the gamestate, where the argument is
  -1), `byte clientNum`, the player's name string (client +0x2b8) and a
  second string (client +0x2dc). VERIFIED (the instructions). The second
  string was empty in every capture; that it is a clan tag is INFERRED.
- `SV_BeginClientSnapshot` (0x123849) writes, after the server commands of
  every snapshot message, one `svc 11` per config entry newer than the
  client's `configDataAcknowledge`, from a ring of 4096 (`and 0xfff`),
  once the client has acknowledged its gamestate (state byte +0xa33a2
  above 1). VERIFIED (the instructions at 0x123558..0x1235ed,
  0x12389f..0x1238ad).
- An acknowledge more than 4095 behind the sequence, or ahead of it, stores
  `svs.configDataSequence - MAX_CONFIGDATACACHE >= cl->configDataAcknowledge`
  (0x2c6b00) or `svs.configDataSequence < cl->configDataAcknowledge`
  (0x2c6b4c) at client +0x380 and sends nothing. VERIFIED (the
  instructions at 0x12358e, 0x12359d). That +0x380 is a drop reason is
  INFERRED.
- Live (`cap-two`): when a second probe joined, the first's messages
  opened `0b 02000000 01 "vcodx1002" "" 06 ...` and kept doing so while it
  sent `configDataAcknowledge` 1. vcod's 1.7 parser stops at op 11
  (illegible). VERIFIED live.

### 11.1 The client's acknowledge

- In `cap-two` every message to the first client from message 135 on
  carries that entry, 327 of them, after its server commands and ahead of
  `svc_snapshot`. VERIFIED live (`a.log`; the 13 of `two-x21-first.txt`).
- vcod's client keeps the newest `configDataSequence` it read, the
  gamestate's or an `svc 11`'s (`parse::Client::config_data_ack`), and its
  header sends that. The server then stops repeating the entry: in
  `cap-join1` the first client got the second's entry 2 in one message
  and in none after its header carried 2. VERIFIED live
  (`cod4x_live_join_spawns_and_leaves`). The second client's leave sent
  the first no entry. VERIFIED live.

## 12. Configstrings

- The slots 1.7 uses keep their numbers and contents on mp_crash:
  serverinfo 0, systeminfo 1, fog 9, map centre 12, dvar names from 20,
  values from 148, localized strings from 309, models from 830, effects
  from 1598, menus from 1970, materials from 2002, the weapon list 2258.
  VERIFIED live (`cap-noauth1`'s gamestate against `handshake-1.7.txt`).
- Slot 2 reads `cod21 ` where 1.7's reads `cod`. VERIFIED live.
- The table runs to 4883 slots; 2442..4882 were all empty here. What CoD4x
  puts past 2441 is not known. VERIFIED live (the empties).
- Later changes come as 1.7's `d <index> <string>` server commands
  (`d 824`, `d 251`, `d 11`, `d 1343`). VERIFIED live.
- Systeminfo carries `sv_serverid` as a plain number (257 in
  `cap-noauth1`) and `sv_referencedFFNames` without
  `cod4x_patchv2` here (section 15). VERIFIED live.

## 13. Server commands

The capture's server commands were all 1.7's (`v`, `f`, `H`, `G`, `t`, `u`,
`L`, `J`, `a`, `C`, `d`, `s`, `h`, `w`). VERIFIED live. Commands CoD4x adds
for its own client were not looked for; open (section 17).

## 14. The server browser

- A CoD4x row looks like a 1.7 row to 1.7's browser: `infoResponse`'s
  `protocol` is 6. VERIFIED live. vcod tells it apart by `shortversion`
  in `infoResponse` and `protocol`/`version` in `statusResponse`
  (`vcod_cod4::net::browser::info_is_cod4x`, `Status::is_cod4x`; the
  front end's filter `ui_browserShowCoD4x`, `cod4-front-end.md` 7). 21.3's
  answers still match those keys. VERIFIED live.
- `kc` (killcam) is `ki` in CoD4x's `infoResponse`, so vcod's killcam
  filter read 0 on every CoD4x row. VERIFIED live. Since 18.4 a CoD4x row
  reads `ki`.
- No answer says whether the server needs authentication (section 2).
  VERIFIED live.

## 15. What CoD4x servers rely on client-side

- The CoD4x client update: a 1.7 client reaches it only through a
  server's update proxy (section 4). The project's README says the update
  is proprietary and Windows-only. vcod cannot take it and has no use for
  it on an `sv_noauth 1` server. INFERRED (the README and section 4).
- `cod4x_patchv2.ff`: a server that has it loads it with the common zones
  (`R_Init` 0x12f4de). Whether it then appears in `sv_referencedFFNames`
  and the client must hold the same zone is not measured: the release
  does not ship it and nothing here could fetch it. INFERRED; open. The
  release here references `code_post_gfx_mp common_mp mp_crash` and no
  CoD4x zone. VERIFIED live (`cap-join1`). Were the name there, vcod's
  `download::missing_files` would not fetch it (it fetches only fastfiles
  under the server's `fs_game` or `usermaps/`) and the join would go on
  without the zone's assets. INFERRED (the code).
- `xbase_00.iwd`: the server reads its certificates from it
  (`InitCA Attempting to read certificates from file main/xbase_00.iwd`).
  Whether clients are asked for it is not known. INFERRED; open.
- A mod server's assets come through the downloads of 7.2: the gate of
  18.5 fetched a mod's iwd and `mod.ff` both ways. VERIFIED live.

## 16. Tools and captures

- `tools/cod4x_capture.sh SERVER_BIN OUTDIR [CLIENT_CMD]` runs the server
  (or 1.7's `cod4_lnxded`) in a rootless user, net, mount and pid
  namespace, the install bind-mounted read-only, every master and update
  name mapped to 127.0.0.2, and `tools/lo_capture.py` logging `lo`. It
  waits for `getinfo` to answer, runs `CLIENT_CMD` with `$ADDR`, then
  stops everything. `PORT` (28990), `MAP`, `CAP_SECS`, `SERVER_SETS`.
- `cod4x_probe` is the protocol 21 client of section 6,
  `crates/cod4/examples/cod4x_probe.rs` at commit `e4203eef5`: the
  recipes that name it, here and in the fixture headers, run there. For a
  new capture `cargo run -p vcod-cod4 --example cod4_probe -- HOST:PORT
  OUT.txt` joins a CoD4x server too, with `--team`, `--class` and `--cmd
  "SECS TEXT"`; it leaves without a word unless a `--cmd "SECS
  disconnect"` says so. `cargo run -p vcod-cod4 --example play_dump --
  CAPTURE.txt --x21 --cs --baselines` prints such a capture's gamestate.
- `python3 -I tools/cod4x_fixture.py LOG OUT --peer ADDR --until MS
  --note TEXT...` cuts a fixture out of a capture: one client's lines up to
  a time, rebased, under `#` notes.
- The captures, each `COD4_DIR=<1.7 install>` and the release binary as
  `BIN`:

  | Capture | `SERVER_SETS` | `CLIENT_CMD` |
  |---|---|---|
  | `run-oob-auth` | | `oob_walk.py $ADDR 6 7 8 20 21 22` |
  | `cap-oob-noauth1` | `+set sv_noauth 1` | `oob_walk.py $ADDR 21` |
  | `cap-legacy` | | `legacy_walk.py $ADDR 30` (a 1.7 join, connect every 3 s) |
  | `cap-vcod` | | the `cod4_probe` example, `--secs 5` |
  | `cap-noauth1`, `cap-noauth0` | `+set sv_noauth 1` / `0` | `cod4x_probe $ADDR <dir> --secs 20 --stats fresh --cmd '2 mr {sid} {menu:team_marinesopfor} autoassign' --cmd '3.5 mr {sid} {menu:changeclass} assault_mp,0' --cmd '8 say hello'`, with the origin change of section 10 built in |
  | `cap-two` | `+set sv_noauth 1` | two `cod4x_probe`s, `--qport 1001` and, 6 s later, `--qport 1002` |
  | `cap-retail` | (`cod4_lnxded` as `BIN`) | `oob_walk.py $ADDR 21 6` |
  | `cap-join1`, `cap-join2` | `+set sv_noauth 1` | the test `cod4x_live_join_spawns_and_leaves` run inside, `COD4X_OUT` naming the directory (18.3) |
  | `cap-vcod-probe` | `+set sv_noauth 1` | `vcod --game cod4 --game-dir <1.7 install> --net-probe $ADDR --team allies --probe-secs 15` |
  | `cap-withheld1` | `+set sv_noauth 1` | the test `cod4x_live_withheld_gamestate_times_out` run inside (18.4) |
  | `cap-dl1`, `cap-dl2`, `cap-dl3`, `cap-dl4` | `+set sv_noauth 1 +set fs_game mods/vcodx +set sv_wwwDownload 1 +set sv_wwwBaseURL "http://127.0.0.1:28991"` (`cap-dl1` unquoted, 7.2.4) | the test `cod4x_live_download_fetches_the_mods_files` run inside (18.5; `cap-dl4` with the op 7 client, 7.2.6) |
  | `cap-refused0`, `cap-refused1` | `+set sv_noauth 1 +set fs_game mods/vcodx +set sv_allowDownload 0` | the test `cod4x_live_download_refused_ends_the_join` run inside (7.2.7; `cap-refused0` before the `disconnect`) |
  | `cap-wwwdis0`, `cap-wwwdis1`, `cap-wwwdis-cp` | as `cap-dl2` with `+set sv_wwwDlDisconnected 1` | the test `cod4x_live_www_disconnected_reconnects` run inside (7.2.8; `cap-wwwdis0` before the fix, `cap-wwwdis-cp` with a print at each `cp`, not committed) |
  | `dl-try1` | `+set sv_noauth 1 +set fs_game mods/vcodx`, `CAP_SECS=3` | none: the boot with `mod.ff` (7.2.4) |

  `oob_walk.py` and `legacy_walk.py` are throwaway scripts beside the
  captures (getchallenge and connect per protocol; a 1.7 join resending
  `connect`). `dl_walk.py LO_TXT` prints each client's side channel `cmd 5`
  messages both ways with their times, the begin's record decoded.

## 17. Still open

- What an authenticating server (Steam library loaded) does to a protocol
  21 client that sends no authentication data: waits forever, drops it,
  or tells it why. Only a server with that library shows it.
- The CoD4x-only server commands and side channel messages a stock server
  sends its own client during play, past the ones seen here.
- `cod4x_patchv2.ff` and `xbase_00.iwd` on a real install (section 15).
- A `sv_pure 1` server's `cp` on protocol 21 (the download is 7.2.3).
- What the configstrings past 2441 hold on a server that uses them.
- A public server's gamestate: needs stats sent to one of section 19's
  two servers without the library.

## 18. Design proposal

Target: vcod's client joins and plays on CoD4x servers that run `sv_noauth
1` (or with no Steam library), the protocol 21 wire above. Out of scope:
client authentication, the anti-cheat and screenshot traffic, the CoD4x
client update, and vcod-server speaking protocol 21.

Each stage ends with its gate green; the hours are agent-hours.

1. **Protocol 21 codec** (4-6 h). A wire choice in `vcod_cod4::net`
   (1.7 or CoD4x 21) that the delta reader, gamestate parser, snapshot
   parser and client writer take: origin codes as floats (10), the side
   channel gamestate (9), `svc 11` in snapshots and the
   `configDataAcknowledge` it drives (11), the 16-byte client header (8),
   4883 configstring slots without defaults (9, 12). Gate: committed
   fixtures cut from `cap-noauth1` and `cap-two` (the side channel
   messages and the netchan messages) decode to their last byte and
   re-encode byte for byte, as `handshake-1.7.txt` does now; the 1.7
   fixtures stay green.
2. **Side channel and join** (6-8 h). `Conn::join` sends protocol 21 on an
   `xproto` challenge, runs the side channel (fragments, acknowledges,
   window, resend), answers the stats request and takes the gamestate
   from it. Gate: an ignored live test against the release binary under
   `tools/cod4x_capture.sh` (an env var names the binary, as `COD4_LNXDED`
   does) that joins, picks a team and class, spawns and leaves, with the
   message order of `cap-noauth1`; the 1.7 join gates unchanged.
3. **Refusal and browser** (3-4 h). A server that never sends the
   gamestate after the stats (an authenticating one, section 5) ends the
   join with a plain reason after a timeout; the browser lists CoD4x rows
   by default, marks them, reads `ki` for the killcam column. Gate: a
   live test against the release with the side channel's gamestate
   withheld (a relay that drops `cmd 1`), and the browser test's fake
   master listing a CoD4x row.
4. **Downloads** (4-6 h). 7.2's download over the side channel and its
   www redirect, through the existing `download` module's file rules.
   Gate: a live test downloading a mod's iwd from the release binary
   running `fs_game mods/<mod>`, its bytes against the file.

Questions for the owner:

- Reach. The 2026-11-12 scan found no `getstatus` advertising `sv_noauth`,
  and section 2 shows none would: the dvar is not serverinfo. The only
  test is a join attempt: an authenticating server would leave the client
  without a gamestate after its stats (section 5, INFERRED). How many
  public CoD4x servers run without authentication is unknown, possibly
  none. Is a client that joins only those worth stages 1-4? Measured in
  section 19: 2 of 40 servers.
- Stats. Stock gametypes kick a client with no stats, so playing needs
  mode 2, an AES-128-CBC block keyed on the connection's challenge (7.1).
  This is the stats transport, not authentication, but it is a cipher
  CoD4x added. In scope?
- Measuring reach needs one join attempt against public CoD4x servers,
  which the project's rules forbid today. Allow a one-off, listed set?
  Done once, 40 servers (section 19).
- `cod4x_patchv2.ff`: if real servers reference it, a vcod client without
  the CoD4x install cannot pass the fastfile check. Find out from a real
  server's systeminfo (`getstatus` does not show it) before stage 2?

### 18.1 Stage 1: the codec

- `vcod_cod4::net::wire::Dialect` (`V17`, `X21`) names the wire the codec
  reads: `PROTOCOL_17` (CoD4, protocol 6) or `PROTOCOL_X21` (CoD4,
  protocol 21, `shortversion` `x21`, 4883 slots). `Dialect::of` maps a
  `WireId` back, so CoD4 1.7, CoD4x 21 and CoD1 1.5 stay apart.
- The dialect rides `delta::Ctx` (origins, section 10), `parse::Gamestate`
  (the table's size and defaults, the gamestate's form, section 9, 12),
  `parse::Client` (`svc 11` and `config_data_ack`, section 11,
  `take_side_gamestate` / `write_side_gamestate`), `clmsg::ClientHeader`
  (the 9- or 16-byte head, section 8) and `capture::Session` (the side
  channel through `net::reliable`, section 7). `Client::new` and
  `Session::new` stay 1.7, whose bytes are unchanged.
- Gate: `handshake-x21.txt` (`cap-noauth1`, 11.2 s from the challenge)
  and `two-x21-first.txt` (`cap-two`'s first client, 7.3 s) walk in the 21
  dialect: every side channel packet and message (stats request, mode 2
  stats, gamestate), every server message (224 and 209) to its last byte
  and every client message with its header re-encode byte for byte.
  VERIFIED live (`net_decode::x21_join_decodes_and_reencodes`,
  `x21_client_config_rides_the_snapshots`). The 1.7 fixtures walk as
  before, their client headers now re-encoded too. VERIFIED live.
- The stats cipher is not in the codec: `reliable::StatsMsg` carries the
  mode 2 block as bytes. `handshake-x21.txt`'s client stats are a fresh
  profile (`net::stats::Stats::fresh`) under the challenge in its
  `challengeResponse`, a test vector for stage 2's AES-128-CBC. VERIFIED
  live (the probe's recipe).

### 18.2 What stage 2 takes from stage 1

- `Conn` builds `Client::with_dialect(Dialect::X21)` on an `xproto`
  challenge and connects with `PROTOCOL_X21`'s version; `send` already
  writes the 16-byte header from `Client::config_data_ack` by the client's
  dialect.
- A side channel driver over `reliable::{Packet, Inbound, frame}`: the
  resend (350 ms), the window (20), the acknowledge (`Inbound::next`) and
  fragmenting at `MAX_FRAGMENT`, none of which the codec times.
- The stats answer: `StatsMsg { mode: 2, block }` with the block
  encrypted as 7.1 says; the cipher is stage 2's.
- `conn::apply_configstrings` resets its applied sequence on an
  `Op::Gamestate`, which the 21 dialect never parses from the netchan: the
  side channel gamestate needs the same reset.
- What the client does with `Client::client_configs` (names beside the
  scoreboard's) is open.

### 18.3 Stage 2: the side channel and the join

- `Conn::join` reads the `challengeResponse`: no `xproto` joins as 1.7;
  `xproto 18` (`conn::XPROTO`, every CoD4x server of section 19 sent 18)
  connects with protocol 21 (`PROTOCOL_X21`) and the same userinfo
  otherwise, builds `Client::with_dialect(Dialect::X21)` and sends no
  out-of-band stats; any other `xproto` is refused before `connect` with
  `This server runs a CoD4x vcod does not know (xproto N) ...`. A
  connect refused with `protocolmismatch CoD4X- N` (section 3's row 22)
  reads `This server needs CoD4x protocol N; vcod speaks CoD4x protocol
  21.`
- The side channel is `reliable::Link`, section 7.4's sender and
  receiver: 20 packets a second off the frame time, the cursor's laps,
  a bare acknowledge 350 ms after the last packet when nothing is in
  flight, a packet 4 past the next fragment or with a bad acknowledge
  dropped whole. `Conn::poll` routes a `-16` datagram to it before the
  netchan and runs its frame once a poll.
- The stats request is answered in mode 2 with the profile's stats
  block, the one 1.7's seven packets carry (`Join::stats`, or the
  `fs_game` one through `Join::stats_for`), a fresh profile's without a
  profile. The cipher is RustCrypto's `aes` 0.8 and `cbc` 0.1
  (`reliable::StatsMsg::mode2`); it gives `handshake-x21.txt`'s mode 2
  block from a fresh profile and the capture's challenge. VERIFIED
  (`net_decode::x21_join_decodes_and_reencodes`).
- The gamestate message goes into the client
  (`Client::take_side_gamestate`), `cp` is queued as on 1.7, and
  `Conn::poll` returns it as a `Received` holding `Op::Gamestate` alone
  with an empty `msg`, which a demo recording skips. The configstring
  sequence `apply_configstrings` keeps starts at the gamestate's
  `serverCommandSequence`, and any `d` the netchan brought past it while
  the fragments came is applied to the new table
  (`a_side_gamestate_takes_the_newer_configstring_commands`).
- Before the gamestate the client's messages carry its commands and
  `clc_EOF` under serverId 0, as the probe's did. The server sends no
  snapshot until the client's first move: a client that sent none got 30
  s of 9-byte messages after its gamestate. VERIFIED live (a first run
  of the gate, not kept).
- Messages other than the stats request and the gamestate (a download,
  `cmd 8`) are logged and left. Since 18.5 a download goes to the queue.

The gate, `cod4x_live_join_spawns_and_leaves` (`tools/cod4x_capture.sh`
on the release with `sv_noauth 1`, mp_crash; capture `cap-join1`), each
result VERIFIED live:

- Client A, a bare `Conn`: challenge, `challengeResponse`, `connect`,
  `connectResponse`, the server's first netchan message and the client's
  ahead of the stats request, the stats in fragments 0..6, the gamestate
  in 1..44, the last acknowledged 2.7 s after the challenge, then the
  first snapshot after the gamestate: section 6's order.
- Client B, the client's session: team `allies` and class
  `assault_mp,0` answered through the menus, spawned with `m16_gl_mp`, 60
  snapshots in the next 3 s, left with `disconnect`. The server logged
  both clients connecting and dropping with `EXE_DISCONNECTED`, and no
  reliable acknowledge error, unknown client command or kick.
- B's join brought A one `svc 11` entry, which stopped once A's header
  acknowledged it (11.1).
- `vcod --game cod4 --net-probe` against the same server (capture
  `cap-vcod-probe`): joined, answered the team and class menus, spawned,
  279 snapshots in 15 s at 20 a second, no warning in the log.

Left for later stages: the browser and the authenticating server's
refusal (stage 3: a server sending `cmd 8` is not told apart yet, the
join waits for a gamestate that never comes and ends on the session's
30 s `no gamestate`; done in 18.4), downloads over `cmd 5` (stage 4, done in 18.5), a demo recorded
on a CoD4x server (the writer is 1.7's), `Client::client_configs` in the
scoreboard, and a map change on a CoD4x server, which no run made.

### 18.4 Stage 3: the refusal and the browser

- The refusal. `Conn::poll` ends a protocol 21 join at the first side
  channel `cmd 8` (`reliable::CMD_AUTH`) that comes before the stats
  request and the gamestate, with `conn::AUTH_REFUSAL`: `This CoD4x
  server requires CoD4x client authentication, which vcod does not
  support.` Nothing past the message's `cmd` is read, nothing answers it
  and no stats go. The client first sends `disconnect` in three netchan
  messages, as the reach probe did (19.1); `Conn::disconnect` sends it
  before the gamestate on protocol 21 now.
- The gate for it, `cod4x_join::an_authenticating_server_is_refused_before_the_stats`,
  replays `auth-x21.txt`, one of section 19's 35 `cmd 8` servers cut at
  its stats request, the address replaced: the join ended at the first
  `cmd 8`, the client's side channel carried only bare acknowledges, and
  three netchan messages followed. VERIFIED (the replay).
- The fallback. A gamestate not in `conn::GAMESTATE_WAIT`, 15 s, after
  the stats went ends the join with `conn::NO_GAMESTATE`, `disconnect`
  sent first. The largest gamestate the 0x20000-byte buffer holds (9) is
  110 fragments, 5.5 s at 20 a second (7.4). VERIFIED (the arithmetic on
  the instructions' numbers). In `cap-join1` the last of 44 gamestate
  fragments came 2.5 s after each client's first stats fragment.
  VERIFIED live. That 15 s also covers the laps a lost fragment or the
  cursor costs on a real link is INFERRED.
- The server sets no bound of its own on that wait. `SV_CheckTimeouts`
  (0x11f720) drops a client by the time of its last packet, per state:
  1 after `sv_zombieTime` (default 2, registered at 0x11e2fb), 2 after
  16 s (`lea ecx,[eax-0x3e80]` at 0x11f754), 3 after `sv_connectTimeout`
  (default 90, 0x11e2d9), 4 after `sv_timeout` (default 40, 0x11e2b7),
  each once five checks in a row found it late (`+0x21158`, `cmp
  eax,0x5`). VERIFIED (the instructions at 0x11e2a7..0x11e300 and
  0x11f720..0x11f8de). A joining client keeps sending, so none of them
  ends its wait. INFERRED.
- The gate for it, `cod4x_live_withheld_gamestate_times_out` (capture
  `cap-withheld1`), runs the release with `sv_noauth 1` behind a relay
  that drops every server side channel fragment past the stats
  request's. The session's join ended 15.07 s after it began with
  `NO_GAMESTATE`; the relay dropped 292 fragments, the server's laps over
  the 44, about 20 a second; the server logged the client connecting and
  `dropped: EXE_DISCONNECTED`. VERIFIED live. The stage 2 gate passed on
  the same build. VERIFIED live. That drop came only at the server's own
  exit, after its `Received signal: Terminated`, in `cap-withheld1` and
  `cap-withheld2`: the `disconnect` sent after the wait freed no slot,
  and the gate checks the connect alone since. VERIFIED live. That the
  server drops the commands of a client that has not acknowledged the
  gamestate it sent is INFERRED (the Q3 lineage's serverId test).
- An authenticating server whose library sent nothing before the stats
  request would get the stats and meet the fallback. None of section
  19's 35 did. VERIFIED live (19.3).
- The browser lists CoD4x rows in all three sources by default:
  `ui_browserShowCoD4x` (vcod's cvar) defaults to 1, and 0 hides them as
  it did. A vcod config stamped before 2 that holds 0 takes 1
  (`cod11-console.md` 8). The name column reads `[CoD4x] <hostname>`,
  1.7's own columns kept (`cod4-front-end.md` 7). `ServerInfo::kc` reads
  `ki` on a CoD4x row (14), so the killcam filter (`ui_browserKillcam`)
  holds it as a 1.7 row. Nothing in the list says whether a row joins:
  no answer shows authentication (2, 14); the join's refusal does.
- The gate for it, `cod4_browser_lists_and_marks_cod4x_servers`: a fake
  master lists a stock row (`kc\1`) and a CoD4x one with 21.3's
  `infoResponse` keys in their order and `ki\1`. Both show, `[CoD4x] x
  host` is drawn, the CoD4x row's killcam is 1, the killcam filter at 1
  keeps both and at 0 drops both, and `ui_browserShowCoD4x 0` drops the
  CoD4x row in Internet and in Local. VERIFIED (the test).

### 18.5 Stage 4: downloads

- A protocol 21 join runs 1.7's download queue over the side channel
  (7.2.5): the files `download::missing_in` lists, each asked for with op
  0 and fetched over the www redirect or as blocks, then op 1 and the
  gamestate it brings, `cp` answered again. vcod's 1.7 rules stay: no
  stock `main` iwd, nothing outside the install, the size, the listed
  iwd checksum and, new here, the record's CRC-32 checked before the
  rename.
- The gate, `cod4x_live_download_fetches_the_mods_files`
  (`tools/cod4x_capture.sh` on the release with `sv_noauth 1`, `fs_game
  mods/vcodx`, `sv_wwwDownload 1` and a loopback HTTP server on the mod's
  homepath; capture `cap-dl2`), each result VERIFIED live:
  - The mod: a generated iwd of two files (30263 bytes) and a copy of the
    stock `code_post_gfx_mp.ff` as `mod.ff` (89196), written under the
    server's homepath before its boot (7.2.4).
  - Client one, `cl_wwwDownload` on: both files redirected
    (`Redirecting client 'vcodxh' to http://127.0.0.1:28991/...`),
    fetched over HTTP, op 5 for each, op 1, the gamestate; in the world
    10.0 s after `connect`.
  - Client two, `cl_wwwDownload` off, while the first stays in (7.2.4):
    each file redirected, op 4 (`reported that the http download of '...'
    failed, falling back to a server download`), the gamestate, then the
    file in blocks over the side channel (7.2.3); in the world 27.2 s
    after `connect`.
  - Both clients' files landed byte for byte the server's, both spawned
    with `m16_gl_mp`, the HTTP server saw only the first client's two
    GETs, and the server logged both leaving with `EXE_DISCONNECTED` and
    no `illegal download request`, `Unexpected www` or kick.
- With 1.7's send gate of `cod4-netfields.md` 14.1 and 14.3 on the
  netchan (7.2.5) the gate passed again (capture `cap-dl3`): in the world
  7.7 s and 26.7 s after `connect`. VERIFIED live.
- Since run live (2026-11-26): a refusal (`sv_allowDownload 0`, 7.2.7,
  gate `cod4x_live_download_refused_ends_the_join`),
  `sv_wwwDlDisconnected 1` (7.2.8, gate
  `cod4x_live_www_disconnected_reconnects`) and a bad file over HTTP
  answered with op 7 (7.2.6, the download gate's third client). A CRC-32
  mismatch over the side channel is a unit test,
  `a_cod4x_file_comes_in_the_bytes_asked_for`.

## 19. Public reach, 2026-11-23

A one-off, owner-approved measurement of how many public CoD4x servers let
a protocol 21 client without authentication reach its gamestate. Capture
directory `tmp/cod4x/reach-2026-11-23/` (gitignored): `serverstatus.json`
(the master list), per server `sNN/` (`result.json` with the `getstatus`
fields and the join's end point, `probe.log`, `wire.txt` with every
datagram), `summary.md`, and `loopback-check/` (the same join against the
release under `tools/cod4x_capture.sh`). Driver and aggregation:
`tmp/cod4x/scripts/reach.py`, `reach_summary.py`. No addresses or player
names here.

### 19.1 Method

- The list: one fetch of the CoD4x HTTP master's `serverstatus.json`,
  463 entries (422 `alive`, 41 `dead`, 30 passworded, 2 full). Its `build`
  field: 1154 on 197, 1153 on 117, 1229 on 28, 1231 on 25, the rest spread
  over 30 other values. VERIFIED live (`serverstatus.json`).
- The pick: alive, IPv4, not passworded, not full, alternating entries
  with and without humans from a seeded shuffle. Each got one `getstatus`
  (skipped on no answer, a password or a full server), then one join:
  `cod4x_probe HOST:PORT DIR --stats none --until-stats --secs 12 --name
  player --log DIR/wire.txt`, 3.5 s between servers. 41 servers got a
  `getstatus`; one did not answer it and was not joined; 40 were joined.
  VERIFIED live (`run.log`).
- The join stops at the stats request (`cmd 9`, 7.1) and sends no stats,
  so no server can send a gamestate (7.1: `SV_SendClientGameState` sends
  none until they came). Then three netchan messages carrying `disconnect`.
  On the release that freed the slot before any gamestate (`Player
  player^7, 0 dropped: EXE_DISCONNECTED`). VERIFIED live (`loopback-check`).
- The userinfo, the same for every server: `cg_predictItems 1
  cl_punkbuster 0 cl_anonymous 0 color 4 head default model multi snaps 20
  rate 25000 name player protocol 21 challenge <c> qport 4660`. VERIFIED
  live (each `probe.log`'s `userinfo` line).
- Every join ended within 12.4 s; no server answered with an error, a ban
  or a `disconnect`. VERIFIED live (`summary.json`).

### 19.2 What the order up to the stats request shows

- `SV_SendClientGameState` calls `SV_ConnectSApi` (0x110923), then
  `SV_RequestStats` (0x11092d), and only then tests the two results
  (0x110935, 0x11093d). The stats request goes out whatever the library
  answers. VERIFIED (the instructions at 0x11091f..0x11093f).
- The binary's own reliable messages are the gamestate (1), downloads (5)
  and the stats request (9). Two callbacks also call
  `SV_SendReliableServerCommand` for a loaded module:
  `SAPI_SendReliableServerCommand` (0xff6a7, the authentication library's)
  and `XACHLP_SendReliableServerCommand` (0x12efe0, the anti-cheat
  module's). VERIFIED (the call sites at 0xff6cf, 0x10ef60,
  0x11050c..0x110872, 0x110b6e, 0x12f008).
- `SV_ConnectXAC` runs at 0x110a3d, past the stats test, so the anti-cheat
  module cannot speak before the stats request. VERIFIED (the
  instructions).
- On 35 of the 40 servers the side channel carried two `cmd 8` messages,
  8 and 24 bytes, then the 5-byte stats request. The release with no
  library sent the stats request alone (`loopback-check`). VERIFIED live.
- So the two `cmd 8` messages are the authentication library's answer to
  `SV_ConnectSApi`, sent before `SV_RequestStats`, and a server that sends
  them has the library loaded and `sv_noauth` 0 (section 5: `sv_noauth 1`
  loads nothing). INFERRED. Their contents were not read.
- That separates the two kinds of server without sending stats: `cmd 8`
  before the stats request means authentication. A server that sends only
  `cmd 9` runs without the library, so `SV_ConnectSApi` returns 1 and the
  stats alone should release the gamestate, as on the release. INFERRED.
- Whether the library ever admits a client that sends it nothing (section
  17) is still not measured: no stats went to any server.

### 19.3 Counts

| Outcome | Servers |
|---|---|
| challenge (`xproto 18`), `connectResponse`, side channel, two `cmd 8`, stats requested | 35 |
| challenge (`xproto 18`), `connectResponse`, side channel, stats requested, no `cmd 8` | 2 |
| `challengeResponse` without `xproto`, `connectResponse`, then out-of-band `requeststats` | 1 |
| challenge, no `connectResponse` within 3 s | 1 |
| no `challengeResponse` within 3 s | 1 |
| gamestate received | 0 (no stats sent) |

Each row VERIFIED live (`summary.json`, the `probe.log`s).

- The 35 `cmd 8` servers: 23 on a mod (`fs_game` set), 12 on `main`; 24
  with players, 11 empty; builds 1154 (15), 1153 (7), 77 (3), 1222, 1227
  (2 each), 7, 1165, 1199, 1203, 1207, 1221 (1 each); 28 linux, 7 Windows
  (`version`), 13 of the linux ones a `custom` build. VERIFIED live.
- The 2 without `cmd 8`: both linux `custom` builds and both empty; one
  build 1154 on `main`, one build 0 (`Jan  1 1980` in `version`) on a
  promod mod. VERIFIED live.
- The out-of-band `requeststats` server's `version` opens `CoD4 X Mixed`.
  Before its `connectResponse` it printed `Unknown how to auth client` four
  times, and then repeated `requeststats` on the 1.7 path (7.1's last
  bullet) until the probe left at 12 s. VERIFIED live. That it takes 1.7
  clients beside protocol 21 ones is INFERRED from the name and the
  1.7-form challenge.
- All 40 report `protocol 21` in `getstatus`; 39 run `sv_pure 1` (the
  release defaults to 0, section 1). VERIFIED live.
- Gametypes: `war` 20, `dm` 7, `sd` 6, `surv` 2, `deathrun` 2, one each of
  `cj`, `gg`, `tranzit`. VERIFIED live.

### 19.4 What it means for section 18

- A stage 1-4 client without authentication reaches at most 2 of the 40
  sampled servers (5%), both empty at the time. Over the list's 396 joinable
  entries (alive, open, not full) that is about 20 servers, with a wide margin on a
  sample of 2. INFERRED.
- The `cmd 8` test works before stats, so the client can tell an
  authenticating server and refuse with a reason at the stats request,
  without the timeout of stage 3. INFERRED (19.2).
- `cod4x_patchv2.ff`: not measured. No gamestate arrived, so no
  `sv_referencedFFNames` was read. The two candidates are the only
  servers where sending stats would show it; that needs a second approval.
- 39 of 40 run `sv_pure 1`, so stage 2 meets the pure check on almost
  every server it reaches. VERIFIED live (the count); its protocol 21 form
  is open (section 17).
