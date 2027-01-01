# CoD 1.1 MP: players clipping players

How a live player blocks another on a stock 1.1 MP server: which trace masks
see a player, what contents a player carries in each state, how the server's
trace clips one capsule against another, when the entity's box is linked and
packed into the wire `solid`, how the client's prediction clips the same
players, `StuckInClient` (the end-frame push that separates two players found
inside each other), and the landing stun that shares the push's timer
(section 8). Sections 8.9, 9 and 10 read the retail captures; section 11 is
what vcod does and section 12 where it differs. Section 13 covers 1.5's and
UO's `PM_trace`, the touch list both patches notify, and 1.5's push.

No document-level default label: every claim carries its own. VERIFIED is a
byte read out of a module or a committed capture (an immediate, a relocation,
a string, a store at an offset, a fixture line). INFERRED is anything read off
control flow, including the order of two stores, every branch condition, and
what a field means.

Modules:

- `game.mp.i386.so`, the 1.1d Linux dedicated server's MP game module.
  Addresses are its own VAs as `nm -D`, `objdump` and
  `python3 tools/re/annotate_func.py <elf> <symbol|0xaddr>` print them; a
  Ghidra export at +0x10000 shows each one 0x10000 higher. The module is
  position-independent: a call or data reference reads only with its
  relocation resolved, which `annotate_func.py` does. `PM_Jump` (0x2eb98),
  `PM_Friction` (0x2e460), `PM_WalkMove` (0x2f258) and `PM_DropTimers`
  (0x32a44) have no dynamic symbol; the names describe what the bytes do.
- `cod_lnxded`, the 1.1d dedicated engine, stripped, absolute addresses.
- `cgame_mp_x86.dll` 1.1, image base 0x30000000.

Offsets, in the game module. `ent` is a gentity (stride 0x314), `cl =
ent+0x158` its client, the playerstate at `cl+0`.

| offset | meaning | evidence |
|---|---|---|
| `ent+0x9c` | `s.solid` | VERIFIED, `SV_LinkEntity`'s stores at `cod_lnxded` 0x80908da, 0x80909f7 and 0x8090a00 |
| `ent+0xf4` | `r.svFlags`; 0x200 the capsule flag | VERIFIED, `ClientConnect` stores 0x200 there (0x4258f); the meaning is INFERRED from `CM_TempBoxModel` (section 2.1) |
| `ent+0xfc` | `r.bmodel` | VERIFIED, `SV_LinkEntity` tests it at 0x80908d1, beside the 0xffffff store; the name is INFERRED |
| `ent+0x108` / `+0x10c` / `+0x114` | `r.mins.z` / `r.maxs.x` / `r.maxs.z` | VERIFIED, the three loads in `SV_LinkEntity` (0x809094c, 0x8090900, 0x809099b) and `ClientThink_real`'s stores (0x40539-0x40569) |
| `ent+0x118` | `r.contents` | VERIFIED, `SV_LinkEntity`'s `testl $0x2000001` at 0x80908f0 and every store in section 1.2 |
| `ent+0x14c` | `r.ownerNum` | VERIFIED, read by the entity clip at `cod_lnxded` 0x8090f18 (section 2.1); the name is INFERRED (`cod11-turrets.md`) |
| `ent+0x190` | `clipmask` | VERIFIED, `ClientSpawn` stores 0x2810011 there (0x42732); the name is INFERRED |
| `ent+0x230` | `health` | VERIFIED, entity field table offset 560 (`cod11-turrets.md`) |
| `cl+0xc` | `ps.pm_flags`; byte `cl+0xd` bit 0x1 is 0x100, byte `cl+0xe` bit 0x4 is 0x40000 | VERIFIED, player netfield offset 12 |
| `cl+0x10` | `ps.pm_time` | VERIFIED, player netfield table |
| `cl+0x44` | `ps.speed` | VERIFIED, player netfield table |
| `cl+0x20d0` | `sessionState` | VERIFIED, `cod11-map-cycle.md`; the name is INFERRED |
| `cl+0x21d8` / `+0x21dc` | noclip / ufo | VERIFIED, `G_SetClientContents` compares both against 0 (0x41504, 0x4150d); the names are INFERRED |

Contents bits: `CONTENTS_BODY` 0x2000000, `CONTENTS_CORPSE` 0x4000000,
`CONTENTS_SOLID` 0x1.

## 1. Contents and masks

### 1.1 Tracemasks

VERIFIED: `ClientThink_real` (0x3fee0) stores 0x2810011 into `pm.tracemask`
at 0x400a4 and 0x810011 at 0x40098. INFERRED, off the `jle` at 0x40096: the
first for `pm_type <= 5`, the second above, so bodies stop a live player's
move and not a dead one's. VERIFIED: `ClientSpawn` stores 0x2810011 into
`ent+0x190` (0x42732).

VERIFIED: the cgame's pmove setup stores 0x2810011 and 0x810011 into
`pm+0x34` (0x30029569-0x30029590) and masks 0x2000000 and 0x10000 out of it
at 0x3002959c. INFERRED: the first for `pm_type < 6`, the second above, and
the clear when `cg.snap`'s `pm_type` is 4, the spectator, so a predicting
spectator passes through players and playerclip.

VERIFIED: `CG_PredictPlayerState` (cgame 0x300294f0) falls back to the
interpolated snapshot (0x300291d0) on four tests at
0x3002950f-0x30029544, three globals and `cg.snap`'s `pm_flags` 0x10000
(`PMF_FOLLOW`), and reads no `pm_type` before the mask above. INFERRED, Q3's
order: the globals are demo playback, `cg_nopredict` and synchronous
clients. So the cgame predicts its own spectator, under 0x800011
(INFERRED), its own corpse under 0x810011 and the intermission. vcod
predicts every `pm_type` (`predict::predictable`) and clips the spectator
with `MASK_SPECTATOR`, the same 0x800011.

VERIFIED, 1.1d `PmoveSingle`: the dispatch's `pm_type - 1` table at
`.rodata` 0x70ce8 sends 5 to 0x34456, the function's exit past every move,
and `PM_UpdateViewAngles` returns on 5 at once (0x32d91); the cmd changes
only `commandTime` (0x34074). The server's intermission think runs no
`Pmove`, so its snapshots hold `commandTime`. 7 takes the table's 0x34220,
the linked arm 1 also takes (ground 1023, no move, `PM_Weapon`), not the
dead move. VERIFIED, cgame 1.1 `CG_CalcViewValues` (0x300333f2): at
`pm_type` 5 the view is `ps.origin` and `ps.viewangles`, no eye height,
though retail's intermission snapshot carries `viewHeightCurrent` 60 and
`viewHeightTarget` 60 (the spawn's standing eye,
`mp_carentan-dm-slope-8ms-states-1.1.txt`).

VERIFIED, retail captures through the predictor (`predict_ab`: each snapshot
rebuilt through `from_wire`, the capture's cmds run to the next, origin,
velocity and `viewHeightCurrent` compared bit for bit):

| capture | spectator | corpse | intermission |
|---|---|---|---|
| 1.1d `client-probes/probe_states` | 439 of 439 (372 moving, flown into the roofs and walls over the street and dived onto it) | 79 of 79, killed running, each creeping down the street's grade | 630 of 630 |
| UO `probe_uostates` | 79 of 79 | 59 of 59 | |

A 1.5 or UO corpse killed inside a jump penalty still drops off the ground
every frame, because `PM_CheckLadderMove`'s timer return there wants
`pm_flags` 0x300 too (UO `FUN_0003c9a6`'s opening test, 1.5
`FUN_00037330`'s). The trap: under 1.1's bare `pm_time` test the dead move
holds 29 of UO's 59 snapshots still.

VERIFIED, the linked corpse's arm on all three servers: 1.5b's
`PmoveSingle` table (`.rodata` 0x75ae8, GOT-relative) sends 1 and 7 to
0x286f1, UO's (0x9b9a8) to 0x2de0a, and 6 to the default arm with 0. In
1.1d's linked arm `PM_UpdateViewAngles` keeps its dead return (only
`PM_UpdateLean`, whose wall clamp skips on `pm_type == 1` alone,
0x32c63) and `PM_CheckDuck` (0x316f4) takes its `pm_type > 5` arm, the
dead bounds and `deadViewHeight` with the flat-rate eye. VERIFIED live
(`client-probes/probe_deadlink` on 1.1d,
`mp_carentan-dm-slope-8ms-deadlink-1.1.txt`): a body linked to a
`script_origin` mid diagonal run and killed half a second later keeps
velocity (159, -159, 0) for 24 s of `pm_type` 7, reads `groundEntityNum`
1023 throughout, and only its eye moves, 60 to 8. VERIFIED live on 1.5b and
UO the same way (`probe_deadlink` with `COD_VERSION=1.5` and `uo`,
`mp_carentan-dm-slope-8ms-deadlink-1.5.txt` and `-uo.txt`): the corpse keeps
(13, -157, 0) on 1.5b and (17, -199, 0) on UO, `groundEntityNum` 1023, for
24 s of `pm_type` 7, its eye 60 to 8. vcod: `pmove::dead_linked_move`, which
`cmd::dead_step` takes when `ps.linked` is set, on the server and in the
predictor. Bit for bit: `predictor_holds_retail_linked_corpse_1_1` 481 of
481 snapshots, `predictor_holds_retail_linked_corpse_1_5` 479 of 479, `_uo` 475 of 475. Drawing 7 off the
snapshot differs on 6 of 1.1's, and the dead move would stop the velocity.

VERIFIED, UO `PmoveSingle` (0x3d530, decompile): its head runs ahead of
the `pm_type` dispatch for every type, a corpse included. It calls
`PM_AdjustAimSpreadScale` (0x45dcb) on `ps.weapon`'s def ahead of
`PM_UpdateViewAngles`, and a def whose `hipSpreadDecayRate` reads 0 takes a
decay of 1.0 with no frame scaling (combat doc 2.1), so once the dead
`PM_Weapon` arm has left weapon 0 the cone empties on the next cmd. After
`PM_UpdateViewAngles` it sets `pm_flags` 0x40 on a cmd whose `forwardmove`
is under 0 and clears it on one whose `forwardmove` is over 0 or whose
`rightmove` is not 0, and only then zeroes a dead body's move bytes
(`pm_type > 5`). VERIFIED, captures: on all three servers a corpse whose
client backs up carries 0x40 (`-deadlink-1.1.txt`, `-deadlink-1.5.txt` and
`-deadlink-uo.txt` 20 dead snapshots each, `-states-1.5.txt` 70 of 80), and
every dead snapshot's cone reads 255 or 0. INFERRED: 1.1d's and 1.5b's heads
are UO's in this, from those rows. vcod: `cmd::dead_step` runs both on the
server and in the predictor, and `retail_state_rows` compares the cone and
the flag on dead rows (without them 1 or 2 rows per capture fail).

VERIFIED, retail 1.5b through the predictor the same way
(`mp_carentan-dm-slope-8ms-states-1.5.txt`, `probe_states` with
`+set probe_suicide_wait 10.5`): the spectator spell 439 of 439 (311
moving), the corpse 79 of 79, its intermission 698 of 698. That take kills
the body prone, 1475 ms into the stance change's `pm_time` with 0x2000
set and neither 0x100 nor 0x200, so the corpse rests on 1.5b's ladder
test: under 1.1's bare `pm_time` test 30 of the 79 differ.
`predictor_matches_the_1_5_server_step` runs the same capture through
vcod-server's step and the predictor side by side: 8637 cmds, 0
unpredicted, 0 mismatches.

VERIFIED: `BG_CheckProneValid` (0x2d428) traces with 0x810011 and 0x820011
(0x2d4c2, 0x2d4d2), neither holding 0x2000000; `PM_UpdateLean` (0x32ac8)
traces with 0x2810011 (0x32d07). INFERRED: the prone fit ignores players and
a player cuts a lean short.

INFERRED, from the census in `bsp-ibsp59-format.md`: of the bits above
0x20000 only 0x800000 and 0x2000000 are in a mask, and no stock material
carries either, so against the map the live and dead masks clip the same
brushes.

### 1.2 `r.contents` by state

VERIFIED, each a store to `ent+0x118`:

| value | where | state, INFERRED from the branch that reaches it |
|---|---|---|
| 0x2000000 | `ClientEndFrame` 0x4100b | playing |
| 0 | `ClientEndFrame` 0x40fc9 / 0x40fe1 | noclip / ufo |
| 0 | `ClientEndFrame` 0x40ffc | `sessionState` 1, dead |
| 0 | `ClientEndFrame` 0x40ee0 | intermission |
| 0 | `SpectatorClientEndFrame` 0x4078f | spectator |
| 0x4000000 | `player_die` 0x49c28 | the death edge |
| 0x4000000 | `ClientEndFrame` 0x411b8 | stuck (section 6) |

VERIFIED: `G_SetClientContents` (0x414f8) compares noclip, ufo and
`sessionState` against 0, 0 and 1 (0x41504, 0x4150d, 0x41516) and stores 0
(0x4151f) or 0x2000000 (0x41530); `ClientSpawn` calls it (reloc 0x4274f).
INFERRED: it is the end frame's rule applied once at spawn.

INFERRED: the dead player's next end frame overwrites `player_die`'s CORPSE
with 0, since the dead arm at 0x40ffc stores unconditionally. So a freshly
dead player is outside both masks for the rest of the frame it died in, and
outside every mask after it. A body-queue clone carries contents 0
(`cod11-combat.md` 5.2).

## 2. The server's trace

### 2.1 Entities in `SV_Trace`

VERIFIED: trap 35 (`trap_TraceCapsule`, the case at `cod_lnxded`
0x8088234) calls `SV_Trace` (0x80916f4) with its capsule argument 1
(`cod11-mantle.md`, "The player is a capsule"). VERIFIED: a non-point trace
walks the entities through 0x805a6d8 into the clip at 0x8090f18, which
compares `mask & contents`, the pass entity, and `ent+0x14c` against the pass
entity and its owner, and holds no team compare. INFERRED: an entity is
skipped when the mask misses its contents, when it is the mover, or when the
mover or the mover's owner owns it; teammates block each other.

VERIFIED: `CM_TempBoxModel` (0x804baf8) tests `svFlags & 0x200` and holds
the handle 0x1fe, and `ClientConnect` stores 0x200 into every client's
`svFlags` (0x4258f). INFERRED: the flag selects the capsule handle, and
0x8056310 routes 0x1fe to the capsule-through-capsule clip at 0x8055c04 when
the trace's capsule flag is set, so a player is traced as a capsule.

INFERRED, off `SV_Trace`'s branch on the world trace's fraction: the entity
pass is skipped when the world trace comes back at fraction 0, so a mover
the map already stopped is never reported as hitting a player.

### 2.2 Capsule through capsule

INFERRED, the geometry of Q3's `CM_TraceCapsuleThroughCapsule`, which the
retail primitives below fill in: the Minkowski sum of two upright capsules is
an upright capsule with the summed radius and summed half heights, so the
sweep is the mover's centre against that capsule, a cylinder over the
straight span and a sphere at each end.

The sphere primitive is `cod_lnxded` 0x8055794, the cylinder 0x8055980, the
dispatcher 0x8055c04. VERIFIED: the floats at 0x80cd424 and 0x80cd428 read
0.125 and the one at 0x80cd42c reads 0.5. INFERRED, from the instruction
sequence, for both primitives (the cylinder in the plane, the sphere in
three dimensions), with `rel` the start less the centre and `R` the summed
radius:

- a start with `|rel|^2 - R^2 <= 0` is startsolid, fraction 0, normal `rel`;
- a move with `rel . delta >= 0` (not closing) or a negative discriminant is
  not clipped;
- the hit fraction is the entry root less a 0.125 backoff along the start
  normal, `f = (-b - sqrt(b^2 - a c)) / a + 0.125 |rel| / b`, clamped to 0
  after the `< fraction` test;
- the reported normal is `rel` normalized at the start point, not at the
  contact;
- the cylinder is allsolid when the end lies inside its z-span, whatever its
  xy, and a hit counts only when the raw root's z lies inside that span.

INFERRED, from Quake III Arena `code/qcommon/cm_trace.c`: Q3 differs. It pads
the quadratic's radius by `RADIUS_EPSILON` (1.0), skips a move whose segment
clears `radius + SURFACE_CLIP_EPSILON`, takes the normal at the contact, and
runs its cylinder only on a move with an xy delta. The bump capture decides:
section 9.1's 30.125 stop and section 9.2's 30.02 to 30.08 glances fit
retail's backoff, and Q3's pad holds a glancing walker at 30.10 to 30.18
(section 11).

INFERRED: the 0.5 at 0x80cd42c is the dispatcher's half height. The
dispatcher picks which of the two spheres and the cylinder to trace from the
z relation of the two capsules; its branch conditions are not read in full.

### 2.3 A step does not climb a player

VERIFIED: `PM_StepSlideMove` (0x34fbc) compares the down trace's
`entityNum` (the u16 at trace+0x28, the 48-byte layout in `cod11-combat.md`
3.2) against 0x3f at 0x3533a. INFERRED, off the branch: when the down pass
lands on an entity below 64, a client, the move restores the plain slide's
origin and velocity and returns, with no revert test, no ground snap and no
step event. So a walker pressed into a prone player is not stepped onto its
top sphere. Section 9.1's prone head-on rows capture it.

### 2.4 The capsule sweep's rounding on 1.1d

VERIFIED, `cod_lnxded` 1.1d `CM_TransformedBoxTrace` (0x80568d8): the
mover's box is made symmetric, its offset `(mins + maxs) * 0.5` stored, and
the start and end shifted by it and then by the body's origin, each sum
stored as a float, so the sweep runs in the body's frame. VERIFIED, the same
function: the mover's capsule radius is `min(maxs.x, maxs.z)` of the
symmetric box, its half height `maxs.z`, its sphere offset the difference,
stored. VERIFIED, `CM_Trace` (0x8056310): the delta is the end less the
start, stored, and its squared length stored at `tw+0x24`. VERIFIED, the
dispatcher (0x8055c04): the body's capsule comes off the temp model's
bounds the same way, its spheres at its centre plus and less the offset,
stored.

INFERRED, from the instruction sequence of the sphere (0x8055794): `rel`,
its squared length, the dot with the delta and the discriminant stay on the
x87 stack; the summed radius squared is stored (0x80557d2), and so is the
raw root `(-b - sqrt(disc)) / a` (0x8055903) before the 0.125 backoff;
`0.125 |rel| / b`, with `|rel|` the stored length `VectorNormalize2`
(0x8065bc8) returns, is added on the stack. The sum is compared with the
fraction and stored. INFERRED, the cylinder (0x8055980) the same, except
that the summed radius squared and `a` (the squared xy delta) stay on the
stack, and its z test reads `start.z + (f - backoff) * delta.z`, the root
recovered from the sum.

VERIFIED, `bump_ab` on `mp_carentan-dm-bump-walker.txt`: a sweep in f32 world
coordinates lands one to four ulps off retail on six of the bump capture's
rows (the stand jump's fall onto the target, a crouched head-on stop, a prone
glance); in the body's frame with these roundings every row reads retail's
bits. `movetrace::kept` is the port, run under `Arith::Kept` only. 1.5b's
and UO's stored builds take section 2.5's; the Windows cgames keep the f32
world-frame sweep, not read.

### 2.5 The capsule sweep on 1.5b and UO

VERIFIED, `cod_lnxded` 1.5b and `coduo_lnxded` UO 1.51b, the disassembly:
`CM_Trace` (1.5b 0x805aba1, UO 0x805a9d5) reaches the capsule through
capsule at 0x805b236 (UO 0x805b06a) on the same `0x1fe` model test as 1.1d,
to a dispatcher at 1.5b 0x805a181 (UO 0x8059fb5) whose sphere is 0x8059bb2
(UO 0x80599e6) and cylinder 0x8059e37 (UO 0x8059c6b). The UO copies are
1.5b's instruction for instruction but for the globals' and `sqrt`'s
addresses. The 0.125 backoffs are rodata 0x80d7224 and 0x80d7228 (UO
0x80dca44, 0x80dca48), the half at 0x80d722c. `CM_Trace` stores the box's
centre, the shifted start and end and the delta (`tw+0x18`) and its
squared length (`tw+0x24`) as 1.1d does.

VERIFIED, the same: every float variable is stored, where 1.1d keeps the
stack (2.4):

- the sphere: `rel` (-0x18..-0x10), the summed radius squared (-0x2c),
  `c = |rel|^2 - R^2` (-0x24), `b = delta . rel` (-0x20), the discriminant
  (-0x28), `VectorNormalize2`'s length (-0x34, 1.5b 0x8066a90, which stores
  the squared length and the length), the raw root (-0x4c) and the backed
  off root (-0x30); the backoff `0.125 len / b` stays on the stack;
- the cylinder: the same in the plane, `a = delta.x^2 + delta.y^2` (-0x1c)
  and the backoff (-0x34) stored too, and its z test recovers the root as
  `(f - back) * delta.z + start.z - o.z`, stored (-0x50), against the span
  `(hh - r) + h` (-0x4c);
- the start test reads `0 >= c`, the hit test `fraction > f`, and the hit
  stores `max(f, 0)` and the normal off the start.

VERIFIED, the same: each primitive returns 0 on a hit or a start inside and
1 otherwise, and the dispatcher stops on a 0. Off its branches (INFERRED):
a start whose lower sphere is above the body's top sphere tries the top
sphere first and stops on a hit or a move with `delta.z >= 0`; a start
whose upper sphere is below the body's bottom sphere does the same with the
bottom and `delta.z <= 0`; then the cylinder, then the end sphere the move
crosses into, if it started on the other side. The capsule's radius is
`half.z` when `half.x > half.z`, else `half.x`, off the stored symmetric
box, the body's the same off its bounds.

VERIFIED, retail 1.5b and UO 1.51b (`probe_bump`, 2026-11-14, fixtures
`crates/server/tests/fixtures/playerstate/mp_carentan-dm-bump-15-walker.txt`
and `-uo-walker.txt`, the 1.1d recipe on the same spot): `bump_ab` replays
every snapshot of both runs exact, rebased and free, with the port
(`movetrace::stored`, under `Arith::Stored`). 1.1d's sweep (2.4) on the
1.5b run misses one crouched head-on row by 3.05e-5 (ct 60132), and so
does the f32 world-frame one. The 1.5b and UO fixtures carry `fJumpPeak`
(`jump_peak=`), and the replay takes the penalty's `pm_time` with no flag
(cod15-movement.md 2), as `predict::from_wire` does.

### 2.6 A box against a player

A trace whose capsule argument is 0 meets a player's box, not his capsule.

- VERIFIED (the instructions), `CoDUOMP.exe`: the syscalls 0x26 and 0x27 pass
  0 (0x402844, 0x402885), 0x28 and 0x29 pass 1 (0x4028be, 0x402902).
  `CM_Trace` (0x427ed0) sends a move at the model 0x1fe to 0x427740, the
  capsule through capsule, when its sphere's use flag is set, and to 0x427a50
  when it is not (0x4284a5..0x4284c8).
- INFERRED (decompile), 0x427a50: Q3's `CM_TraceBoundingBoxThroughCapsule`.
  It swaps the two. The player's bounds become the moving capsule, the
  trace's box becomes the temp model, and 0x426a80 clips the one against the
  other's six axial faces, each moved out by the capsule's extent on its axis
  (`tw+0x10c..+0x114`: the radius, the radius, the half height). So the trace
  stops at the player's box grown by its own, 0.125 (0x5b9cb4, VERIFIED
  bytes) short, and its normal is a face of the box.
- INFERRED (decompile): 1.1's `CoDMP.exe` (0x4240a0) and 1.5's (0x425fa0) are
  the same function.
- VERIFIED (the instructions): `CG_Trace` (1.1 cgame 0x30029030, UO
  0x30035310) uses 0x26 and 0x27, and pmove's slot (1.1 0x300290b0, UO
  0x30035390) 0x28 and 0x29. INFERRED, its callers: the crosshair's name scan
  (1.1 0x30016ed6, UO 0x3001a554), UO's client-traced rounds, its flame chunks
  (coduo-diff.md 19.3) and their report take a player as his box.
- The world's brushes meet the box too: VERIFIED (measured) on the traces of a
  UO client's flame chunks, coduo-diff.md 19.3.4, "Its result".
- vcod: `MoveWorld::cg_trace`, beside `box_trace` for the capsule.

## 3. Bounds and the link

VERIFIED: `G_SetPlayerSize` (0x42fd4) reads `g_bounds_width` "30" and
`g_bounds_height_standing` "70". VERIFIED: `ClientSpawn` copies the player
bounds into `r.mins`/`r.maxs` (0x42775-0x427b7), and `ClientThink_real`
copies `pm.mins`/`pm.maxs` into them (0x40539-0x40569) and calls
`trap_LinkEntity` (0x40595). INFERRED: both follow its `Pmove`.
VERIFIED: the stance constants at 0x316f4 read a crouched `maxs.z` of 50
(0x70be0) and a prone one of 30 (0x70bdc).

INFERRED: the box starts at the feet (`mins.z` 0), its top follows the
stance, and every cmd relinks the player once, after its whole `Pmove` chop
and ahead of `G_TouchTriggers` (0x405b3).

VERIFIED: `ClientSpawn` calls `ClientThink_real` and `ClientEndFrame`
(reloc 0x42a76). INFERRED: a spawn links the new body through that
`ClientThink_real`, and `StuckInClient` can run at spawn through that
`ClientEndFrame`.

## 4. The wire `solid`

### 4.1 Packing

VERIFIED, `SV_LinkEntity` (`cod_lnxded` 0x80908b0):

- it tests `r.bmodel` (0x80908d1) and stores 0xffffff into `s.solid`
  (0x80908da);
- it tests `r.contents` against 0x2000001 (0x80908f0) and stores 0 into
  `s.solid` (0x8090a00);
- it stores `zu << 16 | zd << 8 | x` (0x80909ed-0x80909f7), from `maxs.x`,
  `-mins.z` and `maxs.z + 32` (the float at 0x80d6648 reads 32.0), each
  converted by `fistp` under a control word with 0xc00 set (round toward
  zero) and compared against 1 and 255.

INFERRED, the branches: a brush model packs 0xffffff, an entity whose
contents hold neither 0x2000000 nor 0x1 packs 0, and anything else packs the
three bytes, each clamped to `[1, 255]`.

So a player's feet box, `mins.z` 0, packs `zd` 1: the clamp, not the box,
puts the byte there. A client decoding `mins.z = -zd` puts the box's floor
one unit below the feet (section 5).

1.5b (`cod_lnxded` 0x8098ea4) and UO (`coduo_lnxded` 0x8099dee) pack `1 -
mins.z`, and their cgames decode `mins.z = 1 - zd` (1.5's beside its test of
contents 0x2000000, UO's 0x300350d0), so there the floor is the feet's.
1.5b's server is VERIFIED (the instructions). The other three are INFERRED
(decompile).

VERIFIED, the bump capture (`mp_carentan-dm-bump-walker.txt`, first at
lines 27, 2644 and 4815): the target's `solid` reads 6684943 standing,
5374223 crouched and 4063503 prone, which are `(maxs.z + 32) << 16 | 1 << 8 |
15` for `maxs.z` 70, 50 and 30.

### 4.2 When it is written

VERIFIED: `SV_LinkEntity` has two callers, the link trap and the
brush-model setter; `ClientEndFrame` makes no link call; `G_RunFrame` makes
one direct link (0x5082f), at a lower address than its end-frame loop
(0x50ab0-0x50ad7). INFERRED: that link runs ahead of the loop, so a player's
`solid` is packed at the link after each of its cmds and at spawn, never at
end frame, from the contents the last end frame left.

INFERRED consequences:

- a player `StuckInClient` marks CORPSE at end frame keeps its packed
  `solid` on that frame's snapshot and reads 0 from its next cmd's link;
  section 10.1 shows 0 on the snapshot after each push;
- a freshly dead player's `solid` goes 0 at its next cmd, since CORPSE and
  then 0 are both outside 0x2000001;
- a client that sends no cmds is never relinked, so its `solid` stays what
  its last link wrote.

## 5. The client's clip

VERIFIED, the cgame: `CG_BuildSolidList` (0x30028d50) tests
`nextState.solid` and `eType` 3, has one caller, `CG_SetNextSnap`, and walks
`cg.nextSnap`. INFERRED: the solid list is every entity of the newest
snapshot with a non-zero `solid`, items excepted.

VERIFIED: `CG_ClipMoveToEntities` (0x30028df0) decodes the box as `mins =
(-x, -x, -zd)`, `maxs = (x, x, zu - 32)` (the `- 32` at 0x30028eaa), holds
the contents 0x2000000 and 0x1 beside an `eType` 1 test (0x30028eda), and
tests `eFlags & 0x10` (0x30028ee7). VERIFIED: the pmove trace slot
(0x300290b0) passes the capsule argument 1. VERIFIED: retail's player
entities carry `eFlags` 16 (`docs/protocol-1.1.md`, "What a player entity
looks like"). INFERRED: `eType` 1 clips as BODY and every other type as
SOLID, the flag selects a capsule model, an entity whose contents the mask
misses is skipped, and a player clips as a capsule one unit deeper than the
server's.

VERIFIED: the entity's origin comes from `centity+0x1f8`. INFERRED: that is
`lerpOrigin`. VERIFIED, the call sites in `CG_DrawActiveFrame`:
`CG_ProcessSnapshots`, `CG_PredictPlayerState`, `CG_AddPacketEntities`, whose
`CG_CalcEntityLerpPositions` recomputes `lerpOrigin`. INFERRED, from that
order: prediction clips each player where the previous render frame drew it.

INFERRED: the `pm_type` 4 clear in section 1.1 is the only place the cgame
drops players from its own mask.

## 6. StuckInClient

### 6.1 Where it runs

VERIFIED: `G_KillBox` (0x66bf8) has no caller in the module. VERIFIED:
`ClientEndFrame` (0x40e98) compares `ent+0x230` against 0 (0x4119c), calls
`StuckInClient` (0x40934) at 0x411a9, and stores 0x4000000 into
`r.contents` at 0x411b8. INFERRED: for a player with health above 0, a true
return marks that player, and only that one, CORPSE. VERIFIED: `G_RunFrame`
calls `ClientEndFrame` at 0x50abe inside a loop whose bound is `level+0x1e0`
(0x50ab0-0x50ad7). INFERRED: that bound is `maxclients` and the end frames
run in slot order.

### 6.2 The guard and the scan

VERIFIED: `pm_flags` 0x40000 is set in one place, `ClientEndFrame` 0x40fb0,
and cleared at 0x40f11 (the intermission arm), in `IntermissionClientEndFrame`
0x416ae and in `SpectatorClientEndFrame` 0x407b7 and 0x408e0; bg pmove never
writes it. INFERRED, from the branches around 0x40fb0: it is set for a
connected client in `sessionState` 0 or 1, playing or dead, so it reads "this
client owns its view", and it is clear on a spectator, an intermission
client and a client still connecting. VERIFIED: every `!snap` line of the
three bump walker fixtures carries 0x40000 in `pm_flags` (sections 9 and 10).

`StuckInClient` (0x40934). VERIFIED: it tests byte `cl+0xe` bit 0x4 on self
(0x40949) and compares contents against 0x4000000 (0x4096d); in the loop it
tests the same bit on the other slot (0x409b3) and branches to the function's
exit at 0x409b7. INFERRED, the control flow:

- self must carry 0x40000, `sessionState` 0 and contents exactly BODY or
  exactly CORPSE;
- the scan walks every slot `0..maxclients` in order, lower and higher alike,
  and skips a slot not in use;
- a slot in use without 0x40000 returns 0 for the whole scan;
- it skips self, a slot with `sessionState` not 0, health at or below 0, or
  contents neither BODY nor CORPSE.

INFERRED: so one spectator, one intermission client or one client still
connecting, in any slot, turns `StuckInClient` off for every player on the
server. Section 10.3 is the capture.

1.5b and UO pass over such a slot instead. VERIFIED, 1.5b
`game.mp.i386.so` `StuckInClient` (0x3a449): the scan's own-view test on the
other slot (`and eax,0x20000` at 0x3a50e, 1.5's own-view bit) and its
`sessionState` test (`+0x20cc`, 0x3a525) both branch to the loop's
increment at 0x3aaac, as do the in-use, self, health and contents tests.
VERIFIED, UO `game.mp.uo.i386.so` `StuckInClient` (0x4258c): the same
shape (own view 0x80000 at 0x42651, `sessionState` `+0x4504` at 0x42668,
increment at 0x42c03), plus one more skip: a partner whose `s.eFlags`
carries 0x100000 (`and eax,0x100000` at 0x426ce), UO's `EF_IN_VEHICLE`
(`coduo-diff.md` 9). INFERRED: on 1.5 and UO a spectator turns nothing off,
and a seated UO player is nobody's partner. VERIFIED, off the 1.5b and UO
runs of `probe_pushcand` (`cod11-movers.md` 12, "The candidate trace"): with
a spectator connected, two players `setOrigin`ed onto one spot are shoved
apart on the next end frame, both velocities 190 long.

### 6.3 Overlap

INFERRED, from the compares: an inclusive overlap of the two absolute boxes
on x, y and z, then, when both are capsules, `dx^2 + dy^2 <= (self.maxs.x +
other.maxs.x)^2`. So the test is a vertical cylinder of radius 30 over the
two boxes' z spans, with no rounding at the ends, and two players exactly 30
apart, or one standing exactly on another's box top, count as stuck.

#### 6.3.1 Which boxes

VERIFIED, the operands of the compares:

- 1.1d (0x409ff..0x40b32) adds each box up itself, `r.currentOrigin`
  (+0x134) plus `r.mins` (+0x100) and `r.maxs` (+0x10c). It does not read
  `r.absmin` and `r.absmax` (+0x11c, +0x128).
- 1.5b (0x3a585..0x3a633) compares +0x120 and +0x12c, UO (0x426e2..0x42785)
  +0x124 and +0x130: `r.absmin` and `r.absmax`. The link takes 1 off and
  adds 1 to them on each axis (1.5b `cod_lnxded` 0x8099131..,
  `coduo_lnxded` 0x809a139 and 0x809a17b the stores). CoD2 reads the same
  two (`cod2-turrets.md` 14.2).

So on 1.5 and UO two players count as stuck up to 2 apart in z. INFERRED: a
player at rest on a head, whose trace stops him 0.125 above it, is pushed
off there and not on 1.1. vcod: `game::stuck::overlaps`.

### 6.4 The push

VERIFIED: the float at 0x72d30 reads -2^-31 and the one at 0x72d34 reads
1e-4. INFERRED, from 0x40cc3-0x40e58:

- `dir = (other.xy - self.xy) + (j1, j2)`, each `j = -1 - rand() / 2^30`,
  which puts both in (-3, -1]; the constant reads as an overflowed
  `RAND_MAX + 1`. Then a 2D normalize (`VectorNormalize2D`, 0x40bc3);
- each player's speed is `ps.speed` when its horizontal velocity is non-zero
  and 0 otherwise; when both come out below 1e-4, both take `ps.speed`;
- `other.velocity.xy = dir * s_other` (0x40dfb, 0x40e0b) and
  `self.velocity.xy = -dir * s_self`, z untouched;
- both take `pm_time` 300 and `pm_flags |= 0x100`;
- it returns 1 at the first overlap found.

VERIFIED, 1.5b rodata 0x77b68..0x77b78 reads -1.0, 2^31, 1.0, 0.0 and
1e-4, and UO's 0x9de2c..0x9de3c the same five; the jitter at 1.5's
0x3a842 is `fild` of `rand()`, divided by 2^31, doubled (`fld st(0)`,
`faddp`) and less 1.0, added to the difference on the x87 stack before
its store. INFERRED: so on 1.5 and UO each `j = rand() / 2^30 - 1`, in
[-1, 1): two stacked players part in any direction, where 1.1's push always
points them into one quadrant. The speed test reads `sqrt` of the
horizontal velocity above 0.0 where 1.1 tests for a non-zero component, the
same set of cases.

VERIFIED: `ClientEndFrame` stores `ps.speed` at 0x41100. INFERRED: the
store runs ahead of the `StuckInClient` call and writes `(int)g_speed`.
VERIFIED: every `!snap` line of the captures here reads `speed=190`.

INFERRED: both players of a pair run the test in the same end frame, the
lower slot first. The lower slot marks itself CORPSE and pushes; the higher
slot then finds the lower one, which CORPSE still admits, and pushes again,
so the higher slot's write is the one left standing. Section 10.1 reads
that off the wire.

## 7. The knockback timer

VERIFIED, in retail's pmove: `PM_WalkMove` tests `pm_flags` 0x100 and
scales the acceleration by 0.25 (0x2f4d8); `PM_Friction` tests the same bit
and multiplies the ground term's control by 0.3 (0x2e51c); `PM_DropTimers`
(0x32a44) masks 0x100, 0x200 and 0x2000 out of `pm_flags`, stores 0 into
`pm_time` and subtracts `msec` from it. INFERRED, the branches: both scales
apply while the bit is set, and the drop clears the bits and the timer once
`msec >= pm_time` and otherwise counts it down.

INFERRED: `PM_DropTimers` runs from `PmoveSingle` for every `pm_type`, so a
pushed player that is linked, mounted or dead still counts the timer down.
VERIFIED, the still overlap (`mp_carentan-dm-bump-overlap-script.txt` lines
355-362, the target's own lines): `pm_time` reads 300, 300, 250, 200, 150,
99, 49 and 0 on consecutive snapshots, with `pm_flags` 262400 (0x40100)
until the 0.

## 8. The landing stun

Read out of `game.mp.i386.so` with `tools/re/annotate_func.py`.
`PM_CrashLand` (0x2fd68) has no symbol. Offsets beyond the table at the top:
`pm+0xd9` is `pm->waterlevel` (`cod11-mantle.md`, "The wish speed"),
`pm+0x38` the debug level, `ps+0x3c` `gravity`, `ps+0x1c` `origin[2]`,
`ps+0x20..0x28` `velocity`, `pml+0x70` and `pml+0x7c` `previous_origin[2]`
and `previous_velocity[2]` (`cod11-sound-system.md` 9a), `pml+0x50` the
ground trace's surface flags.

### 8.1 Where it runs

VERIFIED: the only `call` to 0x2fd68 in `.text` is at 0x30721, inside the
ground trace (fn 0x30474), behind a compare of `groundEntityNum` with 0x3ff
at 0x306fc. The ground trace zeroes `fJumpOriginZ` (ps+0x68) at 0x305c8,
ahead of that call. INFERRED: it runs on the trace that turns an airborne
player into a grounded one, before `PmoveSingle`'s closing
`PM_SetWaterLevel` (0x3432c) and footsteps (0x34336), so it reads the water
level the frame began with and the footsteps read the velocity it scaled.

### 8.2 The fall height

VERIFIED: `waterlevel` 3 returns at once (0x2fd75). The function loads
`-gravity` (0x2fdb4), 0.5 (rodata 0x70a0c), 4.0 (0x70a10), `previous_origin[2]`
minus `origin[2]` (0x2fdc3, 0x2fddb) and `previous_velocity[2]` (0x2fdd1),
takes an `fsqrt` at 0x2fdfb behind a test of the discriminant against 0 that
returns (0x2fdec-0x2fdf3), and squares the result over twice `gravity`
(0x2fe1b-0x2fe2e) into the height the debug print
`landing vel: %.1f fall height: %.1f` (0x70940) shows. INFERRED: Q3's
quadratic for the impact speed. In closed form the height is
`v0^2 / 2g + (z0 - z)` off the move's start, and a negative discriminant is
no landing at all: no event, no damping.

### 8.3 The damage

VERIFIED: the two bounds are the cvars `bg_fallDamageMinHeight` and
`bg_fallDamageMaxHeight`, read through `R_386_32` relocations at 0x2fe68 and
0x2fe62 (the `vmCvar_t` value at +8). Their `gameCvarTable` rows (0x7e368,
0x7e380) carry the defaults `"256"` and `"480"` and flags 0x208; retail's
systeminfo configstring carries 480 and 256
(`crates/server/tests/fixtures/configstrings/mp_carentan-dm.txt`).

The compares and stores below are VERIFIED at the addresses given; the
branch each one is read as is INFERRED:

- max <= min or min < 0 prints `bg_fallDamageMaxHeight and
  bg_fallDamageMinHeight have bad values` (0x70980) and takes damage 0
  (0x2fe6c-0x2fe94);
- height <= min, ground surface flag 0x1 (`pml+0x50`, 0x2feaa) or
  `pm_type > 5` (0x2feba) take 0;
- height >= max takes 100 (0x2fed7);
- otherwise `(height - min) / (max - min) * 100` (100.0 at 0x70a14),
  through a `fistp` under control word 0xc00 (0x2fefb), which truncates,
  clamped to 0..100 (0x2ff0f-0x2ff23);
- `waterlevel` 2 multiplies that by 0.5 and truncates again (0x2ff2a-0x2ff57).

### 8.4 The stun

VERIFIED: a non-zero damage branches at 0x2ffe6. Damage above 99
(`cmp esi,0x63; jg`, 0x3000a) or ground surface flag 0x2 (0x30013) goes to
0x300d5, which scales all three velocity components by 0.67 (0x70a38) and
sets no timer. Otherwise:

- the stun is `35 * damage + 500` (`lea`/`shl`/`sub` at 0x30020-0x30028,
  0x1f4 at 0x30028), at most 2000 (0x3002e);
- the multiplier is 0.5 (0x70a0c) at a stun of 500 or less (0x3003b), 0.2
  (0x70a28) above 1499 (0x30050), and between them
  `0.5 - (stun - 500) / 1000 * 0.3` (0x70a2c, 0x70a30, 0x70a34 at
  0x30060-0x3007e);
- the debug print `landing stun time: %i speed mult: %.2f` (0x709e0) at
  `pm+0x38 > 1` (0x30085);
- `pm_time = stun` (0x300af), `pm_flags |= 0x100` (0x300b4), and all three
  velocity components times the multiplier (0x300b8-0x300d1, stored at
  0x300fa).

Both arms then call `BG_AddPredictableEventToPlayerstate(0x74 + material,
damage, ps)` (0x30102-0x30123), the material being bits 20-24 of the ground
surface flags, or 0 under flag 0x2000 (0x30109-0x3011c). 0x74 is 116,
`EV_LANDING_PAIN_*` (`cod11-events-and-fx.md`).

INFERRED, from the arithmetic: damage 1 stuns 535 ms at 0.4895; the
multiplier reaches 0.2 at damage 29 (1515 ms) and the timer pins at 2000
from damage 43. A fatal fall (100) and a slick floor never stun. The flag is
OR'd in, so a hit's 0x200 survives a landing, while `pm_time` is
overwritten.

### 8.5 What the timer does

VERIFIED, the readers in the pmove range (0x2c000-0x3b000): of `pm_flags`
0x100, `PM_WalkMove` (0x2f4d8) and `PM_Friction` (0x2e51c), section 7; of
`pm_time`, `PM_CheckLadderMove` (0x336f6, returning at 0x3393f), the end of
`PM_SlideMove` (0x34f83) and `PM_DropTimers` (0x32a50). `PM_CheckJump`
(0x2ebbb-0x2ebca) tests `pm_flags` 0x800, 0x2000 and 0x1, not 0x100.
`PmoveSingle` calls `PM_CheckLadderMove` at 0x342f4, before `PM_DropTimers`
at 0x342f9.

INFERRED, what a stunned player gets while the timer runs: a quarter of the
walk acceleration and 0.3 of the ground friction's control term; no ladder
check, which leaves last frame's `PMF_LADDER` (0x10) as it was, since the
early return comes before step 4 of `cod11-mantle.md`'s "Ladders" clears it;
and the jump stays available.

VERIFIED: `PM_SlideMove` copies the velocity into a local at 0x347d4-0x347e7,
replaces its z with the gravity-applied end velocity at 0x34838, and at
0x34f83-0x34f9c, when `pm_time` is non-zero, stores that local back into the
velocity. The three early returns, all solid (0x348a5-0x348b8), too many
planes and the three-plane stop (0x34a4b-0x34a6c), jump past it to 0x34fac.
INFERRED: Q3's "don't change velocity if in a timer": under any running
timer the slide's clips do not reach the velocity, and the move itself is
unchanged. VERIFIED: the only `pm_time` stores in the pmove range are
0x2ffd7 (8.7), 0x300af (8.4) and `PM_DropTimers` (0x32a66, 0x32a72); there
is no water-jump timer.

VERIFIED, a retail 1.1d run: `probe_fall` with a `--probe-fall-walk 315`
client, which holds forward at world yaw 315 on every cmd, so each stunned
landing walks the player diagonally into the street's south wall, whose
plane the player's origin meets at y 1815.128
(`crates/server/tests/fixtures/playerstate/mp_carentan-dm-fall-walk.txt`).
Rows under the stun read the player on that plane with a velocity into it:
`ct=19967 origin=1026.589,1815.128,-39.875 vel=157,-152,0 ...
pm_flags=0x40100 pm_time=573` (line 213), and further along, where the
street rises, `ct=20536 ... vel=160,-157,10 ... pm_time=4`; the next row,
`ct=20566`, has `pm_time` 0 and reads `vel=169,0,11` on the same plane.
VERIFIED, vcod: without the restore ours reads `vel=149,0,0` on the wall
under the stun; with it, every stunned row's velocity, `pm_time` and
`commandTime` match retail's. INFERRED: the velocity survives the wire
because `PmoveSingle`'s tail (0x34398) only replaces a velocity at least
twice the move, and a 45-degree slide moves 0.71 of it.

VERIFIED, a retail 1.1d run with a hit's timer (`pm_flags` 0x200, combat doc
16.1) instead of the landing's: `client-probes/probe_slide` sets the same
walker down at (960 1830), 15 units north of that wall, and 0.3 s on sets off
a `radiusDamage` beside it with `maxDamage` equal to `minDamage`
(`crates/server/tests/fixtures/playerstate/mp_carentan-dm-slide-hit.txt`).
A 200 blast from 40 north pushes the standing player into the wall at 240
(knockback 60, timer 120), and the rows under the timer read it on the
wall's plane with the push intact, `ct=14634 origin=988.845,1815.125,-39.875
vel=190,-240,0 ... pm_flags=0x40200 pm_time=120` through `pm_time=22`; the
next row, `ct=14782`, has the timer gone and reads `vel=181,0,0` (lines
84-87). The 100 blast reads `vel=190,-120,0` under its 60 ms timer, the
north-west one `vel=360,-170,0`. A blast from the east (line 161 on) pushes
against the walk, and under its timer the walk's own accel into the wall
piles up unclipped: `vel=-50,0,0`, `-47,-9,0`, `-44,-18,0`. A second blast
one frame into the first's timer adds its push without restarting the
timer: `vel=184,-480,0 ... pm_time=70` (line 189). INFERRED: the restore is
the same for either timer bit, as 0x34f83 tests `pm_time` alone. The row
after that one, `ct=26749 vel=193,-9,0 pm_time=3` (line 190), ran a 67 ms
cmd as a 66 ms and a 1 ms step, both still under the timer; INFERRED: its
velocity is the tail's (0x34398) replacement off the 1 ms step's move, not a
clip. VERIFIED, vcod: ours matches every row past the first trial; with the
restore skipped under 0x200, 36 rows differ
(`fall_ab::a_hit_slide_along_a_wall_keeps_its_velocity_as_retail_does`).
Section 10.4 is `StuckInClient`'s 0x100 push into a wall.

### 8.6 The damage-free ladder's parm

VERIFIED: ahead of the 0x2000 arm, 0x2ff5a-0x2ffa6 compute
`(height - 12) / 26 * 4 + 4` (12.0 at 0x70a18, 26.0 at 0x70a1c, 4.0 at
0x70a10), truncated and capped at 24, or 0 at a height of 12 or less, into
`ecx`, and the land arm pushes `ecx` as the parm of `0x5d + material`
(0x301db-0x301fc), the material 0 under flag 0x2000 (0x301e4). The walk- and
run-step arms push event 0 on material 0 (0x30194), which
`BG_AddPredictableEventToPlayerstate` drops (`test eax,eax; je` at
0x2e31e). INFERRED: a land event always plays, on the default surface if no
other, with the view-bob amount (`cod11-sound-system.md` 7b, "own client
only: view bob") as its parm; only the two step arms fall silent.

### 8.7 The 0x2000 arm

VERIFIED, 0x2ffb3-0x2ffe0: when `|fJumpOriginZ| > 0.001`, `pm_time` 200 and
`pm_flags |= 0x2000`, ahead of the damage branch. 8.1's store at 0x305c8 has
zeroed that field before the only call, so the arm never arms
(`cod11-mantle.md`, "Jumps").

VERIFIED, the setters: in a full `objdump -d` of `game.mp.i386.so` the only
instruction that ORs the bit in as an immediate is `or BYTE PTR
[eax+0xd],0x20` at 0x2ffe0; no other `or` or `mov` takes the immediate 0x2000
into a register or a `pm_flags`-shaped operand (the one `mov` of 0x2000, at
0x4276b, writes `[esi+0x17c]`), and `PM_DropTimers` clears it (0x32a44).
VERIFIED, the path: the branches into 0x30687, 0x30685 and 0x306e0, the
blocks that lead to the call at 0x30721, are at 0x305d5, 0x305e9, 0x30615
and 0x30695, all after the store at 0x305c8, and the store sits on the
fall-through from 0x305b4, the trace that hit something. INFERRED: no frame
reaches `PM_CrashLand` with `fJumpOriginZ` set, so retail never carries
0x2000.

VERIFIED, the readers of the bit in the pmove range (0x2c000-0x3b000):
`PM_CheckJump` at 0x2ebc3 (`cod11-mantle.md`, "The gates") and
`PM_Friction` (0x2e460) at 0x2e530; the other `test ah,0x20` and
`test dh,0x20` there read the ground trace's surface flags (`pml+0x50`,
loaded at 0x2ed90, 0x30109, 0x30153, 0x30180, 0x301df and 0x32161).
VERIFIED, `PM_Friction`'s ground term: taken at `waterlevel` 1 or less
(0x2e4db), on `pml.walking` (0x2e4e4), off a slick surface (0x2e4ed) and
without `pm_flags` 0x200 (0x2e4fb); the control is the speed, at least 100
(rodata 0x70868); `pm_flags` 0x100 multiplies it by 0.3 (0x2e51c-0x2e523),
and only when 0x100 is clear does 0x2000 double it (`fadd st,st` at
0x2e537); then 5.5 (0x70870) and `frametime`. INFERRED: a landing lockout
would stop a player twice as fast and refuse a jump for 200 ms; with the arm
dead neither happens. vcod's 1.1 rules model neither the flag nor its two
readers (1.5's `pm_flags` 0x2000 is its jump penalty, `cod15-movement.md`).

VERIFIED, `annotate_func.py` on the ground trace (0x30474): the store at
0x305c8 follows the `jne` at 0x305b4, which skips the no-hit call to fn
0x3037c on a trace fraction other than 1.0, and every path to the call at
0x30721 passes through it; the call is the only entry to `PM_CrashLand`.
VERIFIED, on the wire, the bump walker's three jump landings, each the first
grounded snapshot of its phase (`mp_carentan-dm-bump-walker.txt`):

| landing | ct | `pm_flags` | `pm_time` |
|---|---|---|---|
| stand/jump | 39682 | 0x40008 | 0 |
| crouch/jump | 70832 | 0x40108 | 101 |
| prone/jump | 97632 | 0x40108 | 151 |

The two timed ones are `StuckInClient`'s 300 from the push at 70633 and 97483
run down by the frames since; an armed lockout would have overwritten
`pm_time` with 200. VERIFIED: of the 16205 `pm_flags` values in the committed
fixtures under `crates/*/tests/fixtures`, none carries 0x2000. `bump_ab.rs`'s
`no_jump_landing_arms_the_0x2000_lockout` holds the three landings.
INFERRED: porting the arm would add a branch no retail frame takes; vcod
leaves it out.

### 8.8 The game half

Read out of `game.mp.i386.so` with `tools/re/annotate_func.py`.

VERIFIED, `ClientEvents` (0x3fd24): the loop takes events 0x74 to 0x8a
(`cmp eax,0x16` at 0x3fec0 on `event - 0x74`) into the fall arm. The arm
compares the entity's `eType` (`ent+0x4`) with 1 at 0x3fec9 and on any other
value jumps to the function's exit at 0x3fed3, not to the next event.

VERIFIED, the arm (0x3fd82-0x3fe15):

- a parm above 99 (`cmp esi,0x63`, 0x3fd82) loads 1.1 (rodata 0x72c7c,
  `0x3f8ccccd`); otherwise `fild parm` times 0.01 (rodata 0x72c80,
  `0x3c23d70a`, which is 0.00999999977648 as a float);
- a share of exactly 0 (`fldz; fucomp; je` at 0x3fd9c-0x3fda8) skips the
  event;
- `fild ps.stats[2]` (`cl+0xfc`, `cod11-items.md`) times the share, and
  `level.time + 200` (0xc8) stored at `ent+0x224` (0x3fddb);
- the product through `fistp` under control word 0xc00 (0x3fdee-0x3fdfa);
- `G_Damage(ent, 0, 0, 0, 0, damage, 0, 0x15, 0)` (pushes at 0x3fde1-0x3fe0c,
  call at 0x3fe0d). The 0x15 is `MOD_FALLING` (`cod11-combat.md` 4.1).

VERIFIED: `ent+0x224` is the field `P_DamageFeedback` reads at 0x3f6d3 and
compares with `level.time` before it raises `EV_PAIN`
(`cod11-combat.md` 6, step 9). The arm also writes `(0, 0, 1)` into a local
at 0x3fdba-0x3fdc8 that nothing pushes.

INFERRED, from the operations: the damage is the parm's percentage of the
max health, truncated toward zero, and a parm of 100 does 110 percent. Every
step runs on the x87 stack, so the only rounding is the float 0.01 itself:
`parm * 0.01f` lands just under each whole share and the truncation takes
one off, as 8.9 measured. The `pain_debounce_time` store holds off the end
frame's `EV_PAIN` for 200 ms, so a fall raises only its landing pain. A
landing in a cmd whose ring already holds four newer events is dropped with
them, as any event is (`cod11-combat.md` 16).

1.5 and UO store each step as a float. VERIFIED, 1.5b `game.mp.i386.so`
`ClientEvents` (0x38e6e): `fild parm` times the 0.01 at .rodata 0x77aa4,
`fstp` to a float local (0x38f2a), `fild ps.stats[2]` times that local,
`fstp` again (0x38f54), then `fistp` under control word 0xc00 (0x38fb3).
VERIFIED, UO `game.mp.uo.i386.so` `ClientEvents`: the same two stores
(0x4091c, 0x40946) and the `fistp` (0x409a5). INFERRED: the two float
roundings lift a share that sits just under a whole number back onto it, so
21 percent of 100 does 21 on 1.5 and UO where 1.1 does 20; 40 percent still
does 39. VERIFIED, `mp_carentan-dm-dmgmove-1.5.txt` and `-uo.txt` (13.6):
damage callbacks of 21 and 22 where vcod's 1.1 rule gave 20 and 21. vcod:
`fall_damage`'s `stored` arm (`crates/server/src/server/sim_ops.rs`).

INFERRED, from 4.2 and 4.4 of `cod11-combat.md`: the four null pointers
reach `CodeCallback_PlayerDamage` as undefined `eInflictor`, `eAttacker`,
`vPoint` and `vDir`, weapon 0 as `"none"` and hit location 0 as `"none"`, at
the shipped table's `none` multiplier of 1. 8.10 measured all of it.

### 8.9 What retail measured

A retail 1.1d run: `probe_fall` dropped a `--probe-fall` client (16 ms cmds)
onto the mp_carentan street, a 4-degree grade at (900 1930), from five
heights (recipe in the script's header). Both halves'
lines are `crates/server/tests/fixtures/playerstate/mp_carentan-dm-fall.txt`,
which no gate reads. VERIFIED, each the first grounded snapshot after the
drop (fixture line in the first column):

| line | drop | fall | event, parm | `pm_flags`, `pm_time` | health after |
|---|---|---|---|---|---|
| 29 | 100 | 105.15 | 110 (93 + 17), 18 | 0x40000, 0 | 100 |
| 48 | 300 | 305.24 | 133 (116 + 17), 24 | 0x40100, 1290 at ct 25750 | 77 |
| 95 | 340 | 345.17 | 133, 41 | 0x40100, 1918 at ct 33734 | 60 |
| 156 | 420 | 425.19 | 133, 79 | 0x40100, 1983 at ct 41834 | 22 |
| 220 | 520 | 525.13 | 133, 100 | 0x40000, 0, `pm_type` 6 | 0 |

VERIFIED: after the 300 drop `pm_time` falls by each snapshot's
`commandTime` step, to 2 at ct 27038 (line 74), and reads 0 with 0x100 gone
at 27066 (line 75). INFERRED: `35 * 41 + 500` is 1935 and 1918 is that less
one 17 ms cmd; 1983 is 2000 less one; 1290 is 1340 less 50 ms, so the 300
drop landed 50 ms before its first grounded snapshot. The fatal fall carries
no timer, as 8.4 reads. Health drops by 23, 40 and 78 where the parm says
24, 41 and 79: 8.8's `parm * 0.01` in single precision lands just under the
whole number, which the truncation then loses.

VERIFIED, vcod: our pmove dropping the same falls onto flat ground reads
parms 18, 24, 42 and 78 at 16 ms frames and 18, 25, 44 and 81 at 17 ms. The
velocity multiplier is not visible in this run: each landing was vertical,
and the next walk frame's ground clip zeroes a vertical velocity whatever it
was scaled to.

The parm is a function of the cmd lengths, and retail's fall is ours given
the same lengths. VERIFIED, the two runs of 8.10, whose client logged the
`serverTime` of every cmd it sent (the fixtures' `CMDS` lines): stepping each
airborne snapshot's `origin[2]` and `velocity[2]` through the cmds between it
and the next, with gravity 800, the averaged-velocity move and the
round-to-nearest velocity snap, reproduces every later airborne snapshot's
velocity exactly and its height to the third printed decimal. VERIFIED: the
same 340 unit drop landed parm 40 in one run and 43, 43 and 42 in three
others; the stock-bounds parms of two runs, 25, 40, 77, 43, against ours at a
fixed 16, 17, 17 ms cadence, 25, 44, 80, 44, were cadence, not physics.
INFERRED: the snap keeps 13 of a 16 ms cmd's 12.8 of gravity and 14 of a
17 ms cmd's 13.6, but 14 of an 18 ms cmd's 14.4 and 26 of a 33 ms cmd's
26.4, so a client whose cmds run 16 and 17 ms gains impact speed over the
fall and one with odd lengths in between gains less or loses.

VERIFIED, the roundings the move takes, all on the x87 with a float store at
the end of each expression:

- `pml.frametime` is `pml.msec` through `fild`, times the float 0.001 at
  rodata 0x70ce0 (`0x3a83126f`), stored (`PmoveSingle` 0x340b8-0x340c4). It
  is one ulp above `msec / 1000` at 18 ms and differs at 32 of the 66
  lengths a step can have;
- `PM_SlideMove`'s gravity: `gravity` through `fild` times `frametime`,
  subtracted from `velocity[2]` (0x34811-0x3481c), stored as the end
  velocity with `fst` (0x3481e) and, still unrounded, added to
  `velocity[2]` and halved (0.5 at 0x70d74) into `velocity[2]`
  (0x34826-0x3482f);
- the move's end point, `time_left * velocity + origin` per axis, stored
  once (0x3491c-0x34928);
- `PM_ClipVelocity` (0x3460c-0x3466b): the dot product, its product with
  the 1.001 overclip or its quotient by it, and each component's
  `in - normal * backoff` stay on the stack, and only the stored component
  is rounded.

INFERRED: each is a single rounding of the exact value, which `pmove.rs`
gets by computing in `f64` and storing to `f32`. VERIFIED, vcod: with
`msec / 1000` in place of the float thousandth, one row of the wider-bounds
run (`ct` 22135) reads a height 0.001 above retail's. VERIFIED:
`PM_SlideMove` reloads the averaged velocity from the playerstate for the end
point (`time_left` at 0x3491c times ps+0x20 at 0x34922), so no unrounded
register value carries into it. VERIFIED, vcod: the corpse rests on terrain
triangle 2838 of `mp_carentan` (normal `(0, -0.0712, 0.9975)`), no patch.

VERIFIED, the rest of the move's roundings, all in `game.mp.i386.so`:

- `AngleVectors` (0x3b228) takes each view angle to radians by the double
  `pi / 180` (rodata 0x72930), stores it as a float, and stores its
  `fsincos` results; the vectors are their products rounded once.
- `PM_Friction` (0x2e460) stores the speed and keeps the drop and the
  scale on the stack; each component is rounded once.
- `PM_WalkMove` (0x2f258): the cmd scale (0x2e690) returned on the stack
  and stored (0x2f2c4); `pml.forward` and `pml.right` with z zeroed,
  clipped onto the ground plane inline and normalized each
  (0x2f2c7-0x2f3db), combined by the stored cmd bytes and normalized again;
  the wish speed is that stored length times the stored scale, on the
  stack. The accelerate (0x2f4e4-0x2f57c) keeps the dot, the add and the
  rate on the stack and rounds each component of `v + dir * speed` once.
  The ground clip stores the speed first and scales the normalized clip by
  it (0x2f5b8-0x2f6b3).
- `PM_SlideMove` (0x347c0): `time_left - time_left * fraction` rounded once
  (0x34a01); the planes compare against 0.99 as a float and 0.1 as a
  double; the crease is `CrossProduct` (0x3d86c, one rounding per
  component), `VectorNormalize` (0x3d8d8) and the dot on the stack, scaled
  and rounded once; the velocity is cleared once `numplanes > 7`
  (0x34a1c), where Q3 has 5.
- The trace's end point is `CM_BoxTrace`'s (`cod11-mantle.md`, "The
  terrain clip's arithmetic").

VERIFIED, vcod: with `CM_BoxTrace`'s end point alone, both free-fall rows
(`ct` 21789 and 21985) and the corpse run's three free-fall rows close; a
clear move's end point is `start + delta` with `delta` taken between the
box-centre-shifted points, and the 35-unit shift rounds the start whenever
it crosses a power of two. With the terrain clip, the brush clip, the slide,
the friction and the walk ported as above, every row of all four `fall_ab`
fixtures matches retail to the printed thousandth: the corpse's nine terrain
rows, the south wall's 1815.128 rows and the pillar jitter included. Each
port is needed: the terrain port alone closes the corpse rows and leaves the
walk's jitter phase three drops off retail's; the slide's float order and
`MAX_CLIP_PLANES` bring the jitter's runs onto retail's but hold a landed
state retail never reads; the walk's wish and accelerate order close that and
the wall rows. INFERRED, from the slide's trace: the 1815.128 rows are a cmd
that ends drifting 0.0025 off the wall at the overclip's 0.159, and retail's
1815.125 rows are a cmd whose clip against the ground and then the wall turns
the dot with the ground plane negative, which sends the velocity along the
crease of the two, with no y; the sign of that dot is the last bit of the
walk's velocity.

VERIFIED: the first frame of a drop from rest takes the tail of
`PmoveSingle` (0x34398-0x3443d): it moves `400 * t^2` while its end
velocity is `800 * t`, exactly twice the move over the frame time, and on
both sides the velocity comes out as the move over the frame time, -6 after
a 15 ms or 16 ms first cmd.

VERIFIED: `setorigin` on a player puts it one unit above the vector it is
given: each drop's first snapshot reads 263.000 for `(900, 1930, 262)`.

### 8.10 What retail measured of the damage

Retail 1.1d runs with the probe extended: a sixth drop at `maxhealth` 200
ahead of the fatal one, and the damage and killed callbacks wrapped to log
their arguments (recipe in `probe_fall`'s header). One ran
at the stock bounds, one under `+set bg_fallDamageMinHeight 200 +set
bg_fallDamageMaxHeight 1000`, with the client logging every cmd's
`serverTime` (8.9): `crates/server/tests/fixtures/playerstate/mp_carentan-dm-fall-damage.txt`
and `mp_carentan-dm-fall-damage-cvars.txt`, which
`crates/server/tests/fall_ab.rs` gates. An earlier pair without the cmd log
read the same callback lines.

VERIFIED, the damage callback's arguments on every landing of both runs:
`inflictor undefined attacker undefined ... dflags 0 mod MOD_FALLING weapon
none point undefined dir undefined hitloc none`. VERIFIED, the fatal fall's
killed callback: `inflictor ent1022 attacker ent1022 damage 110 mod
MOD_FALLING weapon none dir (0.00, 0.00, 0.00) hitloc none`. INFERRED: the
world entity there is `finishPlayerDamage`'s, which starts both pointers at
`g_entities + 0xc49d8` (0x43778-0x43782) and replaces them only through
`Scr_GetEntity`, and the zero direction is its own normalised copy of an
undefined `vDir`.

VERIFIED, each landing pain's parm (the `FALL` line's ring) against the
damage the callback was handed:

| bounds | parm | maxhealth | damage |
|---|---|---|---|
| 256..480 | 24 | 100 | 23 |
| 256..480 | 43 | 100 | 42 |
| 256..480 | 79 | 100 | 78 |
| 256..480 | 42 | 200 | 83 |
| 256..480 | 100 | 100 | 110, killed |
| 200..1000 | 13 | 100 | 12 |
| 200..1000 | 18 | 100 | 17 |
| 200..1000 | 29 | 100 | 28 |
| 200..1000 | 19 | 200 | 37 |
| 200..1000 | 41 | 100 | 40 |

INFERRED: 83 of 200 at parm 42, against the 41 a fixed 100 would give, is
`stats[2]` scaling the share; 83 rather than 84 is 8.8's float 0.01.

VERIFIED: no snapshot of either run carries `EV_PAIN` (187) after a
surviving landing; each carries the landing pain alone. The fatal frame's
ring adds 133 (parm 100), 189 and 155. VERIFIED: the second run's
systeminfo read `\bg_fallDamageMaxHeight\1000\bg_fallDamageMinHeight\200`,
and its parms fell with the wider bounds: 300 units of drop gave 24 at the
stock bounds and 13 under them. INFERRED: a `+set` reaches both cvars
despite flag 0x200, and `PM_CrashLand` reads them live.

### 8.11 A corpse's frame

VERIFIED, a retail 1.1d run: `probe_fall` at the stock bounds with a client
that prints a `FALL` line for every snapshot that moves a corpse
(`crates/server/tests/fixtures/playerstate/mp_carentan-dm-fall-corpse.txt`).
The fatal drop lands at y 1927.943 with `vel=0,-25,-2`. From the next
snapshot on, the body creeps down the street's grade for the rest of the
run: 1927.851 at 54150, 1926.316 at the probe's `after` (56900), 1924.048
at 61300. Every row reads `groundEntityNum` 1022 and a velocity of `0,0,0`
or `0,-1,0`. The creep per snapshot grows with the time its `commandTime`
advanced: 0.014 over 32 ms, 0.048 over 68 ms.

VERIFIED, the code behind it, all in `game.mp.i386.so`:

- `PmoveSingle` zeroes `forwardmove`, `rightmove` and `upmove` for
  `pm_type > 5` (0x3416a-0x34182) and sends `pm_type` 6 down the default
  arm (the jump table at rodata 0x70ce8 holds 0x34274 for it).
- In that arm `PM_DeadMove` (0x2f700) runs after the first ground trace
  and returns at once unless `pml.walking` (pml+0x2c) is set (0x2f706).
- `PM_CheckLadderMove` (0x336e8, called at 0x342f4) runs next. It returns
  while `pm_time` runs (0x336f6); otherwise it clears `PMF_LADDER`
  (0x3377c) and, for `pm_type > 5`, writes `groundEntityNum` 1023,
  `pml.groundPlane` 0 and `pml.walking` 0 and returns (0x33782-0x337a5).
- The dispatch (0x34312) therefore takes `PM_AirMove` (0x2f03c) on every
  dead frame: `PM_Friction` (called at 0x2f045), no wish, no plane clip,
  and `PM_StepSlideMove` with gravity.
- The closing ground trace finds the street again and, since
  `groundEntityNum` read 1023, calls `PM_CrashLand` (0x306fc-0x30721).

INFERRED: a corpse on a grade falls half a frame's gravity, the slide
clips that against the slope, and the closing ground trace lands it, on
every frame. The body moves `0.5 * g * t^2` along the grade per cmd, about
0.007 units at 16 ms on the street's 4-degree slope, whatever its
velocity. The landing's height is a few thousandths of a unit, under the 4
units any landing event needs. A dead move that stops the body instead
leaves it 3 units up the grade.

VERIFIED, the run's cmd log: the client's clock stepped back once, sending
54757 and then 54750, and the server drops the second (`SV_UserMove`'s
`<=` test, docs/protocol-1.1.md). `fall_ab` replays the cmds in the order
they were sent; sorted, 54750 runs first and leaves the corpse 0.006 units up
the grade for the rest of the run.

### 8.12 The walk capture's corpse: a stalled frame

VERIFIED, the walk capture
(`crates/server/tests/fixtures/playerstate/mp_carentan-dm-fall-walk.txt`):
the fatal drop's `PROBE damage` and `PROBE killed` lines read 51950. The
`FALL` row before the death is t 51900 at `commandTime` 50300; the next is
t 53950 at `commandTime` 52150, `vel=134,-134,0`, `pm_type` 6. The client's
`CMDS` lines carry cmds every 16 or 17 ms from 51900 to 52914 and then
53950. The probe's `after` line reads `(1034.14, 1815.13, -39.92)`.

VERIFIED: `ClientThink_real` clamps a cmd's `serverTime` to at most
`level.time + 200` and at least `level.time - 1000` before it takes the
span, and returns on a span below 1 (`game.mp.i386.so` 0x3ff05-0x3ff35;
the table in docs/protocol-1.1.md, "How long a cmd is simulated for").
52150 is 51950 + 200.

INFERRED, from those numbers: the server stalled after its frame at 51950.
Every cmd the client sent up to 52914 ran on `level.time` 51950, the
landing and the death among them, which is why both read 51950; the first
cmd past 52150 ran clamped to 52150; every later one had a span of 0 and
returned. The server then caught up to 53950 with no packets between, and
53950 is the first snapshot after the stall. VERIFIED, three reruns of
the recipe (2026-10-08's `mp_carentan-dm-fall-walk-corpse.txt`, killed at
50750, and two on 2026-11-14, killed at 51700 and 51850): no snapshot
lags its `commandTime` by more than 200 ms anywhere in a run, the fatal
landing included, and the per-second summaries advance the server time by
about 1000 each second. INFERRED: the stall rides the host, not the
recipe: nothing in the probe or the death stops a frame, and vcod replays
it as an input (`WALK_HITCH`) rather than a rule.

VERIFIED: `pm_type` 6 is written by `ClientEndFrame` (0x41079), not at the
death. INFERRED: the cmds after the death inside the stall run as
`pm_type` 0, with forward held, so the dead player walks on. VERIFIED,
stock `maps/MP/gametypes/dm.gsc` in `pak5.pk3`: `Callback_PlayerKilled`
calls `self dropItem(self getcurrentweapon())` before its first `wait`, so
those cmds walk with no weapon at the plain 190 (134 on each axis at yaw
315) instead of the carbine's speed. The cmd at 53950 then runs 1000 ms of
corpse frames (the arrears past a second are dropped), which slide the body
along the south wall to rest.

VERIFIED: the capture shows no corpse row after 53950 because the client
that took it predates the probe's corpse key in `FallProbe::observe`.

vcod: `replay_moves` applies both clamps on the last frame's clock, and
`fall_ab` replays the stall as `WALK_HITCH`: every cmd sent before the
53950 snapshot goes in the frame after 51950, in packets of at most 32,
and nothing runs until 53950. VERIFIED, vcod: the 53950 row matches to the
printed thousandth, `vel=134,-134,0` and `commandTime` included, and the
corpse rests at `(1034.139, 1815.130)`, the `after` line's x and y.

The corpse's height. VERIFIED, the `after` line reads z -39.92 on
`mp_carentan` terrain triangle 2486, whose face is at z -40 and on which a
live player rests at -39.875 in both servers.
VERIFIED, a second retail run of the same probe and client, with no stall
(`crates/server/tests/fixtures/playerstate/mp_carentan-dm-fall-walk-corpse.txt`):
the fatal landing reads z -39.862 at t 50800, and every corpse row from
t 50850 on reads -39.963 or -39.964, sliding at 48 and then at rest. The
corpse on the street's sloped triangle 2838 (8.11) matches ours to the
thousandth, so the sink shows on the flat face only.

INFERRED, from the numbers: each sink is one frame's unstopped gravity,
`0.5 * 800 * dt^2`. The second run's 0.101 is a 16 ms frame from the
landing height; the walk run's 0.04 is the 10 ms step that ends the 1000 ms
chop at 53950, after fifteen 66 ms steps that did not sink. A fall whose end
stays above the face is not stopped at the 0.125 pad, and one whose end
would cross the face is stopped where it starts.

VERIFIED, `cod_lnxded`, what lets that fall through: the leaf walk
(0x8055608) tests every partition's bounds against the trace's before it
clips it. It calls 0x8054c48 at 0x80556e9 with the leaf-partition record's
`+0xc` and `+0x18` vectors, and goes to the patch clip (0x804e944) or the
terrain clip (0x80536c8) only when that returns 1. 0x8054c48 returns 0 when,
on any axis, the record's max is under the trace's `bounds[0]` or its min
over `bounds[1]` (strict compares, 0x8054c5b-0x8054cfc); for a trace that is
not a point (`tw+0xc0` clear) that is the whole test (the jump to 0x8054e68).
The record's two vectors are the partition's bounds: `CM_LoadMap` (0x804b010)
hands `record + 0xc` to `CM_GenerateTerrainCollide` (0x804b24f), which
clears them (0x80526f8, `ClearBounds` 0x8066ec0) and adds every one of the
partition's `vert_count` points (0x8052727, `AddPointToBounds` 0x8066eec)
with no padding. `CM_BoxTrace` (0x8056310) fills `tw.bounds` once, for the
whole move: for a capsule (`tw+0xf4`), per axis, the nearer of the
centre-shifted start and end less `|sphere offset|` and less the radius, the
farther plus both, each stored (0x80565c0-0x8056635); for anything else the
segment's box widened by the trace's own box (0x8056640-0x80566ee). The
clip's 0.125 pad is not in it.

INFERRED, from those: on a flat partition (its max z the face itself) a
fall whose capsule bottom ends above the face has `bounds[0].z` above the
partition's max and never reaches the clip, so it falls the full frame; on
a slope the partition's bounds span the move and the clip runs as before,
which is why the 8.11 corpse matched.

vcod: `TerrainPart` keeps the partition's point bounds and
`CollisionWorld::clip_terrain` skips a partition whose bounds miss the
trace's, computed as above (`TerrainPart::touches`; a point trace takes its
segment's box, `touches_segment`). VERIFIED, vcod: `fall_ab` gates both
corpse heights unmasked, the walk capture's -39.92 and every row of the
second run (the -39.963 and -39.964 rows included).

The point arm of 0x8054c48 (0x8054d0f-0x8054e66; 1.5b 0x8058e29-0x8058ff0,
UO 0x8058c5d on, the same code) runs for a point trace after the box test
passes. VERIFIED, the disassembly: it forms, per axis, the centre offset
`c = (end + start) - (hi + lo)`, the record's extent `h = hi - lo`, the
segment box's span `bounds[1] - bounds[0]` and reads the stored delta
(`tw+0x18`), then three tests in the order x, y, z, each of `cross^2`
against `ext^2` with `cross = delta.j c.k - delta.k c.j` and
`ext = h.k span.j + h.j span.k` for (j, k) = (y, z), (z, x), (x, y): the
separating-axis test of the segment against the box on the axes
`delta x e_i`, in doubled units. 1.1d keeps every product and both sums on
the stack (its `fsts` of the cross term at 0x8054dde is not read back). Of
`c` it reads back x and y (-0x68, -0x6c), each rounded once, and holds z
unrounded; of `h` only y (-0x64) is rounded, of the span x and y (-0x70,
-0x74). The sums `end + start` and `hi + lo` are never rounded. 1.5b and UO
store both sums of `c`, all of `h` and the span, the cross term (-0x48,
-0x44, -0x40) and the extent sum (-0x6c) of each. INFERRED, off the
branches: an axis that has `cross^2 > ext^2` returns 0, and a pass of all
three returns 1.

VERIFIED, gdb on retail 1.1d and 1.5b (2026-11-14,
`client-probes/probe_pointarm` on mp_carentan, slanted `bulletTrace`s near
the spawns; fixtures `crates/common/tests/fixtures/patch/pointarm-1.1.txt`
and `-1.5.txt`, the first 600 calls of each run): over 5534 calls on 1.1d
(1252 pass) and 5433 on 1.5b (1249 pass) the reading above gives the
return on every call, the trace's bounds are the segment's own box and the
delta is `end - start` rounded once. The sample does not tell the stored
cross terms from kept ones, nor the strict test from `>=`.

VERIFIED, gdb on retail 1.1d (2026-12-29, `client-probes/probe_leaforder` on
mp_brecourt and mp_carentan, 115 calls): the listing's sums give the return
on every call. Rounding `end + start` and `hi + lo` first parts on two: the
corner touch of bsp-ibsp59-format.md, "Two surfaces in one place", which
retail passes, and a drop along the edge of a flat partition, which it
fails. Both are the last lines of `pointarm-1.1.txt`.

vcod: `terrain::segment_bounds_meet` runs the arm for a point trace's
terrain partitions and patches, with 1.5b's and UO's stores under
`Arith::Stored` (`terrain::tests::the_point_arm_returns_what_retail_returned`
replays both fixtures). A segment the arm rejects misses the box, but for a
touch: there the build's rounding decides whether the partition is clipped,
and with it which of two triangles that meet at the corner a round reads.

VERIFIED, `cod_lnxded`, a patch record's bounds: the patch branch of
`CM_LoadMap` hands the same `record + 0xc` to `CM_GeneratePatchCollide`
(call at 0x804b36c), which clears them (0x804e26d, `ClearBounds`), adds
every point of the subdivided grid (0x804e2b2, `AddPointToBounds`), and
after `CM_PatchCollideFromGrid` takes 1 off each min and adds 1 to each max
(0x804e2ed-0x804e314). The box is the curve's grid, not the control
points': a bulge whose middle control row stands 64 up has its box top at
33. vcod: `PatchCollide::generate` keeps that box and `clip_patch` runs the
same bounds test before a moving trace's clip (the position test has none:
0x8054648 calls 0x804f49c without it). INFERRED: the test never changes a
patch clip, since the box's unit of padding is wider than the clip's 0.125
and every facet carries its axial bevels; it saves the facet walk.

### 8.13 The second walk run's first drop

VERIFIED, the second run's fixture
(`mp_carentan-dm-fall-walk-corpse.txt`): the `FALL` row at the second drop,
t 17650, reads `origin=900.000,1930.000,263.000 vel=-1,0,0`; the rows
before it are the rest at the south wall of 8.9, alternating between
`0,0,1..3` on 1023 and `-1,0,0` on 1022. The teleport (`setOrigin`) keeps
the velocity, so the second drop starts with x at -1, and its air frames
carry it: from t 17700 on, retail's x reads 0.049 per 49 ms behind a drop
started at rest, with y and z matching. INFERRED: which phase of the
jitter the teleport lands on decides the second drop's start, so a replay
must reach that rest on retail's clock.

VERIFIED, both walk fixtures' `CMDS` yaw words step by -24576 at the spawn
and at every drop (57344, 32768, 8192, 49152, 24576, 0, 40960, 16384,
57344) and differ only in how many cmds carry each. VERIFIED, `probe_fall`
calls `setplayerangles((0, 90, 0))` after each `setorigin`; INFERRED,
retail's `SetClientViewAngle`: the new `delta_angles` is the set angle less
the yaw word of the client's last cmd, so the words that follow depend on
the word in flight at the teleport. The yaw words were not what differed
between the two runs.

vcod, `fall_ab`: before the first drop ours stands still on retail's yaw
words (its last before the drop is 8192 in both fixtures), so the teleport sets
retail's `delta_angles`, and the first drop's replay ends in retail's rest at
the wall. The trap: walking at an absolute 315 until the first drop, on our
own spawn's `delta_angles`, sets a `delta_angles` 8192 off retail's at the
teleport; the replayed first-drop words then walk the player south into
another corner (960.875, 1663.125), and it reaches the second drop at rest
with x at 0. VERIFIED, vcod: every row of the second run from the second
drop on matches, -1 at t 17650 included; the first walk run is unchanged.

## 9. What the bump capture measured

The capture is two committed files from one retail run:
`crates/server/tests/fixtures/playerstate/mp_carentan-dm-bump-walker.txt`
(the `--save-bump` walker's side, "walker line N" below) and
`mp_carentan-dm-bump-script.txt` beside it (the server's `PROBE` lines). The
recipe is in the header and in `probe_bump`'s.
Retail names the gametype `probe_bump`; the files are named `dm` because the
probe runs `dm::main`. Client 0 is the `--probe-bump-target` axis player on a
flat brush floor at (1132, -376, -151.875); client 1 the walker, placed 200
units behind it along -x, both facing +x (`PROBE place` lines). The target
stands, crouches and lies prone in turn; the walker runs the same script
against each stance: a head-on walk, a glance 20 units right of the line,
and a jump from rest 40 units from the target's centre, forward and up held
until it lands. The jump runs in all three stances because a lowered target
is the only one a jump could clear.

Distances below are the walker's origin to the target's on the floor plane.

### 9.1 Head-on

VERIFIED, the last row of each head-on phase:

| target | distance | walker line |
|---|---|---|
| stand | 30.1255 | 357 |
| crouch | 30.1257 | 2889 |
| prone | 30.1256 | 5083 |

VERIFIED: the crouch and prone walks drifted a few units sideways while
pressing in (y -380.05 and -370.45 on those rows), at the same distance.
INFERRED: the stop is the summed radius 30 plus section 2.2's 0.125 backoff
in every stance, and stance changes nothing in xy.

VERIFIED: the prone head-on phase reads `groundEntityNum` 1022 and z
-151.875 on every row (walker lines 4921-5085). INFERRED: a walk into a
prone player's 30-unit capsule does not step onto it, which is section 2.3.

### 9.2 Glance

VERIFIED, the closest row of each glance phase, 20 units off the line:

| target | closest | walker line |
|---|---|---|
| stand | 30.0275 | 650 |
| crouch | 30.0763 | 3190 |
| prone | 30.0182 | 5380 |

VERIFIED: no glance row carries a non-zero `pm_time`. INFERRED: a glancing
walker slides round the target inside the 0.125 band without a push,
because the backoff runs along the start normal rather than padding the
radius.

### 9.3 Jumps: no landing on a head

VERIFIED: no row of any jump or land phase reads the target's entity number
as `groundEntityNum`; each lands on 1022, and the probe wrote a `# BROKEN
<stance>/jump landed on 1022, not on the target` note per stance.

- Standing target, VERIFIED: the walker rose beside it and came down at
  30.1254 (walker line 1125).
- Crouched and prone targets, VERIFIED: at `commandTime` 70633 (walker line
  3649, 29.06 from the target, 32.9 above its feet) and 97483 (line 5839,
  26.67 from it), `pm_time` reads 300 and the velocity (-189.90, 6.31) and
  (-189.50, 13.84), 190 in the plane, with `pm_flags` 262408 (0x40108); the
  target's `solid` reads 0 on the next snapshot (lines 3653, 5843). The
  walker landed 64.2 and 53.3 from the target (lines 3665, 5852).

INFERRED: once the walker's rounded bottom passed over the lowered target's
rounded top at under 30 in the plane, `StuckInClient`'s cylinder test
(section 6.3), which ignores the rounding, read the two as overlapping and
threw the walker off before it could land. A player at rest on a head is
pushed off on 1.5 and UO; 1.1's boxes end under him (section 6.3.1).

### 9.4 The replay against the capture

`crates/server/tests/bump_ab.rs` replays the walker's cmds through our
pmove with the target as a body, free-running per phase and rebased on
retail's state at every snapshot.

VERIFIED: ours stops at 30.1255, 30.1257 and 30.1256 head-on and passes at
30.0276, 30.0764 and 30.0183 on the glance, and the 1484 rebased rows
outside the nine jump rows below match retail to 0.000 in both z and xy with
no ground disagreement. `GAPS` is empty.

Nine jump rows needed the jump port (`PM_CheckJump`, the jump's step and the
walk's speed-keeping ground clip, `cod11-mantle.md`, "Jumps" and "The ground
clip keeps the speed"). VERIFIED, their size without it:

| kind | rows (phase, `commandTime`) | measured |
|---|---|---|
| `TAKEOFF` | stand/jump 39083, crouch/jump 70232, prone/jump 97033 | dz 0.554, 0.537, 0.554 |
| `AIR_STEP` | stand/jump 39483, 39533 | dxy 0.093, 0.103 |
| `REJUMP` | stand/jump 39682, stand/land 39732, crouch/land 70882, prone/land 97666 | dz 3.754, 10.664, 10.667 (dxy 4.12), 7.473 (dxy 2.78) |

VERIFIED, with the port: all nine read 0.000 in both the free and the
rebased run. Section 12 says what each was.

## 10. What the overlap captures measured

Two more runs of the same pair, with `+set probe_overlap 1`: the gsc
`setorigin`s the target onto the walker 12 s and 30 s after both are placed.
The walker stands still through the first and walks +x through the second.
The files are `mp_carentan-dm-bump-overlap-walker.txt` and
`-overlap-script.txt`, and for the third run, with a lone spectator
connected first, `-overlap-spectator-walker.txt` and
`-overlap-spectator-script.txt`. The target's own `BUMPT !snap` lines, its
side of each push, are appended to the script files as comments.

### 10.1 Both still

VERIFIED (`PROBE overlap 34900 0 1`, overlap-script line 65; overlap-walker
line 995; overlap-script line 355): on the first snapshot after the overlap
the walker reads velocity (126.06, 142.16) and the target (-126.06,
-142.16), both 190, both `pm_time` 300 and `pm_flags` 262400 (0x40100). The
`setorigin`'d target reads z -150.875, one unit above the floor.

VERIFIED: the target's `solid` reads 0 on the next two snapshots
(overlap-walker lines 999 and 1003) and 6684943 otherwise.

INFERRED: the walker's direction (0.663, 0.748) is the negated jitter of
section 6.4 over a zero separation, so the walker, slot 1, wrote last as
"self", and the target, slot 0, took `dir * s` as "other". The walker's own
CORPSE mark is not on this wire: no probe logged the walker's entity.

### 10.2 One walking

VERIFIED (`PROBE overlap 52900 0 1`, overlap-script line 228;
overlap-walker line 2455; overlap-script lines 366-374): the walking walker
reads 190 along (79.06, 172.77), the still target velocity (-0, -0) with
`pm_time` 300 and 0x100. `pm_time` holds at 300 on four snapshots and the
target's `solid` reads 0 on four (overlap-walker lines 2459-2471), then the
pair comes apart.

INFERRED: a player with no horizontal speed takes 0 unless both have none,
and `dir * 0` with a negative `dir` is the `-0` on the wire. The push fired
on four consecutive end frames while the still target stayed inside.

### 10.3 A spectator in slot 0

VERIFIED: the spectator run's `PROBE place` lines number the target 1 and
the walker 2 (overlap-spectator-script lines 22-23); slot 0 is the plain
`--net-probe`, which never answers the team menu. VERIFIED: across all 681
snapshots of `-overlap-spectator-walker.txt`, `pm_time` reads 0,
`target_solid` reads 6684943, and the script file carries no `BUMPT !snap`
line. VERIFIED: the walker's origin reads 932,-376,-151.875 on 679 of them,
the target's `pos.trBase` 932,-376,-150 on 440, forward cmds from 29.2 s
included.

INFERRED: slot 0 held no 0x40000, so every `StuckInClient` scan returned 0
at it (section 6.2). The pair stayed inside each other for the rest of the
run and neither could walk out: a move that starts inside a body and ends
inside its z-span is allsolid (section 2.2), so nothing but the push
separates two players.

### 10.4 Pushed into a wall

The same pair under `+set probe_bump_spot wall`: the walker stands at
(-56, 448, 0.25) on mp_carentan, 8.875 short of the caulk wall of brush
2201 at y 471.875, with open floor along +x to a second wall at x 71.875.
The files are `mp_carentan-dm-bump-overlap-wall-walker.txt` and
`-overlap-wall-script.txt`.

VERIFIED (`PROBE overlap 35200 0 1`; walker lines at ct 35182-35599): the
still walker takes (140.89, 127.47) with `pm_time` 300, reaches the wall at
y 456.873 on the second snapshot after and slides along +x. While the timer
runs its velocity keeps the y the wall stops (117, 108, 99, 91, 84 on
consecutive snapshots, x and y shrinking by the same factor, about 0.92 a
snapshot), and the first snapshot with `pm_time` 0 carries y 0 (ct 35532,
velocity (79, 0, 0)). INFERRED: under 0x100 the slide's restore of the start
velocity (section 7) hands the into-wall part back every frame, the
quartered friction wears both parts down alike, and the first frame without
the timer clips it away.

VERIFIED (`PROBE overlap 53200 0 1`; ct 53183-53682): with the walker
walking +x into the corner of the two walls at (56.874, 456.873), the push
(114.01, 151.99) leaves velocity (0, 0, 0) from the next snapshot on, the
body never moves, and `pm_time` reads 300 on four snapshots running before
it counts down: the target, pushed back into the walker each end frame, kept
overlapping. INFERRED: a push into both planes of a crease leaves nothing for
the restore to hand back.

VERIFIED, vcod (`stuck_ab::a_pushed_player_slides_along_a_wall_as_retail_does`):
every snapshot pair no push wrote between, rebased on retail's state and run
through our pmove cmd for cmd, lands on retail's origin, velocity and
`pm_time` (674 pairs, 13 under the timer, 6 of them along the wall). The
push's direction rides `rand()`, so the gate replays pmove only.

## 11. As implemented

The shared layer is `crates/common/src/movetrace.rs`. `Body` is a player's
capsule at its feet, or a solid script model's box (`coduo-diff.md` 22.4.1),
with its contents; `Body::pack_solid` and `Body::from_solid` are
section 4.1's packing and section 5's decode. `MoveWorld` is the map plus a
body list and a pass entity: `box_trace` runs the world trace, returns it at
fraction 0, and otherwise clips every body whose contents the mask admits and
that is not the pass entity, keeping the nearest hit and reporting the body's
entity number, so `groundEntityNum` can name a player. The mask filters
bodies only; the world half clips `MASK_PLAYERSOLID`'s brushes whatever the
mask, which section 1.1's census makes the same thing. `point_contents` stays
map-only. `MoveWorld::bare` has no bodies and is what every caller without
players uses.

The body clip is section 2.2's two primitives (`trace_cylinder`,
`trace_sphere`, `backed_off_root`) with `BODY_RADIUS_EPS` 0.125 as the
backoff. It runs the cylinder and both end spheres on every move and keeps
the nearest, rather than the dispatcher's pick. `bump_ab.rs` catches the
three traps: Q3's radius pad holds a glancing walker at 30.14, 30.18 and
30.10; Q3's xy gate skips the cylinder on a vertical move and lets a falling
walker sink into a standing body; and a step without section 2.3's rule puts
a walker on a prone target's top sphere, 12.7 high.

pmove (`crates/common/src/pmove.rs`) takes the mask at each call site:
0x2810011 (`MASK_PLAYERSOLID`) for a live move and a lean, 0x810011
(`MASK_DEADSOLID`) for the dead move and the prone fit. `step_slide_move`
keeps the plain slide when its down pass meets an entity below
`MAX_CLIENTS`, section 2.3. The knockback timer is `PlayerState.knockback_ms`
with `PMF_TIME_KNOCKBACK`, section 7's two scales and its drop on every path;
it travels as `pm_time` with `pm_flags` 0x100 both ways. `crash_land` is
section 8: the height off `move_start` and the move's starting vertical
speed, `fall_damage` with the bounds the caller puts in
`PlayerState.fall_heights` and their bad-values arm, the stun and its
multiplier, the 0.67 arms and both events with their parms. It runs straight
after the final ground trace, ahead of the water level and the footsteps,
and `dead_move` runs it too with damage 0 and returns the land event.
`check_ladder_move` returns last frame's ladder while the timer runs, and
runs ahead of the timer's drop. `slide_move` hands back its starting
velocity, with the gravity end velocity for z, whenever `knockback_ms` runs
(8.5).

The server (`crates/server/src/spectate.rs`, `server/`, `game/stuck.rs`):

- `ClientSim.contents` is `r.contents`: BODY at a spawn into play, 0 at any
  other spawn, rewritten by `update_contents` at each end frame (BODY while
  playing and alive, else 0), and CORPSE at the death edge (`die`, reached
  from `take_damage`'s fatal arm and `mirror_vitals`).
- `ClientSim.linked_solid` is packed by `relink`, which runs at every spawn
  and at the end of each `step` (the pmove, dead and spectator paths), never
  at end frame; `to_entity` writes it as `solid`.
- `replay_moves` builds the body list from every sim before its loop, hands
  each chopped step `MoveWorld::new(world, &bodies, slot)`, and rewrites the
  mover's own entry after each step, so a later slot moves against an
  earlier slot's new position within the tick. The list is carried into the
  use key's second round.
- `replay_moves` turns each landing pain into `Attack::Fall` in the cmd's
  event order beside the shots, and `Server::fall` runs 8.8's arm:
  `debounce_pain` to the cmd's `level.time + 200`, the share of the sim's
  `max_health` through the `none` multiplier, and `deliver_fall`'s
  callback with undefined entities and vectors. A dead sim's landing event
  goes on its ring. `refresh_fall_heights` reads the two cvars (registered
  at their table defaults in `cvars.rs`) at each level load and each tick,
  writes them into systeminfo, and every cmd lands with them.
- The end-frame loop walks the slots in order. Per slot it runs
  `update_contents` and then, for a live sim, `stuck_in_client` over views
  rebuilt at that slot, so a partner marked CORPSE earlier in the loop is
  seen with it. A push writes both velocities and `knockback_ms` 300 on both
  and marks self CORPSE; nothing relinks there. The jitter's `rand()` is the
  server's glibc `rand()` (map-cycle doc 4.8.1), or a generator of its own
  once a gate pins it (`Server::pin_stuck_rand`, 13.4).

The client (`crates/client/src/play/predict.rs`, `live_frame.rs`): the predictor
lands with `FallHeights::from_systeminfo` of configstring 1, reread at each
gamestate and each change. `solid_bodies` builds the body list from the
newest snapshot, skipping the own client, `solid` 0, `solid` 0xffffff (a
brush model, which `vcod_common::pmove::movers` clips instead,
`docs/research/cod11-movers.md` section 14) and `eType` 3, and logging (at
debug) and skipping a solid entity without `eFlags` 0x10. Contents are BODY
for `eType` 1 and 0x1 otherwise. The origin is where the renderer drew the
entity on the previous frame (`LivePhase.drawn_pos`), else its `trBase`. The
predictor keeps its last replay only while the snapshot playerstate, the body
list and the snapshot's brush models are unchanged; any body that moved costs
a full replay that frame.

The gates:

- `movetrace.rs`'s unit tests pin the packing, the decode, the 30.125 stop,
  the bare-radius pass, the startsolid and allsolid rules and the fraction-0
  world rule;
- `crates/server/tests/player_clip.rs` runs two clients on one server: the
  30-unit stop, dead and spectating players not blocking, the three stance
  `solid`s, the stuck `solid` reading 0 one cmd late, a pushed pair coming
  apart, and a spectator in slot 0 disabling the push;
- `crates/server/tests/bump_ab.rs`, section 9.4;
- `crates/server/tests/stuck_ab.rs` reads both overlap captures and holds
  retail and ours to the same properties: `pm_time` in (250, 300] and 0x100
  on both on the first frame, 190 on a pushed player, the direction inside
  the jitter band with the higher slot writing last, the target's `solid` 0
  exactly on the snapshots after a push, the push-frame counts (2 still, 4
  walking), and no push beside a spectator. It also runs `stuck_in_client`
  at every snapshot of the bump capture, and it fires at exactly
  `commandTime` 70633 and 97483, retail's two. `STUCK_REPORT=1` prints the
  first frames of each overlap;
- `crates/server/tests/predict_ab.rs`'s
  `server_and_predictor_agree_beside_a_body` steps the server's sim and the
  predictor side by side beside a standing body;
- `crates/server/tests/fall_ab.rs` runs `probe_fall` on ours at both bounds.
  A first run to ours' first drop measures its time against retail's; the
  second sends retail's own cmds (the fixture's `CMDS` timeline, shifted onto
  our clock) from a second before that drop, each ahead of the frame whose
  retail snapshot first counted it. It holds ours to every retail `FALL` line
  from the first drop on exactly (origin to the printed thousandth, 8.9,
  velocity, ground, `pm_flags`, `pm_time`, health, event ring), to the
  probe's lines with only their times masked, to the same landing parms, to
  each damage against the share of its own parm, no `EV_PAIN`, and the
  systeminfo bounds. `FALL_REPORT=1` prints both sides' parms,
  `FALL_DUMP=<path>` every row beside ours. The walk capture (8.5) is
  replayed the same way with each cmd's yaw word, forward held from the
  drop on, and held on every row from the first drop to the fatal one, the
  event ring aside (its footsteps count from each side's own spawn), and on
  every `after` line. The second walk run (8.12, 8.13) is held the same way,
  its corpse rows included, and `probe_slide`'s capture from its first trial.
  VERIFIED, vcod: on our own 16/17 ms cadence up to the drop, the stock
  run's first drop fell 0.53 short on its first frame (62.561 against
  62.030) with `commandTime` matching, since the cmd in flight at the
  teleport split the frame differently, and came to rest 0.01 off retail's
  `after` origin; on retail's cadence every row matches. The first walk run's
  drop snapshot reads `vel=-19,0,-19`, which the teleport kept from retail's
  jitter in a corner by its own spawn (381, -1328.875), a walk ours never
  makes from its spawn: the gate hands ours that velocity on the drop frame
  (`test_set_client_velocity`), and every row matches from there.

## 12. What the jump, fall and walk gates pinned, and what stays open

Closed; each keeps the retail fact and its pin:

- **The jump port** (section 9.4). The three kinds of `GAPS` row were pmove
  differences a jump into the target exposed, none a clipping one.
  - `TAKEOFF`, dz 0.54 to 0.55 on each jump's first row. VERIFIED: the
    retail walker's first airborne row (walker line 1077) has risen 7.808
    from the floor with `pm_flags` 262152 (0x40008). The prone dive's 233.2
    (`cod11-mantle.md`, "Jumps") misses it; `PM_CheckJump`'s
    `sqrt(g * 78)`, 249.8, matches.
  - `AIR_STEP`, dxy 0.093 and 0.103 at stand/jump 39483 and 39533. A step of
    the blocked airborne move over the standing target's shoulder comes down
    30.01 from it; retail holds the side at 30.1248. Ours steps in the air
    only under the jump's origin (`cod11-mantle.md`, "The jump's step"), and
    the free run, which carries the origin from its own takeoff, holds the
    side too.
  - `REJUMP`, dz 3.754 to 10.667. VERIFIED: at stand/jump `commandTime`
    39682 (walker line 1125) the retail walker is on the ground with
    `pm_flags` 0x40008 and every cmd up to that clock holds up 127, and the
    next row (line 1131) is still on the ground. Ours keeps the latch rather
    than jumping again off the landing. The crouch and prone landings then
    need retail's ground clip, without which they miss by 4.75 and 3.17 in
    xy: both land while the push's knockback timer runs, with the fall still
    in the velocity on the grounded frame (crouch/jump 70832 reads
    `vel=-111,4,-175` on ground 1022), and retail's walk turns that into
    ground speed (`cod11-mantle.md`, "The ground clip keeps the speed").
- **Arrival order.** VERIFIED: `SV_UserMove`'s per-cmd loop calls 0x8092158
  at 0x80872cb with the pointer at 0x80e30c4, 7 and the client's slot index.
  INFERRED: that is the game VM's `ClientThink`, run per cmd as each client's
  packet is parsed, so clients' moves interleave in packet arrival order and
  a later packet moves against an earlier one's new position.
  `replay_moves` runs the cmds in the order the server executed their
  packets (`cod11-combat.md` 16.2), not in slot order.
- **A `trigger_hurt` kill during the move pass.** VERIFIED: retail's
  `player_die` writes CORPSE at 0x49c28. INFERRED: it does so at the kill, so
  a retail victim stops blocking within the frame. The callback's ops reach
  the sim straight after that cmd's touch pass; landing `dead` only at
  `mirror_vitals` after the script frame leaves the victim blocking later
  movers in that tick. A stock map's only `trigger_hurt` is the kill volume
  under the floor.
- **The landing stun** (section 8), with the slide's timer restore (8.5),
  fall damage, the two cvars and a dead player's landing (8.8, 8.10).
  VERIFIED: `PmoveSingle`'s jump table (rodata 0x70ce8) sends `pm_type` 6 to
  0x34274 and on to the default arm, whose ground traces at 0x342ce and
  0x34327 reach `PM_CrashLand`; `dead_move` lands through it.
  - **The landing parm** (8.9). It depends on the cmd lengths: a fixed 16,
    17, 17 ms cadence reads high against a capture whose cmds were not that.
    On retail's own cmd timeline ours lands every parm of both runs, with
    the frametime, the gravity average and the move's end point rounded as
    retail rounds them.
  - **A corpse's rest after the fatal fall** (8.11). A corpse never rests on
    a grade: it falls and lands every frame.
  - **The walk capture's corner** (8.9). VERIFIED: walking 315 after each
    stun ends against a pillar at x 1240-1260, y 1786-1806: `mp_carentan`
    patches 70 and 71 up to z 42 and the caulk brush 1656 from 42 to 48.
    Retail's player rests at x 1231.15 with `groundEntityNum` flipping
    between 1022 and 1023 and `velocity` reading `0,0,1`, `-1,0,0` or
    `0,0,3`. INFERRED: 1231.15 is where the border plane through patch 71's
    points `(1246, 1806, -28)` and `(1247, 1804, 32)`, grown by the radius,
    stops a capsule at the sphere's height, and that plane's normal,
    `(-0.99986, 0, 0.0167)`, has the rise that lifts the player off the
    ground on each push. Retail collides model 0 through its brushes and lump 24 alone
    ("Terrain is a swept sphere, a patch is a facet" in `cod11-mantle.md`);
    clipping the render soup's faces as facets too rests the player at
    1230.875 on 1022 instead, their axial bevel at x 1246 holding the
    capsule's top 0.28 short. `CollisionWorld::build` clips the patches' own
    facets, built as retail builds them (`bsp-ibsp59-format.md`, "Patch
    collision"). VERIFIED, vcod, with `PM_ClipVelocity` rounded as retail
    rounds it (8.9): the rest reads retail's two states to the printed
    thousandth, lifted at `(1231.152, 1815.125, -26.263)` on 1023 at `0,0,1`
    and landed at `(1231.146, 1815.125, -26.285)` on 1022 at `-1,0,0`;
    `fall_ab` gates every row of the capture, the south wall's 1815.128 rows
    and the jitter's air frames included.
  - **The walk capture's corpse** (8.12). The capture's server stalled at
    the fatal landing: `ClientThink_real`'s 200 ms clamp held `commandTime`
    at 52150 and the dead player walked on until the end frame. `fall_ab`
    replays the stall and compares every row past the fatal drop. The
    corpse's sink below a live player's rest on flat terrain is the leaf
    walk's partition bounds test, ported; the corpse's height is gated in
    both walk runs.

Open:

- **`eType` other than 1** ends `ClientEvents` (0x3fec9) with the events
  behind it unprocessed; vcod fires every event a cmd raised. No stock path
  lands a player whose entity is not a player.
- **The dispatcher's primitive choice** (`cod_lnxded` 0x8055c04) is not
  ported: ours traces the cylinder and both spheres and keeps the nearest.
  The two agree on every row of the bump capture; no capture covers a
  vertical landing on a body, since retail never let one happen (section
  9.3), and no gate covers geometry where the two could differ.
- **A client that sends no cmds** keeps the `solid` of its last link. That
  is retail's rule too (section 4.2), not a divergence; the same holds for
  a client at intermission, whose contents go 0 without a relink.
- **The spectator's clear** at `pm_type` 4 is `MASK_SPECTATOR`.
- **Noclip and ufo** have no contents arm: the CoD1 server has no such player
  state (CoD2's level has `noclip` and `ufo`).
- **Other solid entities.** The predictor's body list holds the players'
  capsules and, for a solid entity without `eFlags` 0x10, its box. Brush
  models clip through `pmove::movers` instead (`cod11-movers.md` 14).

## 13. A move that starts in a body, the touch list, 1.5's push

Modules beside 1.1d's: 1.5b's `game.mp.i386.so` and UO 1.51b's
`game.mp.uo.i386.so`, addresses as `nm -D` prints them (a Ghidra export
shows each 0x10000 higher), and the 1.5 and UO `cgame_mp_x86.dll`, image
base 0x30000000.

### 13.1 `PM_trace` on 1.5 and UO

VERIFIED: 1.5b `PM_trace` (0x1e738) calls `pm->trace` (`pm+0xec`) with its
caller's arguments; when the result's `startsolid` (byte `trace+0x2f`) is set
and its contents (`trace+0x20`) hold 0x2000000, it calls `PM_AddTouchEnt`
with the trace's `entityNum` (u16 `trace+0x28`), clears 0x2000000 from
`pm->tracemask` (`pm+0x34`) and calls `pm->trace` again with its mask
argument less 0x2000000. UO's (0x23174) is the same through `pm+0x104`.
VERIFIED: 1.1d exports no `PM_trace`; its `PM_SlideMove` (0x347c0) calls
`pm->trace` (`pm[0x3a]`) itself. VERIFIED: the 1.5 cgame's copy is
0x30007950 and UO's 0x30008280, the same test and clear.

INFERRED: the cleared mask holds for the rest of the `Pmove`, every chopped
step included: `pm` lives across `Pmove`'s loop and nothing in pmove sets
the bit back. `ClientThink_real` fills `pm.tracemask` afresh for each cmd.

VERIFIED, 1.5b's callers, each with `pm->tracemask` as the mask:
`PM_CorrectAllSolid` (0x21761, both traces), `PM_GroundTrace` (0x21ccd,
both), `PM_CheckLadderMove` (0x27330, both), `PM_SlideMove` (0x28d7d) and
`PM_StepSlideMove` (0x29942, its three). `PM_FootstepEvent` (0x246d3)
passes `tracemask & 0xfdfeffff` and 0x25816 passes 2. VERIFIED:
`PM_GroundTraceMissed` (0x21a17) calls `pm->trace` directly under
`pm->tracemask`; the stance tests at 0x232c4 trace through `pm+0xf0` and
`pm+0xf4` under `tracemask & 0xfdffffff`; `PM_UpdateLean` (0x25c2e) traces
0x2810011 through the pointer it is handed. INFERRED: so after a drop the
missed-ground probe sees no bodies either, and the lean always does.

VERIFIED: `PM_AddTouchEnt` (1.1d 0x3466c, 1.5b 0x1e857, UO 0x23293) skips
entity 0x3fe (the world), a full list (count `pm+0x3c`, `pm+0x54` on UO, at
32) and an entity already listed. VERIFIED: `PM_SlideMove` adds the trace's
entity after each bump that stopped short of fraction 1 (1.1d's call follows
the fraction-1 break; 1.5b's at 0x28d7d likewise).

### 13.2 `ClientImpacts`

VERIFIED: `ClientImpacts` (1.1d 0x3f780, 1.5b 0x38574, UO 0x3f9ba) walks
`pm->touchents`, skips an entity listed earlier and, with the script
system active, notifies `scr_const+0x90` on the client with the entity
(`Scr_AddEntity(other)`, `Scr_Notify(client, ...)`) and then on the entity
with the client, then calls the entity's touch function and the client's
where set. VERIFIED live below: the notify is `"touch"`. INFERRED: a client
entity's touch function is null, so between players only the two notifies
run.

### 13.3 What the captures measured

`client-probes/probe_spawnbody` on mp_carentan's flat brush floor
(1132, -376, -151.875), fixtures
`crates/server/tests/fixtures/playerstate/mp_carentan-dm-spawnbody-1.1.txt`,
`-1.5.txt` and `-uo.txt`: the host stands on the spot facing +x, the spawner
is `spawn`ed at an x offset off it with forward held or not, and the gsc logs
the origin the spawn's think left.

VERIFIED, 1.5b and UO alike, every run of each trial:

| trial | spawn x | yaw | forward | think's x |
|---|---|---|---|---|
| inside_out | 1140 | 0 | 127 | 1152.549072 |
| inside_through | 1140 | 180 | 127 | 1127.450928 |
| inside_still | 1140 | 0 | 0 | 1140, z -151.875 |
| outside_in | 1101 | 0 | 127 | 1101.873047 |

and a `"touch"` on each player from the other on the spawn's frame, the
host's line first. VERIFIED, 1.1d: every think leaves the spot as spawned
and no spawn notifies a touch.

INFERRED: the 1.5 think runs the held key (cod15-movement.md 4.2, "The
spawn's lie-down"), so `inside_out` and `inside_through` start 8 inside the
host and walk the same 12.549 either way, through him: `PM_trace` dropped
the bodies on the think's first trace. `outside_in` starts 31 off and stops
30.127 short of the host's centre, the body clip's backoff (section 2.2):
the think's traces meet the other players. Its touch is the slide's; the
inside trials' are `PM_trace`'s.

VERIFIED, all three: the spawner put 60 behind the host and walked into him
on his own cmds stops at x 1101.874512 (once 1101.87439 on 1.5b), and both
players log a `"touch"` from the other on every frame he pushes, eight frames
a walk (one UO walk nine), the host's line first. INFERRED: 1.1d's
`ClientImpacts` runs the slide's touches as 1.5's does.

### 13.4 1.5's `StuckInClient`

The scan and the vehicle skip are section 6.2's. VERIFIED: each axis's
jitter is `rand() / D + rand() / D - C` on one `rand()`, with `D` = 2^31
(1.5b .rodata 0x77b6c `0x4f000000`, UO 0x9de30) and `C` = 1.0 (0x77b70, UO
0x9de34). INFERRED: a jitter in [-1, 1).

VERIFIED (`mp_carentan-dm-bump-overlap-spectator-15-walker.txt` and
`-script.txt`, 1.5b, a plain `--net-probe` holding slot 0): the first
snapshot after `PROBE overlap 35900` gives the still walker velocity
(133.40303, -135.29092) with `pm_time` 300 and the target the reverse; the
target's `solid` reads 0 on the next two. INFERRED: the push fired beside
the spectator, and its direction from a zero separation, (-0.702, 0.712) as
`normalize(j)` of the target's side, has `jx < 0 < jy`, which 1.1d's (-3, -1]
cannot draw. Both players then read CORPSE, so no cmd after a push starts
inside a BODY: the push, not `PM_trace`, separates two playing players a
script put together. INFERRED: what reaches `PM_trace` on a live server is a
move that starts in a body inside one frame, before the end frame's push:
the spawn's think above, or a cmd after a callback that moved a player.

The direction to the bit. VERIFIED, 1.1d `StuckInClient`: the jitter is
`fild` of `rand()` times -2^-31 (0x72d30), doubled, less `fld1` and plus the
separation on the x87 stack, stored as a float (0x40ce9..0x40d35);
`VectorNormalize2D` (0x3d938) sums the squares and takes `fsqrt` on the
stack, stores only the length, and multiplies each component by `1 / length`
on the stack before its store. VERIFIED, 1.5b: the sum is stored the same way
(0x3a86c..0x3a8bb); its `VectorNormalize2D` (0x33028) stores the squared
length as a float, takes `sqrt` in double, stores the length, stores
`1.0 / length` (0x3307d..0x33086) and multiplies each component by that
float. VERIFIED: the velocity is the stored direction times `fild` of
`ps.speed` (0x3a925), one rounding on all three.

VERIFIED, by replay: glibc's `rand()` seeded `srand(s)` gives every velocity
of a push the captures logged with an exact position, to the bit, under the
formula above, at draws past `k`:

| Capture | Module | `s` | `k` | Pushes |
|---|---|---|---|---|
| `mp_carentan-dm-bump-overlap-*` | 1.1d | 631 | 6 | six frames from 34900 and 52900 |
| `movers/mp_carentan-dm-pushcand-1.5.txt` | 1.5b | 428 | 8 | 17750, 20950 (17800 to its print) |
| `movers/mp_carentan-dm-pushcand-uo.txt` | UO | 439 | 8 | 18100, 21300 (18150 to its print) |
| `mp_carentan-dm-bump-overlap-spectator-15-*` | 1.5b | 1252 | 8 | six frames from 35900 and 53900 |

Each push frame draws four, two per slot of the pair, lower slot first, and
nothing else draws between the pushes. The search tried every `s` in
[0, 20000) over its first 2^18 draws for each 1.5 and UO capture's two exact
pushes on draws in order, and found one seed each. For 1.1d it tried `s` in
[0, 100000) for the first push alone within 5000 draws: some forty seeds fit
somewhere, only 631 at a draw under 100, and the five later pushes then fit
it on consecutive draws. INFERRED: the seed is `G_InitGame`'s
`srand(Com_Milliseconds())` (map-cycle doc 4.8), 428 to 631 ms into the
server's life, and the draws before the first push are the joins'
challenges, two per client, plus two.

VERIFIED, by replay: the `-overlap-spectator-15` search tried every `s` in
[0, 65536) with up to 512 draws ahead, needing all six pushes (two still,
four walking) on consecutive draws, and found `s` = 1252 at `k` = 8 alone.
The origins are the walker's snapshots and the target's `BUMPT` lines, both
printed exactly. INFERRED: the eight draws before the first push are the
three clients' challenges (the spectator's too), two each, plus two, as in
the captures above.

### 13.5 As implemented

`movetrace::Pm` is one `Pmove`'s state: the dropped mask and the touch
list. The server's cmd loop, the predictor and the spawn's think
(`ClientSim::spawn_move`) make one per cmd and hand it to each step's
`MoveWorld` (`in_pmove`). `MoveWorld::pm_trace` is `PM_trace`; `pmove.rs`
routes the callers of 13.1 through it under 1.5 and UO rules and
`PM_GroundTraceMissed`'s two traces through `pm_mask`. `slide_move` lists
every entity it bumps on all three. `GameHost::impacts` is `ClientImpacts`:
the cmd loop raises its notifies after the touch pass and ahead of the use
key (`ClientThink_real` 0x40614), the `spawn` builtin inside the call. The
spawn's think moves among the other live players (`GameHost::move_bodies`).
`spawnbody_ab.rs` holds every trial's origin and touches against the three
captures; `stuck_ab.rs` holds 13.4's capture. `game::stuck`'s unit tests
replay 13.4's pushes from their seeds (`vcod_common::rng::GlibcRand`), and
an ignored one reruns the `-overlap-spectator-15` seed search;
`push_candidate_ab` replays the 1.5 and UO captures through the server
(`Server::pin_stuck_rand`). `stuck_ab` runs the overlaps on an in-process
1.5 server too, the spectator in slot 0, under `srand(1252)` past eight
draws: the still pair's first push lands on retail's velocity to the bit
and both overlaps push as many frames as retail's. vcod measurement: the
still overlap's second push is 1.8 degrees off retail's, because where the
first push left the pair rides each client's cmd clock (retail's walker
sent 60 Hz cmds, ours one a frame, and the target's cmds are not logged),
so that gate holds the later pushes to the jitter band only.

Not modelled: an entity's own touch function from `ClientImpacts`. VERIFIED,
1.1d `game.mp.i386.so`, every store to the touch pointer (`gentity+0x20c`,
the one `ClientImpacts` calls at 0x3f844 and 0x3f85a) with its relocation
read: `Touch_Item_Auto` (`LaunchItem` 0x4dcca, `G_SpawnItem` 0x4e782),
`Touch_DoorTrigger` (0x56b68), `Touch_Multi` (`SP_trigger_multiple`
0x64cdd, `SP_trigger_once` 0x65c22) and `hurt_touch` (`SP_trigger_hurt`
0x64fe2, `hurt_use` 0x65bb2); `ClientConnect` (0x42559) and the trigger
thinks store null. INFERRED: all four sit on items and triggers, whose
contents the player clip mask does not take, so no stock entity reaches
`pm->touchents` with a touch function and the call never runs; a body `StuckInClient` marked CORPSE still reads as a body to the
spawn's think (`move_bodies`).

A script's move ahead of a spawn. VERIFIED, retail 1.5b and UO,
`client-probes/probe_spawnbody` with `probe_moved 1` (2026-11-16, fixtures
`mp_carentan-dm-spawnbody-moved-1.5.txt` and `-uo.txt`): `outside_in`'s
spawn 31 off the spot, with the host parked 200 ahead and `setOrigin`ed
onto the spot in the spawn's frame ahead of the `spawn`, stops at x
1101.873047 with a `"touch"` each way (`moved_in`); with the host
`setOrigin`ed off the spot to 200 ahead it walks on to 1113.549072 and
touches nothing (`moved_out`), twice each. INFERRED: `SetClientOrigin`
relinks the player at once, so the think meets him where the script just
put him. vcod: `setOrigin` and `spawn` move the body copy `move_bodies`
reads (`GameHost::move_client_body`); `spawnbody_ab` holds both captures.
vcod measurement: without the move both read the other way. A client
spawned earlier in the same frame out of a dead or spectating state has no
body copy until the end frame, so a later spawn's think does not meet him
on vcod; unmeasured on retail.

A cmd that starts in a body after a damage callback moved a player: 13.6.

### 13.6 A callback's move inside a cmd

`client-probes/probe_dmgmove` on mp_carentan's open floor at (60 1600),
fixtures `crates/server/tests/fixtures/playerstate/mp_carentan-dm-dmgmove-1.1.txt`,
`-1.5.txt` and `-uo.txt` (2026-11-16, each client's `CMDS` lines and the
server's `RECV` order with them): the faller drops 300 onto a point 100
behind the host and his landing's `MOD_FALLING` callback, inside his own cmd (combat
doc 5.5), `setOrigin`s him 8 in front of the host (`self_*`) or the host 8
behind him (`other_*`), his forward key held or not, twice each.

VERIFIED, all three, every trial: the faller's window holds three cmds and
he lands on the second, so one of his cmds and one or two of the host's run
after the callback in the frame it ran in (`ct=` and `RECV`).

- VERIFIED, 1.1d: the moved player reads the moved origin to the float on
  the next frame, z one unit up included, whichever of the two moved, and
  no `"touch"` carries the landing's frame or the next one. INFERRED: a 1.1 cmd that starts inside a body moves nobody (no
  `PM_trace`, 13.1).
- VERIFIED, 1.5b and UO: a host the faller's callback moved reads z
  0.8976 or 0.0096 on the next frame where the move left 1.0, by how many
  of his cmds ran after the faller's, a moved faller has moved off the
  spot, and every trial logs one pair of `"touch"` lines on the next
  frame's time. INFERRED: the cmds behind the callback start where the `setOrigin`
  put the player, inside the other body, and `PM_trace` lets them out.
- VERIFIED: no `"touch"` line in any of the 24 trials carries the
  landing's time. INFERRED: the touches the landing window's cmds raise
  print on the next frame's script time, as vcod's engine notifies run.

INFERRED: `SetClientOrigin` writes `ps.origin` of any player there and
then, so the move reaches the moved player's next cmd and every other
player's trace in the same frame, and `ClientThink_real`'s `G_TouchTriggers`
and its write back to `r.currentOrigin` (combat doc 5.5) read the moved
origin.

Trap: what a callback inside a cmd queued for any client has to land on that
client at once, not only for the victim or the mover, and the touch pass has
to read the origin after the callbacks. The frames after the landing ride the
end frame's push, a `rand()` draw (6.4), so a replay cannot hold them.

## 14. Creases and wedges, measured on retail 1.1d

Each run below respawns a `probe_fall` client on `cod_lnxded` 1.1d at the named spot and reads its position back. VERIFIED (the captures) for each result.

- **mp_ship's creases** (`client-probes/probe_shipcrease`, `--probe-fall-walk`, 2026-10-18): the corners at x 5375.1, (5375.1, 321.1) and (5375.1, -193.1), brush 2100, normal (0, 1, 0). From rest in the north corner retail runs free at yaw 200 and 225 to (5343.12, 227.13) and at 140 to (5343.12, 332.87). In the south one it stays at x 5375.1 at 140 and runs at 200 and 225 to (5343.12, -204.87). The capsule stops at fraction 0 on brushes 2100 and 2101 at once there; the leaf walk names 2101 (bsp-ibsp59-format.md, "The leaf walk").
- **mp_hurtgen's crease** (`probe_wedge`, 2026-10-12): at rest at (436.77, 2824.30, -97.26), on a ground normal z of 0.684 (under `MIN_WALK_NORMAL`) touching terrain triangle 25398 0.05 under the feet, partitions 1005 and 1007 4 to either side and brush 1747 (`clip_nosight`) 4 north, retail settles there and stays 2 s standing and 2 s holding forward at yaw 45. Respawned 17 above, or at (430, 2810.4, -87.5) or (416.7, 2799, -60), it slides in and stays. With a running start it leaves at yaw 45.
- **The drain split** (`probe_wedge`, 2026-10-18): a body at rest at (385.42, 2813.30, -29.90) comes to rest in the air at (412.85, 2797.97, -65.12). One at (385.52, 2813.39, -29.87) slides into the crease at (436.76, 2824.27, -97.24).
- **mp_rocket's crease** (`probe_rocketwedge`, 2026-11-29): respawned at rest in the crease and left alone, retail holds at (9499.24, 1955.04, 280.29) for 2 s, `groundEntityNum` 1023, velocity 0. Respawned 17 above, it comes to rest in the air at (9499.24, 1955.15, 280.31). On the node 13.5 north, (9499.3, 1968.6, 284.1), it stands at (9499.27, 1965.12, 281.66). Forward held from rest in the crease (`--probe-fall-walk`) holds 2 s at yaws 0, 45, 90, 140, 180, 225, 270 and 315, and at 135 in two runs of three. In the third it lands after 0.8 s and runs out, and at 130 after 1.85 s. The client's cmds come 16 to 82 ms apart (the `FALL` lines' `commandTime`), so each run splits its own way.
