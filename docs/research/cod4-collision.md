# CoD4 1.7 collision: the clip map as the shared trace kernels read it

What `vcod_cod4::collision::ClipMap` builds out of a map zone's
`clipMap_t`, how the CoD2-family kernels in `vcod_common::clipmap` trace
it, and what is new over CoD2 (`cod2-d3dbsp-format.md`, "What the trace
reads" and "The trace"). The zone walk and the record sizes are in
`cod4-fastfile.md` ("col_map_mp / col_map_sp") and `cod4-world.md`
section 6.

Sources:

- The 21 stock MP map zones of the 1.7 client install
  (`zone/english/mp_*.ff`, `_load` zones aside), read by the gate
  `crates/cod4/tests/clip_census.rs` (`COD4_DIR`). A fact read out of
  them is VERIFIED.
- `cod4_lnxded` 1.7, stripped; its trace functions carry no strings. A
  claim labelled INFERRED that names no 1.7 address is not yet confirmed
  on 1.7.

## 1. Records

Offsets inside each record. Every pointer is stored as an offset token
into the clip map's own arrays and becomes an index as `cod4-world.md`
section 6 says.

| Record | Size | Fields | Label |
|---|---|---|---|
| `cplane_s` | 0x14 | normal 0, dist 12, type byte 16, sign bits 17 | see below |
| `cNode_t` | 8 | plane pointer 0, children i16 at 4 and 6 (negative: `-1 - leaf`) | layout INFERRED |
| `cLeaf_t` | 0x2C | first AABB tree u16 0, AABB count u16 2, brush contents 4, terrain contents 8, mins 12, maxs 24, leaf brush node 36, cluster i16 40 (CoD2's runtime leaf, stored) | layout INFERRED |
| `cLeafBrushNode_s` | 0x14 | axis byte 0, `leafBrushCount` i16 2, contents 4; leaf: brush list pointer 8; split: `dist` 8, `range` 12, `childOffset` u16 16 and 18 | layout INFERRED |
| `cbrush_t` | 0x50 | mins 0, contents 12, maxs 16, `numsides` 28, sides pointer 32, `axialMaterialNum` i16 `[2][3]` 36 (`[0]` the min sides), `baseAdjacentSide` 48, `firstAdjacentSideOffsets` i16 `[2][3]` 52, `edgeCount` u8 `[2][3]` 64 | layout INFERRED |
| `cbrushside_t` | 0xC | plane pointer 0, material u32 4, `firstAdjacentSideOffset` i16 8, `edgeCount` byte 10 | layout INFERRED |
| `CollisionPartition` | 0xC | triangle count byte 0, border count byte 1, first triangle i32 4, borders pointer 8 | layout INFERRED |
| `CollisionAabbTree` | 0x20 | CoD2's lump 34, field for field | layout INFERRED |
| `CollisionBorder` | 0x1C | CoD2's lump 32, field for field | layout INFERRED |
| `cmodel_t` | 0x48 | mins 0, maxs 12, radius 24, its `cLeaf_t` at 28 | layout INFERRED |
| `cStaticModel_s` | 0x50 | `nextModelInWorldSector` u16 0, xmodel 4, origin 8, `invScaledAxis` 3x3 at 20, absmin 56, absmax 68 | layout INFERRED |
| `XModelCollSurf_s` | 0x2C | triangles pointer 0, count 4, mins 8, maxs 20, bone 32, contents 36, surface flags 40; each triangle 0x30: plane, `svec`, `tvec` (four floats each), CoD2's lump 31 without vertex and edge indices | layout INFERRED |

- Plane type is 0..2 where that normal component is exactly 1, else 3;
  the sign bits are the negative components, as CoD2's
  `CMod_LoadPlanes` computes them. 0 planes of the 21 maps differ.
  VERIFIED (the census's "plane rule misses").
- Every node child, partition and AABB index is in range. VERIFIED
  (`cod4-world.md` 6).
- The census's point contents read every tested brush through the leaf
  layout (section 4). VERIFIED.
- Stored brush contents are the runtime ones: CoD2's `CMod_LoadBrushes`
  mask is already applied, and the census reads each through point
  contents. VERIFIED (section 4).
- The census's static model rays hit through the collision surface
  layout (section 4). VERIFIED.

## 2. What the kernels share with CoD2

- The leaf brush trees come prebuilt, in the node shape CoD2's
  `CMod_PartionLeafBrushes_r` builds at load: a positive count is a leaf
  of that many brushes, a negative one walks the next node first (CoD2's
  `straddlers`), 0 only the children; `childOffset[0]` is the side above
  `dist`, `[1]` the side below, `range` CoD2's clearance; node 0 is
  never a root. INFERRED (`CM_TraceThroughLeafBrushNode_r`,
  `CM_TestInLeafBrushNode_r`, `CM_PointContentsLeafBrushNode_r`).
  `vcod_cod4::collision` maps each node onto `clipmap::BrushNode` one for
  one and copies the leaf lists into one run.
- `CM_Trace`'s set-up, `CM_TraceThroughTree`, `CM_TraceThroughLeaf`,
  `CM_TraceThroughBrush` (axial sides against the capsule's box, other
  sides against the nearer sphere), `CM_PositionTest`, `CM_TestInLeaf`,
  `CM_TestBoxInBrush`, `CM_PointContents`, `CM_CullBox`, the AABB tree
  walk with its partition stamps and `CM_TraceCapsuleThroughBorder` test
  in CoD2 1.3's order, so CoD4 runs CoD2's kernels, the border and the
  float model excepted (below). INFERRED.
- `CM_Trace`'s set-up keeps more on the x87 stack than CoD2's, which
  stores each value. `cod4_lnxded` 0x811ce5c (the function that compares
  its model with 0xfff at 0x811d21d and ends with the 0.7 walkable test
  at 0x811d259), per axis at 0x811ce9f..0x811cfb8: the box's centre
  offset `(mins + maxs) * 0.5` stays on the stack; the half box (trace
  work +0x5c), the shifted start (+0) and the shifted end (+0xc) are each
  stored once; the sweep (+0x24) is the unrounded shifted end less the
  stored start, rounded once, and the middle (+0x48) is the stored start
  plus the unrounded end, halved. VERIFIED (the instructions). So where
  the shifted end needs more bits than a float holds (a player's z plus
  35), 1.7's sweep is the move's own length, and CoD2's set-up rounds it
  first. `clipmap::trace::Sweep::new` takes 1.7's arithmetic for a map
  with indexed triangles. Before it, a dead body sliding off a curb 0.1
  above mp_crash's terrain met the floor 414 ulps of the fraction early,
  the plain slide stopped one ulp of x short of the step's, so ours took
  the step and kept the falling velocity where retail snapped to the
  ground (cod4-combat.md 15). VERIFIED (the gate, the traced fractions).
  The walk replay's exact rows went from 73 to 410 with it (cod4-pmove.md
  15.1). `mesh_pins`' synthetic sweeps on mp_crash, mp_backlot and
  mp_carentan moved with it, 5 to 34 more hits and 14 to 118 more
  `startsolid` per map in 79k to 440k traces; their digests are retaken
  under 1.7's set-up, which no capture contradicts. VERIFIED (the pins
  under both set-ups).
- The brush kernel keeps its values on the x87 stack too. 1.7 inlines
  `CM_TraceThroughBrush` in the leaf brush walk at 0x811ab08 (the
  function that recurses on itself at 0x811ab63 and offsets each node
  test by 0.125, 0x820e270), its leaf arm at 0x811ad67..0x811b40e.
  VERIFIED (the instructions):
  - Axial sides: `d1 = (start - bound) * sign - half` (the capsule's
    half extents at trace work +0x90..+0x98) and `d2` from the end, both
    left on the stack; `fmin(d1, 0.125)` is `0.125 - d1 < 0` picked by
    `fcmovb` on the stack (0x811afc5..0x811afdf); the fraction `(d1 -
    0.125) * recip * sign` (recip at +0x18..+0x20) is never stored.
  - Other sides: the lift `|sphere_z * normal.z|` is one stored float
    (0x811b13c), the distance `(radius + dist) + lift` and both ends'
    dots less it stay on the stack, and so does the enter fraction `(d1
    - 0.125) / (d1 - d2)` (0x811b1dc).
  - The enter fraction rides the stack across every axial side and
    plane and is stored once, into the trace (0x811b37c). The leave
    fraction is stored at each update (0x811b2e7, 0x811b326), the
    compare after a plane's update taking the unrounded quotient
    (0x811b32b).
  - A sweep with no entering side that stayed inside every one sets
    `allsolid`, a fraction of 0 and surface flags (trace +0x10) of 0
    (0x811b3fd..0x811b407).
  vcod's CoD2 kernel (`cod2_lnxded` 0x08059dc0, cod2-d3dbsp-format.md)
  stores each distance and fraction, as its trace A/B reads them. INFERRED.
  `clipmap::trace::Cx::trace_brush_kept` is 1.7's arm, taken with the
  set-up above. Before it, the walk capture's step onto a 0.78 brush
  slope at 70300 landed a few ulps of x off retail's and the walk replay
  never resynced from there; with it `cod4::wire_ab`'s walk matches all
  789 rows (cod4-pmove.md 13.2, 15.1). VERIFIED (the gates).
- `iw3mp.exe` 1.7's `CM_Trace` (0x4f4d30) stores each of these as CoD2
  does: the centre offset, the shifted end and the sweep each go through
  a float (0x4f4e1f, 0x4f4e4c, 0x4f4e65). VERIFIED (the instructions).
  The client's prediction keeps the server's set-up all the same
  (cod4-client-view.md 5.1).
- `iw3mp.exe`'s trace walk: 0x4f4d30 calls the tree walk 0x4f4920
  (recursive), whose leaf is 0x4f40b0; that calls 0x4f3fc0 for the
  brushes (into the leaf brush node walk 0x4f3c40, then 0x4f37e0 per
  brush) and 0x4f2250 for the AABB trees (into 0x4f2000, whose partitions
  go to 0x4efce0, 0x4f05c0 and the border arm 0x4f1ae0). VERIFIED (the
  calls). That 0x4f37e0 is `CM_TraceThroughBrush` and 0x4f05c0 the
  capsule against the triangles is INFERRED (their shape; 0x4f05c0 reads
  the radius and the sphere offset, trace work +0x88 and +0x8c).
- The client's walks keep vcod's float model but for one split. The leaf
  arm 0x4f40b0 runs the brushes (0x4f3fc0) while the fraction is not 0,
  then the AABB trees while it stays so (0x4f40f4). 0x4f3fc0 grows the
  leaf's box by the half box, each bound stored (0x4f3fc7..0x4f400a), and
  culls it through `CM_TraceBox` (0x4f6d00), which stores each `d1`, `d2`
  and fraction and moves the enter and leave fractions on the sign of a
  stored difference (0x4f6d3f..0x4f6dfa), as `Cx::trace_box_culls` does.
  The leaf brush walk 0x4f3c40 stores `t1`, `t2` and the offset `(half +
  0.125) - clearance` (0x4f3cb1..0x4f3cd3), takes `fmin`, `fmax` and `1 -
  frac` off stored differences, `1 / |t2 - t1|` and both fractions stored
  (0x4f3dc2..0x4f3e05), and each point of the split stored
  (0x4f3e54..0x4f3eb2, 0x4f3ef8..0x4f3f50), as `Cx::trace_brush_node`
  does. VERIFIED (the instructions).
- The tree walk 0x4f4920 splits as that walk does on an axial plane, but
  on any other it stores the dot with each end before taking `dist` off
  it (0x4f49b2, 0x4f49d5), and its offset there is not CoD2's 2048: 0.125
  (0x700be8) for a point (trace work +0x84, set at 0x4f511c..0x4f5146 when
  the half box sums to 0), else the stored `+0x9c + 0.125` (0x4f49ee),
  where `+0x9c` is `sqrt(stored(|half box|^2))` stored (0x4f4f11..0x4f4f35,
  through 0x401050). VERIFIED (the instructions). `Cx::trace_tree` takes
  both under `TraceFloats::Cod4Client` (`Sweep::box_radius`). The slack
  only prunes the walk; no take reads a difference. VERIFIED (the gates).
- The server's tree walk (`cod4_lnxded` 0x811c19c, which `CM_Trace` calls
  for the world at 0x811d73b) splits with the same slack: on a non-axial
  plane 0.125 (0x3e000000, 0x811c21a) when trace work +0x84 is set
  (0x811c225), else `+0x9c + 0.125` (0x811c234..0x811c23a, 0.125 at
  0x820e270), and on an axial one the half box plus 0.125 (0x811c2d0).
  `+0x9c` is the root of the squared half box kept, stored
  (0x811d05d..0x811d075). The dots, the distances and the slack stay on
  the stack (0x811c1e6..0x811c23a). VERIFIED (the instructions).
  `Cx::trace_tree` takes the box's radius for both 1.7 models; CoD2 keeps
  2048. With 2048 the walk also visits leaves past the one that left a
  sweep all solid, and the normal such a sweep ends with can be another
  brush's: `mesh_pins`' synthetic sweeps on mp_crash, mp_backlot and
  mp_carentan read otherwise under the two slacks only on sweeps that end
  all solid at fraction 0. VERIFIED (the pins under both, ours).
- The client's brush kernel (0x4f37e0) runs at the client's 53-bit
  precision (cod4-player-anims.md 11) and stores as CoD2's does: each axial
  `d1`, `d2`, `fmin(d1, 0.125)`'s difference and each fraction is a float
  (0x4f383a..0x4f3978); each side's `dist` (0x4f39fd), `d1` and `d2`
  (0x4f3a27, 0x4f3a48), `0.125 - d1`, `d1 - d2` and `d1 - 0.125`
  (0x4f3a6d, 0x4f3ab7, 0x4f3abd) and the enter and leave fractions
  (0x4f3ada, 0x4f3b2b) are stored. Unlike CoD2's port it stores each
  side's dot with the start or the end (0x4f3a15, 0x4f3a40) before
  taking `dist` off it, and a sweep all inside zeroes the surface flags
  (trace +0x10, 0x4f3b8f). VERIFIED (the instructions).
  `TraceFloats::Cod4Client` takes it; `ClipMap::trace_client` is the
  client's trace, which the physics worlds' sweep and the ragdolls use
  (cod4-gsc.md 3.6.9).
- Two other differences: `CM_TestBoxInBrush` culls on strict bounds
  where CoD2's accepts a touch, on the server (0x811a9b2..0x811aa25) as on
  the client (below), VERIFIED (the instructions, section 3.3), and the
  AABB position walk stops at the first child that starts solid
  (0x8115e4d), VERIFIED (the instructions, section 3.3; ported in the
  indexed arm, section 3).
- The client's `CM_TestBoxInBrush` (0x4f3140) culls on strict bounds: a
  brush whose maxs is at or under the box's lower bound, or whose mins is
  at or over its upper bound, is passed (0x4f3140..0x4f31b5). Per side it
  stores the dot with the start (0x4f31dc), the lift `|sphere_z n.z|`
  (0x4f31f1, through 0x401000) and `(dist + radius) + lift` (0x4f320f),
  and the box is out when their stored difference is over 0 (0x6ffa44,
  0x4f3223). A box inside every side takes fraction 0, `startsolid`,
  `allsolid`, the brush's contents and surface flags of 0
  (0x4f323e..0x4f3254). VERIFIED (the instructions).
  `Cx::test_brush` takes it under `TraceFloats::Cod4Client`.
- The client's position test (0x4f36c0, `CM_Trace`'s still arm at
  0x4f510f) grows the box by 1, each bound stored (0x4f36da..0x4f3772),
  lists the leaves through 0x4f2c60 (0x400 of them), and per leaf until
  `allsolid` runs the brush walk (0x4f3360: the leaf's box must overlap
  the bounds strictly, 0x4f3373..0x4f339b; the node walk 0x4f3270 as
  `Cx::test_brush_node`), then, unless that left it solid, the AABB trees
  (0x4f22b0). VERIFIED (the instructions). Its triangles: section 3.1.
- 1.7's capsule border is not CoD2's. Past the end and height tests, the
  tree walk computes the wall top's height at the contact,
  `z_slope * along + z_base` (0x81173c4, the border's +0x10 and +0xc),
  less the capsule centre's, and compares it with the capsule's half
  offset (trace work +0x8c) and that plus the radius (+0x88); two calls
  to 0x811626a follow (0x8117406, 0x81174c8). 0x811626a reads the
  border's start, length, base and slope (+0x14, +0x18, +0xc, +0x10) and
  calls 0x81150ae, the sphere-edge kernel the triangle arm calls
  (0x8117458). VERIFIED (the disassembly).
- So a wall top beside the capsule's straight part but within a radius
  of an end sphere's centre is met by that sphere, against the top edge
  from the border's start to its end, then the end it passed
  (`CM_TraceSphereThroughBorder`, 0x811626a). INFERRED (the branches and
  the call's arguments). CoD2's kernel (0x08057046) has no such arm; the
  server's border (`Cx::capsule_border4`, section 3) and the client's
  (`Cx::capsule_border_client`) take it for CoD4's indexed partitions
  (`Cx::border_sphere`).
- Without that arm a capsule run at mp_carentan's 8-unit curb at (881,
  1880, -48), whose top lies 26 under the capsule's centre, swept through
  the terrain and ended 8 units inside it, all solid, while the position
  test there read solid. VERIFIED (the clip map traced,
  `a_sideways_capsule_meets_a_low_terrain_border_with_its_sphere`).
- The brush edges (`brushEdges`, `baseAdjacentSide`, the per-side edge
  counts) are read only by the physics' brush collision (the client's
  dynamic entities), never by the trace. INFERRED. vcod builds no edges.
- The leaf array ends with leafs no BSP node reaches: mp_crash has 2165
  leafs, 34 past the tree beside its 33 submodels, and each submodel's
  brushes sit, in model space, in one of those as well as in their
  `cmodel_t` leaf. VERIFIED (the census's "leafs past the tree", 32 to 77
  per map; mp_crash's leafs 2132.. each list one submodel's brushes). A
  world trace never reaches them; `ClipMap::world_leafs` lists the ones
  it does.
- The last leaf brush node names brush `numBrushes`, the run-time box
  brush (`cod4-world.md` 6); vcod appends a placeholder brush with no
  contents at that index. INFERRED (Q3's `CM_InitBoxHull`).

## 3. What is new: triangles and walkable edges

Triangles are three u16 vertex indices each into `verts` (`triIndices`,
`3 triCount` u16s), with no stored plane, so CoD2's triangle kernels do
not apply. `vcod_common::clipmap` carries them as an `IndexedMesh` beside
the shared records; the AABB tree walk takes its indexed arm
(`clipmap/mesh4.rs`) when one is present. All INFERRED:

- A point sweep (`CM_TracePointThroughTriangle`) meets a triangle it
  crosses front to back inside its edges, at the exact crossing: no
  0.125 clip epsilon, unlike CoD2's and every capsule test. Face normal
  `(v0 - v2) x (v0 - v1)` normalized.
- A capsule (`CM_TraceCapsuleThroughTriangle`) tests the sphere nearer
  the face (the lower one, the upper under a downward face) against the
  face 0.125 out. A contact outside an edge sweeps the sphere against
  that edge's line (`CM_TraceSphereThroughEdge`, radius grown by 0.125);
  past an edge's end, against that vertex (`CM_TraceSphereThroughVertex`).
  The vertex normal takes one Newton step of the reciprocal length
  instead of a root.
- `triEdgeIsWalkable` holds a bit per triangle edge, bit `3 tri + k` for
  the edge opposite vertex `k`, LSB first within each byte, `(3 triCount
  + 31) / 32 * 4` bytes (size VERIFIED, `cod4-fastfile.md`). An edge
  contact sets `trace.walkable` from its bit, a vertex contact from the
  AND of the bits of the edges the sweep passed; a face or brush contact
  clears it. `CM_Trace` closes with `walkable = normal.z >= 0.7` when no
  kernel set it and the trace did not start solid. `ClipTrace::walkable`
  carries it; CoD2 never sets it.
- A position test (`CM_PositionTestCapsuleInTriangle`) is solid when the
  capsule's axis segment comes within its radius of the triangle, by the
  tests section 3.1 reads off both 1.7 binaries.

The point sweep's float model. 1.7 inlines it in its tree walk
(`cod4_lnxded` 0x81169e3..0x81179c8) on the x87 stack, VERIFIED (the
disassembly):

- The edge differences stay on the stack except where the code stores and
  reloads one (`e01.x`, `e01.z` in `n.y`, `e02.y`, `e02.z`).
- The cross product's components are each one stored float (`n`), kept
  on the stack for `proj = delta . n` and `t`.
- `v0 - start`'s y is a stored float. Its x is stored for the edge
  coordinates (reloaded at 0x8116b87) but stays on the stack for the
  depth `(v0 - start) . n` (0x8116b19..0x8116b43).
- The normal is `Vec3NormalizeTo` (0x8192a64: squared length and root on
  the stack, each component times the reciprocal, one store) of the
  stored `n`.
- The fraction is the stored `t` over the stored `proj`.

`mesh4::point_tri4` takes those stores. With plain `f32` the walk
capture's frag landed a last bit off at its terrain bounce; with them it
lands on retail's. VERIFIED (`the_frag_flies_on_ours_as_on_retail`).
With the depth off the stored x as well, the port left the fraction 1 to
3 ulps off the binary's on 152 of 20000 random point sweeps, at either
precision; with the kept x it answers all 20000 (section 3.2). VERIFIED
(the vectors, the runs, ours).

The capsule's float model, inlined in the same walk at
0x8116cd1..0x8117aa6. VERIFIED (the disassembly), each item:

- The face. `v0 - v1` is three stored floats; `v0 - v2` stays on the
  stack for the cross product, its stored copy (ebp-0x3c) serving the
  edge tests. `n.x` and `n.y` are one store each; `n.z` is stored and
  kept. The closing speed is `(sweep.y n.y + stored(sweep.x n.x)) +
  sweep.z n.z`, compared unrounded and then stored (0x8116d52..0x8116d85).
  `Vec3NormalizeTo` (0x8192a64) returns the length in `st(0)`, stored as
  the face's scale (0x8116d9d).
- The sphere's z (the start's, less or plus the end sphere's offset by
  the stored normal's z sign, `fcmovnb` at 0x8116dd5) stays on the stack
  and is stored for the edge kernel's argument. The lead point `start -
  r n - v0` and its gap along `n` are kept. The fraction is `(scale *
  -stored(gap - 0.125)) / closing`, one product and one quotient off the
  stored scale and closing speed, rounded once (0x8116e67..0x8116e8c).
  vcod computed `-((gap - 0.125) / closing) * scale` in `f32`, which
  left mp_crash's terrain z a bit off.
- A face contact past the plane already (gap under 0) measures from
  its foot on the plane, kept; a centre within a radius gives fraction 0
  and `startsolid` (0x811729f..0x8117324).
- The edge coordinates. `s = v01 . m` (`m = sweep x foot`, kept) stores
  each partial sum (0x8116ee7..0x8116f0e) and is compared unrounded;
  `t = v02 . m` off the stored `v02` is kept. `m` goes through three
  floats across the first edge's call (0x811754a..0x8117571), `t`
  through one across the second's (0x8116f6c..0x8116f79), and the third
  test is `closing > t - stored(s)` (0x8117226..0x8117236).
- The edge kernel (`CM_TraceSphereThroughEdge`, 0x81150ae) returns 0 for
  a strike written into the trace, 1 for none, 2 and 3 for past the
  first and the second end. The sphere's offset from the edge's start is
  three stored floats; `along x sweep` is kept, its squared length
  stored after each partial sum; the reach `0.125 + r` is kept and
  stored; the half chord `sqrt(room * len2) / across2` is stored
  (0x81151f1); the entry, the edge's squared length (stored) and the
  point's offset from the line are kept; the normal is that offset times
  `1 / stored reach`, x off the kept offset, y and z off their stores
  (0x81152e3..0x811530b). From inside the cylinder the normal is
  `Vec3NormalizeTo` of the stored offset and `startsolid` is `len2 *
  (r^2 across2 - stored(off^2)) > stored(mid)^2` (0x8115405..0x8115440).
- The corner (0x8117354..0x81176f9, 0x8117a06..0x8117aa6). The offset,
  closing speed, squared distance and discriminant are kept; the graze
  test is `b^2 * 0.001 > disc` (0.001 at 0x8209640). The fraction is
  `(-sqrt(disc) - b) / |sweep|^2` (trace work +0x34), kept. The normal's
  three components are each stored, times `1 / (0.125 + r)` kept, then
  times the Newton step's `(3 - |k|^2) * 0.5` (3.0 at 0x8209658, 0.5 at
  0x8209628), x off its kept product and y, z off their stores
  (0x81176c2..0x8117707). A sphere within reach takes fraction 0 and
  the offset times `1 / sqrt(dist2)`.

`mesh4::capsule_tri4`, `sweep_edge` and `vertex4` take this model.
Before it, `cod4_moves_ab`'s walk had its z a bit off on the terrain on
24 rows and a zero vz's sign on 11, the mantle capture's walk-off z on 7,
and `placeSpawnPoint`'s drop stopped a bit under retail's; with it all
of them match retail. VERIFIED (the gates). The position test is
section 3.1's.

The border sphere (`CM_TraceSphereThroughBorder`, `cod4_lnxded`
0x811626a; eax the trace work, edx the border, ecx the trace, the
sphere's offset `dz` on the stack), VERIFIED (the instructions), each
item:

- The top's near end is `start ny + nx dist` and `dist ny - nx start`,
  each kept and stored once, and `z_base` (0x811627a..0x811629e). The far
  end takes the kept `start + length`: x is `nx dist + stored(ny (start +
  length))`, y `ny dist - (start + length) nx`, z `length slope +
  z_base`, each kept (0x81162a1..0x81162ce).
- The edge handed to 0x81150ae is the near end less the far one off the
  kept values, each component stored once (0x81162d3..0x81162e3); the far
  end's three are then stored (0x81162ba, 0x811630c, 0x811630f) for its
  corner. The sphere is the start with `stored(dz + start.z)`
  (0x81162f1..0x81162f7).
- Past an end (0x81150ae's 2 or 3, 0x811631a..0x811632b) the corner is
  inlined, once per end (0x811638f.., 0x811633c..). The offset from the
  corner, the closing speed, `dist2`, `reach^2 = (0.125 + r)^2` and the
  gap `dist2 - reach^2` are kept; a gap at most 0 (0x81163f8, 0x811650f)
  is within reach, else `b^2` and the discriminant `b^2 - gap |sweep|^2`
  are kept and the graze test is `b^2 0.001 > disc` (0x8116413,
  0x811652a). The root is the inline `fsqrt`, kept (`sqrtf` only for a
  NaN, 0x8116423..0x811644d); the fraction `(-root - b) / |sweep|^2` is
  kept and compared with the trace's (0x811647c, 0x811658f).
- The contact point `offset + f sweep` is kept; times the kept `1 / (0.125
  + r)` (1.0 at 0x820a318) it gives `k`. Past the near end, `k.x` is off
  the point's x stored (0x81164bc); past the far end every component is
  off the kept point (0x81165cf..0x81165de). The normal is `k.x h`,
  `stored(k.y) h` and `h stored(k.z)` with `h = (3 - |k|^2) 0.5` off the
  kept `k` (0x81165f3..0x8116611); `walkable` is cleared (0x8116614) and
  the fraction stored once.
- Within reach the normal is the offset times `1 / sqrt(dist2)`, kept,
  each component stored once, the fraction 0, `walkable` clear and
  `startsolid` set when the kept `r^2` is over `dist2`
  (0x811663a..0x81166c4, 0x81166cd..0x8116735).

`Cx::border_sphere` and `border_corner` take this model.

The server's border arm, inlined in the trace's AABB tree walk
(`cod4_lnxded` 0x811673a; per border of the partition, `+0x8` its
`0x1c`-byte records, from 0x8117073 when the sweep moves sideways and
trace work +0x8c is not 0, 0x8116fb1..0x8117001), runs
`CM_TraceCapsuleThroughBorder`'s tests with section 2's end spheres and
keeps nearly every value. VERIFIED (the instructions), each item:

- The approach `sweep.x nx + sweep.y ny` is kept and the arm goes on
  unless it is at least 0 (0x8117087..0x81170a1); the reach `r + 0.125`
  is stored (0x81170af). The distance off the line `(start.x nx + start.y
  ny) - dist`, `reach` less it and the fraction over the approach stay on
  the stack (0x81170c6..0x81170e7), and so do the tests `f >= fraction`
  and `-reach > |sweep| f` that pass the border (0x81170f9, 0x8117110).
- The hit's z `sweep.z f + start.z` and `along = ((sweep.x f + start.x)
  ny - (sweep.y f + start.y) nx) - start` are kept (0x811711a..0x8117145);
  `0 > along` is past the near end (0x811714f), `along > length` past the
  far one (0x8117160); between them the fraction is lifted to 0 by
  `fcmovbe` after the hit's z took it (0x81173bc..0x81173c2).
- Past an end, its corner `(s ny + dist nx, dist ny - s nx)` (`s` the
  start, or the kept `start + length`) less the start is kept, but for
  the far corner's y, stored (0x81171a2); then `b = sweep . offset`
  (passed at or over 0), `c0 = |offset|^2` and `c0 - reach^2` are kept
  (0x8117741..0x8117753, 0x811784f..0x8117867).
- A corner within reach (`0 > c0 - reach^2`) is passed when the stored
  `|z_base - start.z|` or `|start.z - (length slope + z_base)|` (that sum
  kept) is over the half offset; else the normal is `(nx, ny, 0)`, the
  fraction 0, `walkable` cleared and `startsolid` set when the kept `r^2`
  is over `c0` (0x8117915..0x811797f, 0x8117aab..0x8117b06).
- Else the discriminant `b^2 - (c0 - reach^2) |sweep|^2`, its `fsqrt`
  and the fraction `(-b - root) / |sweep|^2` are kept; the corner is
  passed at or over the trace's fraction or at or under 0
  (0x8117767..0x81177db, 0x811787b..0x81178ef), else the hit's z is taken
  off it and `along` is 0 or the length (0x81177e1..0x81177f6,
  0x81178f5..0x8117909).
- The wall top's height over the hit `(along slope + z_base) - hit.z` is
  kept (0x81173c4..0x81173ca). Over the half offset it is met by the
  upper sphere when under the kept `r + half` (0x81173e6..0x81173f2),
  under `-half` by the lower when over the kept `-half - r`
  (0x811749d..0x81174b1), each through 0x811626a; otherwise the straight
  part meets it: the fraction rounded once, `walkable` cleared, the
  normal `(nx, ny, 0)` (0x8117714..0x8117735).

vcod ran CoD2's kernel there, which stores the approach, the distance,
the fraction, the hit and each corner's values and leaves `walkable` as
it was. `Cx::capsule_border4` is this arm.

`tools/re/cod4_kernel_server_vectors.py` runs 0x81150ae and 0x811626a in
`x87emu` at the server's 64-bit precision (`prec=64`) on the client
script's generated inputs, then again at 53 bits, and the border arm
through the walk 0x811673a on one leaf node whose partition holds no
triangle and the one border: 52 edge, 68 border sphere and 190 border
cases, one per path through their compares and contacts after
(`crates/cod4/tests/fixtures/clip/kernels-1.7-server.txt`). One edge
case leaves a normal's z a last bit apart at 53 bits, its offset from
the line cancelling to 1e-9 of the reach; the fixture carries both. No
border case parts at 53 bits.
`mesh4::vectors::the_server_kernels_answer_as_cod4_lnxded` reads every
case back from the server's port to the bit, at 64 bits for that one too
(section 3.2).
CoD2's kernel in the border arm's place parts on 29 of the 190, 22 in
`walkable`, the rest in the fraction's last bits. VERIFIED (the
vectors). Under the `f32` ends and corner vcod ran before,
10908 of `mesh_pins`' 650000 sweeps on mp_crash, mp_backlot and
mp_carentan read otherwise: 2661 in the normal alone, the rest in the
fraction too (up to 20322 ulps of one near 0), 115 of them in
`walkable`; the digests are retaken under this model. The server's
position test (section 3.1) leaves every pin as it was. VERIFIED (the
pins under each, ours). Under the border arm the same pins read
otherwise on 19445 sweeps: the float model alone (`walkable` cleared in
both) moves 18841, 17398 in the fraction (13497 of them by up to 4 ulps,
8 by more than 1000: fractions near 0, a corner met first or a sphere
met where CoD2's kernel let the sweep through), 1426 in the normal alone
and 38 in `startsolid` or `allsolid`; clearing `walkable` alone, on
CoD2's floats, moves 800, in `walkable` only. The digests are retaken
under the arm. VERIFIED (the pins under each, ours).

The client's capsule (`iw3mp.exe` 0x4f05c0) runs the same tests in the
same order but stores nearly every value, at its 53-bit precision.
VERIFIED (the instructions), each item:

- `v0 - v1` and `v0 - v2` are six stored floats (0x4f05f6..0x4f062c);
  `n`'s three components are one store each (0x4f0650, 0x4f066a,
  0x4f0674). The closing speed `(sweep.y n.y + n.x sweep.x) + sweep.z
  n.z` is stored, then compared (0x4f0691..0x4f06a0).
- The normal is 0x55f6e0's: the squared length `(x^2 + y^2) + z^2`
  stored, its root through 0x401050 stored, `1 / len` stored, each
  component one store; the stored length is the face's scale (0x4f06b3).
- The sphere's z is stored (0x4f06ee); the lead point `sphere - r n` is
  three stores (0x4f0714..0x4f0734), less `v0` three more
  (0x4f073f..0x4f0755); the gap `(n.y l.y + n.x l.x) + l.z n.z` is
  stored (0x4f0779). The fraction is `-(((gap - 0.125) scale) /
  closing)`, rounded once (0x4f085a..0x4f0871).
- Past the plane: `sphere - v0` stored, the distance stored (0x4f07d9),
  the test `stored(r^2) > d^2` (0x4f07e1..0x4f07fc), the foot three
  stores (0x4f082a..0x4f0842).
- `m = sweep x foot` is three stores (0x4f08ad, 0x4f08bf, 0x4f08cd);
  `s = (m.y e01.y + m.x e01.x) + m.z e01.z` and `t` likewise off `v0 -
  v2` are stored before their compares (0x4f08ed, 0x4f098c); the third
  test is `closing > t - s` (0x4f0a30..0x4f0a43). The face contact's
  fraction goes through 0x4093c0 against 0 (0x4f0b18).
- The edge kernel 0x4eff70 and the corner 0x4f0370 get the stored
  sphere (calls at 0x4f0919, 0x4f09bf, 0x4f0a81, 0x4f0b4d).

`mesh4::capsule_tri_client` takes this model. With the server's model
instead, the shipment take's step 25 sweep put a bottle a z ulp off
retail's and the watermelon's step 27 sweep a chunk an ulp of x; with it
both match retail on every step. VERIFIED (`phys_ab`, cod4-gsc.md
3.6.9). Those takes ran with the server's edge and corner kernels, before
the client's below were ported, and match with either. VERIFIED (the
runs, ours).

The client's edge kernel (0x4eff70) runs the server's tests in the same
order and returns the same codes (0 struck, 1 none, 2 and 3 past an end),
storing nearly every value. VERIFIED (the instructions), each item:

- The sphere's offset from the edge's start is three stores
  (0x4eff7e..0x4eff9b), `across = sweep x along` three more
  (0x4effad..0x4effcf); the offset along it `(across.y o.y + across.x o.x)
  + across.z o.z` and `|across|^2` are one store each (0x4efff7,
  0x4f0007). The reach `r + 0.125` is stored (0x4f0017), `off^2` kept as
  a double (0x4f0025), `reach^2` stored and the room `reach^2 across2 -
  off^2` stored (0x4f002f..0x4f003d), none when it is at most 0.
- `|along|^2` is stored (0x4f0071), `room len2` stored into 0x401050's
  root (`sqrt` of the float, stored), the half chord `root / across2`
  stored (0x4f0096). `w = offset x along` is three stores (0x4f00b4,
  0x4f00cb, 0x4f00da), `mid_scaled = across . w` one (0x4f00fa); `mid =
  mid_scaled / across2`, `half + mid` before its test and the entry `mid -
  half` (0x4f014c) are each stored.
- From inside (an entry under 0): `s = -(offset . along)` is stored
  (0x4f01a6), `k = s / len2` stored, the foot `offset + k along` through
  0x403ae0 (each component `along k + offset`, one store); the foot's dot
  with the sweep is stored before its test against 0 (0x4f0220); the
  normal is 0x55f6e0's of the foot (0x4f0240), and `startsolid` is `len2
  stored(r^2 across2 - off^2) > mid_scaled^2` (0x4f0250..0x4f0270).
- From outside: the entry point `offset + enter sweep` is three stores
  (0x4f02a1..0x4f02bb), `s` stored (0x4f02e1), `k` stored, the foot
  through 0x403ae0, `1 / reach` stored (0x4f0336); the normal is its
  three products with the foot, one store each (0x4f0344..0x4f0354), the
  fraction the stored entry (0x4f035b).

The client's corner kernel (0x4f0370; the triangle's and the border's,
`walkable` its argument) stores as the edge's does. VERIFIED (the
instructions), each item:

- The offset from the corner is three stores (0x4f037c..0x4f0390), the
  closing speed and the squared distance one each (0x4f03bd, 0x4f03e8);
  the reach `r + 0.125` is kept and the gap `dist2 - reach^2` stored
  (0x4f0406).
- Within reach: 0x401050's root of the distance, `1 / root` stored
  (0x4f042d), the normal three stored products, fraction 0, `walkable`
  (0x4f0452), and `startsolid` when `stored(r^2) > dist2`
  (0x4f0469..0x4f047e).
- Else `b^2` is stored (0x4f0496) and the discriminant `b^2 - gap
  |sweep|^2` (0x4f04aa); the graze test is `b^2 0.001 > disc` (0.001 a
  float widened, 0x70af98); the fraction `(-root - b) / |sweep|^2` is
  stored (0x4f04dd). The normal: `offset + f sweep` three stores
  (0x4f04fd..0x4f0515), times the stored `1 / reach` (0x4f0528) three
  more, its squared length stored and `(3 - len2) 0.5` stored (0x4f0577;
  3.0 at 0x70add8, 0.5 at 0x70ace8), times it three more.

The client's point sweep against a triangle (0x4efce0, which the AABB
walk 0x4f2000 calls for a point at 0x4f20c0) stores what the server
keeps: `v0 - v1` and `v0 - v2` are six stores (0x4efd09..0x4efd43), `n`
three (0x4efd67, 0x4efd81, 0x4efd91), the closing speed one (0x4efdbe),
`v0 - start` three (0x4efdd7..0x4efdeb), the depth one (0x4efe11), `m =
sweep x (v0 - start)` three (0x4efe45..0x4efe65), `s` and `t` one each
(0x4efe8d, 0x4efecd); the third test is `s - t < closing` off the stored
two (0x4efee0..0x4efeeb), the normal 0x55f6e0's of `n` (0x4efef8) and the
fraction the stored depth over the stored closing speed (0x4efeff..0x4eff09).
VERIFIED (the instructions).

The client's border arm (0x4f1ae0, per border at 0x4f2153 when the sweep
moves sideways and the capsule has a length, 0x4f2118..0x4f2139) runs
`CM_TraceCapsuleThroughBorder`'s tests with 1.7's end spheres (section
2). Where it parts from vcod's CoD2 kernel, VERIFIED (the instructions):

- The distance off the line stores the dot `start.x a + start.y b`, then
  its difference with `c` (0x4f1b32, 0x4f1b3d); the CoD2 kernel keeps
  the dot.
- A corner within reach clears `walkable` (0x4f1ca8, 0x4f1e5e) and sets
  `startsolid` when `stored(r^2) > c0` (0x4f1cbc..0x4f1cc4).
- The far end's distance `start + length` is kept (0x4f1d6c), and its
  height less the start's, `start.z - stored(slope length + base)`,
  stored (0x4f1e0a..0x4f1e1e).
- The wall top's height over the hit, `(slope along + base) - hit.z`, is
  one store (0x4f1f13..0x4f1f21); the CoD2 kernel stores the height
  first. A top within `sphere_z` of it is met by the straight part, which
  clears `walkable` (0x4f1fb4); above by less than `stored(sphere_z + r)`
  (0x4f1f48) the upper sphere, below by less than `stored(-sphere_z - r)`
  (0x4f1f8a) the lower, each through 0x4f19f0 (0x4f1fa4).

0x4f19f0 builds the top's two ends, each component rounded once off kept
products and the far end's kept `start + length` (0x4f1a0d..0x4f1a55),
sweeps the sphere at the edge between them through 0x4eff70 (0x4f1a99),
then, past an end, at that end through 0x4f0370 with `walkable` clear
(0x4f1aaa, 0x4f1ac7). VERIFIED (the instructions).

The client's `CM_CullBox` (0x4efb10, called at 0x4f2013 by the AABB
trace walk and at 0x4f2193) stores each axial bound `half + half_sweep`
(0x4efb64, 0x4efb90, 0x4efbb6) and each cross bound (0x4efc06, 0x4efc4d,
0x4efc94) before its compare; vcod's CoD2 kernel keeps them. VERIFIED
(the instructions).

`mesh4`'s `point_tri_client`, `sweep_edge_client`, `vertex_client`,
`capsule_border_client` and `border_sphere_client`, and `Cx::cull_box`
under `TraceFloats::Cod4Client`, take this model; `mesh4`'s tests pin an
input per arm where the two models part. VERIFIED (the tests, ours). The
edges take (cod4-gsc.md 3.6.9) tells the edge kernel apart: the sweep
that catches each of its two shards on a terrain ridge ends on 0x4eff70,
and with the server's edge kernel (`sweep_edge`) in the client's trace
both part from retail's, by an ulp of the fraction and the normal's low
bits. VERIFIED (the run, ours, the swap on a lab build). The bone take
(cod4-gsc.md 3.6.9) tells the point kernel apart: its one hit, a
ragdoll's tunnel-test point trace onto a floor triangle, ends on
0x4efce0, and with the server's point kernel (`point_tri4`) in the
client's trace it puts the normal's z an ulp off retail's. VERIFIED (the
run, ours, the swap on a lab build). The phys gates (bit-exact) and the
ragdoll gates pass with the other three swapped, and the sweeps takes
read retail's with or without them; the client's border take (section
3.6) tells all three apart, and the edge kernel again. VERIFIED (the
runs, ours).
The fall take's contacts are brushes; the roof take's 126 hits are all
triangles, and there the client's capsule kernel (0x4f05c0) gives
retail's where the server's parts on 94. VERIFIED (the runs, ours).

`tools/re/cod4_kernel_vectors.py` runs the five in `tools/re/x87emu.py`:
the edge 0x4eff70, the corner 0x4f0370, the point 0x4efce0, the border
0x4f1ae0 and the border sphere 0x4f19f0, with the CRT root 0x68aec0 taken
as one 53-bit `fsqrt` (0x68aefc). It keeps one generated input per path
through their compares: 12, 6, 9, 92 and 28, the border's and the border
sphere's through the edge and corner calls they make. 40 contacts each
follow. `mesh4::vectors` reads every case back from the client's port to
the bit (`crates/cod4/tests/fixtures/clip/kernels-1.7-client.txt`): none
parts. The server's kernel in each one's place parts on 42, 36, 38, 59
and 49 of 52, 46, 49, 132 and 68 cases. Every compare in the five goes
both ways in the cases but the border corner's `0 < f` (0x4f1d2f,
0x4f1ed3), false only for a start exactly at the reach, and 0x55f6e0's
zero length. VERIFIED (the vectors).

### 3.1 The client's position test

`iw3mp.exe`'s AABB position walk (0x4f2180, from 0x4f22b0 per tree root
whose material meets the mask) culls each node through its `CM_CullBox`
(0x4efb10), recurses on the children until one sets `startsolid` (trace
+0x29, 0x4f21d3), and at a leaf stamps the partition (0x4f21fc) and runs
0x4f1930 per triangle until one does (0x4f2239). 0x4f22b0 then takes the
root's material flags once `allsolid` (+0x28) is set (0x4f2300).
VERIFIED (the instructions).

0x4f1930 picks the test by the sphere offset (trace work +0x8c, compared
with 0 at 0x4f1935): VERIFIED (the instructions), each item:

- With an offset, the capsule's axis from `stored(sphere_z + start.z)` to
  `stored(start.z - sphere_z)` goes to 0x4f1400 with `stored(r^2)`
  (0x4f1942..0x4f1994).
- With none (a cube's box), the squared distance 0x4f0f90 returns is
  compared with `stored(r^2)`, solid when under it (0x4f19b0..0x4f19d6).
- Solid is fraction 0 and `allsolid`, `startsolid` set (0x4f19a0..0x4f19a9).

0x4f0f90 takes `e1 = v1 - v0`, `e2 = v2 - v0` stored, their three dots
stored, calls 0x4f0b70 for a point, and returns the stored `(x^2 + y^2) +
z^2` of that point less the start, each component stored
(0x4f0fb8..0x4f10cf). VERIFIED (the instructions).

0x4f0b70 is the barycentric region search of a closest point on a
triangle, with each dot, `det`, `s` and `t` stored and the region sums
kept (0x4f0b77..0x4f0c1b), but its offset is `p - v0` (0x4f0b77..0x4f0b8e)
where the regions it then picks need `v0 - p`: it returns the point
nearest `2 v0 - p`. VERIFIED (the instructions, run on chosen inputs by
`tools/re/x87emu.py`: 10 over the middle of a 10-unit triangle with v0 at
the origin, `(2, 3, 5)`, it returns v0, squared distance 38). So a
sphere's position test is solid only near v0, or where the reflection
lands near the triangle. Which bodies retail tests this way, and that a
take shows it, is open (section 6).

0x4f1400, the capsule's axis `top..bottom` against the triangle,
VERIFIED (the instructions), each item:

- `n = e1 x e2`, each component stored; the plane's `v0 . n`, `top . n`
  and `bottom . n` stored and the two distances off them kept
  (0x4f142a..0x4f1540).
- Their product under 0 (0x4f1548, 0.0 at 0x70adf0; 0 itself is not a
  crossing) is a crossing: the point at `stored(dt / (dt - db))` along
  the axis, each component stored (0x4f1606..0x4f1645), goes to 0x4f0ec0,
  and inside the triangle is a hit (0x4f166d).
- Otherwise, or past the triangle, an end whose squared distance is
  under `stored(|n|^2) r^2` is near (0x4f1673..0x4f16d9,
  0x4f16e6..0x4f174f); with no crossing and no near end there is no hit
  (0x4f1758). A near end inside the triangle is a hit, the top first
  (0x4f17ec..0x4f1866).
- Then the axis against the edges `v0 e1`, `v0 e2` and `v1 (v2 - v1)`,
  through 0x4f10e0, each a hit when `stored(r^2)` is over the distance
  (0x4f1874..0x4f191a).

0x4f0ec0 takes `v0 - q` stored and its dots with the edges stored, `s =
d2 e12 - d1 e22` and `t = e12 d1 - d2 e11` kept against the kept `det =
e22 e11 - e12^2` 0x4f1400 passes: inside when `s >= 0`, `t >= 0` and
`s + t <= det` (0x4f0f3d..0x4f0f7a). VERIFIED (the instructions).

0x4f10e0 is the squared distance between two segments by the region of
its `s, t` square: `a, b, c, d, e, f` stored (0x4f10e7..0x4f11a1), `det`
and both numerators kept and tested with no parallel case
(0x4f11c9..0x4f130e), each region's quadratic kept and stored once.
VERIFIED (the instructions).

`clipmap::pos4` is this test, and `Cx::position_indexed_r` takes it under
`TraceFloats::Cod4Client`. `tools/re/cod4_postest_vectors.py` runs the
four kernels 0x4f0f90, 0x4f10e0, 0x4f1400 and 0x4f1930 in
`tools/re/x87emu.py` (an i386 and x87 interpreter at 53-bit precision over
objdump's listing) on 469 generated inputs, keeping one per path through
their compares; `pos4`'s test reads each answer back from the port to
the bit (`crates/cod4/tests/fixtures/clip/postest-1.7-client.txt`).
VERIFIED (the vectors).

The server's test is inlined in its AABB position walk (`cod4_lnxded`
0x811546a, per triangle from 0x81158fd), with the client's tests in the
client's order, keeping much of what the client stores. VERIFIED (the
instructions), each item:

- Trace work +0x8c is 0 (0x811590d): the sphere arm (0x81156c1). It
  stores `e1 = v1 - v0` and `e2 = v2 - v0` but keeps `e2`'s x and z on
  the stack (0x8115713..0x811572f). `a` is `stored(e1.z^2 +
  stored(e1.x^2 + e1.y^2))`, `c` the same off the kept x and z and the
  stored y (0x8115732..0x811577b); `b` takes the kept x and z, and `d =
  e1 . (p - v0)`, `e = (p - v0) . e2` (the stored `e2`), `det`, `s` and
  `t` are kept (0x8115781..0x81157fb): it too takes `p - v0` and meets
  the point nearest `2 v0 - p`.
- Its region search (0x81157fb..0x8116181) keeps every weight, quotient
  and sum the client stores. The point is `(v0 + s e1) + t e2` off the stored `e2`; its offset from
  the start keeps x and stores y and z (0x8115843..0x8115895), the
  squared distance is kept, and it is solid when under the kept `r^2`
  (0x81158a1..0x81158d9).
- Else the capsule arm (0x8115919): the top's z `sphere_z + start.z` kept
  and stored, the bottom's `stored(start.z - sphere_z)`, `stored(r^2)`
  (0x8115919..0x8115953). `e1` and `e2` are stored but `e1.x` and `e2.z`
  stay on the stack, and the normal is `n.x = e2.z e1.y - e1.z e2.y` kept,
  `n.y = stored(e1.z e2.x - e2.z e1.x)` and `n.z = stored(e1.x e2.y -
  e1.y e2.x)` off them (0x8115988..0x8115a7f).
- The plane `(v0.x n.x + n.y v0.y) + v0.z n.z`, the start's `start.x n.x
  + n.y start.y`, and the two distances, `(top_z n.z + that) - plane` off
  the kept top z and `(that + bottom.z n.z) - plane`, are kept
  (0x8115a82..0x8115ad8). Their product under 0 is a crossing
  (0x8115ae4).
- The crossing's point is `stored(dt / (dt - db))` along the axis, kept,
  and its offset from `v0` too (0x8115f50..0x8115f9b); the near ends'
  reach is the kept `|n|^2 r^2` (0x8115aea..0x8115b19). `e11`, `e12`,
  `e22` and `det` are stored as doubles (0x8115b28..0x8115bb0,
  0x8115eb8..0x8115f4a).
- The inside test keeps the offset from `v0` and its dots with `e1` and
  `e2`, and `s`, `t` (0x8115bbe..0x8115c5e), but for the bottom end, whose
  dot with `e1` stores each product and the first sum
  (0x8115c8d..0x8115ccf).
- The three edges go to 0x8114c40 (0x8115d73, 0x8115d96, 0x8115dec), the
  client's 0x4f10e0 with the same regions and sums but `b0 - b1` and its
  dots `d`, `e`, `f` kept and `a`, `b`, `c` stored as doubles
  (0x8114c4a..0x8114cd5).
- A hit is fraction 0, `startsolid` and `allsolid` (0x81158c9..0x81158d9);
  the walk stops at the first (0x81158e3).

On a triangle with two equal corners the two binaries part: the server's
kept `e1.x` and `e2.z` leave its normal off zero, so an axis across the
sliver can read solid, and its kept sphere arm moves the point it meets.
No stock map holds such a triangle: 0 of the 21 zones' 584102. VERIFIED
(the run, ours).

The crossing's set-up stores `e11 e22` as a double before taking the
kept `e12^2` off it (0x8115f2a..0x8115f4a); the near ends' keeps the
product (0x8115b9a..0x8115bb0). VERIFIED (the instructions). At 53 bits
the two are one value; at 64 they part on a sliver, whose `det` is 0
one way and a rounding residue the other.

`pos4::capsule_in_tri_server` is the server's test and
`Cx::position_indexed_r` takes it under `TraceFloats::Cod4Server`. Its
kept values are `f64`, but for the capsule arm on a triangle with two
equal corners, which takes them at the server's 64 bits (`x87::F80`
through `pos4`'s `Kept`). `tools/re/cod4_postest_server_vectors.py` runs
the server's test in `x87emu` at the server's 64-bit precision, then
again at 53 bits, on generated triangles, a quarter of them with two
equal corners: 280 cases, one per path through its compares (200), 60
more and every case the two precisions answer apart
(`crates/cod4/tests/fixtures/clip/postest-1.7-server.txt`,
`pos4::tests::the_servers_position_test_answers_as_cod4_lnxded`). Of
10000 random ones (2536 with two equal corners) 22 part at 53 bits, each
a capsule over a sliver: the arm in `f64` answers each of the 10000 as
the 53-bit run, in `F80` each as the 64-bit server. 3000 triangles with
three distinct corners on one line, rounded to floats, part on none.
VERIFIED (the vectors, the runs, ours). `F80` costs: a position test of
the player's capsule beside every 4th triangle of mp_crash and
mp_carentan took 0.44 and 0.47 us in doubles, 8.2 and 6.1 us with the arm
in `F80` for every triangle (the `test` profile, opt-level 1), hence the
sliver gate; no stock zone holds a sliver (above), so the stock maps pay
nothing. The client's test (0x4f1930, run in `x87emu` on the same inputs)
parted from the server's on 90 of the 10000, every one with two equal
corners. VERIFIED (the vectors, the runs, ours). With `DISTINCT=1
N=20000` the script takes only triangles with three distinct corners, a
fifth of them thin (the third corner within 1e-3 of the line of the
other two): none of the 20000 parts at 53 bits, so the arm in doubles
answers them as the server. VERIFIED (the run, ours).

### 3.2 The server's 64-bit stack

`cod4_lnxded` runs its x87 at 64 bits; the server's ports keep their
kept values in doubles (53) where that gives the server's floats, and
fall back to `x87::F80` where it may not. VERIFIED (the vectors and runs
below, ours).

`tools/re/cod4_kernel_server_random.py` runs the server's kernels in
`x87emu` on 20000 random inputs each, at 64 bits and again at 53, and
keeps every case the two answer apart
(`crates/cod4/tests/fixtures/clip/kernels-1.7-server-random.txt`, read
back by `mesh4::vectors::the_server_kernels_answer_as_cod4_lnxded_where_doubles_part`).
The point sweep and the capsule's triangle arm run through the AABB walk
0x811673a on one leaf whose partition holds the one triangle (point
flag trace work +0x84, 0x811698e; vertices, indices and walkable bits
0x889de9c, 0x889dea4, 0x889dea8). VERIFIED (the runs), each kernel:

| Kernel | Part at 53 bits | Where |
|---|---|---|
| edge 0x81150ae, half the edges and sweeps axial | 126 | all on edges with two zero components, a normal's residue component |
| border sphere 0x811626a | 53 | all on axial borders (`nx` or `ny` 1, the other 0 or a residue) |
| border arm (0x8117073..) | 5 | axial borders, through its border sphere |
| point (0x81169e3..) | 0 | |
| capsule triangle arm (0x8116cd1..) | 15 | all walls (`v0`, `v1` one over the other), through the edge kernel |
| the same aimed past a corner | 18 | the same |
| position test's capsule arm, three distinct corners (section 3.1) | 0 | |
| position test's sphere arm 0x81156c1, a quarter with two equal corners | 0 | |
| the same, three distinct corners, a fifth thin | 0 | |
| the sphere arm, the radius within 2 ulps of the distance it measures | 4 | all over triangles with two equal corners |
| the same, three distinct corners | 0 | |

The kernels port so:

- The edge kernel is `mesh4::edge_kernel`, generic over the kept type.
  `mesh4::edge_near` runs it in doubles with a bound on each stored or
  compared value's distance from the 64-bit one, off its terms'
  magnitudes (`U = 2^-52` per rounding, both precisions within it), and
  exact where its terms and their sum or product are (two floats'
  product, a two-sum without error); where a float midpoint or a compare
  lies within the bound it gives way to `edge_kernel` in `F80`.
- The border sphere's ends and edge (`mesh4::border_ends`) and its corner
  (`mesh4::corner_kernel`) run on `kept::Bounded`, a double carrying that
  bound step by step, and in `F80` where it is unsure (`kept::exact`).
  They are called a hundredth as often as the edge kernel on
  `mesh_pins`.
- The point sweep, the triangle arm's face and corner, the border arm's
  own values and the position test over three distinct corners stay in
  doubles: no case parts there but through the edge kernel or the border
  sphere. Of the triangle runs' contacts 1188 and 2259 ended on the
  corner kernel (0x8117354..), none apart. VERIFIED (the runs, ours).
- The position test's sphere arm (`pos4::sphere_in_tri_server`) runs in
  `F80` over a triangle with two equal corners, as its capsule arm does,
  and in doubles over any other. `tools/re/cod4_postest_server_vectors.py`
  with `SPHERE=1` (and `DISTINCT=1`) ran it on 20000 random cases each,
  then with `TIE=1` at a radius within 2 ulps of the distance the 64-bit
  run measures (the table's rows). With the port in `F80` over slivers
  the 4 that part at the reach answer as the server
  (`crates/cod4/tests/fixtures/clip/postest-1.7-server-sphere.txt`,
  `pos4::tests::the_servers_sphere_arm_answers_as_cod4_lnxded_at_the_reach`).
  Inside a triangle whose `det` is 0 the region search's `1 / det`
  (0x8115837) makes both weights `0 * inf`, NaN, and the compare passes
  the triangle; the port returns no distance there, the one division
  `F80` would meet by zero. VERIFIED (the instructions, the runs, ours).

With these the port answers every random case as the 64-bit run (the
border arm's 18972 whose capsule has a length, the walk running the arm
for no other), and the 310 of section 3. VERIFIED (the vectors, the runs;
ours).
`mesh4::vectors`' random tests hold the bounds to `F80`: of 200000 edge
sweeps (axial edges, whole numbers, spheres at the reach and a few ulps
off) doubles alone part from `F80` on 1355, `edge_near` gives way on
10844 and answers the rest as `F80`; of 100000 corners and 100000 border
ends doubles part on 33320 (axial borders' residues), and the bounds
answer every case they keep as `F80`. VERIFIED (the tests, ours).

`mesh_pins`' digests move, each change measured alone (the pins' 650000
sweeps compared row by row, ours): the edge kernel at 64 bits moves
2196 sweeps, the normal alone (2092 of the parted components under 1e-6,
109 at or over 1e-3), off 8891 kernel calls that part, 8680 of them on
edges with two zero components, 199 with one and 12 with none, 1376 from
inside the cylinder; the point sweep's kept x moves 13, the fraction
alone, by up to 2 ulps; the border sphere's ends and corner move none.
Together 2209; the digests are retaken. VERIFIED (the pins under each,
ours).

The cost on `mesh_pins` (the best of three runs per map, mp_crash,
mp_backlot and mp_carentan, one sitting; ours): the edge kernel in
doubles took 189, 560 and 780 ms a pin under the `test` profile, with
its bounds and `F80` reruns (on about 0.5, 0.6 and 1.1% of the 1.4, 4.8
and 3.3 million calls a pin) 209, 630 and 851 (1.11, 1.13, 1.09 times), the
bounds alone 209, 626 and 826; under `release` 194, 576 and 790 against
209, 631 and 839 (1.07, 1.10, 1.06). The border sphere's bounds and the
point sweep's kept x add nothing past the runs' spread. The edge kernel
in `F80` for every call took 1030, 2291 and 2124 ms (`release`).
VERIFIED (the runs, ours).

### 3.3 The server's position walk

`CM_Trace`'s still arm on model 0 (`cod4_lnxded` 0x811d759..0x811d95f),
the walks it calls and what each stores. VERIFIED (the instructions), each
item:

- A trace that comes in all solid is left as it is (0x811d761).
- The grown box is `(start - half) - 1` and `(start + half) + 1` per axis,
  `start -+ half` kept and each bound stored once (0x811d76b..0x811d7e1,
  start and half box at trace work +0 and +0x5c). vcod stored `start -
  half` first.
- `CM_BoxLeafnums_r` (0x8118dee) lists the leaves from node 0 into 0x400
  `u16` slots (0x811d7e7..0x811d82c). Its `BoxOnPlaneSide` is inlined and
  takes every plane, axial ones too, through its sign bits (plane +0x11,
  the jump table at 0x8222fc4; a byte over 7 would take the bounds on the
  type's axis, 0x8118ff2): both corners' dots `(n.x c.x + n.y c.y) + n.z
  c.z` are kept, the box is in front when the far one is over `dist` and
  behind when `dist` is over the near one (0x8118e59..0x8118e73). vcod's
  port of CoD2's (0x080aa17e) took a far corner at `dist` as in front and
  rounded each dot to a float. On an axial plane the two agree but for a
  box of no width. A leaf whose cluster is not -1 is kept as the list's
  last (0x8118eb7), which the position test does not read.
- Per listed leaf until the trace is all solid (0x811d84c, 0x811d86c):
  when the leaf's brush contents meet the mask and its bounds overlap the
  swept box (trace work +0x68..+0x7c) strictly, the brush walk 0x811a8ee
  (0x811d89f..0x811d91f); then, unless that left it all solid, when its
  terrain contents meet the mask, the AABB roots 0x81161d2
  (0x811d93a..0x811d95a). A submodel's leaf takes the same arms
  (0x811d5cb..0x811d69e).
- The brush walk 0x811a8ee is `CM_TestInLeafBrushNode_r` with
  `CM_TestBoxInBrush` inlined. A node whose contents miss the mask is
  passed; a negative count walks the next node first, a positive one is a
  leaf of that many brushes; a split takes child 0 alone when the box's low
  bound on its axis is over `dist`, else child 0 when the high bound is at
  or over `dist`, then child 1 (0x811a8fd..0x811a982). A brush whose
  contents meet the mask is passed when its maxs is at or under the box's
  low bound or its mins at or over its high one (0x811a9b2..0x811aa25).
  Per side the dot `(n.x s.x + n.y s.y) + n.z s.z`, `(dist + r) +
  stored(|n.z sphere_z|)` and their difference are kept, and the box is out
  when that is over 0 (0x811aa3f..0x811aac6). A brush with no side out sets
  `startsolid`, `allsolid`, fraction 0, the brush's contents and surface
  flags 0 (0x811aad8..0x811aaec), and the walk stops there.
- The roots 0x81161d2: per root of the leaf (first at +0, count at +2;
  0x20-byte trees at 0x889dec0) whose material's contents (0x48-byte
  records at 0x889de5c, contents +0x44) meet the mask, the walk 0x811546a;
  once the trace is all solid the material's surface flags, contents and
  record go into it (0x8116250..0x811625e).
- The walk 0x811546a culls the node (below), then walks its children in
  order until one sets `startsolid` (0x8115e06..0x8115e53), or, at a leaf,
  stamps its partition and tests its triangles in order by section 3.1's
  test until one does (0x8115650..0x81156bc, 0x81158dd..0x81158fa).
- The partition stamp is the trace count's low word sign-extended against
  the slot's dword (0x8115663..0x811567f); the trace walk compares the
  whole count (0x8116956). So a position test passes over a partition a
  position test stamped a multiple of 65536 traces before, or a sweep
  stamped at the count the low word extends to. vcod keeps one full count;
  the effect rides on retail's own count of traces and is not ported.

The cull both AABB walks inline (`CM_CullBox`: the position walk's
0x811546a..0x8115644, the trace walk's 0x811673a..0x8116937). VERIFIED
(the instructions), each item:

- `d = mid - origin` and `e = half + half_box` are kept, each `|d|`
  stored, and an axis culls when that is over the kept `e + |half_sweep|`
  (0x81154dd..0x8115580, 0x81167ad..0x8116869).
- Unless trace work +0x85 is set, the cross axes: each of `hd.y d.z - hd.z
  d.y`, `hd.z d.x - d.z hd.x` and `hd.x d.y - d.x hd.y` is stored as its
  magnitude and culls when over the kept `e.y ha.z + ha.y e.z`, `e.z ha.x +
  ha.z e.x` and `e.x ha.y + e.y ha.x` (`hd` the half sweep, `ha` its
  magnitude). The trace walk takes `d.z` stored (0x8116832) and the third
  sum's `e.y` stored (0x81167d3); the position walk keeps `d.z` and takes
  `e.y` stored in the first and third sums (0x81154ff, 0x81155b3,
  0x811562d).
- vcod's CoD2 cull rounded `d` and `e` to floats first.
- A position test sweeps on the server: its sweep (trace work +0x24) is
  `end + off` kept less the stored `start + off` (section 2), a residue
  under an ulp of the start where `start + off` is no float, so the cross
  axes test it too.

`Cx::position_test` takes the grown box (in `F80`, once a test),
`trace::box_on_plane_side` the leaf list under `TraceFloats::Cod4Server`,
`Cx::test_brush` the strict bounds and the cleared flags for both 1.7
models, and `Cx::cull_box_server` the two walks' culls, in doubles.

`tools/re/cod4_postest_walk_vectors.py` runs `CM_Trace` (0x811ce5c) with
the start at the end on model 0, in `x87emu` at 64 bits and again at 53,
on generated clip maps round the box: one to seven BSP nodes on planes
through or near the grown box's corners (axial, in eighths, or unit
floats), leaves of up to three brushes in a leaf or split brush tree with
straddlers, bounds on or a few ulps off the swept box's and sides near the
sphere's reach, and up to two AABB roots of one to three triangles, a
share of them on the grown box's bound where rounding `start -+ half`
first moves it. Of 6000 cases it keeps 115 (192 compare outcomes, ties
among them); none parts at 53 bits
(`crates/cod4/tests/fixtures/clip/postest-walk-1.7-server.txt`).
`clipmap::walk_vectors` reads each back through `ClipMap::trace_as` to the
bit. CoD2's walk parts on 24 of the 115; alone, the old grown box parts on
6, the old leaf list on 3 and the old brush bounds on 15. VERIFIED (the
vectors, the runs, ours).

`tools/re/cod4_cull_server_vectors.py` runs each walk's cull on 10000
nodes on or near its bounds (an axis, or a cross axis), the position
walk's under a residue sweep: none parts at 53 bits, and vcod's CoD2 cull
parts on 65 of the trace walk's and 170 of the position walk's
(`crates/cod4/tests/fixtures/clip/cull-1.7-server.txt`,
`walk_vectors::the_servers_cull_answers_as_cod4_lnxded`). VERIFIED (the
vectors, the runs, ours).

`mesh_pins` moves, each change measured alone (its 650000 traces compared
row by row): the strict brush bounds move 100, 105 and 273 position tests
on mp_crash, mp_backlot and mp_carentan, 94, 91 and 227 of them from solid
to clear (a box exactly on a brush's bound, as a 4-unit cube at a whole z
over a brush top) and the rest solid in another brush, with its contents;
the grown box, the leaf list and both culls move none. The digests are
retaken. VERIFIED (the pins under each, ours).

### 3.4 The border take

The server's corner, border and border sphere arms on a live trace. VERIFIED
(the capture), each item:

- `crates/cod4/tests/fixtures/clip/border-take-mp_crash-1.7.txt`
  (2026-11-29): `cod4_lnxded` on mp_crash (`war`) ran the 400
  `playerPhysicsTrace` sweeps of the `border_take` probe
  (`tests/fixtures/gsc/border_take/probe.gsc`), the player's box
  (-15,-15,0)..(15,15,70) under 0x820011 through `G_TraceCapsule`
  (0x80b408a, called at 0x80c1ec6). `tools/re/cod4_trace_gdb.py` kept each
  `trace_t` and, off a hardware watchpoint on its fraction, the last store
  that changed it: gdb reports a write watchpoint only on a change, so a
  0 stored over a 0 names no arm (section 3.6).
- That store names the arm:

  | Arm | Last store | Sweeps |
  |---|---|---|
  | triangle face | 0x811728e | 33 |
  | triangle edge (0x81150ae from 0x8116f72, 0x8117458, 0x811755e) | 0x811530e, 0x8115415 | 84 |
  | triangle corner, swept | 0x811770d | 62 |
  | triangle corner, within reach | 0x8117a84 | 38 |
  | border, the straight part | 0x811771e | 91 |
  | border corner, within reach | 0x811796b, 0x8117af2 | 6 |
  | border sphere's edge (0x81150ae from 0x8116315) | 0x811530e, 0x8115415 | 34 |
  | border sphere's corner, swept | 0x8116618 | 43 |
  | border sphere's corner, within reach | 0x81166ac | 2 |
  | brush (0x811ab08's leaf arm) | 0x811b37c | 7 |

- The sweeps were aimed with a lab build of the port that tagged each
  arm's fraction write: 204101 drops over mp_crash's 10220 vertices and
  sideways sweeps at its 2348 borders' wall tops, each coordinate in eighths
  so the probe's literals are its floats; the 400 sample every arm. 27 of
  the 62 swept corners are drops of the player's box over a vertex, where a
  0.001 box met a face (section 6); the rest of the corners and every
  border row are sideways sweeps. VERIFIED (the runs, the capture; ours).
  That the box's larger sphere meets a face's plane outside the faces
  round a convex vertex is INFERRED (the triangle arm's tests).
- `border_take_ab::the_border_takes_sweeps_trace_as_retails` replays the
  400 through `ClipMap::trace`: each fraction, normal, `allsolid`,
  `startsolid`, `walkable`, contents and surface flags retail's to the bit.
  VERIFIED (the run, ours).
- With one kernel swapped on a lab build, the rows that part, by the arm
  retail ended on (VERIFIED, the runs, ours):

  | In the server's place | Parts |
  |---|---|
  | the client's corner (0x4f0370, `vertex_client`) | 32 of 62 swept corners, 3 of 38 within reach, 9 edges, 2 border sphere corners |
  | CoD2's border kernel (`capsule_border`) | 38 of 91 borders, 2 of 6 border corners, 33 of 34 border sphere edges, 32 of 43 border sphere corners swept and 2 of 2 within reach, 25 on the triangle arms |
  | the client's border (0x4f1ae0, `capsule_border_client`) | 44 of 91 borders, 21 of 34 border sphere edges, 22 of 43 border sphere corners swept and 2 of 2 within reach, 15 on the triangle arms |
  | the client's border sphere (0x4f19f0, `border_sphere_client`) | 22 of 34 of its edges, 32 of 43 of its corners swept and 2 of 2 within reach, 9 on the triangle arms |
  | the edge kernel in doubles (`edge_kernel::<f64>`) | 1 edge |
  | the border sphere's ends and corner in doubles | none |

  The whole client trace (`trace_client`) parts on 184. The one row the
  doubles part on is an edge met from inside its cylinder, (478, -146, 502)
  to (478, -226, 502), fraction 0: the normal's y, a residue of 5.5e-8, reads
  0x336b2494 at 64 bits and on retail, 0x336b2493 in doubles. So this take
  tells the server's 64-bit edge kernel (section 3.2) apart, the first
  capture to.
- The point the builtin returns is `start + (end - start) f` per
  component, kept and rounded once (`playerPhysicsTrace` 0x80c1ecb..0x80c1ef8,
  `physicsTrace` 0x80be813..0x80be840). VERIFIED (the instructions). vcod's
  builtin took glam's `start (1 - f) + end f` in floats, which parted on 124
  of the 400 points; `x87::lerp_stored` gives all 400. VERIFIED (the capture,
  ours).

### 3.4.1 The bullet take

`bulletTrace`'s array against retail's, a point trace through the clip
map, the static models and the entities. VERIFIED (the capture), each item
but where marked:

- `crates/cod4/tests/fixtures/clip/bullet-trace-mp_crash-1.7.txt`
  (2026-11-29): `cod4_lnxded` on mp_crash (`war`, no client) ran the 400
  `bulletTrace(start, end, 0, undefined)` calls of the `bullet_trace` probe
  (`tests/fixtures/gsc/bullet_trace/maps/mp/gametypes/war.gsc`, installed
  as `war`'s script, so no `_gameobjects` pass deletes the S&D objectives):
  300 from over the map down
  onto it, 100 short ones in the open air over its middle, every
  coordinate in eighths. `tools/re/cod4_trace_gdb.py` kept each `trace_t`
  `G_LocationalTrace` (0x80b4020, called at 0x80c667e) filled, the store
  that wrote its fraction last, and the array's position and normal.
- 293 hit: 143 on the point sweep's crossing (0x81179c8), 121 on a brush
  (0x811b37c), 27 on a static model (0x81c6195, `XModelTraceLine` called
  at 0x8118767), 2 on a script model (contents 0x2080; the store at
  0x817dff5, in a call returning to 0x811e756). 107 missed, their
  fraction the 1 the trace starts with (0x811df43).
- The position is `start + (end - start) fraction` per component, kept and
  rounded once (0x80c66a2..0x80c66cf), VERIFIED (the instructions), and
  `x87::lerp_stored` gives all 400. glam's `lerp` parted on 218.
- A miss's normal is each `end - start` stored, times the reciprocal of a
  length taken off the unrounded differences, both kept, rounded once; a
  point (length 0) multiplies by 1 (0x80c6749..0x80c679d, VERIFIED (the
  instructions)). The port gives all 107; glam's `normalize_or_zero`
  parted on 77.
- The static model rows took two fixes, after which all 27 read retail's
  fraction (section 4): with the frame transform and the triangle kernel
  in floats 16 parted by one or two ulps.
- A static model's contact writes the collision surface's contents and
  surface flags (its +0x24 and +0x28) into the trace, both solid bytes 0
  (`XModelTraceLine` 0x81c618d..0x81c61a0), then `CM_PointTraceStaticModels`
  hit type 1 and hit id 0x3fe (0x8118770, 0x8118777); neither touches
  `walkable` (+0x2a), which keeps the world trace's. VERIFIED (the
  instructions). All 27 rows read contents 1 and their flags word the
  world trace's walkable byte. VERIFIED (the capture). `trace4_with` took
  the fraction, normal and flags and left the world trace's contents, so 13
  of the 27 parted (0x08000001, 0x080020c0 or 0 where retail has 1); it
  copies the surface's now. The readers that moved are none: every caller
  of `cod4_trace::trace4` and `locational4` (`bulletTrace`,
  `bulletTracePassed`, `sightTracePassed`, `physicsTrace`,
  `playerPhysicsTrace`, the helicopter turret's sight test) reads the
  fraction, `startsolid`, the normal, the surface flags or the entity, not
  the contents. The shot and penetration traces (`bullet.rs`) hand the
  `ClipTrace` to `trace_static_models`, which writes the surface's
  contents itself, so glass's bit was already the struck surface's there.
  VERIFIED (the code, ours).
- The two script model rows end on entity 79, a destructible sedan
  (`vehicle_80s_sedan1_red_destructible_mp` at (1183.9, -642.6, 68.7),
  angles (359.113, 224.538, -2.55673)), and entity 363, bomb site B's intact
  `com_bomb_objective` (152, -1429, 64.1), which stock `war` deletes
  (`_gameobjects.gsc` main, `script_gameobjectname bombzone`) and the
  probe's `war` keeps. VERIFIED (the run, ours: vcod's trace meets these
  two on those rows with retail's fraction, normal and surface flags).
- `cod4_trace::tests::bullet_trace_returns_retails_position_and_normal`
  replays the 400 through the builtin on a level of the probe's `war`
  that ran a frame: every row's fraction, position, normal and surface
  type retail's to the bit, and the `trace_t` under it (`locational4`)
  retail's contents and allsolid, startsolid and walkable bytes. VERIFIED
  (the run, ours). With stock `war`'s
  script the bomb objective row parts: vcod's trace meets the floor
  beneath it.

#### 3.4.1.1 Script models in the script traces

- `SV_Trace` (0x817d2c8) walks the entities after the world and the
  static models, each through `SV_PointTraceToEntity` (0x817dcca, called
  at 0x811e751 by the point walk 0x811e6da). `SV_TracePassed` walks them
  through 0x817d6ac (0x817d1c9 into 0x811e6c0, which jumps to 0x811e570,
  the call at 0x811e62d), whose DObj arm has the same tests
  (0x817d7c4..0x817d7f4, `svFlags` 4 at 0x817d920, `DObjGeomTraceline`
  at 0x817d97a). VERIFIED (the instructions).
- Both clips open with the entity's `r.contents` (gentity+0x120) against
  the mask, out on no common bit (0x817dcf1..0x817dcfd,
  0x817d6d6..0x817d6df; the box walk's clip 0x817e258 the same at
  0x817e27f..0x817e288). VERIFIED (the instructions). A script model's
  contents are 0x2080 (cod4-combat.md 13.1).
- `G_LocationalTrace` (0x80b4020) and its passed form (0x80b3f06) pass
  `SV_Trace` a locational flag of 1 (its arg +0x1c, read off clip+0x2c at
  0x817dd5f); `G_TraceCapsule` (0x80b408a) passes 0. With it set, an
  entity whose `svFlags` (byte +0xf6) hold 4 and that has a server DObj
  (0x8125e12) takes the DObj arm (0x817de77..0x817deb0, on to 0x817e0e8);
  bit 2 (a player) needs a priority map besides (cod4-gsc.md 3.3).
  VERIFIED (the instructions).
- The DObj arm in order: 0x81abbc2 with the DObj and the mask, out on 0
  (0x817e0f5); a cube of 0x81ab890's result about `r.currentOrigin`
  against the segment (0x811a5a2); `AnglesToAxis` of `r.currentAngles`
  (0x818e910) with the origin as the fourth row; start and end into that
  frame (0x819211a: each `p - origin` kept on the stack, each row's dot
  product summed on the stack, stored); 0x81abc2c and `G_DObjCalcPose`
  (0x80ca99e) on a bone mask; then `DObjGeomTraceline` (0x81abdb6) under
  the mask from the running fraction, each model of the DObj through
  0x81c61bc (0x81abe33..0x81abe91). VERIFIED (the instructions). That
  0x81abbc2 asks whether any model has collision under the mask, 0x81ab890
  is the DObj's radius and 0x81abc2c picks the bones the collision hangs
  on is INFERRED (their call shapes).
- A result below the running fraction (`jae` past it at 0x817dfef)
  replaces it: the fraction, the surface flags (0x817dffa), the model and
  part, the normal `(n.x axis0 + n.y axis1) + n.z axis2` summed on the
  stack, one store a component (0x817e01b..0x817e075), `walkable` for a z
  at or above 0.7 (0x82095c4, 0x817e078..0x817e087), then the hit id as
  the entity's number, hit type 1 and contents the entity's `r.contents`
  (0x817de4b..0x817de65); `startsolid` is not written. VERIFIED (the
  instructions).
- The pass record (0x817d0ac) holds the passed entity and its owner: the
  entity itself, the entities it owns (`r.ownerNum - 1`,
  0x817dd48..0x817dd56) and those sharing its owner, the owner excepted
  (0x817dd33..0x817dd42, 0x817e15c), are passed. VERIFIED (the
  instructions). No 1.7 path gives a script model an owner, so a script
  model is passed as the pass entity alone (3.4.1.2).
- `bulletTrace` and `bulletTracePassed` (mask 0x2806831) meet a script
  model. `sightTracePassed` (0x2801803, 0x80c01de), `physicsTrace`
  (0x820011, 0x80be7e0) and `playerPhysicsTrace` (0x820011, 0x80c1e98)
  share no bit with 0x2080, so the contents test passes every script
  model. VERIFIED (the immediates).
- vcod: `cod4_trace::locational4` folds `entity_damage::script_model_boxes`
  (every linked script model whose contents meet the mask, the round's
  `DamageBox` of cod4-combat.md 13.1 at its bind pose) into the running
  trace after the clip map, static models, bodies and brush entities and
  before the helicopters, which finds the same nearest contact but for
  exact ties. INFERRED. `DamageBox` moves the line as 0x819211a and turns
  the normal as 0x817e01b do, on the x87 stack (`F80`,
  `x87::out_of_frame_x87`), for the rounds too; the bullet take's two rows
  also read retail's with the frame and the normal in floats, so the
  capture does not tell them apart. VERIFIED (the runs, ours). The sight
  and physics traces skip script models by the mask alone.

#### 3.4.1.2 The pass record and owners

- The pass record 0x817d0ac(`rec`, `pass`) stores `pass` (+0), its
  `r.ownerNum` less one or -1 (+4; -1 too for `ENTITYNUM_NONE` or an
  `ownerNum` of 0) and four flags: +8 1, +9 0, +0xa 1, +0xb 1
  (0x817d0b9..0x817d0f8). `G_LocationalTrace` (0x80b4034), 0x80b3fb2 (at
  0x80b3fc6; it then clears +0xb, 0x80b3fcb, so what the pass entity owns
  is met; its one caller is 0x8089f7e) and `G_TraceCapsule` (0x80b409e)
  are its callers. The passed form (0x80b3f06) builds none (3.4.1.3).
  VERIFIED (the instructions).
- `SV_PointTraceToEntity` (0x817dcca), past the contents test, with a
  record whose `pass` is not 0x3ff: +8 set, the entity numbered `pass` is
  out (0x817e090); +9 set, the one numbered `rec+4`, the pass entity's
  owner (0x817e0a2), so with +9 0 the owner is met; then, for an entity
  whose `r.ownerNum` (gentity+0x154, 0 for none) is set, +0xa, one sharing
  the pass entity's owner (0x817dd33..0x817dd42, 0x817e15c), and +0xb, one
  owned by the pass entity (0x817dd48..0x817dd56), are out. VERIFIED (the
  instructions).
- The writers of gentity+0x154 in `cod4_lnxded`, each an
  `EntHandle::setEnt` (0x808af6e) on its address: 0x8094325 in
  `G_FireGrenade`'s chain (0x8094268, from 0x80944fc), 0x8096e26 in
  `G_FireRocket` (0x8096d04), 0x80a6554 in `ClientThink_real` (0x80a5c1a,
  on an entity it gives contents 0x10000 and `svFlags` 0x21), 0x80b8c26
  (0x80b8bf6, a turret's to its user), 0x80ce3fa (0x80ce216, the player's
  in `LinkPlayerToVehicle`), and the clear at 0x80cd91e (0x80cd840).
  `G_FreeEntity`'s `memset` zeroes it. VERIFIED (the instructions). No
  16-bit store names the offset (VERIFIED, the disassembly's every
  `0x154(%reg)` store); the seven 32-bit ones (0x80671aa, 0x80c8cce,
  0x80c8d1c, 0x812b522, 0x8137b28, 0x819b68a, 0x81fe044) store through
  other structures' pointers. INFERRED (their bases). 1.7 has no `owner` script field: the string is
  only part of longer ones (`throwBackGrenadeOwner`,
  `turretownerchange`). VERIFIED (the strings). So no script model has an
  owner, the +0xa and +0xb tests never put one out, and a script's
  `ent.owner` is a script variable the trace never reads. INFERRED (the
  writers' list).
- `tests/fixtures/gsc/bullet_trace_pass/maps/mp/gametypes/war.gsc`
  (2026-11-29): `cod4_lnxded` on mp_crash (`war`, no client) traced
  straight down through a spawned `com_bomb_objective` script model `a`,
  with `b` 200 units off: passing nothing, `b`, `b` after `a.owner = b`,
  `b` after `a linkTo(b)`, and `a` through `b` after `b.owner = a` all met
  the model at fraction 0.758677; passing `a`, before and after the link,
  went through (fraction 1). VERIFIED (the run).
- vcod skips a script model when it is the pass entity
  (`cod4_trace::locational4`), the same rows.
  `cod4_trace::tests::bullet_trace_passes_a_script_model_as_retail` runs
  the probe and reads retail's seven lines. VERIFIED (the run, ours). The
  owner tests on entities that have an owner are 3.4.1.3's.

#### 3.4.1.3 Grenades and the pass entity's owner

- `SV_Trace`'s point arm hands the record to `SV_PointTraceToEntity`
  (clip +0x24, 0x817d3dc), 3.4.1.2's tests. Its box arm copies the record's
  pass and owner into its clip (+0x48 and +0x4c, 0x817d41d..0x817d428), and
  the box walk's clip 0x817e258 reads no flag: with a pass not 0x3ff it
  skips the pass entity, then, for an entity with an `r.ownerNum`, one
  owned by the pass entity or by its owner (0x817e28e..0x817e2bd). VERIFIED
  (the instructions).
- `SV_TracePassed` (0x817d0fe) and `SV_SightTrace` (0x817cf14) walk
  through 0x811e6c0 into 0x817d6ac, which takes two pass entities (clip
  +0x18, +0x1c) and skips each and what it owns (0x817d6e5..0x817d737):
  nothing sharing a pass entity's owner. VERIFIED (the instructions).
- Who runs which (VERIFIED, the calls and immediates):

  | Caller | Trace | Pass | Owner tests |
  |---|---|---|---|
  | `bulletTrace` (0x80c667e) | `G_LocationalTrace` 0x80b4020 | `ignoreEnt` | pass, owned by it, sharing its owner |
  | `bulletTracePassed` (0x80bef13) | 0x80b3f06, `SV_TracePassed` | `ignoreEnt`, 0x3ff | pass, owned by it |
  | `sightTracePassed` (0x80c0210) | `G_SightTrace` 0x80b3ebe, `SV_SightTrace` | `ignoreEnt`, 0x3ff (0x80b3ecb) | pass, owned by it |
  | `physicsTrace`, `playerPhysicsTrace` (0x80be80e, 0x80c1ec6) | `G_TraceCapsule` 0x80b408a | 0x3ff (0x80be7e8, 0x80c1ea0) | none |
  | pmove (`PM_trace` 0x8055f10, handler table 0x826af40 slot 1) | `G_TraceCapsule` | the client | pass, owned by it, sharing its owner |
  | `G_RunMissile` (0x809740c) | `G_LocationalTrace` | the missile's `r.ownerNum - 1`, else 0x3ff (0x80973c9..0x80973df) | pass, owned by it, sharing its owner |

- `G_InitGrenadeEntity` (0x8094268) gives a grenade contents 0x2100
  (0x809429e), 0x200000 more for `offhandClass` 1 (0x8094445), `svFlags` 4
  (0x8094374) and the thrower as `r.ownerNum` (0x8094325); `G_FireGrenade`
  sets its model to the weapon's `projectileModel` (weapDef +0x584,
  0x809460f, into 0x80cae3a at 0x8094628). `G_FireRocket` (0x8096d04)
  writes no contents. VERIFIED (the instructions). 0x2100 shares only
  0x2000 with `MASK_SHOT` (0x2806831) and the missile's clip mask
  (0x2806891, 0x8094345), nothing with the sight and physics masks
  (3.4.1.1) or `MASK_PLAYERSOLID` (0x2810011), so of these only the
  bullet and missile traces meet a grenade, by its model's collision (the
  DObj arm, 3.4.1.1; the melee's and `CanDamage`'s too, 3.4.1.4).
  VERIFIED (the immediates).
- `crates/cod4/tests/fixtures/clip/owner-pass-mp_crash-1.7.txt`
  (2026-11-30): two `cod4_probe` clients on retail mp_crash (stock `war`,
  `devmap`), the `owner_pass` probe
  (`tests/fixtures/gsc/owner_pass/maps/mp/mp_crash_fx.gsc`) logging, once
  the shooter's two grenades rest, a `bulletTrace` straight down through
  each from 40 above to 8 below, passing nothing, itself, the other
  grenade, the thrower and the other player, the same to a unit above and
  a `bulletTracePassed` to a unit above, then one onto the thrower passing
  a grenade. VERIFIED (the run), each row:
  - C4 (`c4_mp`): passing nothing or the other player, the trace meets the
    C4 (fraction 0.771381 for `a`, 0.714947 for `b`); passing itself, the
    other C4 or the thrower it goes through to the floor. `bulletTracePassed`
    passing the other C4 is blocked by this one (0), passing itself or the
    thrower clear (1).
  - Claymores (`claymore_mp`): every trace goes through to the floor
    (fraction 0.864587, 0.864585) and every `bulletTracePassed` is clear.
    The model has no collision the trace meets.
  - Either weapon: the trace onto the thrower passing a grenade meets him
    (0.426786), so the pass entity's owner is met (record +9 0).
- vcod: `cod4_trace::locational4` folds `entity_damage::grenade_boxes`
  (every grenade whose `projectileModel` has collision, at its
  `r.currentOrigin` and angles) with the script models, skipping what the
  record skips (`combat::Pass` with the pass entity's owner off
  `owner_num`: a missile's thrower or launching vehicle, a mantle block's
  climber); `bulletTracePassed` skips with no owner, as `SV_TracePassed`.
  `cod4_trace::tests::a_trace_passes_what_shares_the_pass_entitys_owner_as_retail`
  places the take's grenades and the thrower's body and reads all 22 rows
  retail's (fractions within 2e-5 of the printed six digits). VERIFIED
  (the run, ours). Before, the trace met no grenade and 6 rows parted
  (each C4's `none`, `other` and `player`); with the grenades in and no
  shared-owner test, `a_other` and `b_other` meet the C4 they pass by; with
  the shared-owner test in `bulletTracePassed` too, those two read clear.
  VERIFIED (the runs, ours).
- `clip::Cod4Clip`'s bodies skip the pass entity and what it owns: a mantle
  block (contents 0x10000) is the only body with an owner, only pmove's
  mask holds 0x10000, and pmove's pass is a client, which has no owner in
  vcod, so the shared-owner test would put none out. VERIFIED (the code,
  ours). A turret's user owns it (0x80b8c26), but no turret writes contents
  (0x80b88da, 0x80c0f52), so no trace meets one. VERIFIED (the
  instructions). Players get an owner only in `LinkPlayerToVehicle`
  (0x80ce216), the use of a handler whose vehicles no 1.7 MP builtin
  spawns (`spawnHelicopter`'s handler 0x17 has no use). INFERRED (the
  handler table at 0x826d250..0x826d290).
- Rounds and the missile trace meet a grenade too, the rounds' record
  with one test fewer (3.4.1.4).

#### 3.4.1.4 Rounds and missiles into a grenade

- `Bullet_Trace` (0x8089f14) traces through 0x80b3fb2 (called at
  0x8089f7e) under 0x2806831 (0x8089f61), the leg's pass entity
  (`bp+4`, 0x8089f69) and the priority map: 0x80b3fb2 is
  `G_LocationalTrace` (0x80b4020) but for one store, `movb $0x0` on the
  record's +0xb after building it (0x80b3fcb), then `SV_Trace` with
  zero bounds (0x821aeb0) and the locational flag 1 (0x80b3fde). So a
  round takes the DObj arm of 3.4.1.1 under the mask `bulletTrace`
  passes, and its record puts out the pass entity, the pass entity's
  owner and what shares that owner, but not what the pass entity owns:
  a shooter's rounds meet his own grenades. VERIFIED (the instructions).
- `G_RunMissile` traces each step through 0x80b4020 (0x809740c), the
  pass entity `r.ownerNum - 1` or 0x3ff (0x80973c9..0x80973df), the mask
  the missile's clip mask (ent+0x190, 0x80973c3; 0x2806891 for a
  grenade, 0x8094345); its six other traces (0x8097685, 0x8097e53,
  0x8097feb, 0x8098136, 0x8098403, 0x80984eb) call the same with the
  same pass. The full record puts out the thrower's own grenades, the
  moving one among them. VERIFIED (the instructions).
- `G_InitGrenadeEntity` (0x8094268) writes no `takedamage` (+0x16b).
  `_weapons.gsc` (common_mp) opens each C4 and claymore to damage:
  `watchC4` and `watchClaymores` thread `c4Damage`, which calls
  `setCanDamage(true)`, sets `health` 100000 and on a player's `damage`
  of 5 or more that `friendlyFireCheck` allows (the owner himself, an
  enemy, or friendly fire on) waits 0.05 s (or 0.1 to 0.5 when a C4 went
  off this frame) and calls `detonate(attacker)`. VERIFIED (the rawfile).
- `MissileImpact` (0x8094e2e) on a struck entity with `takedamage`
  (0x8094f05, 0x80950df) and a weapon `damage` (+0x34c) not 0 calls
  `G_Damage` (0x80953c5) with the missile as inflictor, its owner as the
  attacker, the velocity (`BG_EvaluateTrajectoryDelta`, 0x80952cd) as
  the direction, `r.currentOrigin` (+0x13c) as the point and the trace's
  part; a grenade (weapType 1, 0x8095302) only above
  `g_minGrenadeDamageSpeed` (0x809564c..0x809565a). Then it goes on as
  off anything else: a weapon without `projImpactExplode` (+0x5a0) to
  the bounce (0x80953ca..0x80953d8, 0x8095118). VERIFIED (the
  instructions). `BounceMissile` holds to nothing of `eType` 4
  (cod4-combat.md 10.2.1), so a grenade never rests on another.
- `crates/cod4/tests/fixtures/clip/c4-shot-mp_crash-1.7.txt`
  (2026-11-30): two `cod4_probe` clients on retail mp_crash (stock `war`,
  `devmap`), the `c4_shot` probe
  (`tests/fixtures/gsc/c4_shot/maps/mp/mp_crash_fx.gsc`) standing the
  enemy gunner 60 units off the shooter's resting C4 and the shooter 100
  past it, the gunner's view crossing the C4 into the floor. VERIFIED
  (the run), each item:
  - Rounds (`shoot`, sighted M16 taps): the burst's first two rounds each
    put a `damage` of 40, `MOD_RIFLE_BULLET`, part `tag_origin`, flags 0
    on the C4 at (-162.872, 2329.57, 280.478), 63 units from the eye; the
    C4 went off 50 ms after the first and killed both players
    (`c4_mp`, `MOD_GRENADE_SPLASH`, the gunner the attacker).
  - A frag (`frag`, thrown along the view): at 35150 the C4 took 15,
    `MOD_IMPACT`, part `tag_origin`, from the gunner at the frag's own
    point (-166.277, 2524.18, 224.071), 3.57 over the C4's origin; the
    frag went on rising, at a third of its speed along x (-154.605,
    2522.58, 233.888 at 35200): off the C4's top, not the floor 1.5 under
    the C4's origin. The C4 went off 50 ms later.
- vcod: `bullet::bullet_trace` folds `entity_damage::grenade_boxes`
  under `MASK_SHOT` after the script models, skipping the pass entity and
  a grenade sharing the pass entity's owner, and the bodies skip that
  owner (`cod4_trace::owner_num`); a grenade the script opened to damage
  takes the round through `damage_entity`, naming the struck bone.
  `missile::run_trace` folds them into each of `G_RunMissile`'s traces
  under 0x2806891, skipping the moving grenade and those its owner threw.
  `missile_impact` damages any non-client entity open to damage with the
  weapon's `damage` before the bounce or the burst.
  `blast_tests::rounds_meet_a_c4_and_set_it_off` shoots the shooter's own
  C4 and the target's: each takes 40, `MOD_RIFLE_BULLET`, `tag_origin`,
  and goes off. `blast_tests::a_frag_meets_another_players_c4_but_not_its_throwers`
  drops a frag onto each: it falls through the thrower's own to the floor
  and turns up off the other's top, which takes 15. VERIFIED (the runs,
  ours). Before, neither the round nor the frag met a C4. No take puts a
  thrower's grenade onto his own C4 or shoots one's own; those two rest
  on the instructions above.
- A grenade with no owner traces with pass 0x3ff, no test, so its own
  DObj is in the walk; vcod skips it, taking a line out of its own model
  to meet nothing. INFERRED.
- Two more locational traces take the DObj arm under a mask holding
  0x2000: the melee's (0x80a2439 and 0x80a25c2 into 0x80b4020, 0x2806891
  at 0x80a2417) and `CanDamage`'s (0x80b21f9 into 0x80b3f06,
  `SV_TracePassed` with the locational flag 1 at 0x80b3f1b, the mask its
  caller's: 0x802011 from `G_RadiusDamage`, 0x80b3187). VERIFIED (the
  instructions). A take of each, and of a blast on a grenade, is 3.4.1.5.

#### 3.4.1.5 Blasts and knives into a grenade

- `G_RadiusDamage` (0x80b2f8c) walks the area list of its box with
  contents -1 (0x80b300b, 0x811f386) and skips the `ignore` entity
  (0x80b3070) and one without `takedamage` (+0x16b, 0x80b3079); a client
  is also skipped while the global at 0x83724a0 is set (0x80b3086..0x80b3097).
  The radius is measured to `r.absmin`..`r.absmax` for a brush model
  (`r.bmodel` +0xf5, 0x80b309d..0x80b3315), else to `r.currentOrigin`
  (0x80b313e). Inside it, `CanDamage(ent, inflictor, origin, cone,
  coneDir, 0x802011)` (0x80b3187..0x80b31ab) above 0 gives `G_Damage`
  (0x80b32aa) `(inner - outer) (1 - dist / radius) + outer` times the
  share, truncated (`cvttss2si`, 0x80b3286), flags 5, toward `r.currentOrigin
  - origin` with 24 on z (0x8219adc), the blast's origin as the point.
  VERIFIED (the instructions). `G_ExplodeMissile` (0x8093a54) passes the
  grenade as both inflictor and `ignore` (0x8093cb3, 0x8093cee), so a
  bursting grenade never reaches itself. VERIFIED (the instructions).
- `G_ExplodeMissile` moves the grenade to its trajectory's point at
  `level.time` truncated per component (`cvttss2si`, `fildl`,
  0x8093a9f..0x8093ac7) through `G_SetOrigin` (0x80ca218, which writes
  `s.pos.trBase` and `r.currentOrigin`) before the blast, and the blast's
  origin is that `r.currentOrigin` (0x8093ad6). VERIFIED (the
  instructions); the take's `explode` points and `damage` points are whole.
- `CanDamage` (0x80b1f60) passes `SV_TracePassed` the target's number and
  the inflictor's, or 0x3ff (0x80b1f6f..0x80b1f7f, 0x80b21dc..0x80b21ef),
  so each line skips both and what each threw (3.4.1.3). VERIFIED (the
  instructions). A non-client's box (0x80b2659): a `script_model`
  (classname 0x836f110, the string at 0x82176d5) with a model (+0x168,
  0x80b2e58) takes its DObj's physics bounds (0x81ac14e) plus
  `r.currentOrigin`; anything else, a grenade (classname 0x836f0de,
  "grenade" at 0x821c5d2, written at 0x80944de) or a model-less script
  model, `r.absmin` and `r.absmax` (0x80b266e..0x80b26ab). VERIFIED (the
  instructions, the strings). `SV_LinkEntity` (0x817e3f0) makes those, for
  a non-brush entity, `currentOrigin + mins` and `+ maxs`, each stored, then
  1 off and on (0x817e424, 0x817e60e..0x817e6ca). VERIFIED (the
  instructions). `G_InitGrenadeEntity` gives a grenade `mins` -1.5 and
  `maxs` 1.5 (0x80942b1..0x8094306), -1 and 1 for an `offhandClass` 1
  weapon (0x809441d..0x8094443). VERIFIED (the instructions). So a C4 or
  claymore is aimed at as a 5-unit cube about its origin, a frag a 4-unit
  one, whatever its model.
- The melee's contact (0x80a2794): for an entity met that is not a client,
  `EV_MELEE_MISS` (36) with `otherEntityNum` the entity's number
  (0x80a2960, 0x80a2873..0x80a2875); then, unless it is the world (0x3fe)
  or takes no damage, `G_rand() % 5` plus `meleeDamage` (weapDef +0x354)
  through `G_Damage` (0x80a28cd..0x80a2956): the attacker as inflictor and
  attacker, the view's forward, the contact point, flags 0, means 7
  (`MOD_MELEE`), the trace's model, tag and part names. VERIFIED (the
  instructions).
- `crates/cod4/tests/fixtures/clip/c4-blast-mp_crash-1.7.txt`
  (2026-11-30): two `cod4_probe` clients on retail mp_crash (stock `war`,
  `devmap`), the `c4_blast` probe
  (`tests/fixtures/gsc/c4_blast/maps/mp/mp_crash_fx.gsc`) with the shooter's
  C4 at rest. VERIFIED (the run), each item:
  - frag: the gunner's frag came to rest 204 units off the C4 and burst at
    38500 at (-21, 2586, 223), its point (-21.271, 2586.99, 223.558)
    truncated. The C4 took 120 `MOD_GRENADE_SPLASH` from the gunner at
    that point, direction (-195, -60.7085, 21.5), flags 5, no part: the
    falloff of the frag's 300 to 75 over 256 at 204.25, whole. It went off
    50 ms later.
  - knife: the gunner 18 units off the C4, his view 76 degrees down at it,
    swung once; the C4 took 139 `MOD_MELEE` (`meleeDamage` 135 plus 4)
    at (-256.265, 2525.88, 223.472), 3 over its origin, along the view,
    part `tag_origin`, flags 0, and went off 50 ms later.
  - shield: the probe moved the gunner's C4 to 40 units off the shooter's,
    spawned two model-less script models open to damage 20 units past the
    shooter's C4 on that line (`onLine`) and 20 to its side (`aside`), and
    detonated the gunner's. At 37150, from (-248, 2324, 280), `aside` took
    173 and the shooter's C4 176 (the C4's 200 to 50 at 45.05 and 40.01,
    whole), `onLine` nothing; at 37200 the shooter's C4 went off and
    `onLine` took 188, `aside` 187. The `bulletTrace` along the line met the
    shooter's C4 at fraction 0.557. So the C4 between them stopped all five
    lines to `onLine`'s 2-unit box.
- vcod: `radius::victims` walks every entity open to damage but `ignore`
  and the inflictor: a grenade by the link box above
  (`entity_damage::blast_box`, `BlastBox::linked`), a script model with
  model collision by its surfaces' bounds, a model-less one by its link
  box. `radius::blast_share` folds the script models
  (`entity_damage::script_model_boxes`), the grenades
  (`entity_damage::grenade_boxes`) and the helicopters (`heli_trace`,
  contents 0x2080, cod4-gsc.md 3.2) under the caller's mask into each line,
  skipping the target, the inflictor and what each threw.
  `combat::melee_contact` folds the script models and the entities open to
  damage (`entity_damage::entity_boxes`), the grenades, skipping what the
  swinger threw, and the brush entities under the melee's mask, and
  `fire_melee` names the entity in the miss event and damages one open to
  damage with the struck surface's names. `explode_missile` truncates the
  point. `blast_tests::a_frag_beside_a_c4_sets_it_off`,
  `a_c4_between_a_blast_and_its_target_shields_it` and
  `a_knife_sets_off_another_players_c4_but_passes_its_own` replay the
  three runs' shapes. VERIFIED (the runs, ours). Before, no blast or knife
  reached a C4 and no grenade stopped a blast's line.
- A script model in a blast's line stops it: the `radius_damage` take's
  sedan, not open to damage, stopped all five lines to a target past it
  (cod4-combat.md 10.10.1). VERIFIED (the take). Its contents 0x2080 share
  0x2000 with 0x802011. VERIFIED (the immediates). `radius::tests` reads
  the take's rows. VERIFIED (the run, ours). Before, vcod's lines met no
  script model and the target took 80.
- The knife meets a script model as it meets a C4: `G_LocationalTrace`
  under 0x2806891 shares 0x2080 with its contents. VERIFIED (the
  immediates). A take puts a knife on a sedan open to damage and on one
  not: 3.4.1.5.2.
- Order: retail walks the area list, and the take logs the shield run's
  `aside` (entity 323) ahead of the C4 (315). The log is the probe's
  `waittill` threads resuming newest first; the walk met 315 first
  (3.4.1.5.1). VERIFIED (the take, the spot run). `radius_damage`'s
  `order` rows (cod4-combat.md 10.10.1) show the list follows the place,
  not the spawn or the last link. VERIFIED (the take).
- `CM_AreaEntities` (0x811f386) packs its query (mins, maxs, list, count,
  cap, contents) and walks the world sector tree from node 1 through
  0x811f21e. VERIFIED (the instructions), each item:
  - The nodes are 28 bytes from 0x889e23c, a free list head at 0x889e238.
    A node whose contents word (+4) shares no bit with the query's is
    skipped (0x811f23c..0x811f242).
  - Its own entities come first: the list from +0xc, each next at the
    entity's sector link +2, each kept when its `r.contents` meets the
    query and its `absmin`..`absmax` touches the box, appended in list
    order (0x811f248..0x811f30d); a full list is a `Com_Error`
    (0x811f36a).
  - Then the split on axis +0x14 at +0x10: a box reaching past it walks
    child +0x18, and child +0x1a as well when it also reaches below, +0x18
    first; a box wholly below walks +0x1a alone (0x811f313..0x811f365).
  - The link side (0x811e860..0x8120132) builds those nodes and files
    the entities: 3.4.1.5.1. VERIFIED (the instructions).
- Not taken: a claymore's chain, by the same box and arm. INFERRED. A
  thrower's own grenade lying in his blast's line to himself is passed
  (the pass above). VERIFIED (the instructions).
- A model-less script model stops a blast's line aimed at its origin:
  3.4.1.6.

##### 3.4.1.5.1 The world sector tree

`cod4_lnxded` files every linked entity and every static model with
contents in one 2D tree, which `CM_AreaEntities` walks (3.4.1.5). It is
CoD1's area tree (`crates/server/src/area.rs`) with two changes: a list
ascends by number, and a push-down goes on past an entry it cannot move.

- The nodes are 28-byte records from 0x889e23c, 1024 of them, a free list
  head at 0x889e238 and the world's bounds at 0x889e220. VERIFIED (the
  instructions).
- The load (0x811faec): the root covers the clip map's model 0 as the zone
  holds it, split on the longer axis, y on a tie, the extents compared
  unstored (0x811fb5a..0x811fb6c), at the midpoint. Record 0 goes unused
  and record 1 is the root, so 1022 stay free (0x811fb2d..0x811fb5a). Then
  each static model whose xmodel has contents links, in clip map order.
  VERIFIED (the instructions).
- A child is cut lazily, on the region its parent hands down: the free
  list is tested before the size, and a region of 512 or less on its
  longer axis is not split (512 at 0x8211e70; 0x811f607..0x811f665 and
  three copies from 0x811f706, 0x811f7ce and 0x811f888). VERIFIED (the
  instructions).
- A list ascends by entity number (0x8120082..0x81200e4) and by static
  model number (0x811fc4e..0x811fcb8). CoD1 prepends. VERIFIED (the
  instructions).
- The link (0x811fd06) descends to the deepest node the filing box does
  not straddle. An entity already in that node keeps its place. The
  dropped-bit test reads the model's leaf contents (svEntity +0x164), one
  word per model, so a relink into the same node never moves the entry.
  VERIFIED (the instructions).
- After a link, the push-down (0x811f572) moves each entry that fits a
  child into it. When the child cannot be made, that entry stays and the
  pass goes on to the next (0x811f607..0x811f642). CoD1 ends the pass
  there. VERIFIED (the instructions).
- `SV_LinkEntity` (0x817e3f0) files by `svFlags` (+0xf6). With bit 2 (a
  client), `origin.xy` less and plus 64 (0x826e41c..0x826e42c,
  0x817e733..0x817e79c). With bit 4 and a DObj (0x8125e12), `origin.xy`
  less and plus the DObj's radius, each side stored (0x81ab890,
  0x817eacb..0x817eaf4). Else its world box. VERIFIED (the instructions).
- The DObj's radius sums its models' xmodel radii (+0xa8), base model
  then attachments (0x81ac948..0x81ac978). VERIFIED (the instructions).
- A brush model's world box (0x817e5c0..0x817e60c, 0x817e87c..0x817e918,
  0x817ea31..0x817eaa5): its bounds at `origin` while unrotated. Turned on
  yaw alone, a square of the xy bounds' radius (0x81945ba) with its own z.
  Else a cube of the bounds' radius (0x81947ac). The radius stays
  unstored, each side is stored, then grown a unit. VERIFIED (the
  instructions).
- A grenade links from `G_RunMissile` (0x8097500, 0x80977b9) with contents
  0x2100, 0x200000 more for `offhandClass` 1 (0x809429e, 0x8094445), and
  `svFlags` 4 (0x8094374). A move under 0.001 runs the think and links
  nothing (0x809738a). `setModel` (0x80c3c6c) links nothing either.
  VERIFIED (the instructions).
- The spot run (2026-12-02, `tools/run_probe_cod4_gsc.sh` on mp_crash,
  `war`, no client): three model-less script models open to damage, `c4`
  (380) at (-208, 2324.72, 280.329), `onLine` (381) 20 along x and `aside`
  (382) 20 along y. All three sit in one node, a 572 by 328 cell whose
  children are under 512. A `radiusDamage(.., 256, 200, 50)` from
  (-248, 2324, 280) logged `aside` 173, `onLine` 164, `c4` 176; from
  (-208, 2324, 280), 187, 188, 199 in that order. VERIFIED (the run).
  The list ascends, so the log runs against the walk: threads due in one
  frame resume the last queued first, as vcod's scheduler does
  (`crates/gsc/src/vm/sched.rs`). VERIFIED (the run, the instructions
  above). vcod's run logs the same lines. VERIFIED (the run, ours).

vcod: `AreaTree::cod4` builds the tree under `Rules::Cod4` from the clip
map's model 0 and its static models. A player, a script model (its DObj
radius from `game::cod4::dobj_radius`), a grenade
(`missile::grenade_link`) and a brush model (`Link::brush_cod4`) file as
above. `radius::victims` walks `entities_in_box` over the blast's box and
appends the helicopters, which vcod files in no tree, by number.
`radius::tests::script_radius_damage_reaches_what_retails_reaches` reads
each phase's `damage` lines in retail's order, and
`blast_tests::the_c4_shield_blast_meets_its_victims_in_retails_order`
meets 315 before 323. VERIFIED (the run, ours). Before, vcod walked the
clients by slot, then the entities by number, and the probe test sorted
each phase. A `fast_restart` keeps the tree: 3.4.1.5.1.1.

###### 3.4.1.5.1.1 Across a restart

`fast_restart`, and with it every round change through the script's
`map_restart`, keeps the tree: the entities leave it, the static models
stay where the last round's push-downs left them, and the nodes they hold
stay with them. `map_restart` from the console builds a fresh one.

- The load (0x811faec) clears the block, 0x701c bytes from 0x889e220
  (0x811faf5..0x811fb0c), before it makes the root. Its one caller is
  `SV_SpawnServer` (0x81748da, the "------ Server Initialization ------"
  string at 0x82321a0) at 0x8174ca6. No instruction outside the tree's own
  functions (0x811e3c2..0x81202a0) names an address in the block.
  VERIFIED (the instructions).
- `SV_MapRestart` (0x816c306) is `map_restart` with fast 0 (0x816c5dc) and
  `fast_restart` with fast 1 (0x816c5ce), both registered at
  0x816d7b1..0x816d80c. It calls `SV_SpawnServer` (0x816c3af) when fast is
  0 (0x816c3d8), and on two dvar tests before that: a modified flag
  (0x816c36a..0x816c373) and a string compare (0x816c3bc..0x816c3d6).
  VERIFIED (the instructions). The flag is `sv_maxclients`: the same dvar's
  value bounds the client loops below (0x816c3ed..0x816c44e). INFERRED.
- Otherwise it runs `SV_RestartGameProgs` (0x817bf5a, called at 0x816c4b6):
  `G_ShutdownGame(0)` (0x80b5ce8, its "==== ShutdownGame (%d) ====" string
  at 0x821a34d) at 0x817bf6c, then `G_InitGame` (0x80b563a, "------- Game
  Initialization -------" at 0x821adfc) at 0x817bfcd. Nothing on that path
  reaches 0x811faec. VERIFIED (the instructions, the strings).
- The script's `map_restart( persist )` (0x80bb6d2) stores the argument
  (0x8370c00) and queues `fast_restart` (the string at 0x821bfff,
  0x80bb728..0x80bb737), whatever the argument. VERIFIED (the
  instructions, the string).
- `G_ShutdownGame` frees each entity in use (+0x100) from 0 below
  `level.num_entities` (0x836f6cc), in number order (0x80b5d26..0x80b5d69).
  `G_FreeEntity` (0x80cc040) always unlinks (0x80cc073): `SV_UnlinkEntity`
  (0x817ceb0) clears `r.linked` (+0xf4) and jumps to the tree's unlink
  (0x811f040). VERIFIED (the instructions).
- The unlink frees a node whose entity list (+0xc), static model list
  (+0xe, the load files there at 0x811fc72..0x811fcb1) and children
  (+0x18, +0x1a) are all empty, then tries its parent (0x811f0b8..0x811f12e).
  The freed node goes on the free list's head through +0x16
  (0x811f0f4..0x811f0fd). Its only callers are `SV_UnlinkEntity` and
  `SV_LinkEntity` (0x817e9fa, 0x817eac1); no static model is ever
  unlinked. VERIFIED (the instructions).
- A walk's order reads only the nodes' shape and their lists, never a
  node's number, so the free list's new order changes nothing. What a
  restart carries over is where the static models sit: a link that lands
  in a static model's leaf pushes it down with the entities (3.4.1.5.1),
  and in the next round entities land deeper along its path. VERIFIED (the
  instructions above, the run below).
- The run (2026-12-02, `tools/run_probe_cod4_gsc.sh` on mp_crash, `war`, no
  client; `crates/cod4/tests/fixtures/clip/tree-restart-mp_crash-1.7.txt`):
  the `tree_restart` probe spawns six model-less script models open to
  damage on a diagonal at each of six spots beside a static model, their
  numbers rising with x and y, sets off one `radiusDamage` per spot, then
  `map_restart( true )`, and round 2 spawns and blasts the same. Five of
  the six spots log another order in round 2, with the same entity
  numbers and amounts. At the first, round 1's walk met 384, 385, 380, 381,
  382, 383 and round 2's 384, 385, 383, 380, 381, 382. VERIFIED (the run).
  380 to 383 in number order is one list's; 383, furthest up the diagonal,
  ahead of the other three is a split between them, the side above walked
  first. INFERRED (the walk, 3.4.1.5).
- A grid of 77 such spots over the spawn points' box, four targets each,
  logged the same order in both rounds. VERIFIED (the run). Most of
  mp_crash's tree is already as deep as it goes where its static models
  are thick. INFERRED.

vcod: `Cod4Level::take_carry` hands the tree on through a `fast_restart`
and the level load takes it instead of building one; the script
runtime's load then unlinks every entity in number order
(`AreaTree::unlink_all`), as `G_ShutdownGame` does. `map_restart` and a map change still build a fresh
tree. `tree_restart_tests::the_tree_restart_probe_logs_retails_two_rounds`
replays the run's 82 lines, and
`area::tests::a_cod4_restart_keeps_the_static_models_where_the_round_left_them`
pins the shape. VERIFIED (the run, ours). Before, a `fast_restart` built a
fresh tree, and round 2 logged round 1's order.

##### 3.4.1.5.2 A knife on a sedan

- `crates/cod4/tests/fixtures/clip/knife-sedan-mp_crash-1.7.txt`
  (2026-12-04): two `cod4_probe` clients on retail mp_crash (stock `war`,
  `devmap`), the `knife_sedan` probe
  (`tests/fixtures/gsc/knife_sedan/maps/mp/mp_crash_fx.gsc`), the `c4_blast`
  probe's harness. The probe spawned a sedan script model
  (`vehicle_80s_sedan1_red_destructible_mp`, entity 315) at (1708, -359,
  68.0009), angles (0, 360, 0), its long side to the gunner at (1708, -289,
  68.0125), whose view (32.2778, -90.0055, 0) met the car's side 46.87 out
  (`--script melee --aim-z -60`, the M16). The car was not open to damage
  for the first two swings and open (health 100000) for the next five.
  VERIFIED (the run), each item:
  - Every swing: `EV_MELEE_SWIPE` (30) on the press, `EV_FIRE_MELEE` (31)
    150 ms later, and in that frame a temp entity `EV_MELEE_MISS` (36),
    parm 1, `otherEntityNum` 315, at (1707, -328, 102): the contact point
    truncated. Presses a second apart swung every two seconds.
  - Not open to damage: the swing stops on the car (the miss event names
    it, at its side) and no `damage` notify follows.
  - Open: each swing also notifies `damage` on the car: 139, 137, 137, 135,
    135 (the M16's `meleeDamage` 135 plus 0 to 4), the gunner the attacker,
    `MOD_MELEE`, the point (1708, -328.631, 102.98), the direction
    (-8.09695e-05, -0.845469, -0.534025), the view's forward, model and tag
    empty, part `tag_door_left_front`, flags 0.
- So the melee's contact arm (3.4.1.5) runs on a script model with its
  model's collision as on a C4: the miss event for any entity met, the
  damage only when it is open to it, the names the base model's (empty
  model and tag) and the struck surface's bone. VERIFIED (the take, the
  instructions at 0x80a2794).
- vcod: `blast_tests::a_knife_meets_a_sedan_as_retails_did` spawns the car
  at the take's origin and angles, stands the swinger at the gunner's
  origin and view, and swings once shut and once open. Each swing raises
  the miss event on the car with parm 1 at (1707, -328, 102); the shut car
  takes nothing; the open car takes 135, `MOD_MELEE`, at (1707.9962,
  -328.63138, 102.98007), along (-8.127187e-5, -0.8454688, -0.53402483),
  names `""`, `""`, `tag_door_left_front`, flags 0. VERIFIED (the run,
  ours). vcod already did as retail; the test replaced one that rested on
  the instructions alone.

#### 3.4.1.6 Model-less script models

- `SV_PointTraceToEntity` (0x817dcca) leaves the locational arm for the
  box arm (0x817dd6a) when the entity's `svFlags` (+0xf6) hold neither 2
  nor 4 or it has no server DObj (0x8125e12 returns 0,
  0x817de77..0x817dea3). The box arm tests the svEntity's contents
  (+0x164, written at 0x81200ed) against the mask, culls on `r.absmin` and
  `r.absmax` (0x811a5a2, 0x817dda2), and for a non-brush entity takes
  `CM_TempBoxModel` (0x811c442, model 0xfff) of `r.mins`, `r.maxs` and
  `r.contents` (0x817e0bf..0x817e0e3) into `CM_TransformedBoxTrace`
  (0x811e3c2) at `r.currentOrigin`, no angles. A nearer result writes the
  entity's number, hit type 1 and `r.contents` (0x817de26..0x817de65).
  VERIFIED (the instructions). `SV_TracePassed`'s clip (0x817d6ac) takes
  the same arm (0x817d744, 0x817d998) into
  `CM_TransformedBoxSightTrace` (0x811dfe6) with no `absmin` cull; a
  nonzero return blocks (0x817d7a7..0x817d7b3). VERIFIED (the
  instructions). A script model with no model has no DObj and `mins` and
  `maxs` of 0 (3.4.1.5), so both traces meet it as a box of no size.
  INFERRED (no DObj without a model); the take below agrees.
- The sight kernel (0x811c4ee) sends model 0xfff to the box's leaf
  (0x811cbcd): the mask against the box's contents, then the sweep's
  bounds against the box grown by 1 on each side, out when they do not
  touch (`fld1`, 0x811c914..0x811c9a0). VERIFIED (the instructions). Then
  the box as a capsule (radius the lesser of two halves, `fcmovnbe` at
  0x811ca82; the x and z halves as `CM_Trace`'s is INFERRED), each arm a
  sight test that blocks or not. VERIFIED (the instructions), each item:
  - A start above the top sphere or below the bottom one tries that sphere
    (0x811cabe..0x811cad4); not blocked, it goes on only while moving
    toward the capsule (`d.z` against 0, 0x811cd9f..0x811cdab,
    0x811ce18..0x811ce26), else passes.
  - The cylinder (0x811cada..0x811cd3a): a start inside the radius in xy
    blocks unless off the height (0x811ce33, 0x811cd0e..0x811cd34); a start
    moving away in xy skips it; else the xy discriminant, with the squared
    length kept on the stack, and the fraction `(-b - √disc) / a + 0.125 b
    / |d|` (`b` and `a` the stored floats, `|d|` the start's offset from
    the axis in xy, 3.4.1.7; 0x811cc88..0x811ccdc) under 1 with the height
    at the unbacked root inside the cylinder's blocks.
  - Then a sweep that ends above the top and starts at or below it tries
    the top sphere, one that ends below the bottom and starts at or above
    it the bottom; any other passes (0x811cb69..0x811cc3f).
  - The sphere test (0x811b99e), `d` the start less the centre and
    `delta` the unnormalized sweep (trace work +0x24, its squared length a
    float at +0x34, 0x811c582, 0x811c67c): `|d|² - r²` at or under 0
    blocks; `d · delta` at or over 0 passes; a negative discriminant
    passes; else the fraction `(-b - √disc) / |delta|² + 0.125 b / |d|`
    (0x820e270, 0x811ba6c..0x811ba80) blocks under the limit 1 (`setae`,
    0x811ba8f).
- The trace's backoff is `0.125 |d| / b`, a fraction
  (`movetrace::backed_off_root`); the sight's is a length, so with no
  radius any line aimed at the point within the grown bounds blocks, past
  or short of it. VERIFIED (the instructions, the take below). With no
  radius the discriminant is minus a cross product squared, nonzero for a
  line off the point, but the sphere's float squared length rounds it: the
  take's diagonal ending at (-0.3, -0.3, -0.3) is 0.00005 off the line and
  blocks. VERIFIED (the take, ours: the exact discriminant is -0.00006,
  with the float length +11).
- `crates/cod4/tests/fixtures/gsc/radius_damage` (2026-12-01), its `pass`
  and `shield` phases: a model-less script model `pt` at (429, 126, 1540),
  not open to damage, on retail mp_crash. VERIFIED (the run), each item:
  - Sweeps along y from 150 before to 150 past it: through the origin,
    `bulletTracePassed` 0 and `bulletTrace` 0.499583 with `pt` as entity
    (`(150 - 0.125) / 300`); 0.01, 0.1, 0.5, 0.99 or 1.5 aside in x, or
    0.5 in z, both clear.
  - From 150 before to the origin: 0, 0.999167, `pt`; to 0.1 short: 0,
    0.999833, `pt`; to 0.2, 0.5, 0.9 or 0.99 short: `bulletTracePassed` 0,
    `bulletTrace` clear; to 1.01 or 1.5 short: both clear; to 0.5 aside
    or 0.01 aside and 0.5 short: both clear.
  - From x or z (either way) to 0.5 short: `bulletTracePassed` 0,
    `bulletTrace` clear. The diagonal (-100, -100, -100) to (100, 100,
    100): 0 and 0.499639 (`0.5 - 0.125 / 346.41`, the backoff along the
    line), to (-0.3, -0.3, -0.3): 0 and clear. From 0.5 past it moving
    away: both clear; from 0.5 before it through: 0 and 0.00249169.
  - `shield`: a blast 150 before `pt` and a target open to damage 150
    past it took 87, the falloff whole: `pt` stopped the middle line
    only.
- vcod: `entity_damage::bare_script_models` lists them;
  `cod4_trace::locational_passing` folds each into `bulletTrace` as
  `movetrace::clip_body_kept`'s capsule of no size (`CM_Trace`'s temp box
  arm, cod4-pmove.md 15), and blocks `bulletTracePassed` and
  `radius::blast_share`'s lines through
  `vcod_cod4::collision::sight_meets_point`.
  `radius::tests::script_radius_damage_reaches_what_retails_reaches` reads
  every row and `collision::tests::a_sight_sweep_aimed_at_a_bare_point_stops_short_of_it`
  the sight rows. VERIFIED (the runs, ours). Before, vcod's script
  traces and blast lines met no model-less script model.
- Rounds (`Bullet_Trace` through 0x80b3fb2, 3.4.1.4) and the melee
  (0x80b4020) reach the same box arm through `SV_Trace`. VERIFIED (the
  instructions above). vcod: `bullet::bullet_trace` and
  `combat::melee_contact` fold each point as `CM_Trace`'s capsule of no
  size (`entity_damage::BarePoint::trace`), its contents and number into
  the hit. `bullet::tests::a_round_meets_a_bare_script_model_only_through_its_origin`
  meets it at `(100 - 0.125) / 200` along a line through it and passes it
  0.5 aside; `combat::tests::a_knife_meets_a_bare_script_model_only_through_its_origin`
  meets it on the middle ray. VERIFIED (the runs, ours). Before, neither met
  it. No take shoots or knifes one. INFERRED (the same arm).

#### 3.4.1.7 Bodies in the passed traces

A client's body meets `bulletTracePassed` and `sightTracePassed` as the
sight kernel's capsule (3.4.1.6), not the trace kernel's: a line aimed at
it blocks once it ends within its box grown by 1, short of it or not.

- `SV_TracePassed`'s clip (0x817d6ac), past the contents test and the two
  pass tests: a record whose locational flag (+0x24) is 0 takes the temp
  box arm (0x817d739..0x817d744); with it set, an entity whose `svFlags`
  (+0xf6) hold neither 2 nor 4 does (0x817d7c4..0x817d7cd), and one with 2
  does when the record's priority map (+0x28) is null (0x817d7d3..0x817d7dc).
  VERIFIED (the instructions).
- 0x80b3f06 passes `SV_TracePassed` the locational flag 1 (0x80b3f1b) and
  its sixth argument as the priority map (0x80b3f14); `bulletTracePassed`
  passes 0 there (0x80beef4), `CanDamage` 0 (0x80b21cd). `G_SightTrace`
  (0x80b3ebe) calls `SV_SightTrace` (0x817cf14, at 0x80b3efe), which walks a
  point trace's entities through 0x811e6c0 (0x817cfd1), the clip above,
  with the record's locational flag 0 (0x817cfc4). VERIFIED (the
  instructions). So all three take a client's temp box arm.
- The arm for a non-brush entity (`r.bmodel` +0xf5 0): `CM_TempBoxModel`
  of `r.mins`, `r.maxs` and `r.contents` (0x817d998..0x817d9b5) into
  `CM_TransformedBoxSightTrace` at `r.currentOrigin` with zero angles
  (0x817d757..0x817d7a7); a nonzero return blocks. That call stores start
  and end less the origin (0x811e06e..0x811e093). VERIFIED (the
  instructions).
- A client's `r.contents` is 0x2000000 or, on its state's +0x2f64 being 1,
  0 (0x80a4774..0x80a4785, 0x80a6fc7..0x80a6fdb); `player_die` writes
  0x4000000 (0x80a863d, 0x80b1ce1), which the end frame rewrites. A
  `clonePlayer` clone's is 0x4004000 and its `svFlags` 2 (0x80ad1d8,
  0x80ad11a). VERIFIED (the immediates). `CanDamage`'s mask 0x802011
  shares no bit with any of them, so a blast's lines pass every client and
  corpse; `bulletTracePassed` (0x2806831) and `sightTracePassed`
  (0x2801803) with `hitCharacters` meet a living client, and
  `bulletTracePassed` and `bulletTrace` meet a clone through its 0x4000
  with or without it (the flag takes only 0x2000000 off, cod4-gsc.md 3.3).
  VERIFIED (the immediates, the poses take below).
- The kernel's capsule (0x811ca0a..0x811cab9): the box's centre and halves
  kept on the stack, the radius the lesser of the x and z halves
  (`fcmovnbe`, 0x811ca82), the cylinder's half height the z half less it,
  the sphere centres the centre's z plus and less that, each stored. The
  cylinder's backoff divides by the start's offset from the axis in xy:
  the offset is stored with z 0 (0x811cc6a) and its length taken by
  `Vec3NormalizeTo` (0x8192a64, called at 0x811cc83), not the 3D length.
  VERIFIED (the instructions). With no radius the two part
  only on a line meeting the cylinder from a start off the point's height,
  which no row of these takes reaches. INFERRED. The standing box
  (-15,-15,0)..(15,15,70) is a capsule of radius 15, its spheres 15 and 55
  over the origin.
- `crates/cod4/tests/fixtures/clip/body-passed-mp_crash-1.7.txt`
  (2026-12-02): retail mp_crash with the `body_passed` probe
  (`tests/fixtures/gsc/body_passed/maps/mp/gametypes/war.gsc`) as `war`'s
  script, one test client spawned standing on the ground under (429, 126),
  at (429, 126, 134.642). The first `addTestClient()` after the load was
  refused (`reconnect rejected : too soon`); the probe retries once a
  second. Each row is a line by the capsule, off the origin. VERIFIED (the
  run), each item:
  - Along x at 35 up from 150 off: ending on the cylinder (x -15), both
    passed traces 0 and `bulletTrace` 0.999074 (`1 - 0.125 / 135`); ending
    0.125, 0.5, 0.875 or 1 short, both 0 and `bulletTrace` clear; 1.125,
    1.5 or 3 short, all clear.
  - Through the axis: 0, 0, 0.449583; 14.5 aside: 0, 0, 0.486779; 15.5
    aside, through or ending at x -15.5: all clear. From 0.5 short moving
    away: clear.
  - From (-150, -150, 35) toward the axis, ending 0.5 short of the
    cylinder: both 0, `bulletTrace` clear.
  - Down the axis from 200 up, ending 0.5 over the top: both 0,
    `bulletTrace` clear; 1.5 over: all clear.
  - Along x at 60 up, in the top sphere's band, ending 0.5 or 1.5 short of
    the sphere: both 0; 2.5 short, past the grown box: clear.
  - Along x at 70.5 up, over the top, through or ending over the axis:
    clear.
  - `sightTracePassed` reads `bulletTracePassed`'s on every row, and with
    `hitCharacters` 0 every row is clear.
- vcod: `vcod_cod4::collision::sight_meets_capsule` is the kernel's temp
  box arm for a point sweep, `sight_meets_point` it with no box.
  `cod4_trace::sight_body` stops `bulletTracePassed` and `sightTracePassed`
  on a body through it. VERIFIED (the run, ours). Before, both clipped a
  body through the trace kernel (`Cod4Clip`, `movetrace::clip_body_kept`)
  and parted on 7 of the 21 rows: side 0.5, 0.875 and 1, the diagonal,
  top 0.5, and the sphere's 0.5 and 1.5.
  `cod4_trace::tests::passed_traces_meet_a_body_as_retail` reads every
  row through the three builtins on a body at the ground point the
  bullet trace finds, and
  `collision::tests::a_sight_sweep_aimed_at_a_body_stops_within_its_grown_box`
  the passed rows through the kernel. VERIFIED (the runs, ours). A blast's
  lines (`radius::blast_share`) fold no body, as their mask says.
- `crates/cod4/tests/fixtures/clip/body-passed-poses-mp_crash-1.7.txt`
  (2026-12-02): retail mp_crash with the `body_passed_poses` probe
  (`tests/fixtures/gsc/body_passed_poses/maps/mp/gametypes/war.gsc`) and
  `tools/re/cod4_body_stance_gdb.py`. 1.7 has no stance builtin; the gdb
  script holds the test client's stance button (prone 0x100, crouch 0x200)
  in each cmd `SV_BotUserMove` (0x81753f6) hands `SV_ClientThink` (the call
  at 0x8175460), and logs each box the temp box arm (0x817d9b5) takes.
  `player_die` (0x80b1aa0) returns at once for a client with no server
  DObj (0x80b1abe..0x80b1ac5), so the probe gives the client a model before
  `suicide`. VERIFIED (the instructions, the run), each item:
  - The boxes: standing (-15,-15,0)..(15,15,70) at (429, 126, 134.642),
    crouched ..(15,15,50) there, prone ..(15,15,30) at z 134.779, each
    contents 0x2000000 and `svFlags` 2; the clone entity 64,
    ..(15,15,70), contents 0x4004000, `svFlags` 2, at (448.392, 125.723,
    135.157), where its fall left it.
  - Crouched and prone, the standing rows' kinds read the same: ending on
    the cylinder, both passed traces 0 and `bulletTrace` 0.999074; 0.5 or 1
    short, both 0 and `bulletTrace` clear; 1.5 short, clear. Through the
    axis 0.449583, 14.5 aside 0.486779, 15.5 aside clear. Down the axis 0.5
    over the top both 0, 1.5 over clear; by the top sphere 0.5 and 1.5
    short both 0, 2.5 clear; 0.5 over the top or through the standing
    body's band, clear. Prone, the lines at 15 up meet the ground past the
    axis (`hitCharacters` 0 reads 0 through it), so 15.5 aside reads 0, 0,
    0.79. The prone box's z half is its radius, 15: both sphere centres
    sit at 15 and the capsule is one sphere.
  - Past the bottom sphere, in every stance: along x at 10 up ending 0.5
    or 1.5 short of the sphere, both 0 and `bulletTrace` clear; 2.5 short,
    clear. From 35 up down to 5 up, ending 0.5 short of the cylinder (the
    sweep ending below the bottom sphere's centre), both 0. Standing: at 10
    up through to 10 past the axis, 0, 0, 0.84833; the line down ending 1.5
    short, clear; along x at 0.5 up the ground stops all four (0.590244
    through the axis, 0.239368 5 aside).
  - Dead (`sessionstate` "dead" in the killed callback, no clone): no row
    meets the client; the line at 15 up through it meets the ground at
    0.790665.
  - The clone: `bulletTracePassed` 0 on each row aimed at its box within
    the grown bounds (ending on it, 0.5 or 1 short, through it, over the
    top 0.5), with `hitCharacters` 0 as well; 1.5 short, 15.5 aside or 1.5
    over, clear. `bulletTrace` 0.999074, 0.449583 and 0.84833 where a
    client's reads them. `sightTracePassed` 1 on every row.
- vcod: `cod4_trace::clones` lists the body queue's clones with the box
  `clonePlayer` copied; `sight_body` stops the passed traces on one and
  `locational_passing` folds it into `bulletTrace` as `CM_Trace`'s
  capsule, each under the mask. Before, neither met a clone, parting on 6
  of the 56 rows. `cod4_trace::tests::passed_traces_meet_posed_bodies_and_clones_as_retail`
  reads every row, the dead ones off the origin the probe printed (to
  1e-5: six digits). VERIFIED (the runs, ours).
- Rounds and the knife meet a clone too: 3.4.1.8.

#### 3.4.1.8 Rounds and the knife into a clone

A fresh clone stops a round and a knife swing as a body does, by its hit
boxes once posed: both masks hold 0x4000.

- `Bullet_Trace` (0x8089f14) traces under 0x2806831 (0x8089f61) with the
  priority map 0x826ce60, or 0x826ce73 when its weapon's +0x4e0 is set
  (0x8089f3f..0x8089f51). The melee's rays and cross traces (0x80a2439,
  0x80a25c2) call `G_LocationalTrace` (0x80b4020) under 0x2806891
  (0x80a2417, 0x80a25a0) with 0x826ce60 (0x80a240f, 0x80a2598). VERIFIED
  (the instructions). Each mask shares 0x4000 with a clone's 0x4004000 and
  nothing with the 0x4000000 `BodyEnd` leaves (3.4.1.7), and with the
  locational flag and a priority map a clone (`svFlags` 2) takes the hit
  box arm once it has a DObj, the box's capsule before (3.4.1.1,
  cod4-combat.md 5.3). VERIFIED (the immediates, the instructions).
- The melee's contact (0x80a2794) takes the entity off the trace's hit id
  (0x811a870, `g_entities` 0x841f260 by 628, 0x80a2800..0x80a281a). A
  client pointer (+0x15c) on both swinger and target raises
  `EV_MELEE_BLOOD` (0x25) on the swinger (0x80a2820..0x80a284b); a target
  with one `EV_MELEE_HIT` (0x23, 0x80a285e), else `EV_MELEE_MISS` (0x24,
  0x80a2960), `otherEntityNum` the target's number (0x80a2873..0x80a2875).
  The world (0x3fe) or a target without `takedamage` (+0x16b) ends it
  there (0x80a28b4..0x80a28c7). VERIFIED (the instructions). So a swing
  that meets a clone raises a miss naming it and hurts no one.
- `crates/cod4/tests/fixtures/clip/clone-melee-mp_crash-1.7.txt`
  (2026-12-03): retail mp_crash with the `clone_melee` probe
  (`tests/fixtures/gsc/clone_melee/maps/mp/gametypes/war.gsc`) and
  `tools/re/cod4_body_stance_gdb.py`, which holds every test client's cmd
  still (the random cmd 0x817546d turns the view and moves), presses the
  knifer's melee (0x4) or attack (0x1) key and logs each melee contact and
  each `Bullet_Trace` leg. Three test clients on the ground under (429,
  126): the knifer with an M16 40 short of the victim, viewing 20 down
  along x, and a third 40 past it. VERIFIED (the run), each item:
  - Alive: the swing met the victim (entity 1, contents 0x2000000) at
    0.612944; 137 `MOD_MELEE`, `torso_upper`.
  - Fresh: the swing just after `suicide` met the clone (entity 64,
    contents 0x4004000, `svFlags` 2, surface flags 0) at 0.622509, the
    clone at (414.308, 126.092, 134.488) by then; no damage.
  - Stale: past `deathAnimDuration` (1483) the same swing met the third
    client at 0.89106, 135 `MOD_MELEE`. The corpse lay under the rays by
    then, so the row shows the third in reach, not the bit's loss.
  - Rounds: an M16 burst just after a second clone's death. Two rounds met
    the clone (entity 65) from the eye, went through it and met the third,
    which took 23 and 26 `MOD_RIFLE_BULLET` with `iDFlags` 8; the third met
    the clone and then the world.
- vcod: `bullet::bullet_trace` folds `Cod4Level::shot_corpses` into every
  leg (cod4-combat.md 5.3), and `combat::melee_contact` folds them into each
  ray and cross trace through `Cod4Level::corpse_trace` under the melee's
  priority map; `fire_melee` names the corpse in the miss event and deals
  no damage. `blast_tests::a_knife_meets_a_fresh_corpse_until_its_fresh_bit_goes`
  kills a client before the swinger: a swing 200 ms on raises a miss
  naming the corpse, and one after `BodyEnd` meets nothing. VERIFIED (the
  run, ours). Before, the knife passed every corpse. The take's rounds
  are replayed in 3.4.1.8.1.

#### 3.4.1.8.1 The clone take's rounds replayed

A clone's pose rests on the death anim its kill drew, so the burst
above was taken again with the anim logged and replayed on ours.

- `crates/cod4/tests/fixtures/clip/clone-rounds-mp_crash-1.7.txt`
  (2026-12-03): three more runs of the `clone_melee` probe under
  `tools/re/cod4_body_stance_gdb.py` with `CLONE_ANIMS=1`. It adds
  `level.time` (0x836f8ac) to each round leg and probe line, names the
  struck clone's `legsAnim` and `torsoAnim`, its `r.currentOrigin` bits
  and `apos.trBase`, and logs each `G_RunCorpse` anim call (a break at
  0x80ba1e5, the `BG_PlayerAnimation` call) and, in the third run, the
  clone's link in `PlayerCmd_ClonePlayer` (0x80ad1e5) and its first
  `G_RunCorpseMove` calls (around 0x80ba12e). VERIFIED (the run).
- The anims are `entityState_t` +0xcc and +0xd0: `PlayerCmd_ClonePlayer`
  copies `ps.legsAnim` (+0x8c) and `ps.torsoAnim` (+0x94) there
  (0x80ad1b6..0x80ad1c8). VERIFIED (the instructions).
- The round row's clone played `legsAnim` 43 (`deathAnimDuration` 3116),
  38 (1916) and 37 (1816), `torsoAnim` 512 each, from the kill's own
  level time on. VERIFIED (gdb at 0x80ba1e5).
- The standing `death` clause offers eight anims: 39 (1483 ms), 36
  (2016), 37 (1816), 38 (1916), 43 (3116), 42 (1616), 41 and 40 (2283
  both). VERIFIED (the zone's anim script through `event_choices`). So
  `clone-melee-mp_crash-1.7.txt`'s round row (1916) played 38 and its
  fresh row (1483) 39. VERIFIED (the clause's only anim of each
  duration).
- `clonePlayer` stamps `pos.trTime` with `level.time`
  (0x80ad00b..0x80ad010). VERIFIED (the instructions). The script's
  `suicide` ran in the frame's script pass, and that frame's
  `G_RunCorpseMove` fell the clone a length of zero: in the third run
  `pos.trType` went 5 to 1, the origin's z 134.642 (0x4306a455, the
  victim's `ps.origin`) to 134.779 (0x4306c75c), the angles (0, 180, 0)
  to (1.14459, 179.961, -1.95624); anim 37's root dragged it to
  (429.333, 125.285, 134.76) at the next frame. VERIFIED (gdb at
  0x80ad1e5, 0x80ba12e and 0x80ba133, one `level.time`).
- The rounds left 50, 150 and 250 ms past the kill, each meeting the
  clone first from the eye. The client behind took 27 and 32 (take 1,
  whose third round met the clone and then the world), 36, 31, 36 (take
  2) and 29, 27, 37 (take 3), all `MOD_RIFLE_BULLET`, `torso_lower`,
  `iDFlags` 8. VERIFIED (the takes).
- Each damage past the clone, and the committed take's 23 and 26 (the
  clone 14.18 and 11.65 thick along the round, the third round's 4.47),
  reads as 40 times one less the clone's thickness along the round over
  one depth between 33.5 and 35.4: the cost `Bullet_FirePenetrate`
  charges a surface (cod4-combat.md 3.1), flesh's depth for the M16.
  INFERRED (the arithmetic off the legs and damage lines).
- vcod: `blast_tests::rounds_through_a_fresh_clone_meet_it_as_retails`
  kills the kill pair's target on retail's ground point with the take's
  anim (the clause's one of its duration), in the probe's headless
  `body_mp_usmc_assault`, `pos.trTime` set to the next frame's time as
  the in-frame `suicide` sets it, and traces each retail leg through
  `bullet_trace` on the same frames. The clone lands and drags to
  retail's origin bits and angles, and every leg meets what retail's
  met. The clone's entry and exit lie within 0.0023 of retail's along
  the leg 250 ms past the kill and within 0.1 at 150 ms, and the client
  behind takes retail's damage from then on. VERIFIED (the run, ours).
- The first round, two frames into the death anim, parted by 0.16 to
  1.17 units and its damage by 1 or 2 (25 for 27, 37 for 36, 30 for
  29). Leading the clone's weights by 25 or 50 ms, or lagging them, fit
  worse. VERIFIED (the run, ours, before 3.4.1.8.2). The cause was the
  live idle's node time the clone carries, not the death anim's blend;
  3.4.1.8.2 dumps the tree and closes it.
- A first replay with the harness's head attached met the head 9.3
  units short of retail's entry at 250 ms: the probe's test clients wear
  the body alone. VERIFIED (the run, ours).

#### 3.4.1.8.2 The clone's tree in its first frames

Take 4 of `clone-rounds-mp_crash-1.7.txt` (2026-12-03) dumps the XAnim
trees: `tools/re/cod4_body_stance_gdb.py` with `CLONE_TREE=1` and
`STEP_WATCH=1`. VERIFIED (the run), each item:

- Layout: `XAnimInfo` is 0x38 bytes from 0x140df040, +0xa the next
  sibling, +0xc the first child, +0x10 the anim index, +0x14 a leaf's
  parts (whose +0 names the clip), +0x18..+0x34 the state of
  cod4-player-anims.md 12; a tree's +0 is its anims, its +4 its root
  info. `XAnimCloneAnimTree` (0x81c0ffc) walks the source's children
  so (0x81c11ae..0x81c11ec) and copies the 32 state bytes
  (0x81c117a..0x81c1180). VERIFIED (the instructions). A server DObj is
  `0x88e7fa0 + 100 * k` for the entity's `k` at 0x88e7780, its tree at
  +0 (`SV_` 0x8125e12, 0x81ab91a). VERIFIED (the instructions).
- `PlayerCmd_ClonePlayer` copies the client's `clientInfo_t` (0x4cc
  bytes off 0x840bf44, 0x80ad0c0..0x80ad0f6) into the corpse slot at
  0x8583ed0 (0x4dc bytes a slot, the entity number at +0x10, the
  `clientInfo_t` at +0x18), points its tree at the slot's own (+0xc into
  the copy's +0x4a8, 0x80ad0fb..0x80ad0fe) and clones the client's
  server DObj tree into it (0x80ad108..0x80ad10e). VERIFIED (the
  instructions). The clone's tree at the kill is the live one word for
  word: `root`, `main`, the legs node and `pb_stand_alert` at weight 1.
  VERIFIED (gdb at 0x80ad113).
- The clone's first `BG_PlayerAnimation` (0x80ba1e5, the kill's frame)
  sets the death anim at node time 0 and weight 0.001 (0x3a83126f),
  goal 1 over 0.17 s (0x3e2e147b), the idle to goal 0 over the same, the
  legs node to goal 1 over 0.2 s. A round 50 ms on reads the death anim
  one step in at 0.294824 (0x3e96f31c) and the idle at 0.705882
  (0x3f34b4b5); 150 ms on 0.882471 (0x3f61e997) and 0.117647
  (0x3df0f0f5); by 250 ms the idle is gone. VERIFIED (gdb at 0x80ba1ea
  and 0x8089fbf). vcod's `animclock` gives the same blend, bit for bit.
  VERIFIED (the test below).
- G_RunFrame steps every DObj once a frame in a pass of its own: the
  entities in use from 0x841f260 (0x80b66cd..0x80b6747) through
  0x80caa02, `0.001 * level.frametime` (0x80caa0f..0x80caa15) into
  0x817c392. VERIFIED (the instructions). A write watch on the idle's
  time caught each step there (the leaf's store at 0x81c2eed or
  0x81c2b41, under 0x80caa2a and 0x80b670f). The pass runs after the
  script pass and before the entity pass: the live tree at the kill
  (script pass) holds the idle 9 steps on from the spawn's end frame
  500 ms before (0x3cd10f00), the victim's end frame of the same frame
  10. The clone's tree has no DObj until `G_RunCorpseAnimate` builds it
  in that frame's entity pass, so the kill's frame does not step it: its
  first step comes a frame later (the watch at 13150 for a clone of
  13100). VERIFIED (gdb).
- So at the first round the clone's idle reads 10 steps (0x3ce8498e),
  one under the live clock's 11. vcod's clone copied the live
  `PlayerBody` at its first frame, which reads the clips at that frame's
  time; it now holds them a frame (`PlayerBody::pause` by
  `level.frametime` in `Cod4Level::corpse_body`). VERIFIED (the test).
- The dead victim's `ClientEndFrame` runs `BG_PlayerAnimation`
  (0x80a6f52) every frame with its death anim, under the probe's
  `sessionstate` "dead": the live tree holds the death anim at time 1,
  weight 1. The spawn's own end frame (legs 0) sends it to goal 0 over
  0.2 s, and the level's end frame starts `pb_stand_alert` at time 0,
  weight 1 at once. VERIFIED (gdb at 0x80a6f52, the `end` lines). vcod
  had animated only a playing client's body, so a respawned body kept
  its last life's idle running; `Cod4Level::client_end_frame` now
  animates a dead one too. That changes a respawned player's server pose
  (his idle's phase), not only a corpse's. VERIFIED (the test). A
  spectator's end frame runs no anim: 3.4.1.8.2.1.
- vcod: `blast_tests::rounds_through_a_fresh_clone_meet_it_as_retails`
  kills the victim once and respawns it 500 ms before the kill, as the
  probe does. Over the four takes every clone leg lies within 0.0024 of
  retail's along the leg from the first round on (it was 0.16 to 1.17
  at 50 ms and up to 0.1 at 150 ms), the client behind takes retail's
  damage every round, and take 4's clone holds its leaves' node times
  and weights bit for bit at each round. VERIFIED (the test). Take 4's
  clone, dragged by anim 39's root, landed up to 2 ulps off retail's
  origin bits until 3.4.1.8.2.2; its third round met no client on retail,
  the knockback having taken him off the line, so ours stands him off it.
  VERIFIED (the run, ours).

#### 3.4.1.8.2.1 A spectator's end frame

`crates/cod4/tests/fixtures/clip/spectator-end-frame-mp_crash-1.7.txt`
(2026-12-04): the `spectator_end_frame` probe
(`tests/fixtures/gsc/spectator_end_frame/maps/mp/gametypes/war.gsc`)
under `tools/re/cod4_body_stance_gdb.py` with `CLONE_TREE=1`. One test
client dies three times, each time respawned a second on: `late` dead
500 ms and then a spectator as the stock `spawnSpectator` makes one
(`sessionstate`, then `spawn`), `early` a spectator from the kill's
script pass, `dead` dead throughout.

- `ClientEndFrame` (0x80a68b8) returns early unless `sess.connected`
  (client +0x2f8c) is 2 (0x80a6b0d, 0x80a6bc7). A connected client's
  `sessionState` (+0x2f64) 3 takes the intermission arm (0x80a7013), 2
  calls `SpectatorClientEndFrame` (0x80a49f0, the call at 0x80a70c9) and
  returns (0x80a70ce..0x80a70e1); neither reaches `BG_PlayerAnimation`
  (0x80a6f52). 0x80a49f0 calls no `BG_PlayerAnimation` (0x804c636) of its
  own (its calls 0x80a4a92..0x80a4d12). VERIFIED (the instructions). A
  playing or dead client whose playerstate +0xdc is not his entity's
  number returns past 0x80a7b60 before the anim call too
  (0x80a6b32..0x80a6b9b). VERIFIED (the instructions); that +0xdc is
  `ps.clientNum` is INFERRED.
- Live, a spectator's frames write `spec` and no `end` line: the end
  frame never animates him. Spawning him as a spectator runs one end
  frame of its own, so `spec` comes twice at 5250 and at 7250 (the
  spawn's, then the level's). VERIFIED (gdb at 0x80a70c9 and 0x80a6f52).
- `late`: the tree holds the death anim at time 1, weight 1 (0x3f800000)
  through the spectator's frames (the `log` trees at 5250, 5750 and
  6250). The respawn goes as a dead one's (3.4.1.8.2): `pb_stand_alert`
  restarts, one step in at 6300 (0x3b39d473), and reads 0x3d5cac46 a
  second past the respawn (7250), as the `dead` row's does at 11750.
  VERIFIED (gdb).
- `early`: the kill's end frame is already the spectator's, so the death
  anim never enters the tree. The last life's idle keeps weight 1 and
  goes on stepping in G_RunFrame's DObj pass (3.4.1.8.2): 0x3d5cac46,
  0x3da86889 and 0x3de27af1 at 7250, 7750 and 8250. At the respawn the
  spawn's own end frame (legs 0) sends it to goal 0 over 0.2 s
  (0x3e4ccccd) and the level's end frame (697) back to goal 1 before its
  weight moves: the idle runs on unbroken and reads 0x3e2b4fe0 a second
  past the respawn (9250), 59 steps of 0x3b39d473 from the last life's
  first. VERIFIED (gdb).
- So the respawned idle's phase hangs on whether a dead end frame ran:
  a player dead 500 ms before he turns spectator respawns with the idle
  at 0, as after a plain death; one made a spectator in the frame he dies
  keeps his last life's phase. VERIFIED (gdb). A gap of one to nine dead
  frames was not run.
- vcod: `Cod4Level::client_end_frame`'s spectator arm runs
  `spectator_end_frame` alone and animates no body, and `PlayerBody`'s
  channels run on the level clock as the DObj pass steps the tree, so
  ours matched before this was read.
  `blast_tests::a_spectators_end_frame_leaves_his_tree_to_the_respawn`
  replays the `late` and `early` rows and reads both idles' node times
  and weights bit for bit. VERIFIED (the test). With the body animated
  in the spectator arm the `early` idle restarts and reads 0x3d5cac46.
  VERIFIED (the run, ours).

#### 3.4.1.8.2.2 The drag's arithmetic

Take 4's clone (anim 39) drags every frame, and its `move post` and
`round ent` lines hold retail's origin bits: (0x43d4a9d9, 0x42fbe974,
0x4306b42a) at 13150, (0x43d0fd81, 0x42fc0111, 0x43068ef3) at 13250,
(0x43cd9bdd, 0x42fc695b, 0x43066e1a) at 13350. VERIFIED (the take).
What `cod4_lnxded` 1.7 does, each item:

- `G_RunCorpseMove` calls `XAnimCalcDelta` (0x81b7cc4) with anim 0, its
  rotation and translation outputs and a last argument of 1 (0x80b9880..
  0x80b98a1). That argument goes to bits 24..31 of the walk's flags,
  beside the bit that clears the output (0x81b7d7e..0x81b7d89), and the
  walk starts at weight 1.0 (0x81b7d92). The walk (0x81b72d8) then picks
  children by their goal weight (`XAnimInfo` +0x28, 0x81b737d..
  0x81b73bf), by the weight (+0x2c) only without the flag (0x81b78cc). A
  node with one such child passes it its own weight and flags
  (0x81b7676..0x81b76ba); with two or more, each child runs at its goal
  weight (0x81b741c..0x81b7492) and the sum goes up divided by the total
  (0x81b753a..0x81b7579, 0x81b76ca..0x81b7839). VERIFIED (the
  instructions). A clone's legs node holds its death anim at goal 1 and
  the idle at goal 0 (the `tree pre` dumps), so the death anim's leaf runs
  alone at weight 1 however far its blend has come: the idle's 0.7 never
  reaches the delta. VERIFIED (the instructions, the take).
- The leaf (0x81b58ce) samples the clip at the old time (+0x1c) and the
  new (+0x18) through `XAnim_CalcDeltaForTime` (0x81b0930, the calls at
  0x81b58f8 and 0x81b5915). A looping clip whose old time passes the new
  adds the last translation key less the first, quantized, times `size`,
  the x stored and the y and z kept (0x81b591a..0x81b592c,
  0x81b5a29..0x81b5b38). The difference new less old stays on the stack
  times the weight (0x81b597b..0x81b59b0). The new sample's yaw `(z, w)`
  turns it back with `s = 2 / (w w + z z)` (the float 2.0 at 0x820964c):
  `x' = (1 - z z s) dx + dy (z w s)`, `y' = dy - (dx (z w s) + (z z s)
  dy)`; a zero pair leaves it (0x81b59b3..0x81b59fc, 0x81b5b3d). Each axis
  is added into the cleared output and stored once (0x81b5a0a..
  0x81b5a1b). VERIFIED (the instructions).
- `XAnim_CalcDeltaForTime`'s yaw, under 256 frames: the key pair found
  off `(int)` of the stored `t * numframes`, the fraction `(t * numframes
  - k0) / (k1 - k0)` kept, each short lerped `a + frac (b - a)` with the
  difference an int (`fimul`) and stored (0x81b0f28..0x81b1042). From 256
  frames both tracks store the position and the fraction as floats
  (0x81b10b4..0x81b1199, 0x81b1315..0x81b13a2, 0x81b02b6..0x81b034b). No
  yaw track reads `(0, 32767)` (0x81b0bde). The translation is cod4-pmove.md 17.2's, the
  same position, key pair and fraction (0x81b0bf3..0x81b0f19). VERIFIED
  (the instructions).
- The drag (0x80b9c96..0x80b9d9c): `AngleVectors` (0x818ea3a) of
  `r.currentAngles`; the left is the right with its sign bits flipped.
  The forward is normalized on the stack, the length `(x x + y y) + z z`
  and its reciprocal kept (1 for a zero length), and stored; the left the
  same, its y and z stored and its x kept on the stack (0x80b9d34..
  0x80b9d56). Each axis is then `base + forward * x`, plus `left * y`,
  all on the stack, stored once to the sweep's end (0x80b9d5c..
  0x80b9d9c). The drop's pace (0x80b9bc0..0x80b9c15) stores `forward * x`
  first, then adds the stored left's `left * y`. VERIFIED (the
  instructions).
- vcod: `RootClip::delta` (`vcod_cod4::rootmotion`) is the leaf at weight
  1 on `F80`, and `CorpseWorld::drag` for the clip map is the drag; CoD2
  keeps `drag_stored`. The mantle samples through the same `RootClip`
  (cod4-pmove.md 17.6). `blast_tests::rounds_through_a_fresh_clone_meet_it_as_retails`
  holds every take's clone on retail's origin bits at every round, no
  ulps allowed. VERIFIED (the test).
- The bits parted at the drag's sum: ours stored `base + forward * x`
  before adding `left * y`. With that store alone put back, take 4 lands
  on the old misses: 0x4306b42b for z at 13150, 0x42fc010f and
  0x43068ef4 for y and z at 13250, 0x43cd9bdc and 0x42fc6959 for x and y
  at 13350. The other ports (CoD4's `sinf` and `cosf` for the
  `fsincos` sine and cosine, the left's x stored or kept, the leaf in
  floats as CoD2's) each moved no bit of the four takes. VERIFIED (the
  run, ours).

### 3.5 The client's leaf list

`iw3mp.exe`'s `CM_BoxLeafnums_r` (0x4f2c60) and its `BoxOnPlaneSide`
(0x562300). VERIFIED (the instructions), each item:

- The walk takes no axial shortcut: every node's plane goes to 0x562300
  with the list's bounds (`leafList_t` +0x10 and +0x1c) (0x4f2c80..0x4f2c8e).
  1 walks child 0, 2 child 1, anything else child 0 by recursion, then
  child 1 (0x4f2c96..0x4f2cba).
- At a leaf, one whose cluster (leaf +0x28) is not -1 goes to the list's
  +0x28 as its last (0x4f2ccf..0x4f2cd7), before the cap. The leaf is added when
  the count (+0) is under the cap (+4), else the overflow flag (+8) is set
  and the leaf dropped (0x4f2cda..0x4f2cf1). The position test sets the cap
  to 0x400 (0x4f36f9) and walks the listed leaves in order
  (0x4f3782..0x4f37d0); the physics' world collision does too (0x5a8388,
  the call at 0x5a842c). Neither reads the overflow flag or the last leaf.
- 0x562300 fills its eight-entry jump table (0xd8b3128) on its first call
  (0x562301..0x56235a) and jumps on the plane's sign bits (+0x11,
  0x562372..0x562381); a byte of 8 or more hits an `int3` (0x562536). Each
  arm picks the corner the bits name: on an axis whose bit is clear the far
  corner takes the max, the near the min, the other way when it is set
  (0x562388..0x562513).
- Both dots are `(n.x c.x + n.y c.y) + n.z c.z`, kept: no float is stored
  between the loads and the compares (0x562388..0x562515).
- The box is in front when the far dot is at or over `dist` (C0 of
  0x562517 clear) and behind when the near one is under it (C0 of
  0x56251e set) (0x562517..0x562530). A NaN would read behind and not in
  front.

The three lists side by side (`dist` the plane's float):

| | Axial plane | Other planes | Far corner at `dist` |
|---|---|---|---|
| vcod's CoD2 port (0x080aa17e) | the box's bounds on the axis | each dot rounded to a float | in front |
| the client (0x562300) | the sign bits | kept | in front |
| the server (0x8118dee, 3.3) | the sign bits | kept | not in front |

On an axial plane the client parts from CoD2's shortcut where the box's
high bound is the plane's `dist`: CoD2's walks the back alone, the client
both. It parts from the server there too, and at a box of no width on the
plane, which the server sends both ways and the client in front. VERIFIED
(the instructions, the vectors below).

`trace::box_on_plane_side` takes it under `TraceFloats::Cod4Client`, so
`Cx::position_test` lists as 0x4f36c0 does for `ClipMap::trace_client`;
`ClipMap::box_leafs` lists so on a map with indexed triangles, for the
physics' world collision (`vcod_cod4::collision::pieces`).

`tools/re/cod4_leafs_client_vectors.py` runs 0x4f2c60 from node 0 in
`x87emu` at 53 bits on 6000 generated trees of one to seven nodes round a
box (a position test's grown box, or any box, some with no width on an
axis), on planes through or a few ulps off the box's corners (axial, the
negated axes, eighths, float unit vectors; `dist` the exact dot rounded to
a float), and keeps 183: each (sign bits, axial, compare outcomes) pair
first taken (79), 60 that CoD2's list parts from, 60 the server's, 40 more,
and three 0x400 caps (chains of 1031 and 1023 nodes, a leaf on either
side). Every one of the 6000 lists as the model above; no float is stored
in any. CoD2's list parts on 2193 of them (the axial shortcut alone on 925,
the rounded dots alone on 1544), the server's on 1144
(`crates/cod4/tests/fixtures/clip/leafs-1.7-client.txt`,
`walk_vectors::the_clients_leaf_list_answers_as_iw3mp`). VERIFIED (the
vectors, the runs, ours).

The moves on the 21 stock maps, the old list against the client's, row by
row through `ClipMap::trace_client` on a lab build. VERIFIED (the runs,
ours), each item:

- A sweep never reads the leaf list (the tree walk 0x4f4920, section 2),
  so only position tests move.
- `mesh_pins`' rows run through the client: 829 of 365170 position tests
  list other leaves (1 of them dropping one), and 64 of the 3561839 rows
  move: 0, 3 and 19 on mp_crash, mp_backlot and mp_carentan.
- A sampled tie set: the player's box and a 4-unit cube at every other
  solid brush's centre, flush with each axial face from outside, its own
  bound or its grown one on the face. 136689 of 2855808 lists move (173
  not the old list with leaves added, 142 shorter), and 3461 tests.
- Every moved test is `allsolid` both ways and none changes `startsolid`;
  the contents (3022 of the 3461, 43 of the 64) or only the surface flags
  and material move. That another brush or triangle, in a leaf the client
  lists ahead of the back child's, holds the box first is INFERRED (the
  lists, front child first).
- `mesh_pins` traces as the server does (`ClipMap::trace`), so its digests
  do not move.

### 3.6 The client's border take

The client's triangle and border arms on a live trace, as section 3.4
took the server's. VERIFIED (the capture), each item but where marked:

- `iw3mp.exe`'s listen server runs the game's scripts in the client.
  `playerPhysicsTrace` (0x4d1160, the builtin row at 0x725368) calls
  `G_TraceCapsule` (0x537d70, at 0x4d11ca), which clears the trace
  (0x537d85..0x537d93), runs the world through the client's `CM_Trace`
  (0x4f4d30, at 0x537da8) and, with a fraction left, the entities
  (0x4f7eb0, at 0x537e21). VERIFIED (the instructions). So a probe's
  trace on the client's own server reads the client's kernels, the
  player's box with length, and no prediction need be steered. The box
  is (-15,-15,0)..(15,15,70) (0x6be630, 0x6be63c, read at the call).
- `tools/cod4_wine/run.sh` with `PROBE_GSC` ran a probe as the listen
  server's `war.gsc` on mp_crash (`war`) under Wine, and
  `tools/re/cod4_trace_client_gdb.py` kept each `trace_t`, the point the
  builtin returned and, off a hardware watchpoint on the fraction, the
  last store that changed it (docs/dev/retail.md, "A script trace on the
  client's own server"). Two takes, 2026-11-29, in
  `crates/cod4/tests/fixtures/clip/`: `border-take-mp_crash-1.7-client.txt`
  ran the `border_take_client` probe's 400 sweeps, aimed at the client's
  arms; `border-take-mp_crash-1.7-client-server-sweeps.txt` ran section
  3.4's 400.
- The store names the function and, for the edge kernel (0x4eff70) and
  the corner kernel (0x4f0370) that the triangle arm (0x4f05c0) and the
  border sphere (0x4f19f0) share, the return address of its last entry
  (0x4f1a9e, 0x4f1ab5, 0x4f1ad2 the border sphere's):

  | Arm | Last store | Client take | Server sweeps |
  |---|---|---|---|
  | triangle face (0x4f05c0) | 0x4f0b21 | 37 | 35 |
  | triangle edge, swept | 0x4f035b | 33 | 41 |
  | triangle edge, from inside its cylinder | 0x4f0249 | 40 | 47 |
  | triangle corner, swept | 0x4f059c | 50 | 61 |
  | triangle corner, within reach | 0x4f0457 | 64 | 38 |
  | border (0x4f1ae0), the straight part and a swept corner | 0x4f1fba | 84 | 99 |
  | border corner, within reach | 0x4f1ca6, 0x4f1e5c | 4 | 6 |
  | border sphere's edge, swept | 0x4f035b | 33 | 27 |
  | border sphere's edge, from inside | 0x4f0249 | 2 | 1 |
  | border sphere's corner, swept | 0x4f059c | 50 | 32 |
  | border sphere's corner, within reach | 0x4f0457 | 3 | 2 |
  | brush (0x4f37e0) | 0x4f3ba0 | 0 | 11 |

- gdb reports a write watchpoint only when the value changes, so of
  sweeps that end within reach at fraction 0 the table names the first
  arm to write the 0, not a later one that stores it again. With
  `TRACE_WRITES` on 8 such rows (the normal's x watched too), the last
  change of the normal lay in a border corner within reach (0x4f1c97,
  0x4f1e4d) on 6 and the border sphere's corner (0x4f043f from 0x4f1ab5, 0x4f1ad2)
  on 2, each the arm the port's lab build wrote last.
- The client take was aimed with a lab build of the port that tagged each
  fraction write of `trace_client`'s client arms: drops over each of
  mp_crash's 10220 vertices at eight offsets, sideways sweeps past each
  at four headings and four offsets, and section 3.4's sideways sweeps at
  the 2348 borders' wall tops, each coordinate in eighths. 220949 ended
  on a tagged arm; the probe takes 30 to 50 a tag, seeded. VERIFIED (the
  runs, ours).
- `border_take_ab::the_client_border_takes_sweeps_trace_as_iw3mps`
  replays both takes' 800 sweeps through `ClipMap::trace_client`: each
  fraction, normal, `allsolid`, `startsolid`, `walkable`, contents,
  surface flags and point retail's to the bit, with no port change. The
  server's trace (`ClipMap::trace`) parts on 306 of the client take and
  185 of the server sweeps. VERIFIED (the run, ours).
- The point is `start + (end - start) f` per component, kept and rounded
  once (0x4d11cf..0x4d121a), as the server's builtin; `x87::lerp_stored`
  gives all 800. VERIFIED (the instructions, the run, ours).
- The same 400 sweeps on the two binaries: 185 rows read otherwise on
  `iw3mp.exe` than on `cod4_lnxded` (the fraction, normal, flags,
  contents or surface flags), 48 points. VERIFIED (the captures).
- With one kernel swapped on a lab build, the client take's rows that
  part, by the arm retail ended on (VERIFIED, the runs, ours):

  | In the client's place | Parts |
  |---|---|
  | the server's corner (`vertex4`) | 49 of 50 swept corners, 26 of 64 within reach, 50 of 50 border sphere corners swept and 3 of 3 within reach, 21 edges from inside, 4 others |
  | the server's edge kernel (`sweep_edge`) | 33 of 33 swept edges, 4 of 40 from inside, 33 of 33 border sphere edges swept and 2 of 2 from inside, 11 others |
  | the server's border (`capsule_border4`, its border sphere with it) | 50 of 84 borders, 35 of 35 border sphere edges, 52 of 53 border sphere corners, 41 on the triangle arms |
  | the server's border sphere (`border_sphere`) | 35 of 35 border sphere edges, 52 of 53 border sphere corners, 1 border, 39 on the triangle arms |

  So the take tells the client's corner (0x4f0370), border (0x4f1ae0)
  and border sphere (0x4f19f0) from the server's, the first capture to.
  None of the 4 border corners within reach parts under any swap. That
  a border swap parts triangle rows through the fraction the border left
  for the triangles after it is INFERRED.

## 4. Submodels and static models

- A submodel traces through its `cmodel_t` leaf alone
  (`CM_TraceThroughLeaf`, `CM_TestInLeaf`, `CM_PointContents` on the
  model's leaf), points in the model's frame. INFERRED (`CM_Trace`,
  `CM_PointContents`). vcod: `ClipMap::trace_model`,
  `point_contents_model`.
- Static models clip point sweeps only (`CM_PointTraceStaticModels`):
  bullets and other point traces, never a player's capsule. Each model
  whose xmodel contents meet the mask and whose absolute box the sweep
  reaches is traced in its own frame (`invScaledAxis`, row vector times
  matrix) through `XModelTraceLine`: per collision surface whose box the
  sweep reaches, a front-to-back crossing 0.125 short with `s` and `t`
  inside `-0.001..1.001`; the normal goes back through the transpose and
  is normalized. An xmodel with `collLod` below 0 clips nothing.
  INFERRED.
- The frame: each of `start` and `end` less the model's origin (+0x8),
  times `invScaledAxis` (+0x14, rows of three), all on the stack until each
  component's store (0x8118699..0x8118745). `XModelTraceLine` (0x81c5f14)
  stores `end - start` (0x81c5f68..0x81c5f80); per triangle the plane
  distances of `end` then `start`, `(d_start - 0.125) / (d_start - d_end)`
  clamped to 0 (0.125 at 0x820e270, `fcmovb` at 0x81c60a7), the point
  `start + (end - start) d_start / (d_start - d_end)` and its `s` and `t`
  against -0.001 (0x820de90) and 1.001 (0x8212484) stay on the stack; the
  fraction is stored once (0x81c6195). VERIFIED (the instructions). vcod
  (`ClipMap::trace_static_models`, `collision::trace_line`) keeps them as
  `f64`; in floats 16 of the bullet take's 27 static model fractions
  parted by an ulp or two, kept all 27 read retail's (3.4.1). VERIFIED
  (the run, ours).
- vcod keeps each transposed component on the stack until one store and
  normalizes as `Vec3NormalizeTo` does. INFERRED (the 1.7 function is not
  located). With glam's `f32` normalize the frag's bounce off mp_crash's
  rubble read two ulps off retail; with this it reads retail's. VERIFIED
  (the gate).
- Retail walks the models by its world sector tree, built at load
  (`CM_LinkAllStaticModels`); vcod walks them all, which finds the same
  nearest contact but for exact ties. INFERRED.
- A static model whose xmodel the map zone only names (a leading comma,
  an asset another zone holds) clips with that zone's model: mp_crash's
  clip map places 219 `,fx_me_brick_01` rubble pieces, common_mp's, one
  concrete collision surface of 12 triangles each, and the walk
  capture's frag bounces off one (cod4-combat.md 10.2). VERIFIED (the
  zones, the gate). `ClipMap::from_zones` resolves the name in the zones
  loaded before the map's; every zone walk keeps an xmodel's collision.
- dynEnts are not clipped here (`cod4-world.md`).

## 5. The census

`cod4_clip_census` over the 21 maps (debug build, 15 s). Each spawn is
put where `placeSpawnPoint` puts it: a capsule sweep 128 up, then 262144
down, mask 0x2810011, the player's box (-15,-15,0)..(15,15,70). VERIFIED
(the 1.7 trace calls below).

- 4375 `mp_*_spawn` points. VERIFIED. Every sweep down lands; deepest
  drop 99.9 units (mp_pipeline); mp_creek's and mp_shipment's start
  spawns hover 80-90 over the ground. 13 origins start solid before the
  placement (7 on mp_carentan at z -5 and 10, below the terrain). Every
  placed capsule starts clear but two: mp_strike's `mp_sab_spawn_axis`
  (1312, 1524, 44) and `mp_ctf_spawn_axis` (1312, 1520, 52) overlap the
  playerclip brushes 12874..12877 (x up to 1297.5) by half a unit, which
  the capsule meets as its box on an axial side. The gate names them in
  `STUCK_SPAWNS`. VERIFIED (the census, the brushes read off mp_strike's
  clip map).
- `placeSpawnPoint` (entity method row at 0x80c56c6) calls the trace at
  0x80b408a three times (0x80c5754, 0x80c57ca, 0x80c5855), each with the
  box at 0x820e024 / 0x820e030 ((-15,-15,0)..(15,15,70)), mask 0x2810011
  and the entity's own number; it adds 128 (0x820e278) to the first end's
  z and subtracts 262144 (0x821f528) for the second. VERIFIED (the
  disassembly and the constants).
- The second sweep starts where the first stopped, the third is a
  position test where the second stopped. A set byte at the third
  trace's +0x28 prints "WARNING: Spawn point entity %i is in solid at
  (%i, %i, %i)" (0x821f0e4, channel 0x17) with the origin before the drop
  (`cvttss2si` of +0x13c), then `G_SetOrigin` (0x80ca218) moves the
  entity anyway. INFERRED (instruction order). That +0x28 is `allsolid`
  is INFERRED (`trace_t`).
- So 1.7 finds the same spawn in solid and keeps it there: on mp_strike
  `sab` it printed "WARNING: Spawn point entity 315 is in solid at (1312,
  1524, 44)", on `sd` none. VERIFIED live (`cod4_lnxded` under `unshare
  -rnm`). vcod-server logs the same line for the same entity. VERIFIED
  (`bot_match` with `RUST_LOG=warn`). The sweep once showed it on the
  mp_strike `sd` row because it filed a load's lines under the level
  before (cod4-map-sweep.md). VERIFIED (the sweep's code).
- 273524 brushes, 271875 tested (a point a hair off the bounds' centre,
  three tries; the untested ones cut off by a side plane or with no
  contents): each reads its own contents through `CM_PointContents` on
  the model whose tree lists it. 3 brushes no tree lists (mp_crash,
  mp_crash_snow, mp_crossfire, one each). A point exactly on a BSP node's
  plane reads the front leaf, which need not list a brush that only
  touches the plane: mp_backlot brush 12195's centre at x 24. VERIFIED.
- 8708 sweeps between consecutive spawns 40 up (a point under the shot
  mask, the player's capsule under its mask): all end with a fraction in
  0..=1 and a finite normal, 3215 short of the far spawn. VERIFIED.
- 114539 static models, a point ray down through each box's centre:
  44198 meet the model's collision. VERIFIED.

## 6. Open

- 1.7 addresses for the INFERRED facts above that still carry none
  (`CM_Trace` is 0x811ce5c, section 2).
- The server's 64-bit stack (section 3.2): the edge kernel, the border
  sphere's ends and its corner, and the position test over two equal
  corners answer at 64 bits, the rest stays in doubles where 20000 random
  cases a kernel found no part. The border take (section 3.4) tells the
  edge kernel's precision apart on one row; no other capture does: every
  other CoD4 gate (`vcod-cod4` and the server's `cod4` tests, `capture_ab`
  among them) passed with the edge kernel in doubles or in `F80`, and no
  capture reads the border sphere's ends or corner in doubles otherwise.
  VERIFIED (the vectors, the gates, the take; ours).
- 1.7's sphere position test (section 3.1), the server's and the
  client's, meets the point nearest `2 v0 - p`. `Clip::sweep` reaches the
  position test for a phys body that has not moved while its state is 0
  or 1, with a cube's box when the body is thin (`ode::phys`, 0x5a6930);
  the fall take's ragdoll boxes are all cubes. VERIFIED (the port's sweep, the take). No take
  has such a test over a triangle away from its v0, so the
  retail-visible effect is not measured.
- The client's corner (0x4f0370), border (0x4f1ae0) and border sphere
  (0x4f19f0) are taken through the listen server's `playerPhysicsTrace`
  (section 3.6), not a physics body: a cube's capsule has no length, so
  the border arm never runs for a phys or ragdoll sweep
  (0x4f2118..0x4f2139), and 4000 port drops of a turned shard over
  mp_crash's ridges and peaks met no corner. VERIFIED (the runs, ours).
  The client's prediction runs the same `CM_Trace` (cod4-client-view.md
  5.1), INFERRED; no take steers it.
- No take has the client's border corner swept apart from the straight
  part: both end on the store at 0x4f1fba (section 3.6).
- The server's pmove and script traces run over this clip map
  (cod4-pmove.md 15).
- A client take of a position test whose leaf list moved (section 3.5):
  each is all solid either way, so only its contents, surface flags and
  material tell the lists apart.
