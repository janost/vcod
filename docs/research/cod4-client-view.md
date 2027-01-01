# CoD4 1.7: the watched view, its clock and its lerp

How the client draws a CoD4 session (`play::cod4`, `cod4_client`): the
time it draws at, the two snapshots it lerps between, when it cuts
instead, and how it predicts its own body. The gates are
`play::cod4::tests::capture_view::walk_capture_view_runs_smooth` and
`walk_capture_predicts_its_own_body`.

Sources, each claim naming its own:

- `iw3mp.exe` 1.7 (md5 in `cod4-netfields.md`), disassembled with
  `objdump`; addresses are its own.
- The committed play captures (`cod4-netfields.md` 8, 10), replayed by the
  gate.

A claim labelled INFERRED that names no 1.7 address is not yet confirmed
on 1.7.

A followed view, and any view before the level's clip map is loaded, is
the snapshots' playerstate, lerped, as retail draws one with prediction
off (sections 1-3). Our own body is predicted through
`vcod_cod4::pmove` (section 5).

## 1. The client clock

- `CL_SetCGameTime` is `iw3mp.exe` 0x45c440 and `CL_AdjustTimeDelta`
  0x45c0e0. VERIFIED: the adjust's `<RESET> ` (0x6cef44) and `<FAST> `
  (0x6cef50) are pushed at 0x45c190 and 0x45c1be, the set's
  `Extrapolating snapshot!` (0x6cf030) at 0x45c597.
- Each frame `cl.serverTime` (0xc628d0) is `cls.realtime` (0x956e98) plus
  `cl.serverTimeDelta` (0xc628dc), never below last frame's
  (`oldServerTime`, 0xc628d4). There is no `cl_timeNudge` term. A frame
  whose unfloored time reaches the newest snapshot's (0xc5f940) less 5
  sets the extrapolated flag (0xc628e4). The delta adjusts only when
  `newSnapshots` (0xc628e8) is set. VERIFIED (0x45c52b-0x45c5ac).
- The adjust aims the delta at `ideal = snap - realtime - interval - 5`,
  `interval` the newest snapshot's time less the one before it
  (`oldSnapServerTime`, 0xc628e0): the drawn time runs one snapshot
  interval and 5 ms behind the newest. VERIFIED (0x45c107-0x45c124). Off
  by more than 500 (a delta above the ideal measures all of it, one below
  only past `interval`, all of it once `interval` passes 500) it resets
  to `snap - realtime - 5` and puts the time at the snapshot's; more than
  100 averages the two; anything closer slews: 2 ms back after an
  extrapolated frame (clearing the flag), else 1 ms toward the ideal,
  only at `com_timescale` 1. VERIFIED (0x45c126-0x45c1f2). This is CoD2's
  adjust (`cod2-protocol.md` 18.1) but for the reset's target, which
  vcod's CoD2 clock puts at the ideal. `clock::Rules::Cod4` runs it.
- 1.7 has no `Cl_AdjustTimeDelta RESET` warning. VERIFIED: the string is not in the 1.7 image.

## 2. The snapshots drawn and the lerp

- `cg.snap` is the newest snapshot at or before the drawn time and
  `cg.nextSnap` the first after it (the same snapshot when none has
  come); a time before `cg.snap`'s is raised to it. The lerp fraction is
  `(time - snap) / (next - snap)`, floored at 0 and 0 for one snapshot.
  INFERRED (`CG_ProcessSnapshots`, `CG_SetFrameInterpolation`).
- Unpredicted, the view's origin, velocity and `viewHeightCurrent`
  lerp between the two playerstates, so a stance change eases the eye.
  The client's own view is its newest cmd's angles over `nextSnap`'s
  `delta_angles`, unlerped; one it follows (otherFlags 2, the killcam)
  lerps `viewangles` the short way round. INFERRED (`CG_PredictPlayerState`'s `cg_nopredict` and demo arms,
  `CG_InterpolatePlayerState`).
- The mouse turns `cl.viewangles`, the cmd's angles, with no clamp but
  a 90 degree cap on one frame's pitch change (`CL_CreateCmd`), and the
  camera draws the predicted view, which `PM_UpdateViewAngles` clamps
  to `player_view_pitch_up` / `_down` with the excess pushed into
  `delta_angles`. INFERRED. vcod
  keeps the cmd's view as `Cod4Session::view` (`cl.viewangles` plus the
  newest `delta_angles`, moved by each change of it) and adds the
  mouse's turn to it each frame; the camera takes the scene's view.
  Trap: a camera that is the mouse's own climbs past the limit to its 89
  between snapshots and each push throws it back to 85, a jump at the
  edge. `cod4_live_pitch_held_past_the_limit_stays_at_the_limit` holds the
  drawn view at 85 and -85 frame for frame. VERIFIED (the test).
- No distance cuts a lerp. An entity starts over when its own bit 2 of
  `eFlags` toggles or it was not in the older snapshot (`CG_ResetEntity`,
  0x44d210, called at 0x44df24). VERIFIED (the instructions).
- **When the playerstate starts over.** `CG_SetNextSnap` (0x44d860) copies
  the newer playerstate whole over `cg.snap`'s, so place, angles and all
  the rest cut together, or copies nothing and all of them lerp. There is
  no case where the origin cuts and the angles lerp. Which it is depends on
  the newer playerstate (0x44dccb..0x44de96), VERIFIED (the instructions):
  - in a body, his own or a followed one (`otherFlags & 6`): on another
    `clientNum`, another `stats[4]` or a `map_restart` command (0x79446c),
    when that client was not in the older snapshot, and when the body's
    `eFlags` 2 toggles;
  - a free spectator (`pm_type` 4): never. So a script's teleport or turn,
    and the way back from a follow, swing over one server frame;
  - else (an intermission, a floating dead man): on another `clientNum`,
    another `stats[4]` or a `map_restart`, not on the teleport bit.
- A flip of `snapFlags` 4 between two snapshots drops the older one
  (`CG_ProcessSnapshots`, 0x44e482..0x44e4a8), and the time is raised to
  the newer's (0x44e50f..0x44e521): a restart lerps nothing, a spectator's
  view neither. VERIFIED (the instructions).
- vcod: `play::cod4::scene::CgSnaps`. It does not read the `map_restart`
  command for this: the restart's `snapFlags` flip cuts there.
  `a_view_starts_over_by_whose_it_is` plays each case out of a demo.
- Every cut in the three play captures is one in a body. VERIFIED (the
  gate):
  - `walk`: snapshot 29, the team pick, the view turns to the idle
    teammate's (`clientNum` 2 to 0, otherFlags 0x2) while the class menu
    is up; snapshot 51, its own spawn 552 units away (`clientNum` back,
    the bit toggled). This pair is the "camera teleported" a human
    watching the capture saw.
  - `kill-shooter` and `kill-target`: snapshot 48, the spawn (`pm_type`
    4 to 0, the bit toggled); 59, the respawn after the class pick. The
    target also: 129, the killcam (`clientNum` 0 to 1, `deltaTime`
    3100); 140, the killer's respawn inside it; 219, the killcam's end and
    its own respawn.
  - At the walker's own spawn one frame draws the spawn's yaw (45) before
    the probe's next cmd, built on the new `delta_angles`, turns it back
    to the script's -135. That is the probe holding its scripted view.
    VERIFIED.

## 3. What the gate measures

The walk capture drawn at 60 and 144 frames a second, before and after
the clock above (the old one restarted a lerp at each snapshot's arrival,
so arrival jitter stepped the drawn time). VERIFIED (the gate):

| | drawn time step, settled | largest eye step outside a cut |
|---|---|---|
| before, 60 Hz | 0 to 100 ms | 10.7 |
| after, 60 Hz | 14 to 18 ms | 6.6 |
| before, 144 Hz | 0 to 50 ms | 4.0 |
| after, 144 Hz | 4 to 8 ms | 3.1 |

The eye still moves in 100 ms beats while the walker runs: the probe
sent a move message every 90 to 100 ms, so the server ran its cmds on
every other snapshot and `ps.commandTime` and the origin advance in
pairs (snapshots 53-104 of `walk`). VERIFIED. Retail would draw that
the same way with prediction off; with it, its own pmove fills the gap,
as vcod's does (section 5).

## 4. The view weapon

`cod4_viewmodel` draws the drawn playerstate's view weapon (our own body
or the one we follow; never a free spectator's view), as `CG_AddViewWeapon`
and `CG_UpdateViewWeaponAnim` do. The gates are
`play::cod4::tests::capture_view::shooter_draws_its_view_weapon_and_flashes_on_its_tag`
and `walker_draws_its_view_weapon`; the zones' census is
`crates/cod4/tests/view_census.rs`.

### 4.1 Fields and defaults

- `cg_fov` defaults to 65, `cg_fovScale` to 1 and `cg_fovMin` to 10.
  VERIFIED (iw3mp.exe: the floats 65.0 at 0x70bb8c pushed at 0x43ad70
  before the register of `cg_fov` (0x6c9010) at 0x43adc0; `fld1` at
  0x43adca before `cg_fovScale` (0x6c903c); 10.0 at 0x6bdf70 at 0x43ae2c
  before `cg_fovMin`). `cg_fov` is archived and takes 65 to 80 (0x70b568),
  the other two are cheats and take 0.2 to 2 and 1 to 160 (0x70b198,
  0x700c0c, 0x70bbac). VERIFIED (the pushes).
- `cg_gun_x`, `cg_gun_y` and `cg_gun_z` default to 0. VERIFIED (iw3mp.exe
  0x43bec1, 0x43bf23, 0x43bf85: `fldz` after each register, names at
  0x6c9fd8, 0x6ca000, 0x6ca028).
- `bg_bobAmplitudeSprinting` (0.02, 0.014), `bg_bobAmplitudeStanding`
  (0.007, 0.007), `bg_bobAmplitudeDucked` (0.0075, 0.0075),
  `bg_bobAmplitudeProne` (0.02, 0.005). VERIFIED (iw3mp.exe
  0x40a0bd-0x40a24c, the floats at 0x70bc5c, 0x70b880, 0x70bc58,
  0x70bc54 and 0x70b7a8 loaded before each register).
- `g_animRateOffsets`, each view node's time field in `WeaponDef`, is the
  33 ints at iw3mp.exe 0x727580 (-1, -1, -1, -1, 888, ...). VERIFIED (read
  out of the image).
- The `WeaponDef` fields read (offsets into the zone's 0x878 bytes, laid
  out so the zone walk's `OPS` match its pointer slots): the move
  offsets and turns 564-648, the rates and min speeds
  660-696, `adsZoomFov` 1060, `overlayReticle` 1080, `adsBobFactor`
  1096, the idle amounts 1164-1184, the sway 1196-1244, `aimDownSight`
  1260, `adsAimPitch` 1740, `adsReloadTransTime` 1940. INFERRED.

### 4.2 The rig and its clips

- The rig is `handModel` (or the hands `CS_MODELS + viewmodelIndex`
  names, `CG_UpdateHandViewmodels`) with `gunModel[0]` grafted at
  `tag_weapon`; node `n` plays its `n`th view anim (`idleAnim` 1, `fireAnim` 3), an empty one idle's.
  VERIFIED (`CG_CreateWeaponViewModelXAnim`, cod4-player-anims.md 12). Every `common_mp` weapon with a gun
  but the placeholder `defaultweapon_mp` (111) has both models whole in
  `common_mp` and each named clip in a zone, case-folded
  (`viewmodel_M4m203_knife_melee_1`). VERIFIED (`view_census`).
- `WeaponRunXModelAnims` starts the node its switch names off `weapAnim`
  (toggle bit 0x200 off; 2 fire node 3, 3 last shot 5, 5 ADS fire 28, 13
  reload 9, 11 raise 13 and so on); 0 and 1 wait for the running main
  clip, a 1 cutting it, then play idle (empty idle with the clip at 0).
  A node's clip is stretched over its `g_animRateOffsets` time. The
  sight layer, for an `aimDownSight` weapon, sets ADS up (31) at
  `fWeaponPosFrac` and ADS down (32) at its complement, the wanted one's
  goal 1 over 0.1 s; it is up while `pm_flags` 0x10 and not `weapFlags`
  2, unless a reload's `weaponTime` is still past
  `adsReloadTransTime`; a 1 cuts in over 0.5 s. VERIFIED (the
  instructions, cod4-player-anims.md 12, which has the tree, the goal
  weights and the clock). The camo, the rocket, the goggles and the perks' rates are
  section 4.7.
- `hideTags[8]` sits at `WeaponDef`+216 as zone script string indices:
  read there, `mp5_mp` names `tag_acog`, `tag_ak47_mount` and
  `tag_reflex_sight`, `mp5_acog_mp` `tag_reflex_sight` alone,
  `winchester1200_mp` `tag_ak47_mount`, `tag_reflex_sight` and
  `tag_foregrip`, `winchester1200_reflex_mp` `tag_foregrip`; all 131 tags
  of `common_mp`'s weapons name a bone of their `gunModel[0]`. VERIFIED
  (`common_mp.ff`, `weapon_view`). The variants of a gun share one view
  model carrying every attachment (`mp5_mp` and `mp5_acog_mp` both draw
  `viewmodel_mp5_mp`), each attachment's surfaces skinned to its tag
  alone (the ACOG's four to `tag_acog`, the reflex sight's lens, dot and
  housing to `tag_reflex_sight`). VERIFIED (`XSurface.partBits`).
  `CG_RegisterWeapon` sets the tags' bits in the view DObj's
  `hidePartBits`, and the renderer skips a surface whose `partBits` meet
  them. INFERRED (`CG_RegisterWeapon`, `R_SkinXModel`). vcod builds each weapon's gun without those surfaces
  (`vcod_cod4::anim::model_hiding`); without that, a plain MP5 draws the
  ACOG over its iron sight and the plain W1200 the reflex sight. VERIFIED
  (screenshots of a live session).
- During a melee (`weapAnim`, toggle off, 8 or 9: nodes 7 and 8, the
  `viewmodel_M4m203_knife_melee_*` clips) the weapon's `knifeModel` is
  grafted at the hands' `tag_knife_attach`, and dropped once `weapAnim`
  leaves them. INFERRED (the knife test,
  The view model rebuild). 102 of the 111 view weapons carry a
  knife (`viewmodel_knife`), each whole in `common_mp`, and every hands
  model has the tag. VERIFIED (`view_census`). The clip runs on after
  the knife goes until it ends, then idle plays (the 0 rule above).
- 1.7's stock binds put `+melee` on V and `mp_QuickMessage` on B
  (`default_mp_controls.cfg`, a rawfile of
  `localized_code_post_gfx_mp.ff`). VERIFIED. vcod's first
  start takes them (`Shell::use_stock_binds`).

### 4.3 The gun's place

- `CG_AddViewWeapon` works the gun's place out in this order: the sway
  (0x454c20), the sight latch (0x455580), the offset (0x455340), the
  angles (0x41b760, called at 0x457237 on `cg.predictedPlayerState`
  0x794474). A view weapon of 0 returns before any of it (0x4570af).
  VERIFIED (the instructions). The function's name is INFERRED.
- The offset off the eye is the lean's (`(1 - frac) * f * 1.6` along the
  right of the roll `-2 f`, for the lean fraction `f`, gone at full
  sight: 0x455374..0x4554d5, 1.6 at 0x70b798), the stance's move offset,
  and the sway's, off the left (+0x4d394) and onto the up (+0x4d398,
  0x4554df..0x4554f8); then the landing dip (14.3). VERIFIED.
- The move offset (0x454cf0, state at `cg` +0x49294): the stance's `*Move`
  past its `*MoveMinSpeed` (`WeaponDef` +0x29c..+0x2a4), none while
  reloading (`weaponstate` 7), plus `duckedOfs` or `proneOfs` at a
  `viewHeightTarget` of 40 or 11; eased at `posMoveRate`
  (`posProneMoveRate` at a current height of 11) and at least 0.1 a second
  (0x70b040, 0x70b490); faded by `1 - 2 frac`, gone at half sight
  (0x6be648). VERIFIED.
- The angles, `BG_CalculateWeaponAngles` (0x41b760), in order: the lean's
  roll (-2 times its fraction), `frac * adsAimPitch`, the tilt (0x41ab90),
  the idle drift (0x41aeb0), the walk bob (0x41b0d0), the damage kick
  (0x41b2b0, 14.2), on an `aimDownSight` weapon the spring (0x41b5a0),
  less the sway's angles, wrapped through 360ths. VERIFIED. The server's
  0x80659d0 is the same function (cod4-combat.md 3.2).
  - The tilt: the move offset's rule on `*Rot`, `*RotMinSpeed` and
    `posRotRate`, its target times `1 - frac`. VERIFIED.
  - The drift: `hipIdleAmount` at `hipIdleSpeed`, 80 (0x70b568) at 1
    without an amount, blended to the `adsIdle*` pair on an `aimDownSight`
    weapon; the stance factor eased at 0.5 a second, not up an overlay's
    sight; times `1 - frac` under an overlay; the clock by the ms at the
    speed, truncated; its sines at 0.0005 on the roll, 0.0007 on the yaw
    and 0.001 on the pitch (0x70b570, 0x70b560, 0x70af98), by 0.01.
    VERIFIED.
- The sway, `BG_CalculateWeaponPosition_Sway` (0x41bf60; the last view, the
  angles and the offset at `cg` +0x4d378, +0x4d384 and +0x4d390): the
  view's turn since the last frame per 60th of a second (60 at 0x70b2f8),
  held to `swayMaxAngle`; `DiffTrack` (0x55f240) and `DiffTrackAngle`
  (0x55f2d0), landing within 0.001; no step on a 0 ms frame or up an
  overlay's sight. VERIFIED. Its scale is 1, or in a shellshock with `t`
  ms left `(swayShellShockScale - 1) * (3 - 2 f) * f * f + 1`, with
  `swayShellShockScale` at `WeaponDef` +0x4c4 and `f` `t` over the
  shock's int at +0x14, at most 1 (0x454c49..0x454cae). VERIFIED.
- `CG_Respawn` (0x445fa0) zeroes the sway (0x79b6b0..0x79b6d0), the move
  offset, the tilt and the stance factor (0x7975b4, 0x30 bytes), the
  spring (0x79e780..0x79e794) and the idle clock (0x79e72c). VERIFIED. So
  after a prone death, or when the view goes from a prone man to a standing
  one, an M16's first picture has it in its standing place. VERIFIED (two
  films of retail).
- A level's first frame: `cg.frametime` (0x79445c) is `cg.time` less the
  last one with no upper limit (0x4527df..0x452828), and the last one is 0.
  So a demo that opens in the middle of a life has the stance factor at 1 and
  the idle clock at the server time times the speed at once. VERIFIED (live:
  a G36C with an ACOG, speed 0.8, first picture at 18550: factor 1, clock
  14840, then 40 more per 50 ms). A spawn zeroes both, so in play nothing of
  it is left. The move offset too: a crouched or prone recorder's gun is in its
  place from the first picture. A demo held by `cl_freezeDemo` from its start has
  the same first frame, unlike CoD1's and CoD2's, whose is 0 (cod2-demos.md 5):
  1.7's `CL_FirstSnapshot` stores the snapshot's time as `cl.serverTime` too
  (0x45c29d). VERIFIED (the store; retail's held pictures).
- The bob: the cycle `bobCycle / 255 * 2 pi + 2 pi`, plus pi / 4, the
  speed `xyspeed * 0.16`, the vertical and horizontal factors capped at
  10, the roll's at the cycle less 0.4712 and 1.5 times the speed, then
  each times -1 (the roll kept only when negative), scaled down by
  `adsBobFactor` with the sight. VERIFIED (iw3mp.exe 0x41b0d0: the
  doubles 255 at 0x70aee0, pi 0x70b080, 2 pi 0x70b078, pi / 4 0x70b1c0,
  0.16 0x70b688, 1.5 0x70ada0, 0.4712 0x70b680, -1 0x70b2d8; the cap
  10.0 at 0x6bdf70; `adsBobFactor` at `[edi+0x448]`, 1096).
- The fov is `CG_GetViewFov`'s: `cg_fov`, the sight's `adsZoomFov`
  eased in over the raise's last `adsZoomInFrac` (out over
  `adsZoomOutFrac`), 55 on a turret, 90 at the intermission, all times
  `cg_fovScale` and at least `cg_fovMin`. VERIFIED (0x4503a0).
- vcod: `play::cod4_kick::Cod4Kick::sway` steps the server's port
  (`vcod_cod4::pmove::aim`) by the frame for the angles and the sway, the
  recoil's spring handed in; `cod4_viewmodel` adds the rest of the offset.
  The int at +0x14 is 3000 in every shock (0x40d840), so the shellshock's
  scale is CoD1's curve (`play::shock::sway_scale`). VERIFIED (the store).
  Predicted, `xyspeed`, `bobCycle`, the eye's height and lerp,
  `leanf`, `pm_flags` and `eFlags` are the predicted state's (section 5);
  unpredicted, `xyspeed` is the lerped playerstate velocity's.

### 4.4 What the captures draw

| capture | frames | view weapon drawn | own shots | fire clips started |
|---|---|---|---|---|
| `kill-shooter` | 1020 | 863 (`m16_gl_mp`) | 30 | 30 |
| `walk` | 2525 | 2428 (2362 `m16_gl_mp`, 66 `frag_grenade_mp`) | 18 | 19 |

VERIFIED (the gates at 60 frames a second). Every own shot flashes on the
view model's `tag_flash`, 33.8 to 34.9 units ahead of the eye, 2.6 to 3.3
right of it and 2.0 to 3.2 below, along the view, and ejects once
(cod4-effects.md 10). That the hands and gun look right on screen is
pending a human's look.

### 4.5 The reflex sight's dot

- The dot (`mc/mtl_weapon_reflex_red_dot`, and `mtl_weapon_red_dot` on
  the G36C) uses the set `mc_reflexsight`, whose techniques 4, 5, 6, 24
  and 25 run `reflexsight.hlsl`; its lit state is (One, InvSrcAlpha), no
  depth write, `sortKey` 59, its constant `detailScale` (25, 25). The
  colour map `weapon_red_dot_reflexsight` is sampled with state 0xEB and
  the detail map `weapon_red_cross_background` with 0x0B. VERIFIED
  (`common_mp.ff`). 0xEB clamps u, v and w. INFERRED.
- The vertex shader takes the unit direction from the eye to the vertex
  in view space and dots it with the binormal (`binormalSign` times
  normal cross tangent) and the tangent, each times `detailScale`, plus
  0.5: the colour map's coordinates, so the dot sits at infinity along
  the lens's normal. The detail map reads the mesh's own coordinates.
  The pixel shader takes m, the two maps' red channels multiplied, and
  writes (2m, 1.2(m - 0.2), 1.2(m - 0.2), 1.2m). VERIFIED (the
  technique's bytecode, disassembled with `tools/re/d3d9dis.py`).
  Drawn with the model's coordinates instead, the opaque DXT1 dot map
  tiled three white dots over a black lens. VERIFIED (a live session).
- vcod's `viewmodel.wgsl` draws the dot without the detail map (one texture a
  stage), and blends (SrcAlpha, InvSrcAlpha) with the colour divided by its
  alpha, so the dot's faint rim reads dimmer red than retail's premultiplied
  blend.

### 4.6 The scope hides the gun

- `CG_AddViewWeapon` (`iw3mp.exe` 0x457010) zeroes the refdef's view
  model depth of field (0x457026, 0x45702d, into 0x797660 and 0x797664),
  then clears its draw-gun flag (`[esp+0x10]`, set to 1 at 0x457035)
  when `cg.cubemapShot` (0x74e344) is set, `cg_drawGun` (0x74a8dc) is
  off or `CG_GetWeapReticleZoom` (0x430120, called at 0x45707b) returns
  true. VERIFIED (the compares and the call); the globals' names
  INFERRED. The flag only skips the draw and the view
  model's depth of field; the pose, tags and notetracks still run
  (`CG_AddPlayerWeapon`'s draw-gun flag, INFERRED).
- `CG_GetWeapReticleZoom` is true for a weapon with an `adsOverlayShader`
  (+1072) or an `adsOverlayReticle` (+1080), its sight's lerp past
  `1 - adsZoomInFrac` (+1064; `adsZoomOutFrac`, +1068, going down,
  read off the sight-up flag) by more than 0.01 of that
  fraction. The test happens before `CalculateWeaponPostion_PositionToADS`
  updates the direction that frame. INFERRED; the
  call order is VERIFIED at 0x45707b. The M40A3, R700, Dragunov and Barrett
  carry both keys with both fractions 0.05, so the gun goes once the
  lerp passes 0.9505. The M16 carries neither. VERIFIED (`common_mp.ff`,
  `cod4_viewmodel`'s `a_scoped_rifle_hides_its_gun_under_the_overlay`).
- Trap: drawn under the overlay, the gun's scope model (lens and tube) fills
  the overlay's clear centre a few units from the eye.
- The ADS depth of field stays on under the scope (section 12):
  `CG_UpdateAdsDof` has no overlay test. INFERRED.

### 4.7 Camo, rocket, goggles and the perks' rates

The view DObj's rebuild is `iw3mp.exe` 0x454740; its per-frame caller
0x454910 runs from the view weapon's anim update (0x456f60, the call at
0x456fc4). The weapon info array is 0x748658, 0x44 bytes a weapon. The
predicted playerstate is 0x794474, so `weaponstate` is 0x794560 (+236),
`weapAnim` 0x794a98 (+1572), `perks` 0x794a70 (+1532), `ammoclip[]`
0x7947d0 (+860) and `weaponmodels[]` 0x794c90 (+2076). VERIFIED (the
offsets match vcod's netfield table: `weapon` +232 at 0x79455c,
`weapFlags` +16 at 0x794484, `offHandIndex` +224 at 0x794554).

- **Camo.** The rebuild takes a `gunModel[]` slot in `cl` and reads
  `WeaponDef` +12 + 4 * slot (0x454769). It keeps the old DObj when that
  slot is empty (the branch at 0x454771). VERIFIED. The slot is
  `weaponmodels[viewmodel weapon]` (the `movzx` at 0x456fa6). VERIFIED.
  A new snapshot whose `weaponmodels[w]` differs from the slot weapon
  `w`'s info holds (+0x14) rebuilds that weapon's DObj (0x4549a0, reading
  `cg.nextSnap` +0x828). VERIFIED. The rebuild passes the old DObj's
  first word to the new DObj's create (0x4547a6..0x4547ae, then
  0x454869) and copies info +0x18..+0x24 into the new DObj +0x50
  (0x45486e..0x45488e). VERIFIED (the loads and stores). Those are the
  anim tree and the saved `hidePartBits`, so a camo change keeps the
  running clip, and the camo's gun hides the same `hideTags`.
  INFERRED.
- The server side: `giveWeapon(name, model)` (`cod4_lnxded` 0x80abc48)
  takes `model` only when it is 0..=255 and that `gunModel[]` slot is set,
  else 0 (0x80abd8e..0x80abdad). `G_GivePlayerWeapon` (0x80a327c) stores
  it in `ps.weaponmodels[weapon]` (+0x81c, 0x80a3317) and in each alt it
  brings (0x80a33b3). VERIFIED. vcod-server does the same
  (`Loadout::give`, `WeaponDef4::camo`); a pickup gives slot 0.
- **Others' camo.** `BG_PlayerStateToEntityState` (`cod4_lnxded`
  0x8052940) copies `ps.weapon` (+0xe8) into the entity's `weapon`
  (+0xc4) and `weaponmodels[weapon]` into its `weaponModel` (+0xc8),
  0x8052ae8..0x8052b03. VERIFIED. The field rides 4 bits in every
  entity table (`vcod_cod4::net::fields`, generated from the binary).
  VERIFIED. The client keeps each client's weapon and camo in its client
  info (`iw3mp.exe`, +0x4ac and the byte +0x4b0) and rebuilds the body
  when the entity's `weapon` or `weaponModel` differs from them
  (0x4073f9..0x40746a); a gunner's (`eFlags & 0x300`) weapon reads 0
  (0x4073c3..0x4073d3). VERIFIED. The weapon part is
  `worldModel[weaponModel]` (`WeaponDef` +0x2bc + 4 * slot,
  0x43f8c4..0x43f8d2), none on an empty slot (the branch at 0x43f8dc).
  VERIFIED. That 0x43f8b0 is the rebuild's weapon part, called through
  the table at 0x407470 with the client info, is INFERRED (the argument
  order). vcod-server sets the field (`game::cod4::level::player_entity`);
  the client reads it into `BodyView::weapon_model`, and
  `play::cod4_players` arms the body with that slot's world model.
  `cod4_fly` loads every `worldModel[]` slot of the list's weapons, each
  as its own model. In `common_mp`, 428 of the 449 world camo slots over
  110 guns have slot 0's mesh with other materials; the G36C's and the
  M1014 grip's 21 do not. VERIFIED (a one-off census over `common_mp`).
  A material swap as the view gun's would save only the decode: each
  name uploads its own mesh, and only once a body holds it. The unique
  world camos' vertices and indices come to 22 MB against slot 0's 5 MB
  over all of `common_mp`. VERIFIED (the same census). `play::cod4`'s
  `cod4_live_another_players_gun_draws_his_camo` (`giveWeapon("ak47_mp",
  3)` on vcod-server's enemy: his entity reads `weaponModel` 3 and his
  rig holds `weapon_ak47_mp_bwmrpt` with `mc/mtl_weapon_ak47_bwmrpt`).
  VERIFIED.
- **A dropped camo.** `Drop_Weapon` (0x8091642) takes the camo off
  `weaponmodels[]` at its callers (0x8092752, 0x80aafac) and spawns
  `bg_itemlist[weapon + 128 * model]` (0x80916e3..0x80916ee), so the
  item's `index` carries the camo above its low 7 bits. A pickup gives
  `index >> 7` as the model (0x8092286..0x8092291, then 0x80923fd..
  0x8092415), and the client draws `worldModel[index >> 7]`
  (0x4328bf..0x4328e7). VERIFIED. An empty slot is a `Com_Error`
  ("No XModel loaded for item index %i, weap index %i, model %i (%s)",
  0x6c82b8, raised at 0x432905). VERIFIED (the string and the call). An
  index of 0x800 or more is "Bad item index %i on entity" (0x6c8294,
  0x4328aa). VERIFIED. vcod-server's item takes the dropper's
  `weaponmodels[weapon]` (`launch_weapon`) and sends `weapon + 128 *
  model` (`item_entities`); the use key's swap gives the item's camo
  (`swap_weapon`). The client's item is `Visual::Item` (weapon and slot) and
  draws that `worldModel[]` slot, nothing on an empty one
  (`cod4_fly::visual_model`). `cod4::bots`'s
  `cod4_use_key_swaps_a_held_gun_for_a_dropped_one` (the dropped gun on
  slot 3 sends `weapon + 384`, the taker holds it on slot 3, and the gun
  he hands over keeps his slot 2) and `play::cod4`'s
  `cod4_live_a_dropped_camo_gun_draws_its_camo` (`ak47_mp` on slot 3
  dropped on vcod-server draws `weapon_ak47_mp_bwmrpt` with
  `mc/mtl_weapon_ak47_bwmrpt`). VERIFIED (the tests, ours).
- `common_mp`'s primaries carry slot 0 and five camos (1 `_brock`, 2
  `_bshdwl`, 3 `_bwmrpt`, 4 `_cmdtgr`, 5 `_stagger`), the AK-47, Mini-Uzi,
  M1014, M60E4 and Dragunov a gold slot 6. Every camo has slot 0's bones,
  surfaces, vertices and triangles; only the materials differ
  (`mc/mtl_weapon_ak47` against `mc/mtl_weapon_ak47_bwmrpt`;
  `mtl_weapon_ak47_misc_nocamo` and the sights' stay). VERIFIED
  (`common_mp.ff`; 203 camo models over 58 slot-0 guns, 17 images of
  their own). vcod draws such a camo as slot 0's model with the camo's
  materials swapped in (`cod4_fly::camo_swap`), so a camo costs no mesh
  of its own; a camo that differs in mesh loads as its own model. An
  empty slot draws slot 0 (retail keeps what it drew; slot 0 at the
  first build). `cod4_viewmodel`'s `a_camo_draws_its_slots_materials`
  and `play::cod4`'s
  `cod4_live_a_given_camo_and_the_rocket_reach_the_view_weapon`
  (`giveWeapon("ak47_mp", 3)` on vcod-server: the AK-47 draws
  `mtl_weapon_ak47_bwmrpt`). VERIFIED.
- **Rocket.** The rebuild grafts the parts in the order hands, gun at
  `tag_weapon`, goggles, `rocketModel` (+768) at `tag_clip`, `knifeModel`
  at `tag_knife_attach` (0x4547ca..0x45485e). The tags are the `scr_const`
  shorts 0x1406f36, 0x1406f1e and 0x1406f2e, stored from
  `SL_GetString("tag_weapon")`, `("tag_clip")` and
  `("tag_knife_attach")` (0x4ebef4..0x4ebf10, 0x4ebde0..0x4ebdfc,
  0x4ebe98..0x4ebeb4: each store takes the previous call's result).
  VERIFIED. The rocket test (0x4548b0) is true when the view weapon's
  `rocketModel` is set and `ammoclip[]` at `ps.weapon`'s clip index
  (`WeaponDef` +816, filled at registration) is non-zero, or when
  `weaponstate` is 7..=11 and `reloadTime` (+904) less `weaponTime` is
  over `reloadShowRocketTime` (+908). VERIFIED (the compares); +816 being
  the clip index is INFERRED (no weapon file key names it). The per-frame
  caller rebuilds only when the rocket or the knife (`weapAnim` 8 or 9,
  toggle off) changes. VERIFIED (0x45495c..0x45496a). `rpg_mp` alone
  carries a `rocketModel` (`viewmodel_rpg7_rocket`), `reloadTime` 3292,
  `reloadShowRocketTime` 100. VERIFIED (`common_mp.ff`;
  `the_launcher_draws_its_rocket_while_loaded`, the live test above).
- **Goggles.** The goggles part (info +8) grafts at `tag_gasmask`, or
  `tag_gasmask2` under `overrideNVGModelWithKnife` (dvar 0x74a874,
  registered at 0x43dbe5, "nightvision animations will attach the
  weapDef's knife model instead of the night vision goggles"). VERIFIED.
  No 1.7 MP path sets it: info +8 is written only by the rebuild, every
  caller passes 0 (0x45497e) or the value already there (0x4549dd,
  0x454a49), and the registration zeroes the info (0x454372). VERIFIED
  (the stores). So the MP view weapon draws no goggles. INFERRED. Every
  `common_mp` weapon also leaves `nightVisionWearAnim` and
  `nightVisionRemoveAnim` empty (VERIFIED, the zone), and the server never
  enters their states (cod4-combat.md 10.2.3.1), so the gun plays no
  night vision clip either; the press sounds `item_nightvision_on` or
  `_off` (cod4-sound.md 4.3). vcod draws no goggles, and its view weapon
  reads no night vision state.
- **Perk rates.** A view node starts at 0x453a40. Its rate is the clip's
  length over the node's `g_animRateOffsets` time (0x4539d0), divided by
  `perk_weapReloadMultiplier` (dvar 0x736ba0) when `weaponstate` is
  7..=11 and `perks` bit 0x4 (Sleight of Hand) is set, or by
  `perk_weapRateMultiplier` (0x736ba4) when `weaponstate` is 6 and bit
  0x8 (Double Tap) is set. A multiplier of 0 sets the rate to 1000
  (0x70bae8). VERIFIED (0x453a78..0x453ad7). The defaults are 0.5 and
  0.75 (the floats 0x6be648 at 0x40dd4d and 0x6bdf74 at 0x40dda9 before
  the registrations at 0x40dda4 and 0x40de00), range 0..1. VERIFIED. The
  rate is fixed when the node starts; a perk or state change mid-clip
  does not move it. INFERRED (nothing else writes the node's rate).
  `cod4_viewmodel::perk_divisor`; under Sleight of Hand the M16's
  reload sounds its clip out and in at half the times
  (`an_m16_reload_sounds_its_clip_out_and_in_off_its_notetracks`).
  VERIFIED.

## 5. Prediction

`play::cod4_predict`, wired by `Cod4Session::scene` once
`Cod4Session::set_world` hands it the map's `ClipMap` and the zones'
weapon scales (`cod4_fly::load` builds them for a watched session).

### 5.1 What retail does

- `CG_PredictPlayerState` predicts unless the view is followed
  (`otherFlags` 2) or a demo plays: it copies `cg.nextSnap`'s playerstate,
  keeps its own `oldVelocity`, and runs `Pmove` for every kept cmd past
  `commandTime` up to the newest, `oldcmd` the cmd before each; a linked
  body (`pm_type` 1 or 8) interpolates instead. INFERRED, not yet
  confirmed on 1.7.
- The trace is `CG_TraceCapsule`: the world, then
  `CG_ClipMoveToEntities` over the snapshot's solid entities but our
  own. `iw3mp.exe` 0x459ef0 clears the trace, runs the world through
  `CM_Trace` (0x4f4d30) with model 0, and with a fraction left walks the
  entities (0x4598f0, the sector walk 0x459560), each through
  `CG_ClipMoveToEntity` (0x4593d0). VERIFIED (the instructions). That the
  prediction's pmove traces through 0x459ef0 is INFERRED: the trace
  pointer was not followed.
- `CG_ClipMoveToEntity` (0x4593d0) skips an entity with no `solid`
  (centity +0x164) and a brush model (`solid` 0xffffff) with `eFlags` 1
  (+0xd4); takes its contents from 0x459080 (a brush model's cmodel
  contents, else `CONTENTS_BODY` 0x2000000 for `eType` 1 and 1 for the
  rest) against the mask; and its bounds from 0x4590e0. A packed `solid`
  reads there as `x = s & 0xff`, mins `(1 - x, 1 - x, 2 - ((s >> 8) &
  0xff))`, maxs `(x - 1, x - 1, ((s >> 16) & 0xff) - 33)`
  (0x45910a..0x459178): a unit inside the packed box on every side.
  VERIFIED (the instructions). A brush model goes in as its cmodel
  (+0x154) at the entity's angles (+0x28); any other as
  `CM_TempBoxModel(mins, maxs, contents)` (0x4f3060, which returns 0xfff)
  at zero angles, both through `CM_TransformedBoxTrace` (0x4f54a0), at
  the entity's origin (+0x1c). VERIFIED (the instructions).
- With zero angles `CM_TransformedBoxTrace` shifts the start and end by
  the box's centre and less the origin, each stored, and calls `CM_Trace`
  (0x4f4d30) with the model. `CM_Trace` sends 0xfff to its temp model
  arm, the position test at 0x4f509e and the sweep at 0x4f5196, after the
  same compare as the server's (0x4f5080 and 0x4f5178 against
  `cod4_lnxded` 0x811d21d). VERIFIED (the instructions). So another
  player is the server's capsule (cod4-pmove.md 15), built from bounds a
  unit inside the server's: vcod-server packs a standing body
  `15 | 1 << 8 | 102 << 16`, which matches retail's word on every entity
  of the touch capture (cod4-pmove.md 15.3), and the client reads it back
  as (-14, -14, 1)..(14, 14, 69) where the server traces
  (-15, -15, 0)..(15, 15, 70). VERIFIED (the gate, the instructions). So
  retail's own prediction lets a walker about a unit nearer a body than
  its server does. INFERRED (no retail client's view is captured).
- iw3mp.exe's `CM_Trace` set-up stores each value as CoD2's does: the
  box's centre offset at 0x4f4e1f, the shifted end at 0x4f4e4c and the
  sweep at 0x4f4e65 each go through a float (`fstp`, `fld`), where
  `cod4_lnxded` keeps the offset and the shifted end on the x87 stack
  (cod4-collision.md 2). VERIFIED (the instructions). vcod's prediction
  keeps the server's arithmetic for the world and the bodies alike: it
  replays the server's own move so its result lands on the snapshot's;
  the difference is ulps, far under the 0.1 miss threshold. INFERRED
  (vcod's design).
- Before it runs the cmd last frame's prediction ended at, the replay's
  origin is compared with last frame's: past 0.1 the difference is
  added to `cg.predictedError` (what is left of the last one first
  scaled by `(cg_errordecay - (cg.time - predictedErrorTime)) /
  cg_errordecay`), `predictedErrorTime` set to `cg.oldTime`; the view
  adds that fraction of the error while it is in (0, 1). INFERRED
  (`CG_PredictPlayerState_Internal`, `CG_CalcViewValues`).
- A teleport slides the view: 1.7's eye takes `cg_errordecay` from the old
  place to the new one, in a body and as a free spectator alike. VERIFIED (gdb
  on `iw3mp.exe` 1.7 hosting its own game with frames of 16 ms, a script's
  `setOrigin` 100 units away, four times each): the eye stood 84, 68, 52, 36,
  20 and 4 % of the way back on the first six pictures and at the new place
  from the seventh.
  - In a body the teleport (`eFlags` 2 toggled) sets the error (0x7975e8) to 0
    at 0x44dd87, and the replay of the same frame then adds the whole jump
    (0x447664..0x44768e), with no upper bound and no test for a teleport.
    For a free spectator (`pm_type` 4) nothing clears it. VERIFIED (the
    instructions, gdb).
  - A respawn (0x445fa0, the clear at 0x4460c7) cuts: no jump is added behind
    it. VERIFIED (gdb, a spectator who spawns in a body).
  - vcod cuts on all of them, and on another view client or a new `stats[4]`
    (`Cod4Predictor::cut`).
- `cg_errordecay` defaults to 100, at least 0, at most `FLT_MAX`.
  VERIFIED (iw3mp.exe 0x43c37d loads the float 100.0 at 0x6f9e58 as the
  default, 0x43c393 `fldz` as the minimum, 0x43c399 `FLT_MAX` at 0x70af58
  as the maximum, ahead of the register call at 0x43c3d6 with the name
  at 0x6ca2cc and "Decay for predicted error" at 0x6ca2b0).
- A step in `PM_StepSlideMove` adds its rise to `pmove_t.viewChange`
  once per cmd (`viewChangeTime`), starting each frame from
  `cg.stepViewStart`; a change of at least `cg_viewZSmoothingMin` (1)
  restarts the ease with what is left of the last, capped at
  `cg_viewZSmoothingMax` (16), and `CG_SmoothCameraZ` lowers the eye by
  `(1 - t / cg_viewZSmoothingTime) * change` over 0.1 s. INFERRED, not
  yet confirmed on 1.7 (`CG_SmoothCameraZ`). `vcod_cod4::pmove` reports each step
  as `Pmove::view_steps`.

### 5.2 What vcod does

- The cmds. Retail stamps a cmd with `cl.serverTime` every frame, at most 5 s
  past the newest snapshot (cod4-netfields.md 13), and keeps every frame's
  cmd. vcod does the same live. INFERRED (the code).
- A capture's cmds came every 33 to 100 ms stamped with the newest snapshot's
  time plus its age, which leads the drawn time by about a snapshot interval,
  so a capture's prediction keeps that clock.
- Not predicted: item pickups and the ADS view error.

### 5.3 What the gate measures

What is left between the prediction and the snapshots has three sources. The
first hit's knockback (`damageEvent` 1), which the client cannot predict,
misses by 3.169 units on `kill-target`. The unit the client's capsule sits
inside the server's (5.1) misses by up to 2.06 on the walker who touches a
body. The rest are the last bits of `cod4-pmove.md` 13.2's float model, under
0.02. VERIFIED (vcod measurement).

### 5.4 The predicted events

- Predicting, `CG_PredictPlayerState` ends with `CG_TransitionPlayerState`
  on the predicted state against last frame's (`transPlayerState_t`:
  `eventSequence` and `events[4]`), and `CG_TransitionSnapshot` runs the
  snapshot's playerstate through it only when it does not predict (a
  demo, a followed view, `cg_nopredict`, `cg_synchronousClients`).
  `CG_TransitionPlayerState` keeps `eventSequence` and `events[4]` of
  the state it fired (the copy at `iw3mp.exe` 0x446250: +4 the
  sequence, +8 the four events). VERIFIED (the disassembly).
  `CG_CheckPlayerstateEvents` (0x446170) takes the old sequence 256
  lower when it is more than 64 past the new one (0x446183..0x446191),
  then walks the new sequence's last four: one at or past the old fires,
  one under it fires when it is above the old less 4 and its event
  differs from the old ring's (0x44619a..0x4461b9), each through the
  event handler at 0x435ce0 with its parm byte (+0xc8). VERIFIED (the
  disassembly).
- A view that starts over fires nothing. When the new snapshot's
  `clientNum` (+0xe8) or spawn count (+0x164, `stats[4]`) differs from
  `cg.snap`'s, or on the first snapshot after a map restart (0x79446c, set
  at 0x44b446 and cleared at 0x44e29a), the whole new playerstate (0x2f64
  bytes at +0xc) is copied over the old snapshot's (0x44de56..0x44de82;
  predicting, 0x44dd03..0x44dd2f to 0x44ddf0) and then over the predicted
  one (0x445fa0, called at 0x44de91), so 0x446170 compares equal
  sequences. A toggled teleport bit alone does not. VERIFIED (the
  disassembly).
- vcod carries one ring state over between the predicted and the snapshot's
  playerstate, so an own view that stops or starts predicting (a spawn, the
  killcam) fires nothing twice (cod4-effects.md 12.2). INFERRED (vcod's
  design).
- Replayed at 60 frames a second, the predicted own events against the
  snapshots' ring read straight: equal for the kill shooter (29
  `EV_FIRE_WEAPON`, the last shot, the reload's four) and the walk (18
  shots, the frag's three offhand events, footsteps, the jump, the
  landing, 102 stance refusals) and the mantle, whose putaway the
  weapon half predicts as retail sends it (`Mantle_IsWeaponInactive`,
  cod4-pmove.md 17.4). VERIFIED (the gate
  `play::cod4::tests::capture_view::predicted_own_events_fire_once`).


### 5.5 Riding a mover

`CG_AdjustPositionForMover` is 0x4337d0: for a ground entity numbered 1 to 1021
of `eType` 6 or 13 it adds how far the entity's `pos` moves between two times,
both read off the older snapshot's state, and gives the step of its `apos`; for
any other it copies the origin. VERIFIED (the instructions,
0x4337eb..0x433901). `CG_PredictPlayerState_Internal` (0x447260) calls it
twice. VERIFIED (the instructions):

- At 0x447443, before the first cmd: the snapshot's origin goes from
  `cg.physicsTime` (0x794468, the snapshot's `serverTime`) to `cg.time`
  (0x794460). CoD2's replays from the snapshot's place and carries the result
  (cod2-movement.md 20.1).
- At 0x4474fb, before the cmd that follows last frame's `commandTime`: from
  `cg.time` to `cg.oldTime` (0x794464), for the origin the prediction error is
  measured against (0x44753f..0x447563). The yaw step is added to
  `delta_angles[1]` (0x447500..0x447515) and stays in the state.

The clip has the mover at `cg.time` (`CG_CalcEntityLerpPositions` 0x434fe0
evaluates both trajectories there, 0x435033..0x435057). VERIFIED (the
instructions). So the replay runs beside the mover where the clip has it, and
the rider does not jitter as CoD2's does. INFERRED.

The first call's yaw step is dropped, so the view keeps the yaw of the
snapshot, which is ahead of `cg.time`, less one frame's turn. On a mover that
turns it steps once a snapshot, 50 ms of the turn at a time: 4.5 degrees at 90
degrees a second. INFERRED, from the two calls.

vcod: `cod4_predict::Movers`, the same two calls. The drawn yaw differs on
purpose: it takes the first call's yaw step and leaves out the second's, so the
view turns with the mover as the frame draws it. The replay keeps retail's yaw,
which the origin, the error and an own round's aim come from. VERIFIED
(`a_mover_carries_its_rider`).


## 6. A capture's view between its cmds

- Live, retail builds a cmd every frame off the mouse, so the own view
  turns every frame. Playing a demo (`cg.demoType` set) it predicts
  nothing: `CG_InterpolatePlayerState` lerps the two snapshots'
  `viewangles` and `delta_angles` the short way round. INFERRED (`CG_PredictPlayerState`, `CG_InterpolatePlayerState`).
- vcod replays a capture as live (section 5), and a capture's cmds come 16 to
  100 ms apart, so a frame's cmd eases its angles between the two cmds around
  it (`play::cod4::scene::eased_cmd`). A gap over 250 ms, or a turn faster
  than 0.36 degrees a ms (a scripted view), is taken at once. This is
  replay-only smoothing; retail has no counterpart.
- The walk capture at 60 Hz turns on 183 frames instead of 92, its
  largest yaw step a frame outside the cuts 0.27 degrees instead of 1.29.
  VERIFIED (the gate `capture_view_turns_every_frame`). A followed view
  (the killcam) still lerps the snapshots' `viewangles`, as retail's
  demo arm does.

## 7. The lean

`CG_OffsetFirstPersonView` moves the eye last by `AddLeanToPosition(vieworg,
refdefViewAngles[1], leanf, 16, 20)`: the eased lean `(2 - |leanf|) *
leanf` times 20 along the right of (0, yaw, 16 times it), then holds the
eye 8 over the feet. Nothing rolls the view: `refdefViewAngles[2]` is the
playerstate's roll. INFERRED. vcod's scene does the same to the
predicted eye and to a followed player's, whose `leanf` is the
snapshots' lerp (`play::cod4`, `vcod_common::pmove::aim::add_lean` in
the Windows build's arithmetic). The lean itself is pmove's
(cod4-pmove.md 18): before this the eye stayed upright over the body
while the view weapon leaned. A by-eye check of the drawn lean is pending.

## 8. The shellshock

`cg.snap`'s `shellshockIndex` (ps +0x62c; 1..15, configstring 1954 + it
names the shock), `shellshockTime` and `shellshockDuration` start the
view's shock each frame (0x452907..0x452958, off the pointer 0x74e358, into
0x79e808..0x79e810, which every other reader takes); an index of 0 plays
`cg_shellshock`'s record (8.1). VERIFIED (the instructions). `cg.snap` is the older
snapshot of section 2, so the shock starts up to a snapshot after the blast's
effect (cod2-hud.md 16). vcod: `Cod4Session::cg_snap_ps`. The
record is the zone's `shock/<name>.shock` (cod4-combat.md 10.8). Per frame
at `time` ms into a shock of `duration`:

- The screen. A `flashed` record saves the frame on the shock's first
  frame and from the next on draws the material `shellshock_flashed`
  over the 3D view: the still times `grab` plus `white`, blend One One,
  alpha 1 (`shell_shock_flashed.hlsl`: `texld r0; mad oC0.xyz, r0, v0.w,
  v0`; state bits 0x19288922, op 1 add, both factors 2 one). `white` and
  `grab` are `BlendSmooth` (`(sin((p - 0.5) * pi) + 1) / 2`) of the time
  left over `screenFlashWhiteFadeTime` and `..ShotFadeTime` (1 while more
  is left), each a byte of the vertex colour. A `blurred` record draws
  the material `shellshock`: the last capture over the frame at
  `0.01 ^ (age / fade)` (capped at 0.99), `screenBlurBlendTime` scaled
  down over the last `..FadeTime`, a quarter of the way to its luminance
  (`shell_shock.hlsl`, the same constants as CoD2's), then this frame
  captured. VERIFIED (both techsets' pixel shaders and state bits,
  `code_post_gfx_mp.ff`, `techset_shaders` and `tools/re/d3d9dis.py`);
  the order and factors are INFERRED. Both
  stock grenade records are `flashed`: the flashbang's white holds until
  3.5 s before the end and its still until the last second; the
  concussion's fades over 7.5 and 15 s, so its white never reaches full.
  VERIFIED (the rawfiles).
- That blend's age is on the server clock: 0x6124e1 takes the scene's time
  (0xd5404ac) less the capture's, and `cg.time` goes into the refdef at
  0x4528c6. VERIFIED (the code). That the scene's time is the refdef's is
  INFERRED (CoD2's is).
- The camera: 1.1's kick (`cod11-shellshock.md`), the same 128 points,
  `time * 0.001 / period` along them, `radius` eased out over the last
  3 s, turning the drawn view only (`CG_PerturbCamera`).
- The mouse (`lookControl`): the sensitivity scale and the turn caps (in
  degrees a second), eased back over `lookControl_fadeTime`. The
  concussion's record caps the turn at 35 and scales the mouse by 0.1;
  the flashbang's leaves the mouse alone.
- The sound: the channel volumes and the room (`SND_SetChannelVolumes`
  priority 3, `SND_SetEnvironmentEffects` priority 2) fade in over
  `soundFadeInTime` and out over `soundFadeOutTime`, ending
  `soundModEndDelay` past the shock; the record's loop blends toward its
  silent twin over `soundLoopFadeTime` and stops `soundLoopEndDelay`
  past the shock plus that fade, its end plays once at the delay, and a
  shock cut short plays its abort. The flashbang's are
  `flashbang_tinnitus_loop`, `_loop_silent`, `_end`, `_abort`.
  INFERRED; the aliases are in the zones (VERIFIED,
  `cod4_shock::the_zones_hold_the_shocks_records_and_the_console_plays_them`).

In `iw3mp.exe` the update is 0x44d020: with a nonzero start and `cg.time`
at or past it, it runs the sound (0x44cbc0), the mouse (0x44ce30) and the
camera (0x44cf10); otherwise it calls 0x44cb30, which plays
`shellshock_end_abort` (0x6c16bc, pushed at 0x44cb77), and resets the
mouse scale to 1 and the caps and view deltas to 0. The flashed blend is
0x44ca00 (two calls to `BlendSmooth`, 0x44c9a0, then the draw command at
0x5f77e0), the blurred one 0x44c8d0 (0x5f7770). The mouse arm reads the
fade share as `(left / lookControl_fadeTime)` below the fade time, scales
the sensitivity toward 1 by it and divides both caps by it. INFERRED (the
call graph, the string reference and the stores at 0x79e818 and
0xc84f90/94).

The sound (0x44cbc0) sets both priorities with the record's full levels and the
fade-in's rest as the fade, then with fade 0 on each frame, and ends both over
the rest of `soundFadeOutTime` once that much or less is left. VERIFIED (the
instructions; cod2-sound.md 7.13 has the priorities). The record holds a
volume a row of `channels.def` (0x4094a0 loops over the parsed rows, count
0xcc9443c, and formats `bg_shock_volume_%s` with each name). VERIFIED (the
instructions).

### 8.1 `cg_shellshock`

VERIFIED (the instructions), where nothing else is said:

- `cg_shellshock <duration> <filename?>` is 0x42ab40, registered by the cgame
  (0x42afa9). It tests no `sv_cheats`. With no `cg.nextSnap` (0x74e35c) it does
  nothing, the usage line included; any count but one or two arguments prints
  `USAGE: cg_shellshock <duration> <filename?>` (0x6c794c).
- A file goes through the loader 0x40d660, which every shock takes: it formats
  `shock/%s.shock` and reads the rawfile. A missing one prints `couldn't open
  '%s'.` (0x6c1e84, by 0x4fcc80, which puts `^1Error: ` before it) and loads
  `shock/default.shock`; with that missing too a second line prints, and the
  command starts nothing. `DB_FindXAssetHeader` (0x489570) returns 0 for a
  missing rawfile, type 0x1f (0x48985a).
- The loader puts the file into the 60 `bg_shock_*` dvars (27 of the table at
  0x729710, one a sound channel) through 0x56d540. That resets them all, and
  returns 0 when the file leaves one out, after an `ERROR: the following dvars
  were not specified in file '%s'`; the command then starts nothing. The nine
  files of `common_mp` and `mp_crash` name all 60 (VERIFIED, the rawfiles).
- 0x40d770 then builds record 0 (0x7323f0) from the dvars, `cg.time` (0x794460)
  becomes the start (0x79e828) and `atof` * 1000, rounded to nearest, the
  duration (0x79e82c). Both lie in the block `CG_Init` clears
  (cod4-map-cycle.md 6.1).
- So a duration alone plays the file loaded last. `CG_Init`'s graphics load the
  configstrings' shocks and then `hold_breath` (0x43ef5e, a drop when it is
  missing), so until a file is named that is `hold_breath`: no sound, no kick,
  no mouse caps and a blur of 1 ms, which shows nothing.
- `cg_shellshock_load <name>` (0x42ac10) runs the loader alone: it starts
  nothing, and the next `cg_shellshock <duration>` plays the file.
  `cg_shellshock_save <name>` (0x42ac50, 0x40db60) writes the dvars as they
  stand to `shock/<name>.shock`: with the dvars, a tool for making shocks. The
  27 dvars are cheat-protected (flags 0x80, 0x40aec6..0x40b799).

vcod: `cod4_shock::command`. It has neither the dvars nor the two commands
beside it: naming the file in `cg_shellshock` does what `_load` is for. A mod's
file that leaves a dvar out plays with the dvar's default, where 1.7 starts
nothing.

## 9. The action slots

`default_mp_controls.cfg` (`localized_code_post_gfx_mp.ff`) binds `n` to
`+actionslot 1` (night vision), `5` to `+actionslot 3` (the grenade
launcher), `6` to `+actionslot 4` (C4, claymore and the hardpoints) and
`7` to `+actionslot 2`. VERIFIED (the rawfile). `_class.gsc` makes slot
3 `altMode` on a primary with an alt (`setActionSlot(3, "altMode")`)
and slot 1 `nightvision`; the server sends `actionSlotType[0..3]` and
`actionSlotParam` (cod4-netfields.md). VERIFIED (the script).
`+actionslot` (`iw3mp.exe` 0x457960, the handler its registration
stores at 0x42af49) acts on the press. It does nothing without a next
snapshot or when that snapshot's `otherFlags` lacks 4 (`POF_PLAYER`,
0x4579a3), while the weapon drops (`weaponstate` 3 or 4, 0x457974), on
a `PMF_RESPAWNED` or `PMF_FROZEN` body (`pm_flags` 0xc00, 0x457986),
with weapons off (`weapFlags` 0x80, 0x457996) and inside 250 ms of the
last press that acted (0x4579b2). It tests no vehicle bit. A `weapon`
slot (type 1) selects its weapon when held and not in hand; pressed on
the selection it goes back to the last primary selected (0x79e6ac,
written by the select at 0x458f7d) when that is held and another
weapon, else to the next weapon (0x4576d0). An `altMode` slot (type 2,
0x4578b0) does nothing in states 2..4, else selects the selection's
alt (+0x540 of its def), else the alt of the next held weapon after the
selection with no `inventoryType` and an alt, looked for with ammo
first and then without (0x457630). `nightvision` (type 3) puts 0x40000
in `cg.extraButtons` (0x84ca8c), which the next cmd carries once. A
press that acted stamps the clock, and a `weapon` slot that acted adds
0x20 while `eFlags` 0x300 is set (0x457a9a..0x457ab5). VERIFIED (the
disassembly). vcod takes the first next primary with an alt without
the ammo pass, and keeps its last primary from the selection at each
press, not from every select. INFERRED (vcod's design). vcod
(`play::cod4_input::Cod4Input::action_slot`, `take_extra`) does the
rest; the selected weapon goes in the cmd's weapon byte, which the
server's pmove switches to (cod4-combat.md 10.3,
`the_grenade_launcher_fires_its_grenade`). VERIFIED (the gate
`play::cod4_input::tests::cod4_input_action_slot_picks`).

### 9.1 The weapon cycle's gates

- `weapnext` (0x4573f0) and `weapprev` (0x4574b0) do nothing without a next
  snapshot, under `pm_flags` 0xc00 (`PMF_RESPAWNED`, `PMF_FROZEN`), under
  `weapFlags` 0x80, inside `cg_weaponCycleDelay` ms (record 0x8c62f4) of the
  stamp 0x79e6a8, or when the snapshot's `otherFlags` lacks 4. Past them they
  stamp `cg.time` (0x794460) and call the cycle 0x4576d0, which also wants
  `pm_type` under 7 (0x4576e2). VERIFIED (the instructions).
- The select 0x458f10 stamps 0x79e6a8 before it compares the weapon, and so
  does `CG_Respawn` (0x446012). VERIFIED (the stores).
- The cycle 0x4576d0, from the selection (0x79e6a4): an alt mode
  (`inventoryType` 3) selects its base weapon (`altWeapon` +0x540), or 0
  when that is not held (0x457510); another `inventoryType` but 0 selects
  the last primary (0x79e6ac) while it is held; else it walks the held
  weapons by index from the selection (an empty hand from 1), wrapping,
  past `inventoryType` 1, 2 and 3, and past those without rounds when its
  third argument is set. Back at the start it selects 0 if the selection is
  no longer held. VERIFIED (the instructions).
- vcod: `Cod4Session::key_effect`, off the newest snapshot, and
  `cod4_input::primary_cycle`. `+actionslot` shares the flag tests
  (`cod4_input::weapon_keys_live`).

## 10. Out of ammo

- `CG_EntityEvent`'s EV_NOAMMO (0x43633b) plays the weapon's
  `emptyFireSound`, `emptyFireSoundPlayer` in the player's view (+0x190,
  +0x194), unless the weapon is `clipOnly` (+0x500) or
  `cancelAutoHolsterWhenEmpty` (+0x508); in the player's view it then
  calls `CG_OutOfAmmoChange` (0x457560, at 0x436376). VERIFIED (the
  code).
- `CG_OutOfAmmoChange` does nothing from `pm_type` 7 on or for a weapon
  with `cancelAutoHolsterWhenEmpty`; an empty hand with
  `weaponLatestPrimaryIdx` held selects that; an alt mode
  (`inventoryType` +0x13c = 3) whose base weapon (`altWeaponIndex`
  +0x540) is not held selects nothing (the alt mode check,
  0x457510, which prints `Player is holding alt-mode weapon "%s", but
  does not posses it's original, "%s".`), one whose base weapon has
  ammo selects it, and otherwise the primary cycle (0x4576d0, both arguments 1)
  runs (9.1), the rounds being clip 0x7947d0 plus reserve 0x7945d0.
  VERIFIED (the code).
- So the M16's grenade launcher (`gl_m16_mp`, `inventoryType` 3, not
  `clipOnly`) clicks `weap_dryfire_pistol_plr` on its last round, as
  pmove raises EV_NOAMMO when clip and reserve read 0 after the shot,
  and goes back to the rifle (`m16_gl_mp`). VERIFIED (the zone's def;
  the code). vcod runs it on the predicted ring's EV_NOAMMO
  (`Cod4Session::out_of_ammo_change`, the selection going out in the
  next cmd); the empty-hand arm is left out. Gate:
  `cod4_out_of_ammo_picks_as_cg_out_of_ammo_change`.


## 11. The hardpoint vehicles

What 1.7's cgame does with an airstrike's jets (`ET_PLANE`, 13) and the
helicopter (`ET_HELICOPTER`, 12), and what vcod does
(`cod4_vehicles`, `play::cod4::scene::visual`). The script's own effects and
sounds (`_hardpoints.gsc`, `_helicopter.gsc`) ride the events of
cod4-effects.md and cod4-sound.md.

### 11.1 Retail

- A plane is drawn as a script mover: `CG_ProcessEntity` updates its
  compass entry and falls into `CG_ScriptMover`, its `index` model in
  its bind pose. INFERRED. Its jump-table slot is the script
  mover's in `CG_ResetEntity` too (iw3mp.exe 0x44d2eb: `eType` 6 and 13
  both index case 3 of the byte table at 0x44d550, 0x44d4d6). VERIFIED
  (the table).
- A helicopter is a vehicle: `CG_VehProcessEntity` poses and draws it.
  INFERRED. Its model is `un2`'s, `index` 0. VERIFIED
  (`play-1.7-hardpoint.txt`, cod4-gsc.md 3.2).
- Its anim tree is the cgame's own, `"helicopter"` (0x6c82fc) with one
  clip, `bh_rotors` (0x6c8308), built in `CG_GetHelicopterAnims`
  (0x432ae0). VERIFIED (the strings and their pushes). On the DObj's
  creation an `eType` of 12 (`cmp ecx,0xc` at 0x435288) sets that clip's
  goal weight 1.0 over a 0.2 s blend at rate 1.5 (the floats at 0x70b198
  and 0x70b4e0). VERIFIED (the constants). That the clip then runs on
  the client's clock from the DObj's creation is INFERRED.
- A snapshot without the helicopter or the mounted gun does not start its clips
  again. `CG_SetNextSnap` frees no DObj of an entity that leaves (0x44df7e..
  0x44e0ca: its marks, its bolted effects), and `CG_ResetEntity` keeps the one
  there is (the gun's arm 0x44d490, the helicopter's 0x44d4ff). The DObj goes (0x423a60) with a change of model or `eType`
  (0x435180..0x4351da), a client that left the server (0x44d7b6) and the level
  (0x4405b5, 0x4405c9). VERIFIED (the instructions). vcod's `Cod4Vehicles`
  forgets its clocks once an entity is not drawn for a frame, and a gap inside
  one frame changes nothing, as in retail.
- The pose controllers lerps `lerp.u.vehicle`'s `bodyPitch`,
  `bodyRoll`, `gunPitch` and `gunYaw` between the two snapshots, and
  `CG_VehPoseControllers` turns `tag_body` by the body's pitch and roll,
  `tag_turret` by the gun's yaw and `tag_barrel` by the gun's pitch and
  a spin that firing winds up. INFERRED.
- The vehicle effects step's helicopter arm (from 0x44f568, `eType` 12) plays
  the rotor wash and the damage stage's smoke. INFERRED (the code's
  flow).
  - The wash's trace: a 0.5 box (0x70b42c, 0x6be648) 1200 down
    (0x70bb50) from the entity's `trBase`, mask 0x831 (0x44f5e1).
    VERIFIED (the constants).
  - Its effect: `treadfx/heli_water` (0x6cc040) where the surface type
    is 20 (`0x1400000` at 0x44f6d8), else `treadfx/heli_dust_default`
    (0x6cc024), on the ground point, its forward up. VERIFIED (the
    strings, the compare); the forward is INFERRED.
  - Its interval: `(int)(((dist - 350) / 850 * 0.1 + 0.05) * 1000)` ms
    after a hit (350, 850, 0.1, 0.05 and 1000 at 0x70b7c0, 0x70bb40,
    0x70bb38, 0x70ae08, 0x70af28), 1000 ms after a miss (0x44f62e).
    VERIFIED (the constants).
  - The smoke: none at stage 3 (`cmp [esi+0x1a0],3` at 0x44f712); stage
    0 `fire/fire_smoke_trail_L` and 1 `smoke/smoke_trail_black_heli` on
    `tag_engine_left`, 2 `smoke/smoke_trail_white_heli` on
    `tag_engine_right` (the media at 0x84f2a4, 0x84f2a0, 0x84f29c,
    registered at 0x43f0f8..0x43f0ae); the next 50 ms on (0x44f7ba).
    VERIFIED (the code's loads and constants).
  - Each smoke puff is bolted to its tag (`FX_PlayBoltedEffect`).
    INFERRED.
- `CG_FireWeapon`'s helicopter arm (`eType` 12) plays the weapon's
  world flash bolted to the helicopter's own `tag_flash`, ejects its
  brass, and winds the barrel's spin up by `heli_barrelRotation`; a
  player's shot flashes on his held weapon instead. INFERRED
  (`EV_FIRE_WEAPON` passes `tag_flash`).
- The two timers read `Sys_Milliseconds`, not the server's clock.
  INFERRED (the call at 0x44f701).
- An entering plane or helicopter takes its `eventSequence` as already
  played (0x44d4e6 and 0x44d4ff store it). VERIFIED (the code). The
  airstrike's `playPlaneFx` puts its four `playFxOnTag`s (the
  afterburners on `tag_engine_left` and `_right`, the contrails on the
  wingtips) on the plane in the frame that spawns it. INFERRED (the
  stock script). On retail those four reach the client in the plane's
  first snapshot: `play-1.7-planefx.txt` (`cod4_lnxded` 1.7, `war` on
  mp_crash, the probe gsc `fixtures/gsc/plane_fx` beside one idle
  `cod4_probe`) has the jet whose four `playFxOnTag`s ran in its spawn
  frame enter at 42450 with `eventSequence` 4 and the ring four
  `EV_PLAY_FX_ON_TAG` (56) with parms 1..4 (the `jet_afterburner` and
  `jet_contrail` tag pairs), and the jet whose four came 0.5 s later
  enter with an empty ring and `eventSequence` 4 at 43000. VERIFIED
  (the capture). So a client first seeing a stock jet in that snapshot
  takes its trails as played and draws none; a jet already in view when
  its effects come plays them. INFERRED (the capture over 0x44d4e6).
  vcod's `walk_snapshot` replays no entering plane's ring, and
  vcod-server sends the same rings on the same snapshots:
  `cod4::planefx_ab` holds both jets' entering rings and the late one's
  change time to retail's. VERIFIED (the gate, ours).
- There is no doppler: no alias flag carries one (cod4-sound.md 2) and
  `iw3mp.exe` holds no `doppler` string. VERIFIED (`strings`). That the
  engine has none is INFERRED.
- The helicopter's `playLoopSound` (`mp_cobra_helicopter`,
  `mp_hind_helicopter`) is its `loopSound`; the jets' loops ride
  `script_origin`s linked to them (`play_loop_sound_on_entity`); the
  sonic boom, the impacts and the crash's sounds are `playSound`s, each
  an `EV_SOUND_ALIAS` temp entity at the entity (the script sound start, INFERRED). The explosion that ends the crash is `playFx`'s
  `EV_PLAY_FX` temp entity. INFERRED (`Scr_PlayFX`).

### 11.2 vcod

- Both types draw their model (`play::cod4::scene::visual`); a helicopter's is
  `un2`'s, or `index` from a vcod-server that sends it there.
- A helicopter is posed: `bh_rotors` (`vcod_cod4::anim::ENTITY_CLIPS`,
  loaded with the player clips) at rate 1.5 from its first drawn frame
  on the render clock, its weight eased in over 0.2 s, and the four
  controllers as local turns on the clip's pose
  (`Cod4Vehicles::place`). The barrel's spin is left out.
- The wash and the stage smoke run on the fx clock at the intervals
  above (`Cod4Vehicles::heli_fx`). The wash traces the clip map
  from the drawn origin, not the older snapshot's `trBase`, and meets
  no entity.
- `EV_PLAY_FX_ON_TAG` reads `CS_EFFECT_TAGS` (1698) + parm, `"%02d%s"`,
  and bolts the effect to the named tag of the entity's drawn model
  (`cod4_fx::effect_on_tag`, `Cod4Vehicles::bolt`); a model without the
  tag plays nothing. Any drawn model's tags pose: the bind pose, the
  helicopter's posed one, or a player's (`Cod4Players::bolt`; our own body:
  16.4).
- A helicopter's shots flash on its posed `tag_flash` and eject on its
  `tag_brass` (`Cod4Client::draw` adds both to the frame's weapon tags,
  as it does a mounted gun's). With no tag kept the flash falls back to
  56 units over the origin, by the rotor, pointing up. On the retail
  capture the
  posed `vehicle_cobra_helicopter_fly`'s `tag_flash` sits 194 units ahead
  of its origin and 185 under it, its forward 0.86 along the body's.
  VERIFIED (`retail_hardpoint_capture_draws_and_poses_the_vehicles`,
  ours). The capture's helicopter fires no round, so the flash itself
  is pending a human's look.
- The sounds riding an entity follow it into the mixer's step
  (`Cod4Client::entity_positions`): a drawn model's drawn origin,
  anything else's position trajectory at the drawn time.
- The helicopter's compass entry is `cod4_radar`'s (cod4-hud.md 15.7).
  Left out: the wash's and smoke's lighting and the rotor blur's look,
  which a human checks.

## 12. The depth of field

What 1.7 blurs by depth, and what vcod does (`cod4_dof`,
`Cod4Client::depth_of_field`, the renderer's `DofPass`).

- `r_dof_enable` is registered at 0x62cc46 (a bool, default 1, flags 1),
  `r_dof_tweak` at 0x62cc8d (a bool, default 0, flags 0x80), and the
  tweak's floats after it: `r_dof_nearBlur` (default 6, 4..10),
  `r_dof_farBlur` (1.8, 0..10), `r_dof_viewModelStart` (2, 0..128),
  `r_dof_viewModelEnd` (8, 0..128), `r_dof_nearStart` (10, 0..1000),
  `r_dof_nearEnd` (60, 0..1000), `r_dof_farStart` (1000, 0..20000),
  `r_dof_farEnd` (7000, 0..20000), `r_dof_bias` (0.5, 0.1..3), each
  value and domain read off the floats the code loads (0x6bdf6c,
  0x70bbd8, 0x700c0c, 0x6c6300, 0x70bae8, 0x70b9b0, 0x70bc64, 0x6be648
  and their neighbours). VERIFIED (the disassembly).
  `r_znear_depthhack` defaults to 0.1 (0x62a46b, the float at
  0x6b72dc). VERIFIED (the disassembly).
- 1.7's `.vision` files carry no depth of field; it comes from the
  playerstate's `dofNearStart` .. `dofViewmodelEnd` (the netfields,
  `setDepthOfField` writing six of them) and the sight. VERIFIED (the
  netfield table, cod4-netfields.md). The spawn writes `dofNearBlur` 6
  and `dofFarBlur` 1.8 (cod4-gsc.md 9). VERIFIED (live). That it leaves
  the view model pair 0 is INFERRED (the capture lists no other `dof*`
  field).
- `CG_UpdateSceneDepthOfField`: with any of the four
  scripted distances set the frame takes the six fields; else
  `CG_UpdateAdsDof`. Off the sight (`fWeaponPosFrac` 0, alive) near
  0..0, far 5000..5000, near blur 6, far 0, which draws nothing. Up the
  sight the targets are near 1 to `nearEnd`, far from `farStart` to four
  times it, blurs 6 and 0: `nearEnd` 256 and `farStart` 2500 with no aim
  assist target on screen, `nearEnd` cut to 30 short of what an 8192
  capsule trace along the view meets (mask 0x806c31, at least 1), and
  `farStart` raised to it. Between the hip and the sight the values
  lerp by `fWeaponPosFrac`; fully up (or dead) each eases half the way
  per frame, at least 1, at most 50 (near) or 400 (far) or 0.1 (blurs)
  per 50 ms (`CG_UpdateAdsDofValue`). `CG_AddViewWeapon` sets the view
  model pair to the playerstate's lerped toward the weapon's
  `adsDofStart` and `adsDofEnd` (WeaponDef +2160 and +2164, the weapon
  file's keys at those offsets) by `fWeaponPosFrac` (0x456e98..0x456ed2).
  VERIFIED. vcod runs these with no aim assist targets and the trace
  through the clip map's world only.
- The easing above is read off the code: the targets and the caps are at
  0x4521b0..0x4526a4, the step (half the gap, at least 1, at most the cap
  times the frame over 50 ms) at 0x4520d0. VERIFIED. It eases off whatever
  `cg.refdef` held, and that is the hip's six values on a demo's first drawn
  frame with the sight already up: retail's memory (0x797660, eight floats)
  read near blur 6 from the first sample on, near end 178, 217, 236.5 and
  far start 3350, 2950, 2725 at 50 ms a frame. VERIFIED (live). So the gun
  is blurred in full at once.
- The easing's clock is `cg.frametime` (read at 0x4524d6, times 0.001).
  VERIFIED (the code). So nothing moves in a demo held by `cl_freezeDemo`, and
  a level's first frame, whose frame time is the whole server time, takes half
  the way at once. A held first frame of a dead player is therefore sharp where
  the running demo blurs the ground and the body. VERIFIED (retail's pictures).
- `R_UsingDepthOfField`: a view model range over a unit, a
  near range over a unit, or a far range over a unit with a far blur.
  INFERRED. `R_SetDepthOfField` takes the tweak's dvars under
  `r_dof_tweak`, the cgame's under `r_dof_enable`, else zeroes. INFERRED.
- The chain is `code_post_gfx_mp`'s techniques, their shaders read off
  the bytecode (`--example techset_shaders code_post_gfx_mp <set>`,
  `tools/re/d3d9dis.py`). VERIFIED (bytecode):
  - `dof_downsample.hlsl` (resolved scene and `floatZ` in): a quarter
    target each way (its taps 0.25 of a target pixel off, two scene rows
    apart), colour the mean of 4x4 scene pixels, alpha the most of
    `min(saturate(eqScene.x z + eqScene.z), saturate(eqViewModel.x (-z)
    + eqViewModel.z))` over their 16 depths: `floatZ` is negative on the
    view model, so it reads its own equation there.
  - A gaussian of that into `postEffect0`, sigma `nearBlur / 4` at
    640x480 scaled by the scene's height (0x63bb57 and 0x6517a0, the
    weights at 0x650e70). VERIFIED (the instructions).
  - `dof_near_coc.hlsl`: colour the unblurred quarter's, alpha
    `2 max(blurred, own) - own`; `small_blur.hlsl`: four bilinear taps
    half a pixel out.
  - `postfx_dof.hlsl`: the scene sharp, its small blur (four bilinear
    taps at (0.5, -1.5) and its turns, 4/17 each, the centre 1/17), the
    quarter's medium and the gaussian's large colours, mixed by
    `saturate(coc * dofLerpScale + dofLerpBias)`; `coc` the quarter's
    near blur, widened by `saturate(eqScene.y z + eqScene.w) *
    eqViewModel.w` where `z` is under 1500000.
  - The constants (0x63bcf0, VERIFIED; the view model's equation and the
    lerp scale also live, on an M4's sight at 800x600):
    the scene equation off the near and far ranges and `viewParms.zNear`,
    the view model's off its range and `r_znear_depthhack`, `w` the far
    over the near blur to the bias; the small and medium fractions
    `(1.4 or 3.6 * 480 / height / nearBlur) ^ r_dof_bias`, the lerp
    scale `(-1/s, -1/(m-s), -1/(1-m), 1/(1-m))` and bias `(1, m/(m-s),
    1/(1-m), -m/(1-m))`.
- The view model draws in the depth range 0..1/64 and the scene in 1/64..1
  (0x631fb0; the float at 0x70aed0), so no grass blade or wall covers the
  gun. VERIFIED (the code). vcod's scene keeps 0..1 and the gun takes
  0..1/4096 of a float depth buffer: what stands within 0.001 units of the
  near plane at 4 can still cover it.
- `floatZ` under the view model's slice reads the gun's depth off its own
  planes, negated, so in vcod a world surface within that 0.001 reads as the
  gun.
- Left out: the aim assist targets' ranges, the killcam's hold
  (`CG_KillCamEntityEnabled`), `r_dof_tweak` and its dvars, the
  traced entities. The look is pending a hand check.

## 13. The gunner's view

What the cgame does for our own view while we man a gun (`eFlags`
0x300, `viewlocked_entNum` the gun; the server's side is cod4-gsc.md
9.2).

- `CG_CalcTurretViewValues` is iw3mp.exe 0x4507b0: under the predicted
  playerstate's `eFlags & 0x300` (0x794524) it puts the eye on the gun's
  `tag_player` (the error at 0x45081d is "Turret has no bone:
  tag_player"), and under `viewlocked` 2 (0x794a0c) with third person
  off adds `crandom()` (0x55efb0) times the gun weapon's
  `vertViewJitter` (`WeaponDef` +0x7f0) to the drawn pitch
  (`refdefViewAngles`, 0x79b698), then `crandom()` times
  `horizViewJitter` (+0x7ec) to the yaw. VERIFIED (the instructions).
- `CG_mg42_PreControllers` is iw3mp.exe 0x432be0: the gun we man
  (`eFlags & 0x300` and `viewlocked_entNum` == its number at 0x794a10)
  takes `refdefViewAngles` (0x79b698) as its view angles; any other gun
  lerps its `gunAngles` pitch and yaw. Both lerp the third angle, the
  barrel's spin. Then the anim: our own gun's goal is anim 1 always, any
  other gun's anim 2 while its `lerp.eFlags` 0x40 is set, else 1
  (0x432d8b..0x432dba). VERIFIED (the instructions). Anims 1 and 2 are
  the weapon's `idleAnim` and `fireAnim` (0x432a40 reads `WeaponDef`
  +0x54 and +0x5c, cod4-gsc.md 9.2.3.3): our own gun does not play its fire anim on retail either.
  VERIFIED (the instructions). The turret arm 0x446810 turns `tag_aim`
  and `tag_aim_animated` by `AngleDelta` of the view against the gun's
  angles for our gun, by the lerped angles for the rest, and `tag_flash`
  by the spin and that yaw (cod4-gsc.md 9.2.3.3). VERIFIED (the
  instructions).
- `EV_FIRE_WEAPON_MG42` (`CG_EntityEvent`, INFERRED) shakes
  the camera (`CG_StartShakeCamera(0.05, 100, origin, 100)`) and fires
  through `CG_FireWeapon` on the gun's `tag_flash`: for the gun our
  playerstate mans, the flash step plays the weapon's `viewFlashEffect`
  and the fire sound is the player's; the client-side round
  (`DrawBulletImpacts`' `ET_MG42` arm) leaves `tag_flash` along the tag
  with the file's `playerSpread`.
- Trap: the predicted gunner's view comes out of `PM_UpdateViewAngles`' turret
  arc in 0..360 (`AngleNormalize360`, cod4-pmove.md), so 15 up reads 345. A
  camera that clamps its pitch before it is normalized to -180..180 holds that
  at 89 down, and the view jumps when the mouse pushes past the arc.
- The map zone's `weapon_saw_mg_setup` (mp_backlot, mp_carentan) names
  `,mc/mtl_weapon_saw`, a stub; the material whole, its
  `mc_l_sm_r0c0s0` techset and `weapon_saw_col`, is in `common_mp`.
  An entity model's stub material comes from the zone that holds it
  whole (`cod4_fly::add_whole_material`); the stub alone draws the gun
  black. VERIFIED (the zones).
- vcod poses every gun with its weapon's `idleAnim` and
  `fireAnim`, decoded for a `weapClass` 7 weapon
  (`cod4_fly::WeaponModels::gun_anims`), before the controllers turn
  it: the goal is the idle for the gun our view mans and the fire for
  another while its `lerp.eFlags` 0x40 is on, set at full weight over
  0.1 s (the float at 0x6b72dc pushed at 0x432dc8, VERIFIED), the clip
  restarting from its first frame when it becomes the goal (vcod's).
  `cod4_live_saw_gunner_view`
  runs a spectator beside the gunner who poses gun 393 so and sees the
  fire anim take over while it fires, move its bones against the
  controllers-only pose, and give way to the idle after. VERIFIED (ours).
  That it looks right is pending a hand check.
- Left out: the jitter riding into our own gun's pose.

## 14. The kicks: recoil, the damage kick, the landing dip

Code: `crates/client/src/play/cod4_kick.rs` (state and steps), the
session's scene (`play::cod4`), `cod4_damage` (the hit), `cod4_client`
(the drawn view) and `cod4_viewmodel` (the gun). Addresses are
`iw3mp.exe` 1.7. Gates: `play::cod4`'s
`cod4_live_recoil_rides_the_cmd_and_the_server_takes_it`,
`cod4_live_landing_dips_the_eye_and_the_gun` and
`cod4_live_blast_pulses_the_overlay_and_points_an_icon_at_it` (its
damage kick), each a client joined to vcod-server's `war` on mp_crash.

### 14.1 The recoil

- `BG_WeaponFireRecoil` is 0x41a7b0, called from `CG_FireWeapon` at
  0x457d2e only when `cg.nextSnap->ps.otherFlags & 6` and the event's
  entity is the playerstate's client (0x457cc7..0x457cdc), with
  `vGunSpeed` 0x79e78c and `kickAVel` 0x79e748. VERIFIED (the calls and
  pushes). It reads the `WeaponDef` at the field table's offsets:
  `adsGunKickReducedKickPercent` +1756 (0x6dc) and the hip one +1828
  (0x724) while `weaponRestrictKickTime` (ps+0x50) is over 0, the ads
  view kick +1792..+1804 at a `fWeaponPosFrac` of exactly 1, the hip one
  +1864..+1876 otherwise; the gun kick's ads (+1760..) or hip (+1832..)
  ranges; each draw `rand() * (1/32768) * (max - min) + min` off the
  CRT's `rand` (0x670622); `kickAVel` = (-pitch, yaw, -yaw / 2) times the
  reduced share, the gun's speeds added to. VERIFIED (0x41a7cd..
  0x41a9f8). Which of the two gun ranges a frac between 0 and 1 takes is
  INFERRED (the sight fraction at or under 0); vcod's shared
  `Recoil` takes the sight's above 0.
- `CG_KickAngles` is 0x44fe20: 5 ms slices of `cg.frametime`, per axis a
  centring speed of the held weapon's `adsViewKickCenterSpeed` (+0x710)
  above a frac of 0.5, else `hipViewKickCenterSpeed` (+0x758), 2400 with
  no weapon (0x70b670), a move against the kick cut to 0.06 (0x70aef0),
  the angle clamped to 10 (0x6bdf70) and stopped at the centre.
  VERIFIED. These are CoD1's numbers, so vcod steps 1.7's kick with
  `play::recoil::Recoil`.
- `CG_DrawActiveFrame` runs it when `cg.nextSnap->ps.otherFlags & 4`
  (0x4529fb) and otherwise zeroes `kickAVel` and `kickAngles` (0x79e748..
  0x79e75c, 0x452a10). VERIFIED. `CG_DrawActive` hands `kickAngles` plus
  `offsetAngles` (0x79e760) to the client (0xc84f98, 0x42f831..0x42f89f),
  and the cmd's angles are `ANGLE2SHORT(cl.viewangles + those)`: the
  two floats summed on the x87, times the double 182.04445 (0x70afb0)
  plus the double 0.5 (0x70ace8), then 0x68b360 (`fstp QWORD`,
  `cvttsd2si`) truncates the double, masked to 16 bits (0x463aa9..
  0x463acf). VERIFIED (the instructions). The loop runs `esi` from
  0xc84f98 to 0xc84fa4, three floats, so the roll (`kickAVel`'s
  `-yaw / 2`) rides the cmd with the pitch and yaw. VERIFIED (the
  instructions). So the kick turns the aim: the
  server reads it off the cmd like a mouse turn, and the prediction draws
  it for the same reason. vcod adds all three of `Cod4Kick::view_kick`
  to the cmd's view (`play::cod4::cmd`) and makes the cmd with
  `vcod_cod4::net::conn::cmd_angles` off the float difference from
  `delta_angles`. vcod's view is not retail's `cl.viewangles`, which
  piles up the mouse unwrapped, so the helper wraps the difference into
  0..360 first; where retail's is negative the truncation toward zero
  gives up to a short more than vcod's. INFERRED (Q3's `cl.viewangles`).
  The view a `delta_angles` change moves wraps as a plain float, off the
  short grid: the grid's truncation moved the cmd a short off the one
  the server pushed the delta for, and the wire sends a negative delta
  a short nearer zero (`angle16_sent`), so the SAW gate's barrel held
  at 44.9945 past its arc, not retail's 45. VERIFIED (the gate, ours).
  `Cod4Session::turn` wraps the mouse's turn the same way: through the
  grid a turn under a short a frame truncated back and a still negative
  view crept toward 0 (`a_turn_under_a_short_a_frame_adds_up`).
- Order: vcod steps the kick in the scene by the cg time's change, then
  takes the frame's own fire events (the predicted ring's, else the
  snapshot's), so the cmd the next step builds carries the stepped kick,
  as retail's `CL_Input` reads the last `CG_DrawActive`'s. INFERRED
  (`CG_DrawActiveFrame` order).
- The M16's hip pitch range is -30..60 a second, so a kick may go down as well
  as up.
- Left out: the CRT `rand` is shared with every other caller, so the
  draws are vcod's own sequence (INFERRED); `offsetAngles` (the
  vehicle's, 0x79e760) is 0.

### 14.2 The damage kick

- `CG_DamageFeedback` (0x445d00): `kick = damageCount * bg_viewKickScale`
  clamped to `bg_viewKickMin`..`bg_viewKickMax`, 0.2, 5 and 90 (the
  dvars at 0x734ae4, 0x734a8c and 0x734b74, registered at 0x4095c9..
  0x4096e5). VERIFIED. With yaw and pitch both 255 the pitch is `-kick`
  and the roll 0 (0x445d5c); else the hit's direction
  (`AngleVectors(pitch / 255 * 360, yaw / 255 * 360)`) dotted with the
  view axis' forward (0x797624) times `kick` is `v_dmg_pitch`
  (0x79e738), and minus its dot with the left (0x797630) times `kick`
  `v_dmg_roll` (0x79e73c); `damageTime` (0x79e718) takes
  `cg.snap->serverTime`. VERIFIED (0x445d75..0x445f59).
- The scale's domain is 0 to 1, the other two's 0 to 90, all three cheats (flags 0x80).
  `bg_viewKickRandom` (0.4, 0 to 1, 0x40973b) is registered and never read: 0x734b6c, its
  pointer, is stored once and loaded nowhere. VERIFIED (a scan of the binary). A script's set
  moves the drawn kick alone; the game reads its own for the gun's (cod4-combat.md 3.2).
- The axis is the last frame's drawn one, kicks and shake included: the frame
  (0x452780) takes the next snapshot at 0x452866 and works out its view after it, at
  0x45296c. VERIFIED (the calls). It is so in a demo too, where a new snapshot itself
  brings the hit (0x44e275). VERIFIED (the 1.7 client on a demo of a recorder at yaw 90
  hit from four sides: from the left and the right the view rolls, from the front and
  behind it pitches under the red flash). vcod: `Cod4Damage` keeps the last frame's `Level::drawn_view`.
- `BG_CalculateView_DamageKick` (0x41b8b0): with a `damageTime`, factor
  `1 - frac / 2`, times `1 + frac / 2` under a sight's overlay
  (`overlayReticle`, +0x438); under 100 ms `GetLeanFraction(t / 100)`,
  then `1 - GetLeanFraction(1 - r)` for `r = 1 - (t - 100) / 400` while
  `r` is over 0; pitch and roll each times it. VERIFIED (the constants
  0.5, 100, 400 and 2 at 0x70ace8, 0x70b0e0, 0x70b398, 0x70ae50). It
  turns `refdefViewAngles` only (0x4500f8 from
  `CG_OffsetFirstPersonView`), never the cmd. VERIFIED. That function
  returns at once on a gun (`eFlags & 0x300`, 0x450063), so a gunner's
  view takes no damage kick and no landing dip; vcod skips both there.
  VERIFIED (the branch). A gunner's rounds ring `EV_FIRE_WEAPON_MG42` on
  the gun's entity, not his playerstate (cod4-gsc.md 9.2), so
  `CG_FireWeapon`'s `isPlayer` test fails and no recoil kicks his view;
  vcod takes only the playerstate's own fire events. INFERRED. vcod: `Cod4Kick::sway`
  (section 17).
- `BG_CalculateWeaponPosition_DamageKick` (0x41b2b0): factor
  `k = frac / 2 + 0.5`, deflect over `100 k` ms, return over `400 k`,
  under a sight's overlay `k (1 - frac * 0.75)` (0.75 at 0x70b0c8);
  pitch `+ f * v_dmg_pitch / 2`, yaw `- f * v_dmg_roll`, roll
  `+ f * v_dmg_roll / 2`. VERIFIED (0x41b2b0..0x41b3c3).
- The blast gate's frag lies at yaw 90 from a view at yaw 0: the view
  rolls right by 4 degrees or more, pitches under 1.5, and is level
  again within the frame loop's 3.5 s. VERIFIED (the gate, ours).

### 14.3 The landing dip

- The own `EV_LANDING_*` sets `landChange` (0x7975f4) to minus its parm
  and `landTime` (0x7975f8) to `cg.time` (0x435e43); a hurt landing's
  dip is `(h - 12) / 26 * 4 + 4` truncated, at most 24 and only when
  over 0, for the height `h = (bg_fallDamageMaxHeight - MinHeight) *
  parm * 0.01 + MinHeight` and only past 12 (0x435eb7..0x435f3e, the
  constants 12, 26 and 4 at 0x70b238, 0x70b6d0, 0x70b340). VERIFIED.
- `CG_OffsetFirstPersonView` (0x4502b2): `t = cg.time - landTime`; over
  0 and under 150 the eye goes down `landChange * t / 150`, from 150 to
  450 `landChange * (1 - (t - 150) / 300)`. VERIFIED (0x70b8a8,
  0x70b8a0, 0x70b010). The gun (0x455500): a quarter of it,
  `landChange / 4 * t / 150` under 150, `* (450 - t) / 300` under 450,
  on the world's up. VERIFIED. vcod turns that up into the view's frame
  for its view-space offset.
- The gate jumps in place: the landing's change is a unit or more, the
  eye drops at least half of it under its rest and is back to 0.01.
  VERIFIED (the gate, ours).

### 14.4 Pending hand check

The look is pending a hand check: a burst at the hip and up the sight (the view
climbs and settles, the gun spring jumps), a frag going off beside you
(the view rolls away from it for half a second, the gun swings), and a
jump and a drop off a roof (the eye and the gun dip).

## 15. An entity's hidden parts

- A script model's `hidePart(tag)` sets the tag's bone bit in its
  `s.partBits` (cod4-gsc.md, the walk capture), and the client draws the
  model without each surface whose `XSurface.partBits` meet them, as a
  view weapon's `hideTags` (4.2). INFERRED (`R_SkinXModel`, the DObj's hide bits off the entity's `partBits`).
- `_destructible.gsc` (`common_mp`) builds each destructible's parts at
  the setup and hides every later state's tag (`hideapart`); a part's
  state change hides its tag and shows the next state's. Of the sedan's
  windows the states are the intact glass on `tag_glass_<w>`, the
  cracked on `tag_glass_<w>_d`, then nothing; of its lights the lamp and
  its `_d`. VERIFIED (the rawfile).
- mp_crash's `vehicle_80s_sedan1_red_destructible_mp` LOD 0 carries all
  four glass layers (`mtl_80s_econ_glass_outside`, `_inside`,
  `com_glass_shattered_outside`, `_inside`); the setup's ten `_d` tags
  give `partBits` 0x242a, 0x92480000, 0, 0, the bits retail's snapshots
  carry for every sedan of the spectator capture, and under them only
  the intact pair is left; a window broken to its second state (its tag
  hidden, its `_d` shown) keeps only the shattered pair. VERIFIED
  (`weapon_view::a_destructible_sedans_parts_keep_one_glass_pair`, the
  zone; `play::cod4` `retail_sedans_draw_with_their_hidden_parts`, the
  capture).
- Trap: without `partBits` every sedan draws both glass pairs over each other,
  inside and out (cod4-client-perf.md 15).

### 15.1 An entity with `eFlags` 0x20

`CG_ProcessEntity` (0x435440) calls a handler by `eType` (the table at
0x435590), and each one that draws a model returns first for `eFlags` 0x20:
`eType` 0 (0x432823), 1 and 2 (0x445370, 0x445525), 3 (0x4328b2), 4
(0x432e93), 6 and 13 (0x43370d), 11 (0x432de6), 12 and 14 (0x44f7d3). VERIFIED (the
instructions). So a hidden entity that is still sent for its loop
(cod4-gsc.md 9.5) draws no model and no shadow. vcod: `Visual::Hidden`.

## 16. The third-person view

Addresses are `iw3mp.exe` 1.7's. `cg` is 0x74e338: the refdef's view
origin is +0x492e0 (0x797618), its axis +0x492ec (0x797624),
`refdefViewAngles` +0x4d360 (0x79b698) and the predicted playerstate
+0x4613c (0x794474), whose fields sit at their netfield offsets
(`vcod_cod4::net::fields`).

### 16.1 The dvars

- `cg_thirdPerson` is a bool, default 0, flags 0x80 (`DVAR_CHEAT`),
  "Use third person view", kept at 0x748638 (0x43cd7c..0x43cdbf).
  VERIFIED (the instructions, the strings at 0x6caa88 and 0x6caa70).
- `cg_thirdPersonRange` is a float, default 120 (0x70b2c0), 0 to 1024
  (`fldz`, 0x70ba70), flags 0x80, kept at 0x8c6304 (0x43ccb1..0x43cd2a).
  VERIFIED (the instructions, the floats, the name at 0x6caa08).
- `cg_thirdPersonAngle` is a float, default 0, -180 (0x70b728) to 360
  (0x70b4c8), flags 0x80, kept at 0x8c9408 (0x43cd13..0x43cd81).
  VERIFIED (the instructions, the floats, the name at 0x6caa5c).
- All three go through `Dvar_RegisterNew` (0x56c350): the name in `eax`,
  then the type (0 bool, 1 float), the flags, the description, the
  16-byte value and the 8-byte limits on the stack. VERIFIED (the
  `add esp,0x24` after each call and the stores before it).

### 16.2 When the view is in third person

`cg.renderingThirdPerson` (0x794470) is set by 0x451d70, called at
0x451e05 and 0x452960:

- 1 when `cg_thirdPerson`'s value byte (+0xc) is set, or when the `pm_type`
  of the playerstate the pointer at 0x74e35c names (+0x10, the
  playerstate's +4) is 7 or more; else 0 (0x451d70..0x451d92).
  VERIFIED (the instructions). That the pointer is `cg.snap` is
  INFERRED (the same pointer's +0xe8 is compared as the drawn client,
  +0xdc of a playerstate at +0xc). The kill capture's target reads
  `pm_type` 7 from its death at 48000 until the killcam at 50000.
  VERIFIED (`play_dump` of `play-1.7-kill-target.txt`).
- Also 1 when the client info of `cg.predictedPlayerState.clientNum`
  (0x794550; client infos at 0x839270, 0x4cc each) holds +0x4c0 other
  than 0x3ff and +0x4c4 of 0 (0x451d97..0x451dbc), and when 0x79e864 is
  set and `cg.predictedPlayerState.killCamEntity` (0x794d14, the
  playerstate's +0x8a0) names an entity (0x3ff none) whose centity byte
  +0x1c0 is set (0x451dc2..0x451deb). VERIFIED (the instructions). That
  the first is a vehicle seat and the second an entity killcam is
  INFERRED; 1.7's stock MP spawns no vehicle a player rides.

### 16.3 The camera

`CG_CalcViewValues` (its tail 0x451b36..0x451cc0) builds the view origin
from the predicted origin, runs the gunner's view (0x4507b0, section
13), and then, unless third person, 0x450050 (0x451c69..0x451c77); it
sets the axis from `refdefViewAngles` (0x5635c0) and, in third person,
calls 0x44fb20 last (0x451c97..0x451ca5). VERIFIED (the calls). 0x450050
is `CG_OffsetFirstPersonView`, section 17: the view height, bob, lean,
landing dip, sway and kicks. So in third person none of those move the
view.

0x44fb20 (`CG_OffsetThirdPersonView`), each step VERIFIED (the
instructions and the constants):

1. The view origin's z gains the playerstate's `viewHeightCurrent`
   (+0x118; 0x44fb34..0x44fb42).
2. The focus angles are `refdefViewAngles`' pitch and yaw. With
   `pm_type` 7 or more both the focus yaw and the camera's yaw are the
   playerstate's `stats[1]` (+0x14c) as a float (0x44fb7a..0x44fb8e),
   the dead yaw `player_die` writes toward the killer. The focus pitch
   is held to 45 at most (0x70b320; 0x44fb92..0x44fba9).
3. The focus forward is the focus angles' (roll 0), each angle times
   the double 0.01745329238474369 (0x70b2d0) stored as a float and its
   `fsincos` stored as floats (0x44fbab..0x44fc4c); the focus point is
   512 (0x70ba78) along it from the view origin (0x44fc50..0x44fc7a).
4. The camera starts at the view origin plus 8 in z (0x70ae88;
   0x44fc7e..0x44fc94). The camera's angles are `refdefViewAngles` with
   the pitch halved (0x70ace8) and `cg_thirdPersonAngle` taken off the
   yaw (0x44fc98..0x44fcad); 0x563460's first vector of them (angles
   in `edx`, the forward, right and up out), times
   `-cg_thirdPersonRange`, moves the start (0x44fcb6..0x44fcf8).
5. 0x44fa00 traces it in: `CG_TraceCapsule` (0x459ef0) from the view
   origin to that point with the box -4..4 (0x6cdda4, 0x6cddb0), the
   playerstate's `clientNum` (+0xdc) passed, mask 0x811. At fraction 1
   the camera is the point; else the point at the fraction of the way is
   raised by `(1 - fraction) * 32` (0x70b120) and traced to again from
   the view origin, and the camera is that trace's fraction of the way
   (0x44fa37..0x44fb08). The trace's end position is never read: both
   are lerps of the start and end.
6. The camera's pitch becomes `atan2(dz, max(dxy, 1)) * -57.2957763671875`
   (0x70bb30) of the focus point less the camera (0x44fd04..0x44fd88),
   and 0x5635c0 rebuilds the axis (+0x492ec) from those angles.
   `refdefViewAngles` itself keeps the view's: only the axis turns.

That 0x563460 is `AngleVectors` and 0x5635c0 `AnglesToAxis` is
INFERRED (their arguments and use).

### 16.4 Our own body

- `CG_AddPacketEntities` (INFERRED name) sends the centity at 0x7973d8
  through `CG_ProcessEntity` (0x435440) when the snapshot playerstate's
  `otherFlags & 6` is set (0x452af0..0x452b6d); `CG_ProcessEntity`'s
  `eType` 1 arm (the table at 0x435590) is 0x445370, which returns for
  `eFlags` 0x20 or 0x20000, and for the entity whose number is the
  snapshot playerstate's `clientNum` under `otherFlags & 6` unless
  `cg.renderingThirdPerson` is set (0x44537e..0x4453b7). VERIFIED (the
  instructions). That 0x7973d8 is `cg.predictedPlayerEntity`,
  `BG_PlayerStateToEntityState` of the drawn playerstate, is INFERRED.
- The server never sends the drawn playerstate's own entity: the kill
  capture's shooter (client 1) is sent entity 0 and never entity 1.
  VERIFIED (`play_dump` of `play-1.7-kill-shooter.txt`). So a dead
  player's own body (`eFlags` 0x20000) is not drawn; his corpse is the
  snapshot's `ET_PLAYER_CORPSE`.
- An effect on a tag of the player whose view it is plays on his body in first
  person too. `CG_EntityEvent`'s `EV_PLAY_FX_ON_TAG` arm (0x4371eb, 0x435b80,
  0x435a90) looks the tag up in the DObj of the entity's number and plays the
  effect bolted to it (0x4a1610), with no test of the view. The bolt's pose
  (0x4a4be0) wants the centity's valid byte (+0x1c0), and the snapshot code
  builds our own from the playerstate and sets it (0x44dcf6, 0x44dd0a). Each
  frame the prediction puts that centity at `cg.predictedPlayerState.origin`
  with its state's angles, pitch included (0x447997..0x4479d3). VERIFIED (the
  instructions). `CG_Player` alone steps the anims (0x407300), past its
  first-person return, so there the body stands in no anim: INFERRED. vcod:
  `Cod4Session::first_person_body`, posed at the bind and only while an effect
  rides it.
- 0x457010 (`CG_AddViewWeapon`, INFERRED name) returns before the view
  weapon under `cg.renderingThirdPerson` (0x45704e). VERIFIED (the
  instruction). The own shots' tracer start is cod4-effects.md 12.3.
- 0x456d00 sets its flag at `[esp+0x18]` only for the entity whose
  number is the snapshot playerstate's `clientNum` under `otherFlags & 6`
  with `cg.renderingThirdPerson` clear (0x456d0d..0x456d38). VERIFIED
  (the instructions). That the flag picks the view weapon over the
  world model for the shot's flash and eject is INFERRED.

### 16.5 vcod

`third_person::camera` is 16.3. The vehicle-seat and entity-killcam arms
of 16.2 are left out.

## 17. The first-person view's offset

`CG_OffsetFirstPersonView` (`iw3mp.exe` 0x450050, `cg` 0x74e338 in `edi`),
VERIFIED (the instructions and the constants) but for the names:

1. It returns at once for `cg.snap`'s `pm_type` 5 (0x450056), before the
   view height, and on a gun (`eFlags` 0x300, 0x450063). So the
   intermission's view stands at the origin itself.
2. `BG_CalculateViewAngles` (0x41bf10) works the offsets out and they are
   added to `refdefViewAngles` (0x4500fd..0x450138). It runs four parts in
   order: the damage kick (0x41b8b0, 14.2); for a weapon with an
   `overlayReticle` (+0x438) the idle drift (0x41ba20) and the walk bob
   (0x41bc10), each times `fWeaponPosFrac`; the sight's view bob
   (0x41bdf0), for a weapon with an `adsViewBobMult` (+0x44c) off a gun.
   The arithmetic is the server's 0x806523e, part for part
   (cod4-combat.md 3.2). The drift's scale is times `holdBreathScale`
   (ps+0x5d4) too, and so is the step of its clock: a held breath stops
   the scope.
3. The eye: `viewHeightCurrent` on z, `BG_GetVerticalBobFactor` (0x41aa40)
   on z, `BG_GetHorizontalBobFactor` (0x41ab00) along the right of the
   angles as just turned (roll included), both at `bg_bobMax`
   (0x734afc); the landing dip (14.3); `AddLeanToPosition` (0x5728c0) with
   the turned yaw, 16 and 20; z held 8 over the feet (0x450375). The bob
   cycle and the speed are worked out once a frame (0x451b36..0x451b53,
   `BG_GetSpeed` is 0x414d80), and the gun reads the same speed.

- **The idle factor** (`cg` +0x49290) is handed in by value: the eased one
  is dropped, and only `CG_AddViewWeapon` writes one back (0x45734d), whose
  easing stands still up a scope. The server does the same: gclient
  +0x3148 is read at 0x80a5eb2 for the view's half, again at 0x80a5fda for
  the gun's, and written from the gun's at 0x80a6110. VERIFIED (the loads
  and stores of both binaries). So the factor up a scope is the one the
  hip left: crouching with the scope up does not steady it.
- **The clock** (`weapIdleTime`, `cg` +0x503f4) is stepped by both halves
  and zeroed with the factor at 0x446139 and 0x446145, in `CG_Respawn`.
  VERIFIED (the instructions).
- **The gun** hangs on `ps.viewangles`, not on the turned view:
  `CG_AddViewWeapon` multiplies its axis onto theirs (0x457256..0x457276),
  while its place is off the turned view's axis and origin (0x4551f0 on
  `cg` +0x50460, which 0x4508ff..0x450989 copies from the refdef). So the
  damage kick, an earthquake and the sight's bob move the picture and not
  the barrel. `cg.gunPitch` and `gunYaw` are that axis's up a sight
  without an overlay, else the turned view's (0x45728f..0x45730b).
  VERIFIED (the operands).
- **Unpredicted**, `CG_InterpolatePlayerState` (0x446fb0) copies
  `cg.nextSnap`'s playerstate and lerps `bobCycle` (up through 256, the
  step truncated), `aimSpreadScale`, origin, velocity, view and delta
  angles, `viewHeightCurrent`, `leanf` and `fWeaponPosFrac`. VERIFIED
  (0x447010..0x447233).
- The view weapon is lit from the feet raised by `viewHeightCurrent` and
  leaned (0x456dd7..0x456e1d): no bob and no dip. VERIFIED (the
  instructions).

vcod: one port, `vcod_cod4::pmove::aim` (`AimState::view_offsets`,
`view_origin`), which the server's rounds leave by. The clock and the
factor are the predictor's, stepped by the cmd as the server's are, past
the frame's own cmd (`Predicted::aim`); a view with no prediction steps
them by the frame (`Cod4Kick::sway`), as the gun's always are. So the view a frame draws is
the one the next cmd's round leaves along, but for `tag_camera`'s turn (17.1).
`cod4_live_a_scoped_round_leaves_along_the_drawn_view` holds an M40A3's
rounds, strafing and with the breath held, to the frame's drawn view and
eye. VERIFIED (the test). The look is pending a hand check.

### 17.1 The view rides `tag_camera`

0x450890, called at 0x451c92 once the refdef has the kicks and the
earthquake and before the third-person offset and the fov. VERIFIED (the
instructions):

1. It does nothing for `pm_type` 4 and 5, on a gun (`eFlags` 0x300), in
   third person (0x794470), without a view weapon (the offhand 0x794554
   under `weapFlags` 2, else 0x79455c), or without its DObj.
2. It copies the refdef's axis and origin to 0x79e798..0x79e7c4. The gun's
   place hangs off this copy, so the turn does not carry the gun along.
3. It poses the view weapon's DObj there and writes the bone `tag_camera`
   (the string id at 0x1406f3a, read by 0x434070) into the refdef's axis
   (0x797624) and origin (0x797618). The pose is the one the last frame's
   `CG_AddViewWeapon` left: the anims step later in the frame.

It has no weight or limit of its own: the anim tree's blend gives both. The
playerstate's angles stay as they were, so the player's own bullets
(cod4-effects.md 12) and his cmds do not turn. The compass and the crosshair
read the refdef's angles.

The stock hands' clips (every weapon of `common_mp`, each node sampled at 41
times): the bone is at the view through the idles and the hip shots, and at the
first and last frame of nearly every clip that moves it (the exceptions start
2.2 degrees off, the M4 with a launcher, or 0.1). VERIFIED. The knife's two
clips (nodes 7 and 8) turn the view by at most 17.5 and 26.7 degrees and move
it 2.5 and 1.6 units; a reload (9, 10) turns it 3 to 14 degrees, the SAW's
most, and moves it at most 1.2 units, but not at all for the shotguns, the bolt
actions and the USP; a raise or a drop (13 to 21) 1.4 to 6.9 degrees on the
AK-47, the G3, the M14 family, the Dragunov, the C4 and the launchers. The
shots down the sights (28 to 30) and the grenades' clips never move it.

The shellshock's kick comes after it (0x44c730, called at 0x451cb2) and turns
only the refdef's axis, so the gun and the sight's overlay (0x4308c0, centred by
0x42ff80) move on the screen against it. VERIFIED (the calls and the stores).

vcod: `Cod4ViewFrame::camera` and `Cod4Client::turn_to_camera`. CoD2 1.3 has
the same function (cod2-hud.md 17.5).
