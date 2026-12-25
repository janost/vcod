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

## 9. What a tick costs, and what vcod keeps because of it

Sections 9 to 11, 14 and 15 hold the rules vcod-server follows because a
measurement decided them, for every game. Each kept answer is the one the
slow path gives. `tick_profile` times a tick's phases, `bot_match`'s
`KNOBS` lists how to print them, and `docs/dev/server-tick.md` has the
threads.

- A tick on a shared machine is counted in the instructions its thread
  retired (`TICKSTATS=insns`): two runs of one binary give the same count to
  three places, where their wall time parts by 15%.
- A client in the server's process stalls it. Lavapipe's compiles at a join
  hold the address space's lock, and every page fault of the tick waits for
  it, 18 to 66 ms asleep. The soak therefore counts the ticks that were long
  on a CPU apart. VERIFIED (a sample of the threads' wait channels, ours);
  that lavapipe is the caller is INFERRED.
- A CoD4 level's zones keep `main/`'s opened iwds for its `fast_restart`s
  (`Cod4Zones::iwds`): a reopen indexes 24243 files, 60 ms of each round's
  restart.

### 9.7 The spawn wave

The longest frame of a level in play is the one every player spawns in: a
level's start or a `map_restart`.

- Each spawn runs the gametype's spawn script. CoD2's `getSpawnpoint_DM` and
  `_NearTeam` (`maps/mp/gametypes/_spawnlogic.gsc`, its `iw_*.iwd`) weigh
  every spawn point against every other player, then sight-check up to 15
  of them with `bulletTracePassed` (`maxNumSightChecks = 15`). VERIFIED
  (the script). Retail runs the same script and traces in that frame.
  INFERRED.
- So the interpreter is the wave. Names and map keys hash with FxHash,
  because SipHash on script names was a tenth of its time. An array holds
  its keys 0..n in a `Vec`, and arithmetic on two numbers of one type takes
  an inline arm. Each entity field's route and builtin's handler is worked
  out once per interned name.
- `NotifyIndex` and `ReadyIndex` (`vm/sched.rs`) stand in for a walk over
  every thread at each notify and each pick, most of CoD4's script time. An
  index holds every thread that could qualify and some that no longer do.
  Each is checked against the thread itself, so the order is the walk's.
- A script trace's `script_model` list is kept until `ObjectTable::edits`
  moves. CoD4's `tableLookup` reads an index per column, each cell's
  lowercased text to its first row.
- `end frames/look at` is `ClientEndFrame`'s crosshair trace, 15000 units a
  client. The first trace near a body builds its skeleton for the frame
  (`G_DObjCalcPose`, CoD2 lnxded 0x811e3c0), so its cost is the poses.
  VERIFIED (the logs, ours). A bot nobody follows poses none there
  (cod2-combat.md 9.5).

#### 9.7.2 The restart's load

A CoD2 `map_restart`, `fast_restart` or `map` of the same map takes the last
level's `MapParts` (`game/cod2.rs`), weapon files, model caches and hit
rigs, in place of 130 ms of load in one tick. A reuse touches every path the
first load's reads flagged (`pk3::ReadLog`): without that an iwd drops out
of `sv_referencedIwds`. The hit rigs take each xmodel's bones alone. The
dedicated server's surface loader reads nothing (cod2-protocol.md 11.3), so
retail's rig never fails on a mesh either. INFERRED.

### 9.1 The wave's builtins and the restart's tail

- `getEntArray`'s answer over an engine field is kept (`EntArrays`) while
  `ObjectTable::edits` holds and that field's own count reads what it was
  walked at. A wave asks some 500 times for the same few answers. A write
  takes the entity into or out of a kept answer, so a player's `noclass` to
  `player` keeps the `"player"` one.
- `bulletTracePassed` without characters stops where the world stops the
  segment, since the entity pass after it could only shorten it
  (cod11-combat.md 2.7, INFERRED there). The pass's model lookups still
  run, because a model's first lookup in a level touches its reads.
- A kept entry (a model's collision, a weapon file) touches its paths on
  its first use in the new level, when that level's own load would have
  read them.
- The replaced level drops at the next tick's `Cbuf_Execute`
  (`Cod2Game::retired`), off the restart's tick.

### 9.2 The op loop

`bytecode::fuse` names 27 runs of ops, the commonest of the spawn wave
(`spawnpoints[i].origin`, `i < n`, `i++`), and runs each as one op. A fused
op takes its fast path only when the budget covers its whole run and its
values cannot fail; otherwise its run's first op runs alone, so a run cut by
the budget stops where the single ops stop. With the frame's locals held in
the loop and its stack sized at install, this halved the wave's
instructions. Tried and not kept: a 16-byte `Op`, 4% more instructions;
unchecked indexing, no less time on a CPU, and the crate has no `unsafe`.
VERIFIED (counted runs, ours).

## 10. Full servers, every game

Measured at 24 to 32 bots:

- CoD4 and CoD2 playerstate, entity and HUD words are compile-time constants
  (`ix!`, `field!`, `ps!`, `hw!`): looked up by name they took about 5 ms
  of a 32-bot CoD4 frame.
- CoD2's `Player_UpdateLookAtEntity` (Mac 0x1cd1d4, cod2-combat.md 9.2)
  traces 15000 units along every playing client's view each end frame. The
  common collision world's walk cuts by the sweep's axis-aligned box, which
  for a long diagonal ray takes in most of the map. A sweep over 256 units
  therefore drops a model triangle, a terrain partition or a node of those
  alone that its segment passes clear of (`TraceInput::misses`,
  `TraceInput::tight`). Brushes and patches are never culled so: a patch's
  leaf-walk clip met mp_carentan's patch 9 from 56 units off its box, and a
  brush notes a near tie from 160 units off, which sends the trace through
  retail's leaf order and can name the other of two triangles. VERIFIED
  (every sweep traced both ways, 1.1, UO and CoD2 maps, ours).
- The bots' wall feelers and drop probes run only on the ticks that read
  them (`Bot::reads_walls`, `Bot::reads_drops`).
- A client's snapshots cost about 0.07 ms a tick on CoD1 1.1 and CoD2,
  measured with 8 spectators. VERIFIED (the runs, ours). UO was not measured.

## 11. 32 bots, the same decisions

- Each clip map node carries the box round its leaves' brush boxes and
  AABB tree roots (`clipmap::Reach`). A sweep whose box, grown by the
  trace's box and a unit, misses it passes the node over: every test under
  it would fail on that axis, so the result is the same. Brush trees,
  brushes, AABB nodes, triangles and borders carry such boxes too. This
  holds for CoD2's and CoD4's traces.
- Two of these boxes need care. 1.7 meets a face where the sphere's line
  pierces it, `0.125 / sin` past the contact, so only a steep sweep passes
  a triangle by its box. A border is met up to a radius behind the start.
- A brush met from two leaves is tested twice, and the second test stays: it
  can write `contents` over a brush between.
- CoD4's bot world holds still for the level, so `BotWorld::STILL_WORLD`
  keeps each probe's verdict by the feet's bits. CoD1 and CoD2 move brushes
  under their bots and keep probing.
- The bots' plans run on worker threads. Their pmove does not: each step
  clips the bodies the earlier bots' cmds relinked this frame, and an anim
  event draws its `rand()` off the generator the level shares.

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
frame (section 8).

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
- vcod-server draws off its own `holdrand` (`Cod4Game::hold`), so its gaps
  differ and the bounds hold.

## 14. 60 bots beside the client

A laptop's client and server share the chip's power: the server runs at
about half its speed beside the client. VERIFIED (instructions a second, a
Ryzen 7 PRO 5850U, ours). Beside it neither eight bot threads for the four
of `MAX_THREADS` nor a shorter `SPIN` for the pool's workers cut the long
ticks, and eight threads take cores the client wants. VERIFIED (live runs,
ours).

### 14.2 `bulletTracePassed` stops on the world

`SV_TracePassed` (0x817d0fe) calls the world test at 0x817d139 and returns
0 when it hits (`jne 0x817d2bd`, `xor %eax,%eax`) before the static
models (0x817d2b0) and the entity walk (0x811e6c0). INFERRED (the
instructions, this doc's rule). vcod's sight form returns there too.

### 14.3 The end frame's poses on first read

The end frame keeps each playing body's pose inputs for the next frame's
script tag reads and poses on the first read (`PosedBody4::pose`): 73 bodies
were read in 1200 frames of 60 bots. VERIFIED (a count, ours). The inputs
are the frame's own, so the pose is the same.

### 14.4 A body's pose kept within a frame

A round whose broad box meets a body takes the frame's last pose of it while
the time, the rig, the frame and the controls read the same bits
(`PoseKey`). The body's end frame drops it, the only place its clips move.

## 15. UO's drivers

### 15.2 A drive plan's search

The worst ticks of 60 bots on mp_rhinevalley were a driver's A* over the
nodes its hull fits, most of them for a goal no hull reaches, which runs to
`PLAN_EXPANSIONS`. A search looks a fit up about three times a node, so the
fit cache hashes with FxHash.

### 15.4 The fits at the level's start

- Where the graph is built on the tick, the warm pass takes every missing
  fit at once on the bots' threads when the graph lands, after a link
  change, and when a vehicle of a new size spawns.
- A server that builds its graph in the background must not hold a frame for
  the pass, 340 ms on mp_rhinevalley. `HullFits::warm_off_tick` sends the
  missing fits to a thread of their own, over a copy of the collision, and
  each tick files the answers that came back. A plan runs the tests it
  finds missing until then.
- A fit taken early answers as one taken later unless the world under its
  box changed. `HullFits::relink` drops the fits that meet where a submodel
  whose link or pose changed clipped before or clips now. With it no plan of
  five `bas` matches or of the `dom` and `tdm` runs read a stale fit.
  VERIFIED (every fit read was tested again, ours).
