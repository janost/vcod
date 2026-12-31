# CoD 1 xanim format (version 14)

The byte layout of a CoD 1 animation clip. Facts are VERIFIED unless a line carries its own label. Every `xanim/*` entry in the shipped pk3s (2957 clips) decodes to exactly EOF. The format has no length prefixes, so ending on the last notetrack byte is the check every layout rule below passed.

- Parser: `crates/common/src/xanim.rs`. Pose: `crates/common/src/skeleton.rs`.
- This doc covers the flag-0 layout. The flagged variants (loop, delta, both) and the frame-index widening are decoded in `player-model-anim-system.md`, "xanim v14 header flags".
- Little-endian; `cstr` is NUL-terminated.

## 1. Layout (flags == 0)

```
u16 version                 // 14
u16 frame_count             // >= 1; 161 is the largest viewmodel clip, 256 the largest u8-indexed clip
u16 bone_count
u8  flags                   // 0 plain, 0x1 loop, 0x2 delta (root motion), 0x3 both
u16 framerate               // 30 for every viewmodel clip
u8[ceil(bone_count / 8)]    // bitset A: bit i set = negate bone i's first rotation key
u8[ceil(bone_count / 8)]    // bitset B: bit i set = bone i uses "simple" one-component rotation keys
bone_count x cstr           // track names, e.g. "tag_torso", "kar98_bolt"; bit index order matches
per bone, in name order:
  u16 rot_count             // <= frame_count
  if 1 < rot_count < frame_count: u8 frame_index[rot_count]   // ascending
    // rot_count == frame_count: implicit indices 0..frame_count-1
    // rot_count <= 1: constant or empty track, no index list
  rot_count x key:
    simple bone: i16 z                  // q = (0, 0, z / 32768, w)
    full bone:   i16 x, i16 y, i16 z    // q = (x, y, z) / 32768, w derived
  u16 trans_count           // <= frame_count, same index-list rule
  trans_count x f32[3]      // local bone position offset, see below
u8 note_count               // notetracks ("fire", "reload done", ...)
note_count x { cstr name; u16 frame }
```

- In floats the dequantization matches `xmodelparts`: `q_xyz = v / 32768.0`, `q_w = sqrt(max(0, 1 - x^2 - y^2 - z^2))`. The clamp is needed (largest observed `|xyz|^2` is 1.00003). The engine rebuilds `w` in integers; see "Rotation keys as the engine rebuilds them".
- A simple bone keys one i16, the quaternion's Z. Read as Z, the `viewmodel_kar98mp_idle` finger keys equal the hands' `xmodelparts` bind locals (0.0 degrees apart); read as X they land 6 to 114 degrees off. In the 48-bone kar98mp clips the simple bones are the forearms, every finger and `kar98_bolt`, all single-axis rotators.
- The parser refuses a flag value above 3; none occurs in the corpus.

## 2. Flag extensions, in brief

Decoded in `player-model-anim-system.md`.

| Flag | Effect | vcod |
|---|---|---|
| 0x1 loop | `frame_count + 1` key positions; the extra one repeats frame 0 to close the loop | folded into `XAnim::frame_count`, so key indices stay in `0..frame_count` and `duration()` is the loop period |
| 0x2 delta | one nameless track between the header and the bitsets, shaped like a bone track with yaw-only i16 rotations (root motion) | `XAnim::root`; the mounted gunner's body placement (`cod11-turrets.md` section 7) and the script's `getMoveDelta` and `getAngleDelta` (`cod11-gsc-object-model.md` 23.10.1) read it |
| 0x3 | both | |

Whatever the flags, the sparse frame-index list is u8 while the highest index fits a byte and u16 above that (`frame_count > 256` in the parser, loop key counted).

## 3. Timing

Duration is `(frame_count - 1) / framerate`, which reproduces the weapon-file timings: `viewmodel_kar98mp_fire` has 11 frames, 0.333 s, against `fireTime 0.33`; `ADS_up` 10 frames, 0.3 s, against `adsTransInTime`. A looping clip wraps over `frame_count - 1`; a one-shot clamps to its last frame and holds.

kar98mp clips (frames / tracks): idle 1/48, fire 11/48, lastshot 11/48, rechamber 32/48, reload 78/48, ADS_up 10/1, ADS_down 17/1, pullout 10/48, putaway 11/48. The two ADS clips animate only `tag_torso`, which moves the grafted gun with the hands (`xmodel-v14-format.md`).

## 4. The sight layer

A viewmodel's hip position is not its bind pose. Every `adsUpAnim` opens and every `adsDownAnim` closes on `tag_torso`'s hip placement, and `adsUpAnim` closes on the sight placement. For `kar98k_mp`, `tag_torso` translates by (5.98, -3.10, -3.39) at `viewmodel_kar98_ADS_up` frame 0 and `viewmodel_kar98_ADS_down` frame 12, and by (3.66, -0.26, -0.51) at `ADS_up` frame 10 (VERIFIED, both clips). VERIFIED (every `weapons/mp/*` file's named clips): no idle, fire, reload or raise clip of a rifle, pistol or submachine gun keys `tag_torso`; the stock grenades key it in every clip and ship no ADS clips; `panzerfaust_mp` keys it in `altDropAnim` only. A rig that draws only the main clip leaves `tag_torso` at its zeroed bind: the gun sits 6 units behind the hip and 3 up and left, the receiver in the camera's face.

In `cgame_mp_x86.dll` (1.1) the viewmodel anim tree has 21 nodes (0x30034cf0, trap 0x84 on the `"VIEWMODEL"` tree). VERIFIED (the instructions): the function at 0x30034240 sets a goal weight (trap 0x8c) of 1 on node 0x13 and 0 on node 0x14, or the reverse, each with a goal time of 0.5 s and rate 0, then sets node 0x13's time (trap 0x91) to the value at 0x30207214 and node 0x14's to 1 minus it. 0x30207214 is the predicted playerstate's `fWeaponPosFrac`. VERIFIED (the instructions, 0x30034450..0x3003448a): it runs every frame for a weapon with `aimDownSight` (def `+0x2cc`) alone, for node 0x13 when `pm_flags` has 0x20, but for node 0x14 in `weaponstate` 5 while `weaponTime` is over `adsReloadTransTime` (def `+0x3d4`). 1.5 (0x30035d12, 0x30035b00) and UO (0x30042d82, 0x30042b50, nodes 0x16 and 0x17) do the same.

Nodes 0x13 and 0x14 are `adsUpAnim` and `adsDownAnim`. Their weights cross over half a second whatever `adsTransInTime` is: in `CoDMP.exe` the setter 0x488e80 stores a goal time of `|goal - weight| * 0.5` and the step 0x485da0 moves the weight by `dt` over it, a straight line of 2 a second. VERIFIED (the instructions). Both clips hold the fraction's own place, the hip at `adsDownAnim`'s end and the sight at its start, so a gun going up leaves the down clip's way for the up clip's bit by bit: the garand is raised in 0.28 s, at 56% of the up clip. VERIFIED (pictures, m1garand and springfield in demos at 100 and 20 frames a second, 1.1 and UO): the gun is within 2% of retail's blocks in every picture of the way up and down; with one clip at full weight 10 to 18% were off.

A weapon without `aimDownSight` has no sight layer, though its file names the clips: UO's `flamethrower_mp`. VERIFIED (the instructions; every `weapons/mp/*` file). vcod: `weapon::sight_up`, `viewmodel::SightWeights`, and `ViewWeapon::pose`, which blends the layer with the main clip ("United Offensive's rigs" below).

VERIFIED (the instructions): the view weapon's frame (0x300371f0) first picks the clip off `weapAnim` (0x30034420, called at 0x3003758b), then its draw (0x30036cf0) moves every anim on by `cg.frametime` (trap 0x95 at 0x30036e61) and poses the gun. So the frame that starts a clip already shows it one frame in. VERIFIED (pictures, m1garand shots in a demo at 20 and 100 frames a second, 1.1 and UO): the gun is kicked in the frame the ammo count drops. VERIFIED: live play runs the same code, `CG_DrawActiveFrame`'s one call at 0x30033e04; no picture of retail live was taken. vcod: `weapon::ViewAnimClock::clip` moves on by the frame it is asked in.

VERIFIED (the instructions): no clip blends into another. 0x300341b0 gives the new clip a goal weight of 1 and the other 17 a weight of 0, both in 0 s, and the array at the weapon's +0x8 is each clip's rate. But `weapAnim` 0 waits: 0x300344b9 asks trap 0xb4 (`CoDMP.exe` 0x487d10) of nodes 1 to 0x12 whether the clip is finished, and while one still runs it stores -1 as the last `weapAnim` and leaves the tree alone. So a shot, a raise or a reload plays to its end before idle starts, though the state it belongs to is over. Every other `weapAnim` cuts in at once, and a clip that ended holds its last frame until the value changes (a looping one runs on, by the clip's own flag). 1.5 (cgame 0x30035d80) and United Offensive (0x30042dfb, nodes 1 to 0x15) do the same. VERIFIED (pictures, five m1garand shots in a demo at 20 frames a second, 1.1 and UO): the gun moves for seven frames after a shot in retail and in vcod, by like amounts in each. vcod: `weapon::ViewAnimClock::clip`.

VERIFIED (the instructions): `CG_RegisterWeapon` fills those rates with 1.0 and stretches ten clips over the weapon file's times, `length / time` in ms, 0 where the time is 0 (1.1 0x30034e8b..0x30035091, 1.5 from 0x30036853, UO from 0x300437d5 with the def's fields 0x58 higher):

| Node | Clip | Time | Field, 1.1 |
|---|---|---|---|
| 4 | hold fire | `holdFireTime` | `+0x1e0` |
| 7 | melee | `meleeTime` | `+0x1e4` |
| 8 | reload | `reloadTime` | `+0x1e8` |
| 9 | reload empty | `reloadEmptyTime` | `+0x1ec` |
| 10 | reload start | `reloadStartTime` | `+0x1f4` |
| 11 | reload end | `reloadTime`, not `reloadEndTime` | `+0x1e8` |
| 12 | raise | `raiseTime` | `+0x204` |
| 13 | drop | `dropTime` | `+0x200` |
| 14 | alt raise | `altRaiseTime` | `+0x20c` |
| 15 | alt drop | `altDropTime` | `+0x208` |

So the stock rifles' melee, 833 ms long, runs in 650, and a kar98k's 367 ms raise takes 500. VERIFIED (pictures, a springfield's melee in a demo at 20 frames a second, 1.1). CoD2 does the same (`vcod_cod2::weapon::NODE_TIMES`). vcod: `weapon::clip_rate`.

VERIFIED (the instructions): the last `weapAnim` is the weapon's, not the view's. 0x30034498 compares `ps+0x3d4` with `+0x98` of the weapon's entry in the 0x198 byte records at 0x301a6940 (indexed by `ps+0xb0` at 0x3003728e); `CG_RegisterWeapon` starts it at -1 once a level (0x30034d80) and the respawn reset 0x30028a70 leaves it. 1.5 (`+0x98`, 0x30035d80), UO (`+0xa4`, 0x30042dda) and CoD2 (`+0xa0`, Mac 0x1dc3cc) do the same; CoD4 also starts the clip when the weapon differs from the one last run (`cod4-player-anims.md`). INFERRED: a spectator who follows a man again, with a `weapAnim` the gun has already played, sees it rest. VERIFIED (pictures, retail 1.1): no bolt pull 7 s after the shot. The clip moves on drawn frames alone, so one cut off by free flight or a death goes on where it was. vcod: `OnlineView::clips`, `Cod2View::anims`.

### 4.1 The hip pose against retail

A "receiver in the camera's face" pose means the sight layer above is missing; no per-weapon offset is involved. Every stock weapon file at rest (sight layer down, idle frame 0) holds `tag_weapon` 2.5 to 13.8 units ahead of `tag_view`, 2.4 to 7.8 right and 2.8 to 11.0 below (the kar98k at (4.33, -2.88, -3.84), the rifles at the short end, pistols, grenades and the panzerfaust at the long one); with the main clip alone the BAR's sits 1.7 behind the eye (VERIFIED, every `weapons/mp/*` rig through `crates/client/src/viewmodel.rs`; `every_stock_weapon_rests_ahead_right_and_below` pins it). The stand offsets play no part at rest. VERIFIED (cvar table, and the field table at 0x30075828): the cgame's `cg_gunX/Y/Z` (entries 0x30074cb4, 0x30074cc4, 0x30074cd4, all default `"0"`) and the weapon files' `standMove*`/`standRot*` fields only add motion. INFERRED (0x300362c0's branch on `standMoveMinSpeed`): the stand terms scale with speed. `cod11-combat.md` 17.4 reads the function out, `duckedOfs`/`proneOfs` included.

VERIFIED on screen: retail `CoDMP.exe` 1.1 under Wine and vcod `--walk` (an offline mode of commit 33aed57a1), both at 1024x768, put the kar98k's muzzle at the same pixel to within about 5, with the same arm and stock placement. At 16:10 both crop the gun vertically because `cg_fov` is horizontal (`xmodel-v14-format.md`, "The view fov"); that is retail's look.

Some idle clips park a part out of sight by translation: `viewmodel_mosinnagantscoped_idle` keys `k98 clip` at (120, -468, -1822) (VERIFIED, frame 0). A bounds check over a posed viewmodel mesh has to allow for it.

### 4.2 United Offensive's rigs

United Offensive's newer view rigs, the `w_*_view` gun models on `viewmodel_hands_new` (`gewehr43_mp`'s `w_ge_rfl_gewehr43_view`, `svt40_mp`'s `w_rs_rfl_svt40_view`), key `tag_torso` in every clip (idle, fire, ADS fire, reload) at one hip placement: (4.39, -2.92, -3.06) for the gewehr43 and (5.22, -3.41, -2.84) for the svt40 (VERIFIED, every named clip in `weapons/mp/gewehr43_mp` and `svt40_mp`, `pakuo07.pk3`). Their `adsUpAnim` does not close on a sight placement: `w_ge_rfl_gewehr43_view_ADSup` ends at (1.78, 3.27, 2.11) and `w_rs_rfl_svt40_view_ADSup` at (0.22, 4.40, 1.72), left of and above the eye, the gewehr43's barrel pitched 6 degrees up against idle's 9 down (VERIFIED, the clips). The mean of idle's and `adsUpAnim`'s last frame puts `tag_torso` at (3.08, 0.17, -0.47) for the gewehr43 and (2.72, 0.50, -0.56) for the svt40, on the view axis like the kar98k's (4.83, -0.26, -0.49), barrel level (vcod measurement). INFERRED (from that geometry; `uo_cgame_mp_x86.dll` not read): the cgame blends the sight node with the main clip's node at equal weight per bone, not one overriding the other. The stock 1.1 rigs cannot tell the two rules apart, since no main clip keys `tag_torso`. `ViewWeapon::pose` blends the two as sibling nodes (`PoseBuffer::blend_nodes`), with idle as the main clip while sighted; `uo_rigs_centre_the_sight_in_the_blend_with_idle` pins the muzzle within a unit of the axis sideways and 2.5 vertically.

## 5. Sampling and the translation-key gotcha

`Track::sample` lerps positions and slerps rotations between the bracketing keys, clamps outside the keyed range, and returns nothing for a channel with no keys. A rotation key replaces the local rotation outright.

A track with no rotation keys poses its bone at identity, not at whatever an earlier clip left. VERIFIED, `cod_lnxded` (1.1d): the loader stores a null key pointer for such a track (0x080b79d7, the `rot_count == 0` arm), and the sampler at 0x080b8370 tests it at 0x080b8430 and on null adds only the clip weight to the sum's `w` (0x080b8598): an identity quaternion at that weight. INFERRED (same engine code, not read out of the client): `CoDMP.exe`'s sampler does the same. The case that shows it: `viewmodel_mp44_idle` carries a `tag_weapon` track with no rotation keys (VERIFIED, the clip), and `viewmodel_mp44_pullout` turns `tag_weapon` from 82.5 degrees at frame 0 to identity at frame 12, 0.4 s (VERIFIED). `mp44_mp`'s `raiseTime` is 0.35 (VERIFIED, `weapons/mp/mp44_mp`), so the server ends the raise near frame 10.5 with `tag_weapon` still turned 4 to 6 degrees. Holding that turn through idle puts the gun about 2 units off the hands at the muzzle until a clip keys the bone again (vcod measurement, `idle_after_a_cut_raise_puts_the_gun_back_in_the_hands` in `crates/client/src/viewmodel.rs`; GitHub issue 5). `PoseBuffer::apply` poses an empty channel at identity (rotation) or the bind local (translation). A bone the clip has no track for keeps its local, which is how the `tag_torso`-only sight clips sit under the main clip.

Translation keys are offsets from the bind local position, not absolute locals. VERIFIED (the shipped player clips): they key `bip01 pelvis` with small values (-2.2 idle, -22.3 crouched, -31.0 prone) against a bind local z of 37.23. Read as absolutes the stance sinks about 39 units into the ground; read as offsets `bip01 l/r toe0` lands within about 1 unit of z = 0 across `pb_stand_alert`, `pb_combatrun_forward_loop`, `pb_crouch_alert`, `pb_crouch_run_forward` and `pb_prone_aim`. Every other translation-keyed player bone (spine, clavicles, toe0, fingers) reads the same way, as fractions of the bone's bind length. Viewmodel rigs hide this: every shipped `viewmodel_*` model has its bind local positions at exactly zero (the viewhands quirk in the xmodel doc), so offset and absolute are the same number there. `PoseBuffer::apply` does `local_pos = bind_pos + key`.

### 5.1 Rotation keys as the engine rebuilds them

VERIFIED, `cod_lnxded` (1.1d):

- The anim loader rebuilds a full key's `w` in 0x080c2598 as `0x3fff0001 - (x^2 + y^2 + z^2)` in integers (0x3fff0001 is 32767 squared): 0 when that is under 1, else its square root plus 0.5 (0x080db988) truncated to a short. A z-only key's in 0x080c264c the same way off `z` alone.
- The loader 0x080b7160 negates a key whose dot product with the one before is negative (the `< 0` test in the loop after the call that returns to 0x080b7e70), so a track's keys run continuously.
- Before that a bit per track negates its first key (the `uVar26 & 1` arms after the key rebuilds that return to 0x080b7a96 and 0x080b7dc5). That bit is bitset A, the first after the header (`puVar16`, the read pointer before the copy at 0x080b7838 takes bitset B, the z-only bits, into `__dest`). So a track's keys carry the sign the file chose, and the sampler and the node walk add them as signed (cod11-movers.md 15.7.5).
- The sampler 0x080b8370 lerps the four shorts and scales by the clip weight over 32767 (0x080db1ec) into a per-bone sum.

VERIFIED, vcod measurement, `legs_ab`'s torso gate: without the bitset, and with every sum aligned to its first contributor, ours' `bip01 l hand` turned 178 degrees off retail's through each reload's blend-out; with it, 0.13 at worst. vcod: `xanim::parse`.

INFERRED: `w` is quantized to 1/32767, so a near-half-turn key (`w` a few hundred thousandths) rebuilds up to a degree off `sqrt(1 - |v|^2)` in floats. VERIFIED, vcod measurement, `crates/server/tests/legs_ab.rs`: with the float rebuild the right foot of a steady run read 0.39 units and 0.73 degrees off retail's on the rows that sample between keys 6 and 7 of `pb_combatrun_forward_loop`, whose `bip01 r thigh` keys there have `w` 0.007 and 0.010; with the integer rebuild the worst steady row over the whole walk is 0.03 units and 0.13 degrees. vcod: `xanim::dequant`.

CoD1's notetracks are parsed (`XAnim::notes`); on the CoD1 path only the script's `animHasNotetrack` reads them. The CoD4 view weapon reads its clips' notes (`notes_crossed`, `crates/client/src/cod4_viewmodel.rs`).
