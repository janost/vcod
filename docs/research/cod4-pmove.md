# CoD4 1.7 player movement: `vcod_cod4::pmove` against retail

What 1.7's `Pmove` does, how `vcod_cod4::pmove` models it, and how close
the model replays retail's own captures (`cod4_moves_ab`). The module is
seeded from CoD2's (`vcod_cod2::pmove`, docs/research/cod2-movement.md):
1.7's `bg_pmove` and `bg_slidemove` descend from CoD2 1.3's, and the
differences below are the ones the binary and the captures show. The
collision it traces through is `vcod_cod4::collision::ClipMap`
(cod4-collision.md).

Sources, each claim naming its own:

- `cod4_lnxded` (md5 `bf8448740b3f4cb74c2254f01af14cdd`), stripped. A fact
  read out of its instructions or rodata is VERIFIED and carries the
  address; which function an address is, read off its constants and
  stores, is INFERRED unless a string names it.
- Two live captures on that server, decoded by `vcod_cod4::net`:
  `play-1.7-walk.txt` (a walker on allies, cod4-netfields.md 8) and
  `play-1.7-fly.txt` (a free spectator, its recipe in its header).
  VERIFIED live.

A claim labelled INFERRED that names no 1.7 address is not yet confirmed
on 1.7.

## 1. The float model

`cod4_lnxded`'s pmove is an optimized x87 build that keeps a local on the
FPU stack: what C stores into a struct field or an array is rounded to a
float, a scalar local is not. Two functions read off the binary:

- At 0x80509e6 (`Jump_ReduceFriction` by its 1800 compare and its
  constants, INFERRED) the curve is `fld 1.5` (0x820962c), `fimul
  pm_time`, `fmul` 1/1700 (0x820a320, float `0x3a1a33cd`), `fadd 1.0`,
  `ret`: the value goes back to the caller in `st(0)`, unrounded. VERIFIED.
- At 0x8050aac..0x8050b38 (the takeoff `Jump_Check` inlines, INFERRED off
  its `jumpTime` and `jumpOriginZ` stores at ps+0x80 and +0x84)
  `jump_height + jump_height` times `gravity`, divided by the curve, goes
  to `fsqrt` and is stored once, into `velocity[2]` (ps+0x30). VERIFIED.
- At 0x805eb63..0x805ebe5 (`PM_StepSlideMove`'s revert test, the function
  INFERRED off its prone step 10.0 at 0x805e9db and the client-number
  compare `ax <= 0x3f`) the step's progress along the entry velocity stays
  on the stack while the plain slide's goes through four stores (the flat
  deltas, then each product), and `fst`, which keeps `st(0)`, sums them
  before `fadd 0.001` and the compare. VERIFIED.

CoD2 1.3's `cod2_lnxded` stores every float variable (cod2-movement.md 2),
which the seed followed. The A/B moved these to the kept model, each change
taking rows from wrong to exact (section 13): friction's speed, drop and
scale; the accelerate's add and step and the inertia clamp;
`Vec3Normalize`'s and `Vec3NormalizeTo`'s sum, length and reciprocal;
`PM_ClipVelocity`'s dot (its magnitude stored, 13.2); `PM_CmdScale` and `PM_MoveScale` returned
unrounded (`PM_CmdScale_Walk`'s stores are section 6);
`PM_ProjectVelocity`'s new z and
length scale; the view clamp's turns; the eye curve's fraction. VERIFIED
(the A/B rows). That the rest of 1.7's pmove keeps its locals the same way
is INFERRED from those, and the functions not yet converted keep the seed's
stored model (`pmove/fpu.rs`).

## 2. Types

- `pm_type`: 1.7 puts `PM_LASTSTAND` at 6, so the dead are 7 and 8,
  one past CoD2. INFERRED.
- `pm_flags` is renumbered from CoD2's: prone 0x1, ducked 0x2, mantle 0x4,
  ladder 0x8, sighted 0x10, backwards 0x20, the sighted walk 0x40, the hard
  landing 0x80, knockback 0x100, the held prone keys 0x200, respawned
  0x400, frozen 0x800, a refused prone 0x1000, the ladder just left 0x2000,
  jumping 0x4000, sprinting 0x8000, shellshock 0x10000, melee charge
  0x20000, no sprint 0x40000, no jump 0x80000. Which bit each is, is
  INFERRED off the instruction that sets or tests it in `cod4_lnxded` (the
  binary is stripped, so the names are vcod's): `PmoveSingle` (0x805bd14)
  tests 0x20000 at 0x805bd2c, 0x800 at 0x805bd39, 0x1 at 0x805bd9d and 0x400
  at 0x805bdf1, clears 0x1000 at 0x805bd89 and 0x200 at 0x805bda7, sets 0x40
  at 0x805c08a (a sighted, unprone player outside weapon states 7..11),
  0x20 at 0x805c417 and 0x2000 at 0x805c473, and clears 0x4000, 0x100 and
  0x80 together at 0x805c460; `PM_UpdateSprint` sets 0x8000 at 0x805723f
  and refuses on 0x40000 (0x8057164), 0x8 (0x8057176) and 0x1001c
  (0x80571b0); 0x80 is set at 0x805b952, 0x4000 at 0x80507b5, 0x4 at
  0x8051c88, 0x2 at 0x805914e, 0x1000 at 0x80567e8 and 0x20000 at
  0x805621b, 0x10 is cleared at 0x805fd18 and 0x80000 tested at 0x8050a53.
  The walk capture's values are 0, 0x2 (crouched), 0x1000 (prone held and
  refused), 0x4000 (in a jump) and 0x4002, each where its key was.
  VERIFIED live.
- The buttons pmove reads, INFERRED: sprint 0x2,
  lean 0x40 and 0x80, prone 0x100, crouch 0x200, jump 0x400, the held sight
  key 0x800 (what the sighted walk reads; the toggle is 0x80000), the
  stance-quiet bit 0x1000, talk 0x100000 (pmove's masks).
- The playerstate's `delta_angles` are floats (CoD2 keeps shorts), and a
  cmd's angles are read unsigned: a yaw short of 53703 adds 294.99939, not
  -65.00061, before the wrap. VERIFIED (the fly capture's velocity, section
  13, matches only so).
- `vcod_cod4::pmove::PlayerState` holds the playerstate fields pmove reads
  and writes; `wire.rs` maps it onto the 141 netfield words both ways.

## 3. `PmoveSingle`

The order is CoD2's with 1.7's additions: the melee charge forces forward
127; frozen, respawned and the frozen-by-weapon state clear the moves; talk
masks the buttons; `PMF_PRONE_REFUSED` clears each frame; `EF_FIRING` (0x40)
follows the attack key in a ready or firing weapon state with ammo; the
sprint update and the sighted walk flag run before the stance on every arm;
the turret, mantle and dead arms as CoD2's; the spectator flies; the default
arm ends with the tail that snaps the velocity with `rint`. INFERRED. The
masks are VERIFIED in `cod4_lnxded`: frozen keeps 0x1300 (0x805bd42),
respawned 0x1301 (0x805c359), talk 0x101b02 (0x805bd79); the step's
frametime is the msec times 0.001 (0x8209640), stored. The foliage sounds
(inlined at 0x805d05e) and the tail (0x805d091) follow `PM_Weapon` there,
the tail keeping the frame's displacement and both squared speeds on the
x87 stack against 0.25 (0x820966c) and storing each `oldVelocity` step.
VERIFIED. The weapon half (the aim spread, the sight flag and lerp,
`PM_Weapon`) runs when the caller hands the level's weapon defs in
(`player_step_armed`; cod4-combat.md 2); without them only the breath
does. The mantle is section 17's. The anim script's calls run when the
caller hands the anim set in (`player_step_animated`;
cod4-player-anims.md 7). The melee charge is section 19's.

## 4. The ground trace

As CoD2's (cod2-movement.md 7, 8) with one change: a contact is stood on
when the trace says it is walkable (`trace_t.walkable`, set by the
triangles' edge bits or `normal.z >= 0.7`, cod4-collision.md 3), not by a
normal's z. `PM_CorrectAllSolid` drops a nudged body 1.25, not 1.
INFERRED. The landing's events carry the surface in the parm for
a soft landing (`EV_FOOTSTEP_WALK`, `_RUN`) and add it to the event for a
hard or a painful one (`EV_LANDING_DEFAULT` 77 + surface, `EV_LANDING_PAIN_DEFAULT`
106 + surface). INFERRED; the walk capture's landing raised 99,
`EV_LANDING_ASPHALT`, 77 + 22. VERIFIED live.

In `cod4_lnxded` `PM_CrashLand` is inlined in `PM_GroundTrace` at
0x805b7bd (INFERRED off its constants). Read off the instructions,
VERIFIED:

- The fall is solved on the x87 stack: `vz^2 + (-4 * 0.5 * -g) * dz`
  (-4.0 at 0x820df0c), its `fsqrt`, the impact time stored as a float
  (0x805b83d), then `(vz - g t)^2 / 2g` kept. Only the time goes through
  memory.
- The damage percentage is `(h - min) / (max - min) * 100` (100 at
  0x820df10) stored as a float and truncated (0x805b8c1), 100 at or over
  the maximum, 0 at or under the minimum, under surface flag 1, past
  `pm_type` 6, or when the minimum is not under the maximum (which
  prints a warning, 0x805bb57).
- Over 12 (0x820dee0) the view dip is `(h - 12) / 26 * 4 + 4` (26 at
  0x820df14), stored and truncated, at most 24.
- A hurt landing under 100, not on a slick floor (flag 2), stuns `35 * damage + 500`
  ms, at most 2000, and keeps 0.5 of the speed to 500 ms, 0.2
  (0x8209690) from 1500, else `(t - 500) / 1000 * -0.3 + 0.5`
  (0x820df18, 0x8209664, 0x82096a8), kept (0x805bca4). A fatal or slick
  one damps to 0.67 (0x820df1c).
- Unhurt: nothing to 4 (0x8209660), event 74 under 8 (0x820aac4), 73
  under 12, else the 0.67 damp and 77 + surface with the dip.

## 5. The slide and the step

`PM_SlideMove` is CoD2's. In `cod4_lnxded` (0x805e030) its time left is a
stored float: the frametime (0x805e0f7), then after each bump `time_left -
fraction * time_left` with one store (0x805e6d5..0x805e6e9); each bump's
end is `time_left * velocity + origin` with one store per axis
(0x805e166..0x805e1a5), and a timer (`pm_time`) restores the whole entry
velocity (0x805e72c). VERIFIED (the instructions). The crease of two
planes keeps its direction and dots on the stack (0x805e758..0x805e81a,
section 13.2). VERIFIED (the instructions). No capture tells the
stored time left from one kept on the stack: the moves A/B and every
server gate read the same rows either way; only `pmove::slide::pins`'
digests move. VERIFIED (both run). `PM_StepSlideMove` differs: a step is tried when
the slide bumped or when the ground plane's z is under 0.9; the step's down
trace keeps the plain slide when it lands on a contact that is
neither walkable nor steeper than 0.3; the velocity on landing goes through
`PM_ProjectVelocity` (the flat velocity laid on the plane with its length
kept) where CoD2 clips it; the revert compares the moves along the entry
velocity, not the current one; and the step's tail damps the velocity and
re-measures `xyspeed` but raises no `EV_STEP_VIEW`: the eye's step rides
`pmove_t.viewChange`, which vcod reports as `Pmove::view_steps` for the
client's camera (cod4-client-view.md 5). INFERRED; the
revert's arithmetic is section 1's. The walk on foot uses
`PM_ProjectVelocity` for both the wish direction and the velocity, where
CoD2 clips the forward and right vectors. INFERRED.

`PM_ProjectVelocity` is 0x8056242 (INFERRED off its callers). It passes
the velocity through when `|normal.z|`, stored, is under 0.001
(0x8209640) or the flat length is 0; the plane's z, `-(n.x vx + n.y vy) /
n.z`, and the length ratio `sqrt((vz^2 + flat) / (z'^2 + flat))` stay on
the stack, and the three products are stored once, the new z unrounded
into its own (0x8056316). It scales when the ratio is under 1, the new
z negative or vz positive; otherwise it writes nothing, which its callers
make the input by passing the velocity as both. VERIFIED.

`PM_StepSlideMove` (0x805e930), VERIFIED off its instructions:

- The step is 10 prone (0x805e9db), else 18; a jumping body that bumped
  takes `Jump_GetStepHeight` (0x805072a): none at or over the jump's top
  (`jumpOriginZ + jump_height`, kept), else `jump_stepSize` or the room to
  the top when less. Under a unit it ends there.
- The lift is tried when the slide bumped or the ground's normal is under
  0.9 (0x820df28): a trace up `step + 1`, the lift `(step + 1) * fraction
  - 1` kept on the stack, none under a unit.
- The down pass's end is `z - lift - 9` (9 at 0x820dee4, only on the
  ground) in one store; a hit on a client (`ax <= 0x3f`) keeps the
  slide; a miss takes the kept lift off z; a hit on an unwalkable face
  under 0.3 (0x8209684) keeps the slide.
- The tail: the eye's rise over the slide, kept, counts when its
  absolute value, stored, is over 0.5, and rounds as `floor(rise + 0.5)`
  under a round-down control word (0x805ec46..0x805ec89). The damp is
  `(1 - |climb| / step) * 0.8 + 0.2` (0x8209694, 0x820e254, the float
  `0x3e4ccccc`) kept, each velocity product stored; `xyspeed` is the
  `fsqrt` of the stored components' squares (0x805ed1b). A rise past 3
  pushes the bob `old + 7 + 1.25 n` (0x820e25c, 0x820e258), `n` half the
  rise up to 4, stored and truncated.
- `pmove_t.viewChange` (pm+0x108) takes the rise only when
  `viewChangeTime` (pm+0x104) is behind `commandTime`, which it then
  takes (0x805f1b9).

## 6. The moves

- `PM_CmdScale_Walk` takes the back and strafe dvars, the sighted walk's
  0.4 (also while prone with the weapon raised), the sprint's
  `player_sprintSpeedScale`, the stance (crouch 0.65, prone 0.15, blended
  over the eye's lerp between them), then the weapon's
  `moveSpeedScale`, or its `adsMoveSpeedScale` while sighted, then the
  playerstate's `moveSpeedScaleMultiplier`, which the class script sets
  (0.95 in the walk capture, VERIFIED live). INFERRED.
- The weapon's scales sit in the zone's `WeaponDef` at 1048
  (`moveSpeedScale`), 1052 (`adsMoveSpeedScale`) and 1056
  (`sprintDurationScale`), six floats ahead of `adsOverlayShader` at 1072
  (`assets/weapon.rs`). The layout is INFERRED; the walker's `m16_gl_mp` (weapon 27 of `CS_WEAPONS` 2258)
  replays exactly with them. VERIFIED.
- In `cod4_lnxded` `PM_WalkMove` is 0x805987e with `PM_CmdScale_Walk`
  inlined. `PM_CmdScaleForStance` (0x8056c72) mixes the crouch and prone
  scales (0.65 at 0x820a310, 0.15 at 0x820deac) over 400 ms (0x820dea8)
  while the eye lerps to prone, or up from prone to the crouch, the
  fraction kept on the stack. VERIFIED. `PM_DamageScale_Walk` (0x8056046,
  inlined at 0x8059a8f) is `1 + damageTimer * (-player_dmgtimer_minScale
  / player_dmgtimer_maxTime)`, stored once. VERIFIED. The sprint's side key
  is `player_sprintStrafeSpeedScale` times the key stored as a float, then
  truncated (0x80598c0). VERIFIED.
- `PM_CmdScale_Walk`'s value goes through memory in `cod4_lnxded`. The
  scaled back key and side key are stored (0x8059b08, 0x80599b6; the
  forward key's store at 0x805999b holds an integer); the keys' share,
  with the sighted 0.4 and the sprint, is stored across
  `PM_CmdScaleForStance`'s call (0x8059dad; noclip's and UFO's factors
  multiply on the stack instead); the product is stored across the weapon
  def's lookup (0x8059a2c) and, with a shellshock flag, across the shock
  record's (0x8059dce); and the whole scale once more after
  `moveSpeedScaleMultiplier` (0x8059a89). The wish speed is that float
  times the damage scale and the wish length, kept into the argument
  store (0x8059c42..0x8059c4e). VERIFIED. The wish length is
  `Vec3NormalizeTo`'s (0x8192a64) return, stored at 0x8059bcd: the squares
  summed and rooted on the stack (`fsqrt` at 0x8192a94; `sqrtf` only for
  a NaN), so the length is rounded once, not the sum first. VERIFIED; so
  does `Vec2Normalize` (0x81915d8, `fsqrt` at 0x81915f7), which lays the
  walk's forward and right flat (0x8059b76, 0x8059b86) and the ladder's
  right (section 7): the squares' sum, its root and the reciprocal stay on
  the stack and only each component is stored. VERIFIED (the
  instructions). vcod rooted a float there (CoD2's form) until the
  sprint ends take's gdb log (11.2) showed the forward an ulp long, the
  wish length 127.00001 and the wish speed an ulp high; `x87::normalize2_f80`
  keeps it. VERIFIED (the log, 815 walk cmds). With that
  length the stored scale replays the walk's resynced row 121 exactly,
  where the stored sum had left it one bit off in `origin[0]` and an
  unrounded scale had hidden it. VERIFIED (`cod4_moves_ab`: 760 exact
  rows).
- `PM_Accelerate` (0x80592e8) keeps its step on the stack from the
  `fcmovnbe` against the add (0x8059368) into the velocity's three adds
  (0x80593a6..0x80593c7); the inlined inertia clamp keeps the step, the
  velocity it would leave, both flat squares, their product's root and
  the dot (0x805937e..0x80594db), and a clamped step is `inertiaMax`
  loaded as a float. VERIFIED. The fly's resynced run went from 414 exact
  rows to 436 on the kept step (428 alone) and the lengths. VERIFIED
  (`cod4_moves_ab`).
- The air move is CoD2's. The spectator's fly takes its forward as
  `(0, 0, 1) x right`, so the pitch never lifts it, and flies down and up on
  the lean keys 0x40 and 0x80 at `PM_MoveScale`'s rate, accel 8, the speed
  times `player_spectateSpeedScale` (1 on 1.7, 2 on CoD2). INFERRED; the fly capture's forward flight pitched 45 down stayed level
  and the lean keys moved it on z. VERIFIED live.
- A spectator moves only when its script lets it look freely: at the stock
  `scr_game_spectatetype` 1 the team-menu spectator's `ps.speed` is 0 and it
  never moves; at 2 it is 400. VERIFIED live (the fly capture's recipe).

## 7. The ladder

CoD2's (cod2-movement.md 11) with 1.7's flag numbers (`pm_flags` 8 the
ladder, 0x2000 the left-ladder mark, 0x80 and 0x100 the land and
knockback timers) and section 1's float model: 1.7 keeps the scale, the
dots and the bleed on the x87 stack where CoD2 stores them. VERIFIED (the
instructions below). No capture climbs one yet.

- `PM_CheckLadderMove` is 0x8059e18 (INFERRED off its probe and flags).
  `PmoveSingle`'s default arm calls it at 0x805d008 and then tests
  `pm_flags & 8` (0x805d00d) to pick the ladder move over the walk
  (0x805987e). VERIFIED (the instructions). In it:
  - a walking frame (pml+0x2c) clears 0x2000 (0x8059e31); a running
    `pm_time` with 8 clear and 0x180 set returns (0x8059e38..0x8059e44,
    0x805a0d6). VERIFIED (the instructions).
  - the reach is 30 (rodata 0x820dee8), 8 walking (0x820aac4, the `cmovne`
    at 0x8059e5b). Held and off the ground (ps+0x70 0x3ff) the probe runs
    along `-vLadderVec` (ps+0x74) and a let-go flag goes up
    (0x805a109..0x805a11b); otherwise along the flat view, normalized
    inline with the length and the components left on the stack, never
    stored (0x8059e78..0x8059ea1, 0x805a124). VERIFIED (the instructions).
  - `pm_type` above 6 (0x8059ea7) clears the ground entity, pml+0x2c,
    +0x30 and +0x34 and takes the body off the ladder; 0x2000 set,
    `viewHeightTarget` (ps+0x114) 11 when it is neither 22 nor 40, or
    `commandTime - jumpTime` (pm+4, ps+0x80) at most 299 (0x8059f18) takes
    it off at 0x805a0e6, without the anim below. VERIFIED (the
    instructions).
  - the probe box is the cmd's (pm+0xcc, pm+0xd8) shrunk 6 a side
    (0x820aacc), its floor 8 and its top at least 8 (the `fcmovbe` at
    0x8059f6c); the end `origin + reach * dir` is stored per component; the
    trace goes through the handler table 0x826af40 under `pm->tracemask`
    (pm+0x44) with `PM_playerTrace`'s body retrace inlined
    (0x8059fef..0x805a086). VERIFIED (the instructions).
  - a hit (fraction under 1 and `surfaceFlags & 8`, 0x805a13f) that is
    airborne or has `forwardmove > 0` (the signed byte pm+0x1a, 0x805a150)
    keeps a held ladder (0x805a15a); a fresh grab copies the normal into
    `vLadderVec`, probes again to `origin - reach * vLadderVec`
    (0x805a181..0x805a1a4) and takes the ladder on a second ladder hit
    (0x805a210). VERIFIED (the instructions).
  - anything else clears 8 and sets 0x2000 if 8 was held (0x805a09c,
    0x805a131). Then, with the let-go flag up, `BG_AnimScriptEvent`
    (0x8050194) runs with event 3 (`JUMP`, section 17.5), not continuing,
    forced (0x805a0a7..0x805a0cc). VERIFIED (the instructions). Letting go
    in the air raises CoD2's forced jump anim on 1.7 too.
- `PM_LadderMove` is inlined in `PmoveSingle` at 0x805d657..0x805da64.
  VERIFIED (the instructions); the name is INFERRED. In it:
  - `Jump_Check` (0x8050a42) first; a jump runs `PM_AirMove` (0x805958c,
    called at 0x805dcb0) and nothing else. VERIFIED (the instructions).
  - `up = (forward.z + 0.25) * 2.5` (0x820966c, 0x820a31c), clamped to
    ±1 (0x805d68f, 0x805de5b; -1 at 0x820de94) and stored across the calls
    (0x805d70d). `forward` is flattened and normalized inline, each
    component stored; `right` is flattened, goes through `Vec3NormalizeTo`
    (0x8192a64) and is laid on the ladder's plane by `ProjectPointOnPlane`
    (0x8190e76), which keeps the dot on the stack (0x8190e82..0x8190e9c)
    and stores each component. VERIFIED (the instructions).
  - the scale is `PM_CmdScale` on the two move keys, inlined at
    0x805d73f..0x805d812: `max(|fm|, |rm|) * speed / (127 * sqrt(fm² +
    rm²))` (127 at 0x820ded8), the root off the integer sum (`fsqrt`;
    `sqrtf` only for a NaN), times 0.4 (0x820969c) under `pm_flags` 0x40
    or a lean (ps+0x5c), times 3 (0x8209658), 6 (0x820aacc) or
    `player_spectateSpeedScale` (dvar 0x827b00c) for `pm_type` 2, 3 and
    4, all of it kept on the stack. VERIFIED (the instructions). That is
    `moves::free_scale`, the air move's, not CoD2's stored 2-key scale.
  - the wish: `up * 0.5 * scale * fm` (0x8209628) into z, stored once
    (0x805d84e); `scale * 0.2 * rm` (0x8209690) kept and added along the
    right, each component stored (0x805d85d..0x805d893); then
    `Vec3NormalizeTo` and `PM_Accelerate` (0x80592e8) at 9 (0x41100000 at
    0x805d8a8). VERIFIED (the instructions).
  - no forward key: vz moves toward 0 by `gravity * frametime` (ps+0x58
    loaded as an integer, pml+0x24) and never past it
    (0x805d8cc..0x805d8fd, 0x805df25..0x805df58). VERIFIED (the
    instructions).
  - no strafe key: the velocity along the flat right (normalized by
    0x81915d8) is taken away and given back less `frametime * along * 16`
    (0x820967c), the drop at least a unit (0x805df7b) and all of it gone
    once the drop's size reaches `along`'s; `along` and the drop stay on
    the stack, their sizes stored only for the compare
    (0x805dcf3..0x805ddaf). VERIFIED (the instructions).
  - airborne (pml+0x2c clear, 0x805d909): the flat velocity into
    `vLadderVec` is taken away, the dot kept and each component stored
    (0x805d917..0x805d970). The press of 50 into the ladder (-50 at
    0x820aad8, added at 0x805d9c4..0x805d9de) runs only when the velocity
    is not zero, x and y tested on the stack after the strip and z as
    stored (0x805d973..0x805d9a2), and the flat speed squared, kept off the
    stored components, is no more than vz squared, kept
    (0x805d9a8..0x805d9be). VERIFIED (the instructions).
  - `PM_StepSlideMove` (0x805e930) without gravity; `movementDir`
    (ps+0xac) is `AngleDelta(vectoyaw(vLadderVec) + 180, yaw)` stored,
    truncated (`cvttss2si` at 0x805da34), its low byte sign-extended and
    capped at ±75 (0x805da44). VERIFIED (the instructions).
- The push-off sits in `Jump_Check` after the jump event `EV_JUMP` (0x4c)
  with parm 21 on the ladder (0x8050b84..0x8050b9d): vz times 0.75
  (0x820a328) stored, the flat forward normalized and, when `vLadderVec .
  forward` is negative, reflected (`-2` at 0x820a32c) and normalized again,
  all on the stack, then the flat velocity `jump_ladderPushVel` (dvar
  0x82772ec) times it, each component stored, and 8 cleared without 0x2000
  (0x8050c0f..0x8050ca0, 0x8050d0c..0x8050d65). VERIFIED (the
  instructions).
- The ladder arm of `PM_UpdateViewAngles` is section 8's; the rung
  footstep is section 9's.
- vcod: `vcod_common::pmladder`, CoD2's body, with 1.7's hooks in
  `vcod_cod4::pmove`'s `ladder.rs`: the kept `free_scale`, the press's
  zero test, the float yaw push, the floor folds, the kept normalizes and
  `vectoyaw`, and the rung's `EV_FOOTSTEP_RUN`. `slide::pins`' `ladder` pin
  and `ladder::tests` hold it; no capture does. VERIFIED (the tests).
- vcod still rounds to a float where the ranges above keep the value on
  the stack: the check's flat view (0x8059e78..0x8059ea1); the strafe's
  `scale * 0.2 * rm` before the add (0x805d85d..0x805d893); the bleed's
  `along` and drop (0x805dcf3..0x805ddaf); the strip's dot, the zero test
  on the stored x and y, and the flat speed squared (0x805d917..0x805d9be);
  the push-off's normalizes and its reflection (0x8050c0f..0x8050d65); and
  the yaw cap's `AngleDelta` and excess before the push
  (0x8057f19..0x8057f1e). The climb's z multiplies `fm * 0.5 * up * scale`
  where 1.7 reads `up * 0.5 * scale * fm`. VERIFIED (the instructions
  against `pmladder`). Each waits on a 1.7 ladder capture (section 14).

The climb's wish velocity has only a vertical part (the forward key
times `clamp((forward.z + 0.25) * 2.5, -1, 1)`) and the strafe laid on
the ladder's plane, so no key moves the body into the face: a climber
leaves the rungs only once the probe past its top meets no ladder
surface, as on CoD2. INFERRED.

## 8. Stance, the eye and the view

- `PM_CheckDuck` (0x80588c6, INFERRED off its 70/50/30 box heights and
  its stance writes) reads the prone key first, then the crouch, then the
  stand-up room tests, as CoD2; a sprint stands the body
  up with `EV_STANCE_FORCE_STAND`; the last stand crouches it; a refused
  prone on the ground sets `PMF_PRONE_REFUSED` (0x1000) and raises the force
  event. INFERRED. The walk capture's prone key on mp_crash's
  slope raised 0x1000 for its whole hold and never went prone. VERIFIED
  live.
- A sprint forces the stand on every cmd, not on its edge: 1.7's
  `PM_CheckDuck` tests `pm_flags` 0x8000 (0x805894c), and its arm
  (0x8058dc4) sets `viewHeightTarget` 60, clears `eFlags` 0xc and
  `pm_flags` 3 and calls `BG_AddPredictableEventToPlayerstate` (0x8052562,
  which appends to the ring unconditionally) with 6. VERIFIED. Likewise
  `PM_UpdateAimDownSightFlag` (0x8061c52) adds `EV_RESET_ADS` (0xe, through
  `PM_AddEvent` at 0x8061d9a) on every cmd whose buttons hold the sprint
  key 2, unless the weapon has an overlay reticle and the cmd holds 0x2000.
  VERIFIED. No weapon state raises the sight without its key (0x800, tested at
  0x8061cff), as CoD2's binocular states do; 1.7 stores no such state
  (cod4-combat.md 2). VERIFIED (the instructions). So a held sprint raises both events each cmd, and a client
  that printed its events (vcod's did) spams them; retail prints an
  event only under `cg_debugEvents`. INFERRED.
  `a_held_sprint_forces_the_stand_on_every_cmd` holds the first.
- The client takes the forced stance as its own: `CG_EntityEvent`'s
  `EV_STANCE_FORCE_STAND`, `_CROUCH` and `_PRONE` arms (`iw3mp.exe`
  0x436155, 0x436195, 0x4361d5; the switch at 0x435f58 on the event
  less 1 sends 6, 7 and 8 there), for an event whose client is the
  predicted playerstate's (the compare with 0x794550), push 0, 1 or 2
  into `CL_SetStance` (0x462870), which stores it in `cl.stance`
  (0xc84f78) unless the `+prone` (kb byte 0x8f1708) or `+movedown`
  (0x8f1604) key is held. VERIFIED (the disassembly). The cmd's crouch
  and prone bits come off `cl.stance`, and a sprint ends on either
  (0xc735 above), so a client that kept its crouch through the forced
  stand crouched again a cmd later; vcod's had (`Cod4Session::force_stance`,
  `cod4_live_sprint_out_of_a_crouch_stays_standing`). vcod's
  `Cod4Input::set_stance` makes the same held-key test.
- The stance binds (`CL_InitInput`'s registrations from 0x4644e5):
  `+prone` / `-prone` (0x462c60, 0x462c70) and `+movedown` / `-movedown`
  (0x462920, 0x462930) only press and release their kbutton (0x8f16f8,
  0x8f15f4). `lowerstance` (0x462e20), `raisestance` (0x462e60),
  `togglecrouch` (0x462ea0), `toggleprone` (0x462ed0), `goprone`
  (0x462f00), `gocrouch` (0x462f20), `+moveup` (0x4628a0) and `+gostand`
  (0x462f40) move `cl.stance` as 1.1's do (cod11-console.md 9), each
  leaving it alone while either held key's byte is set; `lowerstance`,
  `raisestance`, `+moveup` and `+gostand` also do nothing below connection
  state 5 (0xc5f900). `CL_KeyMove` (0x4631b0) sends a held `+prone` as
  0x100 with 0x1000, else a held `+movedown` as 0x200 with 0x1000, else
  `cl.stance` with 0x1000 clear (0x463160), after the `+stance` hold timer
  (0x463205..0x46323a). VERIFIED (the disassembly). vcod sends all of
  these but the `+stance` timer (`play::cod4_input`).
- `PM_CheckDuck`'s stance keys (0x8058952..0x80592e3): a gunner takes
  the turret's stance off `eFlags` 0x300; `pm_flags` 0xc00 keeps the
  stance; `pm_type` 6 crouches; on a ladder the stance keys are dropped
  with event 6; the prone key lies down where the prone test passes, and
  a refusal on the ground sets 0x1000 and raises event 7 from a lower
  stance, 6 standing; the crouch key crouches, out of prone only where a
  50-high box fits (else event 8, parm 2); no key rises to 70, else 50,
  else event 8 parm 1 from prone, and to 70 else event 7 parm 1 from the
  crouch. Every refusal event is skipped while the cmd holds 0x1000.
  INFERRED (control flow). Three things the model leaves out: `pm_flags`
  0x100000 (0x805893e) stands the body like the sprint arm but keeps
  `eFlags`; `weaponState` 5 with the def's +0x5b8 set skips the keys (0x805907e);
  and each change calls 0x8050194 with 0xc..0x10, the anim script's
  stance events. INFERRED.
- A held weapon (`ps+0xe8`) whose def has `blocksProne` (+0x54c, 0x80609de)
  fails the prone test before all else (0x8058f35, 0x8056a9b): a body that
  is prone already is refused too, so event 7 crouches it. VERIFIED (the
  instructions). No stock weapon has the field.
- The prone test is inlined at 0x8058f20 and also built alone at
  0x8056a7e: a prone body passes, one off the ground fails, else
  `BG_CheckProneValid` with the box's half width, height 30, the view's
  yaw and the feet 50 behind (immediate 0x42480000 at 0x8058f56 and
  0x80566ea). VERIFIED (the immediates); the order is INFERRED.
- `BG_CheckProneValid` is 0x8054fa2 behind a forwarding wrapper at
  0x8055ad8, INFERRED off its callers and constants. Its arguments, in
  order: the entity, the origin, the half width, the height, the yaw, the
  torso and waist pitch pointers, already prone, on the ground, walkable,
  a trace handler index into 0x826af40, a mask selector (0x810011 for 0,
  0x820011 otherwise, 0x8054fd0) and the feet distance. VERIFIED (the
  stack slots and the `sbb` at 0x8054fd4). Its constants are rodata 6
  (0x820aacc), 18 (0x820a314), 22 (0x820aad0), 0.7 (0x82096a4), 2.5
  (0x820a31c), 2 (0x820964c), -0.75 (0x820aad4), -50 (0x820aad8), 70
  (0x820aadc), 5 (0x820aae0) and 10 (0x820aac8). VERIFIED. What it does
  with them, INFERRED off the control flow: a body not yet prone needs its
  box clear 10 up; one on the ground needs walkable ground; a six-unit
  probe sweeps from `height - 6` over the origin to `feet - 6` behind; a
  run cut short fails off the ground, fails under `width + 2`, and under
  the sill `0.7 (h - 6) + 18` runs again to an end 22 higher, whose line
  the later probes follow; the middle drops from 18 out by
  `2.5 width + h - 12` and the feet by twice their height over the middle
  plus the width, each needing a walkable contact; a cut-short run lays the
  legs from the middle along the line to where it stopped, half way to the
  full reach, climbing a wall on that line once by 18; the torso pitches
  off the origin to the middle, the legs off the middle to the feet, and
  the bend between them must sit in -50..70 with two point lines 5 up
  clear. A missing floor fails only a body on the ground; one in the air
  passes with both pitches zeroed (0x8055307).
- The arithmetic of 0x8054fa2 keeps the run's start height, the middle's
  height and its drop on the stack, stores each point it hands a trace,
  normalizes the bent legs' line with the length off the kept components
  and the scale on the stored ones (0x80558f8..0x805593b), and runs the
  three `AngleNormalize180`s inline with the turns kept (0x8055562,
  0x80555f2, 0x8055647). VERIFIED (the disassembly). `vectopitch`
  (0x8192510) passes the flat length to `atan2` as a double; the model's
  had rounded it to a float. VERIFIED (the disassembly).
  `stance::tests` pins the fit on a box world: those last two changes
  moved only the pitches' last bits, and no 1.7 capture lies prone yet.
- The prone arm of `PM_UpdateViewAngles` (0x8057858..0x8057e2a): the
  body swings toward the view at 55 a second (0x820deb8, times 0.001) when
  the view is within 5 (0x820aae0) of `bg_prone_yawcap` (dvar 0x827af6c)
  or a move key is held off the body's heading; a heading that does not
  fit turned is walked back a degree at a time, and a fitting one is taken
  only if the 45-feet fit passes at the view and at the heading. The turned
  fit (`BG_CheckProneTurned`, inlined at 0x8057944 and 0x8057c28) blends
  the heading back toward the view by `turn / 240` (0x820debc) and the feet
  between 45 (0x820dec0) and 50 (0x8209670, read at 0x8057982). A body
  still off the view that does not fit drags the view a degree a step; then
  the yaw cap and the 45-degree torso pitch cap (0x820dec0, -45 at
  0x820dec8) push their overshoot into `delta_angles`. A refusal sets 0x1000 and eases a turn
  of a degree or less back by 0.98 (0x820dec4). VERIFIED (the constants);
  the order is INFERRED. The pitch cap's view goes through an inline
  `AngleNormalize180` of the kept sum (0x8057dd2). VERIFIED.
- The gunner's arm of `PM_UpdateViewAngles` (0x8057691..0x8057796):
  pitch then yaw, an arc of 180 or more is skipped (0x8209668), and a view
  past `base ± range` (ps+0x128, +0x130) is put on the near edge with the
  overshoot added to `delta_angles` in one rounding. The yaw's offset is
  `AngleDelta(base, old yaw)` stored plus `AngleDelta(old yaw, view)` kept
  (0x8057739..0x8057769), so it reads past the wrap. VERIFIED (the
  disassembly); the order is INFERRED. `stance::tests` pins it. Both
  `AngleDelta`s (0x8190590) and the edge's `AngleNormalize360`
  (0x8190540) return on the stack, the first delta stored at 0x805774e,
  the edge stored once by the caller (0x80574dd, 0x8057f5e): the yaw
  edge 405 reads 45.00001, not 45. VERIFIED (the instructions); vcod
  took their stored forms until 2026-12-01.
- The cmd's angle plus `delta_angles` folds through an inline
  `AngleNormalize180` at the x87's 64 bits (0x8057441..0x8057486, the
  view's second fold 0x8057543..0x8057582). Near a whole turn the result
  is the turns' rounding: the SAW gunner's view of 1.3e-7 off cmd 64808
  and `delta_angles` 3.99901 came out 4 ulps off retail's on a 53-bit
  fold, and the barrel with it; `fpu::angle_normalize180_x87` keeps the
  fold on `x87::F80`. The float 1/360 is 0x3b360b61 (0x8209630); the
  decimal 0.002777777845039964 vcod had for it reads a double an ulp
  over it, which shows in the same leftover. VERIFIED (the
  `cod4_mounted_saw_ab` rows, cod4-gsc.md 9.2.1).
- The ladder arm of `PM_UpdateViewAngles`: with `eFlags & 0x300` clear
  (no turret, 0x8057691), `pm_flags` 4 runs `Mantle_CapView` (0x8050dc6) instead, else `pm_flags`
  8 with `groundEntityNum` 0x3ff (0x8057796..0x80577a9) jumps to
  0x8057ea2..0x8058179, which returns to the prone test at 0x80577af. It
  skips a `bg_ladder_yawcap` (dvar 0x827af68) of 0; takes the facing
  `vectoyaw(vLadderVec)` (0x8191c22) plus 180 (0x8209668), stored
  (0x8057ed7, 0x8057eda); and leaves `AngleDelta(facing, viewangles[1])`
  (0x8190590) on the stack. Within the cap either way nothing changes
  (0x8058158). Past it, the excess `delta - cap` or `delta + cap` stays on
  the stack (0x805813d, 0x8057f15) and goes into the float
  `delta_angles[1]` (ps+0x68) in one rounding (0x8057f19..0x8057f1e); the
  view yaw (ps+0x10c) becomes `AngleNormalize360` (0x8190540) of
  `facing - cap` for a positive excess, else `facing + cap`
  (0x8057f2f..0x8057f3f, 0x8058163..0x8058173). VERIFIED (the
  instructions). So the fold is 1.7's floor `AngleNormalize360`, not
  CoD2's `AngleNormalize360Accurate`, and the push is a float add, not
  CoD2's short add.
- The calls to `AngleDelta` (0x8190590) and `AngleNormalize360`
  (0x8190540) return on the stack, the difference and the turns unrounded.
  VERIFIED (the disassembly). `pmove/fpu.rs` (`x87::angle_delta_floor`,
  `angle_normalize360_floor`) stores both, the seed's model, and the prone
  and gunner arms call it.
- The eye's curves are `.data` 0x826b000 (down to the crouch), 0x826b0e0
  (up to the stand), 0x826af60 (down to prone) and 0x826b080 (up from it),
  `{percent, height, posadj}` rows ending at percent -1, every posadj 0.
  VERIFIED. `PM_ViewHeightAdjust` (0x805817e) times them 400 into prone and
  up out of it, 200 otherwise (0x8058263), and meets a target off them at
  180 a second (0x8209668), comparing the kept sum with the target
  (0x8058204). VERIFIED. The curve lookup keeps the leg's fraction unrounded:
  the walk capture's eye read 54.08 at 62% up from the crouch, where a
  stored fraction gives 54.079998. VERIFIED live.
- A leg turned round puts its start back by `dur * 0.01 * pct` stored as a
  float and truncated (`fstp`, `cvttss2si` at 0x80583b4): 50% of 400 is
  200, where the double product truncates to 199. VERIFIED (the
  disassembly); the model had truncated the double. No capture turns a leg
  round yet.
- The clamp of `PM_UpdateViewAngles` wraps `delta + short * 360/65536` with
  `(x - floor(x + 0.5)) * 360` of the turns, kept (section 1). INFERRED.
- `PM_UpdateLean` (0x80567f4) counts the lean keys (0x40, 0x80) unless
  `pm_flags` 0x800 is set, the body is dead, off the ground and not
  `pm_type` 1, or on a turret; it steps out by `msec / 350 * reach`
  (0x820dea0, 0x820dea4) and back by `msec / 280 * reach` (0x820de9c,
  0x820de98), the reach 0.25 at the prone eye target (0x820966c) and 0.5
  otherwise (0x8209628). VERIFIED (the constants); the gating is INFERRED.
  Outward a lean past the reach is put on it at once; back, the step stops
  at 0. INFERRED. A held lean's wall test sweeps a ±8 box from the eye
  to `AddLeanToPosition` (0x81a9f8e) at a full lean under 0x2810011, its
  fraction through 0x81a951c. VERIFIED (the arguments at 0x80568c4,
  0x8056909).
- The wire does not carry the view. A `-87` field (the three viewangles)
  goes out only on an archived snapshot, a teleport (`eFlags` 0x2 toggled),
  `otherFlags & 2`, a locked view or intermission
  (`MSG_WriteDeltaPlayerstate` 0x813f586, cod4-netfields.md 7); the walk capture's viewangles read 45 for all
  789 snapshots after the second spawn while the walker turned and walked
  at -135. VERIFIED live. The A/B compares no viewangles.
- Every angle field (`-100`, `-87`) goes out as `(int)` of the stored
  float `f * 182.04445f + 0.5f` (`cod4_lnxded` 0x81311aa, called from the
  field writer at 0x813e8fd; the compares beside it, 0x813e73d and on,
  round the same way). VERIFIED (the disassembly). `(int)` truncates
  toward zero, so a positive angle goes out rounded to the nearest short
  and a negative one a short nearer zero than `(int)(f * 182.04445f)`
  wherever its fraction of a short is under a half. The fly spectator's
  delta of 65.0 (`SetClientViewAngle` off the intermission's 65 with a cmd
  short of 0) reads 11833, 65.00061. VERIFIED live (the fit of
  section 13 lands on 65.0 exactly). vcod-server holds the floats and
  rounds them only as it sends (`delta::angle16_sent`, `EntityState::sent`,
  `PlayerState::sent_angles`); a capture's decoded angle re-encodes as
  itself through the plain truncation.

## 9. Footsteps

`PM_Footsteps` measures `xyspeed`, then runs the bob cycle at
`xyspeed / PM_GetMaxSpeed` times the bob rate (rodata 0x820e220) for
the stance and walking (the sprint's `player_sprintCameraBob` standing), a footstep when the cycle crosses a
quarter: `EV_FOOTSTEP_RUN`, `_WALK`, `_PRONE` or `_SPRINT` with the surface
in the parm. On a ladder the cycle runs off vz. INFERRED. The
walk capture's footsteps are 73, `EV_FOOTSTEP_RUN`. VERIFIED live.

In `cod4_lnxded` `PM_Footsteps` is 0x805a516. The bob rates are twelve
floats at 0x820e220, read at `2 * stance + walking` (0x805ac99), the
backward rows repeating the prone and crouched ones. VERIFIED. The rate
`xyspeed / max * factor` stays on the x87 stack, and `bobCycle + msec *
rate` is stored as a float before its truncation to a byte (0x805a7cd).
VERIFIED. `PM_GetMaxSpeed` is inlined at 0x805a727 and keeps its value on
the stack except across the weapon def's lookup (0x805acc1) and the
stance scale's call (0x805a790). VERIFIED. The climb's cycle (0x805a9b8)
runs from 300 ms after a jump at `vz / 95.25 * 0.45`, sighted or leaning
`vz / 38.1 * 0.35` (0x820def0..0x820defc), its rate stored across the
anim call. VERIFIED.

`PM_FootstepEvent` is 0x805a2a8 (INFERRED off its events 0x48..0x4b). It
fires when the cycle's old and new bytes, each plus 0x40, differ in
their sign bit (0x805a2b9..0x805a2c8). Off the ground (ps+0x70 0x3ff) it
steps only on the ladder (`pm_flags` 8, 0x805a35a): the probe box of
section 7 (6 at 0x820aacc, 8 at 0x820aac4) traced from the origin to
`origin + -31 * vLadderVec` (rodata 0x820deec, each end component
stored) under `pm->tracemask & 0xfdfeffff`, no `CONTENTS_BODY` and no
`CONTENTS_PLAYERCLIP` (0x805a3b5), with the body retrace inlined. The
event is `EV_FOOTSTEP_RUN` (0x49) with the struck material
(`surfaceFlags` bits 20-24, 0x805a4ca) as its parm, not plus 1, and 21
(0x15) on a miss (fraction 1) or material 0 (0x805a4d5..0x805a4f8).
VERIFIED (the instructions). CoD2's rung step raises the material plus 1
as the event itself, with no parm (cod2-movement.md 11).

## 10. The jump

`Jump_Check`, `Jump_Start`, the slowdown (`Jump_ApplySlowdown` 1800 ms at
0.65 under the start plus 18, else 1200 ms at 0.5), the friction curve and
the step clamp are CoD2's, plus `PMF_NO_JUMP`, the takeoff clearing the
hard landing and knockback flags and the sprint's button latch, and the
jump event `EV_JUMP` (76) with the surface in its parm (21 on a ladder).
INFERRED. In `cod4_lnxded` the slowdown at 0x8050958 compares
`pm_time` (ps+0x18) with 0x708 and loads 0.65 (0x820a310) or 0.5
(0x8209628), the 18 at 0x820a314; the curve is section 1's. VERIFIED.
Read off 0x8050958: at `pm_time` 0 the landing is high when `origin.z`
is not under `jumpOriginZ + 18` (kept); a timer past 1800 clears the jump
with the 0.65 cut; a running penalty cuts nothing; the cut scales the
three components, each stored, only with `jump_slowdownEnable`. The
friction curve (0x80509e6) clears the jump past 1800 whatever the dvar,
`PM_Friction` (0x8056f5e) stores its speed and control to floats across
the call (0x8057096..0x80570a6) and divides by the stored speed,
and returns 2.5 from 1700 on (`pm_time > 0x6a3`). The takeoff's aim
spread is stored, then compared with 255 unrounded. VERIFIED.
On the ladder `EV_JUMP` (0x4c) goes out with parm 21 (0x8050b84..0x8050b9d)
before section 7's push-off. VERIFIED (the instructions).

## 11. The sprint

`PM_UpdateSprint` (0x80570ae) starts a sprint on the sprint key with the
forward key past `player_sprintForwardMinimum`, no key of 0xc435
(0x805718d: fire, melee, both reloads, jump, both grenades), no lean, no
ladder, mantle, sight or shellshock (0x1001c at 0x80571b0; a start never
clears the sight), no melee or offhand state (12..20, waived once a jump's
`pm_time` has run out), room to stand and more than `player_sprintMinTime`
left; it ends on 0xc735 (0x80572af: the stance keys as well), a sight, a
ladder, the forward key falling, weapon states 12..20, 25 and 26, the time
used up (`sprintDelay` then holds the recharge pause, 0x8057276) or a
second press. Only `pm_type` 0 and 1 sprint (0x80570d1). VERIFIED. The
time left after a sprint is its unused allowance plus the ms since it
ended, less the recharge pause in ms stored and truncated (0x80573cb) when
`sprintDelay` is set. VERIFIED. `BG_GetMaxSprintTime` (0x80526a4) is
`player_sprintTime` times 1000 stored, times the weapon's
`sprintDurationScale` (WeaponDef 0x420) and `perk_sprintMultiplier` under
perk 0x400, truncated, at most 0x3fff ms. VERIFIED.

### 11.1 The capture

`play-1.7-sprint-sprinter.txt` (its recipe in its header): a probe set
down by `setviewpos` on mp_crash at (1683, -1298), the body at z 65,
runs a circle from 6.5 s past its spawn, turning 90 degrees a second, and
works the sprint key, under the `sprint_notify` gsc, which prints each
`sprint_begin` and `sprint_end` with `getTime()`. Its class carries perk
0x4400, Extreme Conditioning's 0x400 among them. Each sprint as the
playerstate shows it, VERIFIED live:

| key | `lastSprintStart` | `sprintStartMaxLength` | ends | how | notifies |
|---|---|---|---|---|---|
| held from 7 s | 53234 | 8000 | 61234 | the time limit: `sprintDelay` 1, `sprintButtonUpRequired` 1 until the key comes up | 53300, 61300 |
| pressed at 15.8 s | none: 800 to 900 ms left, under `player_sprintMinTime` | | | | |
| held from 17.5 s | 63750 | 2516 | 64734 | the jump key: `sprintDelay` 0, the latch left at 0 | 63800, 64800 |
| still held | 64834, in the air (`pm_flags` 0xc000) | 1632 | 65734 | the crouch key | 64900, 65800 |
| pressed at 20.5 s | 66734 | 1732 | 67551 | a second press: the latch 1 until the key comes up | 66800, 67600 |

- The allowance is section 11's: 8000 is 4000 under the perk's 2; the
  second sprint's 2516 is the 2516 ms since the first ran out
  (`player_sprintRechargePause` 0); the third's 1632 the second's 1532
  unused and 100 ms; the fourth's 1732 the third's 732 and 1000.
  VERIFIED live.
- Letting go of the key ends nothing: the third sprint ran past its
  release at 19 s to the crouch key, the fourth past its at 21 s to the
  next press. VERIFIED live.
- A sprint the jump key ended starts again in the air once that key is
  up, the sprint key still down, 100 ms later here, the latch reading 0
  between. VERIFIED live. The takeoff clears the latch the jump key's
  end set (section 10). INFERRED (ours, which clears it there, matches
  the rows).
- The two notifies come in the frame whose playerstate first shows the
  change, as night vision's do (cod4-combat.md 10.2.3.1, the frame's last
  thread pass). VERIFIED live. `G_RunFrame`'s entity loop also runs
  0x816534c after an entity's think (0x80b6713). VERIFIED (the call).

`cod4_moves_ab` replays the capture from 47000, armed and with the anim
script: the sprint words, the weapon's sprint states (22 to 24), the
speed, `bobCycle` and the legs' sprint anim match retail on every row,
free and resynced (13.2). `cod4_sprint_ab` runs it through vcod-server
under the same gsc: every print and every playerstate word matches
retail's. VERIFIED (the gates).

### 11.2 The ends capture

`play-1.7-sprintend-sprinter.txt` (its recipe in its header) runs 11.1's
circle into the sight, melee and frag keys, the server under gdb: a log
of `PM_WalkMove`'s floats (the velocity after `PM_Friction`, the wish
direction, speed and length at the `PM_Accelerate` call 0x8059c56, the
velocity after it and after `PM_StepSlideMove`) and a write watchpoint on
the sprinter's `weaponDelay` (ps+0x40). Each sprint as the playerstate
shows it, VERIFIED live:

| key | `lastSprintStart` | ends | how | latch after |
|---|---|---|---|---|
| held from 7 s | 52900 | 55900 | the jump key; the sight key at 8 s ended nothing | 0 |
| still held | 56000, in the air | 56150 | the melee key | 1 until the key comes up (56200) |
| pressed at 10.35 s, in the air | 56184, weapon state 12 | 56200 | the swing's state, the next cmd | 1, held until the key comes up at 12.9 s |
| pressed at 13.1 s under the sight key | 59450, once the sight is down | 59900 | the jump key | 0 |
| still held | 60000, in the air | 60100 | the frag key | 1 until the key comes up (60200) |
| pressed at 14.35 s, in the air | 60168, weapon state 15 | 60184 | the throw's state, the next cmd | 1 |

- The sight key does not end a running sprint: no sight flag comes up
  while it runs. The sight refuses a start, 0x1001c at 0x80571b0, until
  the flag is down. VERIFIED live.
- A start in weapon states 12..20 goes through in the air, where the
  takeoff left `pm_time` 0 (section 10), and the next cmd ends it on the
  state; that end and the melee and frag keys' set
  `sprintButtonUpRequired`, so the key held on the ground after the swing
  starts nothing until it comes up. VERIFIED live.
- A sprint started and ended within one frame raises neither notify: the
  gsc printed nothing at 56184 or 60168. VERIFIED live.
- The swing's `weaponDelay` is 130 (gdb at 0x8065043, the plain swing's
  store of `meleeDelay`), a ms over the zone's 129: under an `fs_game`
  the server parses the weapon files (cod4-fastfile.md 13), and
  `cod4_moves_ab` gives its `fs_game` captures the files' defs. VERIFIED
  (gdb, the gate).

`cod4_moves_ab` replays it from 48000 armed and animated, 285 rows exact
free and resynced, and every walk cmd's logged floats match ours bit for
bit but three slide residues in a corner (13.2). `cod4_sprint_end_ab`
runs it through vcod-server (seed 841990415 off the challenge at draw 17):
every print and every compared word matches retail's. VERIFIED (the
gates).

## 12. Dvars

`tools/re/cod4_dvars.py` reads the registrations out of `cod4_lnxded`: the
call that registers `jump_height` is `Dvar_RegisterFloat` (0x81a273c), the
one registering `jump_slowdownEnable` `Dvar_RegisterBool` (0x81a2664), the
one registering `player_sprintForwardMinimum` `Dvar_RegisterInt`, and every
call to those three is decoded from the stores that build its arguments
(the function names INFERRED off their arguments; the values VERIFIED).
The walk capture's dvar mirror carries each name at a codinfo slot `n` and
its value at `n + 128` (`friction` at 36 and 164): every value equals the
default below. VERIFIED live. `Rules::default()` holds them. The weapon
clock's four (`player_burstFireCooldown`, `bg_aimSpreadMoveSpeedThreshold`
and the two `perk_weap*` multipliers) are registered values off the binary,
VERIFIED; whether a mirror carries the three flagged 0x80 is unchecked.

The movement dvars carry flags 0x180 (mirrored and cheat protected),
`player_moveThreshhold` and `player_footstepsThreshhold` 0x1c0 (read only
too), `player_sprintForwardMinimum` 0x100, and `player_melee*`,
`player_burstFireCooldown`, the `perk_*` ones and `g_minGrenadeDamageSpeed`
0x80. VERIFIED (the registrations). What the console does with them is
cod4-handshake.md 14.5. In Old School mode (`scr_oldschool`)
`_globallogic.gsc` sets `jump_height` 64, `jump_slowdownEnable` 0,
`bg_fallDamageMinHeight` 256 and `bg_fallDamageMaxHeight` 512.

- The four `bg_bobAmplitude*` are two floats, horizontal and vertical, each
  0..1 (0x81a24ba, called from 0x8054142 on). `bg_bobAmplitudeStanding` has
  0x1180 (0x8054154), the others 0x180; nothing in the dvar module
  (0x819d000..0x81a4000) tests 0x1000. The text is read by `sscanf` "%g %g"
  over zeros (0x819f196), so one number leaves the second 0, and a set with
  either number off the domain is refused whole (0x81a0280). VERIFIED (the
  instructions).
- The mirror on 1.7's client: `iw3mp.exe` 0x44aa30 walks the names from
  configstring 20 to the first empty one and sets each dvar by its name
  (0x56d0a0). A value off the domain prints and changes nothing (0x56b25d).
  VERIFIED (the instructions). vcod holds such a value to the domain; no 1.7
  server sends one.
- `perk_extraBreath` is 0x80 on both sides (0x8055d7b, `iw3mp.exe` 0x40de54):
  a server that changes it does not tell its clients, whose breath
  (`iw3mp.exe` 0x4172c5) goes on with their own 5. VERIFIED (the
  instructions). vcod's client predicts with 5 too.
- `player_adsExitDelay` (0x8061b30, `iw3mp.exe` 0x4170f4): when the sight key
  goes, a sight at exactly 1 stays there until `adsDelayTime`, the cmd's time
  plus the delay. VERIFIED (the instructions).
- `player_scopeExitOnDamage` (0x8061a60, `iw3mp.exe` 0x41700f): while
  `damageCount` (ps+0x144) is not 0 and the view weapon has an
  `overlayReticle`, each cmd raises event 14, clears `pm_flags` 0x10 and
  stores 0 in `fWeaponPosFrac` and `adsDelayTime`. VERIFIED (the
  instructions). `P_DamageFeedback` sets the count and clears it 500 ms on
  (cod4-combat.md 4), so a held sight key raises the scope again only then.
- `player_sustainAmmo` (0x8054519, `iw3mp.exe` 0x40a7da; 0x80 on both sides,
  so not mirrored): a shot (0x80641df), a throw (0x8063cc8) and a grenade
  gone off in the hand (0x8064009) take no round off the clip; the client's
  own two sites (0x417600, 0x419cf4) read its own dvar. VERIFIED (the
  instructions). So under a server's 1 the client predicts the round gone
  until the next snapshot, vcod's too.
- `player_breath_fire_delay` (0x80642e7, `iw3mp.exe` 0x417220): a scope's
  shot adds it to the breath's timer, up to `player_breath_hold_time` without
  the perk's. VERIFIED (the instructions).
- `bg_foliagesnd_*` (0x805d066..0x805d50f): the interval is `slow + (fast -
  slow) * min(1, (speed - min) / (max - min))`; under `min` the timer clears
  once it is `reset` old. VERIFIED (the instructions).

vcod: `pmove::Rules` has one name and domain each (`Rules::set`).
vcod-server registers them at each level load (`game::cod4::dvars`) and
reads them after each script frame (`Cod4Level::sync_rules`); the client
reads the mirror. The bots' graph keeps the stock values.

| dvar | default | range | dvar | default | range |
|---|---|---|---|---|---|
| `friction` | 5.5 | 0..100 | `stopspeed` | 100 | 0..1000 |
| `inertiaMax` | 50 | 0..1000 | `inertiaAngle` | 0 | -1..1 |
| `jump_height` | 39 | 0..1000 | `jump_stepSize` | 18 | 0..64 |
| `jump_slowdownEnable` | 1 | | `jump_ladderPushVel` | 128 | 0..1024 |
| `jump_spreadAdd` | 64 | 0..512 | `bg_ladder_yawcap` | 100 | 0..360 |
| `bg_prone_yawcap` | 85 | 0..360 | `player_view_pitch_up`, `_down` | 85 | 0..90 |
| `bg_fallDamageMinHeight` | 128 | 1.. | `bg_fallDamageMaxHeight` | 300 | 1.. |
| `bg_foliagesnd_minspeed` | 40 | 0.. | `bg_foliagesnd_maxspeed` | 180 | 0.. |
| `bg_foliagesnd_slowinterval` | 1500 | 0.. | `bg_foliagesnd_fastinterval`, `_resetinterval` | 500 | 0.. |
| `player_moveThreshhold` | 10 | 1e-8..20 | `player_footstepsThreshhold` | 0 | 0..50000 |
| `bg_bobAmplitudeStanding` | 0.007 0.007 | 0..1 | `bg_bobAmplitudeDucked` | 0.0075 0.0075 | 0..1 |
| `bg_bobAmplitudeProne` | 0.02 0.005 | 0..1 | `bg_bobAmplitudeSprinting` | 0.02 0.014 | 0..1 |
| `bg_bobMax` | 8 | 0..36 | `player_strafeAnimCosAngle` | 0.5 | 0..1 |
| `player_adsExitDelay` | 0 | 0..1000 | `player_breath_fire_delay` | 0 | 0..30 |
| `player_strafeSpeedScale` | 0.8 | 0..20 | `player_backSpeedScale` | 0.7 | 0..20 |
| `player_spectateSpeedScale` | 1 | 0..20 | `player_sprintForwardMinimum` | 105 | 0..255 |
| `player_sprintSpeedScale` | 1.5 | 0..5 | `player_sprintTime` | 4 | 0..12.8 |
| `player_sprintMinTime` | 1 | 0..12.8 | `player_sprintRechargePause` | 0 | 0..9000 |
| `player_sprintStrafeSpeedScale` | 0.667 | 0..5000 | `player_sprintCameraBob` | 0.5 | 0..2 |
| `player_dmgtimer_maxTime` | 750 | 0.. | `player_dmgtimer_minScale` | 0 | 0..1 |
| `player_dmgtimer_stumbleTime`, `_flinchTime` | 500 | 0..2000 | `perk_sprintMultiplier` | 2 | 0.. |
| `mantle_enable` | 1 | | `mantle_check_range` | 20 | 0..128 |
| `mantle_check_radius` | 0.1 | 0..15 | `mantle_check_angle`, `mantle_view_yawcap` | 60 | 0..180 |
| `player_breath_hold_time` | 4.5 | 0..30 | `player_breath_gasp_time` | 1 | 0..30 |
| `player_breath_gasp_scale` | 4.5 | 0..50 | `player_breath_hold_lerp` | 1 | 0..50 |
| `player_breath_gasp_lerp` | 6 | 0..50 | `player_burstFireCooldown` | 0.2 | 0..60 |
| `player_breath_snd_lerp` | 2 | 0..100 | `player_breath_snd_delay` | 1 | 0..2 |
| `bg_aimSpreadMoveSpeedThreshold` | 11 | 0..300 | `perk_weapReloadMultiplier` | 0.5 | 0..1 |
| `player_scopeExitOnDamage` | 0 | | `player_sustainAmmo` | 0 | |
| `perk_weapRateMultiplier` | 0.75 | 0..1 | `perk_extraBreath` | 5 | 0.. |

## 13. The moves A/B

`cargo test -p vcod-cod4 --test cod4 moves_ab -- --nocapture` with
`COD4_DIR` replays each capture's own `clc_move` cmds through
`player_step` on mp_crash's clip map, from the walker's last spawn (the
snapshot whose `commandTime` no cmd carries) or the spectator's first free
snapshot, and compares every later snapshot's pmove words (origin,
velocity, `pm_flags`, `pm_time`, `delta_angles`, `groundEntityNum`, the
jump's time and height, `movementDir`, `leanf`, the eye's target, height and
lerp, `bobCycle`, `proneDirection`, the sprint state, and `eFlags`' crouch,
prone and talk bits) bit for bit. The free run never looks back at retail,
and a wrong row in it fails the gate; the resynced run restarts each row
from the snapshot. `MOVES_REPORT=1` prints every wrong row,
`MOVES_TRACE=<capture>:<free|resync>:<row>` one row's cmds.

### 13.1 Results

| capture | rows | cmds | free run exact | resynced exact | free run's largest origin error |
|---|---|---|---|---|---|
| walk | 787 | 1223 | 787 | 787 | 0.000 units |
| fly | 438 | 1303 | 438 | 438 | 0.000 units |
| mantle | 235 | 696 | 235 | 235 | 0.000 units |
| lunge | 74 | 222 | 74 | 74 | 0.000 units |
| sprint | 452 | 2680 | 452 | 452 | 0.000 units |
| sprintend | 285 | 1685 | 285 | 285 | 0.000 units |

VERIFIED (the gate's output). The walk's free run matches retail bit for
bit over 42 s of running, strafing into walls, jumping, crouching and the
refused prone; every wrong row is one of the gaps below.

The server's `delta_angles` is a float the wire rounds to a short (section
8), and a spectator's unsnapped velocity shows the difference within one
cmd. The gate takes the yaw as the float among those the writer sends as
the wire's short whose free run matches retail longest (the wire's own, or
for a negative short the one a short further from zero, on a tie): the fly
capture's lands on 65.0, the walk capture's stays the wire's 110.00061.
Ours are compared as the writer sends them.
VERIFIED (the gate's fit line). That fit uses the capture's motion; a
server holds the float itself.

### 13.2 GAPS

- Closed: the spectator's velocity an ulp off in a turn (row 244, x and
  y): ours -403.2707 (0xc3c9a2a6) where retail reads -403.27066
  (0xc3c9a2a5), flying back and left at 403 a second, a unit of z
  speed down. VERIFIED (the gate, `MOVES_TRACE=fly:resync:244`). 1.7
  runs the x87 at 64-bit precision: it loads the control word 0x37f
  (rodata 0x823e28c) at 0x81d3f93 and every frame at 0x81d52a3. VERIFIED
  (the disassembly). Precision is not the cause: the row's three cmds
  (55768, 55784, 55800) redone in C `long double` off ours' stored
  inputs land on ours' bits, as they do in `double`. INFERRED (the
  emulation reproduces ours bit for bit). The fly's friction
  (0x8056f5e; its speed is the root of the kept sum, kept, 0x8056fa0,
  which ours had stored, no gate row moving either way), wish (0x805db62..0x805dbdf), normalize
  (0x805c705..0x805c75d, the length passed to `PM_Accelerate` as a float)
  and `PM_Accelerate` (0x80592e8) read as ours does. VERIFIED (the
  instructions). The one input that lands the row on retail's bits is
  the last cmd's right vector: y 0xbf0a0f12 where ours is 0xbf0a0f13, x
  unchanged (0x3f579514). INFERRED (a search of ±6 ulps on each cmd's x
  and y). No float yaw near ours (57.36451, 0x42657542) gives that pair
  through a correctly rounded `sin` and `cos`. INFERRED (the same
  emulation). 1.7's `AngleVectors` (0x818ea3a, called from `PmoveSingle`
  at 0x805bf18) calls glibc's `sinf` and `cosf`, which are not correctly
  rounded (cod4-combat.md 15). VERIFIED (the instructions, gdb). With
  `x87::angle_vectors_libm` the fly capture's free run matches all 438
  rows and the touch gate's flyer every row. VERIFIED (the gates).
- The armed walk's frag throw (`grenadeTimeLeft`, the server's fuse) and
  the lunge's server events stay (the reasons in the gate).
- Closed: the sprint capture's `origin[0]`, an ulp off on rows 237
  (55650: ours 1547.2949, 0x44c16970, retail 0x44c1696f) and 292 (58400:
  ours 0x44c07c4d, retail 0x44c07c4e), inside the first sprint. VERIFIED
  (`MOVES_TRACE=sprint:resync:237` and `:292`). The sprint's factor was
  never the cause: `Vec2Normalize` rooted a float where 1.7 keeps the
  root (section 6), so the flat forward and right came out an ulp long
  and the wish speed an ulp high, which tips the origin's rounding only
  where the accelerate's step is cut to the wish (a sprint's speed).
  VERIFIED (11.2's gdb log, every walk cmd). The same log found
  `PM_Friction`'s stores across the jump's friction call (section 10),
  the velocity after friction an ulp off on a landing walker. Both
  sprint captures now replay every row; vcod-server's `cod4_sprint_ab`
  lost its gap. VERIFIED (the gates).
- Closed: the ends take's gdb log left three walk cmds (54134, 54168,
  54250) where the slide's leftover velocity, about 0.01 a second in a
  corner (1419.125, -1240.875), read an ulp off in z after
  `PM_StepSlideMove`; the snap took it to 0 and every row matched.
  VERIFIED (the log). The leftover is the ground snap's clip after the
  step falls back to the plain slide. `PM_ClipVelocity` (0x8055fa4)
  keeps the dot but stores its magnitude: `fabs` at 0x8055fcd, `fstp
  DWORD [ebp-4]` at 0x8055fcf, then `fld` it back, `fmul` -0.001
  (0x820de90, float), `faddp` onto the dot and `fchs`. VERIFIED (the
  instructions). Ours kept `|dot|` unrounded; with it stored the 470
  walk cmds of the log all match, the three included. VERIFIED (the log
  replayed on `pmove::slide::clip_velocity`);
  `the_clip_stores_the_dots_magnitude_as_1_7_does` pins one of the clips.
- Closed: the walk's z one bit off on the terrain (24 rows), the sign of a
  zero vz after it (11), the mantle capture's walk-off z (7) and the frag
  replay's (4) were the triangle arm's capsule kernels; the steep step
  (rows 499 and 505..508 of the walk and the frag replay, onto and back
  off a 0.78 brush slope, where ours reverted to the plain slide) was the
  brush kernel. Both keep 1.7's float model now (cod4-collision.md 2,
  3). VERIFIED (the gate).
- Closed: the spectator's leftover at row 132, where ours read x
  1.2071e-10 and y 1.2676e-12 against retail's 7.1242e-11 and
  7.4807e-13, the spectator flying up under the lean key. VERIFIED (the
  gate). There `PM_SlideMove` creases what stopped it above with the
  velocity's own plane, whose direction is square to the flat velocity,
  so the dot is only rounding. INFERRED (the trace's velocities). 1.7
  inlines the crease at 0x805e758..0x805e81a: the cross product, its length
  (`fsqrt` at 0x805e79c), the reciprocal (0x805e8e6), the direction and
  both dots stay on the stack and only the clipped components are stored,
  the third-plane test (0.1 at 0x8209648) reading them unrounded.
  VERIFIED (the instructions). vcod rounded the cross product and the
  direction to floats; `slide::crease` keeps them and the row matches.
  VERIFIED (the gate).

## 14. Open

- `PM_StepSlideMove` (0x805e930) and `PM_SlideMove` (0x805e030) are read
  in section 5; the rest of pmove in the kept model is unread.
- Captures for the ladder, a prone body and the sighted walk. The
  ladder's kept values (section 7's last list) wait on its capture.
- The server's open items are section 15's last list.

## 15. The server: pmove in the think

`vcod-server --game cod4` runs `player_step` for every cmd as its packet
arrives (`game::cod4::level::Cod4Level::think`, `THINK` on arrival,
cod4-server-frame.md 2). What the server adds around the step:

- `ClientThink_real` holds the cmd's clock within [-1000, +200] ms of
  `level.time`, skips a cmd no newer than `commandTime`, writes `ps.speed`
  from `g_speed` before the move, and relinks the body after it
  (`SV_LinkEntity`). `SpectatorThink` flies a spectator that follows no
  one at `ps.speed` 400 where it may look freely
  (`G_ClientCanSpectateTeam(TEAM_NUM_TEAMS)`), else 0, with a zeroed
  `oldcmd`, and unlinks it. INFERRED.
- 1.7's `SpectatorThink` is `cod4_lnxded` 0x80a4e82. It copies
  `buttons` to `oldbuttons` (client +0x3088, +0x308c), takes the cmd's
  buttons (`sess.cmd` +0x2f94) and gathers the new presses at +0x3094.
  With no forced target (`forceSpectatorClient` +0x2f68 negative), free
  flight allowed (no 0x10 in the refusal mask at +0x3004) and a target
  followed (+0x3074 not negative), a change of 0x4 (melee) either way
  calls `StopFollowing` (0x80af24c). A fresh attack press (0x1) then
  calls `Cmd_FollowCycle_f(ent, 1)` (0x80aebee), else a fresh 0x800 (the
  sight) `Cmd_FollowCycle_f(ent, -1)`. VERIFIED (the instructions).
  `Cmd_FollowCycle_f` does nothing outside session state 2 (+0x2f64) or
  with a forced target. It steps `dir` from the followed slot (0 with
  none), wrapping at `sv_maxclients` (0x836f8a4), back to where it
  started, and takes the first slot whose archived info
  (`SV_GetArchivedClientInfo`, 0x81795e2) is on a team
  `G_ClientCanSpectateTeam` (0x80a479a) allows. VERIFIED (the
  instructions). `StopFollowing` sets the forced target, the killcam
  entity and the target to -1. A follower (`otherFlags` 2) is put 40
  behind and 10 over the followed eye along the view's forward and up
  (-40 at 0x8219944, 10 at 0x820aac8), an 8-unit capsule traced there
  under 0x810011 and stopped short, looking 15 lower (0x8215e54). It
  clears `eFlags` 0x300, the view lock (+0x598 0, +0x59c 1023),
  `pm_flags` 0x10010, `weapFlags` 0x40, `otherFlags` 2 and
  `fWeaponPosFrac`. VERIFIED (the instructions). vcod:
  `Cod4Level::spectator_buttons`, `stop_following`, `follow_cycle`,
  with "playing" standing in for the archived info. INFERRED. The live
  tests `cod4_live_spectator_*` (client `play::cod4`) fly, follow a bot
  and let go on ours at `scr_game_spectatetype` 2. On `war` at 1 the
  team menu's spectator watches no one: `setSpectatePermissions` refuses
  it every team. On `dm` at 1 it follows the first player. VERIFIED
  (`_spectating.gsc`, the tests on ours). Retail does the same: `cod4_lnxded`
  1.7, `war` on mp_crash at `scr_game_spectatetype 1`, an allies
  `cod4_probe` idling and two team-menu spectators, one pressing attack
  every 3 s (`--script follow`), one flying (`--script fly`): for 25 s
  both read `pm_type` 4 at the spectator spot (336, 60, 260) with their
  own `clientNum`, never moving nor following. VERIFIED live
  (a local spectator script).
- **`spectatorClient` (+0x3074)**, every write. VERIFIED (the
  instructions, all accesses at that offset in `cod4_lnxded`).

  | Where | Written |
  |---|---|
  | `ClientConnect` 0x80a84e3, `ClientSpawn` 0x80a7cee, `StopFollowing` 0x80af275 | -1 |
  | `ClientDisconnect` 0x80a7f86 | -1 for each connected client in session state 2 who follows the leaver, through `StopFollowing`, which takes the script's `spectatorclient` and `killcamentity` along (0x80af261, 0x80af26b) |
  | `SpectatorClientEndFrame` 0x80a4a5a | the script's `spectatorclient`, before the archive is asked: a killcam's target too |
  | `SpectatorClientEndFrame` 0x80a4b05 | -1, once the archive has nothing for that target |
  | `Cmd_FollowCycle_f` 0x80aecd6, the `follownext` and `followprev` commands 0x80b0eb7, 0x80b0f12 | the slot found |

  With the script's own target the copy's `otherFlags` lose 0x8 and 0x10
  (0x80a4c13). VERIFIED (the instructions). `player_die` sends
  `DeathmatchScoreboardMessage` to each connected client in session state 2
  whose +0x3074 is the victim, once the killed callback is started
  (0x80b1c7a..0x80b1cd5); the `kill` command dies through it too
  (0x80b0d0e). VERIFIED (the instructions). vcod: `RosterSlot::following`,
  `GameHost::player_die_walk`, `ScriptRuntime::followers_of`. INFERRED:
  vcod leaves `killcamentity`, which is read only beside a `spectatorclient`.
- `follownext` (0x80b0d22) and `followprev` (0x80b0dd5) in `ClientCommand`
  are `Cmd_FollowCycle_f`'s body with 1 and -1: nothing outside session
  state 2 or with a forced target, no reply. VERIFIED (the instructions).
  vcod: `Cod4Level::follow_next`.
- The trace is `SV_Trace`'s: the clip map, then each other client's body
  as a temp box model of `CONTENTS_BODY` (`r.mins`, `r.maxs` as its last
  move left them: 70, 50 or 30 high), then each solid brush entity's
  inline model in its own frame (`game::cod4::clip::Cod4Clip`). INFERRED.
  `CM_Trace` (0x811ce5c) sends the temp box model (0xfff, compared at
  0x811d21d) to its own arm at 0x811d29c, which culls on the box grown by
  a unit and builds the end spheres' centres at the sphere offset over and
  under the start and end. VERIFIED (the instructions). So a body is a
  capsule, as CoD2's (cod2-movement.md 20): the touch capture's walker, coming at the target about 26 to
  the side, stopped 15.4 short of its centre in y, on its round side,
  where a box would have stopped it 30.1 short. VERIFIED live. vcod clips a client with
  `movetrace::clip_body_kept`, 1.1d's capsule arithmetic; its plain-float
  twin gives the same rows. VERIFIED (the gate, 15.3). The arm picks its
  primitives off the trace's start z as 1.5b's dispatcher does
  (cod11-player-clip.md 2.5): a start above the body's top sphere centre
  tries that sphere alone and goes on to the cylinder only on a miss
  moving down, one below the bottom sphere the same upward, and the
  cylinder's miss tries the sphere the end reaches (0x811d484..0x811d49c,
  0x811d52b..0x811d573, 0x811db38..0x811dce4). VERIFIED (the
  instructions). 1.1d tries all three, so a point trace from above meets
  the cylinder 15 out where 1.7 meets the sphere deeper; vcod's
  `clip_body_kept` takes 1.7's dispatch over 1.1d's arithmetic. The
  script's bullet traces meet the capsule so, word for word
  (`cod4_trace_read_ab`, cod4-gsc.md 3.3). VERIFIED (the gate). The
  missiles go through the same `Cod4Clip`. INFERRED; no capture holds
  such a hit. mp_crash's script
  movers carry `solid` 0 (VERIFIED, the walk capture's entities); no
  capture walks into a brush entity yet.
- `SV_Trace`'s entity clip (0x817dcca) hands the running trace to the
  model's trace (call at 0x817de21) and names the entity, its hit type
  and its contents only when the fraction came back lower
  (0x817de2b..0x817de65). VERIFIED (the instructions). So an entity's
  start in solid with no nearer contact leaves the running fraction and
  the world's contact standing. INFERRED. vcod folds each body and brush
  entity in that way (`vcod_cod4::pmove::Tr::fold`), on the server
  (`Cod4Clip`) and in the client's prediction (`play::cod4_predict`).
- `ClientImpacts` (`cod4_lnxded` 0x80a501a) runs after the link, per cmd:
  for each entity in the touch list (pm+0x48 count, numbers from pm+0x4c)
  not listed earlier, with the script system up (0x815cfe0), `touch` on
  the client with the entity, then on the entity with the client (the
  `touch` const at 0x836f15a), then the entity's handler touch (handler
  row +0xc, table 0x826cee0) and the client's own. VERIFIED (the
  instructions). The rows with a touch are 1 and 3 (triggers, met through
  `G_TouchTriggers`), 7, 16, 17 and 18 (items, `0x8092a44`) and 22 (a
  vehicle's). VERIFIED (the table's bytes). A waiter wakes once a frame:
  the touch capture's gsc counted one `touch` a frame each way while the
  bodies pressed, through three cmds a frame. VERIFIED live. That each of
  the three met the body is INFERRED.
  vcod: `Cod4Level::after_think` hands the touch list to
  `GameHost::client_impacts` after `ClientEvents`, and the spawn's
  think does the same.
- `SetClientViewAngle` (0x80a77f6) keeps each axis's turns on the x87
  stack: the cmd's int angle times -360/65536 (0x820deb4) plus the view,
  times the float 1/360 (0x8209630); less the floor of that plus a half
  (`frndint` under a round-down control word), stored as a float; times
  360 (0x8209634), one store into `delta_angles` (ps+0x64). VERIFIED (the
  instructions). With `f32` steps vcod's spectator's delta came out a few
  ulps off, and the free flight's velocity drifted from its first stroke.
  VERIFIED (the gate, 15.3).
  Ahead of that a prone player (`pm_flags` 1) with no `eFlags` 0x300 has the
  angles held (0x80a795c..0x80a7b5a): the yaw within `bg_prone_yawcap` (dvar
  0x827af6c) of `proneDirection` (ps+0x58c), the pitch within 45 (0x820dec0,
  0x820dec8) of `proneTorsoPitch` (+0x594), each edge through
  `AngleNormalize360` or 180. VERIFIED (the instructions). vcod:
  `vcod_cod4::pmove::prone_view_angle`, in `setPlayerAngles` and `setviewpos`.
- `ClientSpawn` puts `commandTime` 100 ms back (0x80a7e5b) and runs
  `ClientEndFrame` (0x80a68b8) and `ClientThink_real` (0x80a5c1a) on the
  last cmd at `level.time` (0x80a7e50) before it returns. VERIFIED (the
  instructions). It sets `PMF_RESPAWNED`. INFERRED, not yet confirmed on
  1.7.
  The playerstate is the memset's, so `moveSpeedScaleMultiplier` and the
  weapon are still 0 and the think moves nothing whatever the cmd holds:
  the walk capture's walker held forward 127 into its spawn and its spawn
  frame reads velocity 0, the ground (1022) and `holdBreathScale`
  0.519216, a 66 ms and a 34 ms step of the breath's track from 0
  (VERIFIED live). After the cmd, `ClientEvents` shoots off its fire
  events (cod4-combat.md 3).
- `PM_UpdateHoldBreath`, inside `PM_Weapon` after the footsteps: the
  breath's timer runs down by the step's ms, the target is `(gasp_scale -
  1) * timer / (hold + gasp) + 1`, scaled toward 1 by `fWeaponPosFrac`,
  and `holdBreathScale` follows it through `DiffTrack` at
  `player_breath_gasp_lerp` (6) per second. INFERRED; the walk and fly captures' `holdBreathScale` match
  `cod4_moves_ab` on every row (VERIFIED, the gate). Holding the breath
  (the 0x2000 key on a scope) is the weapon half's (cod4-combat.md 2); no
  capture holds it.
- The breath's weapon def is the view weapon's: `PM_UpdateHoldBreath`
  tests `weapFlags` 2 (`PWF_USING_OFFHAND`) at `cod4_lnxded` 0x8062e42
  and indexes the def table (0x828d0c0) by `offHandIndex` (ps+0xe0) when
  it is set, by `weapon` (ps+0xe8, 0x8062f24) when not; the scope test
  then reads the def's +0x438 `overlayReticle` (0x8062eb9). VERIFIED
  (the disassembly). So a sighted scope with a grenade on the view model
  holds no breath; `pmove::tests`'
  `the_breath_reads_the_offhand_while_it_shows` pins it.
- `placeSpawnPoint`: the player's capsule swept 128 up under
  `MASK_PLAYERSOLID`, then 262144 down from where it stopped, each stop
  `Vec3Lerp(start, end, fraction)`. INFERRED
  (`GScr_PlaceSpawnPoint`). 1.7's own (0x80c56c6) runs the same three traces
  with the same box, mask and offsets (cod4-collision.md 5). VERIFIED
  (the disassembly). The walker's spot (-22, 1789, 252) lands at
  z 224.25427 (0x43604118), retail's. VERIFIED (the gate). Under the
  triangle arm's plain `f32` face fraction it landed at 224.2543
  (0x43604119) (cod4-collision.md 3).
- The snapshot leaves out every entity `hide` hid: it sets `EF_NODRAW`
  and every bit of `r.clientMask` (cod4-gsc.md 9.5). The four
  `com_bomb_objective_d` models `war` hides (105, 109, 120, 364) are in
  every 1.7 capture's baselines with `eFlags` 0x20 and in no snapshot of
  any of them. VERIFIED live.
- No PVS cull. The walker walked 40 s across mp_crash and the spectator,
  the shooter and the snapshot capture's spectator stood elsewhere: every
  one of the four captures sends the same eleven script models in every
  snapshot (77, 78, 79, 92, 93, 152, 153, 154, 212, 366, 367), plus the
  players and the frag. VERIFIED live. With one cluster row on every
  stock map (cod4-collision.md) the snapshot culls nothing by position.
  INFERRED. Ours sends every entity not hidden.
- A LAN client's next message is due the next frame; only a fragment
  waits on the rate (`SV_SendMessageToClient`, INFERRED). The
  loopback walker at `sv_maxRate` 5000 was sent its 359-byte spawn frame
  and its next snapshot 50 ms apart, where the rate would hold it 81 ms.
  VERIFIED live. vcod's LAN test is CoD2's (`engine::link::Lan::Cod2`,
  127/8 among them); 1.7's `Sys_IsLANAddress` is not read.
- A body's entity origin is `(int)` of the playerstate's, toward zero
  (`BG_PlayerToEntitySetTrajectory`, INFERRED): the spectator
  capture reads the walker at x -32 off -32.87, z 224 off 224.79. VERIFIED
  live. Its `movementDir` is the playerstate's (VERIFIED, the gate).

### 15.1 `cod4::wire_ab`'s walk

`cargo test -p vcod-server --lib -- cod4::wire_ab --nocapture` (`COD4_DIR`):
the three probes of section 13's walk capture join ours in process, and
from its spawn (47900) the walker sends the capture's own cmds, each
packet before the frame of the first retail snapshot whose `commandTime`
reaches it. Every retail snapshot to 87300 is compared with ours of the
same server time, word for word, and ours is never resynced:

| what | rows | exact | off only in the float model |
|---|---|---|---|
| the walker's playerstate (section 13's words, `holdBreathScale`, `eFlags`' pmove bits) and its teammate's origin and yaw | 789 | 789 | |
| the spectator's own playerstate (`commandTime` aside: its cmds are the probe's) | 789 | 789 | |
| the walker's body as the spectator is sent it | 789 | 789 | |

VERIFIED (the gate's output). The walker's run is `cod4_moves_ab`'s free
run, and like it matches on every row: the jumps, the crouch, the refused
prone, the eye, the ground, the breath and the step onto the 0.78 brush
slope at 70300. The gate's `WALK_GAPS` would count the rows a wrong word
takes; it is empty. Taking 1.7's trace set-up (cod4-collision.md 2) moved
the walker from 73 exact rows to 410; the triangle arm's capsule kernels
in 1.7's float model to 448 (z on the terrain, the zero vz's sign, the
spawn's drop); the brush kernel's to all 789 (the steep step, which the
walk never resynced from). VERIFIED (the gate).

### 15.2 Open

- The body's entity: `BG_PlayerToEntityProcessEvents` (`cod4_lnxded`
  0x8052b84..0x8052ca0) copies the playerstate's events since
  `oldEventSequence` (+0xd8), at most the last four and none when the
  sequence went back, each event and parm read as a byte, onto the
  entity's ring (`eventSequence` +0xa0 stepped as a byte), but the
  server-only ones (1.7's list at `cod4_lnxded` 0x820d954, file 0x1c5954:
  31, 20, 19) and the single-client ones (0x820d920, file 0x1c5920: 6, 7,
  8, 34, 13, 14, 32, 33, 34, 37, 42, 43), each list ended by -1, which
  take no slot. VERIFIED (the bytes and the instructions).
  vcod-server copies them at the end frame
  (`level::BodyEvents`), and the walk gate's body rings match retail on
  all 789 rows. VERIFIED (the gate). Its angles go out `(int)`, then through the
  writer's half-short rounding (section 8): the walk's body yaw and the
  idle teammate's match retail on all 789 rows (cod4-player-anims.md 8).
- The triggers' touch pass runs at the head of `G_RunFrame`
  (`Cod4Level::touch_triggers`); 1.7's `ClientThink_real` calls
  0x80d3762 after `ClientImpacts` (read and gated since 4d277fd7b, 15.3); 0x80d3762 has not been read. The weapon
  half and the shots are cod4-combat.md's.
- No capture walks into a brush entity or a script model.
- The client's prediction (`play::cod4_predict`) clips another player
  as the same capsule, from bounds a unit inside the server's, as
  `iw3mp.exe` 1.7 does (cod4-client-view.md 5.1).

### 15.3 The touch and free flight capture

`cod4::capture_ab::cod4_touch_and_flight_ab` (fixtures
`play-1.7-touch-{target,walker,flyer}.txt`, the gsc
`crates/cod4/tests/fixtures/gsc/touch_pass`): `cod4_lnxded` 1.7 in
cod4-handshake.md 7's namespace, `+set g_gametype war +set sv_pure 0 +set
scr_game_spectatetype 2 +set fs_game mods/vcodtouch +devmap mp_crash`, the
gsc in the mod's iwd. 35 s on, `target` (allies, `--goto "207 2291 296"
--script idle`), a second later `walker` (axis, `--goto "207 2211 296"
--script push --face 90`) and a second after that `flyer` (`--team
spectator --script fly`). The walker walks into the target, strafes along
it, backs off and walks in again 26 to the side; the gsc prints, each
frame, how many `touch` notifies each player got and from whom. Ours
replays the three on retail's clock, seed and packet order and compares
every playerstate word, every entity and the printed lines, all three
clients, from the last spawn. VERIFIED (the gate):

- Every printed line matches retail's, time and count (one a frame each
  way while the bodies press), and the walker's path, the second stop on
  the target's round side included.
- The flyer's playerstate matches every row; its turn's `velocity[1]`,
  a few ulps off in 4 rows, was section 13.2's spectator gap.
- The walker's spawn `delta_angles[1]` (9.00879, the spot's 124 less the
  last cmd's 114.99390) and its body's yaw match retail's. The 180 the
  gate once read there, from the spawn to the `setviewpos`, was the
  replayed probe's pre-spawn view, not the server (cod4-combat.md 15).
- Before the capture ours had no `ClientImpacts` (no line printed), clipped
  bodies as boxes (the second stop 15 short of retail's) and rounded
  `SetClientViewAngle` in `f32` (the flyer off from its first stroke).

## 16. The weapon half

`pmove::weapon` (`PM_AdjustAimSpreadScale`, `PM_UpdateAimDownSightFlag`,
`PM_Weapon` with the offhand and the melee) and `pmove::anim` (the anim
script) are cod4-combat.md 1, 2 and 10 and cod4-player-anims.md 7.
`Mantle_IsWeaponInactive` is called at both of `PM_Weapon`'s places: the
weapon goes away quick during a mantle and the next change after one is
quick (cod4-combat.md 2); the `mantle` rows replay armed. The night
vision press flips `weapFlags` 0x40 in `PM_Weapon` and in the gunner arm;
1.7 MP runs no weapon state 25 or 26 (cod4-combat.md 10.2.3.1).

## 17. The mantle

`vcod_cod4::pmove::mantle` ports 1.7's mantle. The functions carry no
symbols; each is named by its debug strings (`Mantle_DebugPrint`'s
lines are compiled in: "Mantle available!" 0x820a5ac, "====== Mantle
Debug ======" 0x820a5be, "Mantle Failed: Forward movement is blocked"
0x820a808 and the rest) and by the structure around them. INFERRED.

| function | `cod4_lnxded` |
|---|---|
| `Mantle_RegisterDvars` | 0x8050e70 |
| `Mantle_CreateAnims` | 0x8050fa4 |
| `Mantle_ClearHint` / `Mantle_IsWeaponInactive` | 0x8050d80 / 0x8050d90 |
| `Mantle_CapView` | 0x8050dc6 |
| `Mantle_GetAnimDelta` | 0x80513a6 |
| `Mantle_Move` | 0x80514f2 |
| `Mantle_CheckLedge` (with `Mantle_CalcEndPos`, `Mantle_Start` and `Mantle_FindTransition` inlined) | 0x8051768 |
| `Mantle_Check` (with `Mantle_FindMantleSurface` inlined) | 0x8051f7a |
| `XAnim_CalcDeltaForTime` / `XAnimGetAbsDelta` / `XAnimGetLengthMsec` | 0x81b0930 / 0x81b5e50 / 0x81b726c |

`Mantle_CreateAnims` has one caller, at 0x80b5834 inside the function that
prints `gamename: %s` and `gamedate: %s` (0x821a306, 0x821a314) and seeds
`srand` (0x80b56ee): `G_InitGame`, so the clips are read off each level's
zones as it loads. VERIFIED (the call and the strings); the name INFERRED.
vcod reads them per level too: `pmove::mantle::install` from
`Cod4World::from_assets` and the server's `Cod4Zones::from_zones`, each
holding its own set in `Rules::mantle_anims`.

### 17.1 What differs from CoD2's

1.7's is CoD2's (cod2-movement.md 9) but for these, each labelled on
its own:

- The dvars are registered with flags 0x180 (CoD2 0x1180); the defaults
  are section 12's. VERIFIED (`tools/re/cod4_dvars.py`).
- Every box is the player's 15 (rodata 0x820e030), not `maxs.x`: the
  surface probe sweeps (-r, -r, 0)..(r, r, 70) (0x820e02c, 0x820e038)
  from `15 - r` behind the origin to `mantle_check_range + 15 - r` ahead
  under `CONTENTS_MANTLE` 0x1000000; the ledge box is 15 wide and 30
  tall, then 50. The constants are VERIFIED (the rodata). The sweeps'
  shape is INFERRED, not yet confirmed on 1.7 instruction by
  instruction.
- The ledge's floor must be the trace's walkable flag (CoD2 compares its
  normal with 0.7). INFERRED, not yet confirmed on 1.7.
- The traces are `PM_trace` (0x8055f10, the handler's trace, the
  client's number passed, `pm->tracemask`). INFERRED (the calls). Each
  ledge trace loads `pm->tracemask` (pm+0x44) when it runs (0x805181d,
  0x805189c, 0x80519eb), and `PM_GroundTrace`, run just before
  `Mantle_Check` (0x805d226, then the call at 0x805bffc), drops
  `CONTENTS_BODY` from it when its trace starts in a body (0x805b0c8),
  so on such a frame the ledge and fit tests pass through bodies.
  VERIFIED (the instructions).
- The binoculars' weapon states no longer refuse a mantle; dead
  (`pm_type` 7 or more), mantling and crouched or prone (`eFlags` 0xc)
  still do. INFERRED, not yet confirmed on 1.7.
- The mantle's `eFlags` bit is 0x8000 (CoD2 0x4000). INFERRED, not yet
  confirmed on 1.7.
- `Mantle_Check` clears the `mantleState.flags` bit 0x10 first, and
  `Mantle_Move` sets it on the frame the mantle ends. INFERRED, not yet
  confirmed on 1.7.
- `Mantle_Start` writes `pmove_t` 0xf0 (the mantle started), 0xf4..0x100
  (`mantleEndPos`) and 0x100 (`mantleDuration`); `Mantle_Move` clears
  0xf0 at the end. INFERRED, not yet confirmed on 1.7.
- `Mantle_CapView` adds the wrapped difference to the float
  `delta_angles[1]` unrounded (`fadds`/`fstps` on ps +0x68,
  0x8050e33..0x8050e36); CoD2 adds truncated shorts (cod2-movement.md 9).
  VERIFIED (the instructions).

The playerstate's `mantleState` is at 0x5e0 (yaw, timer, transIndex,
flags), the four `mantleState.*` netfields. VERIFIED (the netfield
table's offsets, `net::fields`). The default arm of `PmoveSingle` (0x805bd14)
runs, off a mantle, the sight flag (0x8061c52), the sprint (0x80570ae),
the walking flag (inlined), `PM_CheckDuck` (0x80588c6) and
`PM_GroundTrace` (0x805ae58), then `Mantle_Check` (0x805bffc) either
way; with `pm_flags` 4 set it clears the ladder, sets the ground to
1023, clears `pml.walking` and `groundPlane`, runs the sight flag, the
sprint, the walking flag and `PM_CheckDuck` again, then `Mantle_Move`
(0x805c0ae) and `PM_Weapon` (0x8062df0), and returns. INFERRED (the
calls' order and branches). `Mantle_ClearHint` runs every frame after
the view (0x805bf50); `PM_UpdateViewAngles` (0x80573fa) calls
`Mantle_CapView` instead of the ladder, prone and lean steps while
`pm_flags` 4 is set. INFERRED (the branches).

### 17.2 The arithmetic

1.7 keeps the x87 locals here as in section 1. VERIFIED (the
disassembly):

- `Mantle_Move`: each axis' step `d1 - d0` is stored with `fsts` and the
  sum `step + origin` takes the kept difference; the velocity is the
  stored step times `1 / (0.001 * dt)`, the scale kept.
- `Mantle_GetAnimDelta`: the fraction is `fild t / fidivr len` stored to a
  float; the two clips' offsets are summed and stored.
- `VectorAngleMultiply` (0x819558e): `yaw * pi / 180` (the double at
  0x820a288) stored, `sinf` stored, `cosf` kept as returned, each new
  axis summed on the stack.
- `Mantle_FindTransition`: the rise `ledge.z - start.z` kept, each row's
  distance from it stored, the first row on a tie (`fucomi`, `ja`).
- `XAnim_CalcDeltaForTime`, under 256 frames: the frame position `t *
  numframes` kept, its whole part `(int)` of the stored float; the key
  pair around it found in the frame indices; the fraction `(pos - k0) /
  (k1 - k0)` kept; each quantized axis lerped by it and stored; then
  `size * lerp + mins`, the product kept. At `t == 1` the last key is
  scaled the same way, and a one-key track is its `frame0`.
- `XAnimGetLengthMsec`: `numframes / framerate * 1000` kept, stored,
  truncated (`cvttss2si`).
- `Mantle_CapView` calls the out-of-line `AngleDelta` (0x8190590) and
  `AngleNormalize360` (0x8190540), which multiply by the float 1/360
  (0x8209630), keep the turns and return on the stack; `floor` is
  `frndint` under the round-down control word.

`assets::model::DeltaPart` keeps the quantized track (`trans_quant`,
`trans_mins`, `trans_size`) for the lerp in that order.

### 17.3 The A/B

`play-1.7-mantle.txt` (its recipe in its header): a probe teleported by
`setviewpos` to the -x face of mp_crash's low wall at x -16..36, y -1376
(brush 2242, `MANTLE_OVER`, found by `cargo run -p vcod-cod4 --example
cod4_mantle_spots` at commit `e4203eef5`) faces +x, walks into it and
taps jump, swinging its view 120 left over the mantle and back; then
faces -x and vaults back; then leans. Each mantle is row 4 (up 39, over
mid), flags 5 (over and stand), 900 ms: `mantleState.timer` reads 16
(the second time 32) on the first snapshot and 900 on the last, `eFlags`
0x8002 through it, `EV_PUTAWAY_WEAPON` at the start,
`EV_STANCE_FORCE_STAND` at the end. VERIFIED live. `cod4_moves_ab`
replays it from the first snapshot after the teleport landed (47100):
every mantle row's origin, velocity and `mantleState` words are exact,
and the client's prediction of it corrects at most 0.0005 units
(`mantle_capture_predicts_without_a_correction`). VERIFIED (the gates).

GAPS:

- The yaw cap, closed: on the 11 rows where `Mantle_CapView` pushed
  `delta_angles[1]` (a negative yaw), ours went out one short under
  retail's, and a constant 0.0031..0.0067 degrees added to the push made
  all 11 exact. That was the wire's half-short rounding (section 8), not
  the cap: compared as the writer sends them, every mantle row's
  `delta_angles` is exact, and the 19 and 6 rows of the origin's x and
  y the gate listed went with it, the free run starting from the fitted
  float. VERIFIED (the gate).
- The walk off over the terrain, a bit of the origin's height (7 cells),
  closed: the triangle arm's capsule kernels in 1.7's float model
  (section 13.2). VERIFIED (the gate).

### 17.4 The blockage

`G_AddPlayerMantleBlockage` is inlined in `ClientThink_real` after a
pmove whose `mantleStarted` is set (`cod4_lnxded` 0x80a6537..0x80a6618):
`G_Spawn` (0x80cbbe8), `parent` and `r.ownerNum` the client (0x808af6e
twice), `r.contents` and `clipmask` 0x10000 (ent+0x120, +0x190),
`r.svFlags` 0x21 (+0xf6), `eType` 5, `ET_INVISIBLE` (+0x4), handler 0x15
(+0x16e), `r.mins` and `r.maxs` the client's (+0x108, +0x114),
`G_SetOrigin` at `mantleEndPos`, `SV_LinkEntity`, and `nextthink` the
level time plus `mantleDuration` plus `g_mantleBlockTimeBuffer`'s integer
(0x84bc2c0). VERIFIED (the disassembly). The dvar is an int, 500, 0 to
60000, flags 0x80. VERIFIED (`tools/re/cod4_dvars.py`). The client's box
is the one the last cmd left: `ClientThink_real` copies `pm.mins` into
it after the blockage. INFERRED. The handler's think frees the
entity (`ENT_HANDLER_PLAYER_BLOCK`). INFERRED.

No capture replays a second player against a mantle.

A corpse's sweep meets it too, its own player's as well: the mask 0x10001 has
its contents and a clone passes no owner (cod4-combat.md 5.2). So on 1.7 a body
made in it hangs in the air, `pos.trType` 5 from the same spot every frame, and
falls once the blockage goes. VERIFIED live (a throwaway capture on mp_crash: a
script that clones the player at the end of two mantles, 80.4 and 72.9 up over a
floor of 64.1, both down 500 ms after the mantle's end). vcod leaves that glitch
out: a corpse falls past the blockage at once.

### 17.5 The anims

- `Mantle_Move` calls `BG_AnimScriptAnimation` (0x80502ea) every frame
  after the two `Mantle_GetAnimDelta` calls (0x80515ef) with state 0, the
  movetype `s_mantleTrans`' up clip slot plus 0x15, or its over clip's
  (0x820aa24) when the up clip's length is under the timer, and force 1.
  `PM_Footsteps`' calls pass force 0 (0x805a570 and the rest). VERIFIED
  (the instructions). Slot plus 21 lands on `MANTLE_UP_57` ..
  `MANTLE_OVER_LOW`: `animMoveTypesStr` (0x826a8e0, 8-byte entries) has
  `MANTLE_ROOT` at 21. VERIFIED (the table). The stock script's blocks
  play `both mp_mantle_up_57` .. `33` and `over_high`/`over_mid`, `legs`
  for `up_27`, `up_21` and `over_low`, one command each. VERIFIED (the
  `common_mp` rawfile).
- At the end, after `pm_flags` 4 and `mantleStarted` clear and before
  the stand test, a mantle with `mantleState.flags` 1 runs
  `BG_AnimScriptEvent` (0x8050194) with event 3, not continuing, forced
  (0x8051716). Event 3 is `JUMP` (`animEventTypesStr`, 0x826aa40).
  VERIFIED (the instructions, the table).
- The capture's up clip shows as `legsAnim` 0x23d (61 with the toggle), the
  over clip 57, then the jump's 0x29b (155, `pb_standjump_takeoff`) with
  `torsoAnim` 0x200 and both timers 39, then the land's 154. VERIFIED (the
  capture). It is the mantler's own playerstate; the body others are sent
  copies these words (cod4-combat.md 11). No capture of a second client
  watching a mantle yet.

### 17.6 The sampler

`Mantle_GetAnimDelta` and what it calls, in `cod4_lnxded` 1.7, each item
with its stores:

- `Mantle_GetAnimDelta` (0x80513a6) takes the up clip's length
  (`XAnimGetLengthMsec`, the call at 0x80513d1) and the over clip's when
  `mantleState.flags` has bit 1 (0x80513df, 0x80514c9..0x80514e9), else
  0. A timer at or under the up length (0x80513e9) passes `t / len`,
  `fild` and `fidivr` of the two ints, stored to a float
  (0x80513ee..0x80513f8), to `XAnimGetAbsDelta` (0x81b5e50, the call at
  0x8051422) with the output vector. Past it, the up clip at 1.0 goes to
  a local (0x805143d..0x805146e) and `(t - up) / over` the same way to the
  output (0x8051473..0x80514a6); each axis is then the output's float plus
  the local's, stored (0x80514ab..0x80514c1). `VectorAngleMultiply`
  (0x819558e) turns the output by `mantleState.yaw` (0x8051427..
  0x8051430). VERIFIED (the instructions).
- Both quotients are ints under 2^24 and the sum is two floats: one such
  division or sum rounded at 53 bits and then at 24 gives the float the
  64-bit one does (53 >= 2 * 24 + 2), so `vcod_common::mantle`'s `f64`
  quotient and `add` are 1.7's. INFERRED (the arithmetic).
- `XAnimGetAbsDelta` (0x81b5e50) gives the yaw (0, 1) and a zero
  translation when the clip's `XAnim_s` entry has a nonzero first word
  (its child count, INFERRED) or its parts' byte +0x11 (`delta`, the
  zone's `XAnimParts` +0x11) is 0 (0x81b5e6a..0x81b5e93). Otherwise it
  calls `XAnim_CalcDeltaForTime` (0x81b0930, the call at 0x81b5ec3) with
  the fraction as passed, sums the yaw shorts times the float 0x38000100
  (1/32767, at 0x823ba10) and the stored translation into locals cleared
  by `fldz` (0x81b5e94..0x81b5f0c), and stores the translation out
  (0x81b5f4e..0x81b5f53). Adding the stored offset to +0 turns a -0 into
  +0 and leaves every other float. VERIFIED (the instructions).
- `XAnim_CalcDeltaForTime`'s translation adds one store to 17.2's
  reading: under 256 frames each quantized axis' `b - a` is stored to a
  float (0x81b0e0d..0x81b0e57) before `a + (b - a) frac` is summed and
  stored (0x81b0e5d..0x81b0e97); the difference of two keys under 2^16
  is exact in a float. The keys are bytes when the track's byte +0x2 is
  set (0x81b0d3f, 0x81b0a43), shorts otherwise (0x81b13b4, 0x81b0af7).
  The key search starts at `(int)` of the stored `t * count`
  (0x81b0bf3..0x81b0c25). VERIFIED (the instructions).
- `XAnimGetLengthMsec` (0x81b726c): `fild` of `numframes`, `fdiv` by
  `framerate`, `fmul` by the float 1000 (0x8209664), stored,
  `cvttss2si`. VERIFIED (the instructions).
- The mantle clips run 233 ms (`player_mantle_over_low`) to 833
  (`mp_mantle_up_57`).
- No stock clip runs the 256-frames-or-more key path. In `common_mp` and
  every `mp_*` zone the clips of 256 frames or more with a root part are
  nine looping stand, crouch and prone idles and aims (`pb_stand_alert`
  529 frames, `pb_prone_hold` 407, `pb_crouch_alert_rpg` 390,
  `pb_prone_aim` 313, `pb_prone_aim_pistol` 297, `pb_crouch_ads_pistol`
  and `pb_crouch_alert_pistol` 295, `pb_crouch_ads` and `pb_crouch_alert`
  285), each with no translation and no yaw track, which leave at the
  null-track exits (0x81b09f8, 0x81b0a22). The longest mantle clip is 25
  frames. VERIFIED (the zones). The looping clips with a keyed root are
  walks, runs, crawls, stumbles, turns, `pb_laststand_idle`, the MG
  gunner's fire loops and `bh_rotors`; none is a death anim. VERIFIED
  (the zones). A corpse runs the looping wrap (0x81b5a29) only when its
  legs anim is one of them, which no stock death does. INFERRED.

## 18. The lean

`PM_UpdateLean` is section 8's. The mantle capture leans left from
55600 and right from 57100 in the open: `leanf` steps out by `msec / 350
* 0.5` to -0.5 and back by `msec / 280 * 0.5`, and every lean row of it
replays exactly. VERIFIED (the gate). No capture leans into a wall yet,
so the box that holds a lean off one has no retail gate; `stance::tests`
pins the model's on a box world. The client's eye
(cod4-client-view.md 7) leans as 1.7's does.

## 19. The melee charge

A melee key press whose cmd carries `meleeChargeDist` lunges the body at
a target in reach. `vcod_cod4::pmove::charge` runs it on the server and in
the client's prediction.

- The start. `PM_MeleeChargeStart` (`cod4_lnxded` 0x80561e6) runs on the
  swing's press, from `PM_Weapon_CheckForMelee`'s arm (the call at
  0x8063465): a cmd distance of 0 clears the charge; any other sets
  `pm_flags` 0x20000 and copies the cmd's yaw (`ps` +0x5f0, float) and
  distance (+0x5f4) with the timer (+0x5f8) at 0. VERIFIED (the stores).
- The swing. `PM_Weapon_MeleeInit` (inlined at 0x806346a) takes the charge
  swing when the flag is set and the weapon has a charge anim
  (`meleeChargeAnim`, +0x70, non-empty) and `meleeChargeTime` (+0x384) above
  0: `weaponTime` = `meleeChargeTime`, `weaponDelay` = `meleeChargeDelay`
  (+0x364), weapon anim 9, and on a knife model the anim script event
  0x13 (`KNIFE_MELEE_CHARGE`). Otherwise `meleeTime`, `meleeDelay`,
  anim 8, and `knife_melee` or `meleeattack`. VERIFIED (the branches).
  The stock rifles in `common_mp` carry `viewmodel_M4m203_knife_melee_2`,
  charge delay 159 and time 1159 against the plain swing's 129 and 800.
  VERIFIED (the zone).
- The update. Inlined in `PmoveSingle` after `Mantle_ClearHint`
  (0x805bf55): the charge runs only for `pm_type` 0, `eFlags` & 0x300
  clear (no turret) and `pm_flags` & 0xc clear (not mantling, not on a
  ladder); anything else clears it. On its first frame (timer 0) the flat
  velocity becomes `sqrt(2 * dist * player_meleeChargeFriction)` along
  `YawVectors2D(yaw)` (0x81955e4: `sinf`/`cosf` of the yaw times the
  double `pi / 180` stored to a float) and the timer `(int)(float)(v /
  friction * 1000)`; the inline `fsqrt` keeps its extended result
  (0x805d471). Each frame takes its msec off; at 0 or below the charge
  clears. VERIFIED (0x805c2ef..0x805c354, 0x805d442..0x805d4bd).
- The friction. `PM_Friction` under the flag drops `friction * frametime`
  whatever the ground (0x8056fb8..0x8056fcb), so the lunge stops in
  `dist` units, in `v / friction` seconds. VERIFIED. The flag also forces
  `forwardmove` 127 (section 3).
- `player_meleeChargeFriction`: 1200, 1..5000, cheat (0x8054f1d stores
  the dvar; `cod4_dvars.py`). VERIFIED.

The client's pick (`iw3mp.exe` 0x402b60,
called from the aim assist's mouse step 0x402c50, which `CL_MouseMove`
calls at 0x463821 and whose outputs it stores into the cmd's yaw and
distance at 0x46382e..0x463845): with the melee key (0x4) down and not
prone, the first screen target within `aim_automelee_range` whose box
meets the middle region; at or past `player_meleeRange` squared
(0x402bc6..0x402bef) the cmd gets the yaw from the view origin to the
target's aim point (`vectoyaw`, 0x55fa70) and the distance truncated
(`fistp` under a 0xc00 control word, 0x402c1d..0x402c3e). VERIFIED (the
compares and stores). The dvars' defaults: `aim_automelee_range` 128
(0x401c63), `aim_automelee_region_width` 320 and `..height` 240 out of
640 by 480 (0x401b9f, 0x401c01), `player_meleeRange` 64 (0x40b801),
`aim_target_sentient_radius` 10 (0x4033b3). VERIFIED. What the target
lists hold is INFERRED: enemies (anyone without teams) whose `j_head` the
eye sees under mask 0x803003, at most the sentient radius behind the
view's plane, sorted nearest first; their boxes (the radius round,
origin to `j_helmet`) projected and sorted by the box centre's distance
from the crosshair; the aim point `j_spine4`; the distance the origin's
from the predicted origin, squared. `charge::client_pick` is that. vcod's
client feeds it the newest snapshot's players with the stance's bind
heights for `j_head` and `j_helmet` and the origin for `j_spine4`
(`play::cod4::cmd::melee_charge`), at `cg_fov` 65 on 4:3, the world alone in
the sight trace and no smoke test (`FX_GetClientVisibility`). INFERRED:
no capture of `iw3mp.exe`'s own cmds measures the pick.

The A/B. `play-1.7-lunge.txt` is the attacker of a retail run (recipe in
its header): teleported 100 units south of a standing probe, it presses
the melee key with the pick's yaw 90 and distance 100 in the cmd. The
first snapshot after the press reads `pm_flags` 0x20000, weapon state 12,
`weapAnim` 0x209 (anim 9), `weaponDelay` 159, `weaponTime` 1159 and the
charge yaw and distance with the timer still 0 (the update runs before
`PM_Weapon` in the frame); the next 430 units/s along +y (489.9 less one
50 ms frame of friction) and the timer 358; the charge clears at 52700,
the swing having killed the target at 52450, the attacker 133 units on.
VERIFIED live. `cod4_moves_ab`'s `lunge` row replays it armed: 74
snapshots from 51250, every row exact free and resynced (largest origin
error 0.000), with the server's writes on the hit's row: `EV_MELEE_BLOOD`
on the attacker and the ammo off the victim's dropped rifle
(cod4-combat.md 10.4.1, 6.2). VERIFIED (the gate). vcod-server and the client's
prediction run the same module: `cod4_live_the_melee_key_lunges_at_a_bot_in_reach`
lunges at a bot 100 units off through the client's own pick and lands
where the server put it. VERIFIED (the gate).


## 20. Retail 1.7 facts read for the bots

### 20.1 The wire carries each move key's sign only

1.7's wire carries only each move key's sign (`move_mask`, `cod4_lnxded` 0x8139601). A key mix off the view therefore runs 45 degrees from it whatever the mix, where CoD1's and CoD2's wires carry the ratio. INFERRED (the code and a trace).

### 20.2 A body at rest in the air holds on retail

I ran retail 1.7's `cod4_lnxded` on loopback inside `unshare -rn`, with a probe gametype that adds one test client. Under gdb, a breakpoint at 0x80bd227 reads each `logPrint` line, and a breakpoint at 0x8175460 rewrites the test client's cmd before `ClientThink`. The cmd pointer is at esp+4 and the client number is in ebx. The script's `PROBE keys` lines set the buttons (+4), clear the angles (+8) and set the forward and right moves (+0x16, +0x17). Its `PROBE place` lines write the origin and zero the velocity at the client's playerstate: the pointer at 0x836f6c0, plus 0x3184 a client, origin +0x1c, velocity +0x28. VERIFIED (the run: the script reads back the origin it placed). That the pointer is the level's client array is INFERRED. The `PROBE place` line can carry the origin as f32 bits, and the breakpoint at 0x8175460 can log the playerstate before each `ClientThink`: origin bits, velocity, `pm_flags` (+0xc) and `groundEntityNum` (+0x70).

On mp_citystreets, a body placed exactly at (-1763.08, -905.72, 22.0177), off the ground, stays for 20 frames under forward at yaw 63, 90, 215 and 243, and for 10 frames with no keys. Placed 0.0126 higher at (-1763.07, -905.713, 22.0303), forward at yaw 63 slides it out along the crease to (-1757.22, -894.22, 22.03) in 20 frames. VERIFIED (the run). `vcod_cod4::pmove` from the same starts gives the same results to about four digits. VERIFIED (the run on both).

At another spot on `war`'s curb, with no keys and with forward at the 16 yaws 0 to 337.5 in steps of 22.5, the body keeps the bits it was placed at, with `groundEntityNum` 1023 and velocity 0. The exception is yaw 22.5, which slides it to (4735.9331, 612.7286, -3.6815) and holds it there. Jump with no move key at yaws 90, 112.5, 135 and 157.5 starts a mantle (`pm_flags` 4) that ends at (4730.7568, 636.6302, 20.7971) after 8 frames, on the face's top. At the other 12 yaws it stays. VERIFIED (the run). The vcod pmove over the clip map gives every one of those ends to the bit with the mantle clips installed. VERIFIED (`curb_pin::citystreets_curb_pin_holds_and_mantles_as_retail`).

### 20.3 The ladder's press

The climb's airborne press into the face along `vLadderVec` (`PRESS`, -50, `pmladder::ladder_move`) has its immediate at 0x820aad8. VERIFIED (the instruction).

### 20.4 The mantle's fit test misses a body the ground trace started in

`Mantle_CheckLedge`'s traces read `pm->tracemask` (pm+0x44) afresh each time (0x805181d, 0x805189c, the crouch fit at 0x80519eb before "Mantle Failed: Player can't fit crouched on ledge" 0x820a878). `PM_GroundTrace` (0x805ae58), which runs just before `Mantle_Check` (0x805d226, `jmp` to the call at 0x805bffc), clears `CONTENTS_BODY` there when its trace starts in a body (`and [pm+0x44], 0xfdffffff` at 0x805b0c8, 0x805b5cc, 0x805b686, 0x805b74f, after adding the body to the touch list). VERIFIED (the instructions). A climber whose box reaches into a teammate's on the ledge starts the ground trace in him, so the fit test no longer sees him and 1.7 offers the climb. INFERRED (the boxes' overlap). Where the boxes do not meet, the fit test sees the body and 1.7 refuses. INFERRED (the same code). `Pmove::trace_box` does the same (17.1).

## 21. The server's movers

`G_RunEntity` (0x80b600a) runs an entity once a frame, its link parent (+0x218)
first, and sends it on by `eType`: 4 to 0x809727e, 3 to `G_GeneralLink`
(0x80cbab2) with a link record, else to `G_RunItem` (0x80908bc), 2 to
0x80ba120, 6, 10 and 13 to `G_RunMover` (0x8099e9e), a client to `G_RunClient`
(0x80a66d6). VERIFIED (the instructions, 0x80b602b..0x80b61d7). `G_RunMover`
runs `G_GeneralLink` for a linked mover, else `G_MoverTeam` (0x809940c) when
either `trType` is not 0, then the think. VERIFIED (the instructions,
0x8099ea8..0x8099ee5). The function names are INFERRED, here and below.

`G_MoverTeam` moves the one entity and holds the push inlined;
`G_TryPushingEntity` is 0x8098c7c, the position test 0x8098bba. The rule is
CoD2's (cod2-movement.md 23): capsule traces (`G_TraceCapsule`, 0x80b408a) for
the candidate and the spots, mask 0x811 without a `clipmask`, a blocked push
that tries the whole list, links everybody again and then undoes the pushes.
VERIFIED (the instructions, 0x8099096..0x8099d3f); that CoD2's is the same is
INFERRED. What 1.7 has of its own, each VERIFIED (the instructions at the
addresses given):

- A `pos.trType` of 8 to 11 returns at once (0x809941b..0x8099435).
- The area query's mask is 0x6000180 (0x809968f), so a body with contents
  0x4000000 is listed too. With a `clipmask` it names no pusher (0x8099e72)
  and its spot is never refused (0x809909e): it rides only what is its ground.
  That is a corpse (contents 0x4000000, `clipmask` 0x10001): it moves by the
  mover's step untested, keeps that ground and its angles, and blocks nothing
  (0x8098fca, 0x80990ab..0x8099116).
- `eType` 1, 3 and 4 are kept, and any other with the byte at +0x16a
  (0x809977a..0x809978e), which `clonePlayer` sets on a corpse (0x80ad038).
- An `eType` 3 or 4 that fits nowhere is linked again and blocks nothing
  (0x80999c7..0x80999d0).
- An `eType` 4's traces pass its owner, `r.ownerNum - 1`, or 1023
  (0x8098c41, 0x809985f). It takes the mover's turn onto `r.currentAngles`
  and `apos.trBase` (0x80992a7..0x80992ed), and the vector at +0x1c0 turns
  with it (0x8099045..0x809909c). The undo puts that vector back and not the
  angles (0x8099b2c..0x8099b50).
- `amove[1]` goes onto `delta_angles[1]` in degrees (0x8099015); the undo takes
  it off (0x8099b09).
- A blocked mover's two `trTime`s move by `level.time - level.previousTime`
  (0x8099cd8..0x8099cf4).
- A mover of `eType` 6 with a model takes the model's bounds into its box
  (0x8099d7b..0x8099e20), the union of its collision surfaces' (0x80cac52,
  0x81c7676): 21.4.
- No handler of a script mover (rows 5, 6 and 20 of 0x826cee0, by the byte at
  +0x16e) has a `blocked` (word 2). The 99999 `MOD_CRUSH` needs a `trType` 4
  (0x80999d9), and the binary names no `func_bobbing` or `func_pendulum`
  (`strings`). A script's `vibrate` reaches it (cod4-gsc.md 9.5.1).

**A verb on a moving mover.** `moveTo`, the axis moves, `rotateTo` and the axis
rotates hand the setup (0x809a3c0) a copy of `r.currentOrigin` or
`r.currentAngles` on the stack (0x809b6b1, 0x809ab30, 0x809a9dc, 0x809b804),
where 1.1's, 1.5's, UO's and CoD2's (0x81193f9, 0x8119531) hand it the field. The
setup evaluates the old trajectory into the copy, so the entity is linked where it
was and the next push makes the whole step. `rotateVelocity` (0x809b178) still
writes `r.currentAngles` (0x809b22a, 0x809b4d4), and `moveGravity` evaluates its
arc at its start. VERIFIED (the instructions). vcod: `Movers::verbs_copy`.

`Reached_ScriptMover` (0x809ac0e) leaves a finished turn's pitch and roll at
`(x - floor(x + 0.5)) * 360` of the turns, its yaw through 0x8190540, with no
short grid (0x809acc3..0x809ad63): a pitch of 4 stays 4, where 1.1's reads
3.999. VERIFIED (the instructions, the capture). Trap: a leftover of the short
grid turns every later push of that mover.

`BG_EvaluateTrajectory` (0x80536ba) keeps `dt` on the x87 stack on a line and
an arc (0x80536f5..0x8053738, 0x805375a..0x8053799) and stores it on a ramp
(0x80537f8..0x8053802, 0x8053878). VERIFIED (the instructions). Ours stores it
on all: `cod4_movers_ab` names the two snapshots where that shows, an ulp of a
lift's height.

### 21.1 A turned brush model's clip

`CM_TransformedBoxTrace` (0x811e3c2) takes the box's centre off the box, adds
it to the start and the end, subtracts the entity's origin and, on a turned
model (0x811e1e6), turns the two points into its frame. The half box and the
capsule stay upright there. VERIFIED (the instructions). So on a pitched model
a standing player's centre turns with it, not his feet, which moves a body 70
tall 1.3 units at 2.2 degrees. No stock map gives a script brush model an
`angles` key. VERIFIED (the map zones' entity strings).

### 21.2 The captures

VERIFIED, a loopback run on mp_crash
(`crates/cod4/tests/fixtures/net/play-1.7-movers-rider.txt`, its probe
`fixtures/gsc/movers`), one client who presses nothing and brush model `*11`,
the bomb crate, which the script moves. `cod4::capture_ab::cod4_movers_ab`
replays it: every playerstate and entity word of the 31 s, but for the two rows
above.

| Case | Observed |
|---|---|
| On it, `moveZ` and `moveX` | he follows it, `groundEntityNum` the crate |
| On it, `rotateYaw(90, 1)` | carried round it, `delta_angles[1]` 4.5 up a frame |
| On it, `rotatePitch(4, 1)` | carried, and set 4 units aside once its edge meets him |
| Beside it, `moveY` into him | shoved from the frame they touch, 2.4 a frame, and left there |
| By its corner | shoved from where the capsule meets it |
| Under it, `moveZ` down | the crate stops on his head, no damage, and goes on once he is away |
| `linkTo` it | `pm_type` 1, `groundEntityNum` 1023, he keeps his place in its frame, `delta_angles[1]` still |
| `linkTo` an origin that is deleted | `pm_type` 0 in the frame of the `delete` |

The Beretta he dropped on it rides along on its own ground, `pos.trType` 0 in
every snapshot, its angles as they fell. `G_RunItem` lets an item fall again
whose ground's `pos.trType` is not 0 (0x80908cb..0x80908f4), and in the same
frame it lands on the mover it just rode. VERIFIED (the instructions; the
capture for the snapshots).

VERIFIED, a run on mp_countdown's solid brush model `*1` (not kept; the client
throws a C4 at his feet, `--script sticky --weapon 11 --pitch 85`): the C4 on
it rises 24, slides 24 and turns with it, from (4.907, 0) to (0, 4.907) off its
origin and to yaw 90 of its own; pitched, its angles take the pitch as well.
Once the script deletes the slab, the C4, the gun and the player fall to the
floor.

VERIFIED, a third run on mp_crash's crate (not kept): the corpse of a player
killed on it lies on the crate, and slides, turns and rises with it, its own
angles unturned.

### 21.3 A linked client

`G_RunClient` puts a client with a link record at his place in the parent's
frame (`G_SetFixedLink` mode 2, 0x80caa6a, the call at 0x80a6734), after the
parent's own turn, sets `pm_type` 1, or 8 with +0x2f64 at 1, links him there
and copies the origin to the playerstate. Without a record it takes a
`pm_type` of 1 or 8 one down. VERIFIED (the instructions,
0x80a6704..0x80a680e). That `G_FreeEntity` unlinks an entity's children is
INFERRED from the capture's `delete`. The stock `sd` and `sab` call `unlink` on
a planter at the end of the hold and at a break-off (`_gameobjects.gsc` 1307,
1388). VERIFIED (the script).

### 21.4 A moved script model takes along what rests on it

VERIFIED, a loopback run on mp_crash
(`crates/cod4/tests/fixtures/net/play-1.7-modelrider-thrower.txt`, its probe
`fixtures/gsc/model_rider`): a client in the hood of a sedan script model throws
a C4 down onto it and the script moves the car. `cod4::capture_ab`'s
`cod4_model_rider_ab` replays it, every word.

| Case | Observed |
|---|---|
| The throw | the C4 stops on the hood's collision (`surfType` 28), `groundEntityNum` the car |
| `moveZ`, `moveX` | it goes along to the bit |
| `rotateYaw(90)` | carried round the car's origin, its own yaw 90 on |
| `rotatePitch(10)` on the turned car | carried down with the hood, its pitch up by the car's; four times on the way its roll or height jumps: it has lost the hood, dropped and stuck again |
| A swing, `rotateYaw(-30, 0.4)` 0.2 s into `rotateYaw(30, 0.4)` | round with the car, but for the last frame: the car turns 78.75 to 71.25, the C4 half of it |
| A hop, `moveZ(16, 0.3, 0, 0.2)`, `wait 0.3`, `moveZ(-16, 0.3, 0.1, 0.1)`, the chain of the stock `explodeAnim` | up and down with it. The second verb leaves the car at 127.625 and the push takes both to 128.125; on the last frame both go to 112.125 and the car alone on to 111.625, so the C4 drops and sticks again |
| `car.origin = ` 20 up | left behind: it falls through the car's old place to the floor |

VERIFIED, two throwaway runs of the same scene: a fall of 30 in 0.1 s takes the
C4 along too, and a car that slides, sinks and rises through a C4 on the floor
moves it by nothing. So the push finds a rider by its ground alone: `r.mins` and
`r.maxs` of a script model are 0, and the capsule trace meets no surfaces.
INFERRED. Of what a push lists only a grenade can rest on a script model: its
contents 0x2080 share no bit with an item's mask 0x811, a corpse's 0x10001 or a
player's 0x2810011. VERIFIED (the masks).

vcod: `mover::Step` without a `pusher`, `cod4::model_box`. CoD1's and CoD2's
script models push nothing (`PushRules::models`); retail's are not measured.
