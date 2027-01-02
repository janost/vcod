# Call of Duty: United Offensive 1.51 (protocol 22) against CoD 1.1 and 1.5

What United Offensive 1.51 changed against 1.1 and 1.5, and what vcod does
with it. The transport is 1.1's: netchan, XOR scramble, Huffman, connect
compression, svc/clc framing, snapshot shape, configstring transport. The
assets load through vcod's parsers unchanged. Everything above that moved:

- the netfield tables grew, gained a per-entity table switch and a 16-bit
  angle encoding;
- the playerState carries sprint and vehicle fields and twice the HUD
  elements;
- the configstring blocks were rebased;
- the game added vehicles, sprint, deployable MGs, artillery, three
  gametypes and about 45 script builtins.

Contents: 1-8 wire and protocol, 9 vehicles, 10 gametypes, 11 movement, 12
weapons and items, 13 script API, 14-16 assets, UI, sound, 17 scope
(historical), 18-19 the client, 20-22 the server, 23 HTTP downloads, 24 the
systeminfo.

## Sources

| Binary | md5 | Role |
|---|---|---|
| `coduo_lnxded` 1.51b | `ab76f7d54388fc1ef0823b328f6fb4ec` | retail Linux server, stripped; netfield tables, codec, query and connect strings |
| `uo/game.mp.uo.i386.so` 1.51b | `a4ffc2bfc3ae7af0b2374a23db3fa8ee` | game module with dynamic symbols (`gamedate: Feb 10 2005`) |
| `CoDUOMP.exe` 1.51 | `928dd08dc169bd85fdd12d2db28def70` | client engine; the client's copies of the tables and the codec |
| `uo/uo_cgame_mp_x86.dll` 1.51 | `d83491ca20c375783a2da610e69f6431` | client game |
| `uo/uo_game_mp_x86.dll` 1.51 | `116baa157416da174b47312464a6daff` | Windows server game |
| `uo/uo_ui_mp_x86.dll` 1.51 | `f2bdbd326be38c61050de4844b86040e` | UI module |

Paks: `uo/pakuo00..07.pk3`, `uo/localized_english_pakuo00..02.pk3` and
`uo/uomappack00.pk3`, layered over a 1.5 `main/` (section 1). The 1.1 and
1.5 counterparts are in `cod11-events-and-fx.md` and `cod15-protocol-diff.md`.

Addresses in `coduo_lnxded` and `game.mp.uo.i386.so` are `nm` / ELF virtual
addresses. Ghidra's import of the `.so` sits 0x10000 higher; Ghidra labels
for the `.so` are quoted as such. `CoDUOMP.exe` addresses are virtual at
0x00400000, cgame ones at 0x30000000.

Method: `tools/re/netfields.py` (with a table address and count) and
`tools/re/netfield_diff.py` on both servers and `CoDUOMP.exe`; Ghidra
exports of `coduo_lnxded`, `CoDUOMP.exe`, `uo_cgame_mp_x86.dll` and
`game.mp.uo.i386.so`; live loopback traffic between the retail UO server and
`crates/common/examples/handshake_probe.rs` at commit `e4203eef5`, a decoder
older than vcod's own. Assets went through vcod's own loaders (bsp, xmodel,
xanim, shader, efx, weapon, menu, sound alias, gsc).

## 1. Running the retail UO server

- `COD_VERSION=uo tools/run_server.sh [map] [+set ...]` runs it. Its header
  names the binary, the homepath holding `uo/game.mp.uo.i386.so`, and the
  32-bit `libstdc++.so.5` it needs (the same Debian `libstdc++5` i386 copy
  as 1.5b). `COD_DIR` holds both the 1.5 `main/` and the UO `uo/`. As with
  1.5, point it at symlinks to the stock paks when the install carries
  third-party `zzz_*` pk3s. VERIFIED (ports 30811-30813, `mp_cassino` dm and
  `mp_arnhem` ctf).
- Search order: `<homepath>/uo`, the `uo/` paks, `<homepath>/main`, the
  `main/` paks, then the localized paks, newest pak first (`FS_Startup` log
  line, VERIFIED). A UO map's art is split across both directories.
- Stock pak names are hexadecimal like 1.5's: `%s/pak%x`, `%s/pakuo%x`,
  `%s/pakuo0%x`, `%s/mp_pak%x` (strings in `coduo_lnxded`, VERIFIED).
- A non-pure server on `mp_cassino` references `uo/pakuo07 uo/pakuo04
  uo/pakuo03 uo/pakuo01 uo/pakuo00 main/pak9 main/pak8 main/pak5 main/pak4
  main/pak0` (`sv_referencedPakNames`, configstring 1, VERIFIED). `pak8` and
  `pak9` exist only in 1.5, so a UO client needs a 1.5 base install.
- Retail's master is `coduomaster.activision.com`; CD keys go to
  `coduoauthorize.activision.com` (strings in `CoDUOMP.exe` and
  `coduo_lnxded`, VERIFIED). That master on 20510 answered `getservers 21`,
  `22` and `24 full empty` with an empty `getserversResponse`, `23` with 6 addresses, `1`
  and `6` with 46 and 69 (live, VERIFIED). vcod's browser does not ask it: a
  UO install asks `master.cod.pm:20610` for its own protocol
  (`net::master::UO_MASTER`, `getservers`).

## 2. Protocol number and queries

- `getinfo` and `getstatus` report `protocol\22`; `getstatus` reports
  `shortversion\1.51` and `gamename\CoD:United Offensive` (live, VERIFIED).
- `infoResponse` keys are built at `coduo_lnxded` 0x809392e (VERIFIED). Their order
  is the call order (INFERRED):

  | Key | Sent when | Source |
  |---|---|---|
  | `challenge`, `protocol`, `hostname`, `mapname` | always | |
  | `clients` | nonzero | |
  | `sv_maxclients`, `gametype` | always | |
  | `pure` | 1 | |
  | `minPing`, `maxPing` | nonzero | |
  | `fs_game` | set | |
  | `sv_allowAnonymous` | nonzero | |
  | `pswrd` | `g_password` set | |
  | `ff`, `kc`, `timeoutsAllowed`, `jps`, `tnk` | its cvar nonzero | `ff` `scr_friendlyfire`, `kc` `scr_killcam`, `jps` `scr_allow_jeeps`, `tnk` `scr_allow_tanks` (VERIFIED, the `Cvar_VariableString` arguments) |
  | `hw` | always | constant 1 (VERIFIED) |
  | `pb` | always | `sv_punkbuster` (INFERRED) |
  | `mod` | always | `sv_referencedPakNames` compared with `fs_basegame` (INFERRED); 1 on the stock non-pure server |

- A connect with `protocol` 1, 6 or 21 gets
  `error\nEXE_SERVER_IS_DIFFERENT_VER\x151.51\n` (live, VERIFIED). vcod's
  client connects with its install's protocol (22 on a UO install) and
  refuses a server of the other game (`Transport::same_game`,
  `NetClient::connect_from`); the net probe still switches to 1.51 through
  `Cod1Wire::by_short_version` (`net::other_version`).
- `challengeResponse <n>` is one integer, as on 1.1 and 1.5 (live,
  VERIFIED).

## 3. Handshake, netchan and codec

A connect with `protocol\22` built by vcod's 1.1 code (`build_connect`,
Huffman from byte 12) is accepted. vcod's 1.1 `Netchan`, `Huffman` and
`MsgReader` read the gamestate and snapshots after it, and the 1.1 client
header (`[u32 seq][u16 qport][u8 serverId][i32 messageAck][i32 reliableAck]`
and the scrambled Huffman block) takes the client from `CS_PRIMED` to
`CS_ACTIVE` (live, `developer 1` server log, VERIFIED). Unchanged:

- connect compression, netchan fragments (1300-byte fragments of the 14 KB
  gamestate), the server-to-client decode and the client-to-server XOR
  scramble (`SV_Netchan_Decode`, `coduo_lnxded` 0x809578a, is 1.1d's
  0x808de60 with struct offsets moved, INFERRED (decompile));
- `MSG_WriteBits` LSB first one bit at a time (0x8080188), raw bytes,
  shorts and longs at `readcount` (0x80804dc, 0x8080569, 0x80805b9), the
  13-bit float selector biased by 0x1000 (INFERRED (decompile));
- svc ops 1..8 and clc ops 0..3; the gamestate body (`svc_configstring`
  index short and big string, `svc_baseline`, `svc_EOF`, then `clientNum`
  and `checksumFeed`); the snapshot header (`serverTime` long, `deltaNum`
  byte, `snapFlags` byte, no areamask); the entity stream ended by 1023 in
  10 bits; the clientState stream gated by one bit each
  (`SV_WriteSnapshotToClient`, 0x8096673, INFERRED (decompile); the live parse
  ends each message at `svc_EOF` with only the last byte's padding left,
  VERIFIED);
- the usercmd key (`checksumFeed ^ messageAck ^
  Com_HashKey(serverCommand[reliableAck], 32)`, 0x808d8af) and
  `MAX_CONFIGSTRINGS` 2048 (`CoDUOMP.exe` 0x4014c6, `configstring >
  MAX_CONFIGSTRINGS`), INFERRED (decompile).

What changed is inside the struct delta (`MSG_WriteDeltaStruct`,
`coduo_lnxded` 0x8081b38, field writer 0x8081850; readers `CoDUOMP.exe`
0x44b280 and its callers):

- **Field type -100, an angle.** A field with `bits` -100 carries the zero
  flag, then a raw short of `angle * 65536 / 360` truncated toward zero
  (0x8080815, constant 182.044 at 0x80e292c, stored by `fistp` under control
  word 0xc00, VERIFIED (the instructions)). Ghidra prints that store as `ROUND`;
  rounding it is the trap (`net::codec::ANGLE_BITS`). VERIFIED live: a
  ladder-capped view of 350 reaches the client as -1821, -10.003052
  (`mp_ship-dm-ladder-turn-uo.txt`, cod11-mantle.md, "The ladder yaw cap").
  The zero flag goes by the bits: the writer compares the word with 0 as an int
  (0x8081998; CoD2 1.3's 0x806951b and 0x806a447 too, VERIFIED (the
  instructions)), so -0.0 goes out as a sent 0. 1.1 sends the same fields as floats (bits 0 in its tables, VERIFIED). It
  applies to `apos.trBase[0..2]` in the main entity table, ten fields of the
  alternate table and `viewangles[0..2]` in the playerState.
- **A table-select bit.** After the 10-bit entity number the writer puts one
  bit, set when `to->eType == 12` (callback 0x8081d54). The writer
  (0x8081d9a) and the client reader (`CoDUOMP.exe` 0x44b45e) pick the
  alternate table on it. An entity is `[number 10][alt 1][removed 1][changed
  1][lc byte][fields]`; 1.1 has no `alt` bit (VERIFIED decompile and live:
  both mp_cassino tank baselines decode with `alt 1`, eType 12).
- Integer, float and zero-flag rules are 1.1's (VERIFIED decompile and the
  live decode).

## 4. Netfield tables

`coduo_lnxded` holds the tables back to back, so `netfields.py`'s scan runs
them together. Starts and counts come from the code that pushes them
(VERIFIED (the instructions)):

| Table | `coduo_lnxded` | `CoDUOMP.exe` | Count | Pushed at |
|---|---|---|---|---|
| entityState | 0x080e11a0 | 0x0058ec68 | 60 | 0x8081e1a, `CoDUOMP.exe` 0x44af66 |
| entityState, eType 12 | 0x080e1480 | 0x0058ef38 | 60 | 0x8081dce, `CoDUOMP.exe` 0x44af7f |
| archived entity | 0x080e17c0 | 0x0058f208 | 68 | 0x8081eb9 |
| clientState | 0x080e1c40 | 0x0058f538 | 22 | 0x8081f39 (6-bit number, leading bit) |
| playerState | 0x080e2260 | 0x0058f640 | 114 | 0x8082876 (`cmp $0x72`), `CoDUOMP.exe` 0x44c899 |
| objective | 0x080f0360 | | 6 | 0x8082826 |
| HUD element | 0x080f03c0 | | 30 | 0x8082550 |

Server and client copies are equal entry for entry (VERIFIED,
`netfield_diff.py` on each pair). Against 1.5b (`cod15-protocol-diff.md`
section 4), VERIFIED with `netfield_diff.py`:

| Table | Change |
|---|---|
| entityState (60, 1.5 59) | `_union.scale` at 216 became `scale` at 220; new `xmodel` (9 bits, offset 144) at index 29; `apos.trBase[0..2]` are -100 angles; `weapon` 7 bits (1.1 6). The 58 shared fields keep their order. |
| entityState, eType 12 | the same 60 fields reordered (a vehicle's `pos.trBase[2]`, angles, `time`, `time2`, `origin2` lead); `time` -16, `time2` 6, `origin2[0]` and `[2]` 8 bits; `origin2[1]`, `angles2[0..2]`, `leanf` -100 angles; `iHeadIcon` 6, `animMovetype` 8 bits. A tank baseline carries `time2` 8 or 24, `origin2[0]` and `[2]` 127 (live, VERIFIED); what the vehicle code packs there is section 8. |
| clientState | unchanged |
| playerState (114, 1.5 103) | new `iCompassTankInfo` (32, index 16), `sprintSpeedScale` (float, 29), `fatigueScale` (35), `lastSprintTime` (36), `iFatigueSoundTime` (32, 90), `vehPos` (4), `vehType` (4), `vehMotion` (2), `weapons[2..3]` and `weaponrechamber[2..3]` (107..113); `gunfx` gone; `pm_flags` 24 bits (1.1 19, 1.5 21); `weapon` 7 bits; `viewangles[0..2]` -100 angles. The 102 shared fields keep their order. The weapon bit arrays are four words, so a player holds up to 128 weapon indices. |
| objective | unchanged |
| HUD element (30, 1.5 28) | `SCOORD` and `TCOORD` (32 bits each) appended |

## 5. playerState array blocks

`MSG_WriteDeltaPlayerstate` (`coduo_lnxded` 0x8082826, VERIFIED (the instructions))
keeps 1.1's five blocks and their gates: the six scalars at struct offsets
0x11c..0x130 (short, short, short, 6 bits, short, byte); `ammo` behind a
group gate and four gated 16-short sub-blocks; `ammoclip` with no group
gate; 16 objectives, each a 3-bit state and a gated six-field delta. The HUD
block changed:

- each of the two arrays (struct offsets 0x267c, written first, and 0x7f8)
  holds up to 63 elements with a 6-bit count; 1.1 has 31 and 5 bits
  (0x8082550, VERIFIED);
- an element is 0x7c bytes; its last-changed index stays 5 bits over 30
  fields (VERIFIED).

The playerState struct is 0x4504 bytes, 1.5's 0x20d0 (the `memset` of the
null base, VERIFIED). A spectator's first snapshot on mp_cassino carries
(live, VERIFIED):

| Field | Value |
|---|---|
| `walkSpeedScale` | 0.4 |
| `runSpeedScale` | 1 |
| `sprintSpeedScale` | 1.6 |
| `proneSpeedScale` | 0.15 |
| `crouchSpeedScale` | 0.65 |
| `strafeSpeedScale` | 0.8 |
| `backSpeedScale` | 0.7 |
| `leanSpeedScale` | 0.4 |
| `fatigueScale`, `friction` | 1 |
| `pm_flags` | 0x100000 |

## 6. usercmd

`MSG_ReadDeltaUsercmdKey` (`coduo_lnxded` 0x80814ce, VERIFIED (the instructions)) is
1.1's two branches field for field, with one width changed: the full
branch's `weapon` is 7 bits (1.1 6). The serverTime preamble, change bit,
branch bit, compact branch, angle shorts, 4-bit forward/right code, 6 upper
button bits, `wbuttons` byte and 2-bit up code are 1.1's (VERIFIED). The
struct is 24 bytes (VERIFIED, the `memset`).

The base cmd built from the playerstate (0x8080e16, VERIFIED (the instructions))
copies `weapon` and the view angles less `delta_angles`, as 1.1's does
(`docs/protocol-1.1.md`, "The base cmd is built from the playerstate"). The
stance, lean and sight bits sit behind `pm_flags` 0x80000 where 1.1 tests
0x40000, each version's own-view bit (section 11): `eFlags` 0x40 sets
`wbuttons` 0x40 and `up` -127, 0x20 sets 0x80 and -127, `leanf` sets 0x20
or 0x10, `fWeaponPosFrac` sets button 0x10 (VERIFIED (the instructions)). New behind
the same gate: `pm_flags` 0x10000 (sprinting) sets button 0x8, the sprint
button (INFERRED (decompile)), so a held sprint costs no full-branch cmd.
After each cmd the server asks game export 16 about the weapon byte and puts
`ps.weapon` back when it refuses, as 1.1 does with export 14 (0x808d8af,
VERIFIED).

## 7. Configstrings

The blocks were rebased (`G_FindConfigstringIndex` and the indexers in
`game.mp.uo.i386.so`, INFERRED (decompile); first used slots from the live
mp_cassino and mp_arnhem gamestates, VERIFIED). vcod reads them through
`Cod1Wire::cs`.

| Block | 1.1 | UO | UO size | Indexer (Ghidra label) |
|---|---|---|---|---|
| serverinfo, systeminfo, ... scores, northyaw | 0..11 | same slots | | |
| `setWind` | | 12 | 1 | (0x6ca27) |
| fog, level start, vote, winner | 12, 13, 15..18, 20 | 13, 14, 16..19, 21 | | `G_setfog` (0x4a59a), section 20 |
| status icons | 21..28 | 22..37 | 16 | `trap_SetConfigstring(i + 0x16)` |
| head icons | 29..43 | 38..52 | 15 | `i + 0x26` |
| `target_location` names | | 53.. | | `i + 0x35` |
| tags | 108 + i | 117 + i | 32 | `G_TagIndex` (0x75) |
| cvar mirror names / values | 140..203 / 204..267 | 149.. / 277.. | 128 each (INFERRED from the gap) | (first slots live) |
| models | 268 + i | 405 + i | 256 | `G_ModelIndex` (0x195) |
| sound aliases | 524 + i | 661 + i | 256 | `G_SoundAliasIndex` (0x295) |
| effects | 780 + i | 917 + i | 80 | `G_EffectIndex` (0x395) |
| fx on tag | 844 + i | 997 + i | 256 | `playFxOnTag` (0x3e5) |
| shell shock | 1100 + i | 1253 + i | 16 | `G_ShellShockIndex` (0x4e5) |
| script menus | 1180.. | 1333.. | 32 | `i + 0x535` |
| hint strings | 1212.. | 1365.. | 32 | `trigger_use` (`i + 0x555`) |
| localized strings | 1244 + i | 1397 + i | 256 | `G_LocalizedStringIndex` (0x575) |
| shaders | 1500 + i | 1653 + i | 256 | `G_ShaderIndex` (0x675) |
| match timeout | (1.5: 1628, 1629) | 1909, 1910 | 2 | `Cmd_MatchTimeout_f` (0x775, 0x776) |

Live gamestates (VERIFIED, each item):

- The cvar mirror holds 78 names on mp_cassino dm: the sprint and fatigue
  cvars (`bg_nofatigue`), `bg_lmg_yawcap`, the bob cvars,
  `cg_hudcompassMaxRange`, the team banners and colours, and 36 `ui_allow_*`
  weapon and vehicle switches.
- Configstring 7 lists 63 weapons on mp_cassino (1.1 32). The entity,
  playerState and usercmd `weapon` fields are 7 bits, which fits section
  12's 128 weapon slots.
- An entity's `xmodel` field indexes models: a Sherman baseline's 36 is
  configstring 441 `xmodel/mp_vehicle_sherman`, a Panzer IV's 38 is 443
  `xmodel/mp_vehicle_panzeriv`.
- `serverinfo_<gametype>` is the first script menu (1333), as on 1.5. The
  mp_cassino gamestate is 14757 bytes decompressed with 504 configstrings
  and 52 baselines; mp_arnhem ctf 586 and 62.
- The server builds the gamestate in a 32768-byte buffer, twice 1.1d's and
  1.5b's 16384: `SV_SendClientGameState` (`coduo_lnxded` 0x808bc48,
  `MSG_Init(..., 0x8000)`; 1.5b's at 0x808ae44 passes 0x4000). VERIFIED (the
  decompilation). vcod-server's six-bot gamestates on mp_cassino and mp_foy
  run 16642 to 24541 bytes.

## 8. Entity types, events, server commands

### 8.1 Entity types

Read off the `CG_AddCEntity` switch (`uo_cgame_mp_x86.dll` 0x30022170), the
`eType` stores in `game.mp.uo.i386.so` and its `ET_*` debug names. vcod's
names are `flags::ET_*_V22`; ask `Cod1Wire::event_of`, never `eType >=
ET_EVENTS`.

| eType | UO | 1.1 |
|---|---|---|
| 0..8 | general, player, corpse, item, missile, mover, portal, invisible, script mover | the same (VERIFIED, names and switch) |
| 9 | `ET_SOUND_BLEND`: `SP_sound_blend` (0x5a5e7) sets it; the vehicle init (0x7c935) spawns four through `G_SpawnSoundBlend` (0x5a65d) for its engine; cgame case 9 (0x30021860) crossfades two aliases indexed from configstring 661 (VERIFIED (the instructions)) | 1.1's cgame has a case 9 (0x3001ce40); no 1.1 or 1.5 game module sets 9 (VERIFIED, no store found) |
| 10, 11 | FX, turret, as 1.1 (VERIFIED, `G_SpawnTurret` 0x5cc27 stores 11) | |
| 12 | `ET_VEHICLE`, from the vehicle init behind `G_SpawnVehicle` (0x8abfd) (VERIFIED); sent through the alternate netfield table (section 3) | first event |
| 13 | a destroyed vehicle: `freeVehicle()` (0x8e72f, which runs `G_FreeVehicle` 0x8ad7d, `coduo-vehicles.md` 17.4) stores 13 and classname `script_vehicle_corpse`; cgame draws 12 and 13 with one function, 0x30021660 (VERIFIED (the instructions)) | |
| 14 | `script_vehicle_collmap` (0x8df52 stores 14 and clears contents, VERIFIED); cgame has no case 14 (VERIFIED); never sent (INFERRED) | |
| 15 | `script_vehicle_owner_icon` (0xa19fd, VERIFIED); cgame case 15 is 0x30021540 (VERIFIED) | |
| 16 + n | event n (`ET_EVENTS` 16, `G_TempEntity` 0x79cba stores `event + 0x10`, VERIFIED) | 12 + n |

Live baselines (VERIFIED): mp_cassino dm holds 30 items (3), 19 eType 8
entities and two tanks (12); mp_arnhem ctf 31 items, 20 eType 8 and two
turrets (11).

The alternate table's fields carry the vehicle. Field offsets are VERIFIED.
Their meanings come from the driven captures of section 18
(`snapshots-uo-tank.bin`, `snapshots-uo-jeep.bin`, the driver's snapshots
beside the gunner's own `VEH` lines) and the cgame callback of section 9:

| Field | Meaning | Evidence |
|---|---|---|
| `angles2[0]`, `angles2[1]` | turret pitch (down positive, clamped to `turretVertSpanDown`: the Panzer IV's ran -1.2..15) and yaw off the hull (the driver's view yaw less the hull's, reached at `turretRotRate`) | VERIFIED, capture |
| `origin2[1]`, `angles2[2]` | the gunner's yaw off the turret (tank) or hull (jeep), and its pitch; the tank's ran -180..180 and -6.8..22.1, the jeep's -104..144 and -3.5..30 | VERIFIED, capture |
| `origin2[0]`, `origin2[2]` | body pitch and roll, 8 bits of `127 + 127 * deg / 30`, 127 level, 105..146 in the runs. A sway over the entity's own `apos`, which carries the hull's slope (the jeep's `apos` pitch reached -14.8 on a climb) | VERIFIED, capture; scale from the cgame's unpack, 0x30020574 |
| `leanf` | the front wheels' steer, negative for a right turn; the jeep's ran -55..53 under `rightmove` 127 and -127; a tank's stays 0 | VERIFIED, capture |
| `time` | a ms clock that grows with forward travel and shrinks in reverse, 16 bits unsigned; the Panzer's rose 0..25367 and fell to 18639 reversing, the jeep's reached 47827. The struct reader takes a negative width as its plain width with no sign extension (`coduo_lnxded` FUN_08081f72, VERIFIED (the instructions)), so the cgame's `time < 0` branch (0x30021346) never fires | VERIFIED, capture |
| `time2` | constant per vehicle: 24 on the Panzer IV and the Willys jeep, 8 on the Sherman, through every drive: `1000 * suspensionTravel` cut to the field's 6 bits, which the cgame reads as `time2 / 1000` units of wheel reach (section 9) | VERIFIED, capture |
| `animMovetype` | the seat mask, bit n for seat n (2 the driver, 6 driver and gunner) | VERIFIED, capture |
| `otherEntityNum` | the driver or 1023 | VERIFIED, capture |
| `weapon` | the turret weapon (Panzer 42, Sherman 51) | INFERRED from the vehicle files |

A seated player's own entity:

- `surfType` packs the seat in bits 0-2, `vehType` in 3-5 and `vehMotion` in
  6-7, the numbers its playerState carries (the tank gunner's 0x52, 0x92,
  0xd2 idle, forward and reverse beside `vehPos` 2, `vehType` 2, `vehMotion`
  1-3; VERIFIED, capture). Its `otherEntityNum` is the vehicle (VERIFIED,
  capture).
- A tank's driver is never sent to another client; its gunner is, and both
  of a jeep's crew are (in 750 snapshots the tank gunner never saw the
  driver; the driver saw the gunner in every frame after the climb in;
  VERIFIED, capture).

### 8.2 Events

`evtab.py` runs unchanged on `uo_cgame_mp_x86.dll` (table 0x30082428, 211
entries) and `uo_game_mp_x86.dll` (0x20083428, identical); 1.1 and 1.5 have
202 (VERIFIED). Ids 0..139 are 1.1's; everything after moved (VERIFIED, the
two name tables):

| UO | 1.1 | Change |
|---|---|---|
| 140, 141 | | new `EV_FATIGUE_LAST_SOUND`, `EV_FATIGUE_SOUND` |
| 142..159 | 140..157 | `EV_STANCE_FORCE_STAND` .. `EV_WEAPON_ALT`, +2 |
| 160, 161 | | new `EV_DEPLOY_WEAPON`, `EV_BREAKDOWN_WEAPON` |
| 162..164 | 158..160 | `EV_PULLBACK_WEAPON`, `EV_FIRE_WEAPON`, `EV_FIRE_WEAPONB`, +4 |
| 165 | | new `EV_FIRE_WEAPONC` (vehicle gunner) |
| 166..177 | 161..172 | `EV_FIRE_WEAPON_LASTSHOT` .. `EV_SOUND_ALIAS`, +5 |
| 178 | 173, 174 | `EV_BULLET_HIT` replaces `_SMALL` and `_LARGE` |
| 179..181 | 175..177 | `EV_BULLET_HIT_CLIENT_SMALL/LARGE`, `EV_GRENADE_BOUNCE`, +4 |
| 182..184 | | new `EV_GRENADE_SPOON`, `EV_PROJECTILE_LAUNCH`, `EV_PROJECTILE_INCOMING` |
| 185, 186 | 178..180, 183, 184 | `EV_PROJECTILE_EXPLODE(_NOMARKS)` replace the grenade, rocket and custom explodes |
| 187..197 | 181..193 | `EV_MOLOTOV_EXPLODE` .. `EV_PLAY_FX_ON_TAG` |
| 198, 199 | | new `EV_PLAY_FX_ON_PLAYER`, `EV_STOP_ATTACHED_FX` |
| 200, 201 | 194, 195 | `EV_FLAMEBARREL_BOUNCE`, `EV_EARTHQUAKE` |
| 202 | | new `EV_REMOVE_WEAPON_ATTACHMENTS` |
| 203..207 | 196..200 | `EV_DROPWEAPON` .. `EV_PLAYER_TELEPORT_OUT` |
| 208 | | new `EV_OVERHEATING` |
| 209 | 201 | `EV_OBITUARY` |
| 210 | | new `EV_GRENADE_SUICIDE` |

Every projectile explode rides 185/186 with the kind in the weapon's
`projExplosionType` (INFERRED from the names; `G_ExplodeSmokeGrenade`
0x5eb72 raises 185 with a direction byte, VERIFIED (the instructions)).

### 8.3 Server and client commands

- `CG_ServerCommand` (`uo_cgame_mp_x86.dll` 0x3003ac90) handles 1.5's set
  (`a`..`v`, `B`..`E`) and adds `F <ms>` (`rewindFx`, cgame trap 0xf0) and
  `S <n>` (`CG_LocalSound`, sound alias configstring 661 + n, sent by
  `playLocalAnnouncerSound` 0x494d8) (VERIFIED (the instructions)).
- `Cmd_Killcam_f` (0x4b70a) sends `C <ms>`, which UO's cgame reads as 1.5's
  `cg_autodemo` start (VERIFIED both ends; a leftover, INFERRED).
- New client commands `nextvehslot`, `prevvehslot`, `killcam`, `fdc`,
  `trace_profile`, `voice`; `vsay` and `vsay_team` are gone (VERIFIED,
  `ClientCommand`'s string compares).
- The menu handshake is 1.5's: `t 0` opens `serverinfo_<gametype>`, its
  `close` brings `t 1` (team menu), a team brings the weapon menu, and `mr
  <serverId> <index> <response>` answers each. Live on mp_cassino dm: `mr 16
  0 close`, `t 1`, `mr 16 1 autoassign`, `t 3`, `mr 16 3 kar98k_mp`, then a
  spawn as axis with `ps.weapon` 20, configstring 7's 20th name `kar98k_mp`
  (VERIFIED).

## 9. Vehicles

All of this is the game module's: the client neither predicts nor simulates
a vehicle. `CoDUOMP.exe` and the UO cgame carry no vehicle file parser,
physics, collmap code or strings (VERIFIED, absence). A vehicle is therefore
an interpolated snapshot entity on the client (INFERRED). `coduo-vehicles.md`
has the seats, the drive step and vcod-server's vehicles.

- **Definition files.** `G_ParseScrVehicleInfo` (0x8a51f), the 23 stock
  files and their keys: `coduo-vehicles.md` 10.1.
- **Spawn.** `SP_script_vehicle` (0x8dec6), the pool, the collmap and the
  246 stock MP vehicles: `coduo-vehicles.md` 10.2 and 10.3.
- **Physics.** `G_VehicleClientThink` (0x8b0ce), the drive step:
  `coduo-vehicles.md` 12. Read off its callees here and not traced there:
  a box slide (`VEH_SlideMove`, mask | 0x2800000) and a
  `vehicle_collision` notify beside the crush damage. INFERRED (the
  callees and strings).
- **Occupancy.** Boarding, getting out (`VEH_UnlinkPlayer` 0x89fb2, or
  `tag_detach` for artillery: INFERRED, the tag string) and seat changes:
  `coduo-vehicles.md` 11.1 to 11.3; the personal weapon on the jeep's
  seat 3 (enforced in `FireWeapon` 0x7bd05) and the pitch clamp:
  `coduo-vehicles.md` 3; `vehMotion`: 6 and 11.4.
- **Firing.** The turret notifies, `CMD_VEH_FireTurret` (0x8ee02), the
  events and the overheat: `coduo-vehicles.md` 13.1.
- **Damage.** `G_IsVehicleImmune`, `Scr_Vehicle_DamageScale` (0x8ccad),
  the driver's protection and the riders' share of a blast:
  `coduo-vehicles.md` 13.2 and 13.3.
- **Compass.** `G_GetNonPVSTankInfo` (0x8bf6d) packs yaw, dy, dx and a tank
  index into `iCompassTankInfo`; the cgame (0x30016c00) draws same-team
  eType 12 entities and that non-PVS tank (VERIFIED). On stock MP it never
  reports one:
  - `ClientEndFrame` (0x42f59) runs it after `G_GetNonPVSFriendlyInfo`, from
    the leaned eye, and keeps the answer's low six bits in `client+0x46c4`,
    where the next scan starts. The scan walks `level.num_entities` from
    there for an entity in use whose `G_GetTankIndex` (0x8bd83) is not -1,
    not in the client's snapshot (`trap_InSnapshot`), and whose record's
    seat 1 (`rec+0x3a0`) holds someone else on the viewer's team
    (`OnSameTeam` 0x75bc0). It packs as `G_GetNonPVSFriendlyInfo` does, the
    pool slot in place of the client (INFERRED, decompile).
  - The packer's constants at 0xa7574..0xa7584 are the friend packer's 0.5,
    1024, -1022, 1.0 and 256/360 (VERIFIED, file bytes).
  - The record's seats are `rec+0x39c + 4 * seat`, each set to 1023 by
    `fn_7cebf` (VERIFIED (the instructions)).
  - `G_GetTankIndex` answers the pool slot only for a vehicle with health
    above 0, `r.ownerNum` 1023, a live record (`rec+0x228`, the vehicle's own
    number, not 1023), file type 2 and `rec+0x250` set (INFERRED,
    decompile). Type 2 is `tank`, the `type` key at info `+0x40` (VERIFIED,
    table 0xae9c0).
  - Only `addVehicleToCompass` (0x8eada) sets `rec+0x250`;
    `removeVehicleFromCompass` clears it (VERIFIED (the instructions)). No MP script
    calls `addVehicleToCompass`; single-player's `_tankdrive_gmi`, `foy` and
    `kursk` do (VERIFIED, every `.gsc` in the UO paks).
  - `coduo-vehicles.md` 11's seat 1 entry sets the vehicle's `r.ownerNum` to
    the driver, so the scan's driver test and `G_GetTankIndex`'s owner test
    never hold together (INFERRED).
  - The writers, read 2026-11-16 off every store to `+0x154` in
    `game.mp.uo.i386.so` (17 of them):
    - `VEH_LinkPlayer` (the static function at 0x8998d) on seat 1 writes
      the vehicle's `eFlags |= 0x100000`, `r.ownerNum` and
      `otherEntityNum` to the player (0x89e25, 0x89e35, 0x89e43), and the
      player's `r.ownerNum` to the vehicle on any seat (0x89e4e)
      (VERIFIED; the seat-1 gate at 0x89e09 INFERRED).
    - `VEH_UnlinkPlayer` (0x89fb2) writes the record's seat to 1023 on any
      seat (0x8a1c3), and the vehicle's `r.ownerNum` back to 1023 only on
      seat 1 (0x8a204, 0x8a225) (VERIFIED, the stores; INFERRED, the
      seat-1 branch).
    - The vehicle's other writers are `G_InitGentity` (0x79724) and
      `G_FreeEntityRefs` (0x79a8a), both 1023. The rest write a
      missile's, a turret's or the player's own (VERIFIED, the stores and
      their functions' symbols).
  - INFERRED, from the stores: a seat 1 that holds someone and an
    `r.ownerNum` of 1023 never hold together, whatever a script does
    (`addVehicleToCompass` included), so `iCompassTankInfo` is 0 on every
    UO MP server. vcod-server never writes the field, which sends that 0.
  - Retail UO 1.51b on mp_berlin (`client-probes/probe_tankcompass`, recipe
    in its header): an axis client drove the Panzer IV and an axis viewer
    moved round the tdm spawns. In 11 of the viewer's 257 changed snapshots
    the tank was culled while its driver sat in seat 1, and
    `iCompassTankInfo` read 0 in all 257. On mp_cassino the tank was in
    every snapshot (VERIFIED live). vcod-server never writes the field. The
    client decodes it (`hud::uo::decode_tank_info`) and draws the snapshot's
    vehicles.
  - The link box is not why retail culls it. UO's `SV_LinkEntity`
    (`coduo_lnxded` 0x8099dee) takes the clusters off `r.absmin`/`r.absmax`,
    from `r.mins`/`r.maxs` (the collmap's, a radius cube once turned),
    exactly as 1.1's 0x80908b0; `svFlags` 4 only picks the area tree box
    (INFERRED (decompile)). At retail's pose (-5403.76, 4657.75, 593.71) the
    Panzer links clusters 1276, 1279 and 1280, none in the PVS row of either
    eye retail culled it from (VERIFIED, `world::link_clusters` on
    mp_berlin).
  - The cause is the broadcast. `_tankdrive_gmi` plays `tank_reload` on the
    tank after each shot. 1.1's `playSound` makes an entity `SVF_BROADCAST`
    for good; UO's (0x68abb) and 1.5's (0x5d836) write `r.broadcastTime` =
    `level.time + 300` and leave `svFlags` alone (VERIFIED (the instructions),
    `cod11-sound-system.md` 9). A vcod-server that broadcast the tank for
    the rest of the level kept it in all 245 of the viewer's changed
    snapshots, those 11 included (VERIFIED, the same probe): the trap. With the 300 ms rule
    (`builtins/sound.rs`) ours culls the tank at the same two spawns,
    retail's one-snapshot flicker between them included (VERIFIED, the same
    probe).
  - Three more rules of `SV_AddEntitiesVisibleFromPoint` (0x8096b97), all
    VERIFIED (the instructions) and pinned against retail by
    `client-probes/probe_uocull` (`uocull_ab`):
    - An `eType` 9 sound blend whose `otherEntityNum` is not 1023 is tested
      as that entity: its `svFlags`, broadcast time and clusters. Its own
      `svFlags` 8 never counts. `fn_7cebf` links every blend as it spawns it
      (`trap_LinkEntity` at 0x7d19b, 0x7d1df, 0x7d214, 0x7d249), and only
      the think's `G_SetSoundBlend(0, 0)` unlinks one, so a flak gun's two
      silent blends (no idle or engine pair, no named gun) ride with the gun
      for good (VERIFIED live: 511, 512 beside 510).
    - `playLoopSound` (0x68b2e) writes a broadcast time of -1, read as for
      ever; `stopLoopSound` (0x68b8d) the level time plus 300. mp_berlin's
      eleven `firesounds()` script models ride every snapshot (VERIFIED
      live).
    - The fog cull, `cod15-protocol-diff.md` 15.
- **Client rendering.** `CG_AddCEntity` runs one function for `eType` 12 and
  13 (0x30021660); its DObj pose callback is 0x30020540, reached through
  0x30022040 for the same two types (INFERRED, disassembly). The first skips
  the model under `eFlags` 0x80, takes it from the `xmodel` field, sets the
  refEntity's `shaderTime` to `(cg.time - cent+0x1fc) / 1000` and draws a
  team head icon sprite over the vehicle ("The vehicle's head icon",
  below). The callback:
  - Writes each control through 0x3001fbb0: `yaw ⊗ pitch ⊗ roll` and a
    translation into the bone's 32-byte slot of the DObj's control array
    (trap 0xa1), gated by trap 0xa2 (INFERRED, disassembly).
  - Poses `tag_body` `(pitch, 0, roll)` off `origin2[0]` and `origin2[2]`
    unpacked as `(v - 127) * 30 / 127`, `tag_turret` `(0, angles2[1], 0)`
    and `tag_barrel` `(angles2[0], 0, 0)`; on `surfType` 1 (a four-wheel)
    `tag_secondary_base` `(0, origin2[1], 0)`, else `tag_secondary_player`,
    then `tag_secondary_gun` `(angles2[2], 0, 0)`, each lerped over the
    snapshot pair by `LerpAngle` (0x3004bd00) (INFERRED, disassembly). The tag names
    (0x300771a4..0x300771f8) and the 127.0 and 30.0 (0x3007be60, 0x3007becc)
    are VERIFIED.
  - For the local player in that vehicle's seat 2 (playerState `eFlags`
    0x100000, `vehPos` 2, `viewlocked_entNum` the vehicle) takes the
    gunner's yaw and pitch from its view against the vehicle's axis, pitch
    held between entity offsets 236 and 240, instead of the wire (INFERRED,
    disassembly).
  - On a four-wheel poses `tag_steeringwheel` with `(210, 0, steer * 0.75)`
    (`* 4` for the local driver when playerState offset 0xec is 0) and a
    translation `(2, 0, 0)` out of an 8-slot ring at 0x300e8b70 (INFERRED,
    disassembly). The 210.0, 0.75, 4.0 and 2.0 are VERIFIED. The tag binds at yaw 180 and pitch about
    -32 (the Willys model, VERIFIED). That is pitch 210 up to a roll of 180
    about the column, so a control replaces the bone's local rotation in its
    parent's frame rather than turning on top of it (INFERRED). Every other
    vehicle tag binds unrotated (Panzer IV, Sherman, Willys models,
    VERIFIED), where the two readings agree.
  - Moves each of the six `tag_wheel_*` (names at 0x300851ac) by
    its contact against its bind (VERIFIED (the instructions),
    0x30020c6e..0x30020f5b). The reach is `time2 * 0.001` (0.001 at
    0x3007bd94). Each wheel is placed in the world off the bone matrices
    (trap 0xb0) and the axis of the centity's `lerpAngles` and
    `lerpOrigin`, then traced (0x30035310, mask 0x211, the vehicle passed)
    from 40 (0x3007c284) above it along that axis' up to `reach` below.
    The contact sits `(40 + reach) * fraction` below the start, but no
    higher than `reach` above the wheel; 0x3004b5c0 takes it back into the
    model's frame (`axis * (p - origin)`) and the bind's model-space
    translation is subtracted. A front wheel with a non-zero steer gets
    that as a control's translation under `(0, steer, 0)` (0x3001fbb0);
    any other wheel gets it with an identity rotation, written straight
    into the trap 0xa1 control slot. A wheel trap 0xa2 refuses keeps its
    bind. So a wheel moves `reach` down over nothing and up to `reach` up
    into ground, along the hull's up. `time2` is 24 on the Panzer IV and
    the Willys and 8 on the Sherman (table below): their files'
    `suspensionTravel` 7 and 5 (`vehicles/panzerIV_mp`, `willyjeep_mp`,
    `shermantank_mp`, VERIFIED, the paks) make 7000 and 5000, whose low 6
    bits, the netfield's width, are 24 and 8. So a stock wheel moves at
    most 0.024 units, and a mod's file at most 0.063 (INFERRED from the
    width). A second
    trace `time2 / 1000 + 16` down feeds the surface effects: with the gate
    at 0x304582ac set, a wheel that moved over 32 units since its last
    effect (cent+0x23c, reset past 200) plays the effect the table at
    0x3044cac0 gives its surface, +6 for a four-wheel (INFERRED,
    disassembly).
  - Stores the lerped `time` in cent+0x1fc (`time * 0.001` lerped, times
    1000.0 at 0x3007be88), making the model's material clock `time / 1000`
    seconds (INFERRED, disassembly). The tread skins' `tread_metal` stage is `tcmod scroll -1 0`;
    the tyres' `wheel_metal` and `wheel_metal_masked` are `tcmod rotate -90`
    (`pak4.pk3` `shadertypes/model/`, VERIFIED). Treads and tyres run with
    the vehicle's travel and stop when it stops (INFERRED).
  - A seated player (0x30032fe0) draws at the seat tag
    (`BG_GetVehiclePosTag`, cgame 0x30008190: `tag_player`,
    `tag_secondary_player`, `tag_passenger`, `tag_passenger2..4`, VERIFIED
    strings) of the posed vehicle, shifted in the tag's axes by 0x300081e0's
    `(0, -24, 0)` on `surfType` 5, `(10, 5, -39)` for a tank's seat 2 and
    `(0, 0, -20)` for its seat 1 (VERIFIED constants), and turned with it. A
    tank's seat 1 is not drawn, nor, in first person, the local player's own
    seats 2 and 3 of a four-wheel or 2 of a tank (0x3003392b) (INFERRED,
    disassembly). The driver's
    anim tree weights blend by the steer (INFERRED,
    disassembly).
  - The seat view sits at the seat tag of `viewlocked_entNum` (0x30040810)
    (INFERRED, decompile).
  - The intermission view takes none of it (VERIFIED (the instructions),
    `CG_CalcViewValues` 0x30041a30). Under `ps.pm_type` 5 (0x30041a75) the
    view is `ps.origin` and `ps.viewangles`, the roll included
    (0x30041a84..0x30041ad5), through `AnglesToAxis` and `CG_CalcFov`, and it
    returns at 0x30041b1c. That is before the four-wheel turn (0x30040580,
    called at 0x30041bab), the turret view (0x30041550, at 0x30041ca4) and
    `CG_VehicleView` (at 0x30041cd0). vcod's live view skips the seat and
    gun eyes under `pm_type` 5 and draws the snapshots' roll. A seated
    gunner's eye rolls with the gun's `tag_player`, so a stale seat at
    intermission could turn the view over (INFERRED). That is the one
    candidate found for an upside-down intermission frame once seen on
    mp_peaks; it was never reproduced.
- **The vehicle's head icon** (0x30021771..0x3002183c, VERIFIED (the
  instructions)). It runs only past the model's two early outs (`eFlags`
  0x80, no DObj). It returns when `otherEntityNum` (`+0x74`) is 1023 or
  `cg.snap->ps.clientNum`, or when the snapshot's playerstate has `eFlags`
  0x100000 and `viewlocked_entNum` (`ps+0x5c8`) is this vehicle. It then
  needs `infoValid` (clientinfo `+0x0`, stride 0x4d0 at 0x305e1f34) for
  the driver, for `cg_entities[driver].currentState.clientNum` (0x3048c774)
  and for the viewer. The icon is the vehicle's own `iHeadIcon` (`+0x98`)
  and `iHeadIconTeam` (`+0x9c`), filtered as the player pass filters
  (`cod11-gametypes-re-bel.md` 7.3): a team other than 0 shows only to that
  team or to a spectator (team 3). Configstring `0x25 + iHeadIcon`, the
  player pass's block, registers as a type 5 shader. The sprite helper
  0x300213c0 gets height 100, no distance scale and alpha 1.0. It centres
  the sprite at `lerpOrigin` (`+0x208`) plus `100 + 72` in z (72.0 at
  0x3007be18), radius 20.0 (0x3007be04, the player pass's is 6.66), colour
  white, `reType` 4. The helper's distance scale (`d / 256 + 0.2`, at
  least 0.6) is the player pass's, unused here.

  Where the icon comes from (VERIFIED (the instructions), the Windows
  server module `uo_game_mp_x86.dll`, base 0x20000000): the driven
  vehicle's think copies `iHeadIcon` and `iHeadIconTeam` of
  `g_entities[ent+0x154]` (stride 0x34c at 0x20118d40) onto the vehicle
  (0x20045e84..0x20045ead). It does so
  only inside the driver's weapon reader: past a non-empty weapon name in
  the vehicle file, a weapon index other than 0 written to `s.weapon`, and
  `+0x318` 0. `VEH_LinkPlayer`'s twin writes the driver's number to
  `+0x154` and `otherEntityNum` (0x20047f18, 0x20047f20), and the unlink
  puts 0x3ff in both and zeroes `iHeadIcon` (0x200481c7..0x200481da), not
  the team. VERIFIED live: retail's tank drive and closespeed captures
  carry `iHeadIcon` 1 and `iHeadIconTeam` 1 on all 418 snapshots, the
  jeep's (no driver weapon) neither. The tank gun capture keeps the team
  after its driver leaves. vcod-server copies it in that reader
  (`vehicle::think`), and `vehicle_ab` compares both fields. The client
  draws it in `head_icon::vehicle_icon`.

## 10. Gametypes

UO's `maps/mp/gametypes/` holds `bas`, `bel`, `ctf`, `dm`, `dom`, `hq`, `re`,
`sd`, `tdm` and the helpers `_gameobjects`, `_killcam_gmi`, `_loadout_gmi`,
`_rank_gmi`, `_scoring_gmi`, `_secondary_gmi`, `_shellshock_gmi`,
`_spawnlogic`, `_spawnlogic_gmi`, `_teams` (`pakuo01.pk3`, VERIFIED). `hq` is
in 1.5's paks already and `_callbacksetup.gsc` comes from `main/`
(VERIFIED). `pakuo06` and `pakuo07` override `sd.gsc`, `pakuo06` `re.gsc`
(VERIFIED). The callback signatures are 1.1's (VERIFIED).

- **Base assault (`bas`).** Each team's bases (`gmi_base`, `script_team`)
  take damage up to `scr_bas_basehealth`, switch to a damage model at half
  health and take bombs on a `trigger_lookat`; respawns come in waves near
  the team's tanks (INFERRED from the script). The base health defaults to
  24500, commented "700 tank shell * 35" (VERIFIED).
- **Capture the flag (`ctf`).** A flag per team (`script_model`
  `ctf_flag_<team>`, a carried `_mobile` copy) with `trigger_multiple`
  pickups and `mp_gmi_ctf_flag` spots. A carrier entering a vehicle is
  caught with `waittill("vehicle_activated", pos, vehicle)` (INFERRED from
  the script).
- **Domination (`dom`).** Numbered `flag#` capture triggers, faster with
  more cappers; held flags open `mp_uo_spawn_*_secondary` spawns; wave
  respawns (`scr_dom_respawn_wave_time`) (INFERRED from the script).
- **Shared.** Battle rank (`_rank_gmi`: `pers["rank"]` 0..4, status and
  head icons `hud@us_rank1..5` for both teams, `pers["rank"]` 4 gets
  `binoculars_artillery_mp` in the `binocular` slot) (VERIFIED, the
  `probe_tdmrank` captures, section 22 "Battle rank"). A scripted killcam
  (`_killcam_gmi`, `rewindFx`), shell shock, and the `satchel`,
  `smokegrenade` and `binocular` slots (INFERRED from the scripts).
- **Engine support.** The three new modes have no engine code. They use
  1.1's `objective_*` builtins with 16 objectives (bound 0xf, VERIFIED). The
  `capturing` entity field is plain storage no engine code reads (INFERRED).
  Rank is script plus localized strings (`GMI_RANK_*` is in no binary,
  VERIFIED). New in the engine: the vehicle compass, `killcam` and `F`,
  spectator inactivity (`g_inactivityspectator`, `noInactivityKick`,
  cod11-map-cycle.md 11),
  `g_obituary`, `g_night` (VERIFIED, symbols).
- **Map entities** (VERIFIED, BSP entity lumps). Beside the vehicles:
  `script_vehicle_collmap` (46), `trigger_damage` (18: stanjel's 17
  birdbushes, foy's belltower; UO's spawn adds a `teamname` gate and its own
  `Respond_trigger_damage` table, cod11-combat.md 14.8), `mpweapon_bazooka`,
  `mpweapon_panzerschreck`, `mpweapon_flamethrower`,
  `mpweapon_satchelcharge`, `mpweapon_stielhandgranate`,
  `mp_uo_spawn_{allies,axis}[_secondary]`, `mp_gmi_bas_*`, `mp_gmi_ctf_flag`,
  `mp_{ctf,dom}_intermission`, and the keys `vehicletype`, `health`,
  `script_damagemodel`, `leftarc`, `rightarc`, `harc`, `respawn`,
  `script_team`, `script_timer`, `fxid`.

## 11. Movement

UO movement is 1.5's (`cod15-movement.md`) plus sprint, fatigue, the bipod,
the cook and the vehicle view clamp. The jump penalty, friction, ladder and
slide are 1.5's apart from struct offsets (INFERRED). `coduo-movement.md`
takes the sprint, the fatigue and the bipod function by function against a
capture.

**pm_flags** (24 bits). 0x1..0x8000 keep 1.5's meanings (INFERRED); above
that UO renumbered again. vcod maps them onto 1.1's at decode (`PMF_*_V22`
for the UO-only ones).

| UO | Meaning | 1.5 | Evidence |
|---|---|---|---|
| 0x10000 | sprinting | | `PM_UpdatePlayerSprintingFlag` (0x2c74a), INFERRED |
| 0x20000 | winded (fatigue under 0.5) | | `PM_UpdateFatigue` (0x2aa22), INFERRED |
| 0x40000 | following a player | 0x10000 | INFERRED |
| 0x80000 | own view, a live client in its own body | 0x20000 | the usercmd base gates on it (section 6, VERIFIED (the instructions)); a spawned player reads 0x80000 (live, VERIFIED) |
| 0x100000 | a spectator may cycle | 0x40000 | a free spectator reads 0x100000 (live, VERIFIED) |
| 0x200000 | a spectator may leave a follow | 0x80000 | INFERRED |
| 0x400000 | `disableWeapon` | 0x100000 | the method table pairs it with 0x490e6 / 0x49189, VERIFIED |
| 0x800000 | gunner's MG overheated | | section 9, VERIFIED write and clear |

**pm_flags 0x4000**, 1.1's controls freeze (`cod11-mantle.md`, "`pm_flags`
0x4000"), is read in UO as in 1.1. The game module tests `ps+0xc` for it in
`PM_UpdateLean` (0x2ac7c) and in pmove at 0x32c2d, 0x334bd and 0x365c9; the
cgame tests it in `weapnext`, `weapprev`, `weaponslot` and `weapalt` on the
predicted playerstate (0x304831d0, e.g. 0x3004775d) (VERIFIED). Nothing sets
it (VERIFIED objdump):

- the module's three `or $0x4000` (0x5ca72 into a turret user's `eFlags`,
  0x77737 and 0x777f3 into a `trigger_mount`'s contents) are not on a
  playerstate, and it has no `orb $0x40` into `ps+0xd`;
- `uo_cgame_mp_x86.dll` stores 0x4000 nowhere;
- `freezeControls` (0x49043) stores its bool at `client+0x4624`, the only
  instruction with that displacement.

As on 1.1, no UO server sends the bit, and vcod models no 0x4000 arm
(INFERRED).

**eFlags** (24 bits). 1.5's bits from 0x100 up sit one place lower: ADS
0x100, firing 0x200, mount mask 0x6000, vote 0x10000, talk 0x20000, ping
0x40000, friend ping 0x80000; 0x100000..0x400000 are the vehicle bits
(INFERRED from the set and test sites). 1.5's 0x100, the hidden model, is
UO's 0x80: the per-entity runner mirrors `hide()`'s `flags & 0x1000` into
`eFlags` 0x80 (`game.mp.uo.i386.so`, Ghidra `FUN_00069a35`), where 1.1's
(0x602bc) writes 0x100 (VERIFIED (the instructions)).

UO dropped 1.1's 0x80 to make room, a bit nothing in 1.1 sets. VERIFIED,
objdump of 1.1d's `game.mp.i386.so`: no `or` with an immediate 0x80 targets
an entity's `s.eFlags` (`ent+8`) or a playerstate's `eFlags` (`ps+0x80`). Its
two register `or 0x80` sites write `pm_flags` (`PM_UpdatePlayerWalkingFlag`
0x336dd) and `ent+0xa0` (`G_GetHintStringIndex` 0x5a817). 1.1's
`cgame_mp_x86.dll` ORs 0x80 only into `pm_flags` (0x3000be39) and render-side
fields (0x3001ab25, 0x30028346, 0x3004333f). So 0x80 is the dropped bit and
0x1..0x40 keep their places on UO, as `eflags_v22_to_v1` assumes and every
UO gate's crouch, prone and teleport bits agree; dropping 1.1's 0x80 loses
nothing a 1.1 server sends (INFERRED).

**Sprint and fatigue.** The usercmd's `buttons` 0x08 is sprint (`+sprint`,
`CL_CmdButtons` 0x40bfd0 in `CoDUOMP.exe`, VERIFIED), and script gets
`getFatigue` / `setFatigue` (VERIFIED; 22.4). The flag, the speed, the fatigue's
tunables and the weapon while sprinting: `coduo-movement.md` 2 to 4 and 6.

**Deployable MGs.** There is no deploy flag: sighting a `weaponClass lmg`
weapon deploys it. The probe, the stances, the contents and the events:
`coduo-movement.md` 7 and 11. On mp_cassino an mg34 sighted in the open
deployed prone with event 160 and broke down with 161 (live, VERIFIED,
section 19 "Captures").

**Grenade cooking exists.** `PM_Weapon` (0x3726c) cooks a grenade whose
weapon file sets `cookOffHold`, as every stock UO grenade, smoke, flash and
satchel does: `coduo-movement.md` 12. 1.1 MP has no cook
(`docs/dev/traps.md`, "Combat and items"), so shared code gates it by
version (`pmove::weapon::cooking`).

## 12. Weapons and items

- 63 `weapons/mp` files against 32 in 1.1 (VERIFIED). New kit:
  `binoculars_mp`, `binoculars_artillery_mp`, `satchelcharge_mp`,
  `smokegrenade_mp`, `flashgrenade_mp`, `flamethrower_mp`, `bazooka_mp`,
  `panzerschreck_mp`, `mg30cal_mp`, `mg34_mp`, `dp28_mp`, `gewehr43_mp`,
  `svt40_mp`, `tt33_mp`, `webley_mp`, `sten_silenced_mp`, and the vehicle and
  turret weapons (VERIFIED). vcod's `weapon::load` reads all of them
  (VERIFIED).
- Enums (the weapon file parser at 0x30263 and its tables 0xab468, 0xab4e0,
  0xab4a0, 0xab540, VERIFIED):

  | Enum | UO change |
  |---|---|
  | `weaponType` | adds `spotter`, `gas` |
  | `weaponClass` | inserts `lmg` after `smg`, shifting `pistol` and everything after; adds `spotter`, `non-player`, `flamethrower`. Every class test needs the version. |
  | `weaponSlot` | adds `satchel`, `binocular` |
  | `projExplosionType` | `grenade`, `smoke`, `rocket`, `molotov`, `artillery`, `mortar`, `tank`, `b17`, `none` (1.5: grenade, rocket, molotov, none) |
  | `ammoType` | new |

  Of the MP files in `pakuo0*.pk3` only `grenade` (the four frags), `smoke`
  (smoke and flash grenades), `rocket` (bazooka, panzerfaust,
  panzerschreck, satchel), `artillery` (the strike binoculars), `tank` (the
  six main guns) and `none` occur. No stock MP weapon explodes as `mortar`
  (5) or `b17`, so a stock server never sends either (VERIFIED, the files).
- About 40 new keys (VERIFIED, the files and the parser): bipod
  (`lmgDeploy*`, `adsDeploy*`, `deploySound`, `breakdownSound`), falloff
  (`damageInnerRadius`, `damageOuterRadius`, `minDamagePercent`, used by
  `Damage_Falloff` 0x7a7f8), heat (`fireHeat`, `cooldownRate`), spread
  (`minSpread`, `maxSpread`, `adsSpreadDucked`, `adsSpreadProne`), barrage
  (`projectileCount`, `projectileRadius`, `projectileDelay`,
  `projectileSpacingMin/Max`, `projectileSoundBlend1/2`), sprint pose, and
  `attachModel`, `pickupModel`, `doNotDrop`, `cloth`, `takeDamage`,
  `turret_fov`, `vehiclescale`. 1.5's `horiz/vertViewJitter` stay in the
  cgame's table (+0x4a4/+0x4a8), but no UO file sets them (section 19, "The
  turret view").
- `FireWeapon` (0x7bd05) dispatches bullet, grenade, rocket, spotter
  (`Weapon_ArtilleryStrike_Fire`) and gas (nothing server side) (VERIFIED).
- **Artillery.** `Weapon_ArtilleryStrike_Fire` (0x7b758) traces the view
  (mask 0x2802031), refunds the ammo on sky or no hit, else starts
  `fire_artillery_barrage`. `G_BarrageThink` (0x5e7b5) every 50 ms raises
  temp event 183, then at a random point within `projectileRadius` 184 and
  `fire_artillery` (0x5ff4a), a missile dropping straight down armed 1750 ms
  later through `G_DropArtillery`, `projectileCount` (15) times (VERIFIED (the instructions)). The stock spotter weapon is `_rank_gmi`'s reward at `pers["rank"]` 4
  (VERIFIED, the `probe_tdmrank` captures, section 22 "Battle rank").
- **Smoke and flash.** `projExplosionType smoke` routes a grenade to
  `G_ExplodeSmokeGrenade`: event 185, no damage, freed 15 s later
  (VERIFIED). `flashgrenade_mp` is the same type, so any flash effect is
  cgame-only (INFERRED).
- **Flamethrower damage is reported by the client.** The cgame's flame
  particles send `fdc <entnum>` at most every 2000 ms per index
  (0x300291c0). `Cmd_FlameDamageClient_f` (0x4ee2c) stores the inflictor and
  time on the sender, and `G_CheckFlameDamage` (0x3f4d4, from
  `ClientEndFrame`) applies the weapon's damage (four times for someone
  else's flame) with `MOD_FLAME` within 3000 ms of the last report (VERIFIED (the instructions)). The server trusts the client (INFERRED).
- **Satchel** is a plain grenade (slot `satchel`, 6 s fuse, radius 450,
  inner damage 500, `projExplosionType rocket`) with no engine code of its
  own (VERIFIED).
- **Means of death** (`modNames` 0xacf20, 26 entries, VERIFIED): `KICKED`,
  `GRABBER`, `AIRSTRIKE`, `SLIME`, `LAVA` gone; `ARTILLERY(_SPLASH)` 13/14,
  `CRUSH_TANK` 17, `CRUSH_JEEP` 18, `COLLISION` 24, `FLAME` 25 new; the rest
  renumbered. The gsc callbacks see these names.
  - The client's obituary (`uo_cgame_mp_x86.dll` 0x3002231e) keeps 1.1's
    parm: bit 7 set, the low seven bits are the means of death, else a
    weapon index. Its icon switch reads 7 melee, 8 head shot, 13
    `gfx/icons/hud@artillery`, 15 drown, 16 crush, 17 and 18 the tank and
    jeep crush, 20 falling, 21 suicide, 22 `killIconDied` and 26
    `gfx/icons/hud@bino_owned`, a 27th id whose `MOD_MELEE_BINOCULARS`
    string follows `MOD_FLAME` in `.rodata` (VERIFIED decompile and
    strings). No case reads 14 (`MOD_ARTILLERY_SPLASH`), which draws
    `killIconDied` (INFERRED (decompile)).
  - The art (VERIFIED): `killIconCrushTank` and `killIconCrushJeep` are
    shaders in `pakuo01.pk3:scripts/gmi_hud.shader` mapping
    `gfx/hud/tank_crunchy.dds` and `gfx/hud/jeep_crunchy.dds` (both in
    `pakuo00.pk3`); the other `killIcon*` names are 1.1's `hud.shader`
    blocks; the artillery and binoculars rows name their image path
    (`gfx/icons/hud@artillery.dds`, `hud@bino_owned.dds`, `pakuo00.pk3`).
  - vcod: `killfeed::mod_icon` takes UO's ids on a protocol 22 connection,
    1.1's otherwise.
- **Items.** `bg_itemlist` (0xa9880) has 134 entries against 1.5's 70:
  weapon slots 1..128, then two `stielhandgranate` ammo items and three
  health items (VERIFIED). `MAX_WEAPONS` is 128 and the playerState weapon
  bit arrays doubled (section 4).
- **A thrown weapon's start.** `Drop_Weapon` (0x552e6) takes
  `G_DObjGetWorldTagMatrix` (0x791a0): the tag off the engine's skeleton
  build, placed at the entity's `origin` and `angles` fields (`ent+0x13c`,
  `+0x148`), as 1.1d and 1.5b do (VERIFIED (the instructions)). VERIFIED,
  live: vcod-server's drops of the both walk sit within 0.0001 of retail's
  outside one torso blend; off the slerped clips at the body's posed origin
  the first, after a `setOrigin`, read 1636 units off (`cod11-items.md`
  14.1.2).

### 12.1 Pickups into UO's own slots, the swap's drop and the drop ring

Addresses are `game.mp.uo.i386.so` file addresses (the decompile's are
0x10000 higher) unless marked 1.5b (`game.mp.i386.so` 1.5b).

- **Satchel and binocular slots.** `BG_GetEmptySlotForWeapon` (0x32286)
  reads `weaponSlot` (`def+0x84`): 1 and 2 take `primary` (`ps+0x545`)
  else `primaryb` (`+0x546`); anything up to 7 takes its own byte
  `ps+0x544+slot` when empty (`cmp 7` at 0x322be) (VERIFIED (the
  instructions)). `BG_IsPlayerWeaponInSlot` (0x3217b) has the same bound
  (`cmp 7` at 0x321e0, VERIFIED). So `satchel` (6) and `binocular` (7) are
  slots of their own, never `primary`.
- **`Pickup_Weapon`'s swap** (0x538e7) is 1.1's (`cod11-items.md` 5) with
  case 3 widened: when the new weapon has no empty or stack slot and the
  held weapon's slot is not its own, a new weapon of slot 3..7 drops what
  sits in its slot (the compares at 0x53da7..0x53dd7, `Drop_Weapon` at
  0x53e12) (VERIFIED (the instructions)). When `Drop_Weapon` returns no
  entity (0x53f05), UO asks `BG_GetEmptySlotForWeapon` again (0x5404a) and
  gives the new weapon if that finds a slot (`jne` at 0x54051 to the
  `BG_GivePlayerWeapon` at 0x54075), where 1.1d and 1.5b return 0
  (VERIFIED (the instructions)). An empty panzerfaust swapped out is
  taken and the new weapon given in the same press.
- **Where the swap's drop goes.** `Drop_Weapon(player, weapon, NULL)`
  launches the old weapon off the player as any drop (`Drop_Item`
  0x5518c, one `rand()` for the climb), and then (0x53f0f..0x54030):
  when the picked-up item has `flags & 0x10` (a drop), `G_SetOrigin` to
  its `currentOrigin` and `G_SetAngle` to its `currentAngles`, as 1.1d and
  1.5b do for every item (1.5b 0x4ae25..0x4ae7e); for a placed item, a
  `trap_Trace` with the drop's box and `clipmask` from its launch point
  256 down (`.rodata` 0xa02d8) and, when it meets something
  (fraction under 1.0 at 0xa02d0), `G_SetOrigin` to the end; else the drop
  flies on (VERIFIED (the instructions)). 1.1d draws the climb's `rand()`
  in the swap too (`Drop_Weapon` 0x4de4d, ahead of the tag test at
  0x4e0a2, VERIFIED (the instructions)).
- **`doNotDrop`** (`def+0x34c`, the key's string at 0x9c601) is tested
  at 0x5538f in `Drop_Weapon`: set, it returns 0 with nothing taken
  (VERIFIED (the instructions)). The binoculars set it
  (`binoculars_mp`, `binoculars_artillery_mp`), so a death's
  `dropItem(getCurrentWeapon())` with them in hand drops nothing (VERIFIED,
  the files).
- **Who drops a satchel.** Every stock gametype's killed callback runs
  `self dropItem(self getcurrentweapon())` (`dm.gsc:613`, `tdm.gsc:836`,
  `sd.gsc:967` and the six others; VERIFIED, the scripts), so a player
  killed with the satchel in hand drops a `satchelcharge_mp` item off his
  hand's tag, `count` -1, the clip his 1.
- **The drop ring.** `GetFreeCueSpot` (UO 0x54d84, 1.5b 0x4bb94) bounds
  the ring at `g_maxDroppedWeapons` clamped to 1..32 (UO 0x54da4..0x54dc5,
  the cvar's GOT entry 0xb4734), not 1.1d's 32, and takes the first empty
  slot. With all held, each slot scores the squared distance from its item
  to the nearest client whose `+0x4520` is 2 (connected) and `+0x4504` is
  0 (playing) (1.5b `+0x20e8`, `+0x20cc`), from 9.99998e11 with none
  (0x54e04); the highest score strictly above the last, from -1.0, is
  evicted with a `G_FreeEntity` think at `level.time + 1` (0x54ea8..0x54f01)
  (VERIFIED (the instructions)). The cvar's default is 16 (VERIFIED, the
  1.5b and UO cvar captures, `cvars/registry.rs`). With players about, the
  evicted drop is the one farthest from all of them, never one at a
  player's feet; 1.1d evicts slot 0 every time (`cod11-items.md` 8).
- **No timer.** `G_RunItem`'s one `G_FreeEntity` (0x56a5e) follows its
  `trap_PointContents` (0x56a4a) on a contact, as 1.1d's (VERIFIED (the
  instructions)). A dropped weapon lives until it is taken, deleted, lands
  in `CONTENTS_NODROP` or is evicted (INFERRED, from the absence of any
  other free).

VERIFIED live, `client-probes/probe_satchelpick` on UO mp_carentan
(`crates/server/tests/fixtures/items/mp_carentan-dm-satchelpick-uo.txt`),
one client with an mp44 in `primary` pressing the use key:

- standing a second on an unowned satchel takes nothing; the use key puts
  it in `satchel` with its clip of 1, the mp44 kept, the `"trigger"`
  notify's drop undefined;
- with the satchel full a second satchel is refused; with its clip at 0 the
  press takes the round;
- binoculars go in `binocular`, nothing dropped;
- a placed kar98k 40 units ahead with both primaries full drops the mp44 at
  (838, 2222, -22.87), the floor under the player, not the kar98k's spot;
  taking that mp44 back drops the kar98k exactly where the mp44 lay. Each
  drop is still there 5 s on, unmoved.

vcod: `pickup::empty_slot_for` and the swap take slots 3..7, UO's
`doNotDrop` keeps the weapon, `item::DropAt::Swap` launches and places the
drop, and `DropRing::claim` takes the cap and the score on 1.5 and UO
(`ItemRules::drop_ring_farthest`). Before, a satchel taken with no slot
for it dropped the primary and was held in none, and the 1.1 ring freed
the newest drop at the next drop anywhere once 32 were down. That ring is
the only path that frees a resting drop nobody touched, so it is what took
the playtest's mp44 a second after the swap, in a bot match with the ring
full (INFERRED: the playtest was not captured). `satchelpick_uo_ab`
replays the probe.

## 13. Script API

- Builtin tables (`game.mp.uo.i386.so`, bounds from each lookup loop,
  VERIFIED): functions 120 (1.5 110), entity methods 56 (44), player 60
  (54), script entity 12, hudelem 14, and a new vehicle method table of 31
  (0xaec80). `Scr_GetMethod` (0x6e75f) tries player, script entity, vehicle,
  hudelem, then the generic table (VERIFIED). Nothing was removed.
- Added (VERIFIED, the tables): `precacheVehicle`, `getNumVehicles`,
  `precacheTurret`, `spawnTriggerMount`; the 31 vehicle methods (paths,
  speed, turret target and fire, `fireGunner`, heat, compass, usable, engine
  sound, dismount spot, owner); entity `doDamage`, `doDamageMod`,
  `setTakeDamage`, `setBounds`, `linkIntoWorld`, `unlinkFromWorld`,
  `spawnDuplicate`, `verifyPosition`, `getEntityNumber`,
  `clearVehiclePosition`, `getTurretHeat`, `getTurretOverheating`; player
  `getFatigue`, `setFatigue`, `isADS`, `isInVehicle`, `giveClipAmmo`,
  `playLocalAnnouncerSound`; and `playFxOnPlayer`, `rewindFx`, `setWind`,
  `exec`, `isValidPlayer`, `getFullClipAmmo`. The stock UO MP scripts call
  about 45 builtins no 1.1 table has (VERIFIED, `dump_builtins.py` on 1.1
  against the scripts' call sites).
- New engine notifies: `activated`, `deactivated` and `overheating` on
  vehicles and turrets (21.3.2), `turret_fire`, `turret_alt_fire`,
  `turret_gunner_fire`, `vehicle_collision` on vehicles; `vehicle_activated`,
  `vehicle_deactivated`, `artillery` on players (INFERRED from the scripts'
  `waittill`s and the notifying code).
- Fields (VERIFIED): entity `vehicletype`, `capturing`, `vehicle_owner`;
  client `noInactivityKick`; a vehicle-node object (`targetname`, `target`,
  `origin`, `angles`, `speed`, `lookahead`). The field type enum was
  renumbered (`Scr_GetGenericField`).
- Field types 1, 2 and 8: `Scr_GetGenericField` (0x72131),
  `Scr_SetGenericField` (0x71f15), the entity key parser (0x715de) and
  `G_DuplicateEntityFields` (0x7183f) have no case for any of them
  (VERIFIED). The vehicle-node key parser (0x95e32, walking the node table
  0xb33a0) stores type 1 as a `short` and type 2 as a byte, both through
  `atoi` (VERIFIED). It stores type 9 as the second component of a `"%f %f
  %f"` key through `AngleNormalize360Accurate` (VERIFIED), the yaw
  `Scr_GetGenericField` reads back as (0, yaw, 0).
  `GScr_AddFieldsForVehicleNode` (0x983d4) registers 0, 1, 2, 3, 5, 6, 7
  and 9 (VERIFIED). No stock record carries 1, 2 or 8, and no switch in the
  module names 8 (VERIFIED, `dump_script_fields.py`; a grep of the decompile
  for the three table addresses), so 8 stays unnamed. The entity table's
  `light` (type 12) is skipped by its registrar and read by no switch
  (VERIFIED).
- Spawn classnames (0xae800, 32 against 27): `script_vehicle`,
  `script_vehicle_collmap`, `script_vehicle_owner_icon`, `trigger_mount`,
  `trigger_dammage`, plus `info_vehicle_node(_rotate)` (VERIFIED).
- Language: vcod's gsc compiler parses and compiles every UO MP script
  (`every_uo_script_compiles`, VERIFIED). Two SP scripts with an empty first
  argument (`setanimknobrestart(,...)`) stay out. Stock
  `pakuo01.pk3:maps/mp/gametypes/dom.gsc:3377` writes `", "^7`, a binary `^`
  outside a string. Both retail compilers take `|` and `^` at C's
  precedence, and `^` on a string is a runtime error (VERIFIED,
  `probe_bitops` on 1.1d and UO; cod11-gsc-language.md 4).

### 13.1 `giveClipAmmo`, `playFxOnPlayer`, `setWind`

VERIFIED (the instructions), `game.mp.uo.i386.so`; no stock script calls one.

- `giveClipAmmo(weapon, clips)` (`PlayerCmd_giveClipAmmo`): for a weapon the
  player holds, `clips` times the file's `clipSize` (`+0x1f8`) less his
  reserve; above 0 it goes through `Add_Ammo` with the fill flag, so the clip
  is loaded out of it.
- `playFxOnPlayer(id)` (0x6c9a4): above 79 the error `effect id %i is
  invalid`, else the server's cvar `cg_atmos` takes the number.
  `ClientConnect`, the level's start and `GScr_LoadScripts` (0x66628) set it
  back to -1. `coduo_lnxded` does not name the cvar, so it goes to no client
  (INFERRED), and the cgame reads nothing of its own `cg_atmos` (19). vcod's
  server sets the cvar and leaves out the resets.
- `setWind(angles, strength)` (0x6ca27): configstring 12, `%.2f %.2f %.2f
  %.2f`. "USAGE: SetWind <vector angles> <strength>" for none or more than
  two arguments.
- The client: `uo_cgame_mp_x86.dll`'s configstring handler scans index 12 with
  `%f %f %f %f` (0x30039313) and calls syscall 0xf1 (0x3003f2d0) with the
  angles and the strength. `CoDUOMP.exe` 0x4a04f0 keeps
  `forward(pitch, yaw) * strength` at 0x38b5094..9c, units a second; the roll
  is not read. The element spawner is its only reader (0x4a7edb..0x4a7f0b):
  no weather, grass or rope moves by it. What it adds to which element:
  `efx-grammar.md` R6.
- That handler (0x30038e70) has one caller, the server command that changes a
  configstring (0x3003ad5a), and `CG_Init` reads no index 12. So a wind that
  stands in the gamestate does nothing: a client that joins after the call, or
  a `setWind` in a map's `main()`, gets none until a call with other values.
- The effect system's start zeroes it (`CoDUOMP.exe` 0x4af890, syscall 0xeb).
  The cgame makes that call from its registration (0x3002ba50, run by the
  cgame's start only, 0x3002e28d) and from the console command `fxRestart`
  (0x3003f400). So a new map and a `vid_restart` end the wind, and a
  `map_restart` keeps it: `CG_MapRestart` (0x30039500) makes no such call.
- An empty text leaves `sscanf`'s four floats as the stack held them; no
  server sends one.
- 1.1's and 1.5's cgames have no such handler, and their spawners print
  `FX_PORT wind TBD.` for the flag (1.1 `CoDMP.exe` 0x494991, 1.5 0x499eec).
- vcod: `FxSystem::set_wind`, off the command only, as retail; a text without
  four numbers changes nothing. No `fxRestart`.

## 14. Asset formats

- **BSP.** All 37 `.bsp` entries in the UO paks are `IBSP` version 59 with
  1.1's 33 lumps and record sizes; vcod's `bsp::parse` loads all 36 distinct
  maps (19 MP, 17 SP) (VERIFIED). New in the data: content bits 0x4000 and
  0x400000 (section 11), the slick surface bit 0x2 (vcod's `SURF_SLICK`),
  and surface types 12 (ice) and 18 (sand) in MP maps (VERIFIED, material
  lumps).
- **Models and animations.** Every xmodel, xmodelparts, xmodelsurfs and
  xanim in the UO paks is version 14 and loads through vcod's loaders (846
  xmodels, 1304 xanims; VERIFIED).
- **Shaders.** No new stage keywords. New: shader-level `nolightscale` (the
  flamethrower), `surfaceparm` `snow`, `sand`, `gravel`, `hmgstanding`,
  `hmgcrouching`, `slick`, `depthFunc less` twice and an `rgbGen` `noise`
  wave (VERIFIED, keyword diff and `ShaderLib` warnings). Only
  `nolightscale` is new to the parser (`CoDUOMP.exe` 0x5014c4): `noise` is
  1.1's genfunc 6 too, and `depthFunc less` warns and keeps `lequal` on all
  three (VERIFIED). Every stock UO shader script parses without a warning
  (VERIFIED, `cod11-shader-scripts.md` 3).
- **Effects.** 768 `fx/` and 970 `lofx/` files, the latter a new low-detail
  tree; vcod's efx parser reads all 1738 (VERIFIED), seven of `lofx/`
  cut short as retail would (`efx-grammar.md` R12). No string `lofx` is
  in `CoDUOMP.exe`, `CoDUOSP.exe` or any of the install's cgame, game and
  ui modules, whose one effect path format is `fx/%s` (cgame 0x30076e04)
  (VERIFIED, a strings search). So nothing loads the tree (INFERRED). New: a `CameraShake`
  block (82 uses, key `intensity`), emitter keys `rotationAccel`,
  `rotationClamp`, `velocityClamp`, flags `clampRotation`,
  `clampVelocity[XYZ]`, `continualLighting`, spawn flags `oppositeAccel`,
  `oppositeRotation` (VERIFIED; what they do: `efx-grammar.md` R14).
- **Other.** Cinematics are Bink (`video/*.bik`), not RoQ; WAVs are 1.1's
  PCM16 (VERIFIED). Two `.shock` files hold shell shock presets (VERIFIED).
- **Size.** About 10,600 files and 1.85 GB unpacked over 12 paks; 19 stock
  MP maps (`arnhem`, `berlin`, `cassino`, `foy`, `italy`, `kharkov`,
  `kursk`, `ponyri`, `rhinevalley`, `sicily`, `uo_stanjel`, `peaks`,
  `streets`, `uo_carentan`, `uo_dawnville`, `uo_depot`, `uo_harbor`,
  `uo_hurtgen`, `uo_powcamp`) (VERIFIED).

### 14.1 nolightscale

The shader keyword's flag and its one reader, in `CoDUOMP.exe`:

- VERIFIED (the instructions), 0x5014c4..0x5014de: `nolightscale` ORs
  0x2000 into the shader being parsed (flags at 0x388031c, `+0x4c` of the
  shader at 0x38802d0, whose name the parser pushes).
- VERIFIED (the instructions), 0x4f99a0..0x4f99d4: a stage's image load
  turns the shader flags into image flags: no 0x80 (`nomipmaps`) sets 1,
  no 0x100 (`nopicmip`) sets 2, 0x200 (`picmip2`) sets 4, and 0x2000 sets
  0x400. VERIFIED (a search of 0x4b0000..0x540000 for `test` or `and`
  with 0x2000, `test` of a high byte with 0x20 and byte reads at `+0x4d`):
  nothing else tests the flag.
- VERIFIED (the instructions), 0x506051..0x50606b: the upload passes
  `flags & 0x400` to 0x504e80, UO's `R_LightScaleTexture`, on the same
  mip or resample path as 1.1's (cod11-gamma.md 3). 0x504e80 returns at
  0x504e89 unless the format is `GL_RGBA` (0x1908).
- VERIFIED (the instructions), 0x504e80..0x5050a1: with device gamma
  (0x489a04c) an image without 0x400 goes through the intensity table
  (0x3887cc8, skipped when unmipped) and nothing else, as on 1.1; with
  0x400 the result then goes through 0x388bdd0. Without device gamma the
  last table is 0x38879c0 with 0x400 and 0x3887ac8 without.
- VERIFIED (the instructions), 0x50a650 (`R_SetColorMappings`): for each
  i, 0x38879c0 is the unshifted gamma curve, 0x3887ac8 that curve shifted
  left by `overbrightBits` (0x4885898), 0x388bdd0 `i >> overbrightBits`,
  0x3887cc8 `min(255, ftol(i * r_intensity))`. `overbrightBits` is 1 only
  with device gamma, full screen (0x489a0b4) and `r_overBrightBits`
  (0x50a65c..0x50a680), so without device gamma both last tables agree.
- So `nolightscale` halves an uncompressed image's rgb in full screen
  with device gamma, which the ramp's doubling then restores: the texels
  reach the screen as authored. Windowed or with `r_ignorehwgamma 1` it
  changes nothing. INFERRED (from the names).
- VERIFIED, census of `pakuo01.pk3`'s `scripts/flamethrower.shader`, the
  only stock script with the keyword: its 46 blocks map only `.dds`
  images. INFERRED (1.1's image loader passes a DDS image's compressed
  format, cod11-gamma.md 3): the flag reaches no stock texel.
- vcod consumes the keyword and drops the flag
  (`vcod_common::shader`). A third-party TGA or JPG under it draws twice
  as bright as retail in full screen.

## 15. UI and menus

- New script menus `quickrequests`, `quickvehicles`,
  `serverinfo_{bas,ctf,dom}`, settings menus for the new gametypes and
  `options_shoot.menu` (VERIFIED, `ui_mp/`).
- New keywords against 1.1: `disableCvar` (also 1.5), `execOnCvarIntValue`,
  `onAnyKey` (VERIFIED). vcod handles the last two.
- `onAnyKey`: `Menu_HandleKey` (`uo_ui_mp_x86.dll`) hands a key to the focused
  item first (0x40016da8), then to the menu's `execKey` slot (0x40016de6);
  only a key neither took runs the script (`+0x4e4`, 0x40016df5), and then
  the key's own case still runs (the switch at 0x40016e15). VERIFIED (the
  instructions). The ten stock menus with it (`viewmap` and the nine
  `serverinfo_*`) send `close` and close themselves (VERIFIED, the files).
- `menudef.h` renumbers the owner draws: `CG_PLAYER_COMPASS_TANKS` takes 89
  and pushes `CG_PLAYER_BAR_HEALTH`, `_TITLE` and `CG_DRAW_SHADER` one up;
  the tank, jeep and vehicle ammo owner draws take 93..106 (VERIFIED).
  Anything keyed on 1.1's owner draw numbers misdraws UO's `hud.menu`.
  vcod: `hud::hudmenu::OwnerDraw::of`.
- The stock binds add `+sprint` (ALT), `+melee` (SHIFT), `weaponslot
  satchel|binocular|smokegrenade` and `mp_quickmap` (`default_mp.cfg`,
  VERIFIED).

### 15.1 The quick map (`mp_quickmap`, G)

- VERIFIED (the bytes): the cgame's command table row at `0x30071820` pairs
  `mp_quickmap` with `0x30017750`, which calls syscall 0x7c with
  `UIMENU_QUICKMAP` only while `cg.snap`'s `pm_flags` has UO's own-view bit
  0x80000: not for a spectator or a follower. It draws nothing itself.
- VERIFIED (the instructions): `CoDUOMP.exe` 0x403a31 takes the syscall with
  the connection state 6, no demo playing and no fullscreen menu up (UI call
  6), and sends the UI `UI_SetActiveMenu` 12.
- VERIFIED (the instructions): case 12 (`uo_ui_mp_x86.dll` 0x40010142) sets
  the UI key catcher, closes every menu, opens the menu the cvar
  `g_scriptQuickMap` names, `main` when none of that name is loaded, and puts
  the cursor at 639, 479.
- VERIFIED (the files): every stock gametype script sets `g_scriptQuickMap` to
  `viewmap` when a player connects. `ui_mp/scriptmenus/viewmap.menu` draws
  one item, the image `scr_layoutimage` names at 64 32 512 416, and closes on
  a click or any key. It is the menu the team menu's View Map opens, so no
  compass and no player marks are on it.
- vcod: `App::quick_map`.

## 16. Sound

- 15 of the 26 alias CSVs add `lod_min,lod_max` before `channel`, and a
  `type` value `loaded` appears (17 rows) (VERIFIED). vcod's alias parser
  keys columns by header, so both read without error (VERIFIED).
- `soundloadspecs/mp/<map>.csv` (12 maps plus `default.csv`) chooses which
  alias files load per map (VERIFIED, the files). The cgame's syscall 0xc2
  (`CoDUOMP.exe` 0x401f30's case) does nothing for the level already
  loaded; else it strips `maps/mp/` and `.bsp` off the name, lowercases it
  and reads `soundloadspecs/mp/<map>.csv`, then each file it lists in
  turn (0x44fab0, 0x437220) and sorts the table (0x437780) (INFERRED
  (decompile)). The reader 0x437d70 falls back to `default.csv`
  (0x59764c), errors when neither opens; it takes each line's first token,
  skips a blank one or one opening with `#`, and lists a name once
  (0x437ce0's compare) (INFERRED (decompile)). An empty list is a
  `Com_Error` (0x439cc0) (INFERRED (decompile)). vcod-server touches the
  map's spec (or `default.csv`) for its pak list (section 24). vcod's
  client loads every `soundaliases/*.csv`; on a UO connection a level keeps
  only its spec's files, in the spec's order (`AliasTable::for_uo_map`),
  so SP duplicates no longer merge into MP alias groups
  (`panzerIV_idle_low` has 7 rows across files, VERIFIED). The front end
  keeps every file.
- **`loadspec`.** The name it is compared with is bare, `mp_foy`: the syscall
  drops 8 characters once `maps/` matches (0x402ae9..0x402b38) (VERIFIED
  (the instructions)). The compare (0x4369d0) is not 1.1's: `all_mp` counts
  anywhere in a cell, a `!` cell refuses each word it names, and `game_<dir>`
  names the game folder that held the last `.bsp` opened (`game_main`,
  `game_uo`; the folder 0x4935200, written at 0x42d9b0) (VERIFIED (the
  instructions); what the folder is, INFERRED). Stock rows use all three, 1847
  of them `! bomber menu game_main` (VERIFIED, the csvs). vcod applies 1.1's
  compare to the bare name. On each of the 35 stock MP maps both rules keep the
  same rows, 2422 to 2588 (VERIFIED, both rules over the csvs).
- **Shells in flight.** The cgame registers a weapon file's
  `projectileSoundBlend1` and `2` (weaponDef +0xf8 and +0xfc, field table
  rows at 0x30084690 and 0x3008469c) through syscall 0xc3 into weaponInfo
  +0x130 and +0x134 (0x30044513..0x3004453d) (VERIFIED (the instructions)). The
  missile case (0x3001edb0, `eType` 4 in the add-entity jump table at
  0x30022228) skips an `EF_NODRAW` missile and picks both aliases at the
  missile's `lerpOrigin` through 0xc4. Only when both resolve does it hand
  syscall 199 (0x3001efa1, through 0x3003e500) the blend `(closing / 4000 +
  1) / 2`. `closing` is `pos.trDelta`, held to 4000 units a second
  (0x3007c144), dotted with the unit vector to `cg.refdef.vieworg`
  (0x30487a90), clamped to ±4000 (0x3007c140) and, inside 700 units
  (0x3007c13c), scaled by the distance times 1/700 (0x3007c138) (VERIFIED (the instructions) and decompile). A shell flying straight at the view plays the
  second alias, one flying away the first.
  - The stock tank and gun shells (`PanzerIV_turret_mp`,
    `sherman_turret_mp`, `t34_turret_mp`, `su152_turret_mp`,
    `elefant_turret_mp`, `flak88_turret_mp`) name `artillery_whiz_low` and
    `artillery_whiz_high`, one looping file at 1.3 and 0.4 volume, pitch
    0.97 and 1 (VERIFIED, `pakuo04` weapon files, `gmi_mp_artillery.csv`).
  - The same case first plays `projectileSound` (weaponInfo +0xdc) as a
    loop on the missile through 0x3002ca80 (VERIFIED call). 1.1's case does
    the same; vcod plays it on every protocol (cod11-sound-system.md 8,
    "`projectileSound`").
  - vcod: `audio::blend::shell_sources`, beside the blend entities in
    `AudioSystem::step_sound_blends`, heard from the listener;
    `the_uo_tank_capture_shell_whizzes_in_flight` replays the tank
    capture's shell.
- **Lod pick.** UO's alias csvs may carry `lod_min` and `lod_max` (columns
  16 and 17 of `CoDUOMP.exe`'s column table at 0x5c519c, stored at row
  +0x40/+0x44, both -1 when blank: the defaults 0x436770 writes)
  (VERIFIED). The cgame picks every sound through syscall 0xc4 (0x438300)
  with an origin. The engine turns it into the listener distance, -1 for an
  origin of exactly 0 (0x438300..0x43838b), and weighs only the rows
  0x4366b0 admits: any row with a negative `lod_min`, else one with `lod_min
  <= d < lod_max`, and at -1 only a `lod_min` of 0 (INFERRED (decompile)).
  `weap_mg42_loop` and `weap_mg34_loop` in `gmi_mp_vehicles_ge.csv` split on
  it: the near file inside 1800 units, the distant one past it (VERIFIED,
  the csv). vcod: `audio::alias::lod_admits`, `pick_lod`.
- **The pick among the admitted rows**, read off 0x438300..0x438552
  (2026-11-16):
  - The records are 0x4c bytes: `+0x10` the pick counter, `+0x3c`
    `probability`, `+0x40`/`+0x44` the lods, `+0x48` the hash chain
    (VERIFIED, the operands).
  - The lookup (0x436710) calls the name compare (0x436744) and the lod
    test (0x436750) on each record of the hash chain (VERIFIED, the
    calls).
  - It returns the first that passes both, the group's last admitted row
    in sorted order, the chain being LIFO as 1.1's (1e) (INFERRED).
  - Walking back over the group as 1.1's does, a row the inline lod test
    (0x438416..0x438463) refuses branches to 0x4384a7, past the count, the
    weight and the counter maximum at 0x438465..0x4384a5 (INFERRED, the
    branch).
  - The repeat rule compares the admitted count with 2 (0x4384b8) and the
    chosen counter with their maximum (0x4384c5); its second walk
    (0x4384e0..0x438543) counts down that many rows, a refused one adding
    its count back (`inc` at 0x4384f6, `dec` at 0x43853e) (INFERRED, the
    loop's shape).
  - The chosen row's counter becomes that maximum plus one (0x438545)
    (VERIFIED, the store).
  - So 1.1's rule runs over the admitted rows alone: two admitted rows of
    a larger group may repeat, and a pick at another distance leaves these
    rows' counters as they were (INFERRED).
  - vcod: `pick_lod` keeps the group's counters per alias
    (`audio::AudioSystem::pick_counts`);
    `a_lod_pick_repeats_by_the_admitted_rows_alone` pins it.

### 16.1 Sound blend entities

What the cgame's case 9 and syscall 199 do with an `ET_SOUND_BLEND` entity
(section 8). Addresses are `uo_cgame_mp_x86.dll`'s unless named.

- **The game side.** `G_SpawnSoundBlend` (`game.mp.uo.i386.so` 0x5a65d)
  spawns one with `otherEntityNum` 1023; the vehicle init (0x7c935) ties four
  to the vehicle (`otherEntityNum`, `puVar2[0x1d]`): two engine pairs, two MG
  loops (INFERRED (decompile)).
  - `G_SetSoundBlend` (0x5a6a9) writes the two alias indexes to `eventParm`
    and `es.scale` and the blend to `angles2[1]` and links the entity, or
    unlinks it when both indexes are 0 (VERIFIED (the instructions)).
  - `G_SetSoundBlendAndPitch` (0x5a708) would pack a pitch as `-floor(100 *
    pitch) - blend` (`blend` held under 0.99, constants 100.0, 0.99 at
    0xa13e8, 0xa13ec), but writes it to offset 0xd8, `leanf`, which the case
    never reads, and no code calls it (VERIFIED (the instructions), no call site).
  - The vehicle think (Ghidra's 0x97480, VA 0x87480) sets the engine pairs
    from the vehicle file's alias indexes with its idle and engine blends.
    An MG's pair is its weapon's loop alias twice at blend 0 while its
    countdown (+0x2e4, +0x2f0, 50 ms a frame) lasts, then it plays the stop
    alias (INFERRED (decompile)).
- **Position.** `CG_CalcEntityLerpPositions` (0x30021d30) gives an `eType` 9
  entity with `otherEntityNum` other than 1023 that entity's `lerpOrigin`
  and `lerpAngles` (`cg_entities` stride 0x288 at 0x3048c6e0) (VERIFIED (the instructions)). The blend's own origin is 0 on the wire (live, VERIFIED,
  section 19 "Captures"). vcod places it each frame
  (`AudioSystem::set_sound_blends`).
- **Case 9** (0x30021860), VERIFIED (the instructions):
  - nothing when either offset is 0, or under `pm_type` 5 (intermission,
    `cg.snap` +0x10) for a tied entity;
  - each offset plus 661 (0x295) names an alias picked through syscall 0xc4
    at the entity's `lerpOrigin`; either missing plays nothing;
  - the blend lerps `angles2[1]` between `currentState` (+0x6c) and
    `nextState` (+0x160) by `cg.frameInterpolation` (0x304831a8): plainly
    from 0 up; below 0 the whole and fractional parts of the absolute values
    lerp apart, the fraction turned to 1 at 0.99 (0x3007bed0), and come back
    as `-(whole + fraction)`;
  - syscall 199 (0x3003e500) gets the two aliases, the blend, the entity
    number, the `lerpOrigin` and 0.
- **Syscall 199** (`CoDUOMP.exe` 0x452ba0, dispatched at 0x402dc8),
  INFERRED (decompile):
  - It checks the pair (0x452a20: same sound file, loop flag, type,
    channel, master and slave, no random volume or pitch on a looping pair);
    a mismatch only prints a warning.
  - A blend from 0 up plays at pitch scale 1. Below 0 the fraction of its
    absolute value is the blend, and its whole part times 0.01 (0x5b9bf8)
    the pitch scale.
  - Then 0x452870. On a 3D channel, nothing past the blended `dist_max`. A
    voice already playing on the entity with the same two alias names and
    the loop flag is refreshed (0x4523c0): volume to the blend of the rows'
    `vol_min` times 0.8; pitch to the blend of their `pitch_min` when both
    rows fix the pitch (`pitch_min == pitch_max`) and not both at 1; rate to
    that pitch times the pitch scale; 3D position to the origin; frame stamp
    to this frame.
  - Otherwise it ends the entity's sounds on a non-`auto` channel
    (0x451940) and starts the first alias's file at a volume drawn between
    the blended `vol_min` and `vol_max` times 0.8, a pitch drawn between the
    blended pitch bounds, falloff over the blended `dist_min..dist_max`
    (0x4527c0, 0x451cf0).
  - The end-of-frame reaper ends a looping voice no call refreshed, so a
    blend ends with its entity's last frame in the snapshot (INFERRED, the
    frame stamp and section 2 of `cod11-sound-system.md`).
- **The stock rows.** The `panzerIV_*` and `jeep_*` pairs are one file each
  at two volumes (`panzerIV_idle` 0 to 0.75, `panzerIV_engine` 0 to 1.5,
  `jeep_idle` 0 to 0.8, `jeep_engine` 0.2 to 2.5) and, for the jeep's
  engine, two pitches (0.75 to 1.25). An MG loop blends an alias with itself
  (VERIFIED, `gmi_mp_vehicles_ge.csv`).

## 17. Scope estimate and staging

The pre-port estimate is spent: all three stages landed (18 to 22). What
guards each risky area is in the gates of `docs/dev/testing.md`.

## 18. What vcod does

The client side: vcod watches and plays on a UO server.

- **Wire.** `net::protocol::PROTOCOL_V22` is a per-connection descriptor
  beside 1.1's and 1.5's: the tables of section 4 (`net::fields_v22`), the
  vehicle table behind the select bit, the -100 angle codec, 63 HUD elements
  of 30 fields, the 7-bit usercmd weapon, the configstring layout of section
  7 (`Cod1Wire::cs`), `ET_EVENTS` 16. A decoded entity keeps the main table's
  field order whichever table carried it, and an angle holds f32 degrees. A
  UO install connects with 22 and sends 1.5's userinfo; the net probe also
  picks it off the `EXE_SERVER_IS_DIFFERENT_VER\x151.51` refusal.
- **Evidence.** `crates/common/tests/fixtures/net/gamestate-uo.bin` and
  `snapshots-uo.bin` are a spectator's 867 messages on the retail server
  (mp_cassino dm), beside an axis probe running the combat script, the
  spectator following it for stretches. Every frame re-encodes byte for byte
  through protocol 22's tables with the flag maps raw
  (`protocol_22_capture_reencodes_and_maps`, VERIFIED): free spectator
  `pm_flags` 0x100000, a follow 0x340000 (follow, may cycle, may leave) with
  the followed player's stance bits, the tanks in the vehicle table, bullet
  impacts as temp entities of `eType` 194 (16 + 178).
- **Remaps onto 1.1's model**, at decode: events by section 8's table
  (`event_ids::event_v22_to_v1`; `EV_BULLET_HIT` reads as the small hit,
  `EV_PROJECTILE_EXPLODE` and its no-marks twin as the grenade and the
  rocket's no-marks explode, the weapon file naming the effect either way),
  `pm_flags` by section 11's table, `eFlags` by the one-place shift above
  0x7f (section 11), means of death by `modNames` (section 12). An event
  with no 1.1 counterpart comes out as `EV_FOREIGN | id` and is logged once.
- **Data.** `--mod-dir uo` searches `uo/` over the sibling `main/`
  (`pk3::base_dirs`), as section 1's `FS_Startup` order; the stock pak test
  knows `uo/pakuo*`.
- **Drawn.** Players, corpses, items, script models and movers as on 1.1;
  a body off the client's clip sum, which UO's client sums as 1.1's
  (cod11-movers.md 15.8.3).
  `eType` 9 and 14 draw nothing; 15 is the owner icon (19.4.1). The fog and the spectator header's
  timer read their slots through `Cod1Wire::cs` (13 and 14; the retail
  gamestate's 13 holds the fog's `"0"` and 14 the start time, VERIFIED,
  `the_uo_timer_reads_the_rebased_start_slot`). The ammo and health items
  draw at 129..133, and a weapon pickup up to 128 selects
  (`weapon_table::static_item`, `Cod1Wire::max_weapons`, section 12). The
  stock UO script menus open through the same front end as 1.1's, the menu
  block at 1333; `S <n>` plays a local sound like `s`.
- **Vehicles.** A vehicle (`eType` 12) and its wreck (13) draw as their
  `xmodel`, posed as section 9's callback poses them
  (`vcod_common::vehiclepose`): the body sway, turret and barrel, the
  gunner's base and gun, a jeep's steering wheel and front wheels, each a
  control replacing its tag's local rotation. The instance carries the
  callback's material clock (`DynamicModelInstance::shader_time`), so a
  stage of a lone `tcmod scroll` or `tcmod rotate` runs on `time / 1000`
  while the vehicle moves and holds still when it stops. A seated player
  draws at its seat tag of the vehicle as posed that frame, shifted and
  turned with it; a tank's driver not at all. Tags on a posed vehicle serve
  effect bolts (`EntityScene::tag_pose`).
- **Vehicle evidence.** `crates/common/tests/fixtures/net/` holds two driven
  captures from retail UO 1.51b, `tdm` through `client-probes/probe_vehicle`:
  `*-uo-tank.bin` on mp_cassino (`+set probe_vehicletype panzeriv_mp`),
  `*-uo-jeep.bin` on mp_peaks (`willyjeep_mp`, `+set probe_side 75 +set
  probe_pitch 15`). Recipe: the server with the gsc installed as
  `probe_vehicle` and those cvars, then `vcod --net-probe <addr>
  --probe-team axis --probe-vehicle driver --save-snapshots --capture-tag
  <tag> --probe-secs 40` and, 3 s later, a second `--probe-vehicle gunner`.
  The gunner waits for the driver's seat before its use tap and the driver
  for both seats before it drives, so they land in seats 1 and 2 in any
  join order. Both captures re-encode frame for frame
  (`uo_vehicle_captures_reencode`, VERIFIED);
  `posed_tags_follow_the_captured_fields` poses every frame pair on the
  models' tag binds.
- **Events, effects, HUD.** Section 19.
- **Wheel dust** is `coduo-vehicles.md` 15.
- **Not done.** The wheel suspension of section 9 (0.024 units at most on
  the stock vehicles, not drawn) and the
  rest of section 19's "Not done". No UO binary reads `lofx/` (section
  13). The own gunner's gun and the drawn steer
  are `coduo-vehicles.md` 9, a shell's sound blend section 16, the server
  sections 20 to 22.
- **Playing on foot.** The client predicts under `MoveRules::Uo` and sends
  `+sprint` as `buttons` 0x8; `coduo-movement.md` 10 has what that covers.
- **Playing in a vehicle.** The client gets in and out with the use key,
  changes seats with `weapnext`/`weapprev`, drives, turns the turret and
  fires through the stock keys, predicts the seat's view clamps and sight,
  and puts the camera where `CG_VehicleView` does, the local gunner's view
  on its gun included (`coduo-vehicles.md`).
- **The net probe.** Every scripted mode reads through protocol 22 and
  prints 1.1's event ids and means of death (`docs/dev/retail.md`, "On 1.5
  and UO"). Against retail 1.51b on mp_cassino and mp_carentan dm (live,
  VERIFIED): the combat script saw its shots (`weaponstate` 3,
  `EV_FIRE_WEAPON` 163 printed as 1.1's 159); a suicide obituary's parm 149
  (MOD 21) printed as 150; the weapon-select probe read `EV_PUTAWAY_WEAPON`
  and `EV_RAISE_WEAPON` as 1.1's 156 and 155. On mp_carentan dm the grenade
  script threw one frag, and its second frag switch raised `EV_NOAMMO` (UO
  151) with the carbine left in hand (live, VERIFIED). The stock loadout
  there carries one frag (INFERRED).

## 19. Events, effects and the HUD

What the UO cgame (`uo_cgame_mp_x86.dll`, base 0x30000000) does with section
8's events and what its HUD draws beyond 1.1's. Addresses are the DLL's
unless named. Live rows come from `client-probes/probe_uofx.gsc` on the
retail server (recipe at the end).

### 19.1 Event dispatch

`CG_EntityEvent` is 0x30022810. Events 139..210 jump through the table at
0x30023564 indexed by `event - 0x8b`; the slots for the events marked so
below point at 0x30023539 (`CG_Error("Unknown event: '%s'")`) or 0x3002355a
(nothing) (VERIFIED, table bytes). 0x3002ca50 plays a sound on an entity;
0x3002ca80 plays one at a position as `ENTITYNUM_WORLD`, the handle in EAX
and the position in ECX (VERIFIED, call sites). The sound handles are
registered in 0x3002b560 (VERIFIED, strings).

| UO id | Event | What the cgame does | Label |
|---|---|---|---|
| 140 | `EV_FATIGUE_LAST_SOUND` | `fatigue_breath` (handle 0x3044c1f4) on the entity, case 0x30022b3c | VERIFIED |
| 141 | `EV_FATIGUE_SOUND` | `sprint_breath_last` (0x3044c1f8), an alias no stock csv has; the game raises only 140 (`PM_PlayFatigueSound` 0x2a968, `PM_UpdateFatigue` 0x2aa22 in `game.mp.uo.i386.so`) | VERIFIED |
| 160, 161 | `EV_DEPLOY_WEAPON`, `EV_BREAKDOWN_WEAPON` | the weapon's `deploySound` / `breakdownSound` (weaponInfo +0x110 / +0x114, base 0x30413580 stride 0x1c4) on the entity | VERIFIED |
| 163..166, 173..175 | the fire events | `CG_FireWeapon` 0x30047d20: the weapon is the parm's low seven bits when set, else `es.weapon`; bit 7 has the client trace the bullet itself (0x30045550). On a vehicle (`eType` 12) the flash plays on `tag_altfire` for 164, `tag_secondary_flash` for 165 (the gunner), else `tag_flash`, and shows its gunner the view's (`coduo-vehicles.md` 9); a `gas` weapon (`weaponType` 4) returns before flash and sound. The sound of every one starts at the firing entity's `tag_flash`, a vehicle's too, else at its origin (0x30047fad..0x30047fff) | VERIFIED |
| 176 | `EV_BULLET_TRACER` | case 0x30023172: a tracer from `trBase` to `origin2` through 0x30048260, the weapon in `eventParm`, no chance roll (the server rolled `g_tracerChance` or `g_tracerChanceLMG`, `Bullet_Fire_Extended`); 1.1's cgame has no case for it and no 1.1 game raises it | VERIFIED |
| 178 | `EV_BULLET_HIT` | pre-event 0x30048e60: the normal effect at `ByteToDir(parm)` and the reflected one at `ByteToDir(es.scale)`, both from the row of the shooter's weapon's `ammoType` (weaponDef +0x90; smg 0, pistol 1, rifle 2, lmg 3, hmg 4, umg 5, enum 0x30084368); `bullet_small_<surface>` for smg and pistol rounds, `bullet_large_<surface>` for the rest (0x30048ef3); no tracer from a grenade or projectile weapon | VERIFIED |
| 181 | `EV_GRENADE_BOUNCE` | `satchel_bounce` (0x3044c200) for a weapon with `cloth` set (weaponDef +0x33c, the satchel), else `grenade_bounce_<surface>`; then the `grenade_bounce` effect row | VERIFIED |
| 182 | `EV_GRENADE_SPOON` | `us_grenade_lever` (0x3044c1fc) at the position | VERIFIED |
| 183, 184 | `EV_PROJECTILE_LAUNCH`, `_INCOMING` | parm = explosion type; only artillery (4) and mortar (5) register a sound: `shell_flash`, `barrage_incoming` | VERIFIED |
| 185, 186 | `EV_PROJECTILE_EXPLODE(_NOMARKS)` | case 0x30023355: explosion type in `es.scale` (offset 0xdc), 8 `none` skips the row; smoke (1) bolts its row's effect to the grenade's `g_body`; else the row's 24th column (`vehicle`) when `eFlags` 0x100000 (a vehicle hit, `G_MissileImpact` 0x5db67) and it has one, else the surface's; the sound table 0x3044bc30 (`type * 23 + surface`) registers grenade, rocket, artillery, mortar and tank rows only; then the weapon's `projExplosionEffect` and `projExplosionSound` | VERIFIED |
| 187, 188, 190, 198, 199 | molotov explodes, `EV_BULLET`, `EV_PLAY_FX_ON_PLAYER`, `EV_STOP_ATTACHED_FX` | `CG_Error`; no `game.mp.uo.i386.so` code raises 198 or 199, and `playFxOnPlayer` sets the client's `cg_atmos`, which nothing reads | VERIFIED |
| 201 | `EV_EARTHQUAKE` | pre-event 0x30023866: scale `angles2[0]`, radius `angles2[1]`, duration in ms as a float in `angles2[2]` (1.1: `es.time`) | VERIFIED, live: `earthquake(0.4, 1.5, origin, 600)` arrives as `[0.4, 600, 1500]` |
| 202, 210 | `EV_REMOVE_WEAPON_ATTACHMENTS`, `EV_GRENADE_SUICIDE` | nothing | VERIFIED |
| 208 | `EV_OVERHEATING` | `mg_overheat_vehicle` when the carrier's `eType & 0xc` (a turret, a vehicle) else `mg_overheat`, at the origin; raised by `turret_think` 0x5c1f2 and the vehicle MGs | VERIFIED |

- **Impact tables.** `CG_RegisterImpactEffects` 0x3001dfb0 reads every
  `fx/*.csv` in name order, a later file's row replacing an earlier one's
  (`gmi_impacts.csv`, then UO's `iw_impacts.csv`), over 22 impact types: six
  bullet classes by normal and reflect, the eight explosion types,
  `grenade_bounce` and `molotov_explode_reflect`. A surface named `vehicle`
  takes index 23 (0x3001dd30) (VERIFIED).
- **A leading slash.** `fx/map_trenches/mortar_mz.efx` (pakuo00), which
  mp_berlin's `mp_mortar_mz` chains to, names
  `/fx/map_trenches/mortar_mz_nest`. `FS_FOpenFileRead` skips every leading
  `/` and `\` before its search (CoDMP.exe 0x00429a70, CoDUOMP.exe
  0x0042d760, coduo_lnxded 0x08061a74) (VERIFIED (the instructions), the three decompilations).
  vcod's `Pk3Fs` key drops them too (`path_key`); without that the nest
  effect reads as missing.
- **Backslashed rows.** `gmi_impacts.csv` spells every `artillery_explode`,
  `mortar_explode`, `smoke_grenade_explode` and `tank_explode` path with
  backslashes (`fx\weapon\explosions\tank_dirt.efx`), and UO's
  `iw_impacts.csv` its `grenade_explode`, `rocket_explode` and
  `molotov_explode_normal` ones. The bullet, bounce and b17 rows use
  slashes, as all of 1.1's `iw_impacts.csv` does (VERIFIED, the paks).
  - The engine's pak lookup reads a backslash as a slash: `FS_HashFileName`
    (coduo_lnxded 0x806077a, `cmpl $0x5c` then `movl $0x2f`) and
    `FS_FilenameCompare` (0x806161e, `\` and `:` to `/`) (VERIFIED (the instructions) of the dedicated server). The client reads one the same
    way (VERIFIED, `CoDUOMP.exe` disassembly): `FS_FOpenFileRead`
    (0x42d760) hashes the name at 0x42d7dd with 0x42c990, which lowers
    each byte (0x56d1fd), stops at `.`, reads `\` (`cmp $0x5c`) as `/`,
    sums `c * (i + 119)` and folds `h ^ h >> 10 ^ h >> 20` under the table
    size, and compares the chain's names at 0x42d805 with 0x42d440, which
    upper-cases `a`..`z` and reads `\` and `:` as `/`. A `:` takes another
    hash than a `/`, so only the backslash finds the file. INFERRED.
  - vcod's `Pk3Fs` keys a lookup the same way. Without it every UO explode
    row misses its file, and a tank shell, artillery or mortar round or frag
    draws only the weapon's own `projExplosionEffect`
    (`every_uo_explode_row_reads_its_effect`,
    `the_uo_tank_capture_shells_draw_off_backslashed_rows`).
  - vcod-server sends the shells' explodes as retail does: under
    `client-probes/probe_vehicle` on mp_cassino, a `--probe-vehicle driver`
    over UDP saw 185 on `eType` 0, type 6, weapon 42, `eFlags` 0x8000, at
    (3365 -2708 89) on plaster (16, parm 32) and (4200 -2807 41) on rock
    (17, parm 42), the second first seen exploded. Each drew 41-70
    particles, a mark and a light through the client's effect system (live,
    VERIFIED).
- **MG fire loop.** `CG_FireWeapon` sets `cent+0x204` to `fireTime` + 51 ms
  when the weapon has a `loopFireSound`. 0x300490b0, called from
  `CG_AddPlayerWeapon` for player bodies off a turret and out of a vehicle,
  counts it down by the frame time, plays the loop at `tag_flash` while it
  lasts and `stopFireSound` once at the end (VERIFIED).
  - The origin, VERIFIED (the instructions) 0x300490fb..0x300491ab: `CG_FireWeapon`'s
    arms; the ridden body's viewmodel tag (0x3001fec0, behind the weapon's
    viewmodel at `weapons + 0x1c4 * w`) at 0x30049116; another body's world
    tag (syscall 0xa5 on `es.number`, then 0x3001fdf0) at 0x3004915c; else
    `es.pos` at the frame's time (0x30005f30) at 0x3004918e. The start
    0x3002ca80 takes the loop's handle (`weapons + 0x128`) in `eax`, the
    origin in `ecx` and `es.number` pushed, every frame time is left.
  - The frame's call reaches syscall 0xc6, `CoDUOMP.exe` 0x4529f0, which
    hands 0x452870 the alias as both rows of a blend at 0 (VERIFIED (the
    instructions), the dispatch at 0x402d9f and the call at 0x452a0a). On
    a loop already playing on the entity that is the looping dedupe
    0x4523c0 of section 16's syscall 199: it sets the volume to the row's
    `vol_min` times 0.8 (0x5b9c20, VERIFIED bytes), the pitch to `pitch_min` when the row
    fixes it and not at 1, the rate and the 3D position (0x4510d0 on the
    origin, called at 0x45251c), and the frame stamp, and starts nothing
    (VERIFIED (the instructions), 0x4523c0..0x4527a4). It writes nothing
    to a 3D voice's entity offset (`+0x28`, 0x9cc010 in the 0x38-byte
    record at 0x9cbfe8; its only stores are the stream rows' 0x9ccff8, at
    0x452776..0x452788) (VERIFIED (the instructions)).
  - Each frame `S_Update`'s voice pass (0x454530) runs 0x4541d0 on every
    live 3D voice, which rebuilds its position from that offset in the
    frame cgame `vmMain` 14 returns for its entity (0x451030, `push 0xe` at
    0x451043) and sets it (0x4510d0 at 0x454224) (VERIFIED (the
    instructions)). So the loop stays at its first start's offset in the
    body's frame and is not restarted; the refresh's own placement holds
    until the voice pass (INFERRED, Q3's `CL_Frame` order). The start draws
    the volume between `vol_min` and `vol_max` (0x4527c0); every later
    frame drops it to `vol_min` (INFERRED, the two paths). On the stock
    rows that is 1.25 against a start up to 1.4 (`weap_mg42_loop`,
    `weap_sg43_loop`; VERIFIED, `gmi_mp_vehicles_ge.csv` and its kin).
  - vcod starts the loop and the stop as a `Source::Tag` at that origin
    (`AudioSystem::fire_loop_source`), keeps one voice on the entity's
    frame (`cod11-sound-system.md` 8) and refreshes its volume and fixed
    pitch each frame (`AudioSystem::refresh_loop`); on a UO connection the
    `loopSound` and `projectileSound` loops, which run through the same
    0x3002ca80, refresh alike each snapshot. The cull before the
    refresh is ported (`refresh_loop`): VERIFIED (the instructions),
    0x452870..0x452917, on every channel but 1 and 6 to 9 (`[row+0x2c]`),
    it blends `dist_max` (`[row+0x28]`) at the blend, squares it and the
    listener's distance to the origin (0x9cbfa8, the call's `eax`), and
    returns 0 at 0x45298c when `dist_max`² is below the distance² (`fcompp`,
    `test ah,5`, `jnp`): strict, so a body at exactly `dist_max` is
    refreshed. A culled call reaches neither 0x4523c0 nor a start, so the
    frame stamp stays and the reaper ends the voice; the next call that is
    in range finds no voice and starts one (0x4527c0), which is the owner's
    restart (INFERRED, the reaper). vcod stops the voice in the refresh
    and the owner's next frame starts it again.
  - A turret's loop rides `es.loopSound` from `turret_think` 0x6bc29; a
    vehicle's MGs ride its sound blend entities (VERIFIED,
    `game.mp.uo.i386.so`).
  - The gate, VERIFIED (the instructions) 0x30045ca0..0x30045d96 in
    `uo_cgame_mp_x86.dll` 1.51: `CG_AddPlayerWeapon`'s first argument is
    the playerstate, null on the world-model pass; the call to 0x300490b0
    at 0x30045d96 runs on that pass alone (`test ebp,ebp` at 0x30045d86),
    with the centity, the second argument. A body with `es.eFlags &
    0x106000` returns at 0x30046470 unless `es+0x88` reads `& 0x38 == 8`
    and `& 7 == 3` (0x30045d4e..0x30045d66), the seat that keeps its
    rider's weapon (`coduo-vehicles.md` 13.7, "The angle updater on a
    rider").
  - The own body. INFERRED, Q3's shape: its predicted events run
    `CG_FireWeapon` on the predicted player entity, whose state the cgame
    builds from the playerstate, so the loop arms for the own shots as
    for anyone's. vcod arms it in `audio::cues::fire_loop` on a player
    body's fire event with no mount or seat bit; `play::events::game_event`
    builds the predicted ones as `ET_PLAYER` with the sim's mount and
    seat bits. A stock lmg (mg34, mg30cal, dp28) has no `fireSound`, so
    an own shot that arms nothing is silent (VERIFIED, `weapons/mp/` in
    `pakuo04.pk3`). vcod keeps every seat out, the rider's weapon seat
    included (INFERRED: a rider cannot deploy an lmg).
- **The fire alias.** `CG_FireWeapon` reads three of the weapon's sound
  handles off its weaponInfo (base 0x30413580, stride 0x1c4), whatever its
  `weaponClass` (VERIFIED (the instructions), 0x30047f0d..0x3004800e):
  - `loopFireSound` (+0x128) arms the loop above at 0x30047f11.
  - `fireSound` (+0xe4) is the shot's alias; `lastShotSound` (+0xec)
    replaces it at 0x30047f56 when set and the event is 166
    (`EV_FIRE_WEAPON_LASTSHOT`). A zero handle skips the play at
    0x30047f5a; else 0x3002ca80 plays it at 0x3004800e.
  - The register pass 0x30044338..0x3004450d fills them from the weapon
    def's `fireSound` (+0xac), `lastShotSound` (+0xbc) and `loopFireSound`
    (+0xb0) (field table 0x300845ac, 0x300845dc, 0x300845b8). Only
    `raiseSound` and `putawaySound` fall back to an alias by name
    (`weap_raise`, `weap_putaway`, 0x3004441a and 0x3004446a); a blank
    fire key stays silent (VERIFIED (the instructions)).
  - UO's def also has `fireEchoSound` (+0xb8, handle +0xe8) (VERIFIED, the
    table at 0x300845d0); no stock weapon file sets it, and
    `CG_FireWeapon` does not read it (VERIFIED (the instructions), the
    range above).
  - `bren_mp` is `weaponClass rifle`, `ammoType lmg`, with `fireSound
    weap_bren_fire` and no `loopFireSound`, in both `pakuo04.pk3` and its
    `pakuo07.pk3` override (VERIFIED, the files). `weap_bren_fire` is a two-row
    near and distant alias in `gmi_mp_weap_uk.csv` and
    `gmi_mp_weap_all_allied.csv` (`pakuo03.pk3`); the loadspecs of
    `default`, mp_arnhem, mp_italy and mp_sicily load one of them, the US
    and Russian maps' neither (VERIFIED, `soundloadspecs/mp/`). vcod's
    `audio::cues::resolve` plays it on each shot, own or another's.
  - The stock files with neither a `fireSound` nor a `loopFireSound` are
    `binoculars_mp` and `binoculars_artillery_mp` (`weaponType spotter`)
    and `flamethrower_mp` (`gas`, which returns at 0x30047da5 before the
    flash and sound; its sounds are under Flamethrower below) (VERIFIED,
    the files). Retail plays nothing through `CG_FireWeapon` for any of
    them, nor does vcod.
- **Flamethrower.** No event: `CG_Player` (call 0x30034618) streams chunks
  while the body's `eFlags` 0x200 (firing) is up with a `gas` weapon; the
  view weapon does the same at 0x30046387 (VERIFIED).
  - The chunk system 0x30024050..0x30029210 is RTCW's `cg_flamethrower.c`
    reworked (VERIFIED, the constants): 8192 chunks, nozzle speed 1800 u/s,
    minimum 60, friction up to 7200 u/s per s (section 19.3.2), life 1166
    ms (19.3.2, "The life"), start size 16, size cap 290, growth `sizeMax / life / (2 (v / 1800)^3 + 0.8)` per ms, chunk
    spacing `k * 8.89` ms (0.75 own view, 0.35 others, the latter scaled by
    eye distance over 2048 clamped to 1..2.93), a hit clipping the chunk
    along the face at a quarter speed ("Residue" below), sprite
    `flamethrowerFire{2..44}` by the share of life spent, smoke
    `flameSmoke1..6`. Which UO function stands for which RTCW one is read
    off their structure (INFERRED).
  - Sounds: `flamethrower_start` on a new stream, `flamethrower_fire` held
    while firing, `flamethrower_cooldown` on release (0x30029210, VERIFIED).
  - On the wire a flamethrower shot is a plain `EV_FIRE_WEAPON` (163) with
    parm 0, and the shooter's `eFlags` carry 0x200 while it fires (live,
    VERIFIED). The victim's client reports the burn with `fdc <entnum>`
    (0x300291c0) and `wbuttons` 0x1 ("The flame report" below).
- **CameraShake.** CoDUOMP.exe parses the efx primitive as type 0xc
  (0x4a6900). At runtime (0x4a908a) it calls the cgame's vmMain 16
  (0x3002b0e0) with `intensity * 0.05` (parsed into `bounce`'s slot,
  0x4ac0c0, so the later key wins), a random `life` in ms, the effect's
  origin and a random `radius`, which starts the earthquake core 0x3001b420
  (VERIFIED). UO's core also jitters `refdef.vieworg` by up to 0.8 units
  (VERIFIED).
- **`F <ms>`.** `CG_ServerCommand` 0x3003ac90 hands it to trap 0xf0,
  CoDUOMP.exe 0x4af950, which frees every effect started in the last `ms`.
  The server's `rewindFx(player, seconds)` sends it to that player only
  (VERIFIED, live: the shooter got it, the spectator did not).

#### 19.1.1 The shake's view jitter

The quake shake is 0x3001b550, which the frame 0x30042160 calls at
0x300425ca after the view 0x30041a30 (0x300425ba), when `[0x30459150]`
reads 0 (VERIFIED (the instructions)). What `[0x30459150]` stands for was
not read. It is 1.1's 0x30017f00 (`cod11-combat.md` 17.2) with two
additions (VERIFIED (the instructions), 0x3001b550..0x3001b71f):

- **The slots.** Four of 0x24 bytes from 0x3048b52c, each scored by
  0x3001b390 against `refdef.vieworg` (0x30487a90), strength and fade at
  +0x1c and +0x20; the strongest above 0 wins, as on 1.1 (VERIFIED (the
  instructions)).
- **A floor.** `[0x3048b5c0]`, when above that strength, replaces strength
  and fade both (0x3001b5b1..0x3001b5ce, VERIFIED (the instructions)). The
  entity pass zeroes it every frame (0x3001f901) and no other instruction
  names it (VERIFIED, a search of the disassembly). It therefore reads 0
  at the shake (INFERRED).
- **No quake.** The phase `(2 * rand() / 32768 - 1) * pi` (0x3007bec0
  1/32768, 0x3007bd88 pi) to 0x3048b5bc, nothing else (VERIFIED (the
  instructions), 0x3001b5e3..0x3001b606).
- **The jitter.** The strength capped at 1.0 (0x3001b610..0x3001b621),
  times 0.8 (0x3007bdf0) is the reach; three `rand()` draws (0x3005b879,
  msvcrt's LCG on the thread's `_holdrand`, VERIFIED (the instructions))
  each give `(2 * rand() / 32768 - 1) * reach`, added to
  `refdef.vieworg` x, y and z in that order (0x3001b629..0x3001b695,
  VERIFIED (the instructions)). So the eye moves up to 0.8 units an axis
  at full strength, a fresh draw each shaking frame (INFERRED, the
  arithmetic).
- **The angles.** Then 1.1's three waves on the refdef's angles: `sin(t *
  {25.13, 47.12, 37.70} + phase) * strength * fade * {18, 16, 10}`, `t`
  `cg.time * 0.0016666667` (0x3007bf18, 0x3007bf14, 0x3007bf0c,
  0x3007bf08, 0x3007bf10, 0x3007bf00, 0x3007bda4; VERIFIED (the
  instructions), 0x3001b69b..0x3001b716).
- 1.1's 0x30017f00 writes only the phase (0x3020d084) and the three angles
  (0x302095cc..0x302095d4) and calls `rand()` once, for the phase
  (VERIFIED (the instructions), 1.1 `cgame_mp_x86.dll`
  0x30017f00..0x30018060).

vcod: `play::quake::Quakes::shake` adds the offset on a UO connection
(`live_frame.rs` moves the camera by it), drawing from the phase's
`MsvcRand`; `a_uo_shake_jitters_the_eye_within_its_strength` pins the
draws. The floor is left out, being 0.

#### 19.1.2 The fade of a mark

`CG_AddMarks` is 0x3002e8c0, 1.1's 0x300238f0 (cod11-events-and-fx.md 9.3)
with another window (VERIFIED (the instructions), 0x3002e940..0x3002e970):
a mark goes over the last 0.15 (0x3007c018) of its life, `fade = ftol(left *
alpha * 255 / (life * 0.15))`, `alpha` the mark's own (`+0x20`), where 1.1
and 1.5 take the last half and start at 255. So a rocket's soot mark of 20 s
stands whole for 17 s. Every permanent mark goes by it, a bullet hole too
(INFERRED, the one pool). vcod: `marks::Fade::UoAlpha`.

### 19.2 Client-traced rounds

A vehicle MG's round (`CMD_VEH_FireTurret` 0x8ee02, `CMD_VEH_FireAltTurret`
0x8f57e in `game.mp.uo.i386.so`) and a mounted MG's (0x5aaa9) fire through
`Bullet_Fire` and set parm bit 7 when it returned 0 (`or 0x80` at 0x8f4a7,
0x8fc06; `mov 0x80` at 0x5abb7). `Bullet_Fire_Extended` returns 0 when it
raised nothing: no `EV_BULLET_HIT` (a hit on a non-client is sent only when
the shooter is its own inflictor or the trace named a part) and no
`EV_BULLET_TRACER` (rolled only on a client hit or a miss under the same
condition) (INFERRED (disassembly) and decompile). A vehicle's inflictor is
the vehicle and its attacker the crewman, so a round into the world comes
with the bit and one into a player or a part-named model without it
(INFERRED). Live, the jeep capture's one round without the bit, at 26600,
rode with the server's own `EV_BULLET_HIT`, surface 11 (VERIFIED).

The cgame side, `uo_cgame_mp_x86.dll`:

- **Where.** `CG_FireWeapon` passes the bit to the flash (0x30047ef6), for
  a vehicle on its fire event's tag and for a turret (`eType` 11) on
  `tag_flash` (the events' tag index 0, 0x3002308d). The flash (0x30045c10)
  traces only after its effect plays (the weapon has a flash effect and the
  tag resolves), from the same tag (0x30045c83) (VERIFIED (the instructions)).
- **Once a frame.** 0x30045550 returns at once when it already traced the
  same entity at this `cg.time` (0x300dca18, 0x300dca20) (VERIFIED (the instructions)). No capture carries two rounds of one vehicle in one
  snapshot (live, VERIFIED).
- **The axis.** The tag's world matrix (0x3001fdf0). For `tag_altfire` (the
  coaxial, string 0x3007ac10) instead: a trace from `cg.refdef.vieworg`
  10240 units (0x3007c3ec) along `cg.snap`'s `ps.viewangles` (snapshot
  +0xf4), then the tag's angles turned toward that end point by
  `AngleSubtract` (0x3004bd70), at most 5 degrees of pitch and 2 of yaw
  (0x3007c3e8, 0x3007bde0, 0x3007c150, 0x3007bce4), roll kept (VERIFIED (the instructions)). The server turns the gun the same way toward its driver's
  aim before its own trace (0x8ee02) (INFERRED (decompile)).
- **The spread.** Up to eight draws: `hipSpreadStandMin + rand() / 32768 *
  hipSpreadMax` degrees (weaponDef +0x298 and +0x2a4, which a turret file
  names `minSpread` and `maxSpread`: the cgame's field table gives both
  names the same offsets), then 0x3000fa20: `end = start + forward * 10000 +
  r * tan(spread) * 10000` along the two other axes, `r` and the angle each
  a uniform draw (0x30049270) (VERIFIED (the instructions)). The stock vehicle MGs
  are `minSpread` 0.1, `maxSpread` 2 (VERIFIED, `pakuo` weapon files).
- **The trace.** `CG_Trace` (0x30035310: syscall 0x26, then the solid
  entities, 0x300350d0) from the tag under mask 0x2802031 skipping the
  shooter. Then one under 0x10000 (skipping the shooter only for
  `tag_altfire`: the string compare at 0x300459b8 picks the shooter, else
  0x3fe), which replaces the first when its fraction is smaller and its
  entity is not 0x3ff, valid and of `eType` 12 (0x300459fc..0x30045a46, a
  0x30-byte copy) (VERIFIED (the instructions)). A collmap's brushes carry
  0x28031640, which holds 0x10000 and none of 0x2802031 (coduo-vehicles.md
  10.3), so only the second trace meets a hull (VERIFIED, the BSP, through
  `the_uo_tank_capture_collmaps_stop_only_the_second_trace`). A hit entity
  below 64 (a player) draws again; after eight such, nothing (INFERRED (disassembly)).
- **A miss.** A fraction of 1 or a surface with flag 0x4 (sky): a tracer
  from the tag to the end on a roll under `cg_tracerchance` 0.4, or
  `cg_tracerchancelmg` 0.7 for an `ammoType` 3..5 weapon (vmCvars
  0x30456200, 0x30455900) (VERIFIED, the table and 0x30045a77).
- **A hit.** `CG_BulletHitEvent` (0x30048e60), the pre-event's own
  function, with the end point, the normal, the reflection `dir - 2 (dir .
  n) n`, the weapon, the surface `(surfaceFlags >> 20) & 0x1f` and the seat:
  2 for `tag_secondary_flash`, else 1 (INFERRED (disassembly)). It draws the
  ammo type's normal and reflected rows. Its tracer comes off the vehicle's
  `tag_secondary_flash` for seat 2 and `tag_altfire` for seat 1, or a
  turret's own `tag_flash`, through the same roll (0x30048d60) (VERIFIED (the instructions)). It plays a sound at the point through 0x3002ca80, the alias in
  EAX (VERIFIED, call). The alias is the pre-event's surface sound
  (INFERRED).
- **The tracer cvars.** A heavy round's tracer (`ammoType` 3..5) is a local
  entity flagged 0x20 (0x300482f8), drawn with `cg_tracerlengthlmg` 220 and
  `cg_tracerwidthlmg` 1.6 instead of `cg_tracerlength` 160 and
  `cg_tracerwidth` 0.8 (0x3002ab06) (VERIFIED, the table and disassembly).
  The draw (0x30048460) multiplies the width by `cg_tracernightscale`
  (vmCvar 0x3048c380, default 5) while the `sv_night` vmCvar's integer
  (0x30421e4c, the cvar row naming `sv_night`) is set (0x3004853d), for the
  moving streak and the flesh segment alike (callers 0x3002abae,
  0x30048b52) (VERIFIED, the cvar table and disassembly). `sv_night` rides
  the systeminfo (configstring 1); `maps/mp/mp_berlin_fx.gsc` sets it to 1,
  the other stock maps to 0 (VERIFIED, `pakuo00`). 1.1's and 1.5's cgames
  have no `sv_night` (VERIFIED, strings).
- **The tracer's length gate.** The streak's spawn (0x30048260; callers
  0x3002317f `EV_BULLET_TRACER`, 0x30045bee a traced miss, 0x30048e46 the
  bullet hit's tracer) normalizes `end - start` and spawns nothing when that
  length is under the tracer length, `cg_tracerlengthlmg` for a heavy round
  (`fcomp` at 0x300482ff, the `jnp` skip on C0) (VERIFIED (the instructions)).
  Otherwise it is 1.1's `CG_SpawnTracer` (efx-grammar.md R8) with the local
  entity's 0x20 flag. 1.5's spawn (0x3003a680) discards the length (`fstp
  st(0)` at 0x3003a6dc) and 1.1's reads none (VERIFIED (the instructions)). vcod:
  `fx::sim::UoRules`, set per frame on a UO connection.
- **A player's round.** `CG_CalcMuzzlePoint` (0x30048b60) is 1.1's
  (`cod11-events-and-fx.md` 6): the shooter's `tag_flash`, else `trBase`
  plus the stance's `bg_viewheight`; for the ridden body `ps.origin` plus
  `viewHeightCurrent` (`ps+0xf8`) and the lean, moved forward first for a
  deployed `lmg` (`weaponClass` 3, `pm_flags` 0x20) (INFERRED (decompile)).
  It adds no walk bob, unlike the server's `CalcMuzzlePoint` (0x7b8ea,
  `cod11-combat.md` 2.1). A server's `EV_BULLET_TRACER` draws from its own
  `trBase`, that server muzzle.

### 19.3 The flame report

The server never traces a flame: the victim's cgame tests its own flame
chunks against its own box and reports the burn (section 21,
"Flamethrower"). Addresses are `uo_cgame_mp_x86.dll` unless named.

- **Where it runs.** `CG_AddFlameChunks` (0x30027d10) runs every frame from
  the draw (call at 0x3004262e, after the view weapon). Its chunk clock is
  `2 * cg.time` in half-ms ticks (`0x300ab718`, from the `fild cg.time; fadd
  st,st` at 0x30026904) (VERIFIED). After a frame's move pass it clears the
  in-flame flag `0x300d9758` if the local client's check time
  (`centFlameInfo` row 0x300ab7bc, stride 0xb8, indexed by
  `cg.snap->ps.clientNum`) is behind the clock, draws every chain, sets
  that check time 100 ticks (50 ms) on if it was behind, and hands the flag
  to the exe through trap 0x58 (0x30029199) (VERIFIED). `cg.snap` is
  0x30459160, the playerstate at +0xc (`CG_TransitionSnapshot` stores
  0x30459164 into it; `clientNum` +0xe0, `origin` +0x20, `mins` +0x568,
  `maxs` +0x574 match the UO netfield offsets 0xd4, 0x14, 0x55c, 0x568)
  (VERIFIED). So the check runs once per 50 ms and the flag holds in
  between (INFERRED, the order).
- **Which chunks.** The sprite add (0x300268e0) returns for chunk type 3
  (`+0x2c`, the smoke `0x30027ad0` spawns) and 1, and for a negative alpha.
  It tests a chunk of any other type but type 2 with `+0x14` not -1 (a
  stream's trail flame, 19.3.3), so the stream's type 0 chunks, a
  residue's flames and the type 5 smoke, when `rand() % 5 == 0` and its
  life fraction (`+0xe8`) is under 0.9 (`0x3007c038`), passing the owner
  (`+0x38`), the size (`+0xe4`) and the origin (`+0xd8`, in EDI)
  (VERIFIED (the instructions) 0x300268fa..0x3002698c: `cmp eax,0x2` then `cmp
  [ebp+0x14],-1` at 0x3002694c..0x30026955, no other type test; 0x300265c0
  reads no type either).
- **The test** (0x300265c0, VERIFIED (the instructions)):
  - it returns once the flag is up or the chunk sits at the world origin;
  - reach is `size * 0.4` (`0x3007162c`), halved (`0x3007bce8`) for the
    victim's own flame, never under 14 (`0x3007c0a0`);
  - it needs the local check due, and skips a chunk within reach of the last
    chunk tested on the same tick (`0x300a8710`, `0x300d9760`);
  - the nearest point is the snapshot origin plus `clamp(chunk - origin,
    mins, maxs)` per axis, and the distance to it must be under the reach;
  - the victim's own chunk counts only past 0.4 of its life (`0x3007c098`,
    a double);
  - a point trace (`0x30035310`: trap 0x26, then the entity clip) runs from
    the origin's x and y at the chunk's height, clamped a unit inside the
    box's top and bottom (`0x3007bce0`), to the chunk, mask 0x2802031, and
    must end with fraction 1 or on the local client's entity;
  - on a pass it calls 0x300291c0 with the client in EAX and the owner in
    ECX and raises the flag.
- **`fdc`.** 0x300291c0 sends `fdc %i` with the owner through trap 0x18
  (the client command) when the client's last report (row 0x300ab7f8) is at
  least 2000 ms of `cg.time` old, and stamps it and the owner (row
  0x300ab7fc) (INFERRED (decompile)).
- **`wbuttons` 0x1.** Trap 0x58 stores its argument at `0x4963774`
  (CoDUOMP.exe `CL_CgameSystemCalls` 0x401f30). `CL_FinishMove`'s button
  pass (0x40c700) ORs 0x1 into the cmd's `wbuttons` (byte +5) while it is
  set (`or byte [eax+5],1` at 0x40c89b), beside trap 0x57's shellshock 0x4
  (VERIFIED (the instructions)). The server burns only while this bit rides the
  victim's last cmd (section 21).
- **The flood window.** UO's `SV_ClientCommand` (`coduo_lnxded` 0x808d629)
  exempts only `team `, `score ` and `mr ` (the third string, 0x80e4c88) and
  opens the 800 ms window for any other command, as 1.1 does
  (docs/protocol-1.1.md), so `fdc` both opens it and is dropped inside it
  (VERIFIED). The cgame does not space it (INFERRED, nothing in 0x300291c0
  reads the window).
- **Live, retail.** With `client-probes/probe_flame` on the 1.51b server and
  the recipe below, the victim probe raised the flag on each of the
  shooter's 150 ms pulses, sent `fdc 1` at 18394 ms and again 2086 ms later,
  and took 8 (`damage 2` times four) with `MOD_FLAME` on every server frame
  its cmds carried the bit: three frames a pulse, never while the bit was
  down, though the last `fdc` was inside 3 s. Thirteen burns killed it
  (VERIFIED, `PROBE damage` lines). A rerun with vcod's test entity clip and
  residues gave the same: `fdc 1` at 16943 and 19038 ms, 8 a frame while the
  bit rode, dead after thirteen (VERIFIED, `PROBE damage` lines).
- **Residue.** A stream chunk is born with `+0x14` 1 (0x30024c04).
  - The chunk move (0x30025da0), on a hit off no solid start whose `surfaceFlags`
    lack 0x10, clips the chunk's velocity (`+0x88` times `+0x94`) against the
    face through 0x30008390 with an overbounce of 1.1 (`0x3f8ccccd` pushed at
    0x300262e2), normalizes it into `+0x88`, sets `+0x94` to its length times
    0.25 (0x3007be58) and `+0xbc` to 0.5 (VERIFIED (the instructions) and bytes).
  - 0x30008390 subtracts `d * 1.1` of the normal for a velocity `d` into the
    face and `d / 1.1` otherwise (INFERRED (decompile)). That is Q3's
    `PM_ClipVelocity`, so a chunk slides along the face (INFERRED).
  - On the chunk's first such hit (`+0x124` 0), when the struck entity is
    not a client (`sv_maxclients` at 0x30447bdc, set at 0x300383fd) and the
    surface is not ice, snow or water (`surfaceFlags & 0x1f00000` 0xc00000,
    0x1300000, 0x1400000), a fire chunk with `+0x14` set leaves a residue.
    It does not when its owner's last (`centFlameInfo` row 0x300ab7f0, spot
    at 0x300ab7e4) is at most 200 ticks (100 ms) old (`cmp eax,edx` / `jge`
    at 0x300263ac..0x300263b2, VERIFIED (the instructions)), or under 6000
    ticks (3 s, 0x3007c0f8) old and within 32 units (0x3007bdd0). `+0x14`
    then drops to 0 and `+0x124` takes the clock (INFERRED (decompile)).
  - The residue is 0x30027ad0's copy of the chunk as type 3 at the contact:
    speed 0 (its third argument -0.2 is not above 0), size the chunk's held
    to 145 (0x3007c308). The bounce gives it a death of `(1 + (1 - |normal
    z|) / 2) * 2000 + rand * 2000` ticks on (0x3007bd28, 0x3007c300,
    0x3007bee4) and a trail of 150 shed flames over that life (0x3007c2f0),
    the first at a random point of the first step (VERIFIED (the instructions)). A
    type 3 chunk is never drawn (0x300268e0).
    - **The copy's fields** (0x30027ad0..0x30027cf8, VERIFIED (the
      instructions) and bytes): the copy is whole (`rep movs` of 0x54
      dwords at 0x30027b1d) but for the pool links `+0x0..+0x10`, put
      back from the fresh slot; `+0x2c` 3 and `+0x128` -1. Its direction
      takes `(2 * rand / 32768 - 1) * 0.05` on each axis (0x3007bec0,
      0x3007be6c) and is normalized, its size `+0xe4` is the second
      argument, its cap `+0x5c` twice that held to 290 (0x3007bebc), its
      `+0xa8` the third argument and its `+0xbc` 0.08 (`0x3da3d70a` at
      0x30027c1e). The move pass grows and moves it as any live chunk
      (0x30029091, 0x3002909b), and 0x30023b70's rate for a type above 1
      is `cap / life` per tick at `+0xb8` 1 (0x30023b98..0x30023ba4), so a residue
      grows to twice its size over the first half of its life and its
      later flames take larger caps (INFERRED, the arithmetic, with the
      stream chunk's `+0xb8` 1). At speed 0 its direction and friction go
      unused (INFERRED, 0x30025da9 tests the speed before the friction and
      0x30025b3e multiplies the direction by it).
  - Each trail step of 0x30027d10 copies it as type 2 with `+0x14` -1 and
    `+0x34` 0x3fe (owner `+0x38` kept), born at the step's time and dying
    2800 ticks later, both moved back by `rand * 600` ticks (0x3007c3b8,
    0x3007c3b0, 0x3007c3a8), its size cap `1.5 * size` held to 60..120
    (0x3007be70, 0x3007bff0, 0x3007c158) plus `rand * 25`, starting at half
    of it, drifting and rising ("Residue flames in motion" below). The next
    step comes `step / 2 + rand * step` on (0x3007bde8) (VERIFIED (the instructions)).
  - The report tests these type 2 flames besides the stream (above), so a
    residue burns for its own life plus 1.4 s (INFERRED).
  - **A spent flame.** Such a flame takes the first-hit branch above too: its
    first strike, with `+0x124` 0, on what is no client and not ice, snow or
    water sets `+0x14` to 0 (0x3002655e). The report then skips it, and it
    draws white (0x30026bbd). Any other first strike sets `+0x124` alone
    (0x30026565), and the flame burns on through every later one. The copy
    takes the residue's `+0x124`, 0 only until the residue itself strikes, so
    the flames shed after that are never spent (VERIFIED (the instructions)).
    VERIFIED (memory, three plays of a wall fire): of the residue flames in the
    pool 7.8 % were spent and 3.5 % had bounced with `+0x14` still -1; the
    report was handed type 2 chunks with -1 alone. vcod: `Kind::SpentFlame`,
    6.5 % and 4.6 % on the same demo.
  - A residue whose face is gone dies (VERIFIED (the instructions),
    0x300281af..0x300282b2). In each trail step, after the type 2 flame,
    the check runs when the residue's speed `+0x94` is under 1.0
    (0x3007bce0; `test ah,0x5` / `jp` at 0x300281bd skips at 1.0 or
    above), its `+0x40` is 0, and more than 1300 ticks (650 ms,
    0x3007c3d0) are left before its death `+0x50`. It traces a -2..2 box
    (0x300851c4, 0x300851d0) through 0x30025cd0, mask 0x2810011, passing
    `+0x34`. The start is the residue's position at `+0x130 + 1300`
    (0x3007c3c8, through 0x30025990); the end is that less 4 (0x3007be40)
    times the normal `+0x118`. A trace with no solid start (`+0x2f`,
    0x30028291) that meets nothing (fraction exactly 1.0) sets the death to the clock. The flames already
    shed live out their time. The start is 0x30025990's place, so it
    rises with the residue's climb (19.3.4, "The residue's own") 650 ms
    ahead of the step (INFERRED, the place's arithmetic). vcod
    (`RESIDUE_FACE_MS`) traces from that place. A residue can rest on a
    vehicle, mover or script model, and this is what ends it when that
    moves off.
  - No type 5 smoke comes off a residue or its flames (VERIFIED (the
    instructions)). 0x30028bed..0x30028c2c skips a type 2 parent. It also
    skips a parent outside 0.02..0.8 of its life (0x3007c2b8, 0x3007c358).
    Past that, the smoke's chance scales with `(speed / 900)^2`
    (0x3007c0d8), which is 0 for a residue. The smoke itself is set up at
    0x30028cca..0x30028d36. vcod runs no trail step for a residue's flames
    (19.3.3).
  - 0x30027d10 also makes a type 3 off a chunk whose `+0x140` lies between 0
    and the clock (`0x30027ad0(chunk, 3, 40)` at 0x30027e9d, VERIFIED (the instructions)), but nothing sets a time there ("`+0x140`" below).
- **vcod.** `fx::flame::FlameSystem::report` runs the check and the test
  each frame after the chunk step, on the chunks the chain draw drew
  (19.3.5), with `cg.snap` as the older of the drawn pair. `PlayInput::in_flame` carries the flag into `wbuttons`
  (`msg::WBUTTON_IN_FLAME_V22`), and the client sends the `fdc`. The test's
  trace (`fx::flame::ShotTrace`) is the world and the snapshot's solid
  entities, so a body between the chunk and the victim blocks. The chunks'
  own move clips as 0x30025cd0 does (`fx::flame::ChunkWorld`, "Chunks
  against bodies" below). Residues are `fx::flame`'s `Kind::Residue`
  chunks, left by `FlameSystem::leave_residue` with the fields above,
  grown, climbing and tracing ahead in the move pass (19.3.4, "The
  residue's own"), shedding flames that drift, rise and grow as below and
  burn as the stream's. Two differences from retail:
  - vcod's stream chunks leave out what section 19.3.2 lists;
  - vcod holds an `fdc` back while the flood window is open
    (`NetClient::flood_window_open`), so the report retries at a later check
    instead of being dropped.

  A following spectator's cgame tests the followed player's box and reports
  for itself (INFERRED, the check reads `cg.snap`'s `clientNum` and nothing
  else); vcod does the same.
- **Chunks against bodies.** The chunk move (0x30025da0) traces each step
  through 0x30025cd0 with the box -2..2 on each axis (0x300851c4,
  0x300851d0, VERIFIED bytes), mask 0x2810011 and the chunk's owner `+0x34`
  as the pass entity (the call at 0x300260fa) (VERIFIED (the instructions)).
  - 0x30025cd0 runs `CG_Trace` (0x30035310: trap 0x26 on the world, then
    0x300350d0 over the solid list, skipping the pass entity's number)
    (VERIFIED (the instructions)).
  - Unless the owner is `cg.snap->ps.clientNum` (+0xe0), it builds a temp
    model with trap 0x2a off `cg.snap+0x568` and `+0x574`, contents
    0x2000000, and runs trap 0x29 from the same start to the same end with
    the same box and mask against it, placed at `cg.snap+0x20` with the
    angles at 0x30071f58 (VERIFIED (the instructions)). `cg.snap+0x20`, `+0x568`
    and `+0x574` are the playerstate's `origin`, `mins` and `maxs`.
  - 0x300350d0 picks trap 0x2a for an entity whose `eFlags` hold 0x10 and
    trap 0x23 otherwise (0x300351cd); every player entity carries 0x10
    (cod11-player-clip.md 5). So trap 0x2a is the temp capsule model and
    trap 0x29, which 0x300350d0 takes in place of 0x27 on its capsule
    argument, the capsule trace (INFERRED).
  - `CG_Trace` passes 0 for that argument (0x30035367), so a chunk meets a
    snapshot's player through 0x27: at the faces of his box, not at his
    capsule (cod11-player-clip.md 2.6) (VERIFIED (the instructions)). Its bounce
    is square to the world's axes: a stream along x that meets him off his
    middle comes straight back and climbs in front of him, where a capsule's
    slanted normal sends it round his side (INFERRED, the arithmetic).
  - The local player's trace replaces `CG_Trace`'s when its byte +0x2e
    (allsolid) is set or its fraction is the smaller, with the entity number
    at +0x28 set to the client (0x30025d50..0x30025d8a, VERIFIED (the
    instructions)). So a chunk bounces off every solid
    body but its owner's as a box, and off the local player (no snapshot
    entity) as its capsule; the local player's own chunks pass it (INFERRED).
  - The pass entity is the trace's last argument, `+0x34`, and the capsule
    test compares that argument with `clientNum` (`[esp+0x60]` at
    0x30025cff..0x30025d0e) (VERIFIED (the instructions)). A residue's
    flame takes `+0x34` 0x3fe after its step move (0x300281a1, 19.3.6 "A
    trail step's moves"), so it passes no entity and strikes its owner's
    body, and the local player's capsule even when that is its owner
    (INFERRED, the operands). vcod: `Chunk::pass`
    (`a_residue_flame_strikes_its_owners_body`).
  - A result with byte +0x2f set zeroes the chunk's velocity (+0x88..+0x94)
    (0x30026225..0x3002624a, VERIFIED (the instructions)). That byte is
    startsolid, as on 1.1 (`cod11-mantle.md`): a trace that starts in a wall
    and leaves it comes back with it set and +0x2e clear (VERIFIED, 1187 of
    the traces of 19.3.4, "Its result"). An earlier reading took it for
    allsolid.
  - Only a struck entity at or past `sv_maxclients` can take a residue, so a
    chunk that first strikes a body leaves none and has spent its chance
    (INFERRED).
  - vcod: `fx::flame::ChunkWorld`, with `play::predict::solid_bodies` for
    the list, `MoveWorld::cg_trace` for their boxes and
    `movetrace::body_trace` for the local player's capsule.
- **Residue flames in motion.** In 0x30027d10's trail step for a type 3
  parent:
  - a wall's residue (|normal z| under 0.2, 0x3007c3c0) redraws its `+0xa8`
    each step as `-0.3 - 2 * rand` (0x3007bfc4); it starts at -0.2,
    0x30027ad0's third argument (INFERRED (decompile)). The redraw runs
    after the face test, for a residue under speed 1.0 whose `+0xd0` is
    not 0 (0x300282b5..0x3002831b), so the step's copy moves on the old
    `+0xa8` and the flame takes the new (VERIFIED (the instructions));
  - the flame's `+0xa8` is the parent's less 20 (0x3007be04), less `(1 -
    normal z) * 5` (0x3007bde0) (INFERRED (decompile));
  - its direction (`+0x88`) is `right` off the normal's angles (0x3004a000
    vectoangles, then 0x3004a200 AngleVectors with the normal as forward)
    times `2 * rand - 1` drawn on each axis apart, plus `(1 - |normal z|) *
    (rand * 0.45 + 0.25)` of the normal drawn on each axis apart
    (0x3007c174, 0x3007be58), normalized (VERIFIED (the instructions) and
    disassembly). A floor's angles have yaw 0, so its `right` is -y and its
    flames drift along y only (INFERRED, Q3's `vectoangles`);
  - its speed (`+0x94`) is `(1 - frac) * rand * |parent's +0xa8| + 2`
    (0x3007bce4) in units per 1000 ticks, `frac` the parent's life spent,
    and its friction `+0xbc` is 0 (INFERRED (decompile));
  - 0x30025990 places a chunk at `base + dir * speed * dt - z * a8 * dt *
    age * +0xb8`, `dt` and `age` the 1000-tick units since the base
    (`+0x80`) and the birth (`+0x48`), and the move (0x30025da0) rebases it
    every step past 20 ticks (0x3007c128) until it strikes (VERIFIED (the instructions)). So a flame climbs
    at `-a8 * age`: a floor residue's flames rise about 40 units in their
    first second (INFERRED, the step rate);
  - growth is 0x30025c60: while under the cap, `size += dt_ticks * +0xb8 *
    rate`, `rate` 0x30023b70's, for a type 2 `cap / life + (1 - min(+0xb8,
    1))^2 * cap / life` per tick (0x3007bde8, 2.0) (VERIFIED (the instructions) and
    bytes). `+0xb8` is `CG_FireFlameChunks`' third argument, 1.8 at both
    callers (0x300346a0, 0x30046387), held at 1 while a chain continues
    (INFERRED (decompile)). A
    steady stream's residue flames grow from half the cap to the whole over
    half their life (INFERRED, the stream's chain state);
  - vcod: `fx::flame` moves them one frame at a time by that rule with
    `+0xb8` 1.
- **Friction after a bounce.** The chunk move opens with a friction step
  when `+0x94` is above 1.0 (0x3007bce0) and `+0xbc` is not 0: `+0xbc` times
  1800 (0x3007c330, float), times 0.35 (0x3007c310, read as a double by
  the `fmul QWORD` at 0x30025f98) for a type 0 chunk outside its owner's
  chain or a share for one inside it (section 19.3.2), times the ticks
  since `+0xf8` times 0.001 (0x3007c338), goes into 0x30023c30 as a
  negative add to `+0x94` (INFERRED (decompile)). The constants are VERIFIED bytes. 0x30023c30 sets a sum that is not 0 and under 30
  (0x3007becc) to 30 (`0x41f00000`) (VERIFIED (the instructions) and bytes). A
  residue flame is born with `+0xbc` 0 and moves at under 5 a 1000 ticks, so
  it brakes only after a bounce, and only when the clipped speed's quarter
  is still above 1: past that step its speed is 30 a 1000 ticks and stays
  there (INFERRED, the arithmetic). vcod: the stream and the residue flames
  clip as 0x30008390 does (`fx::flame::clip_velocity`), and every chunk
  brakes by that rule in vcod's units, its speed doubled
  (`fx::flame::brake`).
- **`+0x140`.** Every store to a chunk's `+0x140` writes the double at
  0x3007bcf0 (0x30027c50, 0x30027ea8, 0x300288d5, 0x30028d0c) or copies
  another chunk's (0x30025966, and the whole-chunk copies), and the pool
  starts zeroed (0x30025570) (VERIFIED, every `+0x140` operand). That double
  is 0.0 (VERIFIED bytes). The type 3 spawn off `+0x140` is never taken, and
  vcod has none (INFERRED, the test `0 < +0x140`).

Recipe (the victim's cmds face world yaw 0, as both probes send world
angles, so the gsc lays the pair out along +x):

    COD_VERSION=uo PORT=31051 PROBE_SECS=110 tools/run_probe.sh client-probes/probe_flame mp_cassino
    vcod --game-dir <UO install> --mod-dir uo --net-probe 127.0.0.1:31051 \
        --probe-team axis --probe-weapsel --capture-tag flameshooter --probe-secs 60
    vcod --game-dir <UO install> --mod-dir uo --net-probe 127.0.0.1:31051 \
        --probe-team allies --probe-flame --probe-secs 55   # 3 s after the shooter

Start the probes once the server answers (its boot takes some 15 s); discard
the shooter's `--probe-weapsel` fixture. The victim poses each firing body's
`tag_flash` through the client's scene build on a windowless renderer, which
needs a Vulkan adapter with BC textures; without one its `FLAME:` line says
so and `tag_flash` sits 16 units ahead of the eye. The same pair on vcod-server
(`--gametype-script` the probe) burns the victim the same way, 8 with
`MOD_FLAME` a frame while the bit rides, and no bullet hit (section 21).

The posed path on a card (2026-12-05, master 84633bc2d in release, an
AMD Radeon Graphics iGPU, RADV RENOIR, Mesa 26.3.1, which has BC
textures): the pair above on vcod-server (`--gametype-script` the probe,
mp_cassino, the stock UO paks, bound to 127.0.0.1). The victim's
windowless renderer took the card (`adapter: AMD Radeon Graphics (RADV
RENOIR) Vulkan`) and its `FLAME:` line read `nozzles at the posed
tag_flash`, so every nozzle came from `build_instances`' muzzles and none
from the eye. The flag rose at server time 25900 and `fdc 0` went with it,
at the probe's 15414 ms, then 2131 ms later (the shooter is client 0
here, client 1 on retail), and the server logged 13 `PROBE damage` lines, each 8 with `MOD_FLAME` and
attacker ent0, the last a `PROBE killed` at 27300, with no other damage.
VERIFIED (the victim's `FLAME` lines and the server's `PROBE` lines,
ours). A nozzle the posed path left out would put no chunk in flight
for that body, and nothing would burn. INFERRED (`fx::flame::nozzles`
takes only bodies in the muzzle map). The retail 1.51b pair was not
rerun: the box this ran on has no 32-bit `libstdc++.so.5` for
`coduo_lnxded`.

#### 19.3.1 The fdc cadence of a retail client

Capture `retail-client-2026-11-24`, step `5-fdc` (`client.log`, slot 0): a
retail `CoDUOMP.exe` 1.51 under Wine stood in vcod's stand-in shooter's
pulses on `mp_cassino` (`probe_rc_flame`, docs/dev/retail.md).

- **What it sent.** 23 `fdc 1`, none inside the flood window, arriving
  2016 ms apart but for one gap of 2015, one of 2017, three of 2071 to
  2073 and one of 2129 (VERIFIED (a live capture), `analyze.py fdc`).
- **The clock.** A cmd's `serverTime` is the `cg.time` of the draw before
  it, and the draw's flag and `fdc` ride the next packet (INFERRED, Q3's
  `CL_Frame` order). Measured on that clock, from the `cmd` whose packet
  followed each `fdc`, the gaps are 2014 to 2018, 2072 to 2075 and 2127
  ms. They match the arrival gaps to 3 ms (VERIFIED (a live capture)).
- **The check grid.** From the first rise of the flag to the last `fdc`
  the client's 5580 cmds stepped 8 ms, with a 9 or a 6 every few frames
  (4686, 594 and 299 steps). Its flag changed 325 times, only on frames 54
  to 58 ms apart or a multiple of that: the first frame past the 50 ms mark
  (VERIFIED (a live capture)). The compare is the
  `jge` at 0x3002918b: a check time at or past the clock skips; one behind
  it moves to the clock plus 100 ticks (VERIFIED (the instructions)).
  `fdc` goes when the last is at most `cg.time - 2000` (`lea esi,[edx-0x7d0]`
  at 0x300291d4, the `jg` skip at 0x300291de) (VERIFIED (the
  instructions)).
- **2016, 2072, 2129.** At 8 ms frames a check comes every 56 ms, and 36
  checks are 2016 ms. A check where no tested chunk reached the box (one
  in five is tested, "Which chunks" above) moves the `fdc` to the next
  check: 37 are 2072, 38 are 2128 (INFERRED, the arithmetic and the flag
  record). So the cadence depends on the frame rate: at 16 ms frames a
  check comes every 64 ms and 32 checks are 2048 ms (INFERRED).
- **vcod.** Fed the retail frame clock, with fire in reach on the frames
  whose cmd carried the flag, `FlameSystem::report` changes the flag on
  the same 325 frames and sends `fdc` on the same 23. A `<=` in place of
  the `<` at the check fails it
  (`the_report_replays_a_retail_clients_flag_and_fdc_frames`, fixture
  `crates/client/tests/fixtures/uo_fdc_retail.txt`, cut by
  `tools/capture/retail-client/analyze.py fdc-fixture`). vcod runs the
  report on its wall clock where retail runs `cg.time`. Over a 2 s gap the
  two differ by the 3 ms above, so the clock stays.

#### 19.3.2 The stream chunk

Addresses are `uo_cgame_mp_x86.dll`. `+0x94` speeds are units per 1000
ticks (500 ms), so vcod's units a second are twice them.

- **The stream's head.** A call of `CG_FireFlameChunks` (0x30024050) that
  starts a stream lays one type 1 chunk (`+0x2c` 1 at 0x3002529e) with
  the call's `+0xb8` of 1.8 and a new stream number in `+0x128`
  (0x300252ae). The sprite add returns for type 1 (0x30026942), so it is
  never drawn (VERIFIED (the instructions)). Each later call while the
  stream holds sets its `+0xb8` to 1 (0x3002458c..0x300245b6, a wave times
  0 plus 1.0) and lays type 0 chunks (0x30024976) (VERIFIED (the
  instructions)). So every drawn stream chunk carries `+0xb8` 1, own view
  or not (INFERRED, the two branches).
  - **Head or chunks.** The type 0 loop runs only while the stream holds
    (`edi`, set at 0x3002432e off 0x30024317..0x3002432c), the owner's
    latest chunk (0x300ab790) is set and row `+0x5c` (0x300ab7ac) equals
    the call's fourth argument, 1 at both callers; else the call jumps to
    0x3002521b and lays the head alone (0x30024538..0x30024555) (VERIFIED
    (the instructions)). So a stream's first frame lays no type 0 chunk
    (INFERRED, the branch).
  - **Its link.** ESI is 0 at the head's pool call (`xor esi,esi` at
    0x30025269, the call at 0x30025277), so its `+0x8` is 0; each type 0
    chunk is allocated with ESI the latest chunk (`mov edi,[ebp+0x40]` at
    0x30024605, `mov esi,edi` at 0x3002481b), and the pool call stores ESI
    in the new chunk's `+0x8` (0x300256c8). The head becomes the latest
    at 0x300254da (VERIFIED (the instructions)). A chain therefore runs
    from its newest chunk to the head (INFERRED, the links).
  - **Its fields** (0x30025288..0x300254d4, VERIFIED (the instructions)):
    speed `(1.8 * 0.7 + 0.3) * 900`, 1404 (0x3007bf24, 0x3007bea0,
    0x3007c0d8), 0 behind a blocked nozzle; the current aim's forward,
    unlerped; `+0xbc` 1, `+0xa0` 0 and `+0x130` -1.0 (0x3007c0a8). Its
    `+0x14`, `+0xa8` and `+0x138` are never written, so the zeroed slot
    leaves them 0 (INFERRED, 0x300256e0 clears a freed slot).
  - **What it does.** With `+0x138` 0 it takes no trail step (19.3.3), so
    it sheds no flame or smoke; the bounce's residue test needs type 0
    (0x3002637b..0x3002638b); the merge needs type 0 (19.3.5); the sprite
    add returns before the report's test (VERIFIED (the instructions)).
    The next frame's first type 0 chunk is born at its birth plus the
    spacing, and lerps from it (0x30024785..0x300247b8) (VERIFIED (the
    instructions)). So all a head changes on screen and for the report is
    the start frame's chunks, which it replaces (INFERRED, the uses
    above).
  - **Its flight.** The move (0x30025da0) skips the trace only for type 5
    (`cmp [ebp+0x2c],0x5` at 0x3002603b), so the head traces ahead like a
    stream chunk and leaves its end and fraction in the shared result
    0x300a85b8 (VERIFIED (the instructions)). That result reaches another
    chunk only through 19.3.4's skip, which needs that chunk's look-ahead
    end within 2 units of the head's and the head's trace a miss. The
    head is the oldest of its chain and flies at 1404, the chunks after
    it at 900 (INFERRED, the arithmetic). So the head's flight changes
    nothing vcod would draw or test, and vcod leaves it out (INFERRED).
    - **With residues tracing.** The pass visits the head after every
      chunk laid since its stream began and before every older one, a
      residue or a residue's flame among them (19.3.6, "The order";
      19.3.4, "The residue's own"). Its result reaches the next one, and
      hides from it the result of the one before, only where two
      look-ahead ends lie within 2 units in one frame and the head's
      trace missed: a miss some 490 units out of the nozzle on its first
      frame (2808 units a second for 175 ms), where no residue sits, as
      a residue's lies on a face (INFERRED, the arithmetic). vcod still
      leaves it out (INFERRED).
  - vcod lays nothing on a stream's first frame and spaces the next
    frame's chunks from that frame's time (`FlameSystem::step`).
- **The life.** A call's chunk life is `ftol((+0xb8 + 1) * 0.5 * 1666)`
  ticks (0x3002445b..0x3002447d; 1666.0 at 0x3007c120; `_ftol`
  truncates), read before the stream's `+0xb8` drops to 1 (0x3002455b..
  0x300245bc), so with the callers' 1.8 (`push 0x3fe66666` before
  0x300346a0 and 0x30046387) it is 2332 ticks, 1166 ms, for the head and
  every type 0 chunk. The type 0 death is that past the birth (`fild
  [esp+0x1c]` at 0x30024c89..0x30024c91), and a blocked nozzle halves it
  (0x300244f0..0x30024518) (VERIFIED (the instructions)). vcod's
  `LIFE_MS` is 1166.
- **A blocked nozzle.** Every call traces from the owner's place to the
  nozzle (0x30024481..0x300244c9): from the x and y of his centity's drawn
  origin (`+0x208`, `+0x20c`) at the height of the viewer's own eye
  (0x30487a98, `refdef.vieworg[2]`), through `CG_Trace` (0x30035310) with
  the box -2..2 and mask 0x2810011, his number as the pass entity. A fraction
  under 1 or a solid start (`+0x2f`) blocks it (0x300244ce..0x300244ee): the
  life halves and the nozzle of the chunks becomes the trace's end
  (0x300244f0..0x30024531), and each is born at speed 0 (VERIFIED (the
  instructions)).
  - The owner's row keeps the nozzle before the trace (0x300254f6..
    0x30025516), and so does a chunk's `+0x10c`, this frame's and not lerped
    (0x3002518d..0x300251af) (VERIFIED (the instructions)). So a frame's
    chunks lie between the last nozzle, inside the wall, and the face
    (INFERRED, the lerp below).
  - At arm's length from a wall the drawn gun reaches into it. The fire then
    is a ball in front of the wall, leaves no residue and is gone 583 ms
    after the release (VERIFIED, six plays of a demo with six seeds of
    `rand`, `docs/dev/retail.md`).
  - Nothing sets the point of the water test before it (0x30035420, contents
    0x20, called at 0x300240c5): it reads the stack at `[esp+0x38]`, which
    the nozzle takes later (VERIFIED (the instructions)). vcod has no such
    test.
  - vcod: `ChunkWorld::blocked`. For another body it starts at that body's
    own eye. At the viewer's height the stream of a man on another floor
    would strike the floor between and burn there (INFERRED, the operands).
- **A stream chunk.** Its speed is `(+0xb8 * 0.9 + 0.1) * 900`
  (0x30024cbc, 0x3007bf6c, 0x3007c0d8), 900 with `+0xb8` 1. Its direction
  `+0x88` is the aim's times that speed plus the owner's velocity share,
  normalized (0x30024d13..0x30024d5d); both `VectorNormalize` lengths
  (0x30049700) are popped, so `+0x94` keeps the speed (VERIFIED (the
  instructions)). Its `+0xa8` is
  60 (0x30024bea), `+0xbc` 1 (0x30024da8), `+0x14` 1 (0x30024c04)
  (VERIFIED (the instructions)).
- **Its size.** The draw `+0x60` is `(0.75 * +0xb8 + 0.35) * (0.125 * (b
  + 1) + 0.25 * (a / 2 + 1) + rand / 2) * 140`, held to 110
  (0x30024b01..0x30024bb0, 0x3007c0e8, 0x3007c0e4, 0x3007bec8,
  0x3007c0e0). `a` and `b` are 0x3004d200, `sin(p * t) * cos(q * t)` with
  `t` the chunk's birth tick over 1000 turns of 2π (0x3007bd00), `p, q`
  4.7239, 6.5224 for `a` and 10.4538, 11.4765 for `b` (0x30024b3b,
  0x30024b5e) (VERIFIED (the instructions)). The cap `+0x5c` is `(140 -
  +0x60) * (0.75 * +0xb8 + 0.25)` (0x30024bb7..0x30024bd2) and the start
  `+0xe4` is `(1 - k * +0x60 / 140) * 16`, `k` 0.9 for the view's own
  stream (0x3007c038) and 0.6 for another body's (0x3007be0c)
  (0x30024bd5..0x30024c1d) (VERIFIED (the instructions)).
- **Its friction.** The friction step (19.3, "Friction after a bounce")
  gives a type 0 chunk whose owner's latest chunk (`centFlameInfo`
  0x300ab790) is set, whose `+0x128` is the owner's stream (0x300ab7e0)
  and whose owner fired this frame or the last (0x300ab750 against
  0x30459140 less 1) a share of `1 - f` (0x30025e1e..0x30025f8f). `m` is
  the larger of the length of the turn between the latest chunk's angles
  `+0x100` and this one's, each axis wrapped by 0x3004be60, and 0.05
  (0x3007be6c) of the distance between their nozzles `+0x10c`; `f` is 0
  for `m` at or past 30.5 (0x3007c328) and `1 - (m + 6.8) * 0.0268097`
  under it (0x3007c320, 0x3007c318) (VERIFIED (the instructions)). So a
  steady aim brakes at 0.18 of 1800, a turn of 30.5 degrees at the whole,
  and a chunk whose stream has ended at 0.35 (INFERRED, the arithmetic).
  Each step 0x30023c30 sets the cap of a type 0 or 1 chunk to `(1 - +0x94
  / 900) + (0.75 * +0xb8 + 0.25) * (140 - +0x60)` (0x30023c9b..0x30023cec)
  (VERIFIED (the instructions)).
- **Its fall and climb.** 0x30025990 lowers a type 0 or 1 chunk by `dt *
  age * +0xa8 * (1 - 1.5 * (1 - p)) * +0xb8`, `p` the clamped `0.35 * (1
  - size / 290) + 0.65 * (+0x94 / 900)^2` (0x30025b80..0x30025c4f;
  0x3007c298, 0x3007c0e4, 0x3007c1fc, 0x3007c29c -1.5), and any other
  type by `dt * age * +0xa8 * +0xb8` (VERIFIED (the instructions)). A
  fresh stream chunk sags at nearly 60 per 1000 ticks squared (240 units
  a second squared); one slowed and grown past `p` 1/3 climbs (INFERRED,
  the arithmetic).
- **Its growth.** 0x30023b70's rate for type 0 or 1 is `cap / life / (2
  (+0x94 / 900)^3 + 0.8)` plus `(1 - min(+0xb8, 1))^2 * cap / life`
  (0x30023ba6..0x30023c1c) (VERIFIED (the instructions)). 0x30025c60 adds
  it only while the size is under the cap, so a cap that falls does not
  shrink the chunk (VERIFIED (the instructions), 0x30025c63..0x30025c9e).
- **The owner's velocity share** (0x300242c7..0x30024468; VERIFIED (the
  instructions) and bytes):
  - for the view's own body (`cg.snap`'s `clientNum`) whose `ps.velocity`
    (`cg.snap+0x2c`) is longer than 1 (0x3007bce0), that velocity times
    0.75 (0x3007be38);
  - else, while the stream fires on (fired this frame or the last, or for
    another body within 150 ticks, 0x300ab750, 0x300ab7a4), the nozzle's
    move since its last firing frame (0x300ab760) times `1000 / ticks`
    (0x3007be88), `ticks` since that frame held to 20 (0x3007c128);
  - else 0; then halved (0x3007bce8). Against the nozzle's 900 a 1000
    ticks, a body running at 190 units a second turns its own stream by
    about 4.5 degrees (INFERRED, the arithmetic).
- **The frame's lerp.** The chunks a call lays (the loop around the pool
  call at 0x3002494e) take their nozzle, aim and velocity share lerped from the owner's last
  (0x300ab760, 0x300ab784, 0x300ab778) to this frame's by
  `f = (now - t) / (now - last)`, `t` the chunk's birth and `last` the
  owner's latest chunk's (`+0x48` of 0x300ab790) (VERIFIED (the
  instructions), 0x30024810..0x300248dd and the decompile's loop).
  - **The spacing.** The first chunk is born at `last + spacing` ticks and
    each next one `spacing` later, a double that is never rounded. More
    than 180 chunks due (0x3007bd48) spread 180 over the gap, the spacing
    `(now - last) / 180` (0x3007c0f0) (0x30024785..0x300247cf; the step at
    0x3002517d..0x300251f4) (VERIFIED (the instructions)).
  - **No whole ticks.** The birth `+0x48` takes that double
    (0x30024c79..0x30024c86), and so does the size's wave as a float
    (0x30024af9..0x30024b3a). The whole tick, `floor` (0x3005bcd0) and
    `_ftol` of it in EBX (0x300247c7..0x300247da, 0x300251be..0x300251d9),
    goes only into the owner's row `+0x8c` and `+0x4c` and, for the view's
    own stream at most once every 200 ticks, into the chunk's `+0x18` as
    `tick + life / 10 + rand % (life - life / 4 - life / 10)`
    (0x30024c20..0x30024c76) (VERIFIED (the instructions)). No operand
    names row `+0x8c` (0x300ab7dc) by address. In the flame code
    (0x30023b70..0x300291ff) only the merge reads a chunk's `+0x18`, to
    copy it (0x300258ef..0x300258fd) (VERIFIED, an operand search). So
    no chunk is born on a whole tick, and that tick changes nothing drawn
    or tested (INFERRED, the uses). vcod spaces the chunks so and keeps
    the births in fractions of a ms.
  - **The angles.** The aim's lerp is `now * (1 - f) + last * f` on each
    axis, with no call to 0x3004be60 or `LerpAngle` (0x3004bd00) in the
    loop, and goes only into the chunk's `+0x100..+0x108` (0x300248e4..
    0x30024947, 0x3002512f..0x30025168) (VERIFIED (the instructions)).
  - **The direction.** It is the forward of the current aim (0x3002422d)
    and of the last (0x300245f7, row 0x300ab754) lerped by `f` and
    normalized (0x30024969..0x300249e0), into `+0x88` and `+0xac`
    (0x30024cd4..0x30024d07) before the speed and the velocity share go in
    (VERIFIED (the instructions)).
  - **The range.** `CG_Player` passes `cent+0x214`, the `LerpAngle` of the
    two snapshots' `apos` (0x30021c67..0x30021c98, 0x30021cd6..0x30021cf4);
    the view weapon passes `cg.refdefViewAngles` (0x304832ac) for the own
    body and `cent+0x214` for another (0x30046329..0x30046387) (VERIFIED
    (the instructions)). Those angles are a 16-bit angle's degrees, so
    -180 up to 180, the pitch held short of 90 (INFERRED, the wire's
    angles). So only a yaw crossing 180 between two frames sweeps a
    frame's `+0x100` the long way round, through 0; the chunks so swept
    brake at the whole friction against the latest's angles, their
    direction untouched (INFERRED, the friction's wrap at 0x3004be60 and
    the arithmetic). vcod lerps the forwards for the direction and the
    angles plainly for the friction (`FlameSystem::step`;
    `an_aim_across_yaw_180_sweeps_the_chain_angles_the_long_way`).
- **Its place.** A chunk leaves 4 units (0x3007be40, VERIFIED bytes) along
  the aim's forward and 4 along its up from `tag_flash` (0x30024239..
  0x300242f4), the axes `AngleVectors` (0x3004a200) makes of the angles in
  "The range" above (0x3002421b..0x3002422d) (VERIFIED (the instructions)).
  The gun's own axis is not read: `CG_Player` and the view weapon pass the
  tag's origin alone (0x3003468e, 0x30046372) (INFERRED, the operands). So a
  stream starts beside the barrel and runs where its owner looks, though the
  gun points lower (INFERRED).
- **vcod.** `fx::flame` moves each chunk by these rules (`move_chunk`,
  `place`, `brake`, `chain_brake`, `lift`, `FlameSystem::size_rand`), its
  stream the owner's from its first firing frame to its release, its aim and
  place `fx::flame::nozzles`'. The velocity share is `owner_velocity`, the own
  body's off the snapshot's `ps.velocity`, and each chunk lerps nozzle,
  forward, chain angles and share as above (`FlameSystem::step`). The move's
  look-ahead is 19.3.4 and the draw 19.3.5. Left out: the head's own flight
  ("Its flight"). The births on whole ticks an earlier reading listed here do
  not exist ("No whole ticks").

#### 19.3.3 The trail and its smoke

0x30027d10 runs a chunk's trail steps before its own move each frame
(0x30027f22..0x3002905e). Addresses are `uo_cgame_mp_x86.dll`; times are
ticks (half ms).

- **When.** A type 0 chunk's first step `+0x130` is its birth plus `rand *
  life * +0x138` (stored at 0x30024f12 and 0x3002507c, the two branches),
  plus a share of the owner's speed held to 0.07 of the life for a client
  (0x300250a7..0x300250df). `+0x138` is
  `0.35 / d` held to 0.06 for the view's own stream (0x3007c0d0) or 0.04
  (0x3007c0b8) and to 100 (0x3007c0c8). `d` is the larger of `0.75 + 0.25
  * (1 - n / 1000)`, `n` the stream's run in ms held to 1000 (0x300ab7a8),
  and the aim's faster turn rate in degrees a second (held to 200,
  0x3007bf44) times 0.25 held to 400 (own, 0x3007be30, 0x3007bf58) or
  0.125 held to 100 (0x3007c0c0, 0x300715ec), at most 20 (0x3007c128)
  (VERIFIED (the instructions), 0x30024db8..0x30025045). The share of the
  owner's speed is 0.0005 (0x3007c058) of the length of this frame's velocity
  share (19.3.2) (0x30025089..0x300250df, VERIFIED (the instructions)). A walk
  at 190 units a second so puts each first step 42 ms later and some 70 units
  further out; without it the walker runs into the slow flames of the first
  steps (INFERRED, the arithmetic). A step runs while
  `+0x138` is not 0 and the step is before the clock (0x30027f40..
  0x30027f72). After it `+0x138` grows by `2 * frac + 1` for type 0 and 1
  (0x30028f32), the step is the life times that, scaled by `4 * size /
  dist` for another body's type 0 chunk nearer the eye than four of its
  sizes (0x30028fec..0x30029017, `dist` held to 2), and the next comes
  `step / 2 + rand * step` on (0x3002901b..0x3002904c) (VERIFIED (the
  instructions)). So a held stream's chunk takes its first step in its
  first third and one or two more before it dies (INFERRED, the
  arithmetic).
- **The trail flame.** Each step copies the chunk as type 2 (0x30027fcb),
  grows and moves the copy to the step (0x30027ff7, 0x3002800c), then for
  a type 0 parent (VERIFIED (the instructions)):
  - lags it by `(death - step) * L`, `L` the clamp to 0..0.8 of `((2 rand
    - 1) * 0.15 + 1.5 (1 - frac)^3) * 0.3` (0x3007c018, 0x3007c278,
    0x3007c3d8, 0x3007c3e0), the macro drawing a new `rand` for each of
    its three reads (0x30028026..0x30028173). The view's own stream moves
    the flame's birth and death back by `(frac^0.5 + 1) * lag`
    (0x30028869..0x300288a8); another body's moves the birth back by the
    lag and the death by twice it (0x30028857..0x30028865);
  - sets its `+0x130` -1 and `+0x128` -1 (0x300288bf, 0x300288ec), so it
    trails nothing and brakes as no stream's chunk;
  - sets `+0xa8` to `-2.25 * (+0xa8 / 60) * (3 rand + 16 (size / 290)^2 +
    10 frac)` (0x3002898f..0x30028a45; a fourth term is multiplied by 0
    at 0x300289ba), so it climbs;
  - sets `+0x60` to `(0.25 * +0x60 + 105) * 0.75 * (0.5 (1 - frac)^5 +
    0.2)` (0x30028a4b..0x30028ab0; a `rand` times 0 opens it), adds `(1 -
    (1 - frac)^4) * 20` to its size while the owner fired this frame or
    the last (0x30028ab3..0x30028afe), and sets its cap to 140 less the
    `+0x60` held to 0..290 (0x30028b0d..0x30028b54);
  - sets `+0xbc` 0.15 (0x30028b4a), adds `rand % 15` to its roll
    (0x30028b57) and an alpha `+0x148` of `(1 - frac)^2 * 0.65 + 0.35`
    (0x30028b80..0x30028bab);
  - scales its speed by `frac * 0.2 + 0.1` for the view's own stream and
    0.25 for another's (0x30028bb1..0x30028be7).

  The flame is then moved on to the clock (0x30028f18, 0x30028f22). It is
  drawn and never tested (19.3, "Which chunks"), and a type 2 leaves no
  residue (0x30025da0 tests type 0) (VERIFIED (the instructions)).
- **The smoke.** After the flame, for a parent whose `+0x40` is 0, not of
  type 2, and between 0.02 and 0.8 of its life (exclusive, 0x3007c2b8,
  0x3007c358), smoke comes when `(speed / 900)^2 * own * kind` beats a
  `rand`, `speed` the parent's, `own` 1 for the view's own stream and 0.5
  otherwise, `kind` 1 for a residue and 0.5 otherwise (0x30028bed..
  0x30028cb1) (VERIFIED (the instructions)). The puff (0x30028cb7..
  0x30028eeb, VERIFIED (the instructions)):
  - draws its shader `rand % 6` of `flameSmoke1..6` (0x300a86f8) first;
  - copies the flame as type 5 with `+0x34` 0x3fe and `+0x128` -1;
  - takes `+0xa8` as the clamp to -15..-2 of `(frac * 1.85 + 0.55)` times
    the flame's (0x3007c350, 0x3007c1b0, 0x3007c34c, 0x3007c150);
  - takes a cap of `size * 3.5 + 20` held to 290 (0x3007bef8) and a size
    of a twentieth of it (0x3007be04);
  - sits `0.19 * parent size + 6` above the flame (0x3007c348,
    0x3007bddc);
  - rolls `180 + 25 (2 rand - 1)` (0x3007bd50, 0x3007be98);
  - is born at the step and dies `1600 + rand * 2600` ticks later
    (0x3007c398, 0x3007c340), 800 to 2100 ms;
  - is grown and moved to the step only, so it next moves the frame after.

  A type 5 chunk moves without a trace (`cmp [ebp+0x2c],0x5` at
  0x3002603b) and climbs by its `+0xa8` (0x30025990, type 5 takes no `p`
  term). Its friction is 0.15 of the whole, as no stream's chunk
  (VERIFIED (the instructions)). The report tests it (19.3, "Which
  chunks").
- **What a held stream sheds.** Roughly one puff for every two stream
  chunks of the view's own, one in eight of another body's, the chance
  falling with the chunk's speed (INFERRED, `fx::flame` stepped at 8 ms
  frames: about 65 puffs a second either way, the other body's chunks
  being 2.1 times as many).
- **vcod.** `FlameSystem::trail` and `FlameSystem::smoke` run these steps
  on the stream chunks with retail's draws, `trail_share` the first share;
  `Kind::Trail` is the flame, `Kind::Smoke` the puff. The owner's turn
  rate is the nozzle's aim between firing frames. The draw's alpha and grey and the merge of a
  chain's chunks are 19.3.5.

#### 19.3.4 The look-ahead

0x30025da0 moves a chunk off a base and traces ahead of it. Addresses are
`uo_cgame_mp_x86.dll`; times are ticks (half ms) and the clock `now` is
`2 * cg.time`.

- **The fields.** `+0x70` is the base and `+0x80` its time (a double);
  `+0xc0` is where the last trace reached and `+0xd0` (a double) when the
  chunk gets there; `+0x68` and `+0xf8` are the growth's and the
  friction's clocks. At the birth `+0x68`, `+0x80` and `+0xd0` take the
  birth and `+0x70`, `+0xc0` the nozzle (0x30024d64..0x30024da2; the head
  at 0x3002530a..0x300253fc) (VERIFIED (the instructions)). A trail copy
  takes them with the rest of the chunk (19.3.3), a residue's flame its
  step's time as the base time (0x30028816) (VERIFIED (the
  instructions)).
- **The place.** 0x30025990 puts a chunk at `t` at `base + +0x88 * +0x94 *
  dt - z * dt * age * +0xa8 * +0xb8` with 19.3.2's `p` term for type 0 or
  1, `dt` and `age` the 1000-tick spans since `+0x80` and the birth
  (0x3007bd94) (VERIFIED (the instructions), 0x30025996..0x30025c4f). The
  present speed and direction stand for the whole span, so a brake since
  the base moves it all (INFERRED, the arithmetic).
- **The gate.** Past the friction step, the chunk only takes its place
  unless its `+0x40` is 0, its speed is above 1 or its `+0xa8` is not 0,
  and more than 20 ticks (0x3007c128, a double) have passed since the base
  (0x30025fbc..0x3002600c) (VERIFIED (the instructions)). At 8 ms frames
  it moves on every other frame (INFERRED).
- **The trace.** Past the gate, a chunk whose `+0xd0` is at or past the
  clock, or of type 5, rebases at its place (0x30026023..0x3002603f,
  0x30026572..0x3002658e). Else it traces from `+0xc0` to its place at
  `now + 350` (`lea eax,[edi+0x15e]` at 0x30026049) through 0x30025cd0 into
  the result at 0x300a85b8 (0x300260d6..0x300260fa) (VERIFIED (the
  instructions)):
  - when that end lies within 2 (0x300851d0) of the last such trace's end
    and the last one's fraction is 1, the trace is skipped: `+0xc0` takes
    the last end, `+0xd0` `now + 350`, and the chunk rebases
    (0x3002605d..0x300260d1);
  - a solid start reads as fraction 0 ending at `+0xc0` (0x30026107..
    0x3002612e);
  - `+0xc0` takes the end and `+0xd0` grows by the fraction of its gap to
    `now + 350` (0x30026134..0x30026171).

  Then a clock short of `+0xd0` rebases the chunk at its place (0x30026177..
  0x300261ab), which every miss does (VERIFIED (the instructions)).
- **The contact.** A clock at or past `+0xd0` (VERIFIED (the
  instructions), 0x300261b0..0x3002656a):
  - stores a hit's normal in `+0x118`;
  - on a solid start, zeroes the direction and the speed and does not
    rebase;
  - on a face with `surfaceFlags` 0x10 does nothing more
    (0x3002624f..0x30026256), so the chunk flies on through it;
  - else sets base and `+0xd0` to the contact at the clock, its drawn
    origin to the contact itself, and, unless the fraction is 1, bounces
    (19.3, "Residue").

  So a contact found early is met only on the first frame at or past its
  time, wherever the place has got to by then; a wall that comes up
  inside a missed span is not seen until the span ends; and a contact's
  next frame traces from the face (INFERRED, the order).
- **Its result.** The chunks of a retail 1.51 client ran 20197 traces in one
  demo on mp_carentan (gdb at 0x300260fa and 0x300260ff), 6472 of them hits,
  1187 with a solid start that they leave, and vcod's `MoveWorld::cg_trace`
  gives the same fraction in every bit (VERIFIED (measured)).
  - The world's brushes take the box, no capsule (cod11-player-clip.md 2.6).
    A capsule was off in 2179 of them: it meets a wall at 45 degrees 0.83
    units late (VERIFIED (measured)).
  - The Windows box arm keeps the pushed distance of a slanted side on the
    x87 stack (CoDUOMP.exe 0x427035..0x42704c, VERIFIED (the instructions)),
    where `coduo_lnxded` stores it (coduo-vehicles.md 17.5). It decides
    whether a chunk at rest on a slanted face touches it (190 traces,
    VERIFIED (measured)).
  - `a_chunks_trace_reads_as_a_retail_clients` holds one of each kind.
- **The residue's own.** A residue (19.3, "Residue") is a type 3 pool
  chunk copied whole from the stream chunk (`rep movs` at 0x30027b1d), so
  it keeps that chunk's `+0x40` 0 and its `+0xc0` and `+0xd0`; its speed is
  0 for a third argument not above 0 (0x30027b65) and its `+0xa8` that
  argument (0x30027c18), -0.2 off a bounce (VERIFIED (the instructions)).
  The gate lets a chunk at any speed through while its `+0xa8` is not 0
  (0x30025fc7..0x30025fed), and only type 5 skips the trace (0x3002603b),
  so the move pass's visit of a residue (0x3002909b) traces its climb
  ahead and leaves its end and fraction in the shared result (VERIFIED
  (the instructions)). The moves of its flames do too (19.3.6, "A trail
  step's moves").
  - **Its look-ahead.** The bounce that leaves it set the chunk's base,
    `+0xc0` and drawn origin to the contact and `+0x80` and `+0xd0` to
    the clock (0x3002625c..0x300262cc) before the call at 0x3002646b, so
    the residue's first visit, the frame after, traces from the contact
    to its place 350 ticks on, and each miss holds it 350 ticks before
    the next (VERIFIED (the instructions)). The pass reads the residue
    in its pool place, newest first, after its trail steps (0x30029091
    after 0x30027f22..0x30029063) (VERIFIED (the instructions)).
  - **Its climb.** 0x30025990 places a type above 1 at `base - z * dt *
    age * +0xa8 * +0xb8` with no speed term at speed 0 (0x30025b3a..
    0x30025c4f), and the gate rebases it past 20 ticks (VERIFIED (the
    instructions)). Rebased each frame, it rises `-+0xa8 * age^2 / 2`,
    age in 1000 ticks: a floor residue's -0.2 takes it 0.4 units up in
    its first second and 1.6 in two; a wall's redraw (19.3, "Residue
    flames in motion"), -1.3 on average, some 10 units over two seconds
    (INFERRED, the arithmetic). Its flames are based at its drawn origin
    (0x300287d1..0x3002880a), so they start higher as it climbs, and on
    a ceiling its trace strikes the face each visit and holds it there
    (INFERRED, the place and the contact above).
- **vcod.** `move_chunk` runs these steps in ms (175 ahead, rebase past
  10), `Chunk::{base, base_at, seen, seen_at}` the four fields and
  `FlameSystem`'s last trace the shared result, which passes between the
  chunks in the move pass's order (19.3.6, "The order"). It no longer
  bounces off a `SURF_NOIMPACT` face, and a bounce leaves the chunk at the
  contact, not a unit off it
  (`a_chunk_meets_only_what_its_look_ahead_traced`). A residue is a
  `Kind::Residue` chunk in `FlameSystem::chunks`, moved by `move_chunk`
  at its pool place after its flames, so it grows, climbs and writes the
  shared result ("The residue's own",
  `a_residue_traces_its_climb_in_the_pass_order`).

#### 19.3.5 The chain draw

`CG_AddFlameChunks` draws after its move pass: it walks the list of chain
heads at 0x300d9750 (`+0xc`) and calls 0x300272b0 on each live one whose
`+0xa0` is 0 or that is its owner's latest chunk, and frees a dead one
with its tail (0x300290f5..0x30029164) (VERIFIED (the instructions)). The
pool call puts a chunk with no parent at the head of that list and takes
a parent off it (0x30025600..0x300256d1), so every chunk but a stream's
type 0 is a chain of its own (VERIFIED (the instructions); the parents
19.3.2, "Its link"). A type 0 chunk and the head store `+0xa0` 0
(0x3002514c, 0x3002546c) and a type 0 `+0xa4` 0 (0x30024bf4) (VERIFIED
(the instructions)); the head's `+0xa4` is the zeroed slot's, and the
copies keep their parent's (INFERRED, no other store).
0x300272b0, the chain's newest chunk in EAX (VERIFIED (the instructions),
0x300272b0..0x3002783e):

- **Live or not.** A chain is live when its newest is its owner's latest
  (0x300ab790) and that owner fired this frame (0x300ab750 against
  0x30459140); then each chunk's age is taken from the newest's birth,
  else from the clock (0x300272e2..0x30027357).
- **The tail.** A next chunk marked dead (`+0x24`) is freed, and 0x300256e0
  frees its `+0x8` tail with it (0x30027357..0x3002736c,
  0x300256e0..0x30025705). The move pass marks a chunk dead when the
  clock is before its birth or past its death (0x30027e14..0x30027e3c) and
  frees one of a type above 1 at once (0x300290b0..0x300290be).
- **Not drawn.** A chunk is handled only when `0.2 * +0xa4` is below its
  age (0x300274d2..0x300274f7), so with `+0xa4` 0 a live chain's newest,
  of age 0, is not drawn, and with it not tested. The glow add before it
  (0x300273e4..0x300274b5) needs `+0xa4` above the age and never runs.
- **The merge.** While the chunk and its next are both type 0, the next
  within `2 * ((r + 1) / 2)^1.5 * size * k` of it, `r` the size over 72.5
  (0x3007c214) held to 1, `k` 0.1 for the view's own stream or 0.25
  (0x3dcccccd, 0x3e800000), `1.5` the double at 0x3007c278, and born
  under 50 ticks apart (0x3007c270), 0x300257e0 merges them
  (0x30027505..0x30027618). It unlinks the next and, when the next is the
  larger, copies its size, cap, `+0x60`, growth clock, birth, death,
  roll, base and base time, origin, `+0xa8`, direction, speed, friction
  clock and life fraction; it takes the next's `+0x18`, trail step,
  `+0x140` and `+0x14` where its own are 0, and frees the next
  (0x300257e0..0x30025987).
- **The skip.** On a live chain not of the view's own body, a chunk whose
  size differs from the last drawn one's by under a tenth of its own
  (0x3007bda4) is skipped when `(1 - frac)^3 * min(size / 30, 1) * 32`
  beats `(0.1 + 0.9 * (1 - |cos|)) * |eye - last| * |chunk - last| /
  min(size, 30)`, `cos` between the unit lines from the last drawn chunk
  to this one and to the eye (`cg.refdef.vieworg` 0x30487a90)
  (0x3002761e..0x300277a7; 0x3007becc 30, 0x3007bdf8 3.0, 0x3007c258 32,
  0x3007c268 0.9, 0x3007c260 0.1). The view's own stream and a chain not
  live draw every chunk (the tests at 0x3002761e..0x30027640).
- **The draw.** A drawn chunk goes to the sprite add with its life
  fraction and half a tent of it, `2 frac` up to 0.5 and `2 - 2 frac`
  after (0x300277a9..0x30027819), then becomes the last drawn; drawn or
  skipped, its growth rate `+0x64` is redone (0x30027825).
- **The cached rate.** Nothing reads `+0x64`. Every operand naming a
  chunk's `+0x64` in the flame code (0x30023b70..0x300291ff) is a store:
  0x30023d31, 0x30023d3f, 0x30024ca4, 0x30025300, 0x30025c78, 0x3002782a,
  0x30027c47, 0x30028448, 0x3002856b and 0x30028ea9. The growth
  (0x30025c60) calls 0x30023b70 for the rate at 0x30025c73 and multiplies
  by that result before it stores it (VERIFIED (the instructions)). So a
  chunk grows at its present rate, as vcod's does, and the cache changes
  nothing drawn (INFERRED, the uses).
- **The colour** (0x30026b08..0x30026c4f): a stream chunk, its trail and a
  spent flame are white; a residue's other flame greys `min(2 frac, 1) * 255` (0x3007bd64);
  smoke is `g = (1 - 2 max(frac - 0.5, 0)) * 80 + 20` (0x3007bfb0,
  0x3007be04) times 0.97647, 0.93725, 0.85882 (0x3007c22c..0x3007c224,
  249, 239 and 219 over 255) with an alpha of the tent's half times 76.5
  (0x3007c220), each truncated. With `r_fullscreen` and `r_overbrightbits`
  set (0x300a85f4, 0x300d977c) all but smoke halve their grey (0x30026c53..
  0x30026c84). The shaders draw these as vertex colour and alpha
  (`flamethrower.shader`: `flameSmoke*` blends `GL_SRC_ALPHA
  GL_ONE_MINUS_SRC_ALPHA` with `rgbGen vertex` and `alphaGen vertex`,
  `flamethrowerFire*` `GL_ONE GL_ONE_MINUS_SRC_COLOR` with `rgbGen
  vertex`) (VERIFIED, `pakuo01.pk3`).
- **The halving.** 0x300a85f4 and 0x300d977c are the integers (`+0xc`)
  of the vmCvars 0x300a85e8 and 0x300d9770. `CG_AddFlameChunks`
  registers them through trap 7 as `r_fullscreen` (0x300775a8) and
  `r_overbrightbits` (0x30077594), default "1" (0x30077398), flags 0x21,
  while 0x30134cf4 is 0 and else updates them through trap 8
  (0x30027d42..0x30027da1) (VERIFIED (the instructions) and strings). The
  halving shifts the red, green and blue bytes right by one and leaves
  the alpha (`shr` at 0x30026c76..0x30026c7a) (VERIFIED (the
  instructions)). `rgbGen vertex` shifts the vertex colour by
  `overbrightBits` once more in the renderer (the 1.1 renderer's switch,
  cod11-gamma.md 5), so in full screen the flame lands at a quarter in the
  framebuffer and shows at half its windowed brightness (INFERRED, UO's
  renderer taken for 1.1's).
- **vcod.** `FlameSystem::draw_chains` runs at the end of `step`: a stream
  is a chain by its stream number, newest last in the pool, and every
  other chunk a chain of one. It drops a dead chunk's tail, merges
  (`overlaps`, `merge`), skips (`hidden_behind`) and marks what it draws;
  `quads` draws and `report` tests only those, `colour` gives the
  colours. `colour` halves under `r_fullscreen`. vcod registers no
  `r_overbrightbits` and its renderer takes the default 1 (cod11-gamma.md
  4), so `r_fullscreen` alone sets it. The fx pass's `rgbGen vertex`
  scale by `identityLight` is the renderer's shift. The cached growth
  rate needs nothing ("The cached rate"). The sprite add is 19.3.6.

#### 19.3.6 The sprite add

0x300268e0 takes a chunk, its life fraction, the chain draw's alpha and 1
(its only call, at 0x30027819 in 0x300272b0) and lays one quad through
trap 0x40. Addresses are `uo_cgame_mp_x86.dll`; `cg.refdef.vieworg` is
0x30487a90 and `viewaxis[0]` 0x30487a9c.

- **The radius** is the size `+0xe4` times 0.5 (0x3007bce8) and the
  centre the origin `+0xd8` (0x300269b1..0x300269ed) (VERIFIED (the
  instructions)).
- **A ceiling.** When the chunk's `+0x118` is not zero and its z is below
  0, the centre goes `|z| * 20` (0x3007be04) lower (0x300269e1..
  0x30026a47) (VERIFIED (the instructions)). The look-ahead (19.3.4)
  stores the face's normal there on a contact whose fraction is under 1
  and whose normal is not zero, before the startsolid and `SURF_NOIMPACT`
  tests, so a `SURF_NOIMPACT` face's too (0x300261b0..0x3002621f); the
  pool zeroes it (0x3002565b..0x30025667) (VERIFIED (the instructions)).
  The copies (a trail flame, smoke, a residue and its flames) keep it,
  so a residue left on a ceiling draws its flames lower (INFERRED, the
  whole-chunk copies).
- **The pull.** `len` is the distance from the eye to the centre
  (0x30049700 on `centre - vieworg`). The pull is `-radius`, or `-len -
  20` once `len` is at most the radius (0x30026a7f..0x30026a98). For a
  chunk of `cg.snap`'s own client (`+0x38` against `+0xe0`) the centre
  moves the pull along the unit line from the eye, and the radius scales
  by `1 + pull / len` (0x30026a9e..0x30026ae5) (VERIFIED (the
  instructions)). So the view's own chunk covers the same screen nearer
  the eye, and one inside its radius goes 20 units behind the eye
  (INFERRED, the arithmetic). The report's test runs before this, on the
  chunk's own origin (0x3002698c) (VERIFIED (the instructions)).
- **The floor.** A radius under 0.5 becomes 0.5 (0x30026aef..0x30026b00)
  (VERIFIED (the instructions)).
- **The cull.** 0x3004a520 projects the centre onto the line from the eye
  along `viewaxis[0]`. A projection on the eye, or one whose unit line
  from the eye points against `viewaxis[0]`, draws nothing
  (0x30026c88..0x30026d88). Past that, a chunk whose projected depth is
  under its size counts in 0x300d9880, which `CG_AddFlameChunks` zeroes
  each frame (0x30027df0); once 51 have counted, a further one draws
  nothing (0x30026d8e..0x30026dab) (VERIFIED (the instructions)).
- **The quad.** Its two axes are `AngleVectors` of `vectoangles(
  viewaxis[0])` with the roll `_ftol(+0x98)` while 0x300851dc is set (1
  in the file), else the frame's copies of `viewaxis[1]` and `[2]`
  (0x30026db1..0x30026e25). The corners lie the radius off the centre
  along each, and each corner's z then rises `min(radius, 72.5) * 0.55 -
  8.8` (0x3007c214, 0x3007c1b0, 0x3007c210; 0x30027005..0x300270cb). The
  shader is `+0x30` if set, else frame `clamp(_ftol(floor(frac * 43)),
  0, 42)` of the fire sprites (0x3007c218, the table 0x300a8508)
  (0x30026fcc..0x30027130) (VERIFIED (the instructions)).
- **The count.** `CG_AddFlameChunks` (0x30027d10, its one call at
  0x3004262e) zeroes 0x300d9880 before its move pass (`mov
  [0x300d9880],ebp` at 0x30027df0, EBP 0 from 0x30027d47) (VERIFIED (the
  instructions)). So the count runs per frame across every chain
  (INFERRED, the caller draws the frame). The depth is `len`, the length of the
  projection less `vieworg`, which 0x30049700 returns as it normalizes the
  line (0x30026d41; 0x3004a520 projects onto the unit `viewaxis[0]`).
  `fcomp [ebp+0xe4]` with `test ah,0x5` / `jp` (0x30026d8e..0x30026d99)
  counts a chunk only when `len` is below its full size `+0xe4`, strictly:
  equal or unordered skips the count. The count loads, bumps and stores
  the counter, then `cmp ecx,0x32` / `jg` on the old value (0x30026d9b..
  0x30026dab), so the 52nd counted chunk and every later one return at
  0x30027295 with no quad. The walk goes on: a later chunk not under its
  size still draws (VERIFIED (the instructions)). The size is the chunk's,
  not the pulled radius, and the depth the pulled centre's, before the
  rise (INFERRED, the operands).
- **The order.** The sprite add's only caller is the chain draw (19.3.5),
  so its order is the chain walk's: the heads from 0x300d9750 down `+0xc`
  (0x300290f5..0x30029164), each chain from its newest chunk down `+0x8`.
  The pool call (0x30025600) puts each new chunk at the front of the heads
  (0x300256b3..0x300256c3) and, given a parent (a type 0 chunk's ESI, 19.3.2
  "Its link"), takes the parent out (0x3002567c..0x300256ab); the free
  (0x300256e0) unlinks a head (0x30025731..0x30025759) (VERIFIED (the
  instructions)). So the heads run newest chain first, a stream's chain
  keeping the place its newest chunk took (INFERRED, the links). The move
  pass walks the pool newest first (0x300ab728 down `+0x0`, 0x30027db5,
  0x30027e08 and 0x300290c1), and each chunk it lays goes in front of the pool
  (0x3002562f..0x30025640), unvisited that frame; a chunk's trail steps
  (0x30027f22..0x30029063) lay a flame (pool call 0x30027f8a, ESI 0 at
  0x30027f7b) and then its smoke (0x30028cca, ESI 0 at 0x30028cc4), and its
  own move (0x3002909b) lays its residue (0x3002646b) after them (VERIFIED
  (the instructions)). So a frame's births are laid by their parents'
  age, the newest parent's first, and draw in the reverse: the oldest
  parent's last birth first, a smoke before its flame (INFERRED, the two
  orders).
  - **The visit.** The pass reads a chunk's next (`mov esi,[ebx]` at
    0x30027e08, kept at `[esp+0x50]` and taken back at 0x300290a0) before
    it visits it, so a chunk laid in front during the visit is not
    reached. A chunk dead by the clock (0x30027e14..0x30027e3c) is marked,
    freed when above type 1 (0x300290b0..0x300290be), and left with no
    trail step and no move; a live one runs its trail steps
    (0x30027f22..0x30029063) and then its own move (0x30029091,
    0x3002909b) (VERIFIED (the instructions)). So the shared last trace
    (19.3.4) passes from newer chunks to older ones, and of two chunks of
    one owner that strike in one frame the newer leaves the residue, the
    older then inside the owner's 200 ticks (INFERRED, the order and 19.3,
    "Residue").
  - **A trail step's moves.** Each trail step grows and moves its type 2
    copy to the step (0x30027ff7, 0x3002800c) and, past its setup, to the
    clock (0x30028f18, 0x30028f22), both through 0x30025da0 and so through
    the shared result. A type 3 parent takes the same path: its branch
    (0x30028191..0x30028845) joins the rest at 0x300288ab, and its smoke
    test from 0x30028bed, its chance 0 at speed 0, leaves for the clock
    move at 0x30028ef0 (VERIFIED (the instructions)). The growth keeps its
    clock in `+0x68` (`fsub` at 0x30025c7f, `fstp` at 0x30025cbb), and the
    type 3 branch names no `[ebp+0x68]` (VERIFIED, an operand search of
    0x3002818a..0x30028845). So a
    residue's flame grows and moves from its step to the clock in its
    birth frame, at its residue's place in the pass, and is not visited
    again until the next frame; a smoke puff only reaches its step
    (19.3.3) (INFERRED, the paths).
    - **The residue's copy at its step.** The step move takes the copy
      before the type 3 branch rewrites it: type 2 (0x30027fcb) but with
      the residue's speed 0, `+0xa8`, base, `+0x80`, `+0xc0`, `+0xd0` and
      `+0x34` (the whole copy at 0x30027fc9), so it passes the gate on its
      `+0xa8`, rebases past 20 ticks since the residue's base, and traces
      on from the residue's look-ahead with the owner as the pass entity
      while the step is past the residue's `+0xd0` (19.3.4) (VERIFIED (the
      instructions)). The branch then writes the flame's base and drawn
      origin (the residue's `+0xd8`), `+0x80` (the step), direction,
      speed, `+0xbc` 0, `+0xa8`, sizes, clocks and `+0x34` 0x3fe
      (0x30028191..0x30028845, 0x300288ab..0x30028906), and none of
      `+0xc0`, `+0xd0` or `+0x118` (VERIFIED, an operand search of
      0x30028191..0x30028906). So the flame keeps where the step move's
      look-ahead got to and when, and the face that move struck: a flame
      shed inside a residue's missed span traces nothing until the span
      ends, from the residue's look-ahead end (INFERRED, the fields).
    - vcod: `FlameSystem::shed_residue_flames` moves the residue's copy
      to the step through `move_chunk` before it sets the flame up
      (`a_residue_flame_keeps_the_look_ahead_of_its_step_move`).
- **A dead head.** The pool call reads the first head and, when its
  `+0x24` is set, links the new chunk in with a next of 0
  (0x3002560e..0x3002561e, 0x300256c0) (VERIFIED (the instructions)).
  The move pass marks a type 0 or 1 chunk dead and leaves it for the chain
  draw (0x300290b0..0x300290be) (VERIFIED (the instructions)). Every pool
  call puts its chunk in front of both lists, so the first head is the
  newest chunk not yet freed (INFERRED, the links). A chunk laid in the
  move pass before any other that pass, while that newest chunk is a type
  0 or 1 that died in it, cuts every older chain off the heads, the dead
  one with them: never drawn or tested again, their type 0 and 1 chunks
  never freed, the rest still moved and freed as they die (INFERRED, the
  links).
  - **The leak.** The pool is 0x2000 chunks of 0x150 bytes (`cmp
    ecx,0x2000` at 0x300255d8, `add eax,0x150` at 0x300255c9), zeroed and
    linked by 0x30025570, whose one call is at 0x300279f8 (VERIFIED (the
    instructions)). Only that, the pool call and the free store the free
    list 0x300a85b4 (0x30025592, 0x30025624, 0x300257af) (VERIFIED, an
    operand search). So a chunk leaked by a cut stays out of the pool until
    the pool is set up again (INFERRED, the stores).
  - **Its reach.** The cut needs a birth off a live chunk older than the
    dead one, with nothing newer still alive. A type 0 or 1 lives at most
    1166 ms (19.3.2, "The life"), and a burning residue sheds a flame every 225 ticks or less,
    each living 2200 ticks or more past its step (19.3, "Residue"). So with
    frames under about 1.1 s apart a residue's latest flame is newer and
    alive, and an older stream chunk outlives a newer one only by a
    blocked nozzle's halved life or, across two owners, by one frame's
    emission order, while the smoke and late trail flames shed since live
    on (INFERRED, the lives).
  - **A census.** vcod's model, stepped for 300 s a run at 8 and 16 ms
    frames, with one own stream or two remote ones firing at a wall in
    random bursts of 50 to 1550 ms or taps of 10 to 50 ms, the two remote
    ones apart or released on the same frame, never had a dead stream
    chunk newest at a pass's first birth. With a 1.3 s frame gap every 10
    s it had 5 in 30 gaps (INFERRED, vcod's model and not retail's, a
    scratch run). vcod lays no type 1 head (19.3.2, "What it does"); a
    tap's head lives as long and changes none of this (INFERRED, the
    lives).
  - So the cut is out of reach short of a frame gap past a second, and
    vcod leaves it out (INFERRED).
- **The roll.** With the fourth argument 1 the roll is `+0x98` (0x30026994..
  0x3002699e), `_ftol` (0x3006be3c, 0x300269ac) makes it an integer, and
  `fild` stores it back as `angles[2]` for 0x3004a200 (0x30026dc8..
  0x30026de0) (VERIFIED (the instructions)). `_ftol` rounds with `fistp`
  and takes one off a positive value that rounded up, or adds one to a
  negative value that rounded down (0x3006be45..0x3006be99), so it
  truncates toward zero (VERIFIED (the instructions)).
  - **The axes.** 0x3004a200 takes the angles in EDX and writes forward
    to ESI, right to EDI and up to EBX, each when not null, by Q3's
    formulas, the float at 0x3007bdb0 being -1 (0x3004a203..0x3004a354)
    (VERIFIED (the instructions) and bytes). The sprite add passes ESI 0,
    EDI 0x300ab72c and EBX 0x300ab71c (0x30026dcc..0x30026dd6), and its
    other branch copies `viewaxis[1]`, the left, to 0x300ab72c and
    `viewaxis[2]` to 0x300ab71c (0x30026de7..0x30026e25) (VERIFIED (the
    instructions)). The angles are 0x3004a000's of `viewaxis[0]`
    (0x30026dc3) with the roll in `angles[2]` (VERIFIED (the
    instructions)). With `right0` and `up0` the axes at roll 0, `right` is
    `cos r * right0 - sin r * up0` and `up` `cos r * up0 + sin r * right0`
    (INFERRED, the formulas). The view's own roll does not reach them,
    0x3004a000 being `vectoangles` (INFERRED, its use).
  - **The corners.** With `c` the centre, `d` the radius, `U` 0x300ab71c
    and `R` 0x300ab72c, the four vertices are `c - dU - dR`, `c + dU -
    dR`, `c + dU + dR` and `c - dU + dR`, with texture (0, 0), (0, 1), (1,
    1) and (1, 0), 32 bytes apart from `[esp+0x4c]` (0x30026e2b..
    0x30026fc3; the -2.0 at 0x3007c150) (VERIFIED (the instructions) and
    bytes). So `s` runs along `right` and `t` along `up`: the art's top
    row lies on `-up`, a stream chunk at roll 0 shows it upside down and a
    puff near its 180 upright and mirrored left to right (INFERRED, the
    algebra). vcod drew the art upright at roll 0 and turned it the other
    way, the mirror of retail's picture at every roll, and took the view's
    roll in.
- **vcod.** `fx::flame::sprite` runs the ceiling drop, the pull, the floor,
  the cull, the count of 51 and the rise; `FlameSystem::quads` lays the
  quad at its result on "The axes" and "The corners", the roll truncated
  (`the_sprite_add_pulls_the_views_own_chunks_in_and_lowers_one_off_a_ceiling`,
  `the_sprite_add_draws_51_near_chunks_a_frame_in_the_chain_walks_order`,
  `the_sprite_turns_by_the_rolls_whole_degrees_toward_zero`,
  `the_sprite_quad_rolls_as_angle_vectors_does`).
  `Chunk::normal` is `+0x118`, set at a contact in `move_chunk`.
  `FlameSystem::chunks` is in allocation order, the newest last:
  `emit` and `lay` push at its end, and the chain draw removes without
  moving the rest. `FlameSystem::walk` gives the chain walk's order off
  it, and `quads` and `report` go in that. The move pass walks every
  chunk, a residue too, newest first, skips the dead, sheds a residue's
  flames at its place and moves them from their step, then moves the
  residue itself (`the_move_pass_walks_the_pool_newest_first`,
  `a_frames_births_take_their_place_from_their_parents_age`,
  `a_residue_flame_grows_from_its_step_in_its_birth_frame`). A residue's
  flame keeps its owner, so the view's own residue flames are pulled in
  as its stream is ("The pull"). A full pool of 0x2000 chunks takes no
  more (`MAX_CHUNKS`, `a_full_pool_hands_out_no_chunk`). Left out: the
  dead head's cut ("A dead head").

### 19.4 HUD

`CG_OwnerDraw` 0x300320e0 returns at once under `cg_drawStatus 0` and
switches on the owner draw id through 0x300326e8 / 0x30032648 (VERIFIED).

| Owner draw | What it draws | Label |
|---|---|---|
| Stance (20, 0x3002efc0) | not drawn from a vehicle seat (`eFlags` 0x100000 without 0x400000, popped out of the hatch). The icon is `hudStanceSprint` while `pm_flags` 0x10000, else prone, crouch or stand. Over it, while `fatigueScale` > 0, `hudFatigue{Sprint,Prone,Crouch,Stand}` on the rect's bottom `fatigueScale` share with the art's bottom share (st `(0, 1 - f)..(1, 1)`); then `hudStanceFlash` in white for a second after a prone or crouch change (UO registers `cg_hudStanceFlash_r/g/b` and never reads them) | VERIFIED |
| Compass vehicles (89, 0x30016c00) | 64 slots by the vehicle pool index in `es.attackerEntityNum`, fed by every `eType` 12 entity whose driver (`otherEntityNum`) is a teammate other than the viewer, at its origin, its yaw (a flak gun, type 5, its `angles2[1]`) and its type in `es.surfType` (1 jeep, 2 tank, 5 artillery). `iCompassTankInfo` packs one more as `iCompassFriendInfo` is packed, with no type. A slot lingers 800 ms; each draws 16 units square, green, turned by the view's yaw less its own: `hud@objective_jeep`, `hud@objective_flak_88`, else `hud@objective_tank` | VERIFIED |
| Teammates (88) | 1.1's, the ping flash 4 s | VERIFIED |
| Vehicle status (93, 94, 95) | at the stance slot from a seat, keyed on the vehicle type through the item's `textfont`: the body outline turned by `AngleNormalize180(viewYaw - vehicleYaw)`, the barrel about the body's centre by the `tag_turret` yaw (pivot a quarter up the art, mirrored), and each seat icon whose `textstyle` bit is set in `es.animMovetype`. 101, 102 and 104 draw nothing | VERIFIED |
| Seat crosshair (0x30019cf0) | two 60% black bars: (300,240,40,2) and (319,242,2,16) for a non-jeep's position 1, (310,240,20,2) and (319,242,2,8) for position 2; none for a jeep driver or the passenger. Ahead of the `cg_drawCrosshair` test, so 0 keeps them | VERIFIED |
| Weapon HUD (81..83, 5, 6, 70, 103, 105, 106) | hidden from a seat but the jeep's passenger (`vehType` 1, `vehPos` 3), whose ammo items sit 20 units up. A mounted gun (`eFlags` 0x6000) hides the ammo (0x30030c60), its back (0x3002eb90) and the mode icon (0x3002eec0) but not the weapon name (0x3002ec10); 1.1 has no such test | VERIFIED for the rules, the rects from `hud.menu` |

`iCompassTankInfo` is set only for vehicles a script
`addVehicleToCompass`es, which no stock MP script does (INFERRED, section 9).

- **Health block.** UO's `hud.menu` puts the back (`hud@health.tga`) at
  (501,436,128,32), the bar at (502,460,126,6) and the cross at
  (488,457,12,12) (VERIFIED, `pakuo03` `ui_mp/hud.menu`). The back's art is
  `gfx/hud/hud@health.dds` in `pakuo00`, a 128x32 frame along the bottom 8
  rows (VERIFIED, the pak and the decoded image). 1.1's `pak5` still ships
  `gfx/hud/hud@health.tga`, a 128x128 white disc with alpha 0 only past its
  rim (VERIFIED, the decoded image), and UO's `main/` keeps it. The image
  loader drops a named extension and tries `.dds` first
  (`cod11-front-end.md`, 0x4edf20), so the disc is never drawn. A loader
  that opens the named `.tga` draws a white ellipse over the health block
  (INFERRED for CoDUOMP.exe: its loader was not decompiled, and the shipped
  pair only reads right through a `.dds`-first probe).
- **Cursor hints (0x3044b6f8).** 1.1's names with `hintLMGMount` at 7 and
  the rest one higher; weapon icons from 11, ammo icons from 139
  (VERIFIED).
- **The server's item hints.** `G_CheckForCursorHints`
  (`game.mp.uo.i386.so` 0x575bb) writes 8 for health (`mov [ebp-0x10], 8` at
  0x57add, VERIFIED), `giTag + 10` for a weapon the player lacks (`add eax,
  0xa` at 0x57b2f, VERIFIED) and `giTag + 0x8a` for one it holds or an ammo
  row (0x57b19 and 0x57b43, VERIFIED). 1.1 and 1.5 write 7, `+ 9` and `+
  0x49` (1.5b 0x4e51c, 0x4e56c, 0x4e558, VERIFIED). The wire field stays 8
  bits (`fields_v22.rs`), so an owned weapon past index 117 wraps
  (INFERRED). vcod-server writes UO's numbers (`Cod1Wire::cursor_hints`).
  The trap: 1.1's numbers on a UO client turn a dropped `springfield_mp`
  (index 53) into 62, which UO's cgame draws as weapon 52,
  `smokegrenade_mp`, and health into 7, the bipod mount.
- **Overheat and capture bars.** Script hudelems (`_turret_gmi.gsc`,
  `_tankdrive_gmi.gsc`, the gametypes), no cgame code (VERIFIED).
- **Binoculars.** Both binocular weapons draw the generic sight overlay
  (`adsOverlayShader`); no artillery marker or range readout exists
  (VERIFIED).

#### 19.4.1 The owner icon

`eType` 15, the marker `_teams.gsc`'s vehicle purchase spawns over the
bought vehicle (`spawn("script_vehicle_owner_icon", vehicle.origin)`, its
`vehicle_owner`, `duration` 10 and `radius` 130 for a jeep, 170 for a
tank; VERIFIED, `pakuo` `maps/mp/gametypes/_teams.gsc`). No stock script
sets the `supply_available` the purchase checks first, so only a mod
reaches it (VERIFIED, a search of the `pakuo` and `uomappack00` scripts).

- **The game.** `SP_script_vehicle_owner_icon` (`game.mp.uo.i386.so`
  0xa19fd) sets `eType` 15 and a think 100 ms on. That think,
  `script_vehicle_owner_enable` (0xa18e2), once `vehicle_owner` is a
  client: copies the origin into `pos.trBase`, sets `r.singleClient` to
  the owner and `svFlags` 0x800, `s.time` to `level.time` plus `duration`
  seconds and `s.leanf` to `radius`, and links it (INFERRED (decompile)).
  So only the buyer gets it (INFERRED, 0x800 as Q3's
  `SVF_SINGLECLIENT`).
- **The draw.** Case 15 of `CG_AddCEntity` (jump table 0x30022228, entry
  0x300221ec) runs 0x30021540 (VERIFIED (the instructions)):
  - registers `gfx/hud/headicon@us_rank1.dds` (0x30077184) and sets the
    entity's `lerpOrigin` to `pos.trBase`;
  - for `k` 0, 500 and 1000, takes the phase `p = (cg.time + k) % 1500`
    and an alpha of `p * 0.002` under 500, `(1500 - p) * 0.002` past 1000,
    else 1 (0x3007bf28); once `cg.time` is past `s.time - 2000` it scales
    that by `(s.time - cg.time) * 0.0005` (0x3007c058); the alpha is that
    to the power 1.5 (0x3007c278, a double);
  - hands 0x300213c0 the height `ftol(leanf - ftol(p * 0.0533333))`
    (0x3007c280), no distance scale and a rotation of 180 (`push 0xb4`).
  - 0x300213c0 places a `reType` 4 sprite at the `lerpOrigin` raised by
    the height plus 72 (0x3007be18), radius 20 (0x3007be04), white, the
    alpha times 255 (0x3007bd64) as its alpha byte (VERIFIED (the
    instructions)).
  - So three upside-down chevrons fall 80 units from `radius` over each
    1.5 s, a third of a cycle apart, fading in and out, all fading over the
    marker's last 2 s (INFERRED, the arithmetic).
- **vcod.** `head_icon::owner_icon` draws it off the newest snapshot's
  entity at the render clock. vcod-server's purchase spawns no
  `script_vehicle_owner_icon` (no spawn function for the classname).

#### 19.4.2 The objective pointers from a seat

`CG_OwnerDraw` subtracts 4 from the id before its table, so owner draw 86
is entry 82, 0x300324cb, which calls 0x3002fe70 (VERIFIED (the
instructions), 0x3003210b and the tables at 0x300326e8 and 0x30032648;
entries 16 and 85 land on the stance draw 0x3002efc0 and the compass
vehicles 0x30016c00, as 19.4 has them).

- **The loop.** 16 objectives from `+0x644` of the snapshot `[0x30459160]`
  points at, 0x1c bytes each; only state 4 draws. The target is
  `lerpOrigin` (`cent+0x208`) of the objective's entity when its `+0x10`
  is not 0x3ff, else its origin at `+4` (VERIFIED (the instructions),
  0x3002fef0..0x3002ff4d). `cent+0x208` is `lerpOrigin`: the owner icon's
  draw copies `pos.trBase` there (0x30021560, VERIFIED (the
  instructions)).
- **The reference.** When that snapshot's `eFlags` (`+0x90`, the
  playerstate's +0x84) hold 0x100000 and its `+0x5c8` (`viewlocked_entNum`,
  ps +0x5bc) is not 0x3ff, the delta is the target less that entity's
  `lerpOrigin`; otherwise less `refdef.vieworg` (0x30487a90) (VERIFIED (the
  instructions), 0x3002ff51..0x3002ffc3). The same delta gives the bearing
  (`vectoyaw` 0x30049de0 less the pointer yaw 0x3048b5d4), the range (the
  xy length) and the height the `_up` and `_down` suffixes test
  (`[0x30456448]` above, `[0x3044fba8]` below, 0x300301ef..0x3003022b)
  (VERIFIED (the instructions)).
- A seated rider's `viewlocked_entNum` names his vehicle, the entity the
  seat status draws read (19.4, vehicle status), so from a seat the
  pointers measure from the vehicle's drawn origin, popped out of the hatch
  or not (INFERRED). The compass friends
  (0x30016570) and vehicles (0x30016c00) measure from `refdef.vieworg`
  (0x30016926, 0x30016f49; VERIFIED (the instructions)).
- **vcod.** `hud::uo::UoView::objective_from` carries the vehicle's drawn
  origin (`HudFrame::entity_origin`) under `EF_IN_VEHICLE_V22`, and the
  compass measures objectives from it, the eye otherwise.
  `a_seated_uo_objective_pointer_measures_from_the_vehicle` pins it.

#### 19.4.3 The prone-blocked notice and a death

UO's stance draw keeps 1.1's notice (`cod11-hud-protocol.md` 9.9,
0x30023ff5): with the predicted `pm_flags` (0x304831d0) bit 0x8000 and the
end `[0x30085da8]` below `cg.time` (0x304831b0), the end becomes `cg.time
+ 1500` (0x3002f066..0x3002f090, VERIFIED (the instructions)). Then, while
the end is ahead, `test byte [0x304877c4], 1` sets it to -1
(0x3002f09e..0x3002f0aa) before the draw tests it again (0x3002f0b0)
(VERIFIED (the instructions)).

- **What 0x304877c4 is.** The entity pass 0x3001f810 runs 0x30006590 with
  the predicted playerstate (`edi` 0x304831c4) into 0x304877bc (`esi`),
  then copies 0x3d dwords from 0x304877bc to 0x304876c8 (0x3001fa0c..
  0x3001fa50, VERIFIED (the instructions)). 0x30006590 writes the ps's
  `eFlags` (+0x84) to the entity's +8, then sets bit 0 when `pm_type` (+4)
  is 6 or more and clears it otherwise (0x300066a3..0x30006713, VERIFIED
  (the instructions)). With the entity state 0xf4 bytes (19.5), 0x304876c8
  and 0x304877bc are the predicted player entity's `currentState` and
  `nextState`, and 0x304877c4 is `nextState.eFlags` (INFERRED, the
  offsets). So the test reads `EF_DEAD` (1) off this frame's predicted
  playerstate, set for `pm_type` 6 and 7 (INFERRED).
- **What it does.** A death ends a running notice; none starts while
  dead, the end being reset each frame the flag is up; a flag still up
  after the respawn starts a fresh 1.5 s (INFERRED, the control flow). 1.1
  makes no such test (`cod11-hud-protocol.md` 9.9).
- **vcod.** `ProneBlocked::step` takes `dead` on a UO connection, read
  as `pm_type` 6 or 7 off the drawn playerstate.
  `a_uo_death_ends_the_prone_blocked_notice` pins it. vcod's HUD draws
  for a dead player (`draws_native_hud`), so the reset is reachable.

#### 19.4.4 The stance key hints

VERIFIED (the instructions): the stance draw 0x3002efc0 places its lines as
1.1's does (`cod11-hud-protocol.md` 9.9: rect y + half its height - 1.5, by
the count of lines, a whole text height plus 1.5 apart), then prints each
35.0 units (0x3007c1f0) above that baseline, clear of the stance icon and the
rank icon. VERIFIED (screenshots at 640x480, 800x600 and 960x720).

### 19.5 The turret view

Read off the UO cgame disassembly over 0x30041550..0x30041a2c, called from
the view setup 0x30041a30 after the playerstate copy and before the
first-person offset 0x3003fb60. The predicted playerstate starts at
0x304831c4 (`eFlags` +0x84 at 0x30483248, `delta_angles` 0x30483210,
`viewangles` 0x304832ac, `viewHeightCurrent` 0x304832bc,
`viewlocked_entNum` 0x30483780, offsets as in `fields_v22.rs`). `cent` is a
`centity_t` (stride 0x288, array 0x3048c6e0, `currentState` at +0,
`nextState` at +0xf4, `lerpAngles` +0x214); 0x30487ac8 is the refdef's
angles and 0x30487a90 its origin.

- **Gate.** `ps.eFlags & 0x6000` and `viewlocked_entNum != 0x3ff`, then a
  non-null DObj off trap 0xa5 (VERIFIED, 0x3004156d..0x300415b4).
  `viewlocked` is never read, here, in the gun's draw (0x3001e9f0) or before
  the reticle (0x30019ba0's caller) (INFERRED (decompile)). UO's server leaves
  it 0 on a gunner (VERIFIED, `snapshots-uo-turret.bin`: `viewlocked` 0,
  `viewlocked_entNum` 298 over the mount), so 1.1's gate (`cod11-turrets.md`
  14.3) never finds a UO gun.
- **The arcs.** Four `LerpAngle`s (0x3004bd00) of the gun's state at
  `cg.frameInterpolation` (0x304831a8): es +0xd8 (`leanf`) the pitch high,
  +0x5c (`origin2[0]`) the yaw high, +0x60 (`origin2[1]`) the pitch low,
  +0x64 (`origin2[2]`) the yaw low (VERIFIED, 0x300415e6..0x3004163f and
  the stack slots the loop compares against). The capture's gun sends 40,
  45, -40, -45 (VERIFIED, `snapshots-uo-turret.bin`).
- **The clamp.** For pitch and yaw, `d = AngleSubtract(refdef[i],
  lerpAngles[i])` (0x3004bd70: `a - b` folded by 360 into -180..180,
  constants 180, 360, -180 at 0x3007bd50..58, VERIFIED). Past the high the
  refdef angle becomes `lerpAngles + high`, under the low `lerpAngles + low`
  (VERIFIED, 0x30041650..0x300416a9). Roll is left alone.
- **The client's view.** `AngleSubtract(refdef - delta_angles * 360/65536,
  0x3048b070)` per axis goes to trap 0xf7 (VERIFIED, 0x300416ab..0x30041765).
  0x3048b070 is summed into the angles trap 0x56 hands the engine
  (0x300426ed..0x300426fe, VERIFIED). The cmd adds those to the client's
  view (`cod11-combat.md` 15.7), so it sends the held view (INFERRED).
- **The drawn gun.** 0x3001e9f0, the turret's controller, poses a gun the
  view rides in first person (`ps.eFlags & 0x6000`, `viewlocked_entNum` its
  number, 0x304831c0 0) with `tag_aim` turned by the same clamp of the
  refdef against `lerpAngles`, not by `angles2`. Its anim slot is 2 (fire)
  only for a gun not so ridden whose `eFlags` hold 0x200 and whose es +0xe4
  (`animMovetype`) reads 0 (VERIFIED (the instructions)). 0x304831c0 reads as
  `cg.renderingThirdPerson`, and the server's 1 in +0xe4 marks an overheat
  (section 21, "Heat"), so an overheated gun idles (INFERRED).
- **The sway.** The playerstate copied to the stack (0x1141 dwords from
  0x304831c4), `thompson_MP` (0x3007a718) put in it through 0x300110f0,
  then 0x30015ca0 with scale 2.0 and `cg.frametime` on state at
  0x300dc9c0/0x300dc9cc, writing the offset at 0x300dca04..0x300dca0c
  (VERIFIED, 0x3004176b..0x300417b3). The vehicle gunner's call (0x30040964)
  passes 0x300dc9dc/0x300dc9e8/0x300dc9f8 (VERIFIED), so the two sways keep
  separate state.
- **The eye.** `tag_player` (0x30072d68) through 0x3001fdf0, a fatal
  `"Turret has no bone: tag_player"` (0x3007a6cc) when the first lookup
  fails (VERIFIED). The origin's z less `viewHeightCurrent` (VERIFIED,
  0x3004180e..0x30041816). 0x3003fb60 adds `viewHeightCurrent` to the
  refdef's z and returns on `eFlags & 0x106000` (VERIFIED (the instructions)). The
  eye is therefore the tag (INFERRED). It moves by `fwd * o[0] + left * o[1]
  - up * o[2]` of the sway's offset in the tag's frame (VERIFIED,
  0x300418a7..0x3004194b).
- **Which pose the tag reads.** 0x3001fdf0 takes the bone index (trap
  0xb2), then 0x30022080, then the bone's matrix off trap 0xa0 (VERIFIED (the instructions)). 0x30022080 asks trap 0xab and, on 0, runs traps 0xad and
  0x9a, the eType's controller (0x30021fe0: 0x3001e9f0 for `eType` 0xb, the
  gun) and trap 0xae (VERIFIED, 0x30022080..0x300220dd). In `CoDUOMP.exe`
  trap 0xab is 0x401ca0, which compares the DObj's +8 against the counter
  0x4927eb0, stamps the counter and drops the DObj's skeleton (VERIFIED (the instructions)). 0x401c50 and 0x419fe0 bump that counter (VERIFIED (the instructions)).
  The frame 0x30042160 calls the view 0x30041a30 at 0x300425ba, the quake
  shake 0x3001b550 at 0x300425ca (19.1.1) and the entity pass 0x3001f810
  at 0x30042611 (VERIFIED (the instructions)). INFERRED from
  those:
  - the drop runs only when the stamp differs, and 0x419fe0 bumps under the
    connected state 6 once a client frame, so the first bone asked for in a
    frame poses the DObj, controller included, and the rest of the frame
    reads that pose;
  - the view asks first, so `tag_player` is this frame's pose with the gun
    turned by the controller's clamp of the refdef as it then stands, the
    playerstate's view;
  - the placement off the gun's `lerpOrigin` and `lerpAngles` may be the
    last frame's, since the entity pass lerps after the view, which a gun
    that stands still never shows.
- **The firing shake and kick.** When `cg.snap`'s playerstate `eFlags` hold
  0x200 and the gun's es +0xe4 reads 0 (VERIFIED, 0x3004183e..0x30041861 and
  0x30041979..0x3004198d), the eye first backs along the tag's forward by
  `phase * 0.5` (`cg.time % 100` folded at 50, over 50.0 at 0x300715c8,
  times -0.5 at 0x3007bf50, VERIFIED). After the eye the refdef pitch gains
  `(2 * rand() / 32768 - 1) * def+0x4a8` and then the yaw `(2 * rand() /
  32768 - 1) * def+0x4a4`, the def the gun's `es.weapon` (+0xcc) indexes in
  0x30134cd8 (VERIFIED, 0x30041993..0x30041a14; 32768 at 0x3007bd10, 1.0 at
  0x3007bce0). The cgame's weapon field table names +0x4a4 `horizViewJitter`
  and +0x4a8 `vertViewJitter` (VERIFIED, records 0x3008511c, 0x30085128,
  type 6). No UO stock weapon file sets either (VERIFIED, `pakuo00..07`;
  1.5's `mg42_bipod_*_mp` set both to 0.15, and UO's own copies of those
  files override them). A stock UO turret's kick is 0 and only the eye's
  shake shows (INFERRED, an unset float reading 0).
- The 1.1 turret view has no kick of its own (`cod11-turrets.md` 14.3: its
  shake is ±1 degree off `viewlocked` 2).
- **No damage kick.** 0x3003fb60 calls the damage kick (0x30015a10) and the
  sight's bob (0x30015b50) and adds their sum to the refdef (VERIFIED (the instructions)). Each tests the playerstate's `eFlags` (+0x84) against
  0x106000, `vehType` (+0x618) against 1 and `vehPos` (+0x614) against 3
  (VERIFIED (the instructions), 0x30015a1f..0x30015a3f and 0x30015b63..0x30015b83).
  Each adds nothing on a mount or in a seat but the jeep passenger's, so a
  UO gunner's view takes no kick (INFERRED, the branches). 1.1's kick
  0x30012cb0 and bob 0x30012dc0 test no `eFlags` (VERIFIED (the instructions)
  0x30012cb0..0x30012e9f). 1.5's kick 0x30013bc0 tests none either, and its
  bob 0x30013cd0 tests `eFlags & 0xc000` (VERIFIED (the instructions)). 1.1's view
  calls 0x30032ae0 after the turret view 0x30033220 and 1.5's 0x30034180
  after 0x300348c0, so a hit 1.1 or 1.5 gunner's view kicks, and 1.5's bob
  skips a mount (INFERRED).

vcod:

- `turret::ridden` takes UO's gate, `turret::UoArcs` the arcs and clamp,
  `turret::uo_eye` the eye, shake and kick (msvcrt's `rand` seeded 1, as
  1.1's shake), `turret::sway_offset` with a `GunnerSway` of its own in
  `live_frame.rs`. `entities::build_instances` turns the ridden gun by the view
  (`EntityScene::view`) and idles an overheated one. The tag is read off
  this frame's pose, as retail's.
- `TurretEye::kicked` adds the damage kick and the bob on a 1.1 or 1.5 gun
  and nothing on a UO one. Dropping the kick on every mounted gun is the
  trap.
- Differences: the view snaps only when the arcs moved it, which gives
  retail's every-frame result; the sway's clock is the time since its last
  call, not `cg.frametime`, as the seat's.
- `a_followed_uo_gunner_sees_down_the_gun` replays the turret capture: the
  held view is the gun's `apos + angles2` on all 120 mounted snapshots, 74
  of them with the playerstate's view past an arc (its pitch reads 60 at
  28250 against a top arc of 40), and 44 shake.

### 19.6 Captures

Retail UO 1.51b, mp_cassino, each a `--probe-follow` spectator's
`--save-snapshots` (fixtures in `crates/common/tests/fixtures/net/`, recipe
below). Times are the snapshots' server times; ids and `eFlags` are the
wire's, as `event_dump` prints them.

- **Artillery** (`*-uo-arty.bin`, dm). With `binoculars_artillery_mp` in the
  binocular slot and one round in its clip, as `_rank_gmi`'s `pers["rank"]`
  4 gets it, sighting raises `EV_DEPLOY_WEAPON` (160) on weapon 6 and letting the sight
  go `EV_BREAKDOWN_WEAPON` (161): the binoculars ride the bipod's events.
  The trigger under the sight is `EV_FIRE_WEAPON_LASTSHOT` (166) (live,
  VERIFIED). The strike (live, VERIFIED):
  - 15 `EV_PROJECTILE_LAUNCH` (183) temp entities (`eType` 199), parm 4, all
    at one point 280 units from the shooter, 13900..21350 ms;
  - 13 `EV_PROJECTILE_INCOMING` (184, `eType` 200), parm 4, each at a
    shell's coming impact 1 to 2 s before it;
  - 15 `EV_PROJECTILE_EXPLODE` (185) on the shells' own entities (`eType`
    0), parm the normal, weapon 6, type 4 in `es.scale`, the hit's
    `surfType`, `eFlags` 0x8000, 21550..38350 ms;
  - the shooter's obituary (209) rides the first explode's frame.
- **Smoke grenade** (`*-uo-smoke.bin`, dm, `smokegrenade_mp` in its own
  slot). `EV_PULLBACK_WEAPON` (162) and `EV_FIRE_WEAPON` (163) on weapon 52,
  two `EV_GRENADE_BOUNCE` (181) on the grenade with parm 17 and `surfType`
  0, then 185 on the grenade 3.95 s after the throw with type 1, `eFlags` 0.
  The grenade stays `eType` 4, unlike a shell's or a frag's explode, and
  stays in the snapshots 15 s more (live, VERIFIED). A `giveWeapon` of the
  smoke grenade aborts the server, as an unprecached flamethrower does; the
  slot builtins do not (live, VERIFIED, two runs).
- **Bipod** (`*-uo-mg.bin`, dm, `mg34_mp`). Sighting in the open raises 160
  and takes the body prone (`eFlags` 0x40 from the next frame on); 36
  `EV_FIRE_WEAPON` (163) with `eFlags` 0x200 over the 3 s held under the
  sight, 50 to 100 ms apart, each with its `EV_BULLET_HIT` (178) on weapon
  26; 161 when the sight goes (live, VERIFIED). A prone stance key held
  before the sight is refused every cmd with `EV_STANCE_FORCE_STAND` (142)
  on mp_cassino and mp_carentan both (live, VERIFIED, 741 events in one
  run); the sight alone deploys.
- **Vehicle fire** (`*-uo-tank.bin`, `*-uo-jeep.bin`, `*-uo-overheat.bin`,
  tdm), on the vehicle (`eType` 12) (live, VERIFIED):

  | Gun | Event | Parm |
  |---|---|---|
  | tank main gun | 163 | 0 (weapon 42 `panzeriv_turret_mp`, `es.weapon`) |
  | tank coaxial MG | 164 | 0x9b (bit 7, weapon 27 `mg34_tank_mp`) |
  | tank gunner | 165 | 0xa0 (bit 7, 32 `mg42_turret_mp`) |
  | jeep gunner | 165 | 0x82 (bit 7, 2 `50cal_tank_mp`) |

  Every MG round carries bit 7 and none brings a bullet-hit temp entity, so
  the client traces them all. The shell explodes 50 ms after its 163 on its
  own entity, weapon 42, type 6, `eFlags` 0x8000.
- **Overheat** (`*-uo-overheat.bin`, the tank capture's crew with the gunner
  holding its trigger 6 s). 49 rounds of 165, 100 ms apart from 17350 ms,
  then `EV_OVERHEATING` (208) on the tank, parm 0, at 22150 and no round
  until the trigger's next press at 31350 (live, VERIFIED).
- **Turret** (`*-uo-turret.bin`, dm on mp_carentan, the mounted MG42 at
  (1712 1830 8), weapon 30 `mg42_bipod_stand_mp`, with
  `client-probes/probe_turret`'s `probe_pose 1`, so every hit is logged and
  lands no damage). Live, VERIFIED: 21 `EV_FIRE_WEAPON_MG42` (173) on the
  gun (`eType` 11) with parm 0x80 from 31750 ms, 50 ms apart, into the
  world; then 127 with parm 0, one per `PROBE hit` on the target, 83 of them
  with an `EV_BULLET_TRACER` (176, temp `eType` 192) in the same frame, parm
  30 (the weapon), `trBase` the muzzle and `origin2` the hit;
  `EV_OVERHEATING` (208) on the gun at 36750, 5 s into the fire; rounds
  again from 39350 to 41700. The trigger was still held through the gap
  (INFERRED, the probe's 10 s of fire). A mounted MG raises the bit as a
  vehicle's does (`turret_fire`, `game.mp.uo.i386.so` 0x5abb7: 0x80 when
  `Bullet_Fire` returned 0, VERIFIED (the instructions)), and it cools off with the
  trigger down, which the tank's gunner did not (live, VERIFIED, the
  overheat capture above).
- **Sound blend entities.** The tank carries `eType` 9 entities with
  `otherEntityNum` the tank, origin 0, `eventParm` and `es.scale` sound
  offsets from configstring 661 and the crossfade in `angles2[1]` (live,
  VERIFIED):
  - one from the spawn (17/18, `panzerIV_idle_low`/`_high`);
  - a second from the crew's boarding on, absent for some frames (19/20,
    `panzerIV_engine_low`/`_high`);
  - one per MG while it fires (71/71 `weap_mg42_loop` for the gunner, 69/69
    `weap_mg34_loop` for the coaxial), each gone 200 ms after its last round
    or the overheat.

  Section 16, "Sound blend entities", has what the cgame and engine do with
  them.
- **Re-encode.** All five `probe_uofx` pairs and the three vehicle pairs
  re-encode byte for byte. The flame pair's frame 523 (the follow landing)
  sends `delta_angles[1]` 0x3555 over a base of 0x3555, and the smoke pair's
  message 150 the grenade's `eFlags` behind a set zero flag as 24 zero bits:
  the server's ints differed above the field's width (VERIFIED, the gates;
  `docs/protocol-1.1.md`, "PlayerState delta").

### 19.7 What vcod does

- Events: the UO-only ids keep their numbers as `EV_UO_*` (`EV_FOREIGN |
  id`), and `EV_BULLET_HIT` and the projectile explodes join them; each
  plays as the table above (`fx::registry`, `audio::cues`). `GameEvent`
  carries the carrier's `eType` and `eFlags`. The impact table reads every
  `fx/*.csv`, the `vehicle` column included.
- The MG loop (`AudioSystem::step_fire_loops`), the flamethrower
  (`fx::flame`, retail's constants; stream chunks brake, sag and climb as
  19.3.2 has it, chunks clip bodies and the local player, residues climb
  and trace ahead, their flames drift and rise and trail no smoke, a
  residue dies off a gone face; trail flames and smoke off the trail
  steps, 19.3.3; the chain draw's merge, 19.3.5),
  `CameraShake` and `F`
  (`fx::sim`), UO's earthquake fields
  (`play::quake`).
- The HUD items above (`hud::uo`), the owner icon (19.4.1,
  `head_icon::owner_icon`). Decoded `pm_flags` keep sprinting,
  winded and overheated at 0x1000000, 0x2000000, 0x4000000 (`PMF_*_V22`).
- The captures gate the dispatch (`fx::registry`'s and `audio::cues`'
  `uo_capture_gates`, `AudioSystem`'s
  `the_uo_mg_capture_holds_one_fire_loop_through_the_burst`): each vehicle
  gun's flash on its tag, the artillery, tank and smoke rows, the cloud on
  the grenade's `g_body`, the barrage, pop, bipod and overheat aliases, one
  mg34 loop through the burst, no unknown event. A loaded weapon file with
  no `worldFlashEffect` (a grenade, binoculars) flashes nothing, as
  `CG_MuzzleFlash` spawns only a set handle (`cod11-events-and-fx.md` 5b).
- Sound blend entities (`audio::blend`, `AudioSystem::set_sound_blends`) as
  section 16 has them, every frame off the drawn snapshot pair, the voice on
  the blend entity placed on its vehicle's drawn origin; the pick weighs
  rows by `lod` on a UO connection (`AliasTable::pick_lod`).
  `the_uo_vehicle_captures_blend_the_engines_and_the_mg_loops` replays the
  three vehicle captures: one voice per blend entity with aliases, on its
  vehicle, the engines' volume and the jeep engine's pitch the stock rows'
  blend at `angles2[1]`, gone with the entity.
- Client-traced rounds (`fx::client_bullet`, `fx::registry::client_round`):
  - a hit becomes the `EV_UO_BULLET_HIT` the server would have sent (normal
    and reflection as byte dirs), resolved and played as one with its tracer
    off the seat's tag; a miss draws its tracer;
  - the trace is vcod's world (no static models, as `CM_BoxTrace`), the
    snapshot's brush models and collmaps placed where the newest snapshot
    has them (`SnapshotMovers::place`, before the events' traces) and its
    players' boxes; the second trace under 0x10000 stops on a vehicle's
    collmap and replaces the first when nearer;
  - heavy rounds' tracers take the `*lmg` cvars' defaults; a server's
    `EV_BULLET_TRACER` draws unrolled; every UO tracer takes the length gate
    and `sv_night`'s width;
  - gates: `the_uo_vehicle_captures_trace_the_mg_rounds_the_server_left`,
    `the_uo_turret_capture_traces_its_misses_and_draws_the_served_tracers`,
    and the cues gate the turret's overheat alias.
- An entering missile's or general entity's ring replays from 0, as
  `CG_ResetEntity` has it (`cod11-events-and-fx.md` 1, "An entity that
  enters the snapshot"). A tank shell that strikes within its first step is
  first sent exploded, `*-uo-tank.bin`'s second shell among them, and plays
  (`the_uo_tank_capture_shell_explodes_on_the_tank_row`).
- The shake's eye jitter (19.1.1), the objective pointers' vehicle
  reference (19.4.2) and the prone-blocked notice's reset on `EF_DEAD`
  (19.4.3).
- Not done: `sprint_breath_last` (no alias). No capture holds an explode on a vehicle,
  so the `vehicle` column and the server's 0x100000 rest on the decompiles
  (coduo-vehicles.md 14).

### 19.8 Capture recipe

`probe_uofx.gsc` precaches the flamethrower and the artillery binoculars,
hands the first player the weapon `probe_weapon` names (none: its own), a
second later switches it there, then raises the earthquake and the
`rewindFx`:

    COD_VERSION=uo PORT=30881 PROBE_SECS=100 tools/run_probe.sh client-probes/probe_uofx mp_cassino \
        +set probe_weapon flamethrower_mp
    vcod --game-dir <UO install> --mod-dir uo --net-probe 127.0.0.1:30881 \
        --probe-team spectator --probe-follow --save-snapshots --capture-tag uo-flame --probe-secs 50
    vcod --game-dir <UO install> --mod-dir uo --net-probe 127.0.0.1:30881 \
        --probe-team axis --probe-weapsel --capture-tag shooter --probe-secs 44

`--probe-weapsel` takes the server's `a` select and pulls the trigger from
15 s; discard the shooter's own fixture.

| Pair | Recipe |
|---|---|
| `*-uo-flame.bin` | the run above |
| `*-uo-quake.bin` | the same with no `probe_weapon` and `--save-combat` for the shooter, so its own kar98k: the earthquake and five kar98k hits |
| `*-uo-arty.bin`, `*-uo-smoke.bin`, `*-uo-mg.bin` | the commands below; `probe_uofx` hands a binoculars weapon over through the binocular slot with one round, the smoke grenade through its own slot |
| `*-uo-overheat.bin` | section 18's tank recipe with `--probe-vehicle overheat` for the gunner |
| `*-uo-turret.bin` | the turret commands below |
| `*-uo-bazooka.bin` | the flame recipe with `+set probe_weapon bazooka_mp`, port 31211, the spectator tagged `uo-bazooka` for 55 s and the `--probe-weapsel` shooter 3 s later for 48 s |
| `*-uo-bazooka-draw.bin` | the bazooka recipe on port 34531 with the server under gdb, which read the round's `gunrandom` pair and its direction's bits (cod11-combat.md 13.6.1); `the_bazooka_rocket_leaves_on_retails_bits` replays it |

Artillery, smoke and bipod:

    COD_VERSION=uo PORT=30941 PROBE_SECS=75 tools/run_probe.sh client-probes/probe_uofx mp_cassino \
        +set probe_weapon binoculars_artillery_mp   # smokegrenade_mp, mg34_mp
    vcod --game-dir <UO install> --mod-dir uo --net-probe 127.0.0.1:30941 \
        --probe-team spectator --probe-follow --save-snapshots --capture-tag uo-arty --probe-secs 55
    vcod --game-dir <UO install> --mod-dir uo --net-probe 127.0.0.1:30941 \
        --probe-team axis --probe-uo-weapon arty --probe-secs 48   # smoke, mg

The shooter starts 3 s after the spectator. `--probe-uo-weapon` takes the
`a` select; then `arty` sights 12 degrees down for 1.5 s and fires, `smoke`
holds the trigger a second and lets go 10 degrees up, `mg` sights 3 s, fires
3 s, holds the sight 2 s and lets go.

Turret:

    COD_VERSION=uo PORT=30961 PROBE_SECS=100 tools/run_probe.sh client-probes/probe_turret mp_carentan \
        +set probe_teleport 1 +set probe_pose 1
    vcod --game-dir <UO install> --mod-dir uo --net-probe 127.0.0.1:30961 \
        --probe-team spectator --probe-follow --save-snapshots --capture-tag uo-turret --probe-secs 65
    vcod ... --probe-team axis --probe-secs 60                   # 2 s later, the target
    vcod ... --save-turret --probe-turret-target-ms 9000 --capture-tag uo-turret --probe-secs 55

The gunner starts 3 s after the target; discard its own turret fixture.

Bazooka facts:

- `probe_uofx` precaches `bazooka_mp` only when asked; `dm` does not, and
  the server aborted on the handover without it (live, VERIFIED, one run).
- The capture holds one round on entity 158 as `eType` 4 for eight
  snapshots and its explode (185) on the same entity as `eType` 0 at +400
  ms (live, VERIFIED). It gates the missile's `projectileSound`
  (cod11-sound-system.md section 8).
- `uo_weapons_ab`'s `the_bazooka_rocket_flies_and_explodes_as_on_uo`
  replays the shooter on ours from retail's spot and view. The rocket's
  trajectory on every snapshot (`TR_LINEAR`, `trTime` 100 ms before the
  fire's snapshot, `trBase` the muzzle to the tenth, a whole-unit `trDelta`
  2797 to 2800 long, unchanged over the flight) and the explode's carrier
  (`eType` 0, weapon, type 2, `eFlags` 0x10000) match retail's. Each side's
  explode lies on its own line on the snapshot the flight reaches it, and
  retail's line meets our mp_cassino at retail's explode, on its surface 16
  (VERIFIED, capture and gate).
- The hip spread is a random draw, so the direction is each side's own:
  retail's went 0.45 degrees left and 0.9 up, the gate's 7.3 left and 1.4
  down (VERIFIED, the capture's and the gate's `trDelta`).

Other facts from these runs:

- `cargo run -p vcod-common --example event_dump -- 22
  net/gamestate-uo-flame.bin net/snapshots-uo-flame.bin` prints a pair's
  events.
- Without the `precacheItem`, which `dm` does not do, the retail server
  dumps core once the flamethrower comes out (VERIFIED, three runs); with
  it the run completes (VERIFIED).
- The artillery binoculars from the hip raise and fire nothing (live,
  VERIFIED: `EV_RAISE_WEAPON`, no fire event).

## 20. Server: vcod-server hosts UO (stage 1)

`vcod-server --game-dir <UO install> --mod-dir uo <map>` speaks protocol 22:
`server::install_protocol` picks it when `uo/pakuo*` paks are mounted, and
`--set protocol=22` forces it. One protocol per process, as with 1.5
(`cod15-protocol-diff.md` 13). Measured against the retail 1.51b server on
loopback (`COD_VERSION=uo tools/run_server.sh`, mp_cassino dm).

### 20.1 What the server writes as UO's

- **Queries and connect.** `getinfo` is 1.5's builder with `jps` and `tnk`
  after `timeoutsAllowed`; `getstatus` is 1.5's. Both replies, and the
  refusal of a protocol 1 or 6 connect
  (`EXE_SERVER_IS_DIFFERENT_VER\x151.51`), are byte for byte retail's on the
  same paks (VERIFIED, live,
  `protocol_22_answers_getinfo_and_refuses_as_uo_does`).
- **Cvars.** The table is 1.5's with UO's rows on top
  (`cvars::registry::REGISTRY_V22`, `tools/capture_cvars.py` against the
  retail server, VERIFIED): the identity rows, `fs_basegame uo`, the vehicle
  and tracer cvars, `sv_night`, `sv_obituary`, `bg_nofatigue`,
  `bg_lmg_yawcap`, `scr_allow_jeeps` and
  `scr_allow_tanks` (`S`, `L`, default 1). vcod adds `sv_master1..5`,
  `sv_master1` reading `master.cod.pm`, whose UO list is on port 20610;
  retail UO has no `sv_master*` cvar (section 25). The mirror adds `bg_lmg_yawcap` and
  `bg_nofatigue` to 1.5's set (VERIFIED, the gamestate's 155 and 156, both
  names in `game.mp.uo.i386.so`). `cg_hudcompassMaxRange` is a script's: the
  module does not hold the name, every stock gametype but the last `re.gsc`
  (`pakuo06`) calls `makeCvarServerInfo` on it, and `re`'s table has no such
  slot (VERIFIED, `mp_cassino-re-uo.txt`). Systeminfo adds `sv_allowDownload`, `sv_night` and
  `sv_obituary` to 1.5's rows (VERIFIED, configstring 1).
- **Configstrings.** The server's table is the protocol's own layout
  (`Cod1Wire::cs`, section 7): every allocator, the mirror, the vote, the
  match timeout and the hint strings index through it. The fixed slots
  12..21 moved up one: `setWind` has 12 (game.mp.uo 0x6ca27), `G_setfog`
  writes 13 (0x4a59a; `G_InitGame` clears it with `"0"`, 0x586cf),
  `SP_worldspawn` the start time 14, `G_InitGame` the winner 21 (VERIFIED (the instructions)). Configstring 7 is UO's 63 weapons (`defs::UO`, the gamestate's
  list, VERIFIED), configstring 8 34 hex digits for `bg_numItems` 134, and
  the five hint strings 1365..1369 are static as 1.1's two are (VERIFIED,
  gamestate). From 1370 on come the spawned vehicles' `useHintString`s in
  BSP order: mp_cassino's Sherman and Panzer IV, mp_foy's jeep, Horch,
  Panzer IV, Sherman and Flak 88 (VERIFIED, `gamestate-uo.bin` and
  `mp_foy-bas-uo.txt`; `coduo-vehicles.md` 10.2).
- **Items.** `bg_itemlist` is 128 weapon rows, then the two grenade ammo
  rows and the three health rows at 129..133 (section 12, VERIFIED).
  `RegisterItem` takes a UO weapon file's `pickupModel` between its
  `worldModel` and `projectileModel` (VERIFIED, the gamestate's 547/548),
  and its `attachModel` between `worldModel` and `pickupModel`: the
  flamethrower's `xmodel/c_ge_eqp_tank` sits at 528, between 527's
  `w_ge_prj_flamethrower_game` and 529's pickup (VERIFIED, mp_foy `bas`
  capture `mp_foy-bas-uo.txt`).
  The cgame's `BG_FillItems` (0x300103e0) gives a weapon's row its
  `pickupModel`, the `worldModel` where that is empty
  (0x3001041a..0x3001042f), and `CG_Item` (0x3001e680) draws the row's model
  (VERIFIED (the instructions)). Nine stock files name one: `dp28_mp`,
  `flamethrower_mp`, `mg30cal_mp`, `mg34_mp`, `smokegrenade_mp`, `sten_mp`,
  `sten_silenced_mp` and, the same as their `worldModel`, `svt40_mp` and
  `tt33_mp`; no 1.1, 1.5 or CoD2 file has the key, nor CoD4's field table
  (VERIFIED, the paks and the tables). vcod: `entities::item_model`.
- **Means of death.** `modNames` is UO's (section 12). The obituary sends
  `0x80 | mod` for 7, 8, 13, 15, 16, 17, 18, 20, 21 and 26, the weapon index
  otherwise (`obituary` 0x6a819, INFERRED (decompile)).
- **Wire numbering.** The server builds every entity and playerstate in
  1.1's numbering and maps it, an entity once a frame and a playerstate
  once a snapshot (`game::wire::entity_to_protocol`, `ps_to_protocol`;
  baselines too):
  `eFlags` one place down from 0x100 (`flags::eflags_v1_to_v22`), the event
  ids by section 8's table read backwards (`event_ids::event_v1_to_v22`,
  both bullet hits to 178, the explodes to 185 and 186), and an event
  entity's `eType` from 16. `pm_flags` maps in the writer, as on 1.5.
- **Playerstate.** `sprintSpeedScale` 1.6, `fatigueScale`, `lastSprintTime`
  and the sprinting and winded `pm_flags` come off the sim, which runs
  `MoveRules::Uo` for every client and bot; `gunfx`, gone in UO, is left
  out. A spawned axis kar98k player matches retail's capture on all 114
  fields except the spawn point and the anim restart toggle;
  `viewmodelIndex` matches only with the vehicles spawned
  (`playerstate_ab`, VERIFIED, `fixtures/playerstate/mp_cassino-dm-uo.txt`).
- **Scripts.** UO's stock `dm`, `tdm` and `sd` compile and run. A string
  indexes by character (`probe_string_index`, 1.1d and UO, VERIFIED;
  `_gameobjects::main` needs it). UO's own builtins are in
  `game::builtins::uo` (VERIFIED decompile for each address):

  | Builtin | Retail | vcod |
  |---|---|---|
  | `getFullClipAmmo` | 0x6782e | the weapon's `clipSize` |
  | `isValidPlayer` | 0x67176 | |
  | `distanceSquared` | 0x6b83d | |
  | `iPrintLnBold` | `g`, 0x66e86 and 0x489fd | |
  | `getWeaponSlotAmmo`, `getWeaponSlotClipAmmo` | 0x4838a, 0x486f3 | |
  | `attackButtonPressed` | | |
  | `isInVehicle` | | 1 while the player holds a seat |
  | `viewKick` | 0x6db55 | takes the frame's hits their feedback (below) |
  | `setContents` | 0x696b9 | |
  | `setTakeDamage` | 0x691d2 | writes the entity's `takedamage` (section 22) |
  | `setBounds` | | sets the link box and relinks |

  `weaponSlot` gains `satchel` and `binocular` (strings 0x9bc21, 0x9bc29,
  VERIFIED).
- **`viewKick(force, origin)`** sets `damage_blood` to
  `(force * ent->maxHealth + 50) / 100` and `damage_from` to the way from
  `origin`. The word is the entity's own (`ent+0x244`), and only a script's
  `.health =` writes it, on an entity without a client (`Scr_SetHealth`
  0x6e892, the store 0x6e8e5). VERIFIED (the instructions). On a player it is
  0, so the damage is 0 whatever the force: `P_DamageFeedback` returns, and
  the hits he took earlier in the frame go unfelt. CoD2 and CoD4 have the same
  code (cod2-gsc-diff.md 5.2.2, cod4-gsc.md 9.5).
  VERIFIED live, retail UO, `client-probes/probe_viewkick`, a player on
  mp_carentan at 100 health:

  | in one frame | `damageEvent` | `damageCount` | health |
  |---|---|---|---|
  | `viewKick(80, ..)`, also after `self.maxhealth = 100` | stays 0 | 0 | 100 |
  | `doDamage(20, ..)` | 1 | 20 | 80 |
  | `doDamage`, then `viewKick` | stays 1 | 20 | 80 |
  | `viewKick`, then `doDamage` | 2 | 20 | 80 |

  Stock multiplayer calls it: `_shellshock_gmi.gsc` runs
  `self viewkick(96, self.origin)` 150 ms into every shell shock, in all nine
  gametypes. A `radiusDamage` of 40 beside a player there leaves one
  `damageEvent`, the hit's, and `shellshockDuration` 2000. VERIFIED live. CoD2
  and 1.1 call it in single player only, CoD4 nowhere in its multiplayer zones.

  ```
  COD_VERSION=uo COD_DIR=<UO install> PORT=29020 SECS=70 PROBE_UNTIL='PROBE done' tools/run_probe.sh client-probes/probe_viewkick mp_carentan
  vcod --game-dir <UO install> --mod-dir uo --net-probe 127.0.0.1:29020 --save-snapshots --probe-secs 22 --probe-team allies --probe-uo-weapon direct --capture-tag k   # 8 s in
  ```

  vcod: `SimOp::ViewKick`, gate `modfunctions_ab`.
- **Anims.** UO's player anim indices follow two rules 1.1's tree never
  exercised (`player-model-anim-system.md`, "United Offensive's array").
  The server's torso anims under the kar98k match retail's
  (`playerstate_combat_ab`'s UO capture, VERIFIED).

### 20.2 Vehicles

`vcod-server` spawns, seats, drives, fires and damages UO's vehicles as
retail does: `coduo-vehicles.md` 10 to 14 carry the addresses, captures and
gates.

### 20.3 Measured

- `configstrings_ab`: the whole table against `gamestate-uo.bin`, start
  time included. UO's level clock starts at the server's uptime (3's `t`
  and 14 read 1810050 there), and the gate loads ours on that clock
  (`Server::start_clock_at`), `sv_serverid` included.
  - A fresh retail UO server's first level reads `sv_serverid` 16, in `rcon
    sv_serverid` and in a probe's gamestate, with no client and with one
    joined (VERIFIED, live, mp_cassino dm), as `SV_SpawnServer`'s `+0x10`
    gives (coduo_lnxded, the add after `Cvar_Set("mapname")`; INFERRED (decompile)).
  - The capture's 17 is that server's history before the probe joined: one
    spawn and one `map_restart` (`0x8088325`, low nibble up one; INFERRED (decompile)).
    That history is INFERRED, off the nibbles.
  - The gate restarts ours once on a clock 300 ms earlier, the three 100 ms
    settle frames the spawn runs before the restart can start its level, and
    the table then matches whole (VERIFIED, gate).
- `playerstate_ab`: above.
- `playerstate_combat_ab`'s UO capture, `mp_cassino-dm-combat-uo-stall.txt`:
  retail's `--save-combat --capture-tag uo-stall --probe-team axis` capture
  (kar98k: single shot, sustained fire, reload, crouched and prone shots;
  cmd-logged, local 1.51b) replayed on a protocol 22 server with retail's
  cmds frame for frame, as the 1.1 captures are (`cod11-combat.md` 1.13).
  The same five shots and, sample for sample, the same `weaponstate` runs,
  `weapAnim` and `torsoAnim` indices, torso toggle flips, `weaponDelay`
  peak, sight fraction, spread counter and view, with no tolerance and no
  gap (VERIFIED, gate). The `!cmds` line's `a=` and `m=` columns have its
  `advance` walk compared cmd for cmd too: it stalled three times (45, then
  90, 135 and 180), and `idle`'s first cmd turns back to the spawn's facing.
  A first take that stalled once (-135, turned to -90),
  `mp_cassino-dm-combat-uo.txt` in git at 3d5a0e8a4, passed whole as well
  (VERIFIED, gate).
- The server command stream of a join (team menu, weapon menu, the
  objective text and `cg_hudcompassMaxRange`) is retail's verbatim
  (VERIFIED, live, both probes' logs).
- `protocol_22_sprints_and_tires_on_the_wire`: a held sprint raises the
  sprint flag and drains `fatigueScale` on the wire.
- The vcod client (`--net-probe`, protocol 22) joins ours, answers
  `serverinfo_dm`, the team and weapon menus and spawns.

### 20.4 Not done (stage 1)

Open: what `coduo-vehicles.md` 14 leaves out (`iCompassTankInfo` stays 0,
as on stock retail, section 9), and a retail UO client against vcod-server
is a pending hand check. The rest of stage 1's list is in sections 21 and
22 and `coduo-movement.md` 11.

## 21. Server: UO's weapons on vcod-server

Addresses are `game.mp.uo.i386.so` file vaddrs (Ghidra's export sits
0x10000 higher) unless named. The gate is
`crates/server/tests/uo_weapons_ab.rs`: it runs `client-probes/probe_uofx`
(and `probe_turret`) as the gametype on a protocol 22 server, places the
shooter where the retail capture's stood, drives `--probe-uo-weapon`'s step
scripts at the probe client's 60 Hz cmd cadence and compares the events and
carriers against the section 19 captures.

### 21.1 Missiles

- **Bounce.** `G_BounceMissile` (0x5d6e5) reflects the velocity at the
  impact time and scales all of it by 0.4 (.rodata 0xa17a4), 0.1 (0xa17a0)
  in water or when `tr+0x20` holds 0x2000000 (`and` at 0x5d841) (VERIFIED (the instructions)). 1.1's keeps 0.75 along the surface and 0.3 off it
  (cod11-combat.md 12.4).
  - `tr+0x20` is the trace's `contents` (`G_RunMissile` reads the material
    bits 0x1f00000 off `tr+0x1c`, the surface flags), so 0x2000000 is
    `CONTENTS_BODY`: a frag off a player keeps a tenth (INFERRED).
  - Retail UO 1.51b, `mp_carentan-scriptmodel-prone-rest-uo-cmds.txt`: a frag
    that strikes a prone player's back moves under 3 units a frame after
    it, strikes him again 8 units lower and slides off him to the floor
    (VERIFIED, live). Taking 0.4 off a player throws the frag 50 units up,
    the trap `a_frag_strikes_a_prone_players_back_like_retail_on_uo` holds.
  - The only store of the constant 0x2000000 into an entity's `r.contents`
    (`+0x120`) is `G_SetClientContents`'s; a script model gets it only
    through `setContents(int)` (0x696b9; 1.1d and 1.5b have the method too),
    which stores the script's value (VERIFIED (the instructions)). Every
    `setContents` call in the stock `pakuo*` scripts passes 0 or 1
    (VERIFIED). So a script model takes the tenth only under a third-party
    script that gives it 0x2000000 (INFERRED, with the locational trace
    reporting the entity's contents for its DObj hit). vcod keys the soft
    bounce on the struck model's link contents (`PlacedModel::body`,
    `a_body_contents_model_bounces_a_uo_frag_softly`).
  - The rest test (normal z over 0.7, speed under 20), the 0.1 nudge and
    the 100 units/s event gate are 1.1's (INFERRED (decompile) and
    constants).
  - `G_MissileImpact` (0x5db67) bounces off a player that takes damage with
    no event when the missile's `damage` is 0, and gives a `flamebarrel`
    classname `EV_FLAMEBARREL_BOUNCE` (200) in place of 181 (VERIFIED (the instructions)).
  - With the 0.4 the smoke capture's two bounces land on retail's spots and
    frames, and the pop on retail's point (VERIFIED, the gate).
- **Clipmask.** `G_RunMissile` (0x5ee7d) traces every move with the entity's
  clipmask (`+0x1a0`), which `fire_grenade` (0x5f7ad), `fire_rocket`
  (0x5fc74) and `fire_artillery` (0x5ff4a) all set to 0x2802091 (VERIFIED (the instructions)), as 1.1d's and 1.5b's do (cod11-combat.md 11.1). The 0x2080
  kerb and floor brushes stop a UO missile: one of the strike capture's
  shells reports concrete (5) off a 0x2080 caulk brush's top side at (3229
  -2877 408) (VERIFIED, the capture against our collision). vcod's missiles
  trace with 0x2802091 on every protocol.
- **Explode.** `G_ExplodeMissile` (0x5e2b5) writes `projExplosionType`
  (weapon def +0x390, the 0xab540 enum) into `es.scale` (+0xdc), keeps 1.1's
  `eType` 0, `eFlags` 0x80 (1.1's 0x100) and downward-trace normal, centres
  the blast on the end of a trace 10 units up (mask 0x11) and ignores the
  missile itself. It spawns no concussion entity: `Concussive_fx` (0x5e221)
  has no caller (VERIFIED (the instructions)). vcod sends the type and skips the
  concussion under UO.
  - In water (`trap_PointContents` mask 0x20 at the origin) it traces with
    mask 0x20 from 500 above (.rodata 0xa17d0) to the downward trace's end,
    16 under (0xa17cc), and on a fraction under 1 (0xa17d4) sets the origin
    to the trace's end before the blast's lift trace, surface 20 (VERIFIED (the instructions) and constants). 1.1's has no such move (INFERRED (decompile),
    game.mp 0x53d6c; cod11-combat.md 13.2).
  - A frag whose fuse runs out on mp_harbor's floor at z -190.4, 70 under
    the water, goes out at z -119.875 on UO 1.51b and at -190 on 1.1d and
    1.5b (VERIFIED, live, `fixtures/missiles/mp_harbor-water-frag{,-15,-uo}.txt`).
    vcod ports it (`a_uo_explode_in_water_comes_up_to_the_surface`), and
    `missile_edge_ab`'s `a_frag_into_water_splashes` holds the explode's
    frame and origin to the three captures.
- **After the explode.** `G_ExplodeMissile` (0x5e2b5) sets `eType` 0, zeroes
  `r.contents` (`+0x120`) and sets `freeAfterEvent` (`+0x194`), and leaves
  `takedamage` (`+0x17d`), `health`, `think` and `nextthink` as they were
  (INFERRED (decompile)). The entity pass (0x59a35, unnamed in the export)
  frees an entity with `freeAfterEvent` once its event is 300 ms old and
  before that runs nothing for it: no `G_RunMissile`, no `G_RunThink`
  (INFERRED (decompile)). So a `G_GrenadeDie` from a blast inside those 300 ms
  only sets a `nextthink` that never runs, and a round passes the zero
  contents (INFERRED, control flow; the chain capture below shows no second
  explode).
- **Smoke.** `fire_grenade` (0x5f7ad) arms `G_ExplodeSmokeGrenade` (0x5eb72)
  for type 1: 185 with the normal of a trace 16 down, type 1 in `es.scale`,
  the surface type, then `G_FreeEntity` 15000 ms on, with `eType`, `eFlags`
  and the trajectory left alone (INFERRED (decompile)). The grenade keeps
  flying as a missile until the free. Ours rides `15000 - 50` ms of
  snapshots past the pop; retail's capture ends inside that (VERIFIED, the
  gate). `player_die` (0x4f972) drops a cook through the same
  `fire_grenade` (0x4fb6a, on `s.weapon`, behind the test of
  `grenadeTimeLeft` at 0x4fa83) (VERIFIED (the instructions)), so a dying
  thrower's smoke smokes and his satchel can be shot
  (`a_uo_death_drops_the_grenade_its_weapon_file_describes`).
- **Satchel.** `satchelcharge_mp` is a type-2 (`rocket`) grenade: 185 type
  2, radius 450, 500 to 20, `MOD_GRENADE_SPLASH` (VERIFIED, the file and
  `fire_grenade`'s +0x25c 4).
  - Its `takeDamage 1` and 6 s fuse (anything past 500 ms) give it a
    (-6,-6,0)..(6,6,6) box with contents 0x2000, `takedamage`, 1 health,
    `die` `G_GrenadeDie`, `eFlags` 0x10, the fuse saved at `+0x32c` and the
    think `G_GrenadeLeaveOwnerThink` 500 ms on, and links it (VERIFIED (the instructions)).
  - `G_GrenadeLeaveOwnerThink` (0x5f6b7) point-tests the origin against
    bodies (mask 0x2000000, no pass entity). While one holds it and the fuse
    is more than 100 ms off it runs again 100 ms on; otherwise it makes the
    grenade its own owner (`r.ownerNum`), relinks it and hands back the
    saved fuse with the explode (or smoke) think (INFERRED (decompile)).
    Until then its thrower's traces pass it and it passes him (INFERRED,
    Q3's `SV_ClipMoveToEntities` owner skip).
  - `G_GrenadeDie` (0x5f683) sets the think 100 ms on and clears
    `takedamage` (INFERRED (decompile)). A grenade shot while still in its
    leave-owner phase keeps its fuse (INFERRED, the think it leaves in
    place).
  - vcod links the box in the area tree (the blasts' candidates; other
    missiles stay out of the tree), stops rounds, turret rounds, strikes and
    swings on it (the impact surface 0), damages it from blasts, and runs
    the leave-owner think (`a_satchel_passes_its_thrower_until_he_steps_off`,
    `a_shot_satchel_blows_100_ms_on`,
    `a_round_stops_on_a_satchel_its_shooter_does_not_own`). The other
    missiles' every-frame links are unlinks, their `r.contents` being 0
    (cod11-combat.md 2.5, 14.7). The bounce sound is the client's (`cloth`,
    section 19).
- **Satchel shot off, satchel chain** (`client-probes/probe_satchelshot`,
  mp_cassino tdm,
  `fixtures/missiles/mp_cassino-satchel{shot,chain}-uo.txt` and
  `*-uo-satchel{shot,chain}.bin`). Two satchels thrown 2.4 s apart.
  - A sighted kar98k round into the second, 4.5 s after the first throw:
    `EV_BULLET_HIT` (178) on it, and its 185 (type 2, surface 21, `eFlags`
    0x90) on the snapshot 100 ms after the shot's. Its blast leaves the
    first satchel, 225 units off, alone (the thrower, 380 off, takes 31),
    and that one goes off on its own fuse, 6 s after its throw (VERIFIED,
    live).
  - With no shot and the second thrown 10 degrees over, 137 units from the
    first: the first goes off on its fuse, the second 100 ms later, and the
    first, inside the 300 ms its explode rides the wire when the second's
    blast reaches it, never goes off again (VERIFIED, live; two explodes in
    all, the thrower hit 48 then 193).
  - vcod matches both runs explode for explode, field for field and frame
    for frame (`uo_weapons_ab`'s `a_shot_satchel_goes_off_100_ms_on`,
    `a_satchel_blast_sets_off_the_next_and_none_goes_off_twice`). The shot
    satchel's rest moves a tenth of a unit with the client's cmd timing
    between two retail runs, so its explode origin is held to a unit. vcod
    keeps a gone-off missile out of the blast and round targets, and its
    pool never runs a think for one
    (`a_satchel_gone_off_never_goes_off_again`).
- **Satchel capture** (`*-uo-satchel.bin`, mp_cassino dm, `probe_weapon
  satchelcharge_mp`, which `probe_uofx` hands over through the `satchel`
  slot with one charge, shooter on `--probe-uo-weapon smoke`). Live,
  VERIFIED: `EV_PULLBACK_WEAPON` (162), `EV_FIRE_WEAPON_LASTSHOT` (166) and
  `EV_NOAMMO` (151) on weapon 48; three bounces (181) at +350, +700 and
  +1000 ms with parms 5, 17, 17 and `eFlags` 0x10; then 185 at +5950 on the
  satchel as `eType` 0, type 2, surface 17, `eFlags` 0x90, which kills the
  thrower (obituary parm 48, the weapon).
  - After the third bounce the thrower's ring carries
    `EV_REMOVE_WEAPON_ATTACHMENTS` (202) with parm 48 and a raise of weapon
    0 (live, VERIFIED). UO's putaway (0x448ee), in the branch for a weapon
    gone from under the player, raises 202 with the weapon going down where
    1.1's raises nothing (VERIFIED (the instructions)).
  - vcod's satchel bounces on the same spots, frames and surfaces, explodes
    on the same point and frame with the same type, flags and surface, and
    the thrower's ring carries the 202 with parm 48 on the same frame
    (VERIFIED, the gate).
  - Recipe: section 19's artillery lines with `+set probe_weapon
    satchelcharge_mp`, `--capture-tag uo-satchel` and `--probe-uo-weapon
    smoke`, port 31021 (run 75 s, spectator 55, shooter 48, 3 s apart).

#### 21.1.1 A rocket's direct hit

`fire_rocket` (0x5fc74) copies the weapon def's `damage` (+0x208) into the
rocket's `+0x248`, `explosionInnerDamage` (+0x37c), `explosionOuterDamage`
(+0x380) and `explosionRadius` (+0x378) into `+0x24c`, `+0x250` and
`+0x254`, and the means of death 5 and 6 into `+0x258` and `+0x25c`
(VERIFIED (the instructions)). The def offsets are the `.data` field table's
rows at 0xabb68 (`damage`), 0xabe80, 0xabe8c and 0xabe98 (VERIFIED).

`G_MissileImpact` (0x5db67) takes the def by `s.weapon` (`+0xcc`,
`BG_GetInfoForWeapon` at 0x5db90). Its direct-hit arm, with a non-zero
`+0x248` (0x5dd49) and a struck entity that takes damage, runs as follows
(VERIFIED (the instructions), 0x5dd56..0x5ded6):

- `VectorDistance` from `s.pos.trBase` (`+0x18`) to `r.currentOrigin`
  (`+0x13c`, the contact) at 0x5dd6b, stored as a float.
- `Damage_Falloff` (0x7a7f8, 21.3) of that distance, the float `damage`,
  the float `minDamagePercent` (+0x210), `damageInnerRadius` (+0x214) and
  `damageOuterRadius` (+0x218) at 0x5ddb3, stored as a float. With no def
  the float `damage` stands in.
- No `G_Damage` unless that float is above 0 (0x5ddc9).
- `G_Damage` (0x5ded6) with the float truncated under a 0xc00 control
  word (0x5de93..0x5dea8), `dflags` 0, means of death `+0x258`, the
  `BG_EvaluateTrajectoryDelta` velocity as the direction (z 1.0 when it is
  zero, 0x5de6f), and `r.currentOrigin` as the point (0x5deb2).
- `G_CheckHitTriggerDamage` (0x5df57) at the contact takes the whole
  `+0x248` (0x5df10), not the falloff.

The blast that follows rises 4 units off the face (21.1) and skips the
struck entity. 1.5b's `G_MissileImpact` (0x541f3) has no `Damage_Falloff`
call: it charges the whole `damage` (`G_Damage` at 0x5442c) (VERIFIED (the
instructions)).

The three launchers in `pakuo07` (`panzerschreck_mp`, `panzerfaust_mp`,
`bazooka_mp`) carry `damage` 1000, `minDamagePercent` 35,
`damageInnerRadius` 8000, `damageOuterRadius` 10000, `explosionRadius`
256, `explosionInnerDamage` 100 and `explosionOuterDamage` 10 (VERIFIED,
the files). 1.1's and 1.5's `panzerfaust_mp` carry an `explosionInnerDamage`
of 200 over the same 256 (VERIFIED, the files). So on UO the struck player
takes 1000 out to 8000 units and 350 past 10000, and the splash peaks at
100 at the blast: a rocket that strikes no player kills no player at full
health, and its neighbours 40 units off the struck one take about 74
(INFERRED, the arithmetic over these numbers).

vcod: `Explosion::flown` carries UO's `VectorDistance`, and the frame runs
`Falloff::of(def)` over it for the struck player or entity on UO, with the
contact as the point; the trigger walk keeps the whole damage.
`rocket_group_ab` fires each of the three into four players on
mp_cassino and holds the direct hit (1000, `MOD_PROJECTILE`, at the
contact) and every splash (cod11-combat.md 14.9) to these rules. Before,
ours handed the struck player the blast point 4 units off the face.

### 21.2 Artillery

- `FireWeapon` (0x7bd05) sends type 3 (`spotter`) to
  `Weapon_ArtilleryStrike_Fire` (0x7b758): `BG_Bullet_Endpos` 10000 out with
  the weapon's spread, a locational trace (mask 0x2802031). A miss or
  `SURF_SKY` gives the round back (`Add_Ammo(1)`); anything else calls
  `fire_artillery_barrage` (0x601fb) on the end point (INFERRED (decompile)).
  vcod's trace stops on live bodies and shootable grenades as a round's does
  (`a_strike_on_a_body_stops_at_the_body`).
- `PM_Weapon`'s spent-`clipOnly` take (0x35ce8) skips `weaponClass` 8, so
  the binoculars stay with no `EV_NOAMMO` (INFERRED (decompile); the capture's
  breakdown after the strike is on weapon 6).
- The barrage is an `eType` 0, `SVF_NOCLIENT` entity (classname `rocket`) at
  the strike point with first think 50 ms on, the first launch due at +250
  and the first incoming at +`projectileDelay` (6000), counted from the
  `level.time` the firing cmd ran under. It notifies its owner `artillery`
  with the point, which `_rank_gmi` waits on (INFERRED (decompile),
  `_rank_gmi.gsc` line 627).
- `G_BarrageThink` (0x5e7b5), every 50 ms (INFERRED (decompile); `irand`
  0x3f3a3 steps `holdrand`, the script's `randomInt` stream, map-cycle
  doc 4.8):
  - while launches are left and the next is due (strictly past),
    `EV_PROJECTILE_LAUNCH` (183) at the strike point, parm the explosion
    type, next = `(int)(0.5 * irand(spacingMin, spacingMax) + next)`;
  - while incomings are left and due, `EV_PROJECTILE_INCOMING` (184) at the
    strike plus `projectileRadius` times one `crandom` per axis along a
    random yaw's forward (z unchanged), next += `irand(300, 1800)`, and
    `fire_artillery` 1000 above it;
  - once both counts reach `projectileCount` (15) it frees itself on the
    next think.

  Measured: first launch at the fire's frame + 250, first incoming + 6000
  (VERIFIED, both sides of the gate).
- `fire_artillery` (0x5ff4a): `eType` 4, `eFlags` 0x8000, classname
  `rocket`, `SVF_NOCLIENT`, `groundEntityNum` 1022 (which keeps
  `G_RunMissile`'s fall test, 0x5ee7d, off it), `trType` 0 another 1000 up,
  `trDelta` (0, 0, -`projectileSpeed`), damage 2000, splash 300 to 10 over
  500, means of death 13 and 14 (`MOD_ARTILLERY`, `_SPLASH`), mask
  0x2802091. `G_DropArtillery` (0x5eabe), its think 1750 ms on, sets
  `trType` 5 with `trTime` one frame back, `svFlags` 0x88 and a 15 s
  `G_ExplodeMissile` fallback (VERIFIED (the instructions)). The shell falls about
  0.2 s: each explode sits 1750 to 2050 ms after its incoming on the same
  spot on both sides (VERIFIED, the gate).
- On contact, `G_MissileImpact`'s explode arm (INFERRED (decompile)): the hit
  entity, if it takes damage, takes `Damage_Falloff` of 2000 (the stock
  file's 100 `minDamagePercent` leaves it whole) as `MOD_ARTILLERY`; 185, or
  186 off a player or a body part, with the face's normal; `eType` 0,
  `eFlags` unchanged (0x8000), type 4, the face's surface type (20 in
  water), 0x100000 on a vehicle hit; the origin `SnapVectorTowards` the
  base; the splash from the end of a trace 4 off the face, skipping the hit
  entity, credited to the owner with the shell as inflictor. UO's `dm.gsc`
  (line 556) folds the splash into `MOD_ARTILLERY` for the obituary, so
  both sides send parm 141 (VERIFIED, the capture and ours).
- Surfaces: a trace reports the side it stopped on, not the brush's
  material (bsp-ibsp59-format.md, lump 3). With that and the clipmask
  above, our collision reads retail's surface at all 15 of the strike
  capture's explodes and under the satchel's three bounces and its explode
  (VERIFIED, the gate). There is no terrain at those spots, so no
  terrain-against-brush tie decides them.

### 21.3 Bullets and turrets

- `Bullet_Fire_Extended` (0x7a920) raises the world impact (178) only when
  the pass entity is the attacker, with the weapon (+0xcc) and the round's
  reflection as a byte dir in `es.scale` (+0xdc, `dir - 2 (dir.n) n`). A hit
  on a player draws `EV_BULLET_TRACER` (176) from the start with probability
  `g_tracerChanceLMG` for an `lmg`/`hmg`/`umg` `ammoType` (the 0xab50c enum,
  def +0x90), else `g_tracerChance`. The return is whether anything was
  raised (INFERRED (decompile)). vcod's player rounds carry the weapon and
  reflection (the bipod gate's 36 impacts).
- The tracer roll is per leg, inside `Bullet_Fire_Extended` after the
  trace. INFERRED (disassembly) of `game.mp.uo.i386.so`:
  - a hit whose surface has `SURF_NOIMPACT` (`surfaceFlags & 4`, 0x7ac3f)
    or whose entity has a client (`ent+0x160`, 0x7ac50; `ClientThink`
    reads `client` there, 0x41d3e) skips the world impact (0x7ac57) for
    0x7ad40,
    which rolls when the pass entity is the attacker (`param_1 ==
    param_2`) or the entity has a client (0x7ad40-0x7ad54);
  - a miss (fraction not under 1, 0x7aa76-0x7aa86) rolls only when the
    pass entity is the attacker (0x7ae38-0x7ae3e);
  - the roll is `rand()` over 2^31 (0x7adb7, 0x7aeb1; `.rodata` 0xa5f44)
    against `g_tracerChance`, or `g_tracerChanceLMG` for ammo types 3..5
    (`weaponDef+0x90`, 0x7ad85-0x7ad9d); the tracer starts at the leg's
    start (`param_3`, which the glass leg moves past the pane in place,
    0x7b00a-0x7b03a) and ends at the hit point or, on a miss, the end
    (0x7aef1-0x7af0f);
  - the glass recursion (0x7b074) keeps the pass entity, the body one
    (0x7b29f) passes the struck entity.
  INFERRED, off that control flow: a round through a body draws a tracer
  at each player it meets, none
  on its miss past the body, and one on a miss or a no-impact surface past
  glass. A world or model hit with an impact draws none. vcod rolled once a
  shot, for the first leg's player or model hit or miss, until 2026-11-13;
  `combat::Bullet::leg` now rolls on each leg as above
  (`a_uo_round_rolls_its_tracer_on_each_leg`).
- **Falloff.** Each leg's damage is `Damage_Falloff` (0x7a7f8) of the leg's
  length (`VectorDistance(start, endpos)`) off the weapon's
  `minDamagePercent`, `damageInnerRadius` and `damageOuterRadius` (def
  +0x210..0x218): whole up to the inner radius, `0.01 * minDamagePercent` of
  it past the outer, `0.01 * ((100 - min) * (1 - (d - inner) / (outer -
  inner)) + min)` between, truncated by an `fistp` under a 0xc00 control
  word (0x7b10b), with no `G_Damage` unless it is positive. A rifle round
  through a body goes on with `(int)(0.5f * damage)` of the leg's falloff
  damage (0x7b266), and its next leg falls off from the hit point (VERIFIED (the instructions), constants 0.01, 1, 100 at 0xa5ee8..0xa5ef0). The thompson's
  1000..5000 at 35% leaves 50 at 1000, 33 at 3000, 17 past 5000. vcod:
  `combat::Falloff` (1.1's whole damage and integer halving are the trap).
- A UO round's impact on a leg whose pass entity is not the shooter (past a
  body it went through) is not drawn (the `param_1 == param_2` test above);
  vcod-server takes the same test.
- `CanDamage` (0x503f8) traces its five probes under 0x802091 on both arms,
  where 1.1's took 0x2802091: no body shields a UO blast (VERIFIED (the instructions)). Vehicle hulls do (0x800000; coduo-vehicles.md 13).
- `CanDamage`'s arm for an entity with no client returns 1.0 before its
  probes when the blast is within `dist² < 1e-5` of the box midpoint
  (0x508b9..0x508d9, `.rodata 0x9fbbc`); 1.1d and 1.5b have no such test
  (VERIFIED (the instructions); cod11-combat.md 14.3, "UO's midpoint
  early-out").
- A turret round passes the gun (`turret_fire` 0x5aaa9 hands `Bullet_Fire`
  the gun as inflictor), so it never raises a world impact, and its
  `EV_FIRE_WEAPON_MG42` takes parm 0x80 when the round raised nothing
  (INFERRED (decompile); the capture's 21 rounds into the world carry 0x80 and
  no impact). On a player hit vcod rolls the tracer (the turret's `hmg`
  takes 0.7: the capture's 83 of 127).
- A turret round falls off like any other. VERIFIED, objdump: `turret_fire`
  stores `BG_GetInfoForWeapon` of the gun's weapon (0x5ab60) at `-0xc(%ebp)`,
  the `weaponParms` at `-0x48` plus 0x3c, and passes those parms to
  `Bullet_Fire` (0x5ab94); `Bullet_Fire_Extended` reads the falloff keys off
  parms +0x3c (0x7b0bc..0x7b0df) and calls `Damage_Falloff` (0x7b0f9) with
  no turret test. VERIFIED, `pakuo04.pk3`: every stock UO turret file
  (`mg42_bipod_*`, `mg42_turret_mp`, `PTRS41_Antitank_Rifle_mp`, the tank
  guns) carries 35, 8000, 10000, so only a round past 8000 units loses
  damage. vcod: `TurretDef::falloff`, handed to the round on UO only.
- **Aim.** The manned aim (0x5b950) clamps the view off the gun into the
  arcs with no 15-degree step and no `SetClientViewAngle`, and no UO turret
  path writes `viewlocked` (VERIFIED (the instructions); live in
  `fixtures/turret/mp_carentan-dm-turret-uo.txt`, `cod11-turrets.md` 14.3).
  vcod: `turret::AimRule` (1.1's step, snap and `viewlocked` 1 and 2 on a UO
  gun are the trap).
- **Heat.** A round adds `fireHeat` (rec +0x40; 0.02 on
  `mg42_bipod_stand_mp`). `turret_think` (0x5c1f2), every frame on every
  gun, sets the latch (rec +0x44), raises `EV_OVERHEATING` (208), notifies
  `overheating` and writes `es.animMovetype` 1 when the heat is 1 or more,
  clears the latch once it is 0.5 or less, then takes `cooldownRate` (0.01)
  off. The fire tick (0x5bb49) and the round (0x5aaa9) both refuse a latched
  gun (VERIFIED (the instructions)). `animMovetype` is never cleared (VERIFIED, the
  capture: 1 from the overheat to the end). The gate matches the capture's
  100 rounds before the overheat, the overheat 5000 ms after the first
  round, the first round after it and the mark (VERIFIED). The overheat tank
  capture's vehicle gunner is section 9's, not this path.

#### 21.3.1 The heat builtins

- `getTurretHeat()` (0x69aec) and `getTurretOverheating()` (0x69b60) are
  the last two generic entity methods (`dump_builtins.py`, rows 54 and
  55). Each takes `self`, compares its classname (`ent+0x184`) against two
  `scr_const` strings and raises `Can only call turret script functions on
  misc_mg42 or misc_turret` (0xa2fa0) on neither, then reads
  `pTurretInfo` (`ent+0x168`): the heat at +0x40 through `Scr_AddFloat`,
  the latch at +0x44 through `Scr_AddBool`. VERIFIED (the instructions,
  0x69b04..0x69b55 and 0x69b78..0x69bc9).
- The one stock caller is `maps/mp/_turret_gmi.gsc` (`pakuo` scripts,
  threaded by `_load::main` on every map): once a gun is `activated` it
  gives the gunner two hudelems at (501, 449) and (502, 450), and every
  0.1 s sets the bar's width to `(1 - heat) * 126`, at least 1, and its
  colour to `(1, 1 - heat, 1 - heat)`, red while overheating. VERIFIED (the
  script). The heat therefore reaches the client only as that hudelem;
  no playerstate or entity field carries it (section 21.3's
  `animMovetype` marks the first overheat only).
- VERIFIED, live (retail 1.51b, 2026-11-26,
  `client-probes/probe_turretheat` on mp_carentan with a `--save-turret`
  gunner and an axis target, recipe in
  `mp_carentan-dm-turret-heat-uo.txt`): the trigger held 201 frames reads
  0.02 on the first round's frame and 0.01 more each frame after (a
  round's 0.02 less the frame's `cooldownRate`), 1.01 at +4950 ms, then
  the latch at 1 with the heat 1, cooling 0.01 a frame to 0.49 with the
  latch still 1, the latch 0 and the next round on the frame after (0.5),
  and from the release 0.01 off a frame through `5.51343e-07` and
  `-0.00999945` to 0. The printed floats (`0.270001`) are f32 steps.
- vcod: `builtins::uo::get_turret_heat` and `get_turret_overheating` over
  `TurretRecord::heat` and `overheated`; the heat model is section 21.3's.
  `uo_weapons_ab`'s `the_mounted_mgs_heat_reads_as_on_uo` matches the
  capture's 301 lines, every printed digit, with ours holding the trigger
  as many frames as retail's heat rose. 1.1 and 1.5 do not compile these
  methods, so the probe is UO's alone.

#### 21.3.2 A manned gun's notifies

- `turret_use` (0x5c919) ends in `Scr_Notify(gun, activated, 1)` with its
  third argument, the activator, as the one argument, and
  `G_ClientStopUsingTurret` (0x5bcc8) in `Scr_Notify(gun, deactivated, 0)`
  (INFERRED (decompile)). A vehicle's `activated` has the seat ahead of the
  player (`coduo-vehicles.md` 11.1). `_turret_gmi.gsc` waits for both on
  every gun, `_flak_gmi.gsc` only on its `script_vehicle`.
- VERIFIED, live (retail 1.51b and its recorded demo, `tdm` on mp_carentan):
  a gunner who mounts at 91000 ms, fires from 92500 to 93500 and lets go at
  95000 is sent the bar at (502, 450) 128 by 4 from 91150, 126 by 5 from
  91250, 122 at 92650 and 99 at 93550, white turning red with it, both
  elements gone at 95100. vcod's 26 rows over the same script are the same in
  every field and ms.

#### 21.3.3 A flesh hit names the gun

- `finishPlayerDamage` copies the attacker's `s.weapon` (`+0xcc`) into both
  events of a `weaponType` 0 hit, 178 (0x478e0) and 179 or 180 (0x47993); 1.1's
  and 1.5's leave the field 0 (VERIFIED (the instructions)).
- The others' cgame takes 178's effect row and its sound off that weapon's
  `ammoType` (19.1), so a rifle hit sent with weapon 0 is an
  smg's to them (INFERRED (decompile), 0x30048e60). The victim's 179 and 180
  (0x30049060) read no weapon (INFERRED (decompile)).
- VERIFIED, films of 1.51's client on two recorded demos: two rifle hits with
  weapon 0 and with 20 show the victim the same pictures.
- A killcam that reaches back to a smoke grenade while it smoked starts its
  smoke anew in 1.51's client, and the cloud stands after it unless a later
  entity is sent under the grenade's number. VERIFIED, films of four recorded
  demos: off retail's server it stood when 16 script origins held the free
  numbers and not when the health of a dead player took number 177; off vcod's
  the same two outcomes, whatever weapon the hits named.

### 21.4 Flamethrower

- `weaponType gas` does nothing in `FireWeapon` (0x7bd05: types 0 to 3 have
  an arm, 4 falls through the `!= 4` error test; VERIFIED). A pulse deals no
  damage of its own; firing it as a bullet (3 with `MOD_PISTOL_BULLET` a
  pulse) is the trap `a_flamethrower_pulse_deals_no_bullet_damage` holds.
- `fdc <n>` (`Cmd_FlameDamageClient_f` 0x4ee2c) stores `n` and the time when
  it has exactly one argument, read through a 4-byte `trap_Argv` buffer (its
  first three characters) and `atoi`, and `0 <= n <= level+0x1e4`. Anything
  else prints `bad arg count` or `bad inflictor num` and keeps the last
  report (INFERRED (decompile)). `level+0x1e4` is `maxclients`, not
  `num_entities`: `G_InitGame` (0x586cf) copies `g_maxclients`'s integer
  there and `G_Spawn` counts entities at `level+0xc` (VERIFIED (the instructions)).
  So `fdc 1000` reads as 100, `fdc x` as 0, and `n == maxclients` passes
  (INFERRED, off the compare). `server::fdc_inflictor` reads it the same
  way; vcod checks `n` against `MAX_GENTITIES`, not the live count.
- A spawn ends the report: it is `gclient+0x4720` and `+0x4724` (0x4eeb6,
  0x4eed1), inside `ClientSpawn`'s memset of 0x4734 bytes (0x45062) and outside
  the 0x114 bytes at `+0x4504` it puts back. VERIFIED (the instructions).
- `G_CheckFlameDamage` (0x3f4d4) runs in `ClientEndFrame` (0x42f59) after
  the cursor hints: with `wbuttons` bit 1 in the client's last cmd and the
  report inside 3000 ms, the reporter takes the flamethrower's `damage` (2),
  four times over when `n` is someone else, from `n` with `MOD_FLAME` (25),
  point `n`'s origin (INFERRED (decompile)).
- The victim's cgame sends `fdc` at most every 2 s and raises bit 1 through
  trap 0x58 while its chunks reach it (section 19, "The flame report",
  INFERRED (disassembly)); vcod's client does the same. On the retail server a
  vcod victim burnt 8 a frame while the bit rode and not otherwise
  (VERIFIED, live, section 19's recipe); on vcod-server the same pair burns
  the same way.
- The burn lands after vcod's end-frame pass, so the victim's
  `P_DamageFeedback` runs again right after it, putting `damageEvent` and
  the pain on the burn's own snapshot as retail's `ClientEndFrame` order
  does (INFERRED (decompile), 0x42f59; the gate pins ours).
- `eFlags` 0x200 (1.1's 0x400) rides every fire while the trigger is held
  (the flame capture), which vcod's sim sets for any held trigger.

### 21.5 Not done

- A live run of a retail UO client burning on vcod-server.
- The bipod deploy's entity bit is not a gap: `BG_PlayerStateToEntityState`
  (game.mp.uo 0x2cd8b) ORs 0x100 (1.1's 0x200) into the entity's `eFlags`
  whenever `pm_flags` 0x20, the sight flag the deploy rides on, is set, as
  1.1's does with 0x200 (VERIFIED (the instructions), both modules). vcod's entity
  carries it (`a_uo_deploy_frame_carries_the_sight_bit_on_the_entity`); a
  ps event's carrier reads `ps.eFlags`, which never has it.

## 22. Server: UO's gametypes on vcod-server

`bas`, `ctf`, `dom` and `hq` run on vcod-server under protocol 22 with UO's
stock scripts. Addresses are `game.mp.uo.i386.so` file vaddrs (Ghidra's
export sits 0x10000 higher) unless named. Two gates, both with `COD_DIR` at
a UO install:

- `configstrings_ab`'s `the_configstring_tables_match_uo_s_gametypes`
  diffs the table after the load and 20 frames against
  `tests/fixtures/configstrings/<map>-<gametype>-uo.txt` (`--save-configstrings
  --capture-tag uo` beside `COD_VERSION=uo tools/run_server.sh <map> +set
  g_gametype <gt>`; mp_cassino for `ctf`, `dom`, `hq`, `re`, mp_foy for `bas`, the
  first stock maps whose arena lists them). The model, alias and effect
  blocks are retail's minus the vehicles' entries in retail's order; the
  shader and hint string blocks match once the vehicles' (`GMI_VEHICLE_*`,
  `fire_ready_shell`) are set aside. All five match (VERIFIED, the gate).
- `gametypes_ab`'s `uo_*` tests run `client-probes/probe_<gt>` as the
  gametype with two `--save-scripted` probes, allies then axis, and compare
  every view (commands, sounds, HUD, objectives, scoreboard, roster,
  objective models and the probe's log) against
  `tests/fixtures/gametypes/<map>-<gt>-<role>-uo.txt` (ports 31013-31015).
  Each probe moves every spawn onto a fixed spot per team (each team's first
  spawn point), so what one probe sees of the other is not the spawn
  script's random pick. A UO run drops objective entity numbers and model
  entity numbers, which the vehicles shift by about 40. `gametypes_ab` leaves
  no view out.

### 22.1 What each probe drives

- **ctf** (mp_cassino, 75 s; `probe_ctf` and its captures are in git at
  3d5a0e8a4, `probe_ctfend` of 22.2 plays the same pickup and capture). The first level ends in ctf's own match start:
  once both teams hold a weapon, `CheckMatchStart` calls `endRound("reset")`,
  a 15 s stopwatch (`setClock`) and `map_restart(true)` (INFERRED from the
  script; the restart itself VERIFIED, the capture's `n`). On the second
  level the allied player is set on `level.axis_flag.trigger`, 8 units up,
  and picks the flag up 50 ms later with the carrier status icon
  `hud@ctf_german.dds`. Set into the axis flag's `goal` trigger, he captures
  50 ms later: allies 1, his score 13, the rank 2 icon a frame after
  (VERIFIED, the retail log). The gate matched every view (VERIFIED).
- **dom** (mp_cassino, 75 s). The same restart. The allied player stood on
  `flag5_neutral` (trigger `*3`, `script_timer` 3) owns the flag 3.05 s
  later, allies 1, his score 3; the axis player on the same spot retakes it
  3.1 s later (VERIFIED, the retail log). The compass marker on the flag
  reads `objective_yellow` with the flag model's entity while capping, then
  the owner's colour (VERIFIED, the captures). The gate matches every view
  (VERIFIED).
- **hq** (mp_cassino, 110 s). No rounds and no restart (INFERRED from the
  script). Once both teams are in, one of the map's seven `hqradio` script
  models (the BSP's own; mp_cassino's level script spawns none, VERIFIED,
  the entity lump and the script) shows at a random pick 45 s into the
  level. The allied player on it captures it 10 s later and the axis player
  neutralizes it 8 s after he steps on, `HQ_SCORED_AXIS` 36 (VERIFIED, the
  retail log and captures). The radio is a random pick on both servers, so
  the gate drops objective origins and compares the radio models as a set;
  everything else matches (VERIFIED).
- **bas** (mp_foy, 80 s; `probe_bas` and its captures are in git at
  3d5a0e8a4, `probe_basend` of 22.2 breaches all three bases so). The same restart as ctf. The probe's
  `doDamage(30000, origin + (0,0,64), allied, allied, "MOD_GRENADE_SPLASH")`
  on the axis `hq` base (`gmi_base`, 24500 health) breaches it 50 ms later:
  health -5500, status `destroyed`, the attacker's score 8 (VERIFIED, the
  retail log). No tank is needed: the base takes any player's `MOD_GRENADE*`,
  `MOD_PROJECTILE*` or `MOD_ARTILLERY*` (INFERRED from bas.gsc 3954). The
  gate matched every view (22.5).

### 22.2 Round and map ends

Four more probes play each gametype to its end (ports 31111-31117) under the
same two `--save-scripted` clients; `gametypes_ab`'s `uo_*_end` tests compare
them the same way (`tests/fixtures/gametypes/<map>-<gt>end-<role>-uo.txt`).
Each probe sets its limit with `setCvar` ahead of the stock `main()`, so both
servers run the same limits, and logs `PROBE done` on the level
`exitLevel(false)` falls back to (a `probe_ended` cvar, which outlives the
restart). The recipe is the header of each fixture; `--probe-secs` 75, 100,
180 and 175.

- **ctf** (`probe_ctfend`, mp_cassino, `scr_ctf_scorelimit 1`). The allied
  player takes the axis flag and `suicide()`s 1 s later: the flag stays where
  he died and `flag_timeout` returns it 20.05 s later,
  `GMI_CTF_AXIS_FLAG_TIMEOUT_RETURNING` (VERIFIED, the log's 30500 and 50550,
  and the capture). He takes it again and captures: allies 1, the score
  limit, so `checkScoreLimit` ends the map in the same frame (`PROBE
  captured` and `PROBE intermission` both at 52650), with
  `GMI_CTF_ALLIEDMISSIONACCOMPLISHED`, `MP_announcer_allies_win` and
  `us_victory`. Both clients read `pm_type` 5 until `exitLevel(false)` 10 s
  later (VERIFIED, the log and captures).
- **dom** (`probe_domend`, mp_cassino, `scr_dom_roundlimit 1`). The allied
  player holds flag1 to flag5 in turn (3.05, 5.05, 7.05, 5.05 and 3.05 s,
  each trigger's `script_timer` plus a frame): allies 1 to 5. Then
  `Flag_AllCapturedThink`'s half-second poll ends the round with
  `scr_dom_domination_points` (2) on top, allies 7, 0.3 s after the fifth
  flag; `endRound` waits `scr_dom_endrounddelay` (10 s), the round limit
  ends the map, intermission, `exitLevel(false)` (VERIFIED, the log's times
  and state lines, `d 6 5` then `d 6 7`). Each capture plays
  `us_area_secured` through `playLocalAnnouncerSound`, `S` on the wire
  (VERIFIED, the captures).
- **hq** (`probe_hqend`, mp_cassino, `scr_hq_scorelimit 90`). The allied
  player captures the first radio and goes home. Each reinforcement wave
  ends with `HQ_SCORED_ALLIES` 45, `d 6 45` 46 s after the capture and `d 6
  90` 46 s after that (45 counted down plus the timer's 1 s wait),
  `hq_score` each time, and `hq_points_players` gives the holder 3 a wave
  (VERIFIED, the captures and state lines). The second wave reaches the
  limit: intermission about 1 s later, `exitLevel(false)` 10 s on
  (VERIFIED).
- **bas** (`probe_basend`, mp_foy, `scr_bas_bombtime 20`,
  `scr_bas_roundlimit 1`). `doDamage` breaches the three axis bases. The
  allied player stands by the hq base's bomb, turned to it, and holds use:
  the `trigger_lookat` fires off his aim, `bas_planted` after the 15 s plant
  with `us_bomb_planted`. The axis player holds use there through the 10 s
  defuse, `bas_defused` and `ge_bomb_diffused`. The allied player plants it
  again, then the ammo and fuel bases' bombs; each blast 20 s after its
  plant is `bas_destroyed`, +1 allied team score in `BaseAssault_KillBase`,
  and the third ends the round (`GMI_DOM_ALLIEDMISSIONACCOMPLISHED`,
  `us_victory`), the round limit the map (VERIFIED, the log and captures).
  The probe finds a spot on rings around each bomb with `bulletTrace` and
  `isOnGround`; both servers pick the same ones and log every rejected try
  (VERIFIED, `PROBE off`).

Every ending falls back the same way: `exitLevel(false)` queues
`map_rotate`, the empty rotation forces `map_restart` without `pers[]`, and
the burst before `B` carries every configstring the incoming level wrote to
a new value: `d 14 <level start>`, `d 6 0` (the outgoing `ExitLevel` zeroed
the scores in the game, not the configstring, and the new level's
`setTeamScore("allies", 0)` changes it), `d 3` (the ambient) (VERIFIED,
every `*end*-uo.txt` capture at the `B`). Their order is `G_InitGame`'s, the
gametype's and the level script's writes (INFERRED). vcod's restart sends
the same burst in write order (cod11-map-cycle.md 4.5; 22.5 below).

Four more probes (ports 32531-32539), the same two clients and
`gametypes_ab` tests (`uo_*_time*`, `uo_team_deathmatch_*`), cover the clock
ends, the defender's return and a rotation to another map:

- **ctf** (`probe_ctftime`, mp_cassino, `scr_ctf_roundlength 0.5`,
  `scr_ctf_timelimit 0.5`, no score or round limit). The allied player takes
  the axis flag, facing yaw 0 where the probe placed him, and `suicide()`s:
  `drop_flag`'s `getPlant`
  puts it 11 units ahead, at (4974, -1987, -7.88). The axis player
  `setOrigin`s onto it and `ctf_think`'s own-team branch returns it one
  frame later: `A;...;axis;...;ctf_returned`,
  `GMI_CTF_PLAYER_RETURNED_FLAG_AXIS` and the returned sound, no
  `TIMEOUT_RETURNING` (VERIFIED, the log's 16600 and 16650, and the
  captures). The round clock runs out 30 s into the level:
  `GMI_CTF_TIMEEXPIRED`, `endRound("draw")`; after the 10 s end-round delay
  `game["timepassed"]` reads 0.77 and `checkTimeLimit` ends the map
  (`MPSCRIPT_TIME_LIMIT_REACHED`, `MPSCRIPT_THE_GAME_IS_A_TIE`,
  intermission). The probe's own `setCvar("sv_mapRotation", "gametype
  probe_ctftime map mp_foy")` is what `exitLevel(false)` rotates through: a
  gamestate for mp_foy with serverId 33, and `g_gametype` still the probe
  (VERIFIED, the log's `PROBE done mp_foy probe_ctftime` and the
  `!gamestate` line; cod11-map-cycle.md 5.2). `map_rotate` reads the
  script's cvars; a rotation that ignores them restarts mp_cassino.
- **tdm** (`probe_tdmend`, mp_cassino, `scr_tdm_timelimit 0.5`,
  `scr_tdm_scorelimit 2`). The allied player kills the axis player with
  `finishPlayerDamage`: allies 1, under the limit. The victim's killcam runs
  (2 s dying, `archivetime` 9), and he respawns only on a use press after it
  (`waitRespawnButton`; the probe taps use 10 s after the kill).
  `startGame`'s `checkTimeLimit` ends the map at 30100 ms of level time
  (VERIFIED, the log and captures).
- **hq** (`probe_hqtime`, mp_cassino, `scr_hq_timelimit 0.5`). Nobody takes
  the radio; the time limit ends the map at 30100. The restarted level shows
  a different radio, (1903, -1314, 168) where the first showed (658, -1782,
  0) (VERIFIED, the captures' objective slot 0). The draws do not carry:
  `G_InitGame` reseeds `hq_randomize_radioarray`'s `randomInt` from the wall
  clock at every load, a restart included (VERIFIED, cod11-map-cycle.md
  4.8). vcod steps a level seed per load (`Server::with_seed`); seeding
  every level alike shows the first radio again. `gametypes_ab` replays
  retail's spawn picks off the captures (cod11-map-cycle.md 4.8) and drops
  every hq radio's origin, as for the first level's random pick.
- **bas** (`probe_bastime`, mp_foy, `scr_bas_roundlength 0.5`,
  `scr_bas_roundlimit 1`, `scr_bas_startrounddelay 5`). Nobody breaches; the
  round clock runs out with three bases a side: `GMI_DOM_TIMEEXPIRED`,
  `endRound("draw")`, then `MPSCRIPT_ROUND_LIMIT_REACHED` and the map end at
  53650 (VERIFIED, the log and captures).

All four match on vcod-server.

A held view that "drifted to yaw -90" before the suicide (2026-10-17's
capture, `PROBE facing 16400 (0.00, -90.00, 0.00)`; one earlier run read
180) was the probe's own placement, on retail and on ours alike. ctf's
match-start `map_restart` spawns both players in the restarted level's
first frame, before `place_players` has threaded `place_on_spawn`, so that
`waittill("spawned")` missed the spawn: no `PROBE placed` follows the
`RestartGame:` line, and the attacker stood at the spawn point the script
drew, `mp_uo_spawn_allies` at (-456, 772, 280) with `angles` "0 270 0"
(the capture's origin (-456, 772, 272), VERIFIED, the BSP and the 2026-10-17
log and capture). 180 is another allied point's facing. Nothing turned the
view. The probe now places a player already playing when its watcher
starts; the 2026-11-13 recapture reads `PROBE facing 15600 (0.00, 0.00,
0.00)` with no `setPlayerAngles` before the suicide, and the drop lands
where it did (VERIFIED, `mp_cassino-ctftime-log-uo.txt`).

One more on mp_cassino (`probe_tdmskip`, `scr_tdm_timelimit 2`,
`scr_tdm_scorelimit 0`, the same two clients,
`gametypes_ab`'s `uo_team_deathmatch_do_damage_and_killcam_skip_match_retail`)
wraps tdm's damage and killed callbacks to log what the engine hands them,
and measures `doDamage` on a client and the killcam skipped by use:

- **`doDamage` on a client.** `doDamage` (0x68e67) normalizes the
  direction from `source` to the entity's `r.currentOrigin` (the client's
  `ps.origin`) and passes NULL when its length is 0 (the `VectorNormalize`
  at 0x68f54), takes the attacker (NULL when absent) and the inflictor (the
  attacker when absent), rounds the damage through `fistp` under a 0xc00
  control word (0x69000..0x6900b: truncated), and calls `G_Damage`. For a
  client `G_Damage` (0x4fedb) goes straight to `G_DamageClient` (0x4fd4b),
  which skips the world substitution the generic arm makes: it returns
  without `takedamage` (+0x17d), with client +0x461c or +0x4620 set, or
  unless client +0x4520 is 2, then calls `Scr_PlayerDamage` (0x6eef5) with
  the damage times `g_fHitLocDamageMult[0]`, the weapon at the inflictor's
  +0xcc (`s.weapon`; the attacker's with no inflictor, 0 with neither) and
  `GScr_AddEntity`/`GScr_AddVector` (0x6e92d, 0x6e8fd), which push
  `undefined` for NULL (INFERRED (decompile)). +0x461c and +0x4620 are the
  flags the `GAME_NOCLIPON` and `GAME_UFOON` toggles flip, and +0x4520 is
  `pers.connected` (INFERRED, the toggles' strings and the score sort's
  compare of it against 1). Live: the callback reads
  `inf=0 att=0 dmg=30 fl=0 mod=MOD_UNKNOWN w=m1carbine_mp loc=none` for
  `doDamage(30, src, attacker)`; `inf=undef att=undef w=none dir=undef` for
  `doDamage(10.6, self.origin)` (10 damage); the given inflictor and
  `w=kar98k_mp` (the inflictor's weapon: the axis player holds the kar98k,
  the attacker the m1carbine) for
  `doDamage(5, src, attacker, defender, "MOD_PISTOL_BULLET")`. A lethal
  one runs `Callback_PlayerKilled` inside `finishPlayerDamage`, the
  obituary and `K;` line naming the attacker; with no attacker
  `player_die` hands the killed callback the world (1022) for both, and
  tdm's world arm takes a point off the victim's score and gives no
  killcam (VERIFIED, the log). A dead or killcam target never reaches the
  callback (no `PROBE damage` line at 11850 or 14350; VERIFIED, the log).
  The cause is `takedamage` off for a client not playing, as 1.1's
  `ClientEndFrame` leaves it (INFERRED). Stock UO tdm's world arm reads
  `level.teamkill_penalty`, which nothing sets: a script runtime error at
  `developer 1`, which the probe sidesteps by setting it (VERIFIED, the log
  and its first run's console).
- **The killcam skipped by use.** UO's `tdm.gsc` `killcam` is 1.1's and
  1.5's line for line (`waitSkipKillcamButton` waits a release, then a
  press, and notifies `end_killcam`; VERIFIED, `pakuo` against `pak5` and
  `pakb`). A tap 3.5 s into the replay ends it, and the victim is playing
  at a spawn on the next snapshot, no dead frame between (the defender
  capture's 16000 to 16900), as on 1.1 (`cod11-spectator-follow.md` 12.7):
  `respawn`'s `waitRespawnButton` read the same press (VERIFIED, the
  captures and log).

vcod's player arm handed the callback the world for a missing attacker and
a zero vector for a source on the body; it now passes `undefined` for both,
as `G_DamageClient` does (`vehicle::g_damage`). The rest matched.

One more (port 32711, the same clients, `gametypes_ab`'s
`uo_domination_round_clock_and_time_limit_match_retail`):

- **dom** (`probe_domtime`, mp_cassino, `scr_dom_roundlength 0.5`,
  `scr_dom_timelimit 0.5`, no score or round limit,
  `scr_dom_startrounddelay 5`). The first level ends in dom's match-start
  `map_restart(true)` (`n`). On the second, `startRound` runs at 13300 and
  draws the round clock (`setTimer`, the timer element at 56,365 on the
  wire). The allied player holds flag1 (`dom_captured`, allies 1, his score
  3, 18350) and goes home. The clock runs out 30 s on: `GMI_DOM_TIMEEXPIRED`,
  and `startRound`'s flag count (1 to 0) gives the round to allies,
  `GMI_DOM_ALLIEDMISSIONACCOMPLISHED`, `ended=1` at 42350. After
  `scr_dom_endrounddelay`'s 10 s, `endRound` logs `W;allies`,
  `game["timepassed"]` reads 0.783333 (47 s since `startGame` over 60) and
  `checkTimeLimit`, no longer held off by `level.roundstarted`, ends the
  map: `MPSCRIPT_TIME_LIMIT_REACHED`, intermission at 52350,
  `exitLevel(false)` 10 s on, `B`. The restarted level opens with dom's
  match-start restart again; its own round clock expires to a draw
  (VERIFIED, the log and captures). No team point is scored for the round:
  dom's team score is the flag count (`d 6 1`, then `d 6 0` at the
  restart). vcod-server matches.

### 22.3 Battle rank

`_rank_gmi` (`pakuo01.pk3`) is UO's battle rank, shared by the stock
gametypes. `client-probes/probe_tdmrank` runs stock `tdm` on mp_cassino
(retail port 28977) with `scr_rank_ppr 2`, `scr_killcam 0`,
`scr_forcerespawn 1`, `scr_artillery_first_interval 3` and a 1.5 min time
limit, beside the two `--save-scripted` probes. The allied player kills the
axis player twice per rank with `finishPlayerDamage`, the axis player then
kills him, and the probe logs his weapon slots after each respawn. The
captures are `tests/fixtures/gametypes/mp_cassino-tdmrank-*-uo.txt`;
`gametypes_ab`'s `uo_battle_rank_climb_loadouts_and_map_end_reset_match_retail`
compares every view. Ranks below are the icons' 1..5, `pers["rank"]` 0..4.

- **Thresholds.** `DetermineBattleRank` reads `self.score` against
  `scr_rank_ppr` (default 10) times 1..4: rank 2 at 10 points, 3 at 20, 4 at
  30, 5 at 40 (VERIFIED, `_rank_gmi.gsc` `InitializeBattleRank`). Under
  `ppr` 2 the capture promotes at scores 2, 4, 6 and 8 (VERIFIED, the log's
  `PROBE rank alive at` lines). `scr_forcerank` overrides it (VERIFIED, the
  script; not captured).
- **When it changes.** A spawn writes the rank off the score before the
  loadout (`tdm.gsc` `spawnPlayer`) (VERIFIED, the script). A living
  player's rank moves in `CheckPlayersForRankChanges`, which
  `updateGametypeCvars` runs once a second (VERIFIED, the script). A
  promotion sends `s` `mp_promotion`, `f "GMI_RANK_PROMOTION"` and
  `f "GMI_RANK_<n>_MESSAGE"` for the new rank n (2..5); the status icon
  (`hud@us_rank<n>`), the head icon (`headicon@us_rank<n>`) and the HUD
  rank icon at 119,405 (26x32, alpha 0.7) change in the same check
  (VERIFIED, the attacker capture). A death keeps the rank: each respawn
  reads the rank it died with (VERIFIED, the log's `PROBE rank spawned at`
  lines).
- **Demotion.** The probe drops the living rank-5 player's score from 8 to
  5: `s` `mp_demotion`, `f "GMI_RANK_DEMOTION"`, no rank message, and the
  icons back to rank 3 (VERIFIED, the capture and the log's
  `PROBE rank demoted`). A dead player is never checked, so a suicide
  across a threshold demotes silently at the respawn (INFERRED, the
  script's `isalive` test).
- **Loadout** (allied m1carbine, clip 15; colt, clip 7), reserve + clip
  (VERIFIED, the log's `PROBE loadout` lines):

  | Rank | m1carbine | colt | frags | smoke | satchel | binocular slot |
  |---|---|---|---|---|---|---|
  | 1 | 60+15 | 7+7 | 1 | 1 | none | none |
  | 2 | 60+15 | 14+7 | 2 | 1 | none | none |
  | 3 | 75+15 | 14+7 | 2 | 2 | none | `binoculars_mp`, 0 rounds |
  | 4 | 75+15 | 21+7 | 2 | 2 | 1 | `binoculars_mp`, 0 rounds |
  | 5 | 90+15 | 21+7 | 3 | 2 | 1 | `binoculars_artillery_mp`, 0 rounds |

  The axis rank-1 loadout is a kar98k 25+5, a luger 8+8, one
  `stielhandgranate_mp` and one smoke (VERIFIED, the log). The binoculars
  need `level.allow_binoculars`, the artillery pair `level.allow_artillery`
  (VERIFIED, the script).
- **Artillery round.** `scr_artillery_first_interval` (3 s here, default
  45) after the rank-5 spawn the binocular clip reads 1, with
  `c "GMI_RANK_ARTILLERY_IN_PLACE" 2`, `s` `us_arty_gtg` and
  `hud@fire_ready_shell.dds` at 160,455 (VERIFIED, the capture and the
  log). The next comes `scr_artillery_interval` plus up to
  `scr_artillery_interval_range` seconds after a strike (VERIFIED, the
  script; not captured).
- **Reset.** `tdm`'s `exitLevel(false)` zeroes each client's score
  (`ExitLevel` above), so the restarted level spawns the rank-5 player at
  rank 1 with the rank-1 loadout (VERIFIED, the log's `PROBE rank after
  map end`). `ctf` and `dom` also zero `pers["score"]` and call
  `ResetPlayerRank` at their match start (VERIFIED, `ctf.gsc` 1946-1957,
  `dom.gsc` 2631-2642; not captured).
- **Team icons.** Both teams wear the American icons: `_rank_gmi` sets only
  `br_*icons_allies_*`, its axis precaches are commented out, and
  `pakuo00.pk3` ships only `us_rank1..5` (VERIFIED, the script and the
  pak). The axis probe sees the allied player's head icon climb
  `headicon@us_rank1..5` with `headiconteam` allies (VERIFIED, the defender
  capture).
- **Sound configstrings.** `mp_promotion`, `us_arty_gtg` and
  `mp_demotion` are registered when first played (`d 735`, `d 736`,
  `d 737`) (VERIFIED, the capture).
- **`setWeaponSlotWeapon` gives no rounds.** UO's method (0x480f9) takes
  the slot's weapon (`BG_TakePlayerWeapon`, 0x4830a), gives the new one
  (`BG_GivePlayerWeapon`, 0x48349), copies the slot bytes at
  `ps+0x545`/`+0x546` and returns (0x48389); `BG_GivePlayerWeapon` (0x31d30)
  sets the weapon bits and slot bytes only. 1.1's (0x43df4) and 1.5's
  (0x3f93d) call the same two and no ammo setter (VERIFIED (the instructions) of
  all three modules). The clip and reserve stay what the weapon's indices
  held, empty after a spawn's `memset`. vcod filled the clip and
  `startAmmo`, which gave rank 3's binoculars 10 rounds against retail's
  0; it now gives none on CoD1. vcod-server matches every view.

### 22.4 Engine facts the gametypes reach

- **Model entities send `xmodel`.** UO's `G_DObjUpdate` (0x77df9) writes the
  model index into `s.xmodel` (entity +0x90) for `eType` 0, 8, 11, 12, 13
  and 14; 1.1's (0x66054) writes `s.index` (+0x8c) for 0, 8 and 11
  (VERIFIED (the instructions)). Retail UO's script models carry `index` 0 and the
  model in `xmodel` (VERIFIED, every `ctf`/`hq` capture). vcod's server
  moves a non-brush script mover's or turret's model there under protocol
  22 (`wire::entity_to_protocol`), and the client and the scripted capture
  read it there; a brush model keeps its inline number in `index`.
- **`setShader` takes texture coordinates.** UO's (0x52779) takes 1, 3 or 5
  arguments, the last two floats stored at hudelem +0x70/+0x74 (1.0 when
  absent, .rodata 0x9ff3c), which go out as `SCOORD`/`TCOORD`; owner and
  team moved to +0x7c/+0x80 (`HudElem_Alloc` 0x51a1c) (INFERRED (decompile)).
  dom's capping icon passes five.
  - What the client does with them. VERIFIED (the instructions),
    `uo_cgame_mp_x86.dll` 0x3002a1d0, the draw of a type 3 element: both at
    1.0 (compared as bits, 0x3002a272..0x3002a284) draw the whole picture
    (0x3001caa0). Any other pair draws the picture from (0, 0) to (s, t)
    stretched over the element's box (0x3001cb00), with s below 0 from
    (-s, 0) to (0, t), mirrored. 0 has no meaning of its own: s and t 0
    draw the one texel in the corner.
  - VERIFIED (the instructions): the box's width and height (0x30029920,
    0x30029980) follow `scaleOverTime`, s and t do not, so a scaling box
    stretches a fixed part of the picture. A clock (types 8 and 9,
    0x3002a000) never reads them.
  - INFERRED, a slip: the branch with coordinates pushes the record's y
    (`[esi+4]`, 0x3002a2da), not the one corrected for the font's height
    (`[esp+0xc]`), so an element shorter than its font and aligned to its
    middle or bottom sits off by the difference. The two stock MP elements
    with coordinates, dom's icon and the MG's heat bar back (`1.0, 0.20`,
    `_turret_gmi.gsc`), are aligned to the top. vcod keeps the corrected y.
  - VERIFIED, retail UO on a demo of mp_foy: a flag being taken shows the
    upper part of the new flag at its true size.
  - vcod: `hudelem::shader_uvs`. Both at 0 draw the whole picture, as 1.1
    and 1.5 send neither.
- **`setClock`/`setClockUp`** (UO 0x52c95/0x52cca, 1.1 0x4c644/0x4c664,
  shared body UO 0x529c5): three or five arguments, both times rounded up to
  ms, `time` above zero except for `setClockUp`, `duration` above zero, the
  shader indexed as `setShader` does, a negative size refused; type 8 or 9,
  `time` = `level.time` + time at +0x5c, `duration` at +0x60 (VERIFIED (the instructions)). `_util_mp_gmi::InitClock` and bas's bomb stopwatch draw one.
- **Small builtins** (INFERRED (decompile), each):
  - `playLocalAnnouncerSound(alias)` (0x494d8) sends `S <alias index>` to
    that player (format at .rodata 0x9e432);
  - `rewindFx(ent, s)` (0x6c620) sends `F <s * 1000>` to the entity's client
    (.rodata 0xa3b60);
  - `getStance()` (0x68590) answers `prone` under `pm_flags` 1, else
    `crouch` under 2, else `stand`;
  - `detach(model[, tag])` (0x67cb0, `G_EntDetach` 0x7818a) drops the first
    attachment on the tag whose model matches without case and shifts the
    rest down with their ignore-collision bits, or fails `failed to detach
    model '%s' from tag '%s'`;
  - `print3d` (0x66eb4) is a `trap_AddDebugString` a dedicated server never
    draws, and `line` (0x66f96, 1.1d 0x5ce70, 1.5b 0x5c143) a
    `trap_AddDebugLine`.
- **`getFatigue`, `setFatigue`, `isADS`** (player methods, VERIFIED (the
  instructions)):
  - `getFatigue()` (0x49a8d) answers `ps.fatigueScale` (`client+0x5b0`), 1
    rested and 0 spent;
  - `setFatigue(f)` (0x49b41) stores the float there, held to 0 (0x9e4e4)
    and 1 (0x9e4e8). It moves neither the winded flag (`pm_flags` 0x20000)
    nor `lastSprintTime`: the next cmd's `PM_UpdateFatigue` goes on from the
    new value (coduo-movement.md 4). Any other argument count is an error;
  - `isADS()` (0x46bed) is `pm_flags` 0x20, 0 or 1. It reads no
    `fWeaponPosFrac`: 1 from the cmd that raises the sight, 0 from the one
    that lowers it.
- **`setTakeDamage`, `doDamage`, `doDamageMod`** (INFERRED (decompile)):
  - `setTakeDamage` (0x691d2) writes `takedamage` (+0x17d);
  - `doDamage(damage, source[, attacker[, inflictor[, mod]]])` (0x68e67)
    calls `G_Damage` with the direction from `source` to the entity, the
    attacker NULL (the world) when absent, the inflictor the attacker, the
    means of death `G_IndexForMeansOfDeath`'s (0, `MOD_UNKNOWN`, when
    absent);
  - `doDamageMod(damage, source, mod)` (0x69042) passes NULL for both;
  - `G_Damage` (0x4fedb) on a non-client with `takedamage`: `eType` 5
    notifies `trigger` and calls the `use`; `eType` 8 only notifies `damage`
    with six arguments (damage, attacker, normalized direction, point, means
    of death name, inflictor), leaving `health` alone; anything else takes
    the damage off `health` (raised to 1), notifies the same six, then
    `death` at 0 or below;
  - `G_RadiusDamage` (0x5098b) passes the direction from the blast to
    `r.currentOrigin` lifted 24 and the blast's origin as the point.

  vcod reproduces all of this (`GameHost::damage_nonclient`). `doDamage` on
  a player or a vehicle goes through `vehicle::g_damage`: a vehicle's own
  branch, a player's damage callback behind `G_DamageClient`'s rider branch
  (a player's arguments: section 22, `probe_tdmskip`)
  (`coduo-vehicles.md` 14, "Riders"). A `radiusDamage((100,200,10), 200,
  100, 50)` on a script model at (100,200,0) with `setTakeDamage(true)`
  notifies `9 MOD_EXPLOSIVE (0, 0, 1) (100, 200, 10)` on retail and on vcod
  (VERIFIED, `client-probes/probe_blastbase` on mp_cassino,
  `blast_entity_uo_ab`). VERIFIED, the map's
  point contents: the model's spot and the blast's are both inside a solid
  brush (0x1 from z -8 to 400 there). INFERRED: so every probe of
  `CanDamage` starts solid, and the 9 against the distance's 97 is the
  second chance's tenth. The capture says nothing about the box the probes
  start from, nor about the model's own mesh.
- **The blast's probes of a script model.** The midpoint comes from
  `r.absmin`/`r.absmax` (`CanDamage` 0x507b3), so from the link box: a point
  for a script model until `setBounds` (0x6976c) gives it one. The victim is
  the traces' pass entity (combat doc 14.3), so its own mesh stops none of
  them and another entity's does. vcod: `GameHost::blast_entity` and
  `blast_models`.
- **`map_restart`'s letter.** 1.5's and UO's `SV_MapRestart_f` (coduo_lnxded
  0x8088325; CoDMP15.exe's twin) send `n` when the game keeps `pers[]` (the
  `VM_Call(gvm, 0x12)` answer that also feeds `SV_RestartGameProgs`) and `B`
  when not: the strings at 0x80e35b1 and 0x80e35b3 (VERIFIED, bytes;
  CoDMP15.exe 0x59df44 and 0x59df40). Retail UO sent `n` on bas's
  `map_restart(true)` (VERIFIED, the capture). UO's cgame runs
  `CG_MapRestart(1)` for `n` and `(0)` for `B`, the 0 also resetting the
  script menus (uo_cgame 0x3003ac90, 0x30039500; VERIFIED (the instructions)). vcod
  sends `n` for a persisting restart on every protocol.
- **UO's placed weapons register.** `mpweapon_bazooka`,
  `mpweapon_panzerschreck`, `mpweapon_flamethrower` and eleven more UO
  radiant names (`weapons/mp/*` in pakuo*) register their items at
  spawn, which puts their projectile models in retail's order (mp_foy's
  `weapon_panzerfaust_rocket` at 487) (VERIFIED, the bas gate).
- **Fog.** `setCullFog`/`setExpFog` write slot 13 on UO (`CsLayout::fog`;
  mp_foy's `500 5500 1 0.5254 0.6117 0.7215 0`), 12 on 1.1 (VERIFIED, the
  gate).
- **An empty `model` key** (mp_foy's effect origins) takes no model slot:
  `G_ModelIndex` (0x77b37) returns 0 for `""` (INFERRED (decompile) and the
  gate).
- **A notify reaches only the threads registered when it runs** (VERIFIED,
  `probe_endon_after_notify` on 1.1d and UO): hq's `level notify("Timer
  Changed"); level thread hq_reinforcement_timer()` keeps the new timer's
  endon (cod11-gsc-language.md 9).
- **`ExitLevel`** (UO 0x590e1) is 1.1's (cod11-map-cycle.md 2):
  `trap_SendConsoleCommand(2, "map_rotate\n")`, the two team scores at
  `level+0x200`/`+0x204` to 0, each connected client's (`+0x4520` reads 2)
  score at `+0x4514` to 0 and its state to 1, client stride 0x4734, then
  `ExitLevel: executed` (VERIFIED (the instructions)). No configstring write: the
  `d 6 0` above is the next level's.
- **A dying player is notified `death`.** `player_die` calls
  `Scr_Notify(self, scr_const+0x1c, 1)` with the attacker ahead of
  `Scr_PlayerKilled` (UO 0x4f9fe, 1.1 0x49a81; `scr_const+0x1c` is
  `"death"`, cod11-combat.md 14.6) (VERIFIED (the instructions)). UO's rank icon
  hangs on it: `_rank_gmi::RankHudDestroy` destroys `rank_hud_icon` on
  `waittill("death")`, so a dead player's HUD loses the icon at 119,405
  (VERIFIED, the ctf capture after the suicide). vcod queues the notify from
  `finishPlayerDamage`, `suicide` and the `kill` command; from a builtin it
  lands after the killed callback's first run, where retail's is before it
  (INFERRED, the VM's notify queue).
- **`enableWeapon` gives nothing back by itself.** After the plant's
  `disableWeapon`/`enableWeapon` pair the probe client, which echoes
  `ps.weapon` in its cmd, stays at weapon 0 until it dies, on every plant
  and the defuse (VERIFIED, the bas captures' vitals). vcod gives the
  holstered weapon back only off the ladder; after `enableWeapon` the pickup
  reads the cmd's weapon byte (INFERRED, cod15-movement.md 6's pickup at
  0x2e4bc).
- **`sin`, `cos`, `tan`, `asin`, `acos`, `atan`** (UO table rows 43-48 at
  0x6b551..0x6b795, 1.1 rows 38-43 at 0x5e5dc..0x5e804) take and give
  degrees: `x * M_PI / 180` in doubles, `tan` refusing a zero cosine with
  `divide by 0`, `asin` and `acos` anything off [-1, 1] with `%g out of
  range`, and the inverse ones `atan2` over `sqrt(1 - x*x)` times 180 over
  `M_PI` (VERIFIED, 1.1 disassembly; the UO rows by name,
  `tools/re/dump_builtins.py`). `probe_basend` calls `cos` and `sin`.

#### 22.4.1 The trees a vehicle knocks over

- `_treefall_gmi.gsc` (mp_berlin, mp_cassino, mp_foy, mp_kursk, mp_peaks,
  mp_ponyri, mp_streets) gives each
  `script_model` with spawnflag 1 `setBounds((-6, -6, 0), (6, 6, 128))` and
  `setContents(1)` a second into the level, waits for its `trigger`, lets it
  fall about a `script_origin` and sets contents 0 (VERIFIED, the script).
- **Who it stops.** A trace without the locational flag clips the model as
  `CM_TempBoxModel(r.mins, r.maxs)` (`coduo_lnxded` 0x809a72a; INFERRED
  (decompile)), a round or a grenade its mesh (cod11-combat.md 2.7).
  VERIFIED, live, a scripted run on both servers: a man who holds forward
  from 90 units west stops at (930.875, 2064) before the tree at (952, 2064)
  and at (648.875, 2342.04) before the one at (670, 2342), vcod's printed
  digits the same. A frag thrown at a tree takes the same bounces to the
  hundredth.
- **On the wire** the tree's `solid` is 10486022, 6 by 128 (VERIFIED, every
  recording), and 0 once it fell (VERIFIED, the same). UO's cgame clips an
  entity without `eFlags` 0x10 as that box in its prediction (0x300350d0;
  INFERRED (decompile)).
- **Who is sent it.** The link takes its clusters off the box `setBounds` gave.
  VERIFIED, retail UO against vcod with the model's point, a spectator at the
  same spots of mp_cassino: entity 424, the lamp post at (-178, -485, 0), is in
  26 more of retail's views, and eight other posts in the one from (136, 560,
  0.125). vcod: `WorldFrame::set_bounds`.
- **Who fells it.** VERIFIED, live, the same run: a Horch that meets a tree
  420 ahead stands at y 1839.61 with the tree at roll 39.2 after 2 s, 1729.64
  at 84.8 after 2.5 s and 1288.84 after 3.5 s, vcod's the same digits. A
  Sherman fells one 250 ahead on both servers.
- **Who passes it then.** With contents 0 the clip returns ahead of every
  trace, so a fallen tree stops neither a man nor a round (INFERRED
  (decompile), 0x809a72a).
- vcod: `GameHost::model_bodies` is the list of them, which the players'
  moves, the spawn's think, a dismount spot, the bipod's muzzle and the
  vehicles' step clip; `a_model_a_script_made_solid_stops_a_man_on_foot` and
  `a_driven_tank_knocks_a_solid_script_model_over_and_drives_on` hold it.

### 22.5 What the gate once missed

`gametypes_ab` leaves no view out. The differences it once held, and what
closed each:

- **bas `hud`.** Retail's `map_restart` recompiles the scripts, about 850 ms
  of wall time, and catches the frames up before its first snapshot (level
  start 23300, first snapshot 24150), so a new base health bar's first half
  second at full width (`setShader(..., 32, 4)` before the 0.5 s update
  writes 31) never reaches a client (VERIFIED, the capture's times;
  cod11-map-cycle.md 4.7). That is the host's time, not a rule of the engine
  (INFERRED, off 4.7's frame loop). `gametypes_ab` reads each restart's and
  each in-level stall's length off the capture (`RetailClock`) and runs
  ours' owed frames back to back before one snapshot, as retail's frame loop
  does, and the bar's 32 is gone from ours too.
- **bas `players`.** The probes stand 8500 units apart on mp_foy's open
  ground under a 500..5500 cull fog, and retail never sends either the
  other: the snapshot builder's fog cull (`cod15-protocol-diff.md` 15).
  vcod-server applies it and the view matches.
- **`basend` `hud`.** The same as `bas` at both restarts, plus a 1.6 s stall
  of retail's host mid-plant (snapshots 98250 then 99850 on both probes,
  wall clocks 1.6 s apart; VERIFIED, the captures), which cost the blinking
  bomb icon one cycle. The same replay closes it.
- **A restart's `d 14`.** The burst carries `SP_worldspawn`'s level start,
  the fog and the ambient as retail's does (cod11-map-cycle.md 4.5).
  Retail's burst at mp_foy's first restart (`mp_foy-bas-attacker-uo.txt`
  in git at 3d5a0e8a4, `ms=19467`): `d 14 23300`, `d 13` with the fog, `d 3
  n\ambient_mp_foy\t\23300`, then `n` (VERIFIED).
- `doDamage` on a client: measured, `probe_tdmskip` above.

## 23. HTTP downloads

UO 1.51 runs 1.5's www download redirect (`cod15-protocol-diff.md` 14, which
holds the addresses for both). UO's own:

- A client without `cl_wwwDownload` on a server with `sv_wwwDownload 1` gets
  nothing: `SV_WriteDownloadToClient` (0x808c559) returns through a stub that
  returns 1 (0x808c54f) before it opens the pak (INFERRED, the decompile's
  branches). Live on loopback the server logged `clientDownload: 0 :
  begining "main/nsf_mp_j5outpost.pk3"` every frame and the client timed out
  at 0 bytes (VERIFIED). 1.5b opens the pak first and falls back to UDP by
  accident.
- A `wwwdl fail` sets the fallback flag, but the fallback branch returns
  through the same stub and the next frame redirects again: UO never falls
  back to UDP (INFERRED, decompile).
- `sv_wwwDlDisconnected 1` makes the redirect's flags 1; the client's `wwwdl
  bbl8r` draws `GMI_EXE_DOWNLOADDISCONNECTED` (live, VERIFIED,
  `crates/common/tests/fixtures/net/www-redirect-uo-discon.bin`).
- `CoDUOMP.exe` registers `cl_wwwDownload` default `1`, flags 3 in `CL_Init`
  (0x414500, decompile, VERIFIED), parses the redirect in `CL_ParseDownload`
  (0x418f90) and finishes it in `CL_WWWDownload` (0x413420).
- A pure `cp` opens with the paks of `uo_cgame_mp_x86.dll` and
  `uo_ui_mp_x86.dll`, not 1.1's `cgame_mp_x86.dll` and `ui_mp_x86.dll`
  (which UO's `main/` paks still carry). Both names are stored shifted:
  `wqaeicogaoraz:80fnn` plus -2 and `ztdzndrud}=;3iqq` plus -5, decoded by
  0x8075080 in `SV_VerifyPaks_f` (coduo_lnxded 0x808cf23) and matched the
  same way in the client's file open (`CoDUOMP.exe` 0x42d760) (decompile and
  decoded strings, VERIFIED). The open sets a flag on the pak that holds
  each, which is what `CL_SendPureChecksums` reads (INFERRED from the
  stores). In UO's install both are in `pakuo07` (and the older `pakuo05`).
  A `cp` keyed off 1.1's names drew `EXE_UNPURECLIENTDETECTED` from a pure
  UO server; off UO's it passed (live, VERIFIED).

vcod's client sends `cl_wwwDownload` (a console cvar, default 1) on protocol
22 and fetches the redirect over HTTP, connected or disconnected; vcod-server
redirects on 22 too (`cod15-protocol-diff.md` 14, "What vcod does",
"vcod-server"). The client's `cp` and the server's check take the module
names from `Cod1Wire::pure_dlls`.

## 24. The systeminfo and its pak lists

- UO's configstring 1 is bounded by `BIG_INFO_STRING`, not 1.1's 1023: a
  `sv_pure 1` server sends 1318 bytes on mp_cassino and 1351 on
  mp_j5outpost with every list whole (live, VERIFIED,
  `crates/server/tests/fixtures/configstrings/mp_cassino-dm-uo-pure.txt`). A change of
  1000 bytes or more goes to clients as `x`/`y`/`z` pieces
  (`SV_SetConfigstring` 0x8090da8; the client's side `CoDUOMP.exe`
  0x401630). Addresses and the 1.1 and 1.5 sides are in
  `cod11-server-handshake.md`, "Configstring 1, systeminfo".
- `sv_referencedPaks`/`sv_referencedPakNames` name the paks the level read a
  file from (UO's read flag skips `soundaliases/` too), plus any pak outside
  both `main` and `fs_basegame` (`uo`); 1.1 names every pak
  (`cod11-server-handshake.md`, "The four cvars"). On mp_j5outpost that is
  section 1's ten stock paks and `main/nsf_mp_j5outpost` (live, VERIFIED):
  `sv_referencedPakNames` ran `uo/pakuo07 uo/pakuo04 uo/pakuo03 uo/pakuo01
  uo/pakuo00 main/pak9 main/pak8 main/pak5 main/pak4 main/pak0
  main/nsf_mp_j5outpost`, and mp_cassino's, on the same install, the same
  list without the last.
- vcod-server builds the same lists and bound. `configstrings_ab`
  compares the referenced pair on every UO table, and the mp_cassino pure
  capture's serverinfo and systeminfo byte for byte, `sv_serverid` 32
  included: the capture was the recipe's second map load, and the gate loads
  the recipe's first map before it. The capture's install had
  `nsf_mp_j5outpost.pk3` in `main/`; the gate takes that pak out of
  `sv_pakNames` and `sv_paks`, so it runs on the stock tree.

## 25. The master

Measured 2026-11-26 on the retail 1.51b server (`COD_VERSION=uo
tools/run_server.sh`, `dedicated 2`, tdm on mp_cassino) inside its own
network namespace, a UDP listener standing in for the master and a hosts
file pointing `coduomaster.activision.com` at it. The stand-in answered each
heartbeat with `getchallenge <n>`, `getstatus <n>` and `getinfo <n>`, as the
live CoD1 master does (`cod11-server-handshake.md`, "Master heartbeat").
Three runs: 26 min on loopback with `scr_tdm_timelimit 5` and an empty
`sv_mapRotation`, so each map end is a `map_rotate` that restarts mp_cassino
in place; 11 min with `scr_tdm_timelimit 2` and a two-map rotation
(mp_arnhem, mp_cassino), so each map end loads a level; 20 s with the master
off the LAN (198.51.100.2 across a veth pair, `tools/lib.sh` `offlan_veth`).

### 25.1 Retail

- One master, a constant: `SV_MasterAddress` (0x809308f) resolves
  `coduomaster.activision.com` (0x80e5c0f) once into a static address
  (0x829f1c0) and keeps it, a failed lookup included. VERIFIED (the
  instructions).
- UO registers no `sv_master*` cvar: the string is in neither `coduo_lnxded`
  nor `game.mp.uo.i386.so`, and `rcon cvarlist sv_m` lists none. VERIFIED
  (strings, live). 1.5b's `cod_lnxded` has no such string either. VERIFIED
  (strings).
- The port is 20610, `BigShort(0x5082)` at 0x80930f4 when the name holds no
  `:`. VERIFIED (the instructions; live, `resolved to 127.0.0.2:20610`).
- `SV_MasterHeartbeat` (0x8093159) runs only at `dedicated 2` (`cmpl
  $0x2,0x20(%eax)` at 0x8093171). When `svs.time` (0x84f7008) reaches the
  next beat (0x84f7058) it moves that 180000 ms on (`add $0x2bf20` at
  0x809318d) and sends `heartbeat COD-1\n` (`heartbeat %s` 0x80e5cf1,
  `COD-1` 0x80e6289). It then runs a second timer the same way (0x84f705c,
  `add $0x927c0` at 0x8093205, 600000 ms) and calls `SVC_Status` (0x8093316)
  with the master's address, an unasked `statusResponse`. VERIFIED (the
  instructions at 0x8093159..0x8093249).
- `SVC_Status` writes `challenge` from `Cmd_Argv(1)` (the call at
  0x809334e). VERIFIED (the instructions). The pushed status therefore
  carries the last tokenized line's argument: `mp_cassino_tdm.cfg` on the
  first frame, from the load's `exec %s_%s.cfg` (0x80e34d7, used at
  0x8088275; the log reads `couldn't exec mp_cassino_tdm.cfg`), and later
  the stand-in's last `getinfo` argument. VERIFIED (live).
- 26 min loopback timeline: heartbeats at 1.1, 180.4, 360.1, 540.1, 719.8,
  899.8, 1079.5, 1259.2 and 1439.2 s; pushed statuses at 1.1, 600.1 and
  1199.5 s; `heartbeat flatline` at `rcon quit` (1560.3 s). The four
  `map_rotate` restarts forced no heartbeat. VERIFIED (live).
- Rotation run: every level load forced a heartbeat and restarted the
  180 s timer, so with maps lasting about 130 s each beat was a load's
  (130.5, 260.2, 389.8, 519.7 and 649.3 s). The 600 s status kept its own
  timer through them and went at 599.2 s. VERIFIED (live).
- The master's `getchallenge` from off the LAN: `SV_GetChallenge` resolves
  `coduoauthorize.activision.com` on 20600 (`BigShort(0x5078)` at
  0x8089a63) and sends `getIpAuthorize <challenge> <master ip>  0`
  (format at 0x80e3f00) there, not a `challengeResponse`. VERIFIED (live:
  `getIpAuthorize -1606872362 198.51.100.2  0` to 198.51.100.3:20600 5 ms
  after the heartbeat, no `challengeResponse` in 20 s).
- Its 5 s fallback, `authorize server timed out` (0x80e3e7f, printed at
  0x8089b39) and a direct `challengeResponse` (`cmp $0x1388` at
  0x8089ad6), skips an address equal
  to `SV_MasterAddress()` (the compare at 0x8089ae1..0x8089b33): the master
  is sent `getIpAuthorize` again instead. VERIFIED (the instructions). What
  the authorize server then tells the master is not visible from here.
  UNVERIFIED.
- On loopback (a LAN address) the same `getchallenge` gets its
  `challengeResponse` at once. VERIFIED (live).
- 1.5b has the same pair of timers: `SV_MasterHeartbeat` (0x80922b1) adds
  0x2bf20 at 0x80922e5 and 0x927c0 at 0x809235d, the second calling
  0x809246e, with `codmaster.activision.com` on 20510 (`push 0x501e` at
  0x809224c). VERIFIED (the instructions). 0x809246e is `SVC_Status`, as the
  connectionless handler's call at 0x80935cb suggests. INFERRED. 1.1d has
  the 180 s timer alone (no `0x927c0` in `cod_lnxded`). VERIFIED (the
  instructions).

### 25.2 vcod-server

The same three setups against `vcod-server mp_cassino --mod-dir uo --bots 6
--bots-shoot --gametype tdm --set dedicated=2 --set
sv_master2=coduomaster.activision.com`, `master.cod.pm` and
`coduomaster.activision.com` both on stand-ins:

- Matches retail: `heartbeat COD-1\n` on port 20610 every 180 s of
  `svs.time` (0.4, 180.4, 360.1, ... 1439.2 s over the 26 min), none at
  a `map_restart`, one forced by each level load (130.5, 260.1, 389.8,
  519.6 and 649.3 s in the rotation run), a flatline on `quit`, and the
  three queries answered from the server's port with `protocol\22`.
  VERIFIED (live).
- The 600 s status was missing before 2026-11-26. `Server::master_heartbeat`
  now runs `Masters::status` on 1.5 and UO and sends `SVC_Status` to each
  master the heartbeat resolved. `challenge` is the last connectionless or
  console line's argument, a UO load setting `<map>_<gametype>.cfg`; client
  commands, which retail tokenizes too, leave it. The first status waits a
  second behind the heartbeat under the one packet a second a master gets,
  so the master's own `getinfo` has landed and its argument is the
  challenge; retail's goes in the heartbeat's frame. In the rotation run
  the fixed build pushed at 1.4 and 599.2 s, retail at 1.2 and 599.2 s.
  VERIFIED (live).
  `uo_pushes_a_status_to_the_master_every_ten_minutes` gates the timer.
- Not matched: vcod answers every `getchallenge`, the master's included,
  with a `challengeResponse` at once and sends no `getIpAuthorize`
  (server-side authorize is not implemented, `docs/features/cod1.md`). A
  master that lists only servers its authorize round vouched for would not
  list vcod-server. INFERRED.
- With bots, `clients` in `infoResponse` counts them and the
  `statusResponse` player lines read ping 0. VERIFIED (live). Retail has no
  bots to compare.

## 26. Per-map configs

Measured 2026-11-26 on the retail 1.51b server on loopback
(`COD_VERSION=uo tools/run_server.sh`, commands on stdin), with config
files in the homepath's `uo/` and `main/` and in a pk3 in its `uo/`.

### 26.1 Retail

- `SV_Map_f` (0x80880c9), after the map's lowercasing (0x8086a97), its
  `Can't find map` test (0x8088143) and the `devmap` and `timescale`
  handling, reads `g_gametype` (`Cvar_VariableString` 0x8073b14),
  copies 16 bytes of it, lowercases it, and runs `Cbuf_ExecuteText(0,
  va("exec %s_%s.cfg\n", map, gametype))` (0x80e34d7, used at
  0x8088275; the call at 0x808828c). It skips that when `Cmd_Argc() > 2`
  and argument 2 is `noautoexec` case-insensitively (0x80881c2..0x80881fd,
  0x80e34c1). Only then does it pick the restart (0x8088325) for the map
  already running or `SV_SpawnServer`. VERIFIED (the instructions). 1.1d
  and 1.5b have no `exec %s_%s.cfg` (strings).
- The script's `exec(file)` (game.mp.uo 0x6e11c) pastes `exec %s\n` into the
  command buffer (`trap_SendConsoleCommand` 2), so the file runs on the next
  frame. The string is not checked: `exec("mfx.cfg; set py 7")` ran both, a
  `.txt` runs too, `../x.cfg` reads nothing. `exec command requires a filename`
  without an argument. VERIFIED live. vcod takes one `.cfg` name inside the
  game's folders and refuses the rest, since a mod may build the name from what
  a client sent.
- `Cmd_Exec_f` (0x805fc9a): one argument or the usage line `exec
  <filename> : execute a script file` (0x80dcb40); argument 1 and `.cfg`
  (0x80dcb69) to 0x808637a, the file read at 0x8062eb0 (INFERRED:
  `COM_DefaultExtension` and `FS_ReadFile`, off the arguments); a miss
  prints `couldn't exec %s` (0x80dcb6e) with argument 1 as typed, a
  hit `execing %s` (0x80dcb80) and inserts the text ahead of the buffer
  (0x805fa59). With `sv_console_lockout` set it first says `say Server
  exec: %s, size: %i, checksum: %i` (0x80dcba0). VERIFIED (the
  instructions). What that lockout guards is not followed here.
- Live, every claim VERIFIED:
  - the first `+map mp_cassino` printed `execing mp_cassino_tdm.cfg` before
    `------ Server Initialization ------`, and the file's `echo` printed
    after `------- Game Initialization -------`: the read happens before
    the load and the lines run after it, ahead of the next frame;
  - `set g_gametype sd` (`will be changed upon restarting`) then `map
    mp_arnhem` execed `mp_arnhem_tdm.cfg`: the latched value waits;
  - `map mp_arnhem` again, now sd, printed `couldn't exec
    mp_arnhem_sd.cfg` and took the restart path (no Server Initialization):
    the restart execs too;
  - `map_restart`, including the one a latched gametype turns into a full
    load, and `map mp_cassino noautoexec` execed nothing;
  - `map MP_Cassino` execed `mp_cassino_sd.cfg`;
  - `exec nothere` printed `couldn't exec nothere`, `exec mp_cassino_tdm`
    `execing mp_cassino_tdm`;
  - `map_rotate` over `gametype tdm map mp_arnhem` from sd printed
    `Setting g_gametype: tdm.` and execed `mp_arnhem_tdm.cfg`: the
    rotation's `Cvar_Set` (0x8088a17) is not held by the latch;
  - a file in the homepath's `main/` was read on UO, and one in a pk3 in
    `uo/` was read over a loose file of the same name beside it, the
    search path's order (FS_Startup lists a directory's pk3s above it).
- UO's `SV_MapRotate_f` (0x8088690..0x8088aea) knows three more words
  than 1.1's: `exec <file>` (`Execing: %s.` 0x80e3712, `exec %s`
  0x80e3720 run at once, and the next `map` is queued as `map %s
  noautoexec` 0x80e3961), `allow_jeeps <v>` and `allow_tanks <v>`
  (`Setting scr_allow_jeeps: %s.` 0x80e3799, a `Cvar_Set` of
  `scr_allow_jeeps` 0x80e37b7 and `scr_allow_tanks` 0x80e3857). VERIFIED
  (the strings and calls). Run live and ported in 26.2.1.
- INFERRED, off Q3's `Com_AddStartupCommands` and the insert ahead of the
  buffer: a `+set` written after `+map` runs after the map's config.

### 26.2 vcod-server

- `Server::exec_map_cfg` runs at the same step on UO: in the console's
  `map`, after the map check and before the load or restart, and in
  `load_scripts` for the first map; the gametype is the running level's
  (`live_gametype`), so a latched `set` waits. `map_rotate` writes its
  gametype into the running table as well, retail's forced `Cvar_Set`.
  `Server::exec_file` is `Cmd_Exec_f`, the console's and rcon's `exec` on
  every CoD1 version: the file through the search path (`Pk3Fs::read`,
  uncached), `execing` or `couldn't exec`, the text pushed ahead of the
  console queue. `noautoexec` skips it.
- The challenge a pushed status carries (section 25.2) is the exec line's
  argument at the first frame, as retail's.
- `console_cmds::tests::uo_map_execs_the_maps_gametype_cfg` replays the
  live run's steps on vcod.
- Not done: `sv_console_lockout`;
  a loose file added after the server started (the search path indexes
  loose files at start); vcod has no separate homepath to search.

### 26.2.1 The rotation's UO words

Retail, `SV_MapRotate_f` (coduo_lnxded 0x80886e5..0x8088aea), after
1.1's banners and refill (cod11-map-cycle.md 5.2):

- Each word is a `strcasecmp` against `exec` (0x80e36bb, at 0x80887ab),
  `allow_jeeps` (0x80e3729, 0x8088828), `allow_tanks` (0x80e37c7,
  0x80888d5), `gametype` (0x80e3867) and `map` (0x80e38f2), in that
  order; anything else is `Unknown keyword '%s' in sv_mapRotation.`
  (0x80e3980). Each of the first three reads one more word through
  `NextToken` (0x8088655). VERIFIED (the instructions).
- A missing value prints `No value specified after 'exec'` (0x80e36c0),
  `'allow_jeeps'` (0x80e3740) or `'allow_tanks'` (0x80e37e0) `keyword in
  sv_mapRotation - forcing map_restart.` and calls `SV_MapRestart_f`
  (0x8088325), as a missing gametype or map does. VERIFIED (the
  instructions).
- `exec <v>`: prints `Execing: %s.` (0x80e3712), then
  `Cbuf_ExecuteText(0, va("exec %s\n", v))` (0x80887eb..0x8088809).
  Mode 0 is `Cmd_ExecuteString` (0x805faf4 branches on it to 0x80603e9),
  so `Cmd_Exec_f` runs at once and inserts the file's text ahead of the
  buffer. It sets a local flag (`-0x8(%ebp)` = 1, 0x808880e) that no
  other word clears. VERIFIED (the instructions).
- `map <m>`: with the flag set, `Cbuf_ExecuteText(0, va("map %s
  noautoexec\n", m))` (0x8088a73..0x8088a97), else 1.1's `map %s`
  (0x80e3974): an `exec` anywhere before the map in the same walk skips
  the map's `<map>_<gametype>.cfg` (26.1). VERIFIED (the instructions).
- `allow_jeeps <v>` and `allow_tanks <v>`: print `Setting scr_allow_jeeps:
  %s.` (0x80e3799) or `Setting scr_allow_tanks: %s.` (0x80e3839); when
  `0x84897c0`'s `+0x20` is non-zero and `v` differs case-insensitively
  from the cvar's string (pointers 0x84f6fbc, 0x84f6fcc), call
  0x809bfb4 with `(*0x80f5104, 0x11, 0)`, the same call the `gametype`
  arm makes (0x80889ec); then `Cvar_Set` (0x8073798) of `scr_allow_jeeps`
  or `scr_allow_tanks`. VERIFIED (the instructions). INFERRED, off 1.1's gametype arm (cod11-map-cycle.md
  5.2): the check is `sv_running`, the call `VM_Call(gvm, 17, 0)`, UO's
  `savePersist` setter, so a changed value drops what `exitLevel(true)`
  kept.
- The engine registers both cvars at 0x809223d..0x809227a: `Cvar_Get`
  (0x8073114) with default `1` (0x80e56cc) and flags 0x24, the
  serverinfo and latch bits (INFERRED, Q3's flag values); `getinfo`
  reports them as `jps` and `tnk` (section 2). VERIFIED (the
  instructions).
- 1.1d and 1.5b hold none of the three words or their lines. VERIFIED
  (strings).

Live on the retail 1.51b server, loopback, every claim VERIFIED:

- `allow_jeeps 0 allow_tanks 0 exec rot_a exec rot_b map mp_arnhem`
  printed `Setting scr_allow_jeeps: 0.`, `Setting scr_allow_tanks: 0.`,
  `Execing: rot_a.`, `execing rot_a`, `Execing: rot_b.`, `execing rot_b`,
  `Setting map: mp_arnhem.`, and no `will be changed upon restarting`: the
  `Cvar_Set` passes the latch. The load execed no `mp_arnhem_dm.cfg`
  (the file was there), and after `Game Initialization` the files' `echo`
  lines printed `rot_b`'s first, then `rot_a`'s: each insert goes ahead of
  the last. Serverinfo then held `scr_allow_jeeps 0` and `scr_allow_tanks
  0`.
- `exec nothere gametype sd allow_jeeps 1 map mp_cassino` printed
  `couldn't exec nothere` and still skipped `mp_cassino_sd.cfg`: the flag
  is set whether or not the file was found.
- A trailing `allow_tanks` and a trailing `exec` each printed their `No
  value specified` line and restarted the map.
- `allow_jeeps 0 allow_jeeps 1` printed both lines; the last wins.
- A rotation with no `exec` ran the map's cfg (`execing mp_foy_dm.cfg`)
  on the restart path too.
- 1.5b over `exec rot_a allow_jeeps 0 allow_tanks 0 map mp_harbor` printed
  `Unknown keyword` for each of the six words and loaded mp_harbor.
- Not reached live: an `exec` value holding a blank. The console's
  tokenizer cannot write a quote into `sv_mapRotation` (`set sv_mapRotation
  "exec \"rot_a rot_b\" map mp_foy"` stored `exec \ rot_a rot_b\  map
  mp_foy`). INFERRED, off `Cmd_Exec_f`'s
  argument count (26.1): such a value prints the usage line.

vcod: `engine::rotation::rotate` takes `Keywords::Uo` on UO and
`Keywords::Base` everywhere else (1.1, 1.5, CoD2, CoD4), and returns UO's
words in order (`Walk::uo`) and `Walk::noautoexec`.
`Server::run_uo_rotation_words` runs each `exec` as the console line
`exec <v>` (so a blank in the value gets the usage line), forces each
`allow_*` into the running level's table through `set_cvar`, drops
`savePersist` when the value changed, and the walk's map queues as `map
<m> noautoexec` after an `exec`. The `Execing:` and `Setting` lines go to
the log only, as the `gametype` and `map` ones do.
`engine::rotation::tests::uo_*` and `base_keywords_skip_uo_s_words`, and
`console_cmds::tests::uo_rotation_*` and `rotation_words_are_uo_s_alone`
replay these steps.

## 27. `script_idnumber` on a brush reads 0

VERIFIED (retail UO 1.51b, `client-probes/probe_spawnint` on mp_foy, gate `spawnint_uo_ab`): a `bas` base's wall brushes carry `"script_idnumber" "foo"`, and the field reads 0, defined, as `strtol` leaves it.

## 28. The eye above water

`uo_cgame_mp_x86.dll`, VERIFIED (the instructions, the constants' bytes):

- `CG_CalcViewValues` (0x30041a30) lifts the eye out of water at 0x30041cdc,
  after the first-person offsets, the vehicle's view and the turret's, and
  before the refdef's axis and field of view. The intermission's arm returned
  at 0x30041b1c. `pm_type` 2 (noclip) skips the step.
- The test is `CG_PointContents` (0x30035420, mask 0x20, no entity passed)
  8 below the eye (0x3007be08). So an eye up to 8 above the water is lifted
  too.
- Then `CG_Trace` (0x30035310, mask 0x20) drops a box of -8..8 (0x30085ed4,
  0x30085ee0) from 200 above the eye (0x3007bf44) to that point. A fraction
  under 1 puts the eye at the trace's end: 8 above the surface. Only water is
  in the mask, so a roof or a bridge between the two does not count. Where the
  box starts in water, the trace ends at its start and the eye goes up 200.
- The crosshair's name scan goes with it (0x3001a4d9 reads the same refdef
  origin). The rounds do not: the server fires from the player's own eye.
- No gun is drawn. `CG_CalcViewValues` returns 1 when it lifted the eye or
  when the eye it leaves is in water (0x300402b0), and `CG_DrawActiveFrame`
  then skips `CG_AddViewWeapon` (0x30042620..0x30042629), which plays the
  flash too. VERIFIED (pictures, `mp40_mp` in mp_italy's water): no gun, no
  flash, no shell case. 1.1 (0x30033dff) and 1.5 (0x3003564d) add the gun
  without that test.
- 1.1's (0x300333b0) and 1.5's cgame test water for the field of view alone
  (1.1 0x30032f52 and 0x30032fa5, 1.5 0x300345f2 and 0x30034645); neither
  moves the eye.

- VERIFIED (retail server, `enfield_mp` on mp_italy's shore, feet at z -466
  under water at -412): the player dies on the spot, `MOD_WATER`, damage 200,
  though his eye is 6 above the water. So the lift is mostly a spectator's
  and a dead player's.

vcod: `play::view::above_water`, `OnlineView::submerged`.

## Tools

- `tools/re/netfields.py <bin> <va> <count>` prints one table; UO's need it
  because the scan cannot split them.
- `tools/re/netfield_diff.py <binA> <va> <n> <binB> <va> <n>` diffs two
  tables by field name.
- `crates/common/examples/handshake_probe.rs` at commit `e4203eef5` connects
  at any protocol number and prints the replies and the gamestate's
  configstrings. Given a directory of `netfields.py` dumps of UO's six
  tables (named `ent.txt`, `alt.txt`, `ps.txt`, `cli.txt`, `obj.txt`,
  `hud.txt`), it decodes the baselines, enters the world with an unchanged
  cmd, answers the script menus (server info, auto-assign, the team's bolt
  rifle) and decodes every snapshot for `PROBE_SECS` (default 25) with the
  codec of sections 3 to 5. Live on mp_cassino dm and mp_arnhem ctf it
  spawned as axis with `kar98k_mp` and as British allies with `enfield_mp`,
  `pm_flags` 0x80000, every message parsed to `svc_EOF` (VERIFIED).
- `COD_VERSION=uo tools/run_server.sh` runs the retail server.
