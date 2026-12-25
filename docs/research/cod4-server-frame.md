# Call of Duty 4 1.7: the server frame (`SV_Frame`)

The order `cod4_lnxded` 1.7 runs a server frame in: what runs ahead of the
game frames, what follows each one, when a client's cmds are thought, where
zombies are freed and sent, where the snapshot archive runs, and the order of
a frame's messages. vcod's engine follows it through `GameModule::HEAD`
and `GameModule::POST_EACH_FRAME` (`crates/server/src/engine/game.rs`).

## Sources

- `cod4_lnxded`, md5 `bf8448740b3f4cb74c2254f01af14cdd`, the binary of
  `cod4-handshake.md`. Stripped: every address below was found from a string
  xref or a call site, then read in `objdump -d`. Function names are the
  Q3 lineage's. A claim
  labelled INFERRED that names no 1.7 address is not yet confirmed on 1.7.
- Three live runs on loopback `mp_crash` `war` inside
  `unshare -rnm` (`cod4-handshake.md` 7), `sv_maxclients 8`, `developer 0`.
  `cod4_probe` joined as a spectator in the team menu and logged every
  datagram. An `AF_PACKET` socket on `lo` logged every datagram the server
  sent, in send order, as the sendorder runs did
  (`cod11-server-handshake.md`, "The order of a frame's messages").

Order and branch facts read off the code are INFERRED; the live runs check
the ones that show on the wire.

## 1. The frame

`SV_FrameInternal` (0x8177010) takes the milliseconds since the last call.
Its steps, in order:

1. A queued error, or `sv_running` 0, returns at once. INFERRED (the tests
   at 0x817701c and 0x817705e).
2. With `cl_paused` (dvar pointer 0x88a5440) set and at most one client at
   `CS_CONNECTED` or past, it sets `sv_paused` (0x88a5454) and returns;
   otherwise it clears `sv_paused`. INFERRED (0x8177069..0x81770bf). The two
   dvar names are VERIFIED (their registrations).
3. `frameMsec = 1000 / sv_fps` (dvar 0x13ed7bd0), and `timeResidual`
   (0x13e77f84) grows by the call's milliseconds. While it is under
   `frameMsec` the function returns before pings, bots, timeouts, messages
   or the heartbeat, so `MIN_FRAMES` is 0. INFERRED (0x81770c4..0x81770e6).
4. The time-wrap checks: `svs.time` (0x90b4204) past 0x70000000, or one of
   six counters near `INT_MAX`, restarts the map with
   `EXE_SERVERRESTARTTIMEWRAP` or its kin (strings 0x823230c..0x82325c4).
   INFERRED (0x81770ec..0x817716b).
5. `SV_CalcPings` (0x81756e0), then `SV_PreFrame` (0x8176ede). INFERRED (the
   calls at 0x8177318 and 0x817731d). 0x81756e0 walks the slots and stores
   999 as a client's ping. VERIFIED (the `0x3e7` stores at 0x817570a and
   0x81757da).
6. Per owed frame: `timeResidual -= frameMsec`, `svs.time += frameMsec`,
   0x817bed2, 0x80b61fc(`svs.time`), 0x815cf9a(0). INFERRED (0x8177341..
   0x8177366). 0x817bed2 bumps a counter and resets an aligned buffer
   pointer, `SV_ResetSkeletonCache`; 0x80b61fc is `G_RunFrame`.
7. After every frame, the last one included: `SV_CheckTimeouts`
   (0x8175830), `SV_SendClientMessages` (0x817afee) and
   `SV_MasterHeartbeat("COD-4")` (0x81780e4). INFERRED (the loop at
   0x8177324..0x8177371 runs the three between frames; 0x8177373..0x8177384
   after the last). The `COD-4` argument is VERIFIED (0x8232326 at both
   heartbeat calls). Section 6 shows it on the wire. This is `SV_PostFrame`,
   unlike CoD1 and CoD2, which run one round
   of timeouts and messages per `SV_Frame`.

### 1.1 `SV_PreFrame`

`SV_PreFrame` (0x8176ede) opens a profile scope named `SERVER: bots`
(0x82322ff). VERIFIED. It then calls 0x817bed2 and runs, in this order
(INFERRED, the body read top to bottom):

- The bots: each slot whose state is not 0 and whose netchan address type
  (slot offset 0x20) is 0 goes through 0x81753f6, which builds a cmd and
  hands it to `SV_ClientThink` (0x816deca) itself. INFERRED (0x8176f2b..
  0x8176f4a and 0x81753f6's tail call). Address type 0 is `NA_BOT`.
- Configstring 0: when `dvar_modifiedFlags` (0x1402b260) holds 0x404,
  `SV_SetConfigstring(0, Dvar_InfoString(0, 0x404))` (0x8173e54, 0x81264d4,
  names), and the bits are cleared. INFERRED (0x8176fb0..
  0x8176fd4).
- Configstring 1: when it holds 8, 0x817411c, the systeminfo writer. INFERRED (0x8176f69).
- The mirror: when it holds 0x100, 0x81264fc(0x14, 0x80, 0x100), then the
  bit is cleared. INFERRED (0x8176f72..0x8176f97). The block is
  configstrings 20 on, 128 of them, names from 20 and values from 148
  (`cod4-handshake.md` 5).
- `cod4-handshake.md` 2.1 reads the three tests, what each writes and
  which writes set the bits.

So the head is pings, bots, configstrings 0 and 1, the mirror: each once per
`SV_Frame`, and only when a frame is owed. INFERRED (steps 3 and 5). CoD2's
head is configstrings, bots, pings (0x80969b0), CoD1's bots, pings.

## 2. The cmds: thought on arrival

`SV_UserMove` (0x8172560) reads the message's cmds into a stack array. For a
client at `CS_ACTIVE` (4) it then calls `SV_ClientThink` (0x816deca) on each
cmd newer than `lastUsercmd` (slot offset 0x20e68) and no newer than the
message's last, in order. INFERRED (control flow). A client at
`CS_PRIMED` (3) goes `CS_ACTIVE` there first and enters the world through
0x80a7700, `SV_ClientEnterWorld`. INFERRED (the `state == 3` arm).
That arm logs `Going from CS_CLIENTLOADING to CS_ACTIVE for %s` (0x8230600).
VERIFIED. On a pure server a client with no `cp` is dropped in the same
function instead (`cod4-handshake.md` 8).

`SV_ClientThink` (0x816deca) refuses a cmd more than 20000 ms past
`svs.time` with a console line (`cmp eax,0x4e20` and `jg` at
0x816dee5..0x816deea, `cod4-netfields.md` 14.3.3). VERIFIED (the
instructions). It copies the cmd over the client's +0x20e68
(0x816deec..0x816defa) and calls 0x80a4702 only for a client at state 4
(`cmp DWORD PTR [edx],0x4` and `je` at 0x816defc..0x816deff, the call at
0x816df55). VERIFIED (the instructions). That these are `lastUsercmd`,
`CS_ACTIVE` and `ClientThink` is INFERRED. So `THINK` is `OnArrival`, as
on CoD2.

## 3. Timeouts and zombies

`SV_CheckTimeouts` (0x8175830) walks every slot and clamps a
`lastPacketTime` that lies in the future to `svs.time`. A zombie (state 1)
whose last packet is older than `sv_zombietime` is freed: state and
`lastPacketTime` zeroed. A client past its limit (`sv_timeout` at
`CS_ACTIVE`, `sv_connectTimeout` while loading) counts a stale call, and the
sixth drops it with `EXE_TIMEDOUT`; a fresh packet resets the count.
INFERRED (control flow). The strings are VERIFIED: `Going from
CS_ZOMBIE to CS_FREE for client #%i` (0x82323f4, referenced at 0x81759b1),
`EXE_TIMEDOUT` (0x82321f6), and the three dvars' registrations (pointers
0x13ed7bd4, 0x13ed7bd8, 0x13ed7bdc). It runs after every frame, so the six
are frames, not `SV_Frame`s. INFERRED (section 1, step 7).

A zombie has no pass of its own: `SV_SendClientMessages` sends it on its
slot's turn with every other slot (section 4), as CoD2 does. INFERRED
(sections 3 and 4).

Live: a probe that went silent under `sv_timeout 4` was dropped (`0:z
EXE_TIMEDOUT` on the console), and its zombie was then sent seven 207-byte
messages over 2.25 s, five a frame apart and two a second apart. VERIFIED
live. Why the pacing changes after five is open.

## 4. `SV_SendClientMessages` and the archive

`SV_SendClientMessages` (0x817afee) makes two passes over the slots, both
in slot order. INFERRED (control flow):

1. Each slot whose state is not 0 and whose `nextSnapshotTime` (slot offset
   0x21464) has come: with netchan fragments left (offset 0x48 not 0) it
   sends the next one at once (0x8178672) and sets the next time from the
   rate, `(min(len, 1500) * 1000 + 48000) / rate`. Without fragments it
   marks the slot, and for a client at `CS_ACTIVE` or a zombie builds its
   snapshot (0x817a258).
2. Each marked slot: a fresh message, then for `CS_ACTIVE` or a zombie the
   server commands and the snapshot (0x8179b0e, 0x8179c62), then 0x817ad58,
   which writes the download block for any state but the zombie's, ends and
   sends the message; then 0x817bab2.

So a frame's fragments (of a gamestate or a large snapshot) all go out
before any slot's new message, and inside each pass slot 0 comes first
whatever its state. INFERRED (the two passes). Live:

- A probe held at `CS_CONNECTED` at slot 0 (a relay passed only its
  out-of-band packets; `status` read `CNCT`) and a probe at slot 1. In 299
  of the 310 frames that held a message for both, slot 0's 9-byte message
  went out first. The other 11 were slot 1's connect (the packet handler's
  own send) and the ten frames that carried a fragment of slot 1's
  gamestate (1310 bytes each, then 1250 and 764): the fragment went first.
  VERIFIED live.
- A zombie at slot 0 and a probe at slot 1: the zombie's message went first
  in all 7 of its frames. VERIFIED live.
- The gamestate's fragments went out 347 to 353 ms apart on loopback.
  VERIFIED live.

The archive is the tail of `SV_SendClientMessages`: when `sv.state`
(0x13e77f80) is 2 it copies the frame's snapshot into the archive ring.
INFERRED (control flow). Its messages are VERIFIED there:
`SV_ArchiveSnapshot: ignoring snapshot because it overflowed.` (0x8232d00,
referenced at 0x817b6c4) and `svs.nextArchivedSnapshotFrames wrapped`
(0x8232cd8, at 0x817b5d7). So each frame archives after its own messages:
`ARCHIVE_AFTER_MESSAGES` holds, and with section 1 step 7 there is no
archive between frames. INFERRED.

## 5. The heartbeat

`SV_MasterHeartbeat` (0x81780e4) sends only when the dvar at 0x13fa5c80
reads 2 and `svs.time` has reached the next beat, which it then sets 180000
ms on. INFERRED (control flow). That dvar is `dedicated`, an enum of
`listen server`, `dedicated LAN server`, `dedicated internet server`
(registered at 0x8121cc6), and the strings are `Sending heartbeat to %s`
(0x823279f) and `heartbeat %s` (0x82327b8). VERIFIED. Yet each `+set
dedicated 1` run here sent one datagram to port 20810, as `cod4-handshake.md`
1 saw. VERIFIED live. Why is open.

## 6. A hitch: one message per owed frame

The server was stopped with `SIGSTOP` for 150 ms and resumed, ten times,
1.5 s apart, with one spectator probe in the world (`sv_fps` 20, loopback):

- Each resume was followed by three messages (four after the two 202 ms
  stops) sent within 0.05 ms of each other (the `lo` log: 8145.52, 8145.56,
  8145.57 ms), their snapshots' `serverTime`s 50 ms apart. VERIFIED live.
- Over the whole run every snapshot's `serverTime` stepped 50 past the last
  (597 of 598; the other, 250, is the first snapshot after the gamestate).
  VERIFIED live.

A server that sent once per `SV_Frame` would have sent one message per
resume, its `serverTime` 150 or 200 past the last. This is section 1 step 7
seen from the wire.

## 7. What vcod's engine does with it

`Cod4Game` sets:

| Const | Value | Rests on |
|---|---|---|
| `HEAD` | `HeadOrder::PingsBotsCs` | section 1 |
| `POST_EACH_FRAME` | true | section 1 step 7, section 6 (live) |
| `THINK` | `ThinkTiming::OnArrival` | section 2 |
| `MIN_FRAMES` | 0 | section 1 step 3 |
| `ARCHIVE_AFTER_MESSAGES` | true | section 4 |

Zombies are freed in `SV_CheckTimeouts` and sent on their slot's turn in the
one `SV_SendClientMessages` pump (section 3), as on CoD2.

`engine::send_messages` follows section 4's two passes under
`GameModule::FRAGMENTS_FIRST`, which only `Cod4Game` sets: every due slot's
fragment in slot order, then the marked slots' new messages. CoD1 and CoD2
keep one pass.

## 8. `sv_fps`

### 8.1 The dvar

`SV_Init` registers `sv_fps` (name 0x82317c1, description `Server frames
per second` 0x82317a8) through the int registrar 0x81a2596 with default
20, minimum 10, maximum 1000 and flags 0, and keeps its pointer at
0x13ed7bd0. VERIFIED (the immediates at 0x81735a0..0x81735d4). Flags 0:
no latch. A query prints `"sv_fps" is: "30^7" default: "20^7"` and
`Domain is any integer from 10 to 1000`; `sv_fps 5` and `sv_fps 2000`
print `'5' is not a valid value for dvar 'sv_fps'` with the domain and
leave the value as it was. VERIFIED live (rcon).

`SV_FrameInternal` reads it on every call (0x81770c4, section 1 step 3).
INFERRED. A change takes the next frame: an rcon `sv_fps 40` on a server
started at 30 stepped the next snapshot 25 past the last, and `sv_fps 20`
after it 50. VERIFIED live.

### 8.2 What it scales

The frame is `1000 / sv_fps` in integer milliseconds (0x81770c4's
`idiv`). INFERRED. Live, loopback,
`mp_crash` `war`, one `cod4_probe` on axis with `snaps 20`
(`play-1.7-svfps40.txt` is the 40 run's first 8.5 s):

- At 40 every snapshot's `serverTime` stepped 25 past the last (995 of
  996; the other, 175, is the first after the gamestate), at 30 33 (the
  first 198). VERIFIED live. Section 6 has 20's 50 and 250.
- A loopback client is a LAN one, paced by nothing (section 4), so it
  got a message every frame whatever its `snaps`: 40 a second at 40.
  VERIFIED live. Off the LAN `snapshotMsec` is `1000 / snaps` with `snaps`
  clamped to 30 at most, 1000 for `snaps` 0 or less, and no `sv_fps` term
  (`SV_UserinfoChanged`, 0x81704b5..0x81704d4). VERIFIED. Off the LAN a
  `snaps 20` client got every other frame at 40, 20 a second (section
  12). VERIFIED live.
- `G_RunFrame` (0x80b61fc) bumps `level.framenum` (0x836f8a8), moves
  `level.time` (0x836f8ac) to `level.previousTime` (0x836f8b0), takes the
  frame's `svs.time` as `level.time` and stores the difference as
  `level.frametime` (0x836f8b4). INFERRED (the stores at 0x80b620b..
  0x80b622b).
- A script `wait` counts frames: `showClientScoreBar(5.0)`
  (`_hud.gsc`), which sets `ui_score_bar` 1 at the spawn and 0 after its
  `wait`, sent the 0 2500 ms of level time after the 1 at 40 (35975 to
  38475) and 3300 ms at 30 (35907 to 39207): 100 frames each. VERIFIED
  live. `cod4-gsc.md` 4 has the rounding to frames.

The other readers of the dvar, each read off its arithmetic:

- 0x80a2a54, the antilag: a shot is rewound only when it is older than
  `1000 / sv_fps` and no older than 400 ms. INFERRED.
- 0x81798ca, the walk for a client's position at a time: `1000 / sv_fps`
  and `400` over it. INFERRED.
- 0x81795fa and 0x817a30f turn an age in ms into archived frames,
  `ms * sv_fps / 1000` (the 0x10624dd3 multiply), against a ring of 1200
  frames (0x4b0). INFERRED.
- 0x817968c turns frames back into ms, `frames * 1000 / sv_fps`.
  INFERRED.
- 0x8178993 and 0x817b2b7 copy the value into a block at 0x13f181dc beside
  `svs.time`; what reads it is open. INFERRED.

`level.frametime` has six readers besides its store. VERIFIED (the loads
at 0x80a4838, 0x80b62c6, 0x80caa15, 0x80d113f, 0x80d14bf, 0x80d1a97).
0x80a4838 hands it to the end frame's controller setup, and 0x80b62c6
hands it, as seconds (`* 0.001f`, 0x8209640), to a per-entity call in
`G_RunFrame` (0x817c360). INFERRED. 0x80d113f, 0x80d14bf and 0x80d1a97
are vehicle code: its step in seconds and a vehicle gun's `fireTime -=
frametime`. INFERRED (`G_VehEntHandler_Think`).

What stays 50 whatever the dvar:

- `turret_track`'s fire timers: `fireTime -= 50` at 0x80b7bec, 0x80b7c22
  and 0x80b8f37. VERIFIED (the `sub $0x32`s).
- `turret_think_client` runs from each gunner's `ClientEndFrame`, every
  frame, so a mounted gun fires faster in level time above `sv_fps` 20.
  INFERRED.
- `nextthink = level.time + 50` at 0x809c6ed, 0x80a03c0, 0x80b71ad,
  0x80b753f, 0x80b8ebb, 0x80ba20f, 0x80ba9d8, 0x80bab06, 0x80cdb76,
  0x80d12ff and 0x80d1f00 (each `add $0x32` stored at entity offset
  0x19c). VERIFIED. Those thinks run on the first frame 50 ms on.
  INFERRED.
- `G_ExplodeMissile`'s smoke grenade still in the air: `nextthink = 50`,
  not `level.time + 50` (0x80940f1, after the 60000 ms age test at
  0x80940ea). VERIFIED. It is due again on the next frame. INFERRED.
- A missile's bounce reads `level.previousTime` (0x80930e3, 0x8094702,
  0x80949fe, 0x8094c8c, 0x8094d7a), not `level.time - 50`. VERIFIED (the
  loads).
- The rocket's `0.05` steps (the missile trajectory step 0x8095928 and its
  steering) read neither clock. INFERRED (no `level.frametime` read in
  0x8095928..0x8098832).

### 8.3 What vcod does with it

`Cod4Server::frame_ms` reads the dvar each frame (out of the domain it
reads 20, and the console refuses such a value with retail's text), and
`GameModule::frame_step_ms` and `wall_frame_ms` step `svs.time` and the
frame loop's slot by it. The level keeps `sv_fps`, `level.previousTime`
and `level.frametime` (`Cod4Level::set_sv_fps`, `previous_time`,
`frame_time`), and from them:

| What | Reads |
|---|---|
| The VM's `wait` | frames of `1000 / sv_fps` (`Vm::set_frame_ms`), set at the load from the dvar |
| The antilag's age floor, its walk, its archive | `1000 / sv_fps`, frames back by `age * sv_fps / 1000`, one second of frames |
| The killcam's look back | ten seconds of frames |
| The bodies' anim swing and controllers | `level.frametime` |
| A missile's bounce and land time | `level.previousTime` |
| A smoke grenade's retry | `nextthink` 50 |
| A mounted gun's fire timer | 50 a frame |
| A helicopter's think | every 50 ms of level time, 0.05 s a think |

The helicopter's think (0x809fbd6) sets `nextthink = level.time + 50`
(0x80a03bb) and reads no `level.frametime` (none of the seven loads lies
in it or the missile and vehicle-AI code before 0x80a4838), so its move
is a fixed step a think. INFERRED. That `Helicopter_Think` and
`VEH_UpdateMoveToGoal` step 0.05 under that think is INFERRED too, not
yet confirmed on 1.7. vcod's
helicopter thinks on the first frame 50 ms past its last
(`Heli::next_think`), 0.05 s a think: every frame at 20, every other one
at 40. The `level.frametime` readers at 0x80d113f..0x80d1a97 belong to
the ground vehicles (`G_VehEntHandler_Think`), which no stock
MP map spawns. INFERRED.

The bots' brain, its timers and the nav graph's walks were built on a 50
ms tick, which retail has no counterpart of. An `SV_Frame` runs a think
for each 50 ms of level time its frame covers, each on its own clock
(`Cod4Bots::think_times`): one a frame at 20, one every other frame at
40, two a frame at 10, so a bot's cmds stay the 50 ms its walks were
proved with. `bot_match GAME=cod4` (mp_crash `war`, 6 bots, seeds 1 and
2, 300 s of level time) printed the same at 20 before and after; at 10,
where before each frame gave one 100 ms cmd:

| sv_fps 10 | kills | hits | rounds | throws | mantles | walked u/s |
|---|---|---|---|---|---|---|
| one think a frame | 33, 35 | 129, 133 | 490, 408 | 13, 15 | 27, 39 | 82, 83 |
| a think each 50 ms | 43, 34 | 154, 127 | 645, 488 | 19, 21 | 25, 55 | 87, 97 |

At 20 the same seeds give 39, 56 kills and walk 73, 101 u/s.

The first snapshot after the gamestate goes out in two fragments, and
the next message waits out the rate on the last one, `rate_msec(len,
sv_maxRate 5000)` (section 4): retail's last fragment was 700 bytes,
149 ms, so the next snapshot came 175 after the first at 40 (fragments
at 33400 and 33425, then 33575) and 198 at 30. VERIFIED live (the
fragment sizes and times). vcod's was 755 bytes, 158 ms, so 200 at 40.
Field by field, against the capture's first snapshot (VERIFIED live):

- The team menu's spectator reads `moveSpeedScaleMultiplier` 1:
  `ClientEndFrame` copies the session's into the playerstate for every
  session, not only a player's. vcod writes it at the end frame's head.
- The connect's `v ui_3dwaypointtext "1"` and `v ui_deathicontext "1"`
  (`_menus.gsc`'s `onPlayerConnect`, on `connecting` after the callback's
  `waittillframeend`) went out ahead of the gamestate, whose command
  sequence reads 2: the probe's seven stats packets were answered 4 to 9
  ms apart, so two frames (27 and 48 ms, each a 9-byte message) ran
  between the connect and the gamestate. vcod answered all seven within
  2 ms, the gamestate went before any frame, and the two commands rode
  the first snapshot instead: about 60 bytes, the rest of the 55. Where a
  frame runs during the stats, as in `play::cod4`'s
  `cod4_live_first_snapshot_as_retail`, vcod's gamestate reads 2 and its
  first snapshot is retail's word for word but `commandTime`. INFERRED
  (the order is the packet timing, not a rule).

Off the LAN, `sv_fps` and `snaps` together set the rate (section 12).

`play::cod4`'s `cod4_live_sv_fps_40_frames_and_waits_as_retail` replays
`play-1.7-svfps40.txt` through the client and joins vcod-server at
`sv_fps` 40 the same way: both read steps of 25 and the 2500 ms wait.

## 9. Slow ticks

A soak (`cod4-map-sweep.md`, "The soak") saw three vcod-server ticks of
101 to 125 ms over 105 map and gametype pairs. This section is vcod's own
tick, measured; retail has no counterpart. The runs are on a many-core
machine shared with other jobs, each pinned to cores 0-7 (`taskset`)
under a memory cap, and each number carries its own label.

### 9.3 The instruments

- `vcod_server::tick_profile`: a `phase` guard times a part of the tick
  per thread, nested parts named `outer/inner`: `console`, `packets`,
  `head` (`head/pings`, `head/bots` with `bots/manage`, `bots/nav tick`,
  `bots/commands and inputs`, `bots/sense`, `bots/deal` (with `deal/board`,
  the threat boards' writes), `bots/bodies and paths`, `bots/covers`
  (pass 2's cover looks), `bots/plans` (the per-bot plans on the pass's
  threads, docs/dev/server-tick.md), `bots/cover and vantage`, `bots/goal`,
  `bots/route` (the plan budget), `bots/probes`, `bots/think`, `bots/land`,
  `bots/moves`,
  `head/configstrings`), on CoD1 `console/map_restart` (`/load`,
  `/settle`, `/reenter`; the level load's `load/compile`, `load/spawn`
  with its `spawn/*` parts, `load/bootstrap`, cod11-map-cycle.md 4.9),
  on CoD2 `console` with a load's `load/carry`, `load/drop level`,
  `load/read and parse`, `load/world`, `load/clip`, `load/collision world`,
  `load/mantle anims`, `load/static models`, `load/combat and anims`,
  `load/spawn frames`, `load/baselines and pure` and `load/connect`,
  `frame` (`G_RunFrame`:
  `frame/touch triggers`, `frame/scripts`, `frame/script ops`,
  `frame/entities`, `frame/trace bodies`, `frame/mantle and hud`,
  `frame/end frames`, `frame/vote and archive`, `frame/flush` with the
  `game log` write; on CoD1 `cmds` (the packets' cmds, thought in the
  frame) ahead of it and `frame/scripts`, `frame/spawns and ops`,
  `frame/entities`, `frame/end frames`, `frame/vote`,
  `frame/configstrings` (the table copy, the cvar mirror, systeminfo and
  serverinfo) and `frame/commands`; on CoD2 `frame/drops`, `frame/scripts`,
  `frame/test clients`, `frame/mantle and weapons`, `frame/missiles`,
  `frame/corpses`, `frame/spawns`, `frame/script ops`, `frame/end frames`
  with `end frames/animate`, `end frames/look at`, `end frames/spectators
  and turrets` and `end frames/entity states`, `frame/identify`,
  `frame/vote`), `frame out`, `timeouts`, `messages` (`messages/snapshot`,
  `messages/snapshot world`; on CoD1 `messages/begin`, the frame's world,
  and each entered client's `messages/snapshot` with
  `messages/snapshot/cull` and `messages/snapshot/write`), `archive`,
  `heartbeat`. Every game's script
  pass splits into `scripts/threads` (`threads/client events`,
  `threads/notifies`, `threads/triggers`, which runs the woken threads,
  and `threads/vm`) and `scripts/entity pass`; a script trace into
  `bullet/world`, `bullet/models` (`models/script`, `models/vehicles`)
  and `bullet/bodies`; CoD2's locational trace into `trace/world`,
  `trace/statics`, `trace/entities` and `trace/bodies` (`bodies/pose`,
  `bodies/bones`). Off it costs a relaxed load a phase.
- `tick_profile::Split` splits a tick's wall time off
  `/proc/thread-self` into run (on a CPU), queued (runnable, no CPU),
  asleep (the rest), minor and major faults and voluntary switches, and
  where the kernel lets a process count itself (`perf_event_open`) the
  user-space instructions the ticking thread retired (`M insns`), which a
  loaded machine moves far less than the run time (9.1).
- `tick_profile::Watch` samples, every millisecond of a tick, the ticking
  thread's kernel wait channel and the syscall every other thread of the
  process is in.
- `vcod-server` with `VCOD_TICK_PROFILE_MS=<ms>` logs each tick past it;
  `bot_match SPIKE_MS=<ms>` (any game) prints them (`RESTART=<n>`
  on CoD1 and CoD2 runs a `map_restart` every `n` ticks, a spawn wave
  each); the
  soak logs every
  tick past `VCOD_SOAK_TICK_LOG_MS` (100), with `VCOD_SOAK_TICK_WATCH=1`
  the waits, and `VCOD_SOAK_CLIENT_LOG_MS` the client's slow frames
  beside them, all stamped with the seconds since the process started.

### 9.4 The server alone

| run | ticks | past 20 ms | worst outside a load |
|---|---|---|---|
| `bot_match` mp_citystreets `war`, 8 bots, `SPIKE_MS=0` | 1200 | 0 | 11.0 ms (p50 2.5, p99 7.3; 1.5 minor faults a tick) |
| `bot_match` mp_citystreets, mp_shipment `war`, 12 bots, `JOBS=2` | 12000 | (none past 40) | under 40 |
| `bot_match` mp_crash, mp_strike, mp_vacant, mp_overgrown, mp_crossfire, mp_pipeline `koth`, 12 bots, `JOBS=2` | 18000 | 23 | 26.9 ms |
| `vcod-server --game cod4 --bots 8 --bots-shoot`, mp_citystreets then mp_strike `war` (2 min limit), `VCOD_TICK_PROFILE_MS=20`, 9 min | about 10000 | 2 | none |

- The 23 ticks of 20 to 27 ms were all on a CPU (asleep under 1 ms, no
  fault), in the bots' pass: `bots/probes` (the drop and lob probes and
  the game's pre-think) up to 22.2 ms over 12 bots, `bots/route` up to
  16.1 ms, `bots/moves` up to 12.4 ms. Under the 50 ms frame.
- The two the live server logged were its map loads (the `console`
  phase): 634 ms and 789 ms, the second with 24944 major faults reading
  the next map's zones. The soak and `bot_match` leave a load out, as a
  client sits behind its loading screen through retail's.
- The live server built each map's nav graph in the background while its
  bots played: no tick of either build passed 20 ms. `bot_match` with two
  jobs ran one match's ticks beside the other's graph build in one
  process: nothing past 27 ms.
- No logged tick named the `game log`, `timeouts` or `heartbeat` phase
  (a phase under 1 ms is left off the line), and none grew with the
  level's age.

### 9.5 The soak's spikes

The soak's server shares its process, and eight cores, with a client and
lavapipe. Four soak runs (`tools/cod4_soak.sh`):

| run | pairs | ticks past 25-40 ms | worst | where |
|---|---|---|---|---|
| one map a process, mp_citystreets, mp_shipment, `war` `sd`, log past 40 | 4 | 0 | - | - |
| two maps a process (`PAIR=2`), six maps, `war` `sd` `koth`, log past 15 | 18 | 12 past 30 | 84.7 ms | 5 s or 35 s into a level |
| `PAIR=2`, four maps, `war` `sd`, run stamps | 8 | 9 past 25 | 76.6 ms | all at 36.5 to 36.6 s into the process |
| `PAIR=2`, mp_bog, mp_strike, 1 min levels, the watch on | 4 | 7 past 25 | 71.4 ms | all at 6.7 to 8.2 s into the process |

- Each one came within two seconds of a client joining a level, on both
  servers of the process at once: the second job's client joining at 36.6
  s stalled the first job's server (35.7 s into its level) and its own
  (5.6 s into its). Past the joins nothing passed 25 ms.
- Their time was asleep, not work: 18 to 66 ms asleep with 100 to 200
  minor faults, against 1.5 faults a tick alone; the phase it landed in
  varied (`frame/scripts`, `frame/end frames`, `frame/vote and archive`,
  `head/configstrings`, `bots/cover and vantage`).
- The watch: the server thread waited in `lock_mm_and_find_vma` (a page
  fault waiting for the address space's lock), `do_mprotect_pkey` (its
  own allocator growing its heap) and `futex_wait`, while the client's
  threads (lavapipe's inherit the client thread's name) sat in `mprotect`
  (syscall 10) for most samples, and in `brk` (12). A join builds the
  level's pipelines and prewarms its models and effects
  (`Cod4Client::prewarm`). That lavapipe's shader compiles and the
  client's allocator are the `mprotect` callers, and that each holds the
  process's `mmap_lock` for writing while every other thread's page
  fault and heap growth waits on it, is INFERRED: the watch sees the
  syscall, not its caller.
- The scope saw no `memory.high` event and no CPU throttling
  (`memory.events`, `cpu.stat`) in any of them.

So the soak's stalls are the harness: a dedicated vcod-server shares its
address space with no client and no software renderer. The first soak's
three (mp_citystreets `war` 73 s and `sd` 6 s, mp_shipment `war` 10 s)
were not reproduced; two came 6 and 10 s into a level, where its
client joins, and fit this. The one 73 s in is not explained (INFERRED
that it is the same: the client's first draw of something lavapipe had
not compiled).

The soak's table counts the stalls past 100 ms on a CPU apart (`server
stalls, on CPU`): a stall there is the server's own work.

### 9.6 Long runs, past 40 ms

Server alone, the same core pinning, every tick past 40 ms logged
(`SPIKE_MS=40`, `VCOD_TICK_PROFILE_MS=40`); `bot_match`'s first tick
of a level, which waits on the graph it asks for, is left out. VERIFIED
(the runs' logs).

| run | level time | ticks past 40 ms | what they were |
|---|---|---|---|
| `bot_match GAME=cod4` `war`, 12 bots, mp_citystreets, mp_crash, mp_strike, mp_backlot, mp_bog, mp_shipment, 12000 ticks each | 60 min | 6 | the rotation's map load (`console` 349 to 374 ms), one a match |
| the same six maps, `sd` | 60 min | 44 | 5 map loads; 39 round restarts, 83 to 101 ms on a CPU |
| `vcod-server --game cod4 --bots 8 --bots-shoot`, `war` 3 min limit, 11 min each on mp_citystreets, mp_crash, mp_strike | 33 min | 6 | the rotation's map load (`console` 599 to 869 ms), two a map |

- Nothing else passed 40 ms: no tick of a level in play, none growing
  with the level's age, no `bots/*` part past 10 ms.
- The round restart was `fast_restart`'s `console` (67 to 83 ms) plus the
  frames it owed. Its phases put 57 to 65 ms in reopening `main/`'s iwds
  for the scripts' file reads (24243 files indexed), 6 to 10 ms in the
  scripts' `G_InitGame`. The level's zones keep the opened set
  (`Cod4Zones::iwds`): the same 4000 ticks of mp_shipment and mp_crash
  `sd` then restart in 32 to 39 ms, with the same kills, hits and
  rounds.
- So 73 s into a `war` level the server alone does nothing past 40 ms:
  the first soak's 73 s tick stays unreproduced, and this section's
  harness reading (the client's draws in the same process) is the one
  left standing. INFERRED.

### 9.7 The spawn wave

A live CoD2 server with bots logged a 113 ms tick whose `frame` was
103.9 ms with only 8.4 ms named (`models/script` x992), on a CPU, 1548
minor faults. The phases above, added for it, name the rest. VERIFIED
(the `bot_match` logs below, `GAME=cod2 RESTART=20`, seed 1).

- It is the frame every player spawns in: a level's start or a
  `map_restart`. Each spawn runs the gametype's spawn script, and
  `getSpawnpoint_DM` and `_NearTeam` (`maps/mp/gametypes/_spawnlogic.gsc`,
  CoD2's `iw_*.iwd`) weigh every spawn point against every other player,
  then sight-check up to 15 of them with `bulletTracePassed`
  (`maxNumSightChecks = 15`). VERIFIED (the script). Retail runs the same
  script and traces in that frame. INFERRED.
- mp_toujane `dm`, 60 bots, the wave's frame: about 180 ms on a CPU,
  2735 minor faults. `frame/scripts` (`threads/triggers`, the woken spawn
  threads) holds two thirds of it, `end frames/look at` the rest. Timed
  per builtin for one run: 70379 `distance` and 54688 `distanceSquared`
  calls, 905 script traces (845 `bulletTracePassed`); the builtins all
  together under a fifth of the script time, the interpreter the rest.
  VERIFIED (the logs). The 113 ms tick fits a server near 64 clients,
  15 traces a spawn. INFERRED.
- `end frames/look at` is `ClientEndFrame`'s crosshair trace, 15000 units
  a client: its time is `trace/bodies`' `bodies/pose`, every body's
  skeleton built once a frame on the first trace near it
  (`G_DObjCalcPose`, lnxded 0x811e3c0): 95 of the 103 ms, in 80 calls
  for 60 bodies. VERIFIED (the logs).
- Each script trace walked every entity for the `script_model`s
  (`GameHost::placed_script_models`, cod11-combat.md 2.7). That walk is
  now kept until `ObjectTable::edits` moves (a spawn, a free, any
  `get_mut`), and the origin, angles, unlink, `takedamage` and contents
  are still read per call: 91% of the wave's calls reuse it,
  `models/script` fell from 2.5 to 0.6 ms a tick on average. The wave's
  CPU time stays within its spread (seven waves, 162 to 191 ms before,
  150 to 181 after): the interpreter is the wave. VERIFIED (the logs).
- The same wave on CoD4 (mp_crash `war`, 40 bots, the prematch's end,
  tick 60) spent 74 ms of a 120 ms `frame/scripts` in 37880 `tableLookup`
  calls, each a walk of the table's rows. A per-column index (each cell's
  lowercased text to its first row, `Cod4HostState::table_index`) gives
  the walk's row: 24 ms. VERIFIED (the logs). CoD1 1.1's `dm` on
  mp_carentan, 40 bots, has no wave past 30 ms (`frame` max 27.5 ms).
  VERIFIED (the logs).
- Every pair of runs, CoD1, CoD2 (`dm`, `tdm`, `sd`, `ctf`, `hq`) and
  CoD4, printed the same `DIGEST=1` line before and after. VERIFIED.
- Left then: the interpreter's cost per op and the bodies' pose builds. A
  field read (`GameHost::get_field`'s route, `fields::route_entity_cod2`)
  was 13% of the script's samples. INFERRED (75 gdb stack samples of a
  dev build).

#### 9.7.1 The interpreter and the host, made faster

A release build profiled with gperftools' CPU profiler (2 kHz, 24 waves
of the 60-bot mp_toujane `dm` run, `RESTART=5`) put the script pass's
samples in: the op loop itself (each op cloned out of the code, the
function's `Rc` cloned per op, the frame indexed again per access, a
`Vec` for every call's and builtin's arguments and a new frame's locals
and stack); SipHash of a name's text for every entity field route
(`fields::route_entity*`, 8%) and every builtin dispatch (`BuiltinSet::get`,
5%); and arrays as `BTreeMap`s (`Heap::get_index`, 6%). `end frames/look
at`'s `bodies/pose` was the hit rigs assembled again after every restart:
`PlayerRig::assemble` inflating the xmodels out of the iwds, 89% of
`body_pose`'s samples. On CoD4's mp_crash wave, once those were fast,
`notify` walking every thread for its endons and waiters was 43% of the
script's samples and the scheduler's pick, a minimum over every thread
each step, 39%. VERIFIED (the profiles).

What changed, none of it in what a script computes:

- `vm/interp.rs`: each op is matched by reference; the top frame's
  function is taken again only when the call depth moves, and the frame
  is held across the op, a call or return landing after it (`After`).
  A call's and a builtin's arguments are read in place off the caller's
  stack; a returned frame's buffers are reused (`Vm::frame_pool`). Two
  ints or two floats take an inline arm in `+ - * /` and the compares,
  the arm `eval_*` would take; an int condition skips `not_of`.
- `heap.rs`: an array holds its keys 0..n in a `Vec` and only the rest in
  the `BTreeMap` (`Elems`), walked in the same `ArrayKey` order; the
  first-write order `getArrayKeys` reads is written out only once an array
  stops being a list.
- The VM's maps hash with FxHash (`fxhash.rs`, in the crate: `vcod-gsc`
  still depends on `anyhow` and `log` alone).
- `vm/sched.rs`: a notify reads the threads registered on its (target,
  event) from `NotifyIndex`, and the pick reads `ReadyIndex` (the runnable
  threads by queue stamp, the parked by due time and turn); `threads`,
  in id order, is searched by bisection. An index holds every thread that
  could qualify and some that no longer do: each is checked against the
  thread, so the threads woken, killed and picked, and their order, are
  the walk's.
- `GameHost`'s `AtomMemo`: each atom's route, builtin handler, and
  whether its read is the route alone (every name outside
  `PLAIN_EXCEPT`), worked out once per interner (`Interner::id`) and
  profile.
- CoD2's `map_restart`, `map` of the same paks and `fast_restart` carry
  the hit rigs (`Cod2Init::rigs`), and the `fast_restart` the xmodel
  caches (`Carry::models`). A rig assembles on a body's first trace, after
  the load took its referenced iwds (`pure_lists`), so the reads it skips
  flagged nothing a client is sent. INFERRED (the load's order). Every
  datagram an observer was sent through four `map_restart`s on mp_toujane
  `dm` and `sd` hashed the same before and after (`NETDIGEST=600`).
  VERIFIED.

Before (the base) and after, run in turn twice each on the shared box,
seed 1; the wave's CPU ms is `tick_profile::Split`'s run time (nothing
queued), the ticks `TICKSTATS=1`'s ms a tick. VERIFIED (the logs).

| run | wave CPU before | after | ticks p50 / p99 / max before | after |
|---|---|---|---|---|
| CoD2 mp_toujane `dm`, 60 bots, `RESTART=40`, 200 ticks | first 112-133, restarts 110-142 | first 72-77, restarts 49-61 | 9.0-9.2 / 128-135 / 144-149 | 7.9-8.3 / 118-126 / 141-157 |
| CoD2 mp_carentan `tdm`, 12 bots, `RESTART=40`, 240 ticks | under 15 | under 15 | 1.22-1.26 / 192-197 / 199-205 | 1.15-1.17 / 169-193 / 201-226 |
| CoD4 mp_crash `war`, 40 bots, 400 ticks (prematch end, ticks 60 and 62) | 30-32, 27-34 | 25-26, under 15 | 5.4-5.7 / 9.1 / 30-34 | 3.9-4.1 / 6.6 / 25-26 |
| CoD1 1.1 mp_carentan `dm`, 40 bots, 400 ticks | none past 15 | none past 15 | 8.4-8.7 / 13.4-13.7 / 15-22 | 7.9-8.4 / 13.0-14.1 / 14-16 |

- On mp_toujane the wave's `frame/scripts` fell from 78-102 ms to 40-53,
  and a restart's `end frames/look at` from 29-38 ms to 1-4.4. The
  level's first wave still assembles the rigs. The ticks' p99 and max on
  CoD2 are the `map_restart` ticks themselves (the load: 112-157 ms, 92-111
  of it on a CPU), which this leaves alone.
- `tests/bench.rs` (`getSpawnpoint_DM`'s loops, 60 spawns over 40 points
  and 60 players, a table host): 57 ms before, 34 to 41 after, best of
  ten. VERIFIED (the runs).
- `DIGEST=1` matched before and after on CoD1 `dm` and `sd`, CoD2 `dm`,
  `tdm`, `sd`, `ctf` and `hq` (restarts every 150 ticks) and CoD4 `war`
  and `sd`, 600 ticks each, and on each run of the table. VERIFIED.
- Left: the level's first rig assembly (the xmodel reads), the restart's
  load, and the builtins themselves (`bulletTracePassed`'s traces,
  `getEntArray`'s walk of every entity). The first two are "The restart's
  load" below.

#### 9.7.2 The restart's load

A CoD2 `map_restart` (the console's, a full `SV_SpawnServer`) and a
`fast_restart` (the script's `map_restart(true)`, every `sd` round) both
ran the whole level load inside one tick. Its `load/*` phases on mp_toujane
`dm`, 60 bots: about 130 ms of `console`, of it `load/combat and anims`
27-37 ms (`mp/playeranim.script` and the animtree parsed twice, for the
hit poses and for pmove's anim table, every clip's length read),
`load/read and parse` 19-26 (the `.d3dbsp` inflated and parsed),
`load/clip` 19-24, `load/static models` 19-36 (the `misc_model` xmodels
and their triangle tree, joined after the script), `load/world` 6-12,
`load/collision world` 3-17, the script's compile, spawn and bootstrap
about 10 together, `load/drop level` 3, `load/spawn frames` 2-3.
VERIFIED (the logs).

What changed, none of it in what a level holds:

- `MapParts` (`game/cod2.rs`): the world, the clip map, the static
  models' collision, the hit poses' anim set (no clip loaded), pmove's
  anim table and the hit-location multipliers, built once per map and
  search path. The level keeps them and a `map_restart`, `fast_restart` or
  `map` of the same map takes them (`Cod2Init::parts`). Their reads went
  through a `pk3::ReadLog`, which `laps::par_map` carries into its
  workers; a reuse touches every path it logged, so the referenced iwds
  come out as a fresh read's. VERIFIED (`cod2::cycle_tests`, "a reload of
  the map reuses its parts": without the touches `iw_04` drops out of
  `sv_referencedIwds`).
- The weapon files (`Cod2HostState::weapon_files`, carried as
  `Carry::weapon_files` over the same paks): each of a level's 20
  `precacheItem`s read and parsed its file twice. A reuse touches
  `weapons/mp/<name>`. `precacheItem`'s time a level fell from 1.8 ms to
  0.26. VERIFIED (a per-builtin timer, not kept).
- The hit rigs (`PlayerRig::assemble_bones_with`): the server's rig takes
  each xmodel's bones alone and shares its parts between characters. The
  level's first wave spent 36-55 ms in `bodies/pose` inflating every LOD's
  `xmodelsurfs/` for meshes no trace reads; now 1.1-1.8 ms. VERIFIED (the
  logs). The dedicated server's surface loader reads nothing (cod2-protocol.md
  11.3), so retail's rig never fails on a mesh; vcod's no longer drops an
  attachment whose `xmodelsurfs/` does not parse. INFERRED.
- CoD1 and CoD4 share none of this load. CoD1's `map_restart` keeps its
  map, area tree and compiled scripts (`Carry`, cod11-map-cycle.md 4.7)
  and CoD4's `fast_restart` its zones and iwds (`Cod4Zones`, "Long runs,
  past 40 ms" above). VERIFIED (the code).

Before (the base) and after, two runs each in turn, seed 1, `SPIKE_MS=15`,
on the shared box at a load average of 100 to 110: the ms below are on a
CPU (`tick_profile::Split`'s run), as the wall times ran 1.5 to 4 times
that with the queueing. VERIFIED (the logs).

| run | restart tick before | after | first wave before | after | p50 before | after |
|---|---|---|---|---|---|---|
| CoD2 mp_toujane `dm`, 60 bots, `RESTART=40` (`map_restart`), 200 ticks | 116-138 | 30-48 | 113-132 | 74-80 | 25-36 | 23-26 |
| CoD2 mp_carentan `tdm`, 12 bots, `RESTART=40`, 240 ticks | 134-172 | 37-54 | 14-16 | 5, under 15 | 3.2-5.8 | 5.5-6.1 |
| CoD2 mp_toujane `sd`, 24 bots, 4000 ticks (each round's `fast_restart`) | 106-128 | 25-38 | 43-45 | 20-21 | 4.0-5.7 | 3.8-9.7 |
| CoD4 mp_crash `sd`, 12 bots, 4000 ticks | 46-55 | 32-47 | - | - | 4.1-6.8 | 4.8-6.6 |
| CoD1 1.1 mp_carentan `sd`, 12 bots, 3000 ticks (`console/map_restart`, wall) | 29-36 | 27-32 | - | - | 6.9-7.7 | 7.6-8.6 |

- The p50s moved with the box's load, not the change, and CoD4's and
  CoD1's rows, whose load paths the change leaves alone, are the spread.
  INFERRED.
- Single runs while the box was quieter (the after one at a load
  average of 27) put mp_toujane `dm`'s restart tick at 107-128 ms of wall
  time before and 21-30 after, and its restart wave at 44-45 ms after.
  VERIFIED (the logs).
- `DIGEST=1` matched before and after on every run of the table, and
  `NETDIGEST=600` with it through four `map_restart`s on CoD2 mp_toujane
  `dm` and `sd` (12 bots, 600 ticks) and through the `sd` rounds of CoD1
  1.1 and UO mp_carentan (12 bots, 3000 ticks). VERIFIED.
- Left: CoD2's spawn wave, 40-45 ms at 60 bots, of it 14 ms in builtins
  a level (`bulletTracePassed` 4.3-4.9 ms over 845 calls, `getEntArray`
  1.7 ms over 511) and the interpreter the rest; and the restart's own
  15-20 ms of `console` (`load/spawn` 3, `load/collision world` 2.5-4.4,
  `load/drop level` 2-3.7, a `map_restart`'s compile 1.7, the spawn frames
  1.7). VERIFIED (the logs, a quiet box). 9.1 takes up the builtins and
  the restart's tail.

### 9.1 The wave's builtins and the restart's tail

The 60-bot mp_toujane `dm` run with a `map_restart` every 5 ticks
(`bot_match GAME=cod2 RESTART=5 TICKS=200 SPIKE_MS=10`, seed 1: 38
restarts, each with its wave three ticks on), profiled with gperftools'
CPU profiler at 2 kHz. Base and new ran side by side, so both saw the
same load. Sample counts, whole run, VERIFIED (the profiles):

| part | base | new |
|---|---|---|
| the level frame (`Cod2Level::run_frame`) | 2932 | 2835 |
| the script pass's builtins | 595 | 395 |
| `bulletTracePassed` | 260 | 157 |
| `getEntArray` | 102 | 21 |
| the script models' xmodel loads (`GameHost::xmodel_tris`) | 92 | 0 |
| `Combat::sync_weapons` (the weapon files read a third time) | 81 | 22 |
| the restart (`drain_console`) | 766 | 569 |

- `getEntArray` walked every entity per call, 511 calls a wave, for the
  same few answers (`"player"` and the spawn points' classname). A
  walk's answer over an engine field is now kept (`GameHost::ent_arrays`,
  `EntArrays`) while `ObjectTable::edits` holds and that field's own
  `ObjectTable::slot_edits` reads what it was walked at. Three changes
  keep the counts still through a wave: a client field's, a script
  field's, an attachment's, a gun's loop sound's and a think check's
  reach (`ObjectTable::get_mut_quiet`) move neither; an engine field's
  write moves its slot's count alone (`get_mut_slot`); and the write
  takes the entity into or out of a kept answer over that slot
  (`EntArrays::wrote`), so a player's `noclass` to `player` keeps the
  `"player"` answer current. 478 of a wave's 508 calls are answered so.
  VERIFIED (a count, not kept). The answer is the walk's, in entity
  order. VERIFIED (`get_ent_array_answers_follow_the_table`, the digests
  below).
- `bulletTracePassed` without characters (`_spawnlogic.gsc`'s sight
  checks) stops at the world: a segment the world stops is not passed,
  and the entity pass after it could only shorten the segment
  (`combat::bullet_passed`). INFERRED (the pass's order, 2.7 of
  cod11-combat.md). The pass's model lookups still run
  (`GameHost::touch_shot_models`), as each model's first lookup in a
  level loads it and touches its reads. With characters the whole trace
  runs, as the bodies' poses and rigs build on it. VERIFIED (the code).
- The script models' collision and bounds caches went with the level on
  a `map_restart` or `map` (a load that clears the paks' referenced
  flags); only a `fast_restart` carried them. Each entry now keeps the
  paths its load flagged (`ModelReads`, through `pk3::ReadLog`), a load
  over the same paks takes the caches (`ModelCaches::for_reload`), and
  an entry's first use in the new level touches its paths
  (`GameHost::xmodel_untouched`), when the level's own load would have
  read them. VERIFIED (the code, the `NETDIGEST` runs below).
- `Combat::sync_weapons` parsed every registered weapon's file a third
  time each level (`vcod_cod2::weapon::load`). The parse rides on the
  registration's carried file (`WeaponFile::cod2_def`) and a reuse
  touches `weapons/mp/<name>` and `mp/playeranimtypes.txt`, the two
  files it reads. VERIFIED (the code).
- The restart parsed the map's entity lump four times past the spawn:
  the intermission view, the world's spawn spot, the bots' spawn points
  and the collision world's own read. The first three are parsed once
  per map's parts (`MapSpots`). The replaced level now drops at the next
  tick's `Cbuf_Execute` (`Cod2Game::retired`, the `drop level` phase),
  off the restart's tick. VERIFIED (the code, the logs).

Base and new side by side, two pairs, the 38 restart ticks' and the 38
waves' medians with their quartiles, on a CPU and in the ticking
thread's instructions, the box at a load average of 60 to 100. VERIFIED
(the logs).

| run | base | new |
|---|---|---|
| restart tick, ms on a CPU | 25.6 [22.7..28.4], 25.9 [23.9..27.0] | 17.3 [15.9..17.9], 16.9 [15.3..17.9] |
| restart tick, M instructions | 240 [238..242], 238 [236..240] | 161 [160..163], 162 [160..163] |
| wave, ms on a CPU | 56.8 [53.6..59.1], 56.9 [54.0..59.0] | 54.8 [53.2..56.8], 53.5 [49.5..55.3] |
| wave, M instructions | 802 [791..816], 805 [791..815] | 764 [751..777], 764 [750..780] |
| CoD4 mp_crash `war`, 40 bots, the wave (tick 60), M instructions | 234.7, 234.6 | 232.9, 232.0 |
| CoD1 1.1 mp_carentan `dm`, 40 bots, ticks 3 and 4, M instructions | 77.9 and 117.4 | 73.2 and 114.4 |

- The whole 200-tick run under `VCOD_BOT_THREADS=1`, counted around the
  process: 123.4 G instructions before (two runs within 0.1%), 118.7 G
  after; the same run with no restart, 88.6 G both. So a restart and its
  wave cost 13% fewer instructions. VERIFIED (the runs).
- The wave is the interpreter: 5% fewer instructions, inside its spread on
  a CPU. CoD4's and CoD1's waves share only `getEntArray`'s change and
  move by 1 to 4%; CoD1's ticking thread splits its bots' work with the
  pass's threads, so its count is the split's as much as the change's.
  INFERRED (the counts, the profiles).
- `DIGEST=1` and `NETDIGEST=600` printed the same lines before and after
  on CoD2 mp_toujane `dm` and `sd` (12 bots, `RESTART=150`, 600 ticks),
  `sd` over 3000 ticks of rounds (each round's `fast_restart`), `tdm` at
  60 bots (`RESTART=40`), CoD1 1.1 and UO mp_carentan `sd` (12 bots, 3000
  ticks), and `DIGEST=1` on CoD4 mp_crash `war` (40 bots, 600 ticks) and
  `sd` (12 bots, 4000 ticks), as on every run of the tables. VERIFIED.
- Left: the wave's interpreter (the op loop, 31% of the script pass's
  samples, and each entity field read's walk to its engine slot), the
  world's part of the sight traces (3.6% of the frame), and the restart's
  `load/spawn`, `load/compile` and `load/collision world`. INFERRED (the
  profiles).

### 9.2 The op loop

The 60-bot mp_toujane `dm` run with a `map_restart` every 5 ticks (as
9.1), profiled with gperftools' CPU profiler at 4 kHz over 600 ticks,
base and new side by side. In the base the script pass (`step_frames`)
took 6482 samples: the op loop's own 36%, with `Vec::push` and `pop` on
the frame's operand stack another 15% (each push a capacity check, each
length a load through the frame), builtins 12% (`bulletTracePassed` 4.5%),
entity field reads 9.7% (`GameHost::get_field`, two memo lookups and two
entity lookups a read). Each op's dispatch ran about 40 instructions
before its arm: the budget through a pointer, the frame stack's depth
checked again, the frame indexed again, the depth stored for the error
recovery (`Frame::op_base`), the code's and the line table's bounds.
VERIFIED (the profiles, the disassembly).

An op count (a counter in the loop, not kept) put 301 M ops in the run,
283 M of them in the 38 restarts and waves, about 7.4 M a wave:
`LoadLocal` 31%, `LoadField` 10%, `JumpIfFalse` 8%, `StoreLocal` 8%,
`Const` 7%, `LoadIndex` 6%, `Lt` 5%. The commonest runs were `LoadLocal;
LoadLocal; LoadIndex` (12.9 M, `spawnpoints[i]`), `Lt; JumpIfFalse`
(13.1 M), `LoadLocal; LoadLocal; LoadIndex; LoadField` (8.8 M,
`spawnpoints[i].origin`) and `LoadLocal; Const; Add; StoreLocal` (8.1 M,
`i++`), out of `_spawnlogic.gsc`'s loops: `getSpawnpoint_DM`'s
`distance(spawnpoints[i].origin, aliveplayers[j].origin)` with its
`maps\mp\_utility::abs` call, `positionWouldTelefrag` per spawn point and
`getAllOtherPlayers`' `add_to_array`. VERIFIED (the counts, the script).

What changed, none of it in what a script computes:

- `vm/interp.rs`: `run_ops` runs one frame's ops with its ip, stack depth
  and budget in locals, written back when it leaves; `step_ops` makes a
  call's or return's change to the frame stack (`Exit`). VERIFIED (the
  code).
- `bytecode::prepare`, at `Vm::install`: the stack walk `stack_depth` has
  always run there now answers each op's depth on entry
  (`Prepared::depths`) and the deepest (`Prepared::max_stack`). A frame's
  stack is sized to the deepest, so a push is a store, and an op that fails
  under the error recovery takes its depth from the walk, the depth every
  path to it agrees on; the gsc tests assert the running depth equals it
  at every op. VERIFIED (the code, the tests).
- Fused ops (`bytecode::fuse`, `Prepared::fast`): at each position the
  longest of 27 runs it names starts, as one op with its operands inline
  (`IndexLocalsField`, `LtSizeJumpIfFalse`, `StepLtSize`, `StoreLoad2`,
  `AndJump`, ...). `code` stays as compiled behind them, so a jump into a
  run's middle lands where it did. A fused op takes its fast path only when
  the budget covers its whole run and its values are ones it answers
  without failing (an array and a key, two numbers, a live entity);
  otherwise it runs its run's first op alone and the next op runs from
  `fast` as usual. The budget falls by the ops run, so a run cut by the
  budget stops where the ops one at a time stop. VERIFIED
  (`fused_runs_answer_as_their_ops_at_every_budget`: every budget up to
  the script's end, with and without the recovery, against the same script
  unfused).
- `GameHost`: one memo slot answers a read's route and its place in
  `PLAIN_EXCEPT` (`AtomMemo::read`), `origin` is told by that place, not by
  comparing the name's text, and `Host::get_live_field` answers the
  liveness and the field from one entity lookup (`is_live` and
  `get_field` were two calls and two lookups). VERIFIED (the code).
- `Heap::own`'s copy leaves room for one more element, `add_to_array`'s
  append. The entity field read and a builtin's queued spawns run out of
  the loop's body (`Vm::entity_field`, `Vm::run_builtin_spawns`).
  VERIFIED (the code).

Tried and not kept: a 16-byte `Op` (a thin box for `WaitTill`'s binds)
ran 4% more instructions, with its tag in a field's niche (three more
instructions a dispatch) and without (the ip spilled every op); unchecked
indexing of the stack, the
locals and the ops ran 7.5% fewer instructions and no fewer ms on a CPU,
and the crate has no `unsafe`. VERIFIED (the runs, the disassembly).

The 9.1 runs, base (bd2ce538b) and new side by side, two pairs, the 38
restart ticks' and 38 waves' medians with their quartiles, on a CPU and in
the ticking thread's instructions, the box at a load average of 40 to 45.
VERIFIED (the logs).

| run | base | new |
|---|---|---|
| restart tick, ms on a CPU | 16.0 [15.9..17.0], 16.0 [15.9..17.0] | 15.8 [15.0..16.2], 15.0 [14.9..15.9] |
| restart tick, M instructions | 161 [160..162], 161 [160..163] | 144 [142..146], 144 [142..145] |
| wave, ms on a CPU | 53.3 [50.6..55.8], 54.8 [53.2..56.3] | 31.4 [29.9..32.5], 31.6 [30.9..32.7] |
| wave, M instructions | 764 [751..778], 765 [752..779] | 373 [369..380], 374 [366..379] |
| CoD4 mp_crash `war`, 40 bots, the wave (tick 60), M instructions | 234.2, 233.6 | 210.0, 209.0 |
| CoD1 1.1 mp_carentan `dm`, 40 bots, ticks 3 and 4, M instructions | 72.8 and 130.6, 72.1 and 110.4 | 47.9 and 98.5, 48.3 and 108.8 |
| `tests/bench.rs`, best of ten, ms | 34.8, 36.5, 33.0 | 20.4, 21.2, 22.1 |

- The wave runs 51% fewer instructions and 42% fewer ms on a CPU. In the
  profiles the script pass fell from 6482 samples to 3625; its builtins
  held still (797 and 799), its entity field reads fell from 627 to 365,
  and the rest, the interpreter, from 5058 to 2461. VERIFIED (the logs,
  the profiles).
- The restart tick's 10% is its own scripts' run (the level's bootstrap
  and the gametype's `main`). CoD4's wave at tick 60 is half the bots'
  `bots/moves` (10 ms of its 24) and its scripts' host calls, so it moves
  by 10%. CoD1's tick 4 is its bots' pass split with the pass's threads,
  so its count moves with the split. INFERRED (the logs' phases).
- `DIGEST=1` and `NETDIGEST=600` printed the same lines before (master
  2127ded43) and after on CoD1 1.1 mp_carentan `dm` (12 bots,
  `RESTART=150`, 600 ticks) and `sd` (3000 ticks of rounds), UO
  mp_carentan `sd` (3000 ticks), CoD2 mp_toujane `dm`, `tdm`, `sd`, `ctf`
  and `hq` (12 bots, `RESTART=150`, 600 ticks), `sd` over 3000 ticks of
  rounds and `tdm` at 60 bots (`RESTART=40`), and `DIGEST=1` on CoD4
  mp_crash `war` (40 bots, 600 ticks) and `sd` (12 bots, 4000 ticks), as
  on every run of the table. VERIFIED.
- Left: the dispatch itself, one indirect jump an op (the `match` is 9%
  of the script pass's samples), the loop's locals spilled around its
  host calls, an entity field read's load of its engine slot
  (`read_route`), the builtins (`bulletTracePassed` 8% of the pass), and
  a thread's spawn (5.6%). INFERRED (the profiles).

## 10. Full servers, every game

Section 9's runs had 8 to 12 bots. This one fills the server: 24 bots on
each game's stock map, and 24 and 32 on two CoD4 maps, `war`. vcod's own
tick, measured; retail has no counterpart in it. The runs: the shared
many-core machine under a memory cap, one match a process
(`JOBS=1`), seed 1, 2400 ticks (2 minutes), tick 0 (the nav graph's
wait) left out.

### 10.1 The instrument

`bot_match TICKSTATS=1` (any game) prints each match's tick time (p50,
p90, p99, max and the slowest tick's phases) and every
`tick_profile` phase's mean and p99 a tick. `OBSERVERS=N` joins N
spectator clients at their own non-LAN addresses, for a server with
humans to build snapshots for: CoD1's and CoD2's over their clients'
wire code, CoD4's an in-process 1.7 client (`bot_match`'s `Spectator4`,
the join `vcod_cod4::net::conn` makes). With `OBSERVERS_PLAY=1` (CoD1,
CoD4) they answer the team and weapon menus and walk a canned circle,
so their snapshots are those of a body in the world. The probe pass splits into
`probes/pre-think`, `probes/drops and walls` and `probes/lob`.

Live, the same phases on a running server:

    VCOD_TICK_PROFILE_MS=15 cargo run --release -p vcod-server -- mp_crossfire \
      --game cod4 --game-dir <CoD4 install> --max-clients 32 --bots 24 --bots-shoot

logs every tick past 15 ms with its phases while a client plays on it.

### 10.2 Before and after

ms a tick, p50 / p99 / max. Before is the base, after the
change; each pair's `DIGEST=1` line is the same, so
every bot did the same thing on every tick. VERIFIED (the runs' logs).

| game, map, `GAMETYPE` | bots | before | after |
|---|---|---|---|
| CoD1 1.1 mp_carentan `tdm` | 24 | 5.1 / 15.4 / 29.2 | 3.9 / 7.0 / 9.0 |
| UO 1.51 mp_cassino `tdm` | 24 | 8.3 / 16.8 / 29.6 | 6.1 / 11.8 / 20.8 |
| CoD2 1.3 mp_toujane `tdm` | 24 | 10.4 / 16.9 / 30.2 | 3.4 / 5.6 / 11.1 |
| CoD4 1.7 mp_crossfire `war` | 24 | 17.8 / 32.0 / 50.8 | 11.9 / 19.5 / 28.5 |
| CoD4 1.7 mp_crossfire `war` | 32 | 28.6 / 49.1 / 111.3 | 18.0 / 30.9 / 60.4 |
| CoD4 1.7 mp_crash `war` | 24 | 8.8 / 22.1 / 35.2 | 4.6 / 9.0 / 20.0 |
| CoD4 1.7 mp_crash `war` | 32 | 12.5 / 20.7 / 27.3 | 5.5 / 10.2 / 27.1 |

`sv_maxclients` takes 32 on vcod-server (`--max-clients`); the runs'
`max_clients` is the bots plus two. The 20 to 27 ms maxima left on
mp_crash are a level's first scripted frames (`frame/scripts`, tick 60).

### 10.3 What cost what

- CoD4: `touch_items` (`G_TouchItems` per item and player, each frame)
  rebuilt every playing client's pmove state off the wire playerstate,
  and `PlayerState::from_wire` found each of its 120-odd fields by name in
  the 141-entry `PLAYER_STATE` table, formatting `origin[0]` and its kin
  as strings: about 5 ms of `frame` at 24 to 32 bots. The field words are
  constants looked up at compile time (`crates/cod4/src/pmove/wire.rs`,
  `ix!`); `frame` fell from 5 to 8 ms a tick to about 3. VERIFIED.
- CoD2: `Player_UpdateLookAtEntity` (Mac 0x1cd1d4, cod2-combat.md 9.2)
  traces 15000 units along every playing client's view each end frame.
  The common collision world's BVH walk cut nodes and prims by the
  sweep's axis-aligned box, which for a long diagonal ray takes in most
  of the map: 70% of CoD2's tick, most of it in static model triangles.
  A sweep longer than 256 units also drops a model triangle, a
  terrain partition, or a node holding only those, that its segment
  passes clear of (a slab test on the box grown by the swept shape, a
  unit, a hundredth of the box for a model triangle's barycentric slack
  and the capsule's sphere offset; `TraceInput::misses` and
  `TraceInput::tight` in `crates/common/src/collision/walk.rs`); the fraction
  cut stays the box test's. Brushes and patches are never culled: a
  model-0 patch's leaf-walk clip met mp_carentan's patch 9 56 units off
  its box, and a brush notes a near tie (`note_contact`) for a vertical
  point trace 160 units off its box (UO mp_cassino), which sends the
  trace through retail's leaf order and can name the other of two
  triangles a hit ties on. With them culled, `bm11_tdm` parted from the
  base at tick 2300 of mp_carentan seed 1. A run that traced every
  sweep both ways on 1.1, UO and CoD2 maps found no other difference.
  CoD2's `frame` fell from 7.6 to 0.9 ms a tick, and CoD1's bot sight
  lines (`bots/sense`, p99 10.5 to 3.4 ms) and UO's `frame` (3.1 to 1.6)
  with it. VERIFIED.
- The bots' wall feelers (`nav::wall_ahead`, eight box traces a bot) ran
  on every tick, but only a wander heading reads them. They run on
  the ticks `Bot::reads_walls` names (those `Bot::reads_drops` names, a
  bipod down, a body at its cover spot), as the drop probe already did:
  CoD4's `bots/sense` at 32 bots fell from 4.2 to 1.2 ms. An instrumented
  run (CoD1, UO, CoD2 and CoD4 matches, 3000 ticks each) saw no heading
  picked on a tick the gate left out. VERIFIED.
- Every xanim sample (`skeleton::sample_records`, the bodies posed for a
  shot or a hit trace) copied its track's whole key list to read two
  keys. VERIFIED (the dev build's samples).
- Snapshots are not the cost: 8 spectators beside 24 bots added 0.55 ms
  (CoD1 mp_carentan) and 0.45 ms (CoD2 mp_toujane) to `messages`, about
  0.07 ms a client. VERIFIED.

### 10.4 What is left

CoD4 at 32 bots on mp_crossfire spends its tick in the bots' own work:
the drop probe's box traces (`probes/drops and walls`, 4.6 ms mean, 45 ms
on the tick most bots wander at once), pmove (`bots/moves`, 4 ms), the
plan budget and follower (`bots/route`, 3.7 ms). Spreading the probes
over ticks or sharing them between bots changes what the bots do, which
the digests forbid; the follower and the probe's shape belong to the CoD4
bot movement work. The tick stays under the 50 ms frame at p99. VERIFIED.

## 11. 32 bots, the same decisions

Section 10 left CoD4's 32-bot tick in the bots' drop probes, pmove and
route planning. This pass cuts what those cost without changing a bot's
cmd: every change below is a pure-cost path. vcod's own tick; retail has
no counterpart. Runs as section 10's (seed 1, 2400 ticks, `JOBS=1`, the
shared machine under a memory cap).

### 11.1 Before and after

ms a tick, p50 / p99 / max, `war`. Before is the base,
after the change. Each pair's `DIGEST=1` line is the
same, and so are the `DIGEST=500` lines of 50 CoD4 matches (12 bots,
3000 ticks, seeds 1 and 2 on mp_crash, mp_crossfire, mp_backlot, mp_bog
and mp_showdown under `war`, `sd`, `koth`, `sab` and `dom`) and of 1.1
(mp_carentan, mp_harbor), UO (mp_cassino) and CoD2 (mp_toujane,
mp_carentan) `tdm` matches. VERIFIED (the runs' logs).

| map | bots | before | after |
|---|---|---|---|
| mp_crossfire | 24 | 12.5 / 21.1 / 32.4 | 8.0 / 16.8 / 25.1 |
| mp_crossfire | 32 | 18.6 / 31.8 / 63.2 | 11.1 / 20.8 / 29.5 |
| mp_crash | 24 | 4.2 / 7.4 / 20.2 | 3.4 / 7.8 / 17.2 |
| mp_crash | 32 | 5.6 / 10.1 / 26.3 | 4.7 / 7.9 / 22.1 |

The before column is lower than section 10's after: other branches
landed between the two.

### 11.2 What cost what

A sampling profile (gdb's backtraces on a signal, 300 to 400 samples of
a 32-bot mp_crossfire match) put two thirds of the tick in
`clipmap::Cx::trace_tree` and the brush tests under it, called by the
drop probe, the follower's walks (`Follower::pull`, `edge_holds`) and
both pmoves.

- The BSP walk (`CM_TraceThroughTree`, `crates/common/src/clipmap/trace.rs`)
  split a sweep down to every leaf its box crosses, and most leaves hold
  nothing that box meets. Each node carries the box round its
  leaves' brush boxes and AABB tree roots (`clipmap::Reach`, built on
  the first sweep); a node the sweep's box (grown by the trace's box and a
  unit) misses is passed over. Every test under such a node is a
  brush-box cull, a brush or a `CM_CullBox` that fails on that axis, so
  the result is the same. The brush trees, brushes, AABB nodes, triangles
  and borders carry boxes of their own, the brushes, triangles and borders
  held against the capsule cut at the trace's fraction. Two take more
  care. 1.7 meets a face where the sphere's line pierces it, `0.125 /
  sin` past the contact, so only a steep sweep passes a triangle by its
  box. A border is met up to a radius behind the start. All of it is in
  the shared kernel: CoD2's and CoD4's traces.
- The drop and wall probes (`bots::driver::drop_probe`, `wall_probe`)
  read only the world and the feet. CoD4's bot world holds still for the
  level (the clip map and the brush entities standing on its first
  frame), so `BotWorld::STILL_WORLD` keeps each verdict by the feet's bit
  pattern (`Probes`, 16384 spots, cleared when full and on a new map).
  `probes/drops and walls` at 32 bots fell from 4.9 to 2.7 ms mean, and
  to 1.6 with the kernel cuts above. CoD1
  and CoD2 move brushes under their bots, and keep probing.
- `hud_elems` (`crates/server/src/game/cod4/wire.rs`), every client's hud
  every frame, found each of 40 `hudelem_s` words and 17 script fields by
  name; the words are compile-time constants (`hw!`) and the fields' engine
  cells resolved once (`hf!`). `frame/mantle and hud` fell from 0.43 to
  0.13 ms.
- `hunt::vantage` gathered its rings in a `HashSet` and then sorted them;
  a flag per node and the rings in the order reached do the same work.
  The sort is stable, so a tie in distance goes to the node reached
  first where the set's random order picked one before. INFERRED (no
  digest moved).
- The gsc scheduler's `notify` sorted every thread before it looked for
  the waiters; it picks the waiters first, then sorts them, which keeps
  their order (a stable sort of a subsequence).

### 11.3 What is left

At 32 bots on mp_crossfire the tick's mean is the follower's walks
(`bots/route`, 2.4 ms), CoD4's pmove for the bots' cmds (`bots/moves`,
2.8 ms) and the frame (2.4 ms). Sharing a walk between bots or a probe
between nearby feet changes what they read; threading the per-bot pass
needs the follower and brain off `&mut` world state first (since done
for the plans, 11.4). Not done: a
brush met twice in one sweep (from two leaves) is tested twice, but the
second test can write `contents` over a brush between, so skipping it
is not safe; of the brush tests past the new axial check, about half
repeat one the same sweep already made. VERIFIED (counters in a
32-bot mp_crossfire run).

### 11.4 The bots' plans on threads

Since 11.3 each bot's plan runs on the bots' worker threads
(`bots::driver::par`, docs/dev/server-tick.md "The bots' threads"): the
route and the follower's walks, the cover look, and the drop and wall
probes. Measured on master `d45fcba0b` as 11.1 measured: `bot_match
TICKSTATS=1 DIGEST=1`, mp_crossfire `war`, 32 bots, seed 1, 2400 ticks,
`JOBS=1`, release, `VCOD_BOT_THREADS=1` against the default (the cores up
to 4). Both runs print the digest `19fff9cc5c5cd711`. VERIFIED (the runs'
logs).

| threads | tick p50 / p90 / p99 / max | `head/bots` | `bots/route` | `plans/map` | `bots/moves` | `frame` |
|---|---|---|---|---|---|---|
| 1 | 6.09 / 8.23 / 10.98 / 15.5 | 3.32 | 0.83 | - | 0.98 | 2.62 |
| 4 | 4.95 / 7.54 / 11.94 / 15.5 | 2.53 | 0.09 | 0.73 | 1.01 | 2.59 |

ms; the phases are means a tick. The p50 is under half of 11.1's after
(11.1 ms at 32 bots); other branches landed between the two as well. The
max is tick 60, the level's first scripted frame (`frame/scripts` 7.4 ms,
`bots/moves` 6.3 ms).

What stays on the ticking thread, split by phases added for one serial
run and taken out again (VERIFIED, that run's log):

- Pmove for the bots' cmds (`ClientThink_real`'s step, `from_wire` to
  `write_wire`): 0.46 ms mean, about 14 µs a bot. Each bot's step clips
  the bodies the earlier bots' cmds relinked this frame, and an anim
  event draws its `rand()` off the generator the level shares, so a step
  run ahead on a worker holds only where nothing it read changed: a
  speculative pass checked bot by bot, for at most about 0.35 ms.
  INFERRED (the step's inputs, `Level::think`).
- The rest of `bots/moves`, 0.37 ms mean and 2.7 ms p99: `ClientEvents`
  and `ClientImpacts`, the shots and the script callbacks they raise, on
  the gsc VM.
- `frame/end frames`, 0.96 ms: nearly all of it `posed_bodies`, each
  playing body's next-frame pose for the script's locational traces; the
  players' own end frames take 0.08 ms. The pose is per body, but the
  anim set loads its clips on first use behind `&mut`, and the rig, the
  clip source and the pose sit behind `Rc` (the anim set's type is CoD2's
  too). Threading it needs them `Sync` and the clips loaded up front
  (since done behind a lock, 11.5).
  INFERRED (the types, `Level::posed_bodies`).
- `threads/triggers`, 1.0 ms: the frame's first `Scr_RunCurrentThreads`,
  the gametype script's threads.

Next to the 50 ms frame what is left is small. The brush tested twice in
one sweep (11.3) stays.

### 11.5 The end frame's poses on threads

Since 14.3 the end frame poses a body on its first read instead.

Since 11.4 `posed_bodies` (`Cod4Level::posed_bodies`, every playing
body's pose for the next frame's script traces) runs on the bots'
workers (docs/dev/server-tick.md "The bots' threads"). The ticking thread
gathers each body's inputs in slot order, `par::map` poses them, and the
controls' ease runs after, on the ticking thread again. The types it took:

- the clips (`XAnim`), their bindings, the rig's models, the anim tree
  and CoD4's body source are `Arc` where they were `Rc`, CoD2's and the
  client's uses too;
- the anim set's clip cache and the rig's bind cache (`BindCache`) sit
  behind `RwLock`s, so CoD2, CoD4 and the client still load a clip on its
  first use, and a pose takes `&PlayerAnimSet`.

The frame wakes the workers at `frame/trace bodies` (`par::wake`), as
the bots' pass wakes them ahead of the plans. Woken by the poses' own map
they join late: on a loaded machine (load 32
on 30 cores) `end frames/poses` took 1.0 ms on 4 threads without the early
wake and 0.53 ms with it, against 1.1 to 1.2 ms on one. VERIFIED (those
runs' logs).

Measured as 11.4 measured, master `39d3fed2f` against the branch
(`end frames/poses` is the branch's own phase), the four runs back to
back, three rounds; the table is the last round, the round before within
0.06 ms on every column (the first ran under load 17 to 28 and reads
higher). All runs print 11.4's digest `19fff9cc5c5cd711`. VERIFIED (the
runs' logs).

| build | threads | tick p50 / p90 / p99 / max | `head/bots` | `plans/map` | `frame` | `frame/end frames` | `end frames/poses` |
|---|---|---|---|---|---|---|---|
| master | 1 | 4.71 / 6.20 / 8.05 / 14.0 | 2.74 | - | 1.86 | 0.72 | - |
| master | 4 | 3.93 / 5.23 / 6.87 / 14.7 | 2.02 | 0.57 | 1.88 | 0.72 | - |
| branch | 1 | 4.47 / 5.96 / 7.78 / 14.7 | 2.56 | - | 1.84 | 0.70 | 0.62 |
| branch | 4 | 3.34 / 4.53 / 6.23 / 14.5 | 1.86 | 0.48 | 1.46 | 0.30 | 0.21 |

ms; the phases are means a tick. The machine was quieter than for 11.4,
so every row reads lower than 11.4's. On 4 threads the end frames fall
from 0.72 to 0.30 ms, the poses a third of their serial time; the tick's
p50 falls 0.6 ms, of which `head/bots`, which the change leaves alone,
is 0.16 ms (INFERRED: run to run noise). On one thread the poses' locks
cost nothing measurable. What stays serial in the end frames is about
0.09 ms: the players' own end frames, the gather and the ease.

## 12. Off the LAN: the snapshot rate and the unacked back-off

### 12.1 The runs

`tools/cod4_offlan_capture.sh retail|ours <dir> [SVFPS:SNAPS ...]`:
`cod4_lnxded` (or vcod-server) at 203.0.113.1, `cod4_probe` at
198.51.100.2 in a child net namespace, the layout of
`cod4-handshake.md` 15, so the probe is off the LAN for both
`Sys_IsLANAddress` tests. A stand-in authorize server answers each
`getIpAuthorize` with `accept` (`cod4-handshake.md` 15, "A stand-in
authorize server"), so the probe joins at once. Each pair sets `sv_fps`
over rcon and joins a spectator for 12 s; `cod4_probe --snaps N` sends a
userinfo with that `snaps` on its first snapshot. mp_crash `war`, rate
25000, `sv_maxRate` 0.

### 12.2 The rate

A message goes out on the first frame whose `svs.time` has reached the
slot's `nextSnapshotTime` (0x817b080's `jl`, section 4). INFERRED (control
flow). Off the LAN that time is the larger of the rate's wait and
`snapshotMsec` past the send (`cod4-handshake.md` 15), so a client gets a
message every `ceil(snapshotMsec / frame)` frames: neither number alone
sets the rate. INFERRED (the two rules). Messages a second over the last
three quarters of each join, retail and vcod-server (debug build), the
probe's receive times. VERIFIED live:

| `sv_fps` | `snaps` | `snapshotMsec` | retail | vcod-server |
|---|---|---|---|---|
| 20 | 20 | 50 | 20.0 | 20.0 |
| 40 | 20 | 50 | 20.0 | 20.0 |
| 30 | 20 | 50 | 15.1 (two 33 ms frames) | 15.2 |
| 20 | 30 | 33 | 20.0 | 20.0 |
| 30 | 30 | 33 | 30.3 | 30.3 |
| 40 | 30 | 33 | 20.0 | 20.0 |
| 100 | 30 | 33 | 25.0 (four 10 ms frames) | 25.0 |
| 100 | 20 | 50 | 20.0 | 20.0 |
| 100 | 0 | 1000 | 1.0 | 1.0 |

So off the LAN no client gets more than `snaps` 30 allows, and one at
`sv_fps` 40 gets 20 whether it asks 20 or 30. A LAN client gets every
frame (section 8). vcod-server matched every row before this run; nothing
changed for it.

### 12.3 The back-off

`SV_SendMessageToClient` reads the slot's state first (0x8178aff). For a
client at `CS_ACTIVE` (4) whose `deltaMessage` (+0x8) is not negative and
whose message number (+0x10, read at 0x8178ae2 before
`SV_Netchan_Transmit` at 0x81786e6) is more than 28 (`cmp 0x1c`, 0x8178c27)
past it, it sets `nextSnapshotTime` (+0x21464) to `svs.time + irand(0,
pow(2, n)) * snapshotMsec` (`pow` 0x804a3ec, `irand` 0x8190f38, +0x804f4)
and steps n (+0x804f8) up to 8 (0x8178c84..0x8178c98), and returns: no
LAN test, no rate, no `rateDelayed`, no idle second. Every other message
takes the paths of `cod4-handshake.md` 15 and zeroes n first (0x8178b08).
VERIFIED (the immediates and offsets). That +0x8 is `deltaMessage` and
+0x10 the netchan's `outgoingSequence` is INFERRED (+0x10 indexes the
frame ring at 0x8178aa1, and the netchan's remote address sits at +0x20,
the LAN test's argument). `irand(min, max)` is q_shared's: the `holdrand`
LCG (0x8272078, `* 0x343fd + 0x269ec3`), `min + ((holdrand >> 17) * (max -
min) >> 15)` in 64 bits. VERIFIED (the code). So the draw shares
`holdrand` with the game. INFERRED.

So a client that stops acknowledging keeps its rate for 28 messages, then
waits up to 1, 2, 4 ... 256 snapshot intervals between messages, each a
random number of intervals, until it answers or times out. INFERRED.

Live: the probe, through `tools/udp_relay.py`, was stopped 8 s into a join
for 20 s (`OFFLAN_STOP=8:20`, `sv_fps` 20, `snaps` 20). Its last move
acknowledged message 70 or 71. VERIFIED live.

- Retail sent 72 to 102 50 ms apart, then 103 to 110 150, 253, 347, 1002,
  2852, 3150, 899 and 9499 ms apart. VERIFIED live. Each gap fits `max(k,
  1) * 50` with `k < 2^n` for n climbing from 0 at message 99. INFERRED.
- vcod-server before: 50 ms apart to message 93, then 100 ms apart to the
  end (a full snapshot each, its rate). VERIFIED live.
- vcod-server after: 72 to 102 50 ms apart, then 150, 200, 300, 1150,
  1300, 501, 9149 and 5500 ms. VERIFIED live. Its draws come off its own
  `holdrand` (`Cod4Game::hold`), so the gaps differ and the bounds hold;
  `cod4_an_unacking_client_backs_off` checks the bounds, the exponent and
  the reset.

## 13. Counted in instructions

Section 10's and 11's tables are wall time on a shared machine, where two
runs of one binary part by 15%. `bot_match TICKSTATS=insns` counts each
phase's user-space instructions instead (`tick_profile::enable_insns`, a
`perf_event_open` counter per thread): two runs of one binary give the
same count to three places. vcod's own tick; retail has no counterpart.
Runs: seed 1, 2400 ticks, `JOBS=1`, `tdm` (CoD4 `war`), 24 bots (CoD4 32),
8 observers where named. Each pair's `DIGEST=1` line is the same, and
`NETDIGEST=600` over 1200 ticks too on 1.1 mp_carentan, UO mp_cassino and
CoD2 mp_toujane. VERIFIED (the runs' logs).

M instructions a tick, mean (tick p50), before and after:

| game, map | phase | before | after |
|---|---|---|---|
| 1.1 mp_carentan, 8 observers | `frame` | 12.16 | 3.57 |
| 1.1 mp_carentan, 8 observers | tick p50 | 35.6 | 26.7 |
| CoD2 mp_toujane | `archive` | 6.34 | 2.49 |
| CoD2 mp_toujane | tick p50 | 27.4 | 23.1 |
| CoD2 mp_toujane, 8 observers | `messages` | 11.66 | 4.61 |
| CoD2 mp_toujane, 8 observers | `archive` | 6.47 | 1.28 |
| CoD4 mp_crossfire | `bots/moves` | 37.1 | 31.6 |
| CoD4 mp_crossfire | tick p50 | 89.6 | 81.3 |
| UO mp_kursk | `models/vehicles` | 2.26 | 0.69 |
| UO mp_kursk | `frame` | 9.13 | 7.77 |

What cost what:

- CoD1: `aim_trace` traced 8192 units through the world for every client
  each end frame before it looked for a `trigger_lookat`, which most stock
  maps lack (`frame` 12.16 to 8.85); the compass scan built and relinked
  an entity for every teammate of every slot (8.85 to 3.57; each
  teammate's link now built once a frame). VERIFIED (the runs' logs).
- CoD2: the playerstate, body entity and HUD element words were found by
  name (`vcod_cod2::field!` now); the archive rebuilt the world the
  snapshot round had built; each client's cull converted and linked every
  entity and placed its own viewer per entity. VERIFIED (the runs' logs).
- CoD4: playerstate words by name (`ps!`), `ent4`'s per-field `String`
  and table scan, and every leg of every round rebuilding each script
  model's bounds (`bots/moves` p99 79.8 to 59.0). VERIFIED (the runs'
  logs).
- CoD4's killcam history kept 64 inline playerstate slots a frame, present
  or not, plus a second copy: peak resident 523 to 448 MB at 32 bots.
  VERIFIED (the runs' `getrusage`).
- UO: every traced round and every blast victim posed each vehicle's
  hull and copied out all its collision triangles
  (`vehicle::placed_models`); a hull now poses again only when its model
  or the controls `apply_hull` reads change (`seat::hull_collision`,
  `vehiclepose::hull_key`). `models/vehicles` p99 30.4 to 7.3 on
  mp_kursk, 1.18 to 0.43 on mp_cassino. VERIFIED (the runs' logs,
  `DIGEST=1` and `NETDIGEST=600` the same; 2026-11-19).
- S&D round starts in CoD2 and CoD4 redid every guard-post survey (143 M
  instructions in one tick on mp_crash); the surveys now outlive a round
  on the same map. VERIFIED (the runs' logs).

Left, measured and not changed: the CoD1 locational trace. Its bodies'
pose copies (`trace/hit bodies`) cost 0.013 M a tick on 1.1 mp_carentan
and UO mp_cassino, and posing the crossed skeletons (`trace/pose`) 0.073
M on mp_carentan, 0.051 on mp_cassino, 0.015 on mp_kursk; of that, a
pose of a body the stamp had already posed every bone of took 0.010 M on
mp_carentan and none on mp_kursk. A pose kept per stamp would save under
0.1% of a 23 M tick. VERIFIED (instrumented runs, 2026-11-19). The two
phases stay. The `head` phase's `bots/plans` moves about 10% between
runs of one binary with the same digests: its plans run on threads.
VERIFIED (the runs' logs).

CoD4's end frame poses every playing body
for the next frame's tag reads (`posed_bodies`, 7 M of `frame/end frames`'
9.6 M at 32 bots) and evaluates the death anim choices twice a cmd and
frame (1.3 M each); CoD1's per-frame configstring copy, systeminfo and
serverinfo (`frame/configstrings`, 0.24 M together). VERIFIED
(instrumented runs). The systeminfo is now built only when its inputs
move (0.24 to 0.18 M on stock paks, more where the pak lists are trimmed
every build); the table copy and the serverinfo compare stay, under 1%
of a tick. VERIFIED (the runs' logs, 2026-11-19). CoD1's
snapshot build, with 8 observers in the world (`OBSERVERS_PLAY=1`,
24 bots, 1.1 mp_carentan): `messages` 13.39 M a tick, of it
`messages/begin` (the frame's world) 3.42, `messages/snapshot` 7.78 over
the 8 (`/cull` 3.95, `/write` 2.70). Writing against the delta base in
place of a copy of it took `messages/snapshot` to 7.25 (tick p50 35.4 to
35.0), `DIGEST=1` and `NETDIGEST=600` the same. VERIFIED (the runs'
logs, 2026-11-19). The cull's entity copies stay: `Snapshot` owns its
entity states, and the 1.5/UO conversion reads the culled copy.
CoD4 at 32 bots with 8 in-process observers walking: `messages` 2.98 M
a tick, `messages/snapshot world` 1.30 of it. VERIFIED (the run's log).

## 14. 60 bots on a laptop beside the client

A 60-bot `war` on mp_carentan with the client playing on the same chip
logged 300 to 680 server ticks over 25 ms a minute (cod4-client-perf.md
44.3). This section finds where that time went and cuts it without
moving a bot. vcod's own tick; retail has no counterpart. The machine is
an AMD Ryzen 7 PRO 5850U (8 cores, 16 threads, 15 W) whose Radeon iGPU
(RADV RENOIR, Mesa 26.3.1) draws the client, 2026-12-05. It is closer to
GPU-bound than a 780M box (cod4-client-perf.md 38.1).

### 14.1 The server alone and beside the client

- `vcod-server --game cod4 --bots 60 --bots-shoot`, mp_carentan `war`,
  no client, `VCOD_TICK_PROFILE_MS=0` (every tick logged), 75 s with the
  first 15 dropped: no tick over 25 ms, p50 10.3 ms, p99 17.7 ms.
  VERIFIED (the run's log).
- In the MG fight (cod4-client-perf.md 44.1) the long ticks retire about
  the same instructions (p50 76 to 85 M) at 2.7 to 3.2 G instructions a
  second, against 6.3 to 6.6 alone. VERIFIED (the runs' logs, the `M
  insns` and `run` columns). The client's CPU and GPU work share the
  chip's power, so the server runs at about half speed beside it.
  INFERRED. A cut in the tick's instructions therefore moves ticks back
  under 25 ms in proportion.
- `bot_match GAME=cod4 MAPS=mp_carentan BOTS=60 TICKS=1200 JOBS=1` seed 1
  (`TICKSTATS=insns`): tick p50 65.6 M instructions, `head/bots` 41.4,
  `frame` 24.5, of it `frame/scripts` 14.1 and `end frames/poses` 4.2.
  From 12 to 60 bots every bots' phase grows 6 to 7.5 times, `bots/sense`
  10 times (each bot's enemies), the scripts 4.3 times. VERIFIED (the
  runs' logs).

The tool: `perf record` sampled but could not unwind the stacks on this
machine, so gperftools' CPU profiler (`LD_PRELOAD=libprofiler.so
CPUPROFILE=<file>`, 1 kHz) ran `bot_match` built with symbols (a local
profile with `strip = "none"`, not committed), and a short script read
its stacks against `nm`. Shares of the ticking thread's samples on the
base: `bulletTracePassed` 19%, of which the world trace a quarter and
the script models' boxes the rest; the end frame's poses (11.5) 5%.
After 14.3: pmove 16%, a round's body poses (`Cod4Level::posed`) 6%.
VERIFIED (the profiles).

### 14.2 `bulletTracePassed` stops on the world

`SV_TracePassed` (0x817d0fe) calls the world test at 0x817d139 and returns
0 when it hits (`jne 0x817d2bd`, `xor %eax,%eax`) before the static
models (0x817d2b0) and the entity walk (0x811e6c0). INFERRED (the
instructions, this doc's rule). vcod's `locational_passing` built every
script model's collision boxes (`entity_damage::script_model_boxes`:
field reads, model names, axes on the x87) and traced them for each
call, the line blocked or not. The sight form now returns on a blocked
world trace: nothing after it could clear the line, so the answer is
the same. `frame/scripts` fell from 14.06
to 4.82 M instructions a tick, tick p50 65.6 to 56.1. VERIFIED (the
runs' logs).

### 14.3 The end frame's poses on first read

The end frame posed every playing body for the next frame's script tag
reads (11.5). The 60-bot match read a playing body's tag 73 times in
1200 frames (`tag_weapon_right` as a body dies), against 72000 poses.
VERIFIED (a count, not kept). `PosedBody4` now keeps the pose's inputs
(the body a step on, its frame, the time, the shared anim set and
source) and poses on the first read (`PosedBody4::pose`). The inputs
are the ones the eager pose read, so the pose is the same; a trace
that built the frame's pose still stores it. The anim set is an `Arc`
so a read can pose with only the host. The frame no longer wakes the
bots' workers for the poses. `frame` fell from 15.12 to 11.89 M
instructions a tick, `end frames/poses` from 4.16 to 0.81 (the body
copy and the controls' ease). VERIFIED (the runs' logs).

### 14.4 A body's pose kept within a frame

Each round a body's broad box met posed the body again
(`Cod4Level::posed`). The 60-bot match posed 8940 times for 2597
distinct inputs, and its busiest frame 227 times for 11. VERIFIED (a
count, not kept). The level keeps each body's last pose (`Combat4`'s
`poses`) with the time, the rig, the body's frame and its controls it
read, the floats by their bits (`PoseKey`), and drops it in the body's
end frame (`animate_body`), the only place its clips move; the first
pose of a frame eases the controls, which the key holds. `bots/moves`
p99 fell from 53.95 to 41.03 M instructions, its max from 133 to 61,
`head/bots` max from 170 to 104. VERIFIED (the runs' logs).

### 14.5 Before and after

Every change keeps the bots' decisions: `bot_match DIGEST=300` lines
for 10 matches (mp_crash, mp_crossfire, mp_carentan `war` at 32 bots,
mp_crash and mp_backlot `sd` at 12, seeds 1 and 2, 1200 ticks) are the
same on the base and the branch, and so is the 60-bot mp_carentan
`DIGEST=1` (`5c04faa24a40c065`). VERIFIED (the runs' logs).

`bot_match` mp_carentan `war`, 60 bots, seed 1, 1200 ticks, `JOBS=1`,
release, three runs a side alternated. ms, p50 / p90 / p99, and the
phases' mean / p99. VERIFIED (the runs' logs):

| build | tick | `head/bots` | `bots/moves` | `frame` |
|---|---|---|---|---|
| base | 8.93 / 11.87 / 16.09 | 5.34 / 11.74 | 1.90 / 6.71 | 3.36 / 4.78 |
| branch | 7.15 / 10.02 / 12.89 | 5.17 / 10.50 | 1.74 / 5.31 | 1.85 / 2.98 |
| base | 8.71 / 11.75 / 16.00 | 5.28 / 11.85 | 1.87 / 6.74 | 3.30 / 4.60 |
| branch | 6.92 / 9.52 / 12.38 | 5.03 / 10.20 | 1.68 / 5.07 | 1.75 / 2.87 |
| base | 8.65 / 11.55 / 16.02 | 5.25 / 11.70 | 1.86 / 6.61 | 3.27 / 4.73 |
| branch | 6.91 / 9.54 / 12.41 | 5.03 / 10.08 | 1.68 / 5.06 | 1.76 / 2.83 |

The live server alone (14.1's run), three runs a side alternated, ms
p50 / p99 / max and M instructions p50 / p99. VERIFIED (the runs'
logs):

| run | base | branch |
|---|---|---|
| 1 | 11.6 / 20.0 / 32.6, 72 / 151 | 9.7 / 15.6 / 19.3, 55 / 100 |
| 2 | 10.7 / 17.9 / 28.7, 66 / 127 | 9.8 / 15.5 / 19.5, 55 / 102 |
| 3 | 11.2 / 21.6 / 32.1, 70 / 167 | 9.2 / 15.4 / 20.7, 51 / 101 |

The 60-bot MG fight (cod4-client-perf.md 44.1; the client of 44.5's
fix in both), three runs a side alternated, 60 s
each. "Ticks" is the server's ticks over 25 ms in the whole run; the
client's spikes are its frames over 25 ms after the first 10 s, with
those near a long tick. VERIFIED (live runs on the card, ours):

| run | fps | client spikes (near a tick) | ticks | tick p50 / max |
|---|---|---|---|---|
| base 1 | 71.8 | 117 (90) | 117 | 28.8 / 57.3 |
| branch 1 | 75.6 | 69 (24) | 34 | 27.1 / 39.7 |
| base 2 | 72.3 | 117 (78) | 110 | 29.0 / 44.4 |
| branch 2 | 74.3 | 78 (28) | 42 | 26.9 / 41.0 |
| base 3 | 77.4 | 72 (33) | 71 | 27.1 / 37.3 |
| branch 3 | 73.5 | 118 (35) | 41 | 27.4 / 51.1 |

The long ticks fall to a third or a half. The client's spikes follow
its own GPU and turned-view frames (cod4-client-perf.md 44.5); fewer of
them land near a tick. INFERRED (the runs).

### 14.6 What is left

- The tick's mean is now the bots' pass: pmove for 60 bots' cmds (about
  a sixth of the tick), the rounds' traces, the plans' share of the
  ticking thread and the enemy sight's world traces. VERIFIED (the
  profile after 14.4).
- `VCOD_BOT_THREADS=8` against the default 4: `bots/plans` 1.43 to 0.99
  ms mean, 5.9 to 3.7 p99, tick p50 7.0 to 6.8 ms, digests the same.
  VERIFIED (single runs). Not changed: beside the client the extra
  workers spin on cores the client wants. INFERRED.
- A bot pool worker spins up to 4 ms after each job and reads the clock
  every turn (`par::PoolState::work`): a tenth of the base profile's
  samples, on the workers. VERIFIED (the profile). Not measured beside
  the client. 14.8 measures both beside the client: not kept.

### 14.7 The pool's spin, measured by CPU time

Two variants of `par::PoolState::work`: `v1` reads the clock every 256th
spin turn instead of every turn (`SPIN` 4 ms); `v2` does that and cuts
`SPIN` to 1 ms. `bot_match` seed 1 `JOBS=1` `TICKSTATS=1`, release, the
three builds alternated, seven runs each: mp_carentan `war`, 60 bots,
1200 ticks (CoD4), and mp_ship `tdm`, 10 bots, 3000 ticks (CoD1). The
box is a 31-thread AMD Ryzen 9 7950X (16 cores) VM with no GPU and
other agents' builds running beside the runs (load average 16 to 19),
so there is no client beside the server and the runs are noisy. CPU
time is the process's user + sys for the whole run, in s; ticks in ms;
medians of the seven runs, the range in brackets. VERIFIED (live runs,
2026-12-05).

| match | build | CPU time | tick p50 | tick p99 | tick max |
|---|---|---|---|---|---|
| CoD4 carentan | base | 21.0 (18.0-24.2) | 5.47 | 10.0 (8.2-13.3) | 24.3 |
| CoD4 carentan | `v1` | 22.2 (17.9-29.5) | 5.29 | 12.6 (8.2-21.9) | 25.4 |
| CoD4 carentan | `v2` | 20.9 (17.3-29.0) | 5.50 | 12.8 (8.4-30.2) | 28.6 |
| CoD1 ship | base | 28.0 (22.5-35.4) | 1.10 | 3.40 (2.2-5.3) | 8.4 |
| CoD1 ship | `v1` | 26.8 (22.6-32.6) | 1.00 | 2.66 (2.3-5.2) | 7.9 |
| CoD1 ship | `v2` | 27.0 (23.2-32.3) | 0.92 | 2.72 (2.2-5.2) | 7.3 |

The bot digests are identical in all 42 runs (`5c04faa24a40c065` on
carentan, `0816c175c1763aca` on ship). No variant cuts CPU time clearly
on both matches and keeps the p99: the CoD4 medians are within the
spread of the base's own runs, and its p99 rises with both. The spin only
runs between `wake` and `rest` inside a pass, so on this box it is a
small part of the process's CPU. Nothing changed in the code. The gain
the 14.6 profile hints at, power and cores beside the client, needs the
laptop and the MG fight. INFERRED (the runs).

### 14.8 The spin and eight threads beside the client

14.7 left the gain to measure beside the client. The card and box are
the Renoir laptop's: an AMD Radeon Graphics iGPU (RADV RENOIR, radv,
Mesa 26.3.1) on a 15 W Ryzen 7 PRO 5850U (8 cores, 16 threads), the
server and the client on one machine, 2026-12-06.

- The fight: `cod4-client-perf.md` 44.1's MG fight, 60 bots on
  mp_carentan `war`, the client as axis on the crouched SAW, 60 s a run,
  `VCOD_TICK_PROFILE_MS=25` on the server. One release build with a
  scratch knob, not committed, for 14.7's `v2` (the clock read every
  256th spin turn, `SPIN` 1 ms); `VCOD_BOT_THREADS=8` for eight threads.
  The sides alternated a run at a time: base, `v2` and eight threads for
  three rounds, then base and `v2` for three more.
- Columns: fps and client frames over 25 ms a minute as
  `tools/cod4_perf.sh` prints them; server ticks over 25 ms inside the
  frame profile's kept window (its first 10 s dropped), and how many of
  them the bots' head led (`head/bots` over half the tick).

VERIFIED (live runs on the card, ours):

| side | fps | frames > 25 ms a minute | ticks > 25 ms (bots-led) | longest tick ms |
|---|---|---|---|---|
| base | 76.1, 74.4, 84.2, 78.3, 81.0, 74.0 | 0, 4.8, 0, 0, 0, 2.4 | 4 (4), 12 (12), 2 (1), 6 (4), 4 (3), 6 (5) | 26.6-31.9 |
| `v2` | 79.1, 79.8, 78.1, 78.9, 79.3, 80.5 | 0, 3.6, 2.4, 1.2, 1.2, 3.6 | 2 (1), 4 (4), 5 (4), 5 (3), 12 (11), 1 (1) | 26.6-39.9 |
| 8 threads | 76.7, 76.4, 78.9 | 2.4, 14.3, 4.8 | 4 (4), 13 (12), 7 (7) | 27.5-34.9 |

`bot_match` seed 1, `GAME=cod4`, mp_carentan, 60 bots, 1200 ticks,
`JOBS=1`, `DIGEST=1` gives `5c04faa24a40c065` under all three, 14.7's
digest. VERIFIED (the runs).

- `v2` against base: 29 long ticks against 34 over six runs, fps 79.3
  against 78.0 on average, client frames over 25 ms 2.0 a minute
  against 1.2. Each side's own runs spread wider than the gap (base 2
  to 12 long ticks, `v2` 1 to 12). VERIFIED (the columns).
- Eight threads: 24 long ticks over three runs against base's 18 over
  its first three, and the most client frames over 25 ms of any run
  (14.3 a minute). VERIFIED (the columns). The extra workers share the
  laptop's 8 cores with the client's threads. INFERRED.

So nothing is changed: `SPIN` stays 4 ms with its clock read every turn,
and `MAX_THREADS` stays 4.

## 15. 60 bots on UO mp_rhinevalley: the drivers' plans

At 60 bots UO mp_rhinevalley `dom` ran a `head/bots` p99 about twice
the `sd` maps' of every engine. vcod's own tick; retail has no
counterpart. Runs: `bot_match TICKSTATS=insns SIGHTS=0 LOCKSTEP=0
VCOD_BOT_THREADS=1 JOBS=1`, 60 bots, 2400 ticks, seeds 1 to 10, each
phase pooled over the ten matches' ticks (`TICKDUMP`). Each pair's
`DIGEST=1` line is the same on all 50 matches below, and on seeds 1 to 3
of the `obj.domuo`, `obj.hquo`, `obj.sd11`, `obj.sd2`, `obj.dom4`,
`kharkov` and `cassino` measurement sets (54 matches). VERIFIED (the
runs' logs).

### 15.1 Before and after

M instructions a tick, mean / p99, before and after:

| map, `GAMETYPE` | phase | before | after |
|---|---|---|---|
| UO mp_rhinevalley `dom` | `head/bots` | 93.8 / 245.7 | 77.6 / 154.5 |
| UO mp_rhinevalley `dom` | `goal/drive` | 7.1 / 115.5 | 4.0 / 60.4 |
| UO mp_rhinevalley `dom` | `deal/vehicles` | 19.5 / 25.2 | 7.6 / 14.5 |
| UO mp_rhinevalley `dom` | `bots/route` | 45.2 / 100.2 | 45.0 / 99.9 |
| 1.1 mp_carentan `sd` | `head/bots` | 65.0 / 127.3 | 64.0 / 126.2 |
| UO mp_arnhem `sd` | `head/bots` | 66.6 / 109.9 | 65.6 / 108.9 |
| CoD2 mp_toujane `sd` | `head/bots` | 50.7 / 91.7 | 49.7 / 90.7 |
| CoD4 mp_crash `sd` | `head/bots` | 43.7 / 104.1 | 42.7 / 103.0 |

### 15.2 What cost what

The fit cache and its warm pass are `cod11-map-cycle.md` 4.9's. The
counts are an instrumented build's, per search, seed 1.

- The worst ticks were `goal/drive`, a driver's A* over the nodes its
  hull fits (`bot_vehicles.rs`, `search`), not the walkers' route. 129
  of the match's 171 drive searches ran into the 30 000 expansion cap
  (`PLAN_EXPANSIONS`): the goal stood where no hull reaches. VERIFIED
  (the counts). A hull
  with no room to turn searches twice, the first round the nodes behind
  it. A search over warm fits cost about 100 M instructions: SipHash
  lookups of the fit cache, about three a node; the other-hull test
  (`crowded`) against every other live vehicle at each node first
  popped; and two scans of the node's edges per neighbour (`NavGraph::has`
  for the jump and the leap). VERIFIED (the counts). The cache hashes
  with FxHash, the loop
  reads each edge's flags in place (a node has one edge to each node it
  links, `NavGraph::link_as`), and `crowded` reads only the vehicles
  whose reach spans the node's x, its rise and axes before its length.
  The search expands the same nodes in the same order. VERIFIED (the
  digests, 15).
- `deal/vehicles` looked up the graph node by every vehicle for every bot
  on foot (`goal_node`, 25 column lookups) before it read whether the
  vehicle was in reach. It reads it after. VERIFIED (the counts).
- `NavGraph::columns` hashes with FxHash; every engine's `nearest` reads
  it. VERIFIED (the code).

### 15.3 What is left

VERIFIED (the dumps): ticks 900 on, `head/bots` p99 fell
from 204.8 to 136.7, beside the `sd` maps' 90.7 to 126.2. Before tick
900 it is 208.7: a plan into fits the warm pass (600 tests a tick,
done about tick 800 to 950) has not taken runs the box tests itself,
about 13 000 instructions each, up to 88 000 of them, 1.2 G in one tick.
The fits of one level, the warm's and the plans', come to about 10 G
instructions.

INFERRED: each way to remove these spikes (all fits taken at the level's
start, the warm on a thread of its own, a drive plan resumed over ticks)
moves when a fit is tested or when a route lands. The vehicles' collmaps
carry no contents the fit's mask reads (`CONTENTS_COLLMAP`), so a fit
should not depend on its tick except under a posed mover; the digests
would have to show it.

### 15.4 The fits at the level's start

Where the graph is built on the tick, the warm pass takes every missing
fit at once on the bots' threads (`warm_hull_fits`,
`bots::driver::par::map`) when the graph lands, after a link change, and
when a vehicle of a new size spawns, in place of 600 tests a tick. A
graph that lands in the background is filled over ticks instead (below).
In `bot_match` the graph is built on the tick and lands on tick 0, which
`TICKSTATS` leaves out. Section 15's runs, seeds 1 to 10, M instructions
a tick, mean / p99 / max, before and after. VERIFIED (the dumps):

| phase | ticks | before | after |
|---|---|---|---|
| `head/bots` | 1 to 899 | 94.4 / 208.8 / 1492.6 | 82.6 / 144.8 / 369.7 |
| `head/bots` | 900 on | 64.8 / 132.2 / 253.5 | 64.8 / 132.8 / 254.8 |
| `goal/drive` | 1 to 899 | 6.5 / 98.0 / 1219.4 | 1.7 / 41.1 / 125.5 |
| `bots/nav tick` | 1 to 899 | 7.1 / 11.9 / 29.7 | 0.1 / 2.4 / 7.4 |

The pass's wall time on each UO map with vehicles, `tdm`, 4 threads / 1
thread, on a box running other jobs. VERIFIED (an instrumented build's
timer):

| map | nodes | tests | ms |
|---|---|---|---|
| mp_berlin | 17 758 | 53 274 | 131 / 169 |
| mp_cassino | 8 494 | 25 482 | 87 / 70 |
| mp_foy | 62 259 | 373 554 | 242 / 824 |
| mp_italy | 83 285 | 499 710 | 452 / 789 |
| mp_kharkov | 41 019 | 287 133 | 193 / 554 |
| mp_kursk | 65 985 | 461 895 | 260 / 930 |
| mp_ponyri | 59 054 | 413 378 | 419 / 585 |
| mp_rhinevalley | 146 183 | 877 098 | 932 / 944 |
| mp_uo_stanjel | 8 645 | 25 935 | 75 / 105 |
| mp_uo_harbor | 27 560 | 165 360 | 182 / 292 |

mp_rhinevalley's pass took 210 ms on 4 threads on a quieter box.
VERIFIED (the same timer).

A server that builds the graph in the background
(`build_nav_in_background`, `vcod-server`'s default) must not hold a
frame for the pass. There `HullFits::warm_off_tick` looks up 16 384 fits
a tick and sends the missing ones to a thread of their own, which tests
them over a copy of the collision; each tick files the answers that came
back. A submodel's link or pose change, or a new graph, drops the thread
and the answers still out, and the pass starts over on a new copy. A plan
runs the tests it finds missing until the pass ends. A thread that dies
ends the pass for that graph, and its plans take their own tests.
INFERRED (the code).

`vcod-server mp_rhinevalley --mod-dir uo --gametype dom --bots 60`,
`VCOD_TICK_PROFILE_MS=25`, 150 s, on a box running other jobs: the
slowest frame, run time (wall time), from the graph's landing to 20 s
after it, with the graph built (cold) or read off the disk cache (warm).
VERIFIED (the logs):

| build | cold | warm | the slowest frame's cost |
|---|---|---|---|
| the per-tick pass (before) | 116 (117) ms | 104 (128) ms | `goal/drive`, a plan's own tests |
| the whole pass on the tick | 346 (349) ms | 342 (424) ms | `bots/nav tick`, the pass |
| the pass off the tick | 51 (79) ms | 59 (61) ms | `goal/drive`; `map_restart` |

A fit taken early answers as one taken later unless the world under its
box changed in between in a way the cache does not drop. An instrumented
build re-tested every fit a plan read against the world of that tick.
VERIFIED (its logs):

- `dom` on mp_rhinevalley (seed 1, 60 bots) and on `obj.domuo`'s maps,
  `tdm` on mp_kharkov, mp_cassino, mp_foy, mp_kursk, mp_ponyri and
  mp_italy (seeds 1 to 3): no fit differed, no submodel was posed and no
  world copy was linked.
- `bas` on the five stock `bas` maps (seed 1, 4 bots, 38 000 ticks): 598
  fits read blocked while the test found them clear, each beside a
  submodel unlinked since the fit was taken (a destroyed base's pieces).
  `HullFits::relink` dropped the fits within a toggled model's lump 27
  bounds, which are relative to its entity's origin
  (`bsp-ibsp59-format.md`, lump 27), so it missed a
  brushmodel placed by an origin, and it dropped nothing for a pose. The
  bases fall minutes into a round, after the old pass had taken every
  fit, so both passes keep the same fits.

`HullFits::relink` now drops the fits that meet where a submodel whose
link or pose changed clipped before or clips now: its spawn box
(`CollisionWorld::model_boxes`) or its pose's box
(`CollisionWorld::model_poses`). A change that drops no fit keeps the
link epoch, unless the background thread tests on an older copy.
INFERRED (the code). The same audit on the same five `bas` matches and
the `dom` and `tdm` runs above, before and after the change at one
master: `bas` 374 stale fits read 6025 times before (fewer than the 598
above, at an older master), 0 after; `dom` and `tdm` 0 on both. The
five `bas` matches' tallies are equal before and after. VERIFIED (its
logs).

`DIGEST=1` lines before and after are equal on the 10 mp_rhinevalley
runs above, on seeds 1 to 3 of 1.1 mp_carentan, UO mp_arnhem, CoD2
mp_toujane and CoD4 mp_crash `sd` at 60 bots, and on seeds 1 to 3 of
every UO measurement set (`arnhem32`, `arnhem160`, `cassino`,
`cassinor`, `kharkov`, `rocketuo`, `carentanre`, `bas_rounds`,
`rf_bas`, `obj.domuo`, `obj.hquo`, `sd.uo`, `crowd.uo`: 75 lines; the
three `vehicles` rows match too). VERIFIED (the runs' logs).
