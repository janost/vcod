# CoD4 1.7: effects (`FxEffectDef`), the impact table, the event effects

How a 1.7 effect is laid out in a zone, how its sampled graphs read back,
how vcod plays it on its CoD2 effect path, and which effect each entity
event plays. Code: `crates/cod4/src/fx.rs` (the element decode),
`crates/client/src/cod4_fx.rs` (the conversion, the event arms, the
looping elements, the createfx ambience and the client-side bullets),
`crates/client/src/fx/cod4_trail.rs` (the trails);
gates: `crates/cod4/tests/fx_census.rs` and the replay gate in
`crates/client/src/play/cod4/tests/`.

## Sources

- The zones of a 1.7 install (`COD4_DIR`), walked with their bulk data;
  `cod4-fastfile.md` 10 has the `FxEffectDef` (0x20), `FxElemDef` (0xFC)
  and `FxImpactTable` load order.
- The captures of `cod4-netfields.md` 8 and 10.

A claim labelled INFERRED that names no 1.7 address is not yet confirmed
on 1.7.

## 1. `FxEffectDef`

Name 0, flags 4, total size 8, `msecLoopingLife` 12, then the looping,
one-shot and emission element counts at 16, 20 and 24 and the elements
at 28: the looping ones first, then the one-shot, then copies of the
one-shot elements of the effects its elements emit (section 15).
VERIFIED for the slots the walk follows (the
counts summed size the element array); the three roles' order is
INFERRED. mp_crash's and `common_mp`'s effects hold 1398
elements: 215 looping, 1173 one-shot, 10 emitted. VERIFIED (the census).

## 2. `FxElemDef` (0xFC)

| Offset | Field |
|---|---|
| 0 | flags |
| 4 | spawn: looping `(intervalMsec, count)` or one-shot count `(base, amplitude)` |
| 12, 20, 28 | `spawnRange`, `fadeInRange`, `fadeOutRange` (float base, amplitude) |
| 36 | `spawnFrustumCullRadius` |
| 40, 48 | `spawnDelayMsec`, `lifeSpanMsec` (int base, amplitude) |
| 56 | `spawnOrigin[3]` |
| 80, 88 | `spawnOffsetRadius`, `spawnOffsetHeight` |
| 96, 120 | `spawnAngles[3]` (radians), `angularVelocity[3]` (radians per ms) |
| 144, 152, 160 | `initialRotation` (radians), `gravity`, `reflectionFactor` |
| 168 | `FxElemAtlas`: behavior, index, fps, loopCount, column bits, row bits, entry count |
| 176..179 | `elemType`, `visualCount`, `velIntervalCount`, `visStateIntervalCount` |
| 180, 184 | velocity samples (0x60 each), visual samples (0x30 each), count + 1 of each |
| 188 | visuals |
| 192, 204 | collision mins, maxs |
| 216..224 | effect on impact, on death, emitted (names) |
| 228, 236 | `emitDist`, `emitDistVariance` |
| 244 | trail definition |
| 248, 249 | sort order, lighting fraction |

The slots at 176..188 and 216..244 are VERIFIED (the walk follows them
block-exactly, `cod4-fastfile.md` 10); the rest of the layout is
INFERRED. The sample slots hold `count + 1` samples whenever
they are not null; a runner's visual slot is null. VERIFIED (the
census).

Element types: 0 billboard sprite, 1 oriented sprite, 2 tail, 3 trail,
4 cloud, 5 model, 6 omni light, 7 spot light, 8 sound, 9 decal, 10
runner. The census meets every type but 7 and 8: 733 billboards, 23
oriented sprites, 204 tails, 5 trails, 16 clouds, 116 models, 82 omni
lights, 64 decals, 155 runners. VERIFIED (the counts); the names of 7
and 8 are INFERRED.

Flag 0x2 puts `spawnOrigin` in the effect's axes: `FX_GetSpawnOrigin`
(iw3mp.exe 0x4a5cb0) draws the offset off `fx_randomTable` (0x6bce70,
entries 6..8) over the element's ranges at +0x38..+0x4c, then `test
[elemDef], 2` either turns it through the effect's frame (0x4a5a00) or
adds it to the frame's origin (+0x10) as it stands, in the world's axes.
VERIFIED (the instructions). vcod spawns an element without 0x2 as
CoD2's `cheapOrgCalc` does (`cod4_fx::primitive`). Trap: turning every
offset through the effect's axes wheels mp_backlot's `weather/hawk`
(flags 0x11000040, an oriented sprite of `gfx_hawk`, offset (0,
-500..1000, 1000..1500), placed at (496.7, 63.3, 275.5) on angles (270,
0, 0)) at z 275.45 through a building, the offset's z on world -x; read
right it flies 1275 to 1710 units up. VERIFIED (the zone; the gate
`cod4_fx::tests::backlot_hawks_circle_over_the_town`, which fails with
the turned frame). That it looks as retail's is pending a human's look.

Other flags, INFERRED: 0x4 frustum-culled spawn; 0x30 the spawn
offset (0x10 sphere, 0x20 cylinder); 0xc0 the frame the element moves in
(0 the world's, 0x40 the effect's at its play, 0x80 the effect's now, 0xc0 one
on the spawn offset at the play; 9.1);
0x100 collides and 0x200 dies on touch (2.1); 0x1000000 / 0x2000000 the local /
world velocity graph moves it; 0x4000000 gravity; 0x10000000 a second
size of its own.

### 2.1 Collision and death on touch

The addresses are `iw3mp.exe`'s.

- An element's move is 0x4a44c0. A model element with 0x8000000 returns at
  once (0x4a44dc). With 0x100 (0x4a44e6) it goes through 0x4a4420, in steps
  of 50 ms, each a trace in 0x4a42e0; without 0x100 it moves untraced.
  VERIFIED (the instructions, 0x4a44c0..0x4a4542, 0x4a4420..0x4a44b2).
- The trace is `CM_Trace` (0x4f4d30, called at 0x4a4366) on model 0, the
  world without entities, with the element's box (+0xc0, +0xcc) under mask
  0x811, or 0xc11 when byte +0xfa is set (0x4a4309). A trace that starts
  solid, or ends at fraction 1, is no hit (0x4a436e..0x4a4387). VERIFIED
  (the instructions).
- A hit calls 0x4a3fb0, which moves the element to the contact. Without
  0x200 it reflects the velocity, scaled by the reflection factor (+0xa0,
  +0xa4). With 0x200 (tested at 0x4a403a) it skips that and starts the
  impact effect (+0xd8). 0x4a42e0 tests 0x200 again (0x4a43c9) and returns
  0, and 0x4a4a00 takes that as the element's end: it plays the death effect
  (+0xdc) if there is one (0x4a4b24..0x4a4b3d) and returns 0. VERIFIED
  (the instructions).
- No other instruction between 0x494000 and 0x4a7000 tests 0x200, so the
  bit does nothing without 0x100. VERIFIED (a search of the
  disassembly).

Stock elements, counted over every zone's own effects: the 21 multiplayer
maps and `common_mp` hold 3083 elements, 279 with 0x100, 131 of them with
0x200 too, and 33 with 0x200 alone. VERIFIED (the zones). Both bits are on
elements of `common_mp` and of 19 of the maps: shell casings, brick and mud
chunks, burning vehicle parts, snow clouds. VERIFIED (the zones). Eleven
multiplayer elements name an impact effect without 0x100
(`weather/rain_mp_cargoship`, the view hands' `shellejects/*_view`).
VERIFIED (the zones).

The box reaches at most 4 units a side of its origin on the stock
multiplayer elements. vcod plays no death effect after a touch: the one stock element with both bits and a death
effect, `explosions/wall_explosion_round`, is in no multiplayer zone. Test:
`cod4_fx::tests::only_a_colliding_element_that_dies_on_touch_ends_at_the_floor`.

## 3. The velocity graph

A velocity sample is the local frame's `FxElemVelStateInFrame`, then the
world's, each a velocity and a summed displacement (`totalDelta`), each
per axis as a base and an amplitude. In every element of the census each
sample's `totalDelta` is the last one's plus the trapezoid of the two
velocities, exactly, for bases and amplitudes both. VERIFIED (the
census, gap 0).

The runtime reads a position back as `life_ms * (totalDelta[i] + v[i] *
(u - u^2 / 2) + v[i + 1] * u^2 / 2)` at the fraction `u` into interval
`i`, the random draw scaling each axis's amplitude
(`FX_IntegrateVelocity*`; INFERRED), and the samples are the
editor's units per second over `intervalCount * 1000`
(`FX_SampleVelocity`; INFERRED).
So a velocity sample times `intervalCount * 1000` is units per second
over the element's life, and its piecewise-linear curve integrates to
the same path CoD2's `Particle::IntegrateVelocity` gives (cod2-efx.md
2.3). Gravity pulls `0.5 * gravity * 800 * t^2` down
(FX_NextElementPosition; INFERRED; a hit's velocity takes `gravity * 0.8` a ms,
0x4a407e, VERIFIED).

The local graph runs in the frame of the element's run bits (9.1): 0x4a5f30
sums the velocity times the frame's three axes (0x4a6048..0x4a60eb) under flag
0x1000000, and adds the world graph's as it stands under 0x2000000. VERIFIED
(the instructions). So under run bits 0xc0 an element flies along its own spawn
offset, outward: 145 moving elements in 61 effects of the multiplayer zones,
the sparks of every grenade among them, and under run bits 0 along the world's
axes (23 elements). VERIFIED (the zones). vcod sent both along the effect's
axis, so a blast's sparks rose as one column. Now: `Emitter::cod4_frame`, the
axis of `cod2::Live`. Test:
`cod4_fx::tests::a_grenades_sparks_fly_outward_from_the_floor_and_from_a_wall`.

## 4. The visual graph and atlas

A visual sample is a base and an amplitude `FxElemVisualState`: colour
bytes, rotation delta, rotation total, two sizes, scale (0x18).
The runtime takes the sample pair by the life fraction times the interval
count, lerped (0x496a50), with one random draw for all four colour bytes
(entry 23 past the element's seed, 0x496c30) and its own for each size: 26
for `size[0]`, 27 for `size[1]`, which only flag 0x10000000 reads
(0x496ad0). VERIFIED (the instructions). That rotation is integrated like
the velocity, in radians per ms over `intervalCount * 1000`, is INFERRED.

- The colour bytes are a `D3DCOLOR`, B, G, R, A in memory: the converter
  packs both ends with `Byte4PackVertexColor` (red to byte 2, blue to
  byte 0) (`FX_ConvertVisualSamples`; INFERRED). The m16's
  world flash light (`muzzleflashes/m16_flash_wv_a` element 0) carries
  bytes (158, 182, 255, 255), a warm light read that way. VERIFIED
  (`common_mp`).
- The amplitude's colour is the random lerp's far end, not an offset:
  `FX_InterpolateColor` takes `base * (1 - r) + amplitude * r`, where
  sizes, rotation and scale take `base + amplitude * r`.
  INFERRED. An element whose colour does not vary carries the same
  bytes in both (`grenadeexp_concrete_1`'s white smoke), and the
  concrete debris (element 3) carries base (40, 40, 40) and amplitude
  (77, 77, 77). VERIFIED (`common_mp`).

The atlas behavior's low two bits pick the first frame (0 `index`, 1 a
random frame, 2 the spawn's sequence number); 0x4 plays the whole atlas
over the life, else `fps`; 0x8 loops `loopCount` times only; the grid is
`1 << rowBits` by `1 << columnBits`. INFERRED.

`spawnRange` culls a spawn whose camera distance minus the base is
negative or past the amplitude, only when the amplitude is set
(`FX_CullElemForSpawn`, sections 5 and 18).

## 5. On vcod's effect path

`cod4_fx::primitive` turns each element into a CoD2 primitive
(`vcod_cod2::efx::Primitive`) and the fx system plays it as CoD2's:

- Sprites, oriented sprites, tails, clouds, models (as CoD2's
  model-debris `Emitter`), lights, decals and runners map to their CoD2
  kinds.
- The visual samples become the colour, alpha, size, size2, length and
  rotation-delta channels, the base as the channel curve and base plus
  amplitude as its rand curve (the amplitude's own colour for the colour
  and alpha, section 4); the velocity samples become the
  `velocity` (local) and `velocity2` (world, `absoluteVel2`) channels,
  times `intervalCount * 1000`. With the random weight drawn per
  channel, this is CoD4's `base + amplitude * random` per channel.
- A cloud (type 4) is not CoD2's: its cube is the visual state's
  `scale` and each flake `size[0]` wide and `size[1]` long. `FX_DrawElem_Cloud`
  (0x498200) puts the scale in the placement, the two drawn sizes in
  `GfxParticleCloud.radius` (+0x30, +0x34) and in `endpos` (+0x20) the
  position less the velocity's direction (0x49831a..0x498331). The backend
  (0x6464e0) takes the direction from the placement to `endpos`, so against
  the motion, times the length, onto the view's right and up (0x646340), and
  0x646400 lays the flake along it when either part is 0.001 or more, else
  upright. The test is signed, as CoD2's (cod2-materials.md 9.14), but CoD2
  takes the direction along the motion: there falling flakes stand upright,
  here they slant. `particle_cloud*.hlsl` offsets a corner by the matrix times
  `uv - 0.5`, as CoD2's. VERIFIED (the instructions, the bytecode). vcod
  negates the velocity for CoD4 (`FxSystem::clouds`).
- A flake thinner than a pixel is as bright as the mip level it samples.
  `cloud_snowflake01`'s image is `snowflake#0`, whose stored levels grow denser as
  they shrink: mean alpha 3.9 at 64, 12.5 at 16, 39 at 4 and 77 at 2 texels. It is
  the one effect material with sampler state 0x14, 4x anisotropy (cod4-world.md
  9.11); the others are 3 with nearest mips (127 materials) or 2 without mips (66).
  VERIFIED (the zones, the iwi). With the common 2x a level too small was drawn, and
  mp_cargoship's rain had a fifth more streaks than retail, whose count of clouds,
  81 to 90 alive, and of flakes, 1024 in each (0x64684d), are vcod's. VERIFIED
  (retail's memory, the instructions).
- **One size or two.** Without flag 0x10000000 the drawn `size[1]` is the
  drawn `size[0]` (0x496b1d), whatever the samples hold. So the sparks of
  `explosions/small_vehicle_explosion` (a cloud, samples 5 and 25) are
  squares, and a one-sized tail (`impacts/small_grass`, `small_gravel`,
  `explosions/grenadeexp_mud` and more) is as long as it is wide. VERIFIED
  (the instructions, the zones). vcod took `size[1]` for both before.
- mp_cargoship's `weather/rain_mp_cargoship` element 0 is a cloud of
  `cloud_snowflake01` at size (1.5, 150) and scale 1000, falling 1.54 to 3
  units a ms and drifting 0.375 along -y (VERIFIED, the zone), so it leans 7
  to 14 degrees.
- Gravity becomes CoD2's `gravity` range at -800 times CoD4's.
- An element running relative to the effect (run bits 0x80, and no other:
  section 10) rides the effect's tag (`relative`).
- A looping element's `(intervalMsec, count)` is `count` spawns in all,
  0x7fffffff for ever: every effect's `msecLoopingLife` is its looping
  elements' longest `interval * (count - 1)`, or 0x7fffffff when one
  loops for ever; mp_crash's and `common_mp`'s looping elements are 134
  finite and 81 for ever. VERIFIED (the census,
  `fx_census::looping_counts_are_spawns_in_all`). That each spawn is
  one element, the `n`th at `n * intervalMsec` past the effect's start,
  is INFERRED (`FX_SpawnLoopingElems`), as is that an update
  longer than 128 ms starts its spawns late (its
  `FX_LimitStabilizeTimeForElemDef_Recurse` arm).
- An effect that another one starts loops alike: 0x4a1e90 plays a runner's
  through `FX_SpawnEffect` (0x4a1150) as a game event does. VERIFIED (the
  instructions). 36 effects of the multiplayer zones loop and are started by
  another: `explosions/grenade_flash` (15 grains, 30 sparks), `smoke/grenade_smoke`
  (15 puffs, one every 800 ms), the fires of a burning car part and, for ever, what
  the `ambient_runners` of mp_overgrown, mp_cargoship and mp_farm start. VERIFIED
  (the zones). The fx system's chains hand such loops to the looper
  (`FxSystem::take_chained_loops`, `Cod4Effects::run_loops`). vcod used to spawn
  eight of each, with the element's own delay dropped: a grenade's orange grains
  came and went 100 ms early.
- A runner's effect starts at the runner's own time, the play's plus its delay
  (0x4a25fb..0x4a2638, handed on at 0x4a266c and 0x4a1f64), at once and also when
  that time is past. VERIFIED (the instructions).
- 1.7 keeps these times in whole milliseconds, so what is due in a frame's millisecond
  starts in that frame. vcod's fx clock is in seconds from wherever the load left it:
  `fx::sim::due` compares two of its times, and the helicopters' step counts in ms. A
  plain compare started a 100 ms delay a frame late at 50 ms a frame, and one of 250 or
  500 ms in about one run of a hundred.
- An effect that stops looping stops what it started. The effect a chain begins
  with owns every effect after it (+0x14; a runner 0x4a1f89, an impact
  0x4a3f0f). 0x4a19a0 clears an effect's loop bit (0x4a1950) and then calls
  itself on each effect in the ring that it owns. It runs when a bolted effect's
  tag or entity is gone (0x4a5097) and when an effect's own `msecLoopingLife`
  is over (0x4a4edf); a killed effect takes the ones it owns along (0x4a1ba0).
  VERIFIED (the instructions). So `explosions/grenadeexp_blacktop`, which loops
  for 90 ms, leaves one puff of its smoke's 15, and `grenadeexp_concrete_1`,
  which does not loop, leaves all of them. An effect started after its owner's
  loops ended runs on: a stun grenade's smoke starts as its can lands, 354 ms
  in, past the 90. VERIFIED (retail's memory over a demo of the four grenades:
  loop bits, elements, owners). vcod: `fx::sim::Parent::stop`; a chained loop
  on a tag keeps the tag.
- An `ET_FX` or `ET_LOOP_FX` entity that goes, or starts its effect again, ends
  its loops and those its runners started (`Cod4Effects::end_entity_loops`).
  That is for mods: no effect that a stock script gives such an entity starts one
  that loops. They are a C4's and a claymore's light (`misc/light_c4_blink`,
  `misc/claymore_laser`), Domination's flag base (`misc/ui_flagbase_*`), Old
  School's pickup rings (`misc/ui_pickup_*`) and the bomb's
  `explosions/tanker_explosion`. VERIFIED (the rawfiles, the zones). Not ported:
  loops that such an effect started through an impact, a death or an emission
  run on.

- An element spawns only from a camera inside its `spawnRange`:
  `FX_CullElemForSpawn` (iw3mp.exe 0x4a0b90) culls it when the camera's
  distance less `spawnRange.base` (elem def +0xc) is under 0 or at least
  `spawnRange.amplitude` (+0x10), and with flag 0x4 against the frustum
  at `spawnFrustumCullRadius` (+0x24); the spawn at 0x4a25b6 tests it
  while `fx_cull_elem_spawn` (registered at 0x49947d, stored at
  0x110ceb4) is on. VERIFIED (the disassembly). The stock effects use it
  as their LOD: `smoke/car_damage_blacksmoke_fire` draws its lens flare
  inside 550 and another past it, its fire sprites inside 1300 or 2500
  and a far fire from 1300 to 4000. VERIFIED (mp_crash's zone). vcod
  culls by `cod4_fx::primitive`'s `spawn_range` against the camera
  `Cod4Client::pump` hands the fx system each frame
  (`FxSystem::set_view`); before it handed none and every element of
  every effect spawned at any distance (cod4-client-perf.md 15).

Effects are keyed as the fx system's chains name them (`efx::chained_path`,
`<name>.efx`) and handed to it on the first frame
(`FxSystem::insert`); their materials join the map's material list so
the fx draw finds their images.

## 6. The event effects

What each event plays follows. The arms are `CG_EntityEvent`'s,
`CG_FireWeapon`'s and `CG_ImpactEffectForWeapon`'s, INFERRED.
That every name the replay gate meets is a zone effect is VERIFIED.

- `EV_FIRE_WEAPON` / `_LASTSHOT` / `_MG42`: the weapon's
  `worldFlashEffect` (`muzzleflashes/m16_flash_wv` for the M16) on the
  held weapon's `tag_flash`, and its `worldShellEjectEffect` (the last
  shot's `worldLastShotEjectEffect` when it has one) on `tag_brass`
  (section 10).
- `EV_BULLET_HIT`: the impact table's row by the weapon's impact type
  (0 small, 1 small exit, 2 large, 3 large exit, 4 shotgun, 5 its exit,
  6 AP, 7 AP exit, 8 grenade bounce, 9 grenade explode, 10 rocket
  explode, 11 dud), the surface's column, or for flesh (surface 7) the
  flesh column by impact flags 2 and 1; along `ByteToDir(eventParm)`.
- `cg_blood` 0 swaps a flesh hit (surface 7) for
  `impacts/flesh_hit_noblood`: iw3mp.exe registers that effect at
  0x43efd1 (stored at 0x84f288), and at 0x458ad9 the impact pick, its
  effect non-null, reads `cg_blood`'s byte (0x8c63bc + 12) and, it clear
  and the surface 7, takes the stored effect. VERIFIED (the disassembly).
  The knife's flesh hit swaps `impacts/flesh_hit_knife` (0x84f28c) for
  `impacts/flesh_hit_knife_noblood` (0x84f290) the same way at 0x458dee.
  VERIFIED (the disassembly). vcod plays no knife hit effect, so only the
  bullet's swap applies (`cod4_fx::FLESH_NOBLOOD`). That `esi` at 0x458ae5
  is the surface type is INFERRED (the compare with 7 against vcod's
  flesh column).
- `EV_GRENADE_BOUNCE`: row 8's surface column (`impacts/footstep_dust`
  for the frag's four bounces). VERIFIED (the replay gate).
- `EV_GRENADE_EXPLODE` and the rocket and custom explodes: the impact
  type's row (`explosions/grenadeexp_concrete_1`) and the weapon's
  `projExplosionEffect`. VERIFIED (the replay gate).
- `EV_PLAY_FX`: configstring 1598 + parm, on all three axes of the entity's
  angles. VERIFIED (retail's memory: `playFx` with forward (-0.342, 0.94, 0) and
  up z gave the effect and the ones its runners start the quaternion of yaw 110).
- A bullet's impact (0x458b5c, on a dynamic entity 0x48dde1) takes its axes from
  0x458810: forward the normal `n`, left the vector
  `(-n.z, n.x, -n.y)` less its share of `n`, turned about `n` by `rand() / 32768 *
  360` degrees, up `n x left`. So no two hits lean alike. An element's impact
  effect has 0x55fed0's perpendicular of the normal for its up (0x4a3ee0), an
  emitted one that of its way for its left (0x4a3651). VERIFIED (the instructions).
  vcod took all of these from CoD1's `MakeNormalVectors`, `EV_PLAY_FX` too: the
  smoke of a grenade on a wall (`smoke/grenade_smoke`, up to 170 units to its right
  and 250 up in 10 s) went into the wall, not up in front of it.
- A grenade's bounce and every explosion take no chance: 0x55fa30 gives up as
  0x55fed0's perpendicular of the normal and left as `up x n` (0x436af0, 0x436b9b,
  0x436cd8, 0x436d9b, 0x436e89). On level ground that is left -y and up x, and a
  retail client held it for all five frags of a demo, and for the smoke and flash
  their runners start. VERIFIED (the instructions, retail's memory). So elements 8
  and 9 of `explosions/grenadeexp_concrete_1`, the dark and the white wisps over the
  blast, drift to -x and -y every time, element 8 by 34 units each way in 2 s. vcod
  turned these by chance too.
- How long a frag's smoke hangs is chance: elements 16 and 17, the dark smoke near
  the ground, live 1 to 4 s (20 sprites each). Over the 479 seeds of `fx_randomTable`
  the summed alpha of one's 20 sprites 2 s in is 7.5 with a standard deviation of
  1.5. The elements' lives, alphas, sizes and places spread alike in both clients.
  VERIFIED (retail's memory, vcod's sprites). So one play of each client does not
  compare them.
- The impact table is the map zone's one `FxImpactTable`
  (`cod4-fastfile.md` 10).

## 7. The earthquake

`EV_EARTHQUAKE`'s event entity carries `lerp.u.anonymous.data[0..2]` as
float scale, float radius and int duration ms: the frag's reads 0.3, 400
and 500. VERIFIED (`play-1.7-spec.txt`; the words are 0x3e99999a,
0x43c80000 and 500). vcod shakes the drawn view with CoD 1's
`CG_ShakeCamera` (`play::quake`); that CoD4's shake is the same formula
is INFERRED. Both the start (0x423bca) and the shake (0x423d13) read
`cg.time` (0x794460), as does `CG_StartAmbient`'s fade (0x43f22d).
VERIFIED (the instructions).

## 8. The entering ring

The frag's explode does not ride the missile: entity 317 enters as an
`ET_GENERAL` at the missile's last position with `eventSequence` 1 and
`EV_GRENADE_EXPLODE` (parm 5) in its ring's first slot. VERIFIED
(`play-1.7-spec.txt`, 69350 ms). `CG_ResetEntity` replays an entering
general entity's or missile's ring from 0, unless a missile launched
over 200 ms ago (`eFlags` 0x10000), INFERRED; vcod's walk
does the same, so the explode plays.

## 9. Gaps

- Elements drawing `distortion_*` materials were left out until they
  drew through the scene copy (section 17). Such a material's colour map
  is an offset map, not a colour: `distortion_heat.iwi`
  (`gfx_distortion_heat_far`, element 0 of
  `explosions/grenadeexp_concrete_1`, a sprite growing to 397 units over
  500 ms) holds DXT5 blocks whose colour endpoints span red 24..255 and
  green 4..255 with blue 0 everywhere. VERIFIED (the iwi decoded). Drawn
  as a colour sprite it painted the frag's explosion in reds, greens and
  yellows.

- Trails (type 3) draw (section 16) and emitting elements emit
  (section 15). Sound elements (type 8) are left out, none in these
  zones.
- Spot lights (type 7): no stock MP zone holds one. Of `common_mp` and
  the 21 stock MP map zones (`*_load` aside) no element is type 7 or 8.
  VERIFIED (a scratch walk of every element of those zones). vcod still
  converts one as an omni light (`cod4_fx::primitive`): the fx system's
  lights carry a position, radius and colour and no cone, and none of
  the stock effects needs one.
- **Model elements** (type 5). `FX_DrawElem_Model` (`iw3mp.exe`
  0x498380, slot 5 of the draw table at 0x6bdb50) lerps the visual
  state's `scale` (samples +0x14 and +0x2c, the next pair +0x44 and
  +0x5c) into the draw's +0x80, draws nothing at 0, builds the axes
  (0x497cc0, with flag 0x8000000 0x498340 after it), picks the model
  among `visualCount` (+0xb1) by the spawn's random index, and adds it at
  the draw's placement (0x609380). VERIFIED (the instructions). So a
  model scales by `scale`, not by the sizes. vcod converts it with
  `scale` in the size channel, loads every model element's xmodel out of
  the zones with the entity models (`cod4_fly::entity_models`) and draws
  the fx system's models as entity instances (`Cod4Client::draw`). Its
  axes are 0x497cc0's (9.1).
- **Oriented sprites.** VERIFIED (the instructions). The draw table at
  0x6bdb50 sends type 1 to 0x497c10. It calls `FX_GenSpriteVerts`
  (0x496ef0), as the billboard's 0x497b80 does, with the axes 1 and 2 of
  the element's frame in place of the view's right and up, and axis 0 as
  the normal. The frame is 0x4a5d30's by the run bits (9.1), written to the
  draw state at +0x10 (0x4992a8). The element's angles are not read, its
  rotation turns the sprite in its plane. vcod: `fx::sim::Lay::In`.
  So under run bits 0x80 it turns with its tag. VERIFIED (films of one demo on
  the 1.7 server: `misc/ui_flagbase_gold` on four `tag_origin` models at yaw 100,
  145 and 190 and at pitch -60, each then turned by 90 degrees in 2 s, and
  `fire/jet_afterburner` on a jet at yaw 100 from behind and from the side).
- **One side only.** 1.7 draws an oriented sprite from the side its axis 0 points
  to: in that film the rings that face away are not there, and two of them come
  into view as their tags turn them past the eye. VERIFIED (the film). The
  emissive state of every sprite, tail, trail and cloud visual in `common_mp`'s
  effects (995) culls back faces (`GFXS0_CULL_BACK`, 0x8000). VERIFIED (a scratch
  walk of the zone). What is left is the side from which a triangle runs
  clockwise. `FX_GenSpriteVerts` indexes its corners 0 1 2, 2 3 0 from the bottom
  left over the top left (0x4972bd..0x497305), so a billboard always shows. So
  does a tail: its side axis is its direction x the way to the eye
  (0x497f04..0x497f42). A trail's sheets are fixed in space (16). VERIFIED (the
  instructions). vcod: the effect pass culls by `Material::cull`
  (`fx_pass::set_fx_quads`).
- **The image stands upright.** VERIFIED (the instructions). 0x496ef0 turns the
  two axes it is given, `x` and `y`, to `A = x cos + y sin` and `B = x sin - y
  cos` (the `fchs` at 0x49706f), so B points down. Its corners are `-A + B`, `-A
  - B`, `A - B`, `A + B` at (s0, t1), (s0, t0), (s1, t0), (s1, t1)
  (0x497318..0x497670), s in the high half. The billboard hands it the view's
  right and up (0x497b80), the tail the side and its direction (0x497e60). So the
  image's top row is a sprite's upper edge and a tail's head, as on CoD1 and CoD2
  (`efx-grammar.md` R5). vcod had missed the `fchs` and drew every CoD4 sprite and
  tail upside down: the splash of `explosions/grenadeexp_dirt_1` (element 11,
  `gfx_dirt_splash_inside`, no rotation, yellow in its first 100 ms) stood as a
  yellow net over the fireball. In retail its root is on the ground behind the
  fire. VERIFIED (four retail plays of one demo).
- **Sizes are radii.** VERIFIED (the instructions). The draw state's
  visual (0x496ad0) is the lerp of the samples' `size[0]` (+0xc, +0x24,
  +0x3c, +0x54) at the draw's +0x78, with no factor; `size[1]` takes its
  own draw under flag 0x10000000 (0x496840), else `size[0]`'s, at +0x7c.
  `FX_GenSpriteVerts` (0x496ef0) turns the two view axes by the
  rotation (+0x74, `fsincos` at 0x49701d), scales them by +0x78 and +0x7c
  (0x4970a9, 0x4970d4), and puts the corners at the origin less and plus
  them (0x49711b..0x497163): a sprite is `2 * size` across, a half-extent
  as CoD2's (`efx-grammar.md` R4). A tail (0x497e60) moves the centre back
  `size[1]` along its direction (0x497eaf..0x497ee1) before the same
  corners, so it runs `2 * size[1]` back from the element's origin,
  `size[0]` either side; its cull (0x497dd0) tests the far end at -2.0
  times `size[1]` (0x70b3f8). Its direction is the velocity at its age
  (0x49823c calls 0x4a5f30, normalized at 0x498244), so a tail just spawned
  has one too: the five flames of the SAW's flash
  (`muzzleflashes/saw_flshview_a`) live 20 ms, and most frames show them at
  age 0. VERIFIED (the instructions). vcod drew a tail `size[1]` long, half
  1.7's; it now converts `2 * size[1]` into the length, which CoD2's tail
  spans from its head (`efx-grammar.md` R5).
- A material draws by its zone material's stages as the map's material
  list compiles them; the lighting fraction (19) and the sort order (20) are
  applied. The distance fades (section 18) and collision against the
  world (2.1) are.

### 9.1 Model elements' axes

`FX_DrawElem_Model`'s axes (`iw3mp.exe` 0x497cc0, called at 0x4983fe)
and the draw state 0x4991e0 fills before it. The bullets are VERIFIED (the
instructions) at the addresses they name, or carry their own label:

- The draw state: `+0x44` the spawn's random index (0x49921d), `+0x48`
  the life in ms drawn off `lifeSpanMsec` (0x499250), `+0x4c` the ms
  elapsed, the life once it has run out (0x499279..0x49928d), `+0x50`
  their ratio, `+0x10` the element's frame from 0x4a5d30 (origin, then
  three axes from `+0xc`), `+0x54` the element's origin in that frame
  (0x4992ad..0x499306), `+0x8` the element, `+0xc` its def.
- 0x497c40 is the ms the angles turn by: with `r` the element's byte at
  `+2` and `rest = r / 255 * life` (the double at 0x70aea0, 1/255) and
  `d = elapsed - rest`, it is `elapsed` for `d <= 0`, `rest + 150` for
  `d >= 300` (the float at 0x70afe0, the double at 0x70ade8) and
  `elapsed - d * d / 600` between (the double at 0x70afd8, 1/600). So a
  turn slows to a stop over the 300 ms after the element came to rest,
  150 ms of turn past it.
- 0x4a6500 draws the angles: per axis `spawnAngles` (`+0x60`, base and
  amplitude) by `fx_randomTable` entries 12..14 past the index, plus
  `angularVelocity` (`+0x78`) by entries 3..5 times those ms, radians
  and radians a ms. 0x4a62f0 turns them into axes (sines of yaw, pitch,
  roll at 0x4a6310, 0x4a633b, 0x4a6368; forward `(cp cy, cp sy, -sp)`)
  and each axis into the frame: `out[i] = sum_j axis[i][j] * frame[j]`
  (0x4a63a5..0x4a64f9). 0x562980 makes the placement's quaternion of
  them; the origin is `+0x54`, the scale `+0x80` (0x497d0d..0x497d25).
- The frame, 0x4a5d30 by the run bits (flags 0xc0): 0 the world's axes
  at the origin (0x4a5d4b..0x4a5d7e); 0x40 the effect's frame at `+0x28`
  (0x4a5d84), 0x80 the one at `+0x44` (0x4a5dad), each through
  0x561100; 0xc0 a frame on the spawn offset: forward the offset 0x4a5ab0
  adds to the spawn origin, normalized, `(1, 0, 0)` when it is none
  (0x4a5df1..0x4a5e2f). Under spawn bits 0x10 (a sphere) up is
  0x55fed0's perpendicular to it (the unit axis it is shortest along,
  the lower index on a tie, less its share along it, normalized) and
  left up x forward (0x55fa30); else left is `(0, 0, 1)` x forward, or
  `(0, 1, 0)` x forward where `|forward.z|` is 0.999 or more (the double
  at 0x70b270), normalized, and up forward x left (0x4a5e55..0x4a5eac).
  `+0x28` is the effect's frame at its spawn: nothing but the spawn writes it
  (0x4a13db..0x4a13ef). `+0x44` is its frame now: each update of an effect on a
  tag (0x4a4ff0, called at 0x4a50d9 and 0x4a518d) stores the tag's origin and
  axes there (0x4a506e..0x4a508a).
- The element's byte at `+2` is 255 at the spawn (0x4a2763). The update
  0x4a4a00 sets it once, while it is 255, when the element's position
  held over the update (0x432740, an exact compare; with flags 0x100 only
  on an update that hit something, 0x4a4b6e): `ceil((ms - begin) * 255 /
  life - 0.25)` (0x4a3e90, the doubles at 0x70aee0 and 0x70b058; 0x6715d0
  runs under control word 0x1b3f, rounding up), stored truncated
  (0x4a4b9d..0x4a4bb2).
- Flags 0x8000000 on a model element (type 5 at `+0xb0`): the spawn
  makes a physics body for it in world 1 (0x4a2838, 0x4a1ff0), and the
  draw takes the body's position and orientation in place of the frame's
  (0x498340); 9.1.1 has both.

Over `common_mp` and every MP map zone, 127 distinct effects' model
elements: 73 under run bits 0x80 (52 of them colliding and turning, the
shell ejects among them), 37 under 0x40, 13 under 0xc0, 4 under 0; 14
carry 0x8000000 (cluster bombs, breakables, the copy paper box, the
watermelon). VERIFIED (a scratch
walk of the zones).

vcod (`fx::sim`, a CoD4 model element's `Cod4Pose`): the angles and the
angular velocity drawn per element off its own random stream, turned by
0x497c40's ms, in the world's axes under run bits 0, the effect's
frame under 0x40 and 0x80 (the tag's as it stands on a bolted element,
the spawn's otherwise), and under 0xc0 the frame built each draw on the
direction vcod's spawn offset took. The rest is vcod's update holding
the element's position, as 0x4a4a00 tests it. Until this, a model
element took CoD1's debris spin, 10 times too fast (CoD1's angle rate
is per 100 ms) and turned by the spawn direction under every run bit.
An element with flag 0x8000000 is no particle: it flies as a world 1
body (9.1.1). How the models sit beside retail's is pending a look.

#### 9.1.1 Physics model elements, as ported

The spawn of a type 5 element with flag 0x8000000 as a body in physics
world 1, its draw and its free, read with `objdump` off `iw3mp.exe`
1.7; `vcod_cod4::fx_phys`, and `play::cod4_physics` on the client.
`fx_randomTable` is the 479 floats at 0x6bce70, followed by its first 28
again (0x6bd5ec..0x6bd65b), so an index up to the seed plus 27 reads
through; the word at 0x6bd65c is 0. VERIFIED (the bytes). An integer
draw takes the entry's low 16 bits (`movzx` of the word):
`base + (word (amplitude + 1) >> 16)`. VERIFIED (the instructions,
0x4a20bd..0x4a20d6).

The seeds:

- The effect's seed (`FX_SpawnEffect`, effect +0x12): when 0x4a0ea0
  finds flag 0x1000 on an element of the effect, or of the effects its
  elements name at +0xd8 and +0xdc, it is `(((t 0x343fd + 0x269ec3) >>
  17) 479) >> 15` off the start time `t` (0x4a12b4..0x4a12cc); else
  `rand() 479 / 32768` (0x4a12d2..0x4a12e9). VERIFIED (the
  instructions). 0x4a0ea0's walk is 9.1.1.3. The client draws `rand()`
  off the session's CRT stream, which vcod's other effects do not draw
  from (vcod's).
- A one-shot element spawns `spawn.base` times, plus the integer draw at
  entry 19 past the effect's seed when the amplitude is set, each with
  its index as the sequence (0x4a3241..0x4a3295). VERIFIED (the
  instructions).
- `FX_SpawnElem` (0x4a25b0): the start is `spawnDelayMsec.base` plus the
  spawn time, plus, when the amplitude is set, the draw at entry 18 past
  `(296 sequence + effect seed + start) % 479`; the element's seed is
  `(effect seed + start + 296 sequence) % 479` (0x4a25fb..0x4a2660).
  The delay's draw reads the whole sequence word (0x4a2607), the seed its
  low byte (`movzx` at 0x4a263a). VERIFIED (the instructions).
- `FX_SpawnElem` refuses an element whose start plus the life drawn at
  entry 17 is not past the FX system's clock (system +0x9d0), unless the
  element names an impact, death or emitted effect (0x4a0c60, its +0xd8,
  +0xdc, +0xe0) (0x4a26e3..0x4a2710). VERIFIED (the instructions).
- The pool holds 2048 elements of 0x28 bytes. `FX_SpawnElem` takes one
  off the free list (0x4a0890, from 0x4a2719) before the delay is over,
  and with none free it warns (0x21, `FX_ELEM_LIMIT(2048) exceeded - not
  spawning fx elem`) and spawns nothing. VERIFIED (the instructions).
  vcod: `fx::sim::Slots`.

The body (0x4a1ff0, called at 0x4a2849 for type 5 with the flag):

- The frame (0x4a5d30): run bits 0 the world's axes at the origin,
  0x40 and 0x80 the effect's, through 0x561100 (9.1.1.2); 0xc0 the spawn origin (0x4a5cb0, entries
  6..8) moved by the spawn offset (0x4a5ab0), forward along that offset
  normalized (0x4076d0), `(1, 0, 0)` when its length is 0. A sphere
  offset's up is 0x55fed0's perpendicular and left `up x forward`
  (0x55fa30). VERIFIED (the instructions, 0x4a5dcc..0x4a5e54).
- The sphere offset (0x4a5bf2): 0x49f8e0's direction, `z = 2 r10 - 1`,
  `s = sqrt(1 - z z)` stored, the angle `r9` times the double at
  0x70b078 (6.2831854820251465, the float 2 pi) stored, `(cos s, s sin,
  z)`, times the radius drawn at entry 11, added in the world's axes.
  The cylinder (0x4a5ad6) turns the radius and angle through the
  effect's axes 1 and 2 and adds the height at entry 10 along axis 0.
  VERIFIED (the instructions).
- The element's origin in its frame (0x4a2220): zero under 0xc0
  (0x4a2311); under 0x40 and 0x80 the spawn origin plus offset less the
  frame's origin, taken into its axes (0x4a227c..0x4a22f6). The body's
  position is the frame's origin plus that origin in the frame's axes,
  `((o0 a0 + origin) + o1 a1) + o2 a2` stored (0x4a2021..0x4a2090).
  VERIFIED (the instructions). Element +0x18 holds that origin and then
  the body's id (0x4a21c3).
- The axes: 0x4a6500 at 0 ms (`spawnAngles` at entries 12..14, plus
  `angularVelocity` at 3..5 times the ms), 0x4a62f0's forward, left and
  up of them turned into the frame, then `AxisToQuat` (0x562980) and
  back (0x560fb0) into `Phys_ObjCreate`. 0x562980 takes the first of
  four candidates, `(m5 - m7, m6 - m2, m1 - m3, trace + 1)` and the
  three others on the diagonal's other signs, whose stored squared
  length is 1 or more (the last otherwise), over its stored square root.
  VERIFIED (the instructions, 0x562989..0x562b4c).
- The velocity (0x4a5f30) at 0 ms of the life the draw at entry 17
  gives: the graph's first two samples weighted `count (1 - u)` and
  `count u` (`u` 0 at the spawn), each axis's `base + amplitude r` at
  entries 0..2 (0x4a5ec0); the world graph under 0x2000000, the local
  one turned into the frame under 0x1000000, each times the double 1000
  at 0x70af28, added to element +0xc (zeroed at 0x4a2772). VERIFIED (the
  instructions).
- The model: the visual at `word(r21) count >> 16` (the one visual when
  there is one, 0x4a2167..0x4a2193), its own preset (+0xd4) into
  `Phys_ObjCreate` in world 1 (`edi` 1 at 0x4a21b4), its collision off
  the model (0x5a5710 at 0x4a21cc). Then `angularVelocity` at entries
  3..5, each times 1000, written over the body's spin as `(roll, pitch,
  yaw)`: +0x140 the third, +0x144 the first, +0x148 the second
  (0x4a20f6..0x4a215d, 0x4a21d1..0x4a21ef). VERIFIED (the instructions).
- No body (the pool spent) frees the element at once (0x4a2851..0x4a286f);
  the free of an element with the flag and a body destroys it in world 1
  under the critical section 0xcc12038 (0x4a2901..0x4a2927, 0x5a58c0).
  VERIFIED (the instructions). vcod frees it when its start plus life
  passes world 1's clock; that the FX update kills an element there is
  INFERRED (0x4a26ee..0x4a2710 refuses a spawn already past it).

The draw: `FX_DrawElem_Model` scales by each visual sample's `base +
amplitude r28` lerped by its draw state's weights (+0x84, +0x88), and
under the flag takes the body's pose through 0x5a6ec0 in world 1
(0x498340..0x498377, called at 0x498416). VERIFIED (the instructions).
`fx_phys::scale_at` lerps by the life fraction over the visual
intervals; that the weights are that is INFERRED.

What the port matches, `cod4::phys_ab::the_watermelon_spawned_through_the_fx_path`
on the watermelon take (cod4-gsc.md 3.6.2): `props/watermelon` played at
the dynamic entity's origin, element 3 (flags 0x0d0001d6, six spawns,
run bits 0xc0, a sphere offset of radius 10 to 16), the six bodies'
positions met by one effect seed of 479 (140, with the start time
folded in), and with it every body's position, quaternion and both
velocities equal to the take's `new` lines to the bit, each body's
visual the model 3.6.3 pinned, and the run passing 3.6.7's rule to step
170, as the bodies built from the capture do: to the bit through step
27, then within 2.5e-4 units. VERIFIED (the run, ours). The angles at
0 ms are zero in that element, so 0x4a62f0's turn rests on the
instructions alone; the 0x40 origin has its own take (9.1.1.4).

A spawn's nonzero angles, the cylinder offset, the non-sphere 0xc0 frame
and looping elements have their take, a frag on wood (9.1.1.4). Ported
on the instructions alone, no take reaching them: 0x80 origins (no stock
map or script plays an effect with them, 9.1.1.4). A body takes the
effect's own frames, never the one 0x4a30e0 lerps for a looping spawn
(9.1.1.5). Where the FX update runs against world 1's run in a frame is
read off the wood take alone: each frame's looping spawns are in world
1 at that frame's `Phys_RunToTime` entry, as vcod makes them before the
run (9.1.1.1); that the update runs on the worker threads and world 1 at
0x5fa373 under the critical section 0xcc12038 is INFERRED (the calls).
A chain's bodies are made after vcod's run. The rest of what the worlds
leave out is cod4-gsc.md 3.6.8.

##### 9.1.1.1 Chained effects and looping elements

An element's death and emitted effects start through `FX_SpawnEffect`
(0x4a1150) inside the element update that raises them: the death effect
off element +0xdc at 0x4a4684, called at 0x4a4694 from 0x4a45d0
(0x4a4a00's call at 0x4a4b3d); the emitted one off +0xe0 at 0x4a367d,
called at 0x4a36e9 from 0x4a34c0 (0x4a4770's at 0x4a4820). VERIFIED
(the instructions). The impact effect starts at 0x4a3f7d in 0x4a3ee0,
which 0x4a3fb0 calls at 0x4a4152 and 0x4a42c0 with the effect it reads
off +0xd8 (0x4a40dc, 0x4a42a7). VERIFIED (the instructions). A
runner's effect starts at 0x4a1fb3 in 0x4a1e90, `FX_SpawnElem`'s type 10
arm (0x4a2670). VERIFIED (the call). `FX_SpawnEffect` spawns its
one-shot elements at once (0x4a3220 at 0x4a1471, into `FX_SpawnElem` at
0x4a3288 and 0x4a1ff0 at 0x4a2849). VERIFIED (the calls). So a chained
effect's bodies are made in the update that started it. vcod's FX step
raises chains after the client's frame has handed its plays to world 1,
so `Cod4Client::play_fx_bodies` hands those the step started
right after `FxSystem::spawn_chained`, in the same frame. No stock
physics effect is any other's death, impact, emitted or runner effect
(9.1.1.4).

A looping element goes through `FX_SpawnElem` and 0x4a1ff0 as a
one-shot one does: nothing in 0x4a25b0 reads the element's place
(0x4a25b0..0x4a2877). VERIFIED (the instructions). Its spawns:

- Sequence 0 with the effect: `FX_SpawnEffect` calls 0x4a33b0 with the
  looping count (def +0x10) and the start time (0x4a1433..0x4a144a), and
  0x4a33b0 spawns each looping element not a trail once, sequence 0, at
  the start (0x4a33d0..0x4a340b). VERIFIED (the instructions). They come
  before the one-shot elements (0x4a1471).
- The effect's status takes 0x10000 only when `msecLoopingLife` (def
  +0xc) is not 0 (0x4a121d..0x4a1233). An update with it set
  (0x4a4e86) calls 0x4a32a0 into 0x4a30e0 for each looping element over
  `(from, to]` with the effect's start as the grid's anchor (+0x20,
  0x4a4ea4), then, when `to` less the start is past `msecLoopingLife`,
  calls 0x4a19a0, which clears the bit (0x4a4ece..0x4a4edf, 0x4a196e).
  VERIFIED (the instructions).
- 0x4a30e0 spawns sequence `k` at `start + k intervalMsec` (element +4)
  from `k = (from - start) / interval + 1` while that time is not past
  `to` and `k` is under the count (element +8), each through
  `FX_SpawnElem` at that time with `k` as the sequence
  (0x4a314b..0x4a3207). An update over more than 128 ms first moves
  `from` up to `to` less the element's longest life plus 1, the longest
  life 0x4a2fa0's sum of `spawnDelayMsec`'s and `lifeSpanMsec`'s bases
  and amplitudes (0x4a310f..0x4a3147, 0x4a2fbe..0x4a2fc7). VERIFIED (the
  instructions).
- An element's end is its start plus its life (0x4a4750), and an update up to
  that very millisecond is its last (0x4a4a56, `end <= to`): a fire's light,
  one every ms for 1 ms, is one light a frame and not two, and since all of
  these times are whole ms it always has the colour and the radius it starts
  with. VERIFIED (the instructions).

The wood take (9.1.1.4) shows the schedule: sequence 0 made in the
explosion's frame (effect +0x20, 20613, that frame's time), then each
frame's spawns whose grid time is not past the frame's time, made before
world 1 runs to it: 3, 3, 4, 3, 4, 3, 3, 4 and 2 bodies over the next 9
frames, the last (20766, 153 ms in, past the 145 ms looping life) still
spawning its due two, sequences 28 and 29, the count's last. VERIFIED
(the take, its `frame` and `fxbody` lines).

##### 9.1.1.2 The effect's frame, 0x561100

`FX_SpawnEffect` keeps the axis its caller hands it as `AxisToQuat`'s
quaternion (0x562980 at 0x4a13ef) at effect +0x28, the origin at +0x38,
and copies those 7 words to +0x44 and +0x60 (0x4a13d5..0x4a1409). The
spawn reads the axes back through 0x561100 wherever it turns by them:
`spawnOrigin` under flag 2 (0x4a5a07), the cylinder offset (0x4a5b00),
the 0x40 and 0x80 frames (tail calls at 0x4a5da0 and 0x4a5dc7). VERIFIED
(the instructions). 0x561100 is a unit quaternion's axes with no `2 /
|q|^2`: `x2 = x + x`, `y2`, `z2` stored, then `xx = x x2`, `xy = x2 y`,
`xz = z x2`, `xw = x2 w`, `yy = y2 y`, `yz = z y2`, `yw = y2 w`, `zz =
z2 z`, `zw = z2 w`, each stored; the rows `(1 - (zz + yy), zw + xy, xz
- yw)`, `(xy - zw, 1 - (zz + xx), yz + xw)`, `(xz + yw, yz - xw, 1 - (xx
+ yy))`, each sum rounded once at its store (0x561103..0x5611e9).
VERIFIED (the instructions). A broken dynamic entity hands its pose's
0x561100 axes to `FX_PlayOrientedEffect` (0x4a1560) with the pose's
origin (0x48deb1..0x48decf). VERIFIED (the instructions).

`ragdoll::iw::unit_axes` is 0x561100; `fx_phys::EffectFrame::of_axis`
takes a caller's axis through `axis_to_quat` and back through it, and
`DynEnts` builds its pose axes and a broken entity's effect axis with
it, where `glam`'s `Mat3::from_quat` rounded each diagonal term twice.
The watermelon and copy paper takes pass with it (9.1.1.4); the copy
paper take passes with `glam`'s axes as well, so no take parts the two.
VERIFIED (the runs, ours).

##### 9.1.1.3 The timed seed's walk

0x4a0ea0 walks the effect's looping, one-shot and emitted elements (def
+0x10 + +0x14 + +0x18, 0xfc each from +0x1c) and answers 1 at the first
element with flag 0x1000, or whose death (+0xdc), impact (+0xd8) or
emitted (+0xe0) effect answers 1, in that order, or, for a runner (type
10 at +0xb0), whose one visual (+0xbc, count +0xb1 of 1) or any of its
visuals does; else 0 (0x4a0ea0..0x4a0fb0, the 1 at 0x4a0f50). VERIFIED
(the instructions). Nothing in it stops a cycle. `fx_phys::PhysEffect`
walks the same names across the loaded zones, a cycle ending at an
effect already met (vcod's). Over the stock physics effects the walk
answers as the effect's own elements do: only
`breakables/exp_wall_cinderblock_96` is timed, off its own elements.
VERIFIED (`fx_phys_census`, ours, at commit `e4203eef5`).

##### 9.1.1.4 The stock physics elements, and the copy paper take

Every type 5 element with flag 0x8000000 in `common_mp` and the MP map
zones (`*_load` aside), by `cargo run -p vcod-cod4 --example
fx_phys_census` at commit `e4203eef5`. VERIFIED (the zones):

| Effect | Elements | Kind | Run bits | Offset | Nonzero `spawnAngles` | `msecLoopingLife` |
|---|---|---|---|---|---|---|
| `explosions/grenadeexp_wood` | 1 | looping, every 5 ms, 30 | 0xc0 | cylinder | yes | 145 |
| `breakables/exp_wall_cinderblock_96` | 0 | looping, every 1 ms, 50 | 0x80 | none | yes | 490 |
| `explosions/wall_explosion_pm_a` | 0, 3 | looping, every 1 ms, 15 | 0x80 | none | yes | 14 |
| `explosions/clusterbomb`, `clusterbomb_christmas` | 4, 7, 8 | one-shot, 1 | 0x40 | none | element 8 | 90 |
| `test/brick_1` | 0 | one-shot, 1 | 0x40 | none | yes | 0 |
| `props/watermelon` | 3 | one-shot, 6 | 0xc0 | sphere | no | 0 |
| `props/copypaper_box_exp` | 4, 5 | one-shot, 1 | 0x40 | none | no | 210 |

All carry flag 2. None is reached through another effect's death,
impact, emitted or runner effect. So the stock effects use nonzero
angles, the cylinder and the non-sphere 0xc0 frame (a frag on wood),
0x40 origins (the cluster bombs, the copy paper box) and 0x80 ones.

No stock map or script plays either 0x80 effect: `_hardpoints.gsc`
loads `explosions/wall_explosion_pm_a` as `level.bombstrike` (its line
54) and never plays it, `_destructables.gsc` names
`breakables/exp_wall_cinderblock_96` only in a comment (its line 3), and
no map's entities give a `script_fxid` or a `destructable` targetname
(the `script_destructable_area` keys on mp_crash's and mp_crash_snow's
spawn points only block spawns). VERIFIED (`common_mp`'s and the MP map
zones' rawfiles and entity strings). So no take reaches an 0x80 origin.

vcod's fx system hands each of these effects to world 1 as one play, looping ones too;
`Cod4Physics::run_loops` runs the loops (9.1.1.1).

The copy paper take (`copypaper-mp_broadcast-1.7.txt`, 2026-11-27, the
fixture README's recipe): MP5 fire into a box on mp_broadcast until it
broke, its `fxbody` lines giving the effect's frame, seed and start at
0x4a1ff0. The rounds had pushed the box from (-201.2, 300.9, 0) to an
effect origin of (-200.9, 306.1, 8.6), tumbled. Both bodies took element
seed 229 off effect seed 43 and start 16472. VERIFIED (the take).
`phys_ab::the_copy_paper_box_spawned_through_the_fx_path` spawns both
through `fx_phys` from the take's frame and effect seed: each element's
seed is the take's, each body's position, quaternion and velocities
equal its `new` line's to the bit (the lid and the open box, their mass
centres 3.9 units off the spawn), and the run is retail's to the bit on
all 97 steps, each sleep on retail's step and the one impact sound
(`physics_cardboard_default`) at retail's point. VERIFIED (the run,
ours). That puts 0x4a2220's origin taken into a turned 0x40 frame and
0x4a2021's back out of it on the take.

The wood take (`wood-mp_backlot-1.7.txt`, 2026-11-28, the fixture
README's recipe): a frag dropped on mp_backlot's upper wood floor
(`ch_woodplank02`, surface type 21) played `explosions/grenadeexp_wood`
(the impact table's `grenade_explode` row) at (929, -1456, 209)
with the quaternion `(0.70710677, 0, 0.70710677, 0)`, forward up the
floor's normal, effect seed 436, start 20613; its element 1 made 30
splinters (`fx_wood_splinter01`, `02`, mass 3, a box each) over 10
frames. VERIFIED (the take). `phys_ab::the_frag_on_wood_spawned_through_the_fx_path`
spawns them through `fx_phys` on 9.1.1.1's schedule from the take's
frame and seed: each element seed is the take's, each body comes in
retail's frame with its position, quaternion and velocities to the bit,
and the run is retail's to the bit on all 151 steps, every sleep on
retail's step and the 79 impact sounds on retail's steps at retail's
points. VERIFIED (the run, ours). That puts a spawn's nonzero angles
(0x4a62f0's turn), the cylinder offset round the effect's axes, the
non-sphere 0xc0 frame (0x401000's side) and looping elements on a take.
The velocity graph of a `common_mp` element is bulk data: walked without
it, every splinter started at rest.

##### 9.1.1.5 The looping spawn's frame, 0x4a2d50

0x4a30e0 hands each looping spawn a frame of its own: 0x4a2d50 at
0x4a31c2, `(msec - from) / (to - from)` of the way (stored, 0x4a318d..
0x4a31b7) from the effect's +0x60 frame to its +0x44 one (0x4a4ebd..
0x4a4ec4 into 0x4a32a0, then 0x4a31ae..0x4a31b3), each origin and
quaternion word `(b - a) frac + a` stored, then the quaternion over its
length (0x5636e0 at 0x4a2dbd), into `FX_SpawnElem`'s frame argument
(0x4a31e2..0x4a31ea). Sequence 0 and the one-shot elements get +0x28 as
it stands (0x4a1442, 0x4a146a). VERIFIED (the instructions,
0x4a2d50..0x4a2dc5, 0x4a30e0..0x4a3214).

A physics element's body never reads that frame: `FX_SpawnElem` calls
0x4a1ff0 with the effect, the element's def, its seed and the element
(0x4a2840..0x4a2849), and 0x4a1ff0 hands 0x4a5d30 the effect's +0x28
and +0x44 frames (0x4a2015..0x4a201c). 0x4a5d30 takes +0x28 under run
bits 0x40 (0x4a5d84..0x4a5da0), +0x44 under 0x80 (0x4a5dad..0x4a5dc7)
and the 0xc0 spawn origin through +0x28 (0x4a5dcc..0x4a5dd7). VERIFIED
(the instructions). On the wood take the 29 looping spawns match to the
bit in the effect's frame; with 0x4a2d50's normalized quaternion
(`0x3f3504f3` becomes `0x3f3504f4`) 14 of them part by an ulp or so.
VERIFIED (the run, ours).

So only a moving effect's 0x80 bodies would see it move: they take its
frame at the update (+0x44, 9.1), the others the one it started in. vcod
keeps the frame the effect started in (`EffectFrame`) for all three: of
the stock physics effects only the cluster bombs' play on a moving tag
(`_hardpoints.gsc`'s `playfxontag` on each bomb), and theirs are
one-shot 0x40 elements (9.1.1.4).

## 10. The weapon's tags

- `CG_FireWeapon` plays the flash bolted to the firing entity's
  `tag_flash`, and `CG_EjectWeaponBrass` the shell eject bolted to its
  `tag_brass`: the view model's for the drawn player's own entity, the
  world weapon's for anyone else's. INFERRED.
- The drawn first-person view's own shots (its playerstate's ring, or
  its own entity's) play the weapon's `viewFlashEffect` on the view
  model's `tag_flash` and `viewShellEjectEffect` (or
  `viewLastShotEjectEffect` on the last round) on its `tag_brass`, the
  tags of this frame's view pose in the world (`cod4_viewmodel`,
  cod4-client-view.md 4). INFERRED (the flash step's view
  arm, `CG_EjectWeaponBrass`). Each of the kill-shooter
  capture's own shots flashes 10 to 40 units ahead of the eye pointing
  down the view and ejects once. VERIFIED (the gate
  `play::cod4::tests::capture_view::shooter_draws_its_view_weapon_and_flashes_on_its_tag`).
- The spectator capture's 18 M16 shots each flash about 37 units ahead of
  the walker's origin and 50 up, pointing along its yaw, and eject 18
  shells. VERIFIED (the gate
  `play::cod4::tests::capture::spectator_capture_flashes_follow_the_tag`).
- **What rides a tag.** The bolted play (0x4a1610) asks 0x4a15d0 whether a
  looping or one-shot element of the effect is a trail or has the run bits
  0x80. If none is, the effect starts at the tag's place and axes with no bolt,
  and stays there. VERIFIED (the instructions). A bolted effect's loops end in
  the first frame in which its entity's valid byte (+0x1c0) is clear, its
  `eFlags` bit 2 is not what it was at the play, or its model has no such bone
  (0x4a4ff0, 0x4a4be0). A runner's effect takes the bolt of the effect that
  started it, whatever its own elements (0x4a1f35). VERIFIED (the
  instructions). In a demo with two `playFxOnTag` on one player,
  `misc/light_c4_blink` (0x82) went along with him and was gone once he was dead,
  and `smoke/thin_black_smoke_M` (0x42) stood where his head had been at the
  play and still looped when the demo ended, 9 s after his death. VERIFIED
  (retail's memory). 128 effects of `common_mp` ride no tag.
  vcod: `cod4_fx::rides_a_tag`. It does not test bit 2.
- **Once the tag is gone** only the loops end. 0x4a4ff0 calls 0x4a19a0 (the loop
  bit, here and in the effects it owns) and clears the bolt (0x4a5097..0x4a509f),
  and +0x44 keeps the tag's last pose. So what is out lives to its end there.
  VERIFIED (the instructions, and a film of a jet that a script deletes: its two
  `fire/jet_afterburner` burn out over 8 pictures of 50 ms, in vcod the same).
  CoD1's elements end with the tag (`efx-grammar.md` R10). vcod:
  `Particle::track_tag`.
- **A delayed element** has its place from the spawn on: `FX_SpawnElem` takes it
  into the element's frame (0x4a276b, 0x4a2220) before the delay is over. So one
  under run bits 0 or 0x40 does not go along with the tag while it waits, as
  CoD1's does (CoDMP.exe 0x493f40). VERIFIED (the instructions). vcod:
  `SpawnCx::held_on`.
- **What stays at the play.** An element under run bits 0xc0 does not ride: its
  frame is built off +0x28, as one's under 0x40 (9.1). A looping spawn under
  either starts there as well, wherever the tag is by then: 0x4a2220 reads the
  frame that `FX_SpawnElem` is handed (9.1.1.5) under run bits 0 and 0x80 only. A
  runner, a decal and a sound never reach 0x4a2220 and start in the handed frame
  (0x4a2670, 0x4a26b9, 0x4a26d4). VERIFIED (the instructions, and a film of the
  RPG's `muzzleflashes/at4_flash` on a tag at 500 units a second: its three
  looping smokes stay at the shot). vcod: `LoopSpec::at_play`.
- A flash or eject rides its tag while it plays: `cod4_fx` keys it in
  the fx system's `TagBolt` by the entity and a slot (`cod4_fx::slot`,
  the view's on the drawn client), `Cod4Effects::set_tags` hands the
  frame's tag poses on each frame, and the elements that move with the
  effect (run bits 0x80, section 2) follow the pose. That
  retail bolts the effect to the tag is INFERRED (the flash step's
  `FX_PlayBoltedEffect`). In `muzzleflashes/m16_flash_wv_a` the omni
  light (18 units forward, flags 0x1000042) stays where it spawned and
  the short sprites (flags 0x82) ride the effect. VERIFIED
  (`common_mp`). Each of the spectator capture's flashes rides the
  walker's `tag_flash`, 36 frames in all, the nearest sprite within 2
  units of the tag's pose in each. VERIFIED (the gate
  `play::cod4::tests::capture::spectator_capture_flashes_follow_the_tag`).

## 11. The map's createfx ambience and the effect entities

- `iw3mp.exe` holds `clientSideEffects` (0x6c6870, referenced from
  0x424d2f and 0x530c8e), `maps/mp/%s_fx.gsc` (0x6c6818, from 0x424c72),
  `maps/createfx/%s_fx.gsc` (0x6c682c, from 0x424ca5), the createfx
  header `//_createfx generated. Do not touch!!` (0x6c665c, from
  0x424581), `ent = maps\mp\_createfx::createLoopSound();` (0x6c6540,
  from 0x4241b9 and 0x424629), `ent = maps\mp\_utility::createOneshotEffect( `
  (0x6c6604, from 0x4243b9 and 0x424659) and `level._effect[`
  (0x6c67f8, from 0x4248df and 0x424922). VERIFIED (the strings and
  their references).
- So a 1.7 client starts a map's ambience itself at load
  (`CG_StartClientSideEffects`): the `level._effect[ "name" ] = loadfx(
  "file" )` lines of `maps/mp/<map>_fx.gsc` name the effects (32 at
  most), and `maps/createfx/<map>_fx.gsc` places them, each entry's keys
  in a fixed order (origin, angles, fxid, delay, an optional
  soundalias; a loop sound's origin, angles, soundalias), the first line
  out of order ending the read. Each effect plays on `AnglesToAxis` of
  its angles from `delay * 1000` ms of the cgame's clock; each sound
  (128 at most) plays on sound entity 1024 on. INFERRED.
  `vcod_cod4::fx::createfx` reads
  both files.
- mp_crash's server never places them: `maps/mp/mp_crash_fx.gsc` runs
  `maps\createfx\mp_crash_fx::main()` only inside a `/# #/` block when
  `clientSideEffects` is not `"1"`. VERIFIED (the rawfile). Its
  createfx file places 36 one-shot effects, every one at delay -15 (8
  `dust_wind_spiral`, 13 `hallway_smoke_light`, fires, smoke banks and
  dust), each of the eight names an effect that loops for ever, and no
  sounds. VERIFIED (the gate `fx_census::mp_crash_places_its_createfx_ambience`).
- The fire lights respawn every millisecond (interval 1, life 1 ms). VERIFIED
  (`common_mp`'s `fire/firelp_small_pm`).
- Fly mode (`vcod <map> --game cod4`, no server) runs the same
  ambience through `cod4_fly::FlyAv`: started on the first frame as on a
  level time of 60 s (vcod's choice, so it stands settled as a joining
  client sees it), and the map script's `ambientPlay("ambient_crash")`
  (`maps/mp/mp_crash.gsc`, a rawfile of the map's zone) playing as the
  ambient, the alias a server sends in configstring 821. VERIFIED (the
  rawfile; the gate
  `cod4_fly::tests::cod4_fly_mode_runs_the_maps_effects_and_ambient`:
  `ambient_crash` reaches the mixer, over 50 loopers and 535 to 584 particles
  over the first 3 s).
- `ET_FX` is `eType` 8 and `ET_LOOP_FX` 9, the loop's `cullDist` and
  `period` sit at offsets 84 and 88. VERIFIED (the netfield tables'
  order and names, cod4-netfields.md). An `ET_FX` (`spawnFx`) starts
  configstring 1598 + `un1`'s effect at `time2` and again whenever
  `time2` changes, ending the last one's loops; an `ET_LOOP_FX`
  (`playLoopedFx`) starts it on first sight within `cullDist` of the
  view (0 never culls) and restarts it every `period` ms. INFERRED
  (`CG_Fx`, `CG_LoopFx`). vcod ends an entity's loops when it
  leaves the snapshot. The captures carry neither type, so only the
  gate `cod4_fx::tests::effect_entities_start_and_retrigger` runs them.

## 12. Client-side bullets

- `iw3mp.exe` holds `sv_clientSideBullets` (0x6e7070, referenced from
  0x530106) and `whizby` (0x6cba90, referenced from 0x43e54b).
  VERIFIED.
- The server sends no impact for a shot into the world: the spectator
  capture's 18 M16 shots into walls carry no `EV_BULLET_HIT`. VERIFIED
  (the replay gate's 23 effects: 18 flashes, 4 bounces, 1 explode). A
  client traces each player's shot itself (`DrawBulletImpacts`): from
  the shooter's `tag_flash` along its view angles 8192 units (a
  shotgun's pellets to `minDamageRange`), the impact table's effect
  and the weapon's impact sound at the hit (`CG_BulletHitEvent`), and
  `whizby` at 16 units back along the shot from the point nearest the
  eye. INFERRED. The whizby test is `iw3mp.exe` 0x457f40 (the only read
  of the handle 0x43e557 stores at 0x84db64): the eye at least 64 units
  down the shot (the float 64 at 0x70b128), at least 64 short of its end
  (the double -64 at 0x70bd70, 0x457fe4..0x458011) and within 140 of its
  line (0x70bbe8), the sound 16 back (0x70b1f8). The constants are
  VERIFIED (the bytes). The three tests are INFERRED (the branches at
  0x457fde, 0x458011 and 0x4580a2). vcod tests the same; a test of
  `end + 64` plays a whizby to an eye just past the hit, which retail
  never does.
- The tracer: `cg_tracerchance` 0.2, `cg_firstPersonTracerChance` 0.5,
  `cg_tracerwidth` 4, `cg_tracerSpeed` 7500, `cg_tracerlength` 160,
  `cg_tracerScale` 1, `cg_tracerScaleMinDist` 5000,
  `cg_tracerScaleDistRange` 25000, `cg_tracerScrewDist` 100,
  `cg_tracerScrewRadius` 0.5: the defaults `iw3mp.exe` loads before
  each name's registration (0x43c4f1 and 0x43c99d to 0x43cca8).
  VERIFIED (the `flds` constants ahead of each `mov eax, name`). The
  beam's material is `gfx_tracer` (string in `iw3mp.exe`; the material
  in `localized_common_mp`). VERIFIED. The own shot draws one from the
  view weapon's `tag_flash` to the hit at the first-person chance
  (the penetration walk), the others' from their `tag_flash` at
  `cg_tracerchance` (the trajectory effects, the tracer test),
  back-dated half a draw of the frame's ms. INFERRED. vcod
  moves it as CoD2's moving tracer (`fx::cod2_tracer::COD4`) and draws
  it as 1.7's beam, below.
- The corkscrew. `cg_tracerScrewDist` and `cg_tracerScrewRadius`
  (100 and 0.5, above) register at 0x43cc45 and 0x43cca7 and land at
  0x8c9418 and 0x8c93e8. VERIFIED (the stores after each call). Their
  one reader, `CG_DrawTracer` (0x458390), calls the tracer scale
  (0x458290) for the two ends' widths and stores a
  13-dword beam into the pool at 0x110bb00 (96 entries, count at
  0x110ce80): the ends, two white colours, the widths, the material,
  `(int)(|end - start| * 8.0 / cg_tracerScrewDist)` segments (8.0 the
  double at 0x70ae88, the `fdiv` at 0x458470) and `cg_tracerScrewRadius`
  as the wiggle. VERIFIED (0x458390-0x4584b5). `FX_Beam_GenerateVerts`
  (0x492ab0) puts segment end `i` at `i / n` along the beam (the `fild`,
  `fdiv` at 0x4931fe) moved by the wiggle times entry `i & 7` of the
  eight-point circle at 0x6d40c8 ((0, 1), (0.71, 0.71), (1, 0), ... in
  steps of 45 degrees; `and eax, 7` at 0x493204), each end's two
  vertices at uv (1, 0) and (0, 1) (the half pairs 0x3c00 and
  0x3c000000, 0x4933dd), behind the first a cap at uv (0, 0). VERIFIED
  (the circle's floats, the stores). That the circle's x runs across
  the beam on screen and its y along it, the beam's screen direction
  taken back into the world with the clip matrix's inverse, the side
  `direction x view forward`, and the caps a radius beyond each end
  (the last at uv (1, 1)) is INFERRED
  (`FX_GenerateBeam_GetFlatDelta`, `FX_Beam_GenerateVerts`). So a
  160-unit streak is 12 segments, a turn of the circle every 100 units,
  half a unit off the line, and the body samples the image's
  anti-diagonal. vcod: `cod2_tracer::beam` builds those quads off the
  drawn eye; retail divides by a zero count on the last 12 units, vcod
  draws one segment there.
  `cod4_live_crash_floodlight_beams_feather_and_a_tracer_draws_its_corkscrew`
  fires the M16 on the live path, checks one tracer comes out a cap,
  12 segments and a cap, and that it lights the frame against the same
  frame without it. VERIFIED (the test, ours).
  Its triangles index the first cap, then each segment's pair: 0 2 1, 2 4 1, 1 4 3
  and on to the last cap (0x492c85..0x492d47), clockwise to the eye. VERIFIED (the
  instructions).
- An impact effect's decal element marks the wall. The kill shooter's
  30 own shots each place a mark (`wc/gfx_impact_concrete01..03`,
  `wc/gfx_impact_plaster01`, section 21) that lands on the map's mark world, its
  material in the map's material list, and 14 draw a tracer. VERIFIED
  (the gate `play::cod4::tests::capture_bullets::own_shots_strike_mark_and_trace`).
- The impact table's surface-0 (`default`) column is empty for every
  bullet row, so a round into `caulk` (mp_crash's edge,
  `surfaceFlags` 0x400a0) plays no effect, only `bullet_large_default`.
  VERIFIED (the zone's table).
- Live on vcod-server (`war`, mp_crash), once the prematch's
  `PMF_FROZEN` (0x800) clears, `+attack` sends the server's fire events
  back in the playerstate ring and each is traced from the drawn eye:
  six rounds into the rock 85 units ahead, six impact effects and
  sounds, three tracers. VERIFIED (a run of the live client); held now by
  the capture's gate above and
  `play::cod4::tests::live_rounds::cod4_live_own_shots_fire_the_frame_they_press`.
- The own shots fire off the prediction (cod4-client-view.md 5.4): the
  frame `+attack` goes down the predicted weapon half raises
  `EV_FIRE_WEAPON` and its flash, fire sound, view clip, tracer roll and
  client-side impact play; the snapshot that carries the shot a round
  trip later fires nothing. Live on vcod-server (two half-second bursts
  of the M16's three-round burst, loopback, 60 frames a second): each
  burst's first fire event on the press's frame, 0 ms after it, where
  the server's ring carried it 1 to 3 frames (17 to 54 ms) later; six
  fire events, six in the server's ring, six flashes, six impacts.
  VERIFIED (the gate
  `play::cod4::tests::live_rounds::cod4_live_own_shots_fire_the_frame_they_press`).
  Off a real link the gap is the round trip plus up to a snapshot.
- The spread, the bodies in the way and a shotgun's pellets are 12.2,
  the turrets' rounds, the tracer rolls and the own shots' third-person
  tracer start 12.3.

### 12.1 Penetration

- 1.7's client-side round penetrates (the penetration walk, `iw3mp.exe`
  0x455a20..0x4561a6): when the weapon's `penetrateType` (`WeaponDef`
  +0x134, read at 0x455c1c) is set, each contact's depth is
  `penetrationDepthTable[penetrateType][surface]` (0x7373b8, 29 floats a
  type, read at 0x455c65; surface 0 reads 0), times
  `perk_bulletPenetrationMultiplier` when the shooter's
  `clientinfo.perks` carries bit 5 (Deep Impact, 0x455c79..0x455ca0;
  the dvar registers 2.0 at 0x40de65); `bullet_penetrationMinFxDist`
  (30, 0x40b993) is read at 0x455e8b. VERIFIED (the code).
- The table is `info/bullet_penetration_mp`, a `BULLET_PEN_TABLE` info
  string of `small_`, `medium_` and `large_` depths by surface name in
  `common_mp`: concrete 6, 12, 12; plaster 12, 20, 20; wood 12, 16, 16;
  cloth, glass and foliage 72; dirt, sand, water and painted metal 0.
  VERIFIED (the rawfile). The M16 is medium (its row in the client's
  table). VERIFIED (`cod4_audio::weapons_from`).
- The loop, up to five times: the depth of the surface hit (0 ends it),
  the start advanced 0.135 past it over the cosine to the surface (a
  graze under 0.125 ends it), the next contact, then a trace back from
  that contact (or the round's end) to 0.01 short of the entry: its hit
  is the far side. The thickness (at least 1) over the lesser of the two
  sides' depths comes off a damage multiplier from 1, which ends the
  round at 0. A far side more than 30 units from the next contact plays
  the impact with flag 4 (the `_exit` effect row and sound) along the
  round, unless the next contact is sky, and the next contact its plain
  one; with no far side found the next contact plays when it is 30 units
  on. INFERRED (the penetration walk, `BulletTrace`,
  `BG_AdvanceTrace`).
- The terrain's triangles meet a trace front to back only (cod4-collision.md
  3), so a round into the ground passes it and meets the caulk floor under the
  map, which plays `bullet_large_default` and no effect.
- The spectator capture's 18 M16 rounds: one passes a plaster wall and
  plays `impacts/large_plaster_1_exit` and `bullet_large_exit_plaster`
  on its far side, then the wood beyond. Live on vcod-server, our M16
  turned east at the mp_crash spawn: every round's first contact is the
  8-unit concrete wall ahead, and each plays its far side's exit
  (`impacts/large_woodhit_exit`, `bullet_large_exit_wood`). VERIFIED
  (the gates `client_side_bullets_strike_the_world`,
  `cod4_live_own_rounds_pierce_the_wall_and_play_its_far_side`); no
  retail capture shows a client-side impact, so the counts rest on the
  code above.
- The hit marker on a penetrating hit is the server script's
  (`_damagefeedback.gsc`'s hudelem), drawn as any other hudelem.

### 12.2 Spread and bodies

- The own shot's rounds (`DrawBulletImpacts`, `iw3mp.exe` 0x456620):
  the own-client test is `otherFlags & 6` (0x45662b) and the entity's
  number against `ps.clientNum` (0x456647); the spread scale is a float
  at 0x84caa0 over 255.0 (0x456674..0x45667f); the sight test is
  `fWeaponPosFrac == 1.0` (`fld1; fcomp [ps+0xf4]`, 0x456695); the two
  ends come from the call at 0x4566bb and the eye from the one at
  0x4566cc. VERIFIED (the code). The float is `cg.lastFrame`'s
  `aimSpreadScale`: 0x447980 copies it from `cg.predictedPlayerState`
  (0x794a9c) as a frame starts to predict. VERIFIED (the instructions, the
  running client). The callee `BG_GetSpreadForWeapon` and the hip
  direction off the drawn view (`gunPitch`, `gunYaw`) are INFERRED.
- The eye (0x456580) is no drawn one: off a turret it is
  `BG_GetPlayerViewOrigin` (0x40d250, the server's 0x805399c) at `cg.time`
  on the playerstate handed in, which for `EV_FIRE_WEAPON` and its last shot
  is `cg.predictedPlayerState` (0x794474, pushed at 0x436716). VERIFIED (the
  code). That has run every cmd of the frame, so with a cmd a frame the
  round starts where the firing cmd's `Pmove` ended, as the server's does,
  without the step, correction and landing eases of the view. INFERRED (the
  order in cod4-client-view.md 5.4). vcod takes the eye after the firing
  cmd's step (`cod4_predict::ShotAim`): strafing, every round of
  `cod4_live_rounds_stop_on_the_bot_where_the_server_bleeds`, sighted and
  hurt too, starts on the server's point to the bit; from the eye before
  the step they lay 1 (sighted) to 2.4 units (hip) off. VERIFIED (the
  tests).
- The amount is `(max - adsSpread) * scale + adsSpread` in the sight,
  else `(max - min) * scale + min` (0x456b6f..0x456b81 and
  0x45682d..0x456842). A spread weapon (`weapClass` 3, 0x456bca) fires
  `shotCount` rounds to `minDamageRange`, anything else one to 8192
  (0x456bec). Round `k`'s seed is the playerstate's `commandTime` plus
  `k` (`mov ecx,[ps]; add ecx,esi`, 0x456ca2..0x456ca9), its end off
  0x456470, which draws the disc at 0x4a66e0 and adds `range` along the
  forward axis, then the disc's point times `tan(spread) * range` along
  right and up. VERIFIED (the code). The disc is the spread disc draw
  (`G_GoodRandomFloat` twice, angle then radius), INFERRED.
- The playerstate handed in is the frame's predicted one after every
  cmd (`CG_TransitionPlayerState` after `CG_PredictPlayerState`'s loop),
  so its `commandTime` is the fire cmd's time and the server's
  `Bullet_Fire` (seeded by the cmd's time under `g_antilag`) draws the
  same disc point. INFERRED.
- Another player's shot: the stance's hip ends
  (`CG_GuessSpreadForWeapon`, 0x456874), his sight (0x456890), and the
  scale his speed between the two snapshots, `trBase` difference times
  1000 over the snapshots' time difference, capped at 255, over 255
  (0x45689b..0x456949). VERIFIED (the code).
- His stance and sight are read off his legs anim (entity +0x198:
  `nextState` at +0xcc, `legsAnim` at its +0xcc, the netfield table's
  offset 204), toggle bit 0x200 off, in the anim records at
  `[0xd5ec414]` (0x68 bytes each, a u64 `movetype` at +0x58): prone is
  `movetype & 0x308` (0x4561b0, 0x4561e7), crouched `& 0xc4` or the
  high word's `& 0x300` (0x4059b0, 0x4059e7), each picking its hip ends
  at 0x456250 (prone first); sighted is `& 0x3f0`, the six walks
  (0x456200, 0x456237), stored at 0x4568bc and tested at 0x45681b, the
  near end then `adsSpread` (`WeaponDef` +0x71c, 0x456838). VERIFIED
  (the code). So a crouched run reads standing and any walk sighted.
  The movetype bits are the state blocks whose legs or both lines name
  the anim (`BG_ParseCommands`), INFERRED.
- The only legs anims the `fireweapon` event puts on are the throws'
  `both pb_stand_grenade_throw` (`movetype idle`) and `both
  pb_crouch_grenade_throw` (`movetype idlecr`), and no state block names
  either. VERIFIED (`mp/playeranim.script`, `common_mp`). So rounds fired
  while a throw's legs play read standing, whatever the stance. INFERRED.
  The script's events hold nothing between standing and crouched (only
  `prone_to_crouch` and `crouch_to_prone`), VERIFIED (the rawfile), so a
  body that crouches inside the throw's legs timer keeps
  `pb_stand_grenade_throw` under `eFlags` 4 (the timer rule,
  cod4-player-anims.md 7). INFERRED.
- A turret's (`eType` 11, 0x456a12) rounds take its def's +0x7b0 at
  both ends with scale 1 (0x456a22..0x456a4e); a vehicle's or
  helicopter's (12, 14) `adsSpread` (0x456ad9..0x456b63). VERIFIED (the
  code). The seed is still our own
  playerstate's `commandTime`, so his rounds' disc points are not the
  server's. INFERRED.
- The round's trace is `CG_LocationalTrace` under 0x2806831
  (`BulletTrace`, 0x4558fe, call 0x459ef0); a contact on a player or a
  corpse with no surface flags reads flesh, 0x700000 (0x4559ae..0x4559c4).
  VERIFIED (the code).
- A player is traced as his packed `solid` box: 1.7's
  `CG_LocationalTraceDObj` (0x459250) returns no DObj for an entity
  whose `solid` (entity +0x98) is set, and a DObj only for types 6, 14
  and 12 (script mover, helicopter, vehicle). VERIFIED (the code). The
  box is the packed `solid` a unit inside on every side
  (`CG_GetEntityBModelBounds`), INFERRED.
- A script mover with no `solid` (every script model, a destructible
  car among them) is traced by its DObj's collision, as the server's
  round is (cod4-combat.md 13.1). INFERRED (0x459250's type test above,
  `CG_LocationalTrace`). vcod's client traces its
  model's collision surfaces (`SolidKind::Model`, `Cod4World::model_coll`)
  at its wire origin and angles, the parts its `partBits` hide skipped;
  its attachments and the helicopter's and vehicles' DObjs are left out.
  `cod4_live_own_rounds_stop_on_a_car_where_the_servers_do` fires our
  M16 at an mp_crash sedan and holds each own round's stop within 0.5
  units of the server's trace of the same line (the wire's whole-unit
  origin, as retail's, is the rest); without it the rounds went through
  the car. VERIFIED (the test).
- A contact on a player plays nothing on the client: the call to
  `CG_BulletHitEvent` goes through 0x455a20, which returns when
  `sv_clientSideBullets` is on (`cmp byte [dvar+0xc], 0`, 0x455a26) and
  the hit entity's type is 1 (`cmp [cent+0xd0], 1`, 0x455a3c). VERIFIED
  (the code). The flesh hit and the blood are the server's
  `EV_BULLET_HIT` with `surfType` 7 off `finishPlayerDamage`
  (`cod4-combat.md`), sent to all but the victim.
- The seed is the time of the cmd whose step raised the fire event
  (`Predicted::event_times`), not the frame's last cmd: vcod steps a
  provisional frame cmd past the sent ones, which the server never runs.
- Live on vcod-server (`war`, mp_crash): our M16's bursts at an axis bot
  held still 200 units ahead (the only bot; his cmds carry no move and no
  button, and he is healed every frame, since two head hits kill a body
  standing still) stop on his box and play nothing there; every round's
  seed is the time of a server round, and it leaves within 0.05 degrees
  of that round's disc point scaled to the client's own spread, along
  the server's round itself where the client's last-frame
  `aimSpreadScale` and the server's last end frame's agree. They part
  when no server frame runs between two rounds' cmds: the second round
  of an M16 burst read 3 degrees of spread on the server against the
  client's 4.6. The own round leaves along the view of the frame whose
  prediction fired it; paired with the next frame's view it read 0.1
  degrees off by the recoil. The server's `EV_BULLET_HIT` flesh events land
  within 24 units of where our rounds stopped and play the flesh hit.
  VERIFIED (the gate
  `play::cod4::tests::live_rounds::cod4_live_rounds_stop_on_the_bot_where_the_server_bleeds`).
- That gate's missing first round (server 11016, 11082, 11150; client
  11082, 11150) was the harness, not the prediction: its spawn and
  settle loops ran no scene, so no ring was kept (`ps_ring` `None`), and
  the first scene, on the burst's first frame, took the predicted ring
  with that round in it as its baseline. `walk_snapshot` seeds a
  predicted view's missing ring from the snapshot's, as
  `CG_PredictPlayerState` compares against the `predictedPlayerState`
  it kept, which a client that predicts every frame never lacks.
  INFERRED. The window runs a
  scene every frame, so live play lost no round to this. VERIFIED (gate
  `play::cod4::tests::live_rounds::cod4_live_every_server_round_fires_once`: in the
  window's frame order, the M16's bursts, the MP5 held and the M40A3's
  single shots, hip and sighted, fire one predicted event per round the
  server fires, seeded with its time: 12, 16 and 4 rounds, no miss and
  no double).
- Live on vcod-server, a shooting axis bot pinned 200 units ahead:
  every legs anim he fires in names a movetype, a standing one reads
  neither crouched nor prone, and each round's spread lies between that
  stance's ends. In one run, of 12 rounds 4 in `idlecr` read crouched, 2 in
  `runcr` on a crouched body (`eFlags` 4) read standing, as 1.7's mask
  reads them. VERIFIED (the gate
  `play::cod4::tests::live_rounds::cod4_live_a_bots_rounds_spread_by_his_legs_anim`).
- Left out: vehicles' client-side rounds and the exit effect 1.7's
  `CG_BulletHitEvent` adds at a player target (flag 4 along the muzzle
  line) on the server's event.

#### 12.2.1 A view that is not predicted

- In a demo, or following a player, the shot rides the snapshot's playerstate
  (0x44e283), and 1.7's frame (0x452780) sets the next snapshot (0x452866)
  ahead of the prediction (0x452a57) and the gun's angles (0x452ac2). So a
  round reads what the last frame left: `cg.predictedPlayerState`, the newer
  snapshot's playerstate of that frame with the lerped fields (0x446fb0), its
  `commandTime` as the seed, and `gunPitch` and `gunYaw`. `lastFrame`'s
  `aimSpreadScale` is then the one of two frames ago. VERIFIED (the
  instructions).
- The seed of another player's round is the same `commandTime`. VERIFIED (the
  instructions).
- The running client in gdb at 0x456470, 20 frames a second: a demo of an M4 from
  the hip, crouched, sighted and strafing, an M1014, and a second player's M4,
  56 rounds. vcod fires each with the same seed and spread; the recorder's start
  on the same point and leave within 0.05 degrees, the rest being the gun kick's
  random draws. VERIFIED. The capture `play-1.7-kill-shooter` as a demo gives the
  30 rounds of `a_demos_own_rounds_spread_as_retails`.
- Another player's round leaves the body the event finds: his limbs as the last
  frame left them, on this frame's origin and angles. `CG_SetNextSnap` takes the
  new `cg.frameInterpolation` (0x44d99e, 0x433910) ahead of the events (0x44e1c3),
  and `CG_CheckEvents` (0x437540) lerps the entity before it plays one (0x4375f6,
  0x434fe0, 0x4349a0). That sets the DObj's origin, its yaw alone, and the client
  info's angles (+0x3e4), which the round leaves along (0x4569d8, 0x456a05). The
  tag (0x4569b7, 0x4a4be0) is then posed off the anim tree and the controllers
  (0x4352e0, 0x446d40), which `CG_Player` steps later in the frame (0x407300).
  VERIFIED (the instructions); the place of `CG_Player`'s step is INFERRED (the
  starts below).
- A mounted gun's (`eType` 11, 0x456a12) reads its DObj at the same point, so the
  tag's axes are the last frame's too. VERIFIED (the instructions; 39 of the 40
  SAW rounds of `play-1.7-saw-watcher` as a demo start and point as vcod's).
- What it reads for a shooter the last frame does not have:
  - One new to the snapshot, or whose teleport bit flipped, plays no event of that
    snapshot: `CG_ResetEntity` (0x44d210) takes his `eventSequence` as played
    (0x44d343..0x44d349, a gun's at 0x44d490). VERIFIED (the instructions).
  - Without a DObj there is no round (0x456974, a gun's 0x435a50). VERIFIED (the
    instructions). A player's is freed when his client state leaves the snapshots
    (0x44d772..0x44d7b6), not his entity, so a man who comes back and fires inside
    one long frame leaves from his reset tree (0x445700). INFERRED. vcod fires none
    for him.
  - The view culls nothing here: 0x4352e0 poses a body on demand. VERIFIED (the
    instructions). vcod poses a body it held unposed.
  - A corpse's `eType` 2 has no arm and ends in the error at 0x456abe. VERIFIED
    (the instructions).
- The same trace over three captures played as demos, `play-1.7-kill-target` (an
  M4's bursts, 20 frames a second), `play-1.7-sway-target` (an AK-47 that turns
  and strafes, 30) and `play-1.7-spec` (20): vcod's starts lie within 0.05 units of
  retail's, all but one within 0.001, and along the same angles. VERIFIED
  (`another_players_rounds_leave_where_retails_do`). The one is fired while the
  torso's clip ends: 1.7 raises the legs' node over the whole blend (0x584b76,
  0x584bc5), vcod over the share it has left. INFERRED.
- vcod: `Cod4Session::aim_unpredicted` off `LastFrame`; `cod4_fx::LastFlash` and
  `Aim::body` for another's. Our own rounds on a mounted gun leave it as this
  frame turned it, where 1.7 reads the last frame's.

### 12.3 Turrets' rounds, tracer starts and rolls

Addresses are `iw3mp.exe` 1.7.

- A gun's round (`DrawBulletImpacts`' `eType` 11 arm, 0x456a12..0x456aaf):
  `playerSpread` (`WeaponDef` +0x7b0, the file's +1968 that vcod-server
  reads) at both ends of the spread and a scale of 1, the gun's DObj
  (0x435a50) and its `tag_flash` (0x4a4be0, an origin and three axes):
  the round starts at the tag and leaves along the tag's own forward
  axis, no `AngleVectors` on that path. VERIFIED (the code). It shares
  the loop's seed, our playerstate's `commandTime` plus the round
  (0x456ca2), so two gun rounds of one snapshot leave along one disc
  point. VERIFIED (the code).
- The tracer byte the penetration walk (0x455a80) is handed is set only
  on the own arm: `rand() < cg_firstPersonTracerChance * 32768`
  (0x4567f2..0x456816, the dvar at 0x8c6358), rolled once before the
  rounds' loop (0x456c2b..0x456cee), so a shotgun's pellets all draw one
  or none; the other player's, the gun's and the vehicles' arms clear it
  (0x4569f2, 0x456a88, 0x456b3c). With it set each round spawns one
  (`CG_SpawnTracer`, 0x458110, its back-date `rand() % frametime / 2`
  per call at 0x45818e) from the muzzle to its first contact, or to its
  end on a miss (0x455b08, 0x455b63). VERIFIED (the code).
- Everyone else's tracer comes from `CG_BulletHitEvent` (0x458a90), which
  ends in the trajectory effects (0x458790, called at 0x458bcd): the
  start off 0x4585f0 (the shooter's DObj `tag_flash`, else his origin
  plus 11 prone, 40 crouched or 60 standing by `eFlags` 8 and 4, with a
  console error for a client), then the tracer test (0x458720):
  `cg_tracerchance` (0x8c62dc) above 0, not our own shot, not the gun
  we man (0x459040: our `eFlags & 0x300`, `viewlocked`, and
  `viewlocked_entNum` the shooter, 0x458752), then
  `rand() < cg_tracerchance * 32768`. VERIFIED (the code).
  The penetration walk calls the hit event (through 0x455a20, which
  returns on a player target under `sv_clientSideBullets`) for the
  first contact (0x455c0d) and for each penetration exit and entry
  (0x4560f8, 0x456154), so another's round rolls a tracer on each
  contact it plays, to that contact, and none on a miss. VERIFIED (the
  code).
- The own arm's tracer start is the view weapon's `tag_flash` (0x4a4be0)
  unless `cg.renderingThirdPerson` (0x794470) is set, which 0x451d70
  sets from `cg_thirdPerson` (the dvar at 0x748638, registered at
  0x43cdbf), a `pm_type` of 7 and up, and two client-info and entity
  tests (0x451da7..0x451deb): then the eye plus 30 (the double at
  0x70b438) along the client info's angles (+0x3e4, the same angles the
  rounds then leave along) (0x456799..0x4567eb). VERIFIED (the code).
  The flag's tests are cod4-client-view.md 16.

### 12.4 The server's rounds (`sv_clientSideBullets` 0)

- The dvar registers in `iw3mp.exe` as a bool of default 1 (the byte 1
  stored at 0x5300d7) with flags 8 (0x530102), the systeminfo's, and its
  handle lands at 0x185c434 (0x53011b). VERIFIED (the code). So the
  systeminfo sets it, and a systeminfo without it leaves 1. INFERRED
  (the flag). `cod4_lnxded` registers it the same, 1 with flags 8
  (0x817313f..0x8173163). VERIFIED (the code).
- The only call of `DrawBulletImpacts` (0x457d08, in `CG_FireWeapon`
  0x457c60) sits behind `cmp byte [dvar+0xc], 0; je` (0x457cec..0x457cf9).
  VERIFIED (the code). So under 0 no shot runs a round on the client,
  ours included. INFERRED (the branch).
- `CG_EntityEvent`'s jump table (0x43740c, indexed by the event less 1,
  0x435f58) sends `EV_BULLET_HIT` (41) to 0x436a0f, which calls
  `CG_BulletHitEvent` (0x458c40), and `EV_BULLET_HIT_CLIENT_SMALL` and
  `_LARGE` (42, 43) to 0x436a62, which calls 0x458cf0. VERIFIED (the
  table's words). Both pass the event entity's state (`cent` + 0xcc):
  `otherEntityNum` (+0x74) as the shooter, the address of `lerp.u` words
  0 to 2 (+0x54) as the round's start, the event's position
  (`cent` + 0x1c) as its end, the weapon's `damage` (`WeaponDef` +0x34c);
  `EV_BULLET_HIT` also `groundEntityNum` (+0x7c) as the struck entity,
  `eventParm` (+0x9c, through `ByteToDir` 0x55f490), `surfType` (+0x84)
  and `un1` (+0xd4) as the impact flags. VERIFIED (the loads).
- `CG_BulletHitEvent` adds the exit at a player target (12.2) only
  under 1 (0x458c50..0x458c59), then 0x458a90 plays the impact and
  calls 0x458790 whatever the impact was. INFERRED (the branches).
- 0x458790, and 0x458cf0 after its surface sound: the muzzle (0x4585f0)
  is a field of the predicted client (`cg` + 0x492e0) for our own
  playing or followed client (0x4584c0), else the shooter's `tag_flash`
  (0x434200) off his DObj; a shooter with no DObj (0x45864e) gives
  none, and the call returns with nothing drawn or pushed (0x4587ac,
  0x458d6b); a DObj without the tag gives his `lerp.pos.trBase` raised,
  for a client, 11 prone, 40 crouched or 60 standing (0x4586c6..0x458704).
  Then the tracer test (0x458720: `cg_tracerchance` above 0, not our own
  client, not the gun we man (0x459040, `viewlocked_entNum` 0x794a10),
  `rand()` under the chance times 32768.0 (0x70b2c8)) and its draw
  (0x458110) from the muzzle to the end, the whizby test (0x457f40,
  12), and under 0 `DynEntCl_EntityImpactEvent` (0x48e0f0) from the
  start to the end with the weapon's damage, unless the impact flags
  carry 4, the exit's (0x4587d7; 0x458cf0 tests no flag). INFERRED (the
  branches). The constants and call targets are VERIFIED (the code).
  That `cg` + 0x492e0 is the view's origin is INFERRED (its 52 readers);
  our own rounds draw no tracer there and hear no whizby either way.
- Under 0 0x48e0f0 first traces the start to the end past the shooter
  under 0x2806831 (0x45a1a0, from 0x48e060) and hands an entity it meets
  to 0x48df10 at the contact, the launched part's push
  (cod4-gsc.md 3.6). INFERRED (the calls' order and the hit test).
- `cod4_lnxded`'s only reader of the dvar (0x808a0ba) guards the event
  0x808a05c makes under 0: `EV_BULLET_HIT` (0x29) at the contact,
  truncated to whole units (`G_TempEntity` 0x80cbd96), for a trace that
  stopped short (fraction under 1), not on sky (`surfaceFlags` & 4) and
  not on a client's entity (`gentity` +0x15c), its weapon, `eventParm`
  `DirToByte(normal)`, `un1` the impact flags, `surfType` and
  `otherEntityNum` the shooter; it writes no `lerp.u` and no
  `groundEntityNum`. INFERRED (the branches of 0x808a05c..0x808a131).
  The stores are VERIFIED (the code). The penetration walk calls it for an exit with the
  flags or 4 (0x808ad18..0x808ad38). VERIFIED (the call). The flesh hits are `finishPlayerDamage`'s
  whatever the dvar (0x80acb07..0x80acbaa, 12.2). VERIFIED (the code).
- Live (`play-1.7-csb0-target.txt`, `-shooter.txt`; recipe below): the
  systeminfo carries `sv_clientSideBullets\0`, and the server's events
  carry each of the shooter's 90 rounds over the target's head three
  times: the metal plate's entry (`surfType` 13, `un1` 0, `eventParm`
  104, `(0, -1, 0)`), its exit (13, `un1` 4, `eventParm` 32, `(0, 1, 0)`)
  and the cloth far beyond (4). Not one sets
  `lerp.u`. Under 1 the kill capture's shooter sees only flesh hits.
  VERIFIED live.
  The exit's `eventParm` is the round's own direction, not the far
  face's normal: 0x808ad29 hands 0x808a05c `ebp-0x2c`, the direction
  `Bullet_Endpos` wrote (0x808a7b0, 0x808a7d1). VERIFIED (the code). The
  level rounds above give both 32; the plate capture's rounds down at a
  corpse give 30 at the plate's and the flesh's exits. VERIFIED
  (`cod4_corpse_rounds_ab`). The rounds into a corpse: cod4-combat.md
  5.3.
- So under 0 a round's push on the map's dynamic entities runs from the
  world's origin to the contact. INFERRED (the zeros at +0x54, read as
  they came).
- vcod's server: `Cod4Level::impact_event` is 0x808a05c, called from
  `bullet_process` (0x808a136) before the damage on each leg of
  `Bullet_FireExtended` and on a penetrating round's first contact; past
  a surface `fire_penetrate` raises the exit along the round's
  direction with `un1` 4 when the next contact (or the round's end) lies
  over `bullet_penetrationMinFxDist` from it and the round does not go
  on into the sky, and the next contact's impact under the same spacing;
  with no exit found, the next contact's when it lies that far from the
  entry. INFERRED (the branches 0x808ac5a..0x808ae35, which the client's
  walk of 12.1 mirrors). The gate `cod4::capture_ab::cod4_server_side_bullets_ab`
  replays both probes on ours and matches every playerstate word and
  every entity, each of the 270 impacts included, with no `GAPS`; with
  `impact_event` off 3300 rows differ. VERIFIED (the gate). A mounted
  gun's world impacts name the gun as the shooter: 0x808a05c's
  `otherEntityNum` is the number of the entity the round leaves from
  (0x808a127..0x808a12c). INFERRED (the store's source). In a retail run
  under 0
  (`cod4_probe --script saw --face 0 --goto "-770 68 320 0"` on
  mp_backlot's SAW 393, a spectator beside it) all 75 of the gunner's
  impacts read 393. VERIFIED live (that run's capture not kept). Ours
  passes `Fire_Lead`'s gun to `bullet_fire_round`;
  `turret_tests::a_mounted_guns_impacts_name_the_gun` holds it. VERIFIED
  (the test, ours). A second run under 0, a watcher behind the gunner
  (`play-1.7-saw-gunner.txt`, cod4-gsc.md 9.2.1), is replayed by
  `cod4::capture_ab::cod4_mounted_saw_ab`, every impact entity both
  probes see word for word. VERIFIED (the gate).
- vcod leaves out, under 1, the exit arm's own run of 0x458790 when the entity
  `groundEntityNum` names is a player: the server leaves it 0, so that is
  entity 0 (VERIFIED, the captures' zeros).
- Recipe: in `unshare -rnm` with the hosts file and tmpfs of
  cod4-handshake.md 7, `cod4_lnxded +set sv_clientSideBullets 0 +set
  g_gametype war +set sv_pure 0 +devmap mp_crash` on a loopback port; 35
  s later `cod4_probe --name target --qport 4021 --secs 25 --team allies
  --script idle --goto "207 2380 296"` (with `--auth 127.0.0.2`), a
  second later `--name shooter --qport 4022 --secs 25 --team axis
  --script shoot --aim-z 75 --goto "207 2250 296"`. The run's seed came
  off the two challenges (cod4-combat.md 10.9).

## 13. The effect and weapon sets' colour

Which pixel shaders write their colour times their alpha, read off the
draw technique's bytecode (`--example techset_shaders common_mp <set>`,
`tools/re/d3d9dis.py`), each the first of techniques 7, 4 and 5 the
material names a state for. VERIFIED (bytecode):

| shader | sets (`common_mp`) | last colour write |
|---|---|---|
| `vertcol_simple_add_fog.hlsl`, `vertcol_simple_add.hlsl` | `effect_add*`, `effect_falloff_add_nofog`, `mc_unlit_add` | `oC0.xyz = r0.w * r0` |
| `zfeather_add.hlsl`, `zfeather_add_nf.hlsl` | `effect_zfeather[_falloff]_add*` | colour times the feathered alpha it writes |
| `particle_cloud_add.hlsl`, `particle_cloud_outdoor_add.hlsl` | `particle_cloud[_outdoor]_add` | colour times the alpha it writes |
| `lp_b0c0*_sm3.hlsl`, `lm_b0c0*_sm3.hlsl` | the marks' `mc_l_sm_b0*`, `wc_l_sm_b0*` | colour map times vertex colour scaled by its alpha first |
| `vertcol_simple_fog.hlsl` | `effect`, `effect_falloff`, `mc_unlit`, `mc_effect` | the fog lerp, alpha apart |
| `vertcol_simple.hlsl` | `effect_nofog` (a stub in `common_mp`, its techniques in `code_post_gfx_mp`) | `oC0 = tex * vertex` |
| `zfeather.hlsl`, `zfeather_nf.hlsl` | `effect_zfeather[_nofog]` | the colour as is, the feather in the alpha |
| `particle_cloud.hlsl`, `particle_cloud_outdoor.hlsl` | `particle_cloud[_outdoor]` | the colour as is |

- The effects' own sets carry no `mc_` prefix (`effect_zfeather_add_nofog`)
  and spell `mc_effect`'s grammar: `vcod_cod4::techset::classify` reads
  them so, and a premultiplying set's One draws as SrcAlpha, as the
  world's do (cod4-world.md 8.1). Read as unclassified and not
  premultiplied, the fx pass draws every additive effect's (One, One),
  which reads no source alpha (`fx_stage_rgba`), and fogs the `_nofog`
  ones: an element's alpha curve never fades its sparks, glows or
  flames. INFERRED (vcod's fx pass). VERIFIED (the gate
  `weapon_view::weapon_and_effect_materials_premultiply_as_their_shaders`
  holds every blended weapon, effect and mark material's class to the
  table; a shader not in it fails).
- The ACOG reticle (`mc/mtl_weapon_acog_reticle`, set `mc_effect`) runs
  `vertcol_simple_fog.hlsl` under (One, InvSrcAlpha) with no depth
  write: the shader does not premultiply, its colour map does.
  `weapon_acog_reticle_col` (512x512 DXT5, `iw_04.iwd`) holds 262144
  texels of which 209 carry a colour more than 8 over their alpha (the
  DXT5 blocks' rounding) and none above 5 at alpha 0. VERIFIED (the
  texels decoded). vcod's view model pipelines draw a stage's own blend
  pair (`entity_material`), so it draws (One, OneMinusSrcAlpha) as
  retail. VERIFIED (the gate
  `renderer::cod4_census::cod4_weapon_and_effect_materials_draw_as_retail`).
- That gate holds `common_mp`'s 192 weapon model materials, through the
  entity pipelines, and its 101 effect element materials, through the
  fx pass, to their state bits and the table: the same but the lit
  model sets' light (cod4-world.md 10) and the zfeather sets' feather; the
  distortion elements draw through the scene copy (17). VERIFIED (the
  gate).

### 13.1 Rain and snow stop at a roof (`outdoor`)

- A set with the token `outdoor` reads the map's `$outdoor` image, a height map of the
  first solid under the sky as CoD2's (cod2-materials.md 9.14). VERIFIED (`--example
  techset_shaders`, the bytecode; the token table at 0x6b1698 gives it feature 2).
  - `particle_cloud_outdoor[_add].hlsl`: a flake's alpha is 0 where its lookup lies
    under the image's red. One lookup a flake, at its point, not its corner's.
  - `zfeather_outdoor.hlsl`, `vertcol_simple_fog_outdoor.hlsl`: the alpha takes
    `saturate((lookup.z - red) * outdoorFeatherParms.x)` a pixel, so a streak fades
    over an eighth of the box's height over a roof or the ground.
- The image comes with the map: 512 x 512 L8 in each of the 21 stock maps' zones.
  The sampler is linear and clamped (state 0x62, 0x615c5d). VERIFIED (the
  zones, the instructions).
- `GfxWorld.outdoorLookupMatrix` (+0x1dc) takes a world point to the image and its
  heights. On every stock map it scales and moves each axis on its own, so it is a box,
  tighter than the world's: mp_bloc (-5712, -9296, -256)..(5496, -1440, 1320). VERIFIED
  (the zones).
- The lookup is biased (0x631bd0): it adds `outdoorLookupMatrix` times (view forward *
  -`r_outdoorAwayBias` + up * `r_outdoorDownBias`), so it reads 32 units from the point
  toward the eye, and rain in a doorway starts 32 units past it. The defaults are 32 and
  0, `r_outdoorFeather`'s 8 (0x62d0aa, 0x62d10b, 0x62d170); view z is the view's forward
  (0x561470). VERIFIED (the instructions).
- `r_outdoor` 0 (0x62d045, "Prevents snow from going indoors") drops the token from each
  set's name (0x6191cb). VERIFIED (the instructions). vcod has none of the four dvars.
- What asks for it. VERIFIED (the census of the multiplayer zones):

  | effect | element | maps |
  |---|---|---|
  | `weather/snow_light_mp_bloc`, `snow_light_mp_crash`, `snow_wind` | cloud, `cloud_snowflake01` | mp_bloc, mp_crash_snow |
  | `weather/rain_mp_cargoship`, `rain_mp_farm` | cloud, `cloud_snowflake01`; tails, `gfx_wind_rain_atlas` (`effect_zfeather_outdoor`) | mp_cargoship, mp_farm |
  | `props/watermelon` | cloud, `cloud_snowflake01` | mp_bog, mp_carentan, mp_citystreets, mp_crossfire, mp_showdown |
  | `explosions/grenadeexp_snow`, `grenadeexp_water`, `artilleryexp_dirt_brown`, `clusterbomb_exp`, `breakables/exp_wall_cinderblock_96` | cloud | all (`common_mp`) |

  The dust (`cloud_dust_mote` on mp_broadcast, mp_killhouse, mp_pipeline and mp_vacant,
  `cloud_cave_particulates` on mp_creek), the glass, `cloud_outdoor` (blood) and the
  other sparks take `particle_cloud[_add]`, which reads no image: they fall indoors.
- vcod: `MapWorld::outdoor` carries the zone's image to the fx pass, `Material::outdoor`
  names the sets, and `fx.wgsl` holds the lookup for clouds and streaks.

## 14. The depth feather (`zfeather`)

- The `effect_zfeather*` sets (`common_mp`'s smoke, dust, mist, fire
  and water sprites: `gfx_smk_white_atlas`, `gfx_smokepuff_atlas`,
  `gfx_fog_wisp_afm` and kin under `effect_zfeather`, all drawn
  (SrcAlpha, InvSrcAlpha) with alpha test `gt0`) draw technique 4
  through `zfeather_dtex.hlsl` and `zfeather.hlsl`. VERIFIED (`--example
  techset_shaders common_mp effect_zfeather`, bytecode).
  - The vertex shader writes `clip.w * featherParms.x` and folds
    `saturate(clip.w * featherParms.x)` into the vertex alpha: the near
    fade. The pixel shader reads `floatZ` at the screen position and
    multiplies the alpha by `saturate(|abs(floatZ) * featherParms.x -
    clip.w * featherParms.x|)`. The depths are the view depth itself,
    not CoD2's `0.9995 (w - 4)` clip z (cod2-materials.md 9.5).
  - `featherParms` is a material constant (the argument's name hash
    1300144692 on both shaders), so each material carries its own scale.
- `r_zFeather` (iw3mp.exe 0x62b970, default 1, cod4-front-end.md 9.2).
  VERIFIED. Off, the technique set is remapped to the name without its
  `zfeather` token, the feature mask 1 (cod4-front-end.md 9.2, Specular
  Map). VERIFIED (the instructions, 0x6191bc-0x6191c8, and the table at
  0x6b1698). The plain `effect*` set has neither fade. INFERRED.

## 15. Emitted effects

- An element whose `effectEmitted` (+224) names an effect plays it along
  its own move: each update `FX_ProcessEmitting` takes the element's
  move from where it stood to where it stands, draws `emitDist` once an
  element (`base + amplitude * fx_randomTable[seed + 20]`), adds
  `emitDistVariance.base`, and walks the move a spacing at a time, each
  spacing adding a fresh `rand()` share of `emitDistVariance.amplitude`;
  the effect plays at each point along the move's direction, and the
  units left over are kept as a byte, 256ths of the largest spacing
  (`emitResidual`). The element lives to its life's end even when it
  draws nothing. INFERRED (`FX_ProcessEmitting`,
  `FX_UpdateElement_HandleEmitting`).
- Any element type emits, not only a model: `common_mp`'s emitters are
  the large bullet impacts' flying chunks (`impacts/large_brick`'s
  one-shot model, `impacts/brickimpact_em2`, `emitDist` 4, variance
  1 + 0..11; `large_rock`, `large_plaster`, `large_dirt`,
  `large_gravel`, `small_brick` alike), the helicopter crash's debris
  (`explosions/aerial_explosion_large`'s looping model,
  `fire/fire_smoke_trail_m` every 40 units), `explosions/tanker_explosion`'s
  sprites (`tanker_explosion_child`, 50) and `muzzleflashes/at4_flash`'s
  (`at4_flash_fire_child`, 5); mp_citystreets' `props/barrel_ignite`
  emits `fire/flame_small_em`. Every emitted name is an effect of the
  same zone. VERIFIED (the scratch walk).
- The emission elements an effect counts last (section 1) are copies of
  its emitted effects' one-shot elements, made when the effect was
  converted; `FX_TriggerOneShot` and `FX_BeginLooping` cover the looping
  and one-shot ranges only, so no play of the effect spawns them, and
  the emitted effect plays its own. INFERRED (`FX_CopyEmittedElemDefs`). Each
  copy matches its emitted effect's one-shot count here
  (`impacts/brickimpact_em2`: 1 one-shot, the copy 1). VERIFIED (the
  scratch walk).

## 16. Trails

- `FxTrailDef` (+244, 0x1C): `scrollTimeMsec` 0, `repeatDist` 4,
  `splitDist` 8, the vertex count and vertices (0x14: `pos[2]`,
  `normal[2]`, `texCoord`) 12 and 16, the index count and indices
  (`u16`) 20 and 24. VERIFIED (the walk follows the slots
  block-exactly, `cod4-fastfile.md` 10); the field names INFERRED.
  `vcod_cod4::assets::fx::FxTrail` keeps them.
- `common_mp` holds five trails, all looping elements, none elsewhere:
  `smoke/smoke_geotrail_rpg` (the RPG's `projTrailEffect`; scroll
  -100000 ms, repeat 128, split 100, life 8000 ms, `gfx_smoke_trail02_godray`,
  four cuts: two crossed, two diagonal), `smoke/smoke_geotrail_m203`
  (every `gl_*_mp`'s; -25000, 256, 250, 2000 ms, two diagonal cuts),
  `smoke/smoke_geotrail_hellfire` (`cobra_ffar_mp`, `hind_ffar_mp`; 100
  split, four cuts), `fire/jet_afterburner` and `smoke/jet_contrail`
  (the airstrike's `playPlaneFx`, split 1000, two crossed cuts), the last
  four on `gfx_smoke_trail01`. Each cut is a pair of vertices, one index
  pair. VERIFIED (the scratch walk).
- The runtime: the effect's `distanceTraveled` grows by its frame's move
  each update, and a cross-section (`FxTrailElem`) drops at every
  multiple of `splitDist` it passes, at the frame lerped there and the
  time lerped likewise, with the element's delay and its own life;
  `FX_BeginLooping` drops two at distance 0 when the effect starts. A
  section's right and up are the effect frame's second and third axes
  then, and it moves by the element's velocity graph from there. The
  draw (`FX_DrawTrail`) turns each live section into the cut's vertices
  at `pos + pos[0] * size[0] * left - pos[1] * size[1] * up` (rotation
  aside; 0x4a5c40 keeps the frame's axes 1 and 2, and 0x49784c negates the
  second as 0x49706f does a sprite's; VERIFIED, the instructions) and each
  index pair into a quad between neighbouring sections,
  `u` the section's distance over `repeatDist`, less the first section's
  whole repeats, plus the scroll's fraction of `msecDraw` over
  `scrollTimeMsec`; the first section, when it is the trail's very first,
  has alpha 0, and a spent section ahead of the first live one gives the
  tail a point lerped to where its neighbour's life would end. INFERRED
  (`FX_SpawnTrailLoopingElems`, `FX_SpawnTrailElem_NoCull`,
  `FX_GetOriginForTrailElem`, `FX_DrawTrail`,
  `FX_GenTrail_VertsForSegment`, `FX_GenTrail_IndsForSegment`).
- The vertex's `texCoord` is packed in the low half and `u` in the high
  one (`FX_GenTrail_VertsForSegment`). INFERRED. The packed
  vertex's shaders read the high half as the first coordinate:
  `vertcol_simple_fog_fo_dtex.hlsl` (`effect_falloff`'s techniques 4-6,
  24, 25) unpacks `o2.x` from bytes 2 and 3 and `o2.y` from bytes 0 and
  1, as iw3mp.exe 0x5648e0 takes the first coordinate from the high
  word (cod4-world.md 9.1).
  VERIFIED (bytecode, `--example techset_shaders common_mp
  effect_falloff`, `tools/re/d3d9dis.py`). So a trail's texture runs
  its first coordinate along the trail and its second across the cut;
  vcod had them the other way round.
- `smoke_geotrail_rpg`'s material, `gfx_smoke_trail02_godray`, is an
  `effect_falloff` set. Its vertex shader turns the vertex normal into
  the world, takes `d = dot(normalize(pos - eye), n)` and
  `f = saturate(d * d * falloffParms.z + falloffParms.w)`, writes the
  alpha `f * vertex.a` and the colour `lerp(falloffEndColor,
  falloffBeginColor, f) * vertex.rgb`; the pixel shader is `effect`'s
  `vertcol_simple_fog`. VERIFIED (bytecode). The material's constants:
  `falloffParms` (0.005263158, -0.05263158, 11.517542, -0.34729624),
  `falloffBeginColor` (1, 1, 1, 1), `falloffEndColor` (1, 1, 1, 0.5).
  VERIFIED (the zone). A cut is gone below 10 degrees off edge-on and
  whole past 20, so the crossed sheets read as a tube, never a flat
  sheet. A trail vertex's normal is `normal[0] * left + normal[1] * up`
  of its section. INFERRED (`FX_GenTrail_VertsForSegment`).
- Each sheet of the five trails is in the list twice, its two ends swapped and
  its normal turned round. VERIFIED (the zone). 0x497690 indexes a pair `i j` of
  two sections `a`, `b` as `a_i a_j b_i`, `b_j b_i a_j`, and the material culls
  back faces (9), so each side shows one of the two. VERIFIED (the instructions).
  Drawn without the cull, a trail is twice as dense as in 1.7. VERIFIED (films of
  a demo with the stock trails on moving tags).
- The colour is a vertex's too. 0x497750 copies a section's visual state (colour
  at +0x38) and 0x4977d0 writes that colour to each of its vertices (0x497953), so a
  quad runs from one section's colour to the next one's. The trail's very first
  section has alpha 0 there (0x4989dc..0x4989e6), and the lerped tail point keeps
  the spent section's size and colour at the end of its life (0x4988a4..0x4989be,
  0x499287). VERIFIED (the instructions). The alpha of each section of
  `smoke_geotrail_hellfire` is a random mix of two curves, 229 and 62 at half its
  life, so one colour a quad shows as steps of 100 units. VERIFIED (the zone, a film
  of the stock trails in both clients).
- vcod: `FxQuad::rgba` has a colour for each corner, and `Falloff::apply` is the
  shader's at each. A trail's ring starts at `a_j`, so that the index pattern splits
  it from `a_j` to `b_i` as 0x497690 does. Trap: without the falloff the RPG's trail
  draws its four cuts whole from every side, as wide flat sheets.
- `CG_Missile` plays the weapon's `projTrailEffect` bolted to the
  missile's `tag_fx` once an entity (the trail flag, cleared by
  `CG_ResetEntity`). INFERRED.
- The airstrike's jets draw no trail in vcod: `playPlaneFx` runs
  `playFxOnTag` in the frame `spawnPlane` made the plane, so the events
  ride the plane's entering snapshot, and `CG_ResetEntity`'s
  `ET_PLANE` arm sets `previousEventSequence` to the entity's
  `eventSequence`, which skips them. INFERRED (`_hardpoints.gsc`
  `doPlaneStrike`). In the live
  run no `fire/jet_afterburner` or `smoke/jet_contrail` played. VERIFIED
  (the test's effect list, ours). Whether 1.7's arm is the same is not
  measured; a retail airstrike capture would settle it. `iw3mp.exe`
  registers `fire/jet_afterburner` (string 0x6cc0ac, `FX_Register` at
  0x43f11b, stored at 0x84f2a8) and nothing reads that slot.
  VERIFIED (the disassembly: the store is the address's only
  reference).

## 17. Distortion (`distortion_scale_zfeather`)

What the heat haze of explosions, fires and exhausts draws: a sprite
that bends a copy of the frame behind it.

- `common_mp`'s distortion materials, all on `distortion_scale_zfeather`:
  `gfx_distortion_heat` (`distortionScale` (5, 5)),
  `gfx_distortion_heat_far` (10, 10), `gfx_distortion_ring_light`
  (15, 15) and `gfx_distortion_ring_heavy` (75, 75); techniques 4 and 5
  carry one state, (SrcAlpha, InvSrcAlpha), alpha test `gt0`, no depth
  write, depth test less-equal. VERIFIED (`--example techset_shaders
  common_mp distortion_scale_zfeather`, which prints both techniques'
  states and the constants). The constant's hash is `R_HashString`'s
  0xF37B6913. VERIFIED (the zone's argument; the materials' unit test).
- Technique 5 (emissive, `distortion_scale_zfeather_dtex.hlsl` and
  `distortion_zfeather.hlsl`) binds the material's colour map to the
  pixel shader's `normalMapSampler` (s4), code sampler 10 to
  `colorMapSampler` (s0) and 18 to `floatZSampler` (s5), code constants
  0x33 and 0x34 (`clipSpaceLookupScale`, `clipSpaceLookupOffset`) and the
  world view projection. VERIFIED (the pass's arguments). The names sit
  in the shaders' constant tables. VERIFIED. That code sampler 10 is the
  resolved scene (`resolvedPostSun`) is INFERRED from the
  shader's screen lookup into it (cod4-world.md 3.5 shows a sampler
  number whose name does not hold on 1.7, the spot's shadow map).
- The vertex shader: the screen lookup `o5 = (clip.x lsx + clip.w lox,
  clip.y lsy' + clip.w loy, 0, clip.w)` with `lsy' = -lsy`, `lookupScale`
  carrying the minus as its second component; the tangent (texcoord 1)
  and the binormal `tangent x normal`, each turned by the matrix without
  its translation, give `o3 = ds.x * v.r * (t.x lsx, t.y lsy, 0, t.w)`
  and `o4 = -ds.y * v.g * (b.x lsx, b.y lsy, 0, b.w)` (`ds` the
  `distortionScale`, `v` the vertex colour, both y terms with `+lsy`);
  the colour out is `v.bbba`, and the clip z rides out on its own.
  VERIFIED (bytecode).
- The pixel shader: `n = 2 * map.rg - 1` at the texcoord, the bent
  lookup `o5 + n.x o3 + n.y o4` and the plain one `o5`, both `texldp`
  (projected: control bits 0x01 on the opcode token); the copy's colour
  at the bent point where `|floatZ| - clip z >= 0` there, else the copy
  at the plain point; out the colour times `v.b`, the alpha the map's
  times `v.a`. The plain `distortion.hlsl` (`distortion_scale`, no
  material of `common_mp` on it) takes the map unscaled and no depth
  test. VERIFIED (bytecode).
- `r_distortion` (name 0x706cd0, description "Enable distortion" at
  0x706cbc) registers at 0x62c59f through `Dvar_RegisterNew` (0x56c350)
  with `ebx` as both its default and flags, as `r_zFeather`'s
  registration (0x62b96d) does: default 1, archived. VERIFIED (the
  disassembly; `r_zFeather`'s default in cod4-front-end.md 9.2).
  Retail resolves the scene into `resolvedPostSun` after the lit pass
  (`R_DrawLights`) and before the emissive one when it is on and one
  local client plays, and skips a technique that needs the copy when it
  is off. INFERRED (`RB_Draw3DInternal`,
  `R_SetupMaterial`).

A frag on mp_backlot's wood, filmed in both clients: with the haze sprite's
place and rotation of retail's film (read at 0x496ffd) vcod bends the same
pixels the same way. The left sixth of the picture, where nothing else of the
blast draws, is 2 to 12 of 255 off over the 350 ms it is bent, against 7 to 31
with another play's random numbers and 21 to 37 between two films of 1.7. Over
five plays each the counts, sizes, alphas and spread of the blast's sprites are
equal at every age. VERIFIED (retail's memory, the films).

vcod differs in one way: its split copies the unlit opaque surfaces too,
which retail draws in the emissive pass after its copy. D3D9's half texel in
`lookupOffset` (0x632a6f) is in vcod's projection (cod4-world.md 15). The fx
tangent is INFERRED (the sprite's own frame is not read). To see the world set, `sv_cheats 1` and
`setviewpos -525 77 -116 -90 -5` on mp_overgrown face the window of glass
bricks from inside the building.

## 18. What 1.7 culls and fades, from one view

At mp_crash's intact red sedan (`setviewpos -279 1396 233 -15 28`)
retail draws no smoke, and vcod drew mp_crash's createfx smoke, mist and
fire over the town (cod4-client-perf.md 20).
What 1.7 does with an effect element between its spawn and its pixels,
read off iw3mp.exe:

- Dvars, registered in one function (0x499390..0x4997ef, `Dvar_RegisterNew`
  0x56c350): `fx_enable` (pointer at 0x110ce88, default 1), `fx_draw`
  (0x110ceac, 1), `fx_cull_elem_spawn` (0x110ceb4, 1),
  `fx_cull_elem_draw` (0x110ce90, 1), `fx_cull_effect_spawn` (0x110ce8c,
  **0**), `fx_visMinTraceDist` (0x110cea0, 80, the float at 0x70b568)
  and `fx_drawClouds` (0x110cea4, 1). VERIFIED (the pushes and stores).
- The spawn. `FX_SpawnElement` (0x4a25b0) asks `FX_CullElemForSpawn`
  (0x4a0b90) while `fx_cull_elem_spawn` is on, with the effect frame's
  origin (frame + 0x10) and the fx camera (system + 0xb0). VERIFIED (the
  arguments). A cull drops that spawn: the range test of section 5,
  then, with flag 0x4, `FX_CullSphere` (0x4a6290) of that origin at
  `spawnFrustumCullRadius` (+0x24) against the camera's
  `frustumPlaneCount` (camera + 0x94) planes. VERIFIED (the
  instructions). `FX_CullSphere` culls when `dot(normal, p) - dist <=
  -radius` for any plane, the planes 16 bytes apart from camera + 0x10.
  VERIFIED. The planes: the view's forward through the eye, then the
  four sides off `tanHalfFovX` and `tanHalfFovY`, and a sixth at the far
  plane when `R_GetFarPlaneDist` is positive (`FX_SetNextUpdateCamera`).
  INFERRED.
- `fx_cull_effect_spawn` (0x4a0c10, read at 0x4a115c) culls a whole
  effect only when every looping and one-shot element culls; off by
  default. VERIFIED (the loop and the default).
- The draw. Each element's setup calls `FX_EvaluateDistanceFade`
  (0x498010, from 0x49934f): with `fadeInRange` (+0x14) or `fadeOutRange`
  (+0x1c) amplitude set, the camera distance through `FX_ClampRangeLerp`
  (0x497fb0: 1 inside the base, 0 past base plus amplitude, linear
  between), the fade in's value and one less the fade out's, the smaller
  of the two times 255 plus 0.5 (the doubles at 0x70aee0 and 0x70ace8)
  stored truncated at draw state + 0x9c. VERIFIED (the instructions).
  `FX_EvaluateVisualState` scales the alpha byte by it, `alpha * fade
  >> 8` (0x496d77). VERIFIED. Unset, the fade stays 255
  (`FX_SetupVisualState`), so every element's alpha loses its last
  1/256. INFERRED.
- The sprite's draw cull (0x497af0, `fx_cull_elem_draw`): a sphere of
  the larger of its two sizes at its position against the camera's
  planes, five only with flag 0x400. VERIFIED. The GPU clips what it
  culls, bar the far plane's sixth. Neither it nor the spawn reads the
  world's cells or portals, and the sprites go to the emissive code mesh
  list (`R_AddCodeMeshDrawSurf`) with no cell test: an effect
  behind a wall draws, depth tested. INFERRED.
- `fx_visMinTraceDist` is read only by the smoke's query (18.1), whose
  three callers (0x4038af, 0x42de13, 0x42e09d) lie outside the effect
  spawn and draw code, so it fades nothing an effect draws. VERIFIED (the
  calls).

vcod runs the range test, the frustum test and the distance fade, not the
sixth plane, nor the 1/256 every unfaded element loses.

At the sedan spot (`--example fx_ranges -- mp_crash -279 1396 233 -15
28` at commit `e4203eef5`, cg_fov 65 at 16:9; VERIFIED, the zone and the
example):

| effect, distance | element | 1.7 |
|---|---|---|
| `fire/firelp_small_pm`, 1182 | 2, `gfx_smk_white_atlas`, fade in 1000 + 200 | spawns, alpha 23/255 |
| `fire/firelp_small_pm`, 1330 and 1398 | 2 | past its 1250 range |
| `dust/dust_wind_slow_yel_loop`, 1600 | 1, `gfx_smk_white_atlas`, flag 0x4, radius 250 | outside the frustum |
| `smoke/battlefield_smokebank_S`, 1253 and 1438 | 0, fog wisps, fade in 2000 + 500 | spawns, alpha whole |

So the smoke column over the town is the nearest fire's element 2,
which 1.7 draws at 9% and vcod, with the range test alone, drew whole. Everything else vcod draws
there 1.7 draws too: the dust spirals and hallway smoke (no fades, no
0x4), the fires' flares and flames. `cod4_fx::tests::
crash_fire_smoke_fades_with_distance_and_spawns_in_view` runs mp_crash's
ambience from that view for 10 s: the fire smoke draws under a fifth of
its alpha (at most 0.036 over 5 sprites), and none with the view turned
180 degrees. VERIFIED (the test, ours; it fails with the fade left
out). `renderer::cod4_worldfx_live::cod4_live_crash_sedan_spot_smokes_fills_and_writes_floatz`
holds the same on the live session, a `setviewpos` to the spot turned to
yaw -56 (the fire 1177 units off; five smoke sprites at alpha 0.001 to
0.040). VERIFIED (the test, ours). At the first view's yaw -15 that fire
sits on the frustum's edge: inside at 16:9 and cg_fov 65 (41 degrees
off the view against a half fov of 40.4 and the radius's 3.9), outside
at the live harness's 5:3. The setviewpos drops the player to the
ground there, the eye at z 234, not 293. VERIFIED (ours).

### 18.1 What smoke hides

- **What counts.** `FX_GetElementState` (0x4991e0) runs for each live element of
  each effect once a drawn frame, before the sprite's own cull, and hands one with
  flag 0x1000 to 0x4a61e0: its place, its drawn `size[0]` (+0x78) and its drawn
  alpha byte, times the distance fade, over 255 (0x49935f..0x4993a0). VERIFIED (the
  instructions). The stock zones carry the flag on billboard sprites alone, in
  three effects: `smoke/smoke_grenade_11sec_mp` (its 7 to 12 puffs of up to 150
  units and its 40 of up to 300), `smoke/smoke_grenade`, whose puffs live 30 s and
  more, and `breakables/exp_wall_cinderblock_96` (10 puffs of up to 101). VERIFIED (a walk
  of every `mp` zone). The flares, fires, dust and the frag's smoke hide nothing.
- **The list** holds 16 bytes an entry, the place, the size times 16 and the share
  of light let through (1 less the alpha, times 65536) as words, at most 255. There
  are two, at 0x124fc80 and 0x1250c90; the draw's end swaps them and empties the new
  one (0x49910f..0x499127), so a frame reads the last one's. VERIFIED (the
  instructions).
- **The query** (0x4a2b20) rates a way from the eye to a point: 1 when it is shorter
  than `fx_visMinTraceDist` (80, a cheat dvar), else the product of the shares of each
  entry whose middle projects onto the way, neither before the eye nor past the end,
  and lies nearer to it than its size. VERIFIED (the instructions). So a puff hides at
  an alpha over 0.8, two at over 0.56 each.
- **Two slips of 1.7** change nothing one sees with the stock effects. The writer
  fills the entries from 1 on and the query reads from 0, so the last one drawn does
  not count. And a puff whose alpha byte is 0 stores 65536 in a word, 0: for its last few
  ms, some 40 at most, it hides all behind it. VERIFIED (the instructions). A name
  lasts through that, its fade-out takes 250 ms or more. vcod has neither.
- **Who asks**: the crosshair's scan and the names over heads (cod4-hud.md 17, 17.1),
  which hide under 0.2, and 0x4038af, which refuses a target only at 1e-4 or less.
  VERIFIED. That the last is the aim assist's is INFERRED. The signs over heads, the
  sprites in the scene and the compass do not ask.
- vcod: `FxSystem::visibility`, off `attr::BLOCKS_SIGHT`, which `cod4_fx::primitive`
  sets. CoD2 has the flag as `blocksSight` and the same query, but on its server
  alone (cod2-hud.md 19.6).

## 19. The light an effect takes

- **Per effect.** An effect whose def has flag 1 (+4) takes the light at its
  origin once, as it spawns (0x4a1243..0x4a128c): `R_GetAverageLightingAtPoint`
  (0x628c20), five bits a channel, red lowest, into the effect's word at +0x16.
  Without the flag the word is 0xff. A runner's effect takes its own, at its own origin. VERIFIED (the
  instructions, retail's memory).
- **The light** (0x628c20). `R_LightGridLookup` (0x627e90, cod4-world.md 3.1) at
  the point. Unless its vote is primary light 1, the sun, the mean is 0 and the
  share 128. Else the corners on light 0, 1 or 255 count, by their weights: the
  mean of the 56 directions of the blended set, truncated (0x626d70), and the
  share of light 1 in 255ths; no corner gives 0 and 255. The result is the mean
  plus the sun's colour (`GfxWorld` +0xc8, +4) times half the share, held to
  0..255 and truncated. VERIFIED (the instructions).
- **Per element** (0x496b60, from the visual state's 0x496d18 while the elem def's
  byte 249 is above 0): each channel's five bits take their top three again below,
  `c`; the element's channel scales by `255 + (2 c - 255) * fraction / 255` in
  255ths, held to 0..255. VERIFIED. So a light over the middle brightens, one
  under it darkens. Of `common_mp`, mp_crash and mp_cargoship 338 elements carry a
  fraction, 192 of them 89.
- vcod: `LightGrid::average_at`, `mapworld::effect_light` on the level's
  effects, `FxSystem::light`, `fx::sim`'s `lit_scale` (in `f32`, not in bytes).
  `render_pins::an_effects_light_is_retails` holds ten points of mp_crash to what a
  retail client had packed for the effects it played there. The smoke grenade's
  cloud in crash_smoke lay in the shade (88, 80, 64): its picture's brightest mean
  went from 195 to 168, and to 160 with the order of 20; retail's is 147.

## 20. The order effects draw in

- **Within an effect** (0x49fe80, 0x49fdd0, as its new elements spawn). Each is
  put into the effect's list by its elem def's sort order (byte 248), the lower
  first; among equals before the first one that is no farther from the camera
  than itself at that time (0x49fbe0, 0x49fd00). Elements above type 3 are
  passed over, one without a visual ends the search. VERIFIED (the
  instructions). So the list is in order of sort, then far to near at the spawn.
- **Between effects** (0x49fa00, once a frame before the draw, 0x5fb0f9): an
  insertion sort of the ring of active effects (0x115d100 +0x1bc) by the squared
  distance of the effect's origin (+0x54) to the camera, far first. Within a
  ten thousandth (0.9999 and 1.0001 at 0x70b780, 0x70b778) two effects of one
  owner (the word at +0x14) go by the byte at +0x1b, the lower first; two of
  different owners stay as they were, the older first. VERIFIED (the
  instructions).
- **The effect's byte.** A runner's child (0x4a2670, element type 10 alone) takes
  the runner's sort order (0x4a1f13) and its owner. Any other effect is its own
  owner and has 0xff, which the first comparison turns into the mean of its
  elements' sort orders without the runners', at most 254 (0x49f9a0). VERIFIED
  (the instructions; retail's memory showed `small_vehicle_explosion` at 7 and
  the `grenadeexp_concrete_1` it starts at 1, one owner, one origin).
- **The draw** (0x498ec0). Effect by effect in that order: its sprites (the list
  at +8), then the list at +0xc; after all effects, their trails. VERIFIED.
- **Materials.** A code mesh (0x61a570) goes to list 13 with sort key 48, to 14
  with 24, else to 12, and a cloud (0x61a7b3) by the same rule. Only list 12 is
  sorted by the draw-surf key (0x5fa4d8); the lists are merged by sort key
  (0x5fa5a3). VERIFIED. So key 48, which nearly all stock sprites have, keeps the
  order above whatever the material, the clouds and flares of key 43 lie under
  it, and the `_sort` sparks of key 58 over it.
- vcod: `FxSystem::build_quads`, `cod4_groups`; the renderer's stable sort by
  material sort does the rest. It differs in two ways: equal sprites of one
  effect go far to near by the frame's distances, not the spawn's; and a looping
  element's spawns count as one effect by name and place (`instance_of`), as they
  are one in retail. CoD1 and CoD2 order in their own ways.
- **The tracers.** `CG_DrawTracer` (0x458390) writes a beam into the list at
  0x110bb00 (0x458478), and 0x492ab0 hands the list to the code mesh (0x492d5c, to
  0x61a570) at 0x4990ad, before the effects' draw at 0x4990df. VERIFIED (the
  instructions). `gfx_tracer` has key 58, VERIFIED (`localized_common_mp`),
  so a tracer lies over the sprites of key 48 and under the `_sort` sparks.
- What it changed: a grenade's and a car's fireball stay white-hot over the smoke
  they start, as in retail's pictures of crash_blasts.

## 21. The impact marks

- **Two materials.** A decal element's visual is a pair, `mc/<name>` (a model
  set, gameFlags 0x10) then `wc/<name>` (a world set, 0x12): all 38 pairs of
  `common_mp`. VERIFIED (the zone). 0x49c880 (element type 9, 0x4a267f) picks a
  pair, and 0x49c750 marks the world with the second (0x49c82b), then static
  models and entities with the first (0x49c868). `fx_marks`, `fx_marks_smodels`
  and `fx_marks_ents` (0x499545, 0x499587, 0x4995c9) register 1. VERIFIED (the
  instructions).
- **The size.** Half the square's side is the first visual sample's `size[0]`,
  `base + amplitude r` at entry 26 past the element's seed (0x49c8a3..0x49c8f5); the
  colour is drawn as a sprite's (0x496c30). VERIFIED (the instructions). Of
  `common_mp`'s decals plaster's and ceramic's holes are 3.54 plus up to 3.46, cloth's,
  asphalt's, rock's and the blood on a wall shrink by up to 12 to 39%, the rest have one
  size. VERIFIED (the zone). vcod: `fx::cod2::to_emitter`.
- **The light is the surface's.** 0x623e10 copies the surface's lightmap, probe
  and primary light (`GfxSurface` +0x14, +0x15, +0x16) into the mark's context,
  and 0x61a670 puts them into the draw-surf key, as a world surface's
  (cod4-world.md 12.1), under technique 7. VERIFIED (the instructions). So a hole
  is lit as the wall around it: by its lightmap, its probe, its sun, spot or omni
  light and their shadows, and by the hole's own normal and specular maps.
- **Which surfaces** (0x6225f0 for the world, 0x624579 for brush models). Not one
  whose material is a decal (stateFlags 4, +0x3d) or `nomarks` (gameFlags 4, +4),
  nor one whose `surfaceTypeBits` (+0x10) lack one of the mark's: concrete's
  (0x10) falls on concrete alone, metal's (0) on anything. 0x623e41 and 0x623e5d
  then leave out a surface without a lightmap (31) or a probe (0) for a `wc/`
  mark. VERIFIED (the instructions). So concrete's mark lies on the wall and not
  again on the stain painted over it, and no mark on a fence or a grating.
- **Each surface once.** The gather (0x623440) reads a leaf tree's `surfaceCount` and
  `startSurfIndex` (+0x1a, +0x1c at 0x622afe) and the cull groups' ranges (0x623303),
  not the tree's no-decal pair. VERIFIED (the instructions). The no-decal ranges name
  the same surfaces once more: 92384 of 117039 on 17 of the 21 stock maps. VERIFIED (the
  zones). vcod's `MarkWorld` takes the soups the trees and cull groups list.
- **The vertex** (0x49dc00): the surface's position, lightmap coordinates and
  normal, cut by the mark's square; the mark's one axis as the tangent, a
  binormal sign of -1 (0x70ad40), the element's colour. VERIFIED.
- **The draw.** Its sort key 24 puts a mark on list 8 (0x61a6fa..0x61a712), with
  polygon offset 2 and no depth write. VERIFIED (the instructions, the zone).
- **The order.** List 8 is not sorted: of the lists 6 to 8 only 6 is (0x5fa3f5), and the
  merge (0x5fa496) copies each as it is. The marks go in as their chain has them
  (0x49d900, one for the world, one for each model or entity). 0x49ba20 puts a new mark
  before the first of its material and light (0x49b530), but at the head of the chain
  when it meets one before that whose sphere overlaps its own, and at the end when it
  meets neither. VERIFIED (the instructions). So of two marks that overlap the newer
  lies under the older. On mp_crash's ground a concrete hole, which falls on one
  triangle alone, lies under the dirt marks round it. VERIFIED (the picture). vcod:
  `MarkPool::place_of`.
- **No end.** 0x49c750 is handed no life, and nothing changes a mark's colour
  after 0x49bdb0. An impact's pieces on the world are one mark. The pools
  (0x49b5d0) hold 512 marks, 2048 groups of two triangles in one light (0x49b960)
  and 3072 groups of two points (0x49b9d0). A new mark that finds one of them
  empty frees whole marks until it fits: the one drawn longest ago (+4), of those
  the one placed first (+8, 0x49b910). The frame count (0x1114430) goes up before
  a frame's effects (0x452794); 0x49cf30 writes it to the marks the frame draws,
  not to one whose sphere the camera culls (0x49d945), and a new mark starts with
  the frame before (0x49bf09). So the marks out of view go first. A map load and a
  restart empty the pools. VERIFIED (the instructions).
- **Too large is none.** 0x625bb0 allows a mark 255 triangles and 765 points after
  the cut; 0x623f52 and 0x623f69 stop at a polygon of `n` points when fewer than
  `3n - 6` triangles or `n` points are left, and the mark is not placed
  (`R_MarkFragments: Too many triangles to mark`). VERIFIED (the instructions,
  the string).
- **Static models.** 0x6259e0 takes up to 32 whose box meets the box around the
  mark's cube (0x623550); 0x625870 cuts the surfaces of each one's LOD 0
  (0x6249a0), at most 64, by the rules above for the material and the types, with
  no test of a lightmap or a probe. 0x625c50 turns each triangle into the world
  and cuts it as a wall's. Each model gets a mark of its own; one too large ends
  the walk. The mark keeps the model's number, probe and primary light (+0x44,
  +0x45), and 0x646115 draws it with the model's light grid block (+0x46): it is
  lit as its model. VERIFIED (the instructions). It is drawn while the model is
  (`smodelVisData`, 0x49dac1), at whatever LOD, so it goes with the model past the
  cull distance (0x63ae3d). VERIFIED (the instructions). `fx_marks_smodels 0`
  hides them (0x5fa3be).
- vcod: `MarkPass::bind_lit` binds the world's material on every light of the
  surfaces and the models' on every light of the static models, for the pipelines
  each draws with. It takes every static model in reach, not 32, and counts one in
  view as drawn when a wall hides it.

### 21.1 The marks on entities

- **Which.** A client-side bullet's effect names the entity it hit (0x458ba2,
  0x4a14f0), each contact its own: the first (0x455c0d), an exit (0x4560f8), an
  entry behind it (0x456154). A runner hands it to its children
  (0x4a1f75..0x4a1f89), but not one bolted to a bone (0x4a1f47), and an element's
  impact effect names none (0x4a3f1d). `cg_marks_ents_player_only` (0x748650, 0 by
  default) leaves out other players' bullets (0x458b69). The server leaves
  `groundEntityNum` of its `EV_BULLET_HIT` events unwritten, so with
  `sv_clientSideBullets 0` no entity takes a mark. VERIFIED (the instructions of
  both binaries).
- **The cut.** A brush entity (`solid` 0xffffff) takes the `wc/` mark (0x49bf80),
  a model entity the `mc/` one (0x49c570), in the pose of that moment (0x625690).
  Each surface of the first LOD on each bone (`XRigidVertList`) is a mark of its
  own, cut in the bone's space (0x624a50). 0x625510 leaves out decals, `nomarks`,
  surfaces without the mark's types, those skinned over several bones (0x625585)
  and the bones a script hid. Marks have a kind, +0x33 & 0xc0: 0 the world, 0x40 a
  static model, 0x80 a brush entity, 0xc0 a model. VERIFIED (the instructions;
  seven rounds on a brush entity left seven of 0x80 in the running client).
- **The draw.** They are drawn where the bone or the brush entity stands (0x49d230,
  0x49d720, 0x49d7c0) as their entity is (0x5f94f0), with no cull of their own, and
  each of them counts as drawn that frame. VERIFIED (the instructions, the pictures
  of a door, a car and a brush slab that turn).
- **The end.** All of an entity's marks go when the next snapshot lacks it
  (0x44df56..0x44dfeb) and when its type or model is another (0x435130, 0x49c960);
  those on a bone when it is hidden (0x49ca60). Of a player or a corpse each model
  counts alone (0x49cbc0). A teleport frees none. VERIFIED (the instructions, the
  pictures of a car that becomes its wreck and of a door deleted and followed by
  another). So a number freed and spawned again with the same model between two
  snapshots would keep its marks, but `G_Spawn` (`cod4_lnxded` 0x80cbbe8) takes a
  number again only 500 ms after it was freed, unless over 1021 are in use. VERIFIED
  (the instructions).
- **A model's normal is not turned.** Trap: for a round on a model entity 0x58d113
  copies the struck triangle's normal in its bone's space, and neither 0x57f0c0 nor
  the bullet (0x459ab3..0x459b04) turns it into the world. The cut turns it into
  the bone's space once more (0x625690), and its test for triangles within 60
  degrees (0x623c80) then finds none. On a sedan at yaw -70 the side window's
  normal came out as (0.01, 0.95, 0.32), and one of ten hits left a mark. VERIFIED
  (the running client in gdb). So retail's holes are on models that stand near yaw
  0, and on roofs and bonnets at any yaw. The impact effect takes the same normal.
  A brush entity's trace turns it (0x4f54a0).
- vcod: `MarkPool::strike`, `carry` and `free_entity`. Its trace turns the normal,
  so a hole is on every model that takes one, at any yaw. A model's marks go
  through the entity pass with its instance's bones, a brush model's through the
  world's lit pass.

## 22. The smoke grenades round the killcam

- `CG_PlaySmokeGrenadesAtTime` (0x43f570) runs on the first snapshot (0x44d5f6) and
  when a next snapshot enters or leaves the killcam (0x44d654, 0x44d67d): its
  `deltaTime` (+0x8a8) against the flag at 0x79e864. No other caller. VERIFIED (the
  instructions).
- It ends every play of `props/american_smoke_grenade_mp` (0x74b52c, registered at
  0x43ef02) with what their runners started (0x4a1cb0, 0x4a1ba0). CoD2 ends every
  effect there (cod2-efx.md 6.10), 1.7 this one. VERIFIED (the instructions).
- Then it plays the effect for each entity of the next snapshot with `eFlags`
  0x10000 whose `customExplode.startTime` is not ahead of `cg.time` and whose
  `time2` is not past, at its `trBase`, as of its `startTime`. Forward is
  `ByteToDir` of the last event's parm, up 0x55fed0's perpendicular, with no turn
  by chance. VERIFIED (the instructions).
- The stock smoke grenade's effect is a runner of `smoke/smoke_grenade_11sec_mp`,
  whose last sprite ends 12.5 s in, and the grenade's model for 60 s. VERIFIED
  (`common_mp`).
- A dedicated Linux server sends no such entity (cod4-combat.md 10.3.2). In a demo
  off it retail's client drops the cloud as the killcam starts, shows none in the
  replay nor of a grenade thrown meanwhile once it is over, and a demo that starts
  4 s into a cloud shows none. VERIFIED (the retail client's pictures).
- With the entity on the wire (a demo off vcod's server) the retail client has the
  cloud a second old as the killcam starts and growing through it, the one thrown
  meanwhile as it ends, and one as the demo starts. VERIFIED (the pictures).

vcod: `Cod4Effects::smoke_grenades`, against the snapshot's time, as its events are
raised with the snapshot.

## 23. The laser (`cg_laserForceOn`)

- 0x43a590, called through 0x43a940 from the view weapon alone (0x456e90, past the
  test that the gun draws, 0x456dd1): under `cg_laserForceOn` (0, cheat, 0x43c539), or
  night vision with the weapon's `laserSightDuringNightvision`, which no stock weapon
  sets (cod4-gsc.md 9.5.2). VERIFIED (the instructions).
- It starts at the gun's `tag_laser`, else its `tag_flash`, along the tag's first
  axis: a trace of `cg_laserRangePlayer` 1500 under 0x2806831 past the own client.
  VERIFIED (the instructions). It is `CG_Trace`'s call of 0x459ef0, with two trailing
  zeros, not the rounds' locational one (12.2), so it passes a script model with no
  `solid`, as mp_crash's cars. VERIFIED (the instructions, the retail client's
  pictures).
- The beam goes into the tracers' pool (12): one segment, no screw, `gfx_laser`, up to
  `cg_laserEndOffset` 0.5 short of the hit, white, its alpha 1 at the gun and
  `(int)((1 - fraction) * 255)` at the end. Its half width is `cg_laserRadius` 0.8 at
  the gun, at the end times `1 + d * cg_laserFlarePct (0.2) * 0.01`, `d` from the eye to
  the end. VERIFIED (the instructions and the constants).
- Under `cg_laserLight` (1, archived, 0x43c6a4) a light goes into the list at 0x1113680:
  from `cg_laserLightBeginOffset` 13 off the gun to `cg_laserLightEndOffset` -3 short
  of the hit, so 3 past it, plus `cg_laserLightBodyTweak` 15 when the hit's contents
  meet 0x2004000. Shorter than 4, it is 4 long about its middle. Its radius is
  `cg_laserLightRadius` 3 times the beam's widening. VERIFIED (the instructions and
  the constants).
- `laser.hlsl` blends (InvDestColor, One). With `D` the detail map at
  `uv * 0.1 + (0.01 x + 0.007 z + 0.05 t, 0.01 y + 0.007 z)`, the point `(x, y, z)` on
  the beam's axis and `t` the time, and `D'` the same map at 3.2 times that, it writes
  `lerp(fogColor, colour * (4 D D' + 0.2), fog) * alpha`: dust that drifts through the
  beam. VERIFIED (bytecode, `--example techset_shaders localized_common_mp laser`).
- `post_light.hlsl` blends (One, One) with no depth test. It takes the point behind the
  pixel from `floatZ` and writes the colour map at u = its distance from the light's
  line over the radius. VERIFIED (bytecode, `post_light`). Retail draws it on an
  eight-sided prism round the line (0x49f330), vcod over the whole screen: outside the
  radius the map's edge is black.

vcod: `cod4_laser` places them, `renderer::cod4_laser` draws them as two runs of the
effects' list, ahead of the sprites of their sort (0x4990ad, 0x4990b8). The other
`cg_laser*` numbers are constants.
