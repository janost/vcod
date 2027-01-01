# CoD4 1.7 map worlds: render world, cells, images, collision, entities

What `vcod_cod4::map` builds out of a walked map zone (the walk:
`docs/research/cod4-fastfile.md`), and how `vcod_cod4::image` and
`vcod_cod4::source` find an image's pixels.

Sources, each claim naming its own:

- The 21 stock MP map zones of the 1.7 client install
  (`zone/english/mp_*.ff`, `_load` zones aside) and its iwds
  (`main/iw_00..13.iwd`, `main/localized_english_iw00..06.iwd`), read by
  the gates `crates/cod4/tests/map_census.rs`, `iwi_census.rs` and
  `map_spots.rs` (`COD4_DIR`).
- `iw3mp.exe`, the 1.7 client (md5 `8c40cde102a9d8297a8674cb149f96ed`),
  for renderer-only facts. Addresses are virtual (image base 0x400000;
  `.rdata` at file offset 0x291000 maps to 0x691000).

VERIFIED: read out of a 1.7 zone, an iwd or a 1.7 binary. INFERRED: read
off control flow. An INFERRED claim that names no 1.7 address is not yet
confirmed on 1.7.

## 1. Render vertices and surfaces

- `GfxWorldVertex` is 0x2C: xyz (0), binormal sign (0xC), colour (0x10),
  texture coords (0x14), lightmap coords (0x1C), packed normal (0x24),
  packed tangent (0x28). INFERRED (`GfxWorldVertex`). The 0x2C stride is
  VERIFIED (the vertex array is `0x2C * vertexCount` bytes in every stock
  map zone).
- The colour is stored B, G, R, A. INFERRED (copied through
  `Byte4CopyBgraToVertexColor`). The data cannot tell the order: 161060 of
  mp_crash's 166418 vertices read 0xFFFFFFFF and the rest differ only in
  alpha. VERIFIED.
- A packed unit vector unpacks as `(b[i] - 127) * (b[3] + 192) / 32385`,
  the scale `(b[3] - -192.0) / 32385.0` stored as a float before the
  three products. VERIFIED (iw3mp.exe 0x624003..0x6240a4 on a world
  vertex's normal at +0x24; 127.0, 32385.0 and -192.0 are the doubles at
  0x70af78, 0x70af80, 0x70af88). The SSE code at 0x64eed9 does the same in
  another order: subtract (127, 127, 127, -192) at 0x6ADFE0, divide by
  (127, 127, 127, 255) at 0x6ADFF0, then the fourth lane scales the rest.
  VERIFIED. Every normal and tangent of mp_crash unpacks to length
  0.994..1.007. VERIFIED (`map_spots`).
- `GfxSurface` is 0x30: `srfTriangles_t` (`vertexLayerData` 0,
  `firstVertex` 4, `vertexCount` u16 8, `triCount` u16 0xA, `baseIndex`
  0xC), material 0x10, `lightmapIndex` 0x14, `reflectionProbeIndex` 0x15,
  `primaryLightIndex` 0x16, `flags` 0x17, bounds 0x18. INFERRED.
- Indices are relative to the surface's `firstVertex`: every index of
  every stock surface is below its `vertexCount`. VERIFIED (`map_census`;
  on mp_crash only 237 of 5558 surfaces would also fit absolute indices).
  That the draw sets the stream source at `44 * firstVertex` with base
  vertex 0 is INFERRED.
- A surface without a lightmap has `lightmapIndex` 31; every other value
  is below the map's lightmap count. VERIFIED (all 21 maps; 47 of
  mp_crash's surfaces). No mp_crash surface holds more than 128
  triangles. VERIFIED.

## 2. Cells, portals and the surface trees

- Layouts. INFERRED.

  | Struct | Size | Fields |
  |---|---|---|
  | `GfxCell` | 0x38 | bounds, `aabbTreeCount` 0x18, `aabbTree` 0x1C, `portalCount` 0x20, `portals` 0x24, `cullGroupCount` 0x28, `cullGroups` 0x2C, `reflectionProbeCount` u8 0x30, `reflectionProbes` 0x34 |
  | `GfxPortal` | 0x44 | writable part 0..0xC, `DpvsPlane` (four coefficients) 0xC, `cell` 0x20, `vertices` 0x24, `vertexCount` u8 0x28, `hullAxis[2]` 0x2C |
  | `GfxAabbTree` | 0x2C | bounds, `childCount` 0x18, `surfaceCount` 0x1A, `startSurfIndex` 0x1C, no-decal pair 0x1E and 0x20, `smodelIndexCount` 0x22, `smodelIndexes` 0x24, `childrenOffset` 0x28 |

- A portal's `cell` is an offset token into the map's own cell array, on
  an entry boundary; the walk turns it into a cell index. No stock portal
  carries a cell inline, and every portal has at least three vertices.
  VERIFIED (all 21 maps, 3214 portals).
- A tree's `smodelIndexes` is inline or an offset into an earlier tree's
  list; the walk copies the list either way. Every index is below the
  map's static model count. VERIFIED (all 21).
- A tree's surface range indexes `dpvs.sortedSurfIndex` (u16 at
  `GfxWorldDpvsStatic` + 0x48), not the surfaces: every range ends inside
  that array and every entry is a surface. Children start
  `childrenOffset` bytes after the tree, a multiple of 0x2C, inside the
  cell's tree array. VERIFIED (all 21).
- A cell's cull groups are below `cullGroupCount`. VERIFIED (all 21).
- A brush model (`GfxBrushModel` 0x38: `surfaceCount` u16 0x30,
  `startSurfIndex` u16 0x32) with no surfaces keeps 0xFFFF as its start;
  the others' ranges fall inside the surfaces. VERIFIED (all 21;
  mp_crash's model 1 is the first such).
- mp_killhouse and mp_shipment have one cell and no portal, mp_countdown
  two cells and no portal. VERIFIED.

## 3. Static models

`GfxStaticModelDrawInst` 0x4C: `cullDist` 0, placement (origin 4, axis
rows 0x10..0x34, scale 0x34), xmodel 0x38, `smodelCacheIndex[4]` 0x3C,
`reflectionProbeIndex` 0x44, `primaryLightIndex` 0x45, `lightingHandle`
0x46, `flags` 0x48 (bit 0 casts no shadow, 3.6.1). INFERRED. Every stock
static model names an xmodel. VERIFIED.

Eight maps place models their zone holds only as a stub (`,name`): 827 in
all, mp_bloc's 273 the most, nearly all `fx_me_brick_01`. `common_mp` holds
each of them. VERIFIED (a census over the 21 maps).
`Map::resolve_static_models` takes the geometry from there, as
`ClipMap::from_zones` does the collision (cod4-collision.md).

`GfxStaticModelInst` 0x1C (`dpvs.smodelInsts`): bounds (0, 0xC) and
`groundLighting` (0x18, four bytes). INFERRED. 1804 of mp_crash's 4038
static models carry a non-zero `groundLighting`, 14962 of mp_creek's 22311
(the grass). VERIFIED (`lightgrid_census`).

### 3.1 The light grid

`GfxLightGrid` at `GfxWorld` + 272. INFERRED; the array sizes VERIFIED
(the walk reads every stock map zone to its end).

| Offset | Field |
|---|---|
| 272 | `hasLightRegions` |
| 276 | `sunPrimaryLightIndex` |
| 280, 286 | `mins`, `maxs` u16[3] |
| 292, 296 | `rowAxis`, `colAxis` |
| 300 | `rowDataStart` u16 per row |
| 304, 308 | `rawRowDataSize`, `rawRowData` |
| 312, 316 | `entryCount`, `entries` (`GfxLightGridEntry` 4 bytes: `colorsIndex` u16, `primaryLightIndex` u8, `needsTrace` u8) |
| 320, 324 | `colorCount`, `colors` (`GfxLightGridColors` 0xA8, 56 RGB triples) |

- A row (`rawRowData[4 * rowDataStart[r]]`) is a 12-byte head (`colStart`,
  `colCount`, `zStart`, `zCount` u16, `firstEntry` u32) and runs of
  (columns, z count, base z). The base z is one byte, two when `zCount`
  exceeds 255; a run of z count 0 is two bytes. On all 21 maps the runs'
  columns add up to `colCount`, each row's entries start where the last
  row's ended, and the rows cover every entry. VERIFIED (`lightgrid_census`).
- 0x6279b0 reads the head at `rawRowData` (grid + 0x24) plus 4 times
  `rowDataStart` (grid + 0x1c), the row and column axes at + 0x14 and
  + 0x18, `mins`/`maxs` at + 8 and + 0xe, the entries (4 bytes) at + 0x2c.
  It steps a z-count-0 run by 2 bytes, any other by 3, or 4 when `zCount`
  is above 0xff. VERIFIED (0x6279b0-0x627b47). `R_CalcModelLighting`
  (0x628990) reads `hasLightRegions` at + 0, the sun's index at + 4 and
  `colorCount` at + 0x30. VERIFIED.
- All 21 maps have `hasLightRegions` set and the sun as primary light 1.
  VERIFIED (census).
- 0x6279b0 finds, for a grid point, the entries at `z` and `z + 1` in its
  column and in the next one along the column axis (all compares
  unsigned). VERIFIED (0x6279b0-0x627d34):
  - None when the row is outside `mins..=maxs`, its `rowDataStart` is
    0xffff, or the column (less `colStart`) plus 1 is past `colCount`.
    None when `z` (less `zStart`) plus 1 is past `zCount`; under the floor
    when below `zStart`.
  - Column -1 (before the row's first) borders the first run: only the
    next column's pair, under the floor below the first run's base.
  - Otherwise it walks the runs to the column's, adding each passed run's
    columns times its z count to `firstEntry`. In a run of z count `n` and
    base `b` the entry for height `z` is `first + col n + z - b`, present
    while `z - b < n`; under the floor below `b`.
  - A column in an empty run has none, and is under the floor below the
    top (base plus z count) of the next run when that run is not empty.
  - The next column is the run's next one, or the first of the next run
    unless the column is the row's last.
- `R_LightGridLookup` (0x627e90): the cell is `(floor(p) + 0x20000) >> 5`
  along x and y, `>> 6` up (0x401020 the floor, 0x68b360 the truncation,
  `sar`); the fraction is `(p - (-131072)) / 32` (`/ 64` up) less the cell
  (-131072 at 0x70b860, 1/32 at 0x70ae10, 1/64 at 0x70b100), on the row
  axis, column axis and up. Corner `c`'s weight is the product of the
  three fractions or their complements (bit 4 row axis, 2 column axis, 1
  up). Corners 0-3 come from the cell's grid point, 4-7 from the next
  along the row axis (0x6279b0 twice, 0x628025 and 0x628044); the point
  is under the floor when either call found it so. VERIFIED
  (0x627e90-0x628051). vcod's arithmetic is `f32`; `iw3mp.exe`'s x87
  runs at double precision (cod4-player-anims.md 11), so a value it keeps
  between stores can sit an ulp off vcod's. INFERRED.
- The corners in order: one with no entry is skipped, one under 0.001
  (0x70b278) dropped. When its `needsTrace` has the corner's bit, 0x627d50
  traces from `p` to the corner moved 0.01 (0x70afb8) toward `p`, through
  `CM_BoxSightTrace` (0x4f66d0), zero box, mask 0x2001. The corner is the
  cell times 32, 32, 64 less 131072, plus 32, 32 or 64 on its bits' axes
  (0x70b120, 0x70b118, 0x70b700); the direction is 0x4076d0's times the
  reciprocal of its length. The first corner that sees `p` drops the
  corners before it (0x67c4a0 zeroes their 4 c bytes) and takes the vote;
  after it a corner that does not see `p` is dropped. Every other kept
  corner votes: any light beats a held 0 or a held 255, a 0 or a 255 never
  wins, else the strictly heavier weight wins. VERIFIED
  (0x627d50-0x627e8d, 0x62806e-0x628185).
- 0x4f66d0 is a sight trace, not `CM_BoxTrace`: through the tree (0x4f6390),
  the leaf (0x4f5cf0) and its brush nodes (0x4f5910) it reaches a brush test
  of its own (0x4f5640), which compares both ends' distances with 0 alone
  where 0x4f37e0 keeps 1/8. So a corner on a wall's face, its line ending 0.01
  before it, is seen. Triangles take the trace's test (0x4f2250, called at
  0x4f5d49 as at 0x4f4110). VERIFIED (the instructions). A trace's fraction in
  its place changes the block of 1,074 of the 50,340 static models lit off the
  grid on the 21 stock maps, the worst by 252 of 255 in the primary weight
  (mp_cargoship's `cs_cargoship_wall_light_on` at (-2560, -192, 824)) and 186
  in colour (mp_citystreets' `com_blackhawk_spotlight_on_mg_setup` at (2314,
  702, 12)), and of 10,379 of 5.30 million points on standing bodies, the worst by
  239 (mp_showdown, (821, 799, 4)). VERIFIED (census). That retail draws them
  as the sight trace says is INFERRED from the code: no retail frame was
  compared.
- `R_CalcModelLighting` (0x628990): a vote of 255 is the sun; with light
  regions, a vote for any non-sun light is the model's own. Over the kept
  corners it sums the weights, the weights on that light, and those on no
  light or (under some light) on 255; the last only when 0x6288a0 passes
  for the light (`primaryLights` + 0x44 a light) and the point. Colour
  sets add their weights in first-seen order. The share is on-light over
  on-light plus off-light: 1 when nothing is off but something is on, 0
  under no light. One set is handed on as is; more go to 0x6278b0 scaled
  by 1 over the total. VERIFIED (0x6289de-0x628c17).
- 0x627790 turns weights into 256ths, `(w * scale * 256 + 0.5)` truncated
  (256 at 0x70aed8, 0.5 at 0x70ace8, `fistp` under 0xc00), the first
  largest taking what is left of 256. 0x627810 multiplies and sums each
  set's bytes in 16 bits (0x627600, 0x627680) and stores `(sum + 127) >>
  8` (0x627700). The primary weight is `(share * 255 + 0.5)` truncated
  (255 at 0x70aee0, 0x6275a0, 0x6278b0). VERIFIED. The blend runs when
  the patch is drawn; 0x627930 copies a one-set patch's set and blends the
  others first. VERIFIED (0x627930-0x6279a2).
- No corner kept: set 1 (set 0 under the floor) at weight 1 under the
  sun; the last set under no light when there are not that many sets.
  Under mode 1 (entities, 0x62ee1b) with `r_showMissingLightGrid`
  (`[0xd569734]`, stored at 0x62abba) on, a point under the floor takes
  the last set under no light. VERIFIED (0x628aa5-0x628b6d). Static models
  pass mode 0 (0x62f06a). VERIFIED. No stock static model's lighting
  origin falls back to the missing colour. VERIFIED (census).

vcod: `vcod_cod4::lightgrid` (`LightGrid::lighting_at`), mode 0, dvar off.
0x6288a0 is not ported: a corner on no light or 255 always counts against
the light. `render_pins`' `the_light_grid_lookup_holds_its_bits` pins the
outputs at every static model, spawn and a lattice on mp_crash and
mp_backlot.

### 3.2 The model lighting volume

The `mc_l_*` sets' lit techniques are `lp_*` (light probe). VERIFIED
(`code_post_gfx_mp`'s and mp_backlot's zones, `--example techset_shaders`,
`tools/re/d3d9dis.py`):

| Set, technique | Shaders |
|---|---|
| `mc_l_sm_r0c0` 8 | `lp_sun_tc0_dtex_sm3.hlsl`, `lp_sun_r0c0_sm3.hlsl` |
| 15 (static models, instanced) | `lp_i_sun_*` |
| `mc_ambient_t0c0` | `lp_amb_sun_*` |

- `modelLightingSampler` (s4) is a volume (`dcl_volume`). The pixel shader
  reads it at `baseLightingCoords + n * lightingLookupScale / max(|n.x|,
  |n.y|, |n.z|)`, `n` the normalized normal (normal mapped on `n0`), and
  lights the diffuse by `2 * texel.rgb + texel.a * saturate(dot(sunPosition,
  n)) * sunDiffuse`. The specular is the world's (9.6) with `texel.a` as
  visibility. `lp_amb_*` reads the texel at the base coords and adds
  `texel.a * sunDiffuse` without `N.L`. Colour, fog and detail map as the
  world's. VERIFIED (bytecode of `lp_sun_r0c0_sm3`,
  `lp_i_sun_r0c0d0n0s0_sm3`, `lp_i_amb_sun_t0c0_sm3`).
- The instanced vertex shader takes the base coords from a vertex stream
  times 1/256, the plain one from the `baseLightingCoords` constant (c8).
  VERIFIED (bytecode).
- `lightingLookupScale` is (1.5 / 256, 1.5 * `invImageHeight`, 0.375, 0):
  1.7 stores 0.005859375 (0x70b428), the image height's inverse
  (0xd573a00) times the double 1.5 (0x70ada0), 0.375 (0x70b424) and 0.
  VERIFIED (0x5f9ca3-0x5f9cc7).
- The volume is 256 texels wide and four deep. Entry `i`'s 4 x 4 x 4 block
  sits at x `4 (i & 63)`, y `4 (i >> 6)`; `baseLightingCoords` is its
  centre, `((4 (i & 63) + 2) / 256, (4 (i >> 6) + 2) / height, 0.5)`, so
  the lookup reaches the centres of the block's outer texels. INFERRED
  (`R_SetModelLightingCoords`, `R_InitModelLightingImage`;
  `R_SetModelLightingLookupScale`'s scale matches the 1.7 store above).
- 1.7 makes the image at 0x62f6dd: `IDirect3DDevice9::CreateVolumeTexture`
  (vtable + 0x60), width 0x100, height the image height (0xd573a10),
  depth 4, one level, usage 0, format 0x15 (`D3DFMT_A8R8G8B8`), default
  pool; a second in the system pool follows at 0x62f797. VERIFIED. That
  the second is `r_altModelLightingUpdate`'s staging copy is INFERRED.
- The image height is set at 0x62f3f7, its inverse stored at 0x62f42a:
  the entry count `maxClientViews << 10` (0xcc9d110 shifted at 0x62f379)
  rounded up past 0x800 static model entries to a power of two, four
  texel rows to 64 entries. VERIFIED (the stores). The function is
  `R_InitModelLightingGlobals` (0x62f370). INFERRED.
- `R_SetModelLightingCoords` (0x62eb30) takes handle `h`, entry `h - 1`,
  and writes x `(4 ((h - 1) & 63) + 2.0) / 256` (2.0 at 0x70ae50, 1/256 at
  0x70b1f0), y `(((h - 1) >> 4) & ~3) + 2.0` times the inverse height, z
  0.5 (0x6be648). VERIFIED. Static models take entries from 0 and scene
  models theirs past the static ones (`xmodel.baseIndex`), in one image.
  INFERRED.
- 0x626e10 writes a block's 64 texels as dwords: alpha the patch's
  primary weight, then the colour's red, green, blue; four texels a row,
  rows stepped by `[0xd552400]`, slices by `[0xd5523fc]` (0x626fea,
  0x6271b5, 0x62736b). Replayed with those as the row pitch and the slice
  pitch less three rows, texel `x + 4 y + 16 z` holds the colour
  `lightgrid::BLOCK_COLORS` names: the 56 on the faces, the eight inner
  texels repeating face texels. VERIFIED (the stores, 0x626e10-0x6275a0);
  the two pitches INFERRED.
- A ground-lit static model fills all 64 texels with its
  `groundLighting`. A static model is looked up at its
  `GfxStaticModelInst` bounds' centre. INFERRED
  (`R_SetModelGroundLighting`, `R_SetStaticModelLighting`).

mp_creek's 22311 models stand 1396 texels, inside the 3D limit of 2048.
Entities have their own volume (3.3).

### 3.3 Entities and the view model

- The weapons' and hands' `mc_l_sm_r0c0n0s0` in `common_mp` draws its lit
  view through technique 8 (`lp_sun_s_tc0n0_dtex_sm3.hlsl`,
  `lp_sun_r0c0n0s0_sm3.hlsl`, the static models' plain pixel shader,
  3.2). Technique 9 is the sun shadow map's `lp_sm_sun_*`, 10 to 13 the
  spot and omni lights' `lp_*spot*` and `lp_*omni*`. VERIFIED (`--example
  techset_shaders common_mp mc_l_sm_r0c0n0s0`).
- Every scene model takes a volume block each frame. `R_AllocModelLighting`
  keeps a model's block while its lighting origin is unchanged; else it
  picks a free one, the model's reflection probe
  (`R_CalcReflectionProbeIndex`: the nearest of its cell's probes) and its
  non-sun primary light (`R_GetNonSunPrimaryLightForBox`), and fills it
  through `R_CalcModelLighting` (0x628990) in mode 1. INFERRED
  (`R_AllocModelLighting_Box`, `R_AllocModelLighting`).
- Mode 1 differs from mode 0 only under `r_showMissingLightGrid` (no
  corner found, or under the floor, gives the missing colour). VERIFIED
  (3.1). 1.7 registers `r_showMissingLightGrid` (name at 0x7054a0) off and
  cheat protected: value byte 0 at 0x62ab81, flags 0x80 at 0x62aba2.
  VERIFIED. So an entity's lookup reads as a static model's.
- Lighting origins 1.7's cgame hands `R_AddDObjToScene` (0x5f7b60), the
  drawn origin raised by a double:

  | Entity | Raise | Where | Label |
  |---|---|---|---|
  | player | 12 with `eFlags` 8 (prone), 20 with 4 (crouched), else 32; render flags 4 | 0x445441-0x445468 (doubles 0x70b238, 0x70b378, 0x70b120) | VERIFIED |
  | corpse | the same three; render flags 0 | 0x4455fa-0x44560f | VERIFIED |
  | `CG_General` (0x43287b), `CG_ScriptMover` (0x43376b) | 4, through `CG_LockLightingOrigin` | see below | VERIFIED (the calls); which function is which INFERRED |
  | item | 4 | 0x432950 | VERIFIED (constant); kind INFERRED |
  | missile | 4 | 0x432f77, double 0x70b340 | VERIFIED (constant); kind INFERRED |
  | turret | 32, render flags 4, after the `viewlocked_entNum` test at 0x432e3d | 0x432e63 | VERIFIED (constant); kind INFERRED |
  | vehicle | 32 | 0x44f857 | VERIFIED (constant); kind INFERRED |

  `CG_LockLightingOrigin` (0x432780) with `eFlags` 0x400 copies the
  entity's latched origin out, then falls through to clear the latch and
  hand out the origin plus 4 in every case (0x4327ea-0x432810). VERIFIED.
- The view weapon: the playerstate's origin, z raised by the float at
  playerstate + 0x118, then `AddLeanToPosition` (0x5728c0) with the yaw at
  + 0x10c, the lean at + 0x5c, 16 (0x6be660) and 20 (0x6df498); entity
  0x3ff, render flags 3 (0x456dd7-0x456e3c). VERIFIED. That + 0x118 is
  `viewHeightCurrent` and + 0x5c `leanf` is INFERRED (`CG_AddViewWeapon`).

1.7's limit is 1024 entries for one view (3.2). vcod's entity volume goes past
it on purpose, 8192 blocks: mp_shipment has 1901 dynents (cod4-client-perf.md
41), and an entity past the last block would read another one's light. Trap: a
CoD4 model material that is not told by its compiled `Cod4Lit` takes CoD2's
path and draws unlit. A player on any stock spawn point is never lit by the
missing colour. VERIFIED (census).

#### 3.3.1 The sniper's ghillie, measured

A report had the woodland sniper's ghillie drawing far brighter than
retail's. What the assets and a live frame show:

- mp_overgrown's `body_mp_usmc_woodland_sniper` draws
  `mc/mtl_usmc_woodland_body_mp` (`,mc_l_sm_r0c0n0s0`, envMapParms `(0.4,
  12, 3, 0.625)`) under `mc/mtl_ghillie_mesh_mp` (`mc_l_sm_t0c0n0s0`,
  alpha test `GE128`, cull none, `(0, 2, 0.05, 0.625)`), as does the head
  `head_mp_usmc_ghillie`'s hood. `mc/mtl_ghillie` (`(0.4, 2.8, 0.05,
  0.625)`) is the view hands'. VERIFIED (the zone's material records).
- Every vertex of the woodland and opforce player bodies and heads,
  ghillie meshes included, is white with alpha 255, but for a few greyed
  accessory vertices. VERIFIED (the zone's `GfxPackedVertex` colours).
- `ghillie_mesh_mp_col` (DXT5, 1024 x 512): 48% of its texels pass the
  alpha test, their RGB mean (0.376, 0.354, 0.265), luma p10 0.246 and
  p90 0.421; the iwi's own levels keep that mean. The body under it,
  `usmc_body_woodland_mp_col` (DXT1, 2048 square), means (0.258, 0.236,
  0.191). The mesh's specular map's RGB mean is 0.08, its alpha (gloss)
  0.953; its normal map's alpha and green centre on 0.5 as
  `usmc_body_mp_nml`'s do. VERIFIED (the iwds).
- `lp_sun_t0c0n0s0_sm3` and `lp_sm_sun` technique 9 of
  `mc_l_sm_t0c0n0s0` read as 3.2 and 3.6 say, the colour alpha below 0.5
  zeroing the normal, specular and envMapParms of the fragment the test
  then drops. VERIFIED (bytecode, mp_creek's zone). `cod4_model` runs the
  same terms.
- Live (vcod-server war, a client joined as a sniper drawn in third
  person, RADV Renoir, Mesa 26.3.1), one shader term at a time on the
  sunlit hood, mean framebuffer bytes after the film: block ambient 45,
  sun 58, specular 13, full 117; the reflection probe's part 1 or less on
  a shaded ghillie, whose ambient carries 45 of 52. The film (11.3, the
  set's contrast 1.4, desaturation 0.387, light tint (1.35, 1.43, 1.55))
  takes 0.25 to 72 and 0.5 to 183, as its arithmetic gives. VERIFIED (our
  runs).

So the hood's brightness is its colour (about 1.45 times a woodland body's)
lit by the sun and the 2x block, then the film's light tint, which lifts
the upper half of the range the most; the specular and the probe add
little. The arithmetic is the HLSL's. The input was not: vcod's
`sunDiffuse` was the comworld primary light's colour, 1.23 to 1.39 times
on mp_overgrown what retail sets, `GfxWorld::sunLight`'s (9.6.1). The sun
term, half the hood's sunlit bytes, shrank by that much, and the film
then widened the gap. INFERRED.

With `sunDiffuse` from `GfxWorld::sunLight`, the same war session at
`setviewpos -1000 -3230 -40`, `cg_thirdPersonAngle` 200 and range 70,
two frames whose only difference is the sun colour: the sunlit body's
changed pixels mean 120.3 bytes before and 102.4 after (p95 221 and
182), the hood's 110.7 and 95.5, the whole frame's 97.4 and 83.8. Shaded
pixels do not move. VERIFIED (our runs, RADV Renoir, Mesa 26.3.1).

### 3.4 Flags: `mc_l_*_flag_*`

- The flag sets (`mc_l_sm_flag_t0c0`, `_t0c0s0`, `_t0c0n0`, `_t0c0n0s0`
  and their `hsm` twins) live in `common_mp`; a map zone carries name
  stubs (mp_bloc, mp_citystreets). Lit techniques are `lp_flag_*`:
  technique 8 of `mc_l_sm_flag_t0c0n0s0` is
  `lp_flag_sun_s_tc0n0_dtex_sm3.hlsl` and `lp_flag_sun_t0c0n0s0_sm3.hlsl`,
  10 to 13 the spot and omni ones, 4 `vertcol_simple_fog_flag_dtex`.
  VERIFIED (`--example techset_shaders common_mp mc_l_sm_flag_t0c0n0s0`).
  The waves' constants (`def c12`..`c19`) are the same bytes in techniques
  7, 8, 10 and 12. VERIFIED (bytecode).
- The vertex shader, with `f = (1 - u, 1 - v)` and `t` gameTime.w. VERIFIED
  (bytecode of `lp_flag_sun_s_tc0n0_dtex_sm3`, `mc_l_sm_flag_t0c0`'s
  technique 8 vertex shader):
  - Three phases `f . (3.6230519, 0.25334847) + 5.6548667 t`, `f .
    (8.250306, -1.4547516) + 9.424778 t`, `f . (19.577713, 5.2458324) +
    7.5398226 t`, each wrapped by `frc(p / 2pi + 0.5) * 2pi - pi` before
    `sincos`.
  - The vertex moves along its normal by `a (7.5 sin p0 + 3 sin p1 + 1.7
    sin p2)`, `a` the vertex colour's alpha.
  - The normal tilts to `N + 0.025 a (27.172890 cos p0 + 24.750919 cos p1
    + 33.282112 cos p2) T + 0.025 a (1.9001135 cos p0 - 4.3642545 cos p1 +
    8.917915 cos p2) B`, `B` the packed frame's `cross(N, T)` times the
    binormal sign (position w). The binormal handed on is `cross(tilted N,
    T)` times the sign; the tangent is unchanged.
  - The colour handed on is the vertex's RGB with alpha 1.
- Read as waves the constants are CoD2's (`lib/flag.hlsl`,
  cod2-materials.md 9.7): scales 1.73, 0.75, 0.31 at 4, -10 and 15
  degrees, speeds 0.9, 1.5, 1.2, amplitudes 1.5, 0.6, 0.34 times 5. Each
  slope constant is 5 times the amplitude times the wave's rate along u or
  v, scaled by 0.025 where CoD2 takes the `atan` of amplitude times rate
  over 2pi. INFERRED (arithmetic on the constants).
- The pixel shader is the plain set's (3.2) except the sun's diffuse,
  `texel.a * |dot(sunPosition, n)| * sunDiffuse`: both faces lit, the
  specular unchanged. VERIFIED (bytecode of `lp_flag_sun_t0c0n0s0_sm3`,
  `mc_l_sm_flag_t0c0`'s `lp_flag_sun_t0c0_sm3`).
- gameTime is `(sin 2pi frac t, cos 2pi frac t, frac t, t)`, `t` the
  scene's time in seconds. INFERRED (`R_SetGameTime`).

### 3.5 Spot and omni primary lights

- `R_AllocModelLighting` (0x62eca0) takes a block, calls
  `R_CalcReflectionProbeIndex` (0x62ee03), then its callback for the
  model's non-sun primary light (0x62ee14), and hands that light to
  `R_CalcModelLighting` (0x628990, with the grid at `GfxWorld` + 0x110),
  whose return it stores as the lighting info's primary light (0x62ee34).
  The box callback (0x62ee70) calls 0x5fc5c0 with the mid point and half
  size `R_AllocModelLighting_Box` (0x62eeb0) makes: `(mins + maxs) * 0.5`
  (double at 0x70ace8) and `mid - mins`. VERIFIED. That the box is the
  scene entity's cull bounds is INFERRED
  (`R_AddAllSceneEntSurfacesCamera`).
- 0x5fc5c0 (`R_GetNonSunPrimaryLightForBox`) walks the lights from
  `sunPrimaryLightIndex + 1` (`GfxWorld` + 0xd8) below
  `primaryLightCount` (+ 0xdc), `ComPrimaryLight`s 0x44 apart from
  `[0x1435cc4]`, and returns the first not culled, or 0. A spot (type 2)
  with `cosHalfFovExpanded` (+ 0x34) at or above 0 takes 0x562fd0
  (origin + 0x1c, dir + 0x10, radius + 0x28, the expanded cosine); any
  other the sphere test 0x562ea0 (origin, radius). Then 0x5fb780 with the
  light's `GfxLightRegion` (`GfxWorld` + 0x240, 8 bytes a light). VERIFIED
  (0x5fc5c0-0x5fc6a7).
- 0x562ea0 culls when the squared sum of `max(|mid - origin| - half, 0)`
  per axis exceeds `radius^2`. VERIFIED. 0x562fd0 runs the same test, then
  takes the box corner `delta - half * sign(dir)` (`delta` the mid point
  less the origin; sign 1 at or above 0, -1 from 0x70ad40 below) and culls
  when its dot with `dir` is at or above 0. VERIFIED (0x562fd0-0x5631af).
- Past that, the perpendicular to the cone through that corner and the
  separating axis `dir + cos / sqrt(perp^2 sin^2) perp`: kept when
  `dist^2 sin^2 >= perp^2 cos^2`, else culled when the box lies wholly
  past that axis. INFERRED (the cone cull; the 1.7 bytes past 0x5631b7
  follow the same order). `dir` points back at the light, so the corner's
  test culls a box behind the spot. INFERRED (read off the test).
- 0x5fb780: a region of no hulls culls nothing; else the box (mid point
  less the light's origin) is culled when every hull culls it (0x5fb490 on
  each, 0x50 apart). VERIFIED. 0x5fb490 culls when the box's centre on any
  of the k-DOP's nine axes (x, y, z, x + y, x - y, x + z, x - z, y + z,
  y - z) is at least the hull's half size plus the box's own away from the
  hull's mid point. The first seven axes VERIFIED (0x5fb490-0x5fb65e). The
  last two and the hull's extra axes (each a direction, mid point and half
  size, 0x14) INFERRED (`R_CullBoxFromLightRegionHull`).
- A static model draws by its stored `primaryLightIndex` (0x45), its
  lookup's return dropped. INFERRED (`R_AddStaticModelsCamera`,
  `R_SetStaticModelLighting`).
- The light's constants (`R_SetLightProperties`, 0x649200, a `GfxLight`).
  VERIFIED (0x649215-0x6493b5):

  | Constant | Value |
  |---|---|
  | `lightPosition` | origin less the eye offset, w `1 / radius` |
  | `lightDiffuse`, `lightSpecular` | colour times `r_diffuseColorScale` (`[0xd569660]`), `r_specularColorScale` (`[0xd5695c0]`) |
  | `lightSpotDir` | dir, w 0 |
  | `lightSpotFactors` (spot) | `1 / (cosInner - cosOuter)`, `-cosOuter` times that, the exponent as an integer, the shadow fade |

  `r_diffuseColorScale` (name at 0x7051d0) registers 1, as
  `r_specularColorScale` does: the 1.0 stored ahead of the call at
  0x62a953. INFERRED (instruction order). The `GfxLight` is the
  `ComPrimaryLight`'s fields at the same offsets (cosines at 0x2c and
  0x30), but the exponent, a byte at 2, becomes the dword at 0x34 that
  0x64938c loads. VERIFIED (the instructions, 0x602cf0-0x602d4f; 3.5.2).
- `lp_omni_r0c0n0s0_sm3` (technique 12 of `mc_l_sm_r0c0n0s0`) and
  `lp_spot_r0c0n0s0_sm3` (10). VERIFIED (bytecode, `common_mp`):
  - `L` is the unit vector from the surface to `lightPosition`.
  - The colour is `attenuationSampler` at `saturate(distance *
    lightPosition.w)` on both coordinates; for a spot times `pow(s,
    factors.z)` with `s = saturate(L . spotDir * factors.x + factors.y)`,
    0 where `s` is at or below 0; all times the block's alpha.
  - Diffuse `2 * texel.rgb + colour * saturate(L . n) * lightDiffuse`; the
    specular the sun's with `L` and `lightSpecular` in its place. No sun.
  - Techniques 11 and 13 add the spot's shadow map. VERIFIED (shader
    names).
- The world sets' `lm_omni_r0c0_sm3` (technique 12 of `wc_l_sm_r0c0`) and
  `lm_spot_r0c0_sm3` (10) light as the model ones but add to the
  secondary's light (9.2): colour by attenuation times the primary
  lightmap's red, the spot's cone, `saturate(L . n)` and `lightDiffuse`;
  no sun. The attenuation is `lightmapSamplerSecondary` at
  `saturate(distance * lightPosition.w) * lightFalloffPlacement.xy +
  lightFalloffPlacement.zw`. VERIFIED (bytecode). The placement is (def
  image width / 512, 0, its `lmapLookupStart` / 512, 0), the def's row
  copied into the secondary. INFERRED (`R_SetShadowableLight`). Technique
  7 (`lm_r0c0_sm3`, `lp_t0c0n0_sm3`) reads no primary lightmap and no
  sun: the secondary's light, or twice the model block's colour, alone.
  VERIFIED (bytecode).
- A surface's technique follows its `primaryLightIndex`'s light type:
  index 0 (no light) technique 7, the sun 8 (9 with its shadow map), a
  spot 10, an omni 12. INFERRED (`R_UpdateDrawMethod`, `litTechType`).
  Lit world surfaces by stored index, VERIFIED
  (`sunshadow_census`'s `check_primary_lights`):

  | Map | Index 0 | Sun | Spot | Omni |
  |---|---|---|---|---|
  | mp_crash | 3183 | 1893 | 57 | 0 |
  | mp_carentan | 10790 | 3625 | 755 | 362 |
  | mp_bog, mp_killhouse and eight others | | | none past the sun | |

  525 of mp_crash's static models store index 0. VERIFIED.
- Every stock light def's attenuation image is 32 x 1 (`falloff_linear`,
  `falloff_quadratic`, `falloff_none`), sampler byte 98. VERIFIED
  (`lightgrid_census`'s walk). Every stock spot or omni light names one.
  VERIFIED (`lightgrid_census`). mp_carentan has 48 spot or omni lights;
  1774 of its 5092 static models store one, and a light their lookup
  takes reaches 40 of its 95 spawn points' boxes. VERIFIED (census).

vcod:

- `vcod_cod4::primarylight::PrimaryLights::for_box` is the choice over
  `Map::light_regions` (the walk keeps the hulls).
  `mapworld::entity_lighter` takes the instances' posed box (each lighting
  origin's union of `posed_box`; the view weapon's box is its lighting
  origin). `mapworld::model_lights` builds each light's constants with the
  def image's first row (`cod4_fly::attenuation_row`), read as the 1-high
  image's linear filter, clamped; the sampler state is not read.
- An entity's set carries the light (`entity_light::pack_cod4`) for
  `cod2_model.wgsl`'s `cod4_model`. A static model batch splits by primary
  light (`MapWorld::soup_lights`, `mesh::Batch::light`); its group's `Sun`
  uniform carries the light for `fs_cod4_model`.
- A world surface keeps its own index (`MapWorld::soup_lights`): its page
  group's `Sun` carries its spot or omni light, the sun, or no light
  (`SunUniform::none`), and `cod4_lit` draws technique 12, 10, 8 or 7 by
  it. A static model on index 0 draws 7 too.
- The world sets' falloff is read off the def's row as the models' is.
  Every stock lightmap page's secondary holds each light def's row in its
  first row from `lmapLookupStart`, laid out as
  `R_CopyLightDefAttenuationImage` copies it for the page's width (a
  1024-wide page, mp_carentan's first, takes each pair lerped at a quarter
  and three quarters); the lookup through the page's sampler reads within
  1.5 / 255 of the def's row through a linear clamped filter. VERIFIED
  (`sunshadow_census`'s `check_falloff`, 22
  rows). That the lightmap samplers are state 0x62, linear and clamped, is
  INFERRED (`R_DrawBspDrawSurfsLit`).
- Not ported: `lp_flag_spot_*`'s face (taken as the sun's `|N.L|`). Spot
  shadow maps (11, 13): below.

Gates: `cod4_spot_and_omni_light_a_sphere_as_the_hlsl_does`,
`cod4_model_shades_its_volume_block_as_the_hlsl_does`,
`cod4_world_surface_takes_its_primary_light_as_the_hlsl_does` (lavapipe),
`primarylight`'s unit tests, `lightgrid_census`.

#### 3.5.1 The spot's shadow map (techniques 11 and 13)

- The bools and the floats register through `Dvar_RegisterBool`'s call
  (0x56c350); a float's value, minimum and maximum are the constants
  loaded ahead of it. VERIFIED (the disassembly, the constants):

  | Dvar | Name at | Registered at | Default, range | Flags |
  |---|---|---|---|---|
  | `r_spotLightShadows` | 0x705d00 | 0x62b4bb | bool, `ebx` | 0x80 |
  | `r_spotLightSModelShadows` ("Enable static model shadows for spot lights.") | 0x705d44 | 0x62b501 | bool, `ebx` | 0x80 |
  | `r_spotLightEntityShadows` | 0x705d88 | 0x62b547 | bool, `ebx` | 0x80 |
  | `sm_spotEnable` ("Enable spot shadow mapping from script") | 0x70692c | 0x62c11d | bool, `ebx` | 0x1080 |
  | `sm_spotShadowFadeTime` | 0x7069cc | 0x62c1b8 | 1 in 0.01..5 (0x6df494, 0x6cf674) | |
  | `sm_lightScore_eyeProjectDist` | 0x706a50 | 0x62c216 | 64 in 0..1024 (0x70b128, 0x70ba70) | |
  | `sm_lightScore_spotProjectFrac` | 0x706af8 | 0x62c270 | 0.125 in 0..1 (0x700be8) | |
  | `sm_polygonOffsetScale` | 0x706b30 | 0x62c2ce | 2 in 0..8 (0x700c0c, 0x6c6300) | |
  | `sm_polygonOffsetBias` | 0x706b60 | 0x62c32c | 0.5 in 0..32 (0x6be648, 0x6c62fc) | |
  | `sm_maxLights` | 0x706970 | 0x62c15a | stores 4 in its value slot, pushes 4 and 0, type 5 | |

  The bools share `ebx` as the default with `r_zFeather` and
  `r_distortion` (default 1), so their default 1 is INFERRED.
  `sm_maxLights`' default 4, range 0..4 and 5 as the int type are INFERRED
  (`dvarType_t`).
- `lm_sm_spot_r0c0_sm3` (technique 11 of `wc_l_sm_r0c0`, mp_crash): the
  vertex shader writes `shadowLookupMatrix` (c24..c27) times the world
  position. The pixel shader reads `shadowmapSamplerSpot` (s4) four times
  with `texldp` at that point moved by `+- spotShadowmapPixelAdjust.xy`
  and `.zw` times its w, compares each with the point's unprojected z (1
  at or above, else 0), averages the four, lerps from the primary
  lightmap's red to that average by `lightSpotFactors.w`, and multiplies
  the spot's colour by it; the rest is technique 10's. VERIFIED (bytecode,
  its arguments: code sampler 8 on s4, code constant 0x32 on c10,
  argument 0x4000054 on the matrix). `lp_sm_spot_t0c0n0s0_sm3` (technique
  11 of `mc_l_sm_t0c0n0s0`) does the same from the model block's alpha, on
  diffuse and specular. VERIFIED (bytecode).
- Each `ComPrimaryLight` carries a byte after its type, 0 or 1:
  mp_carentan 1 on 39 spots and 0 on one, mp_cargoship 0 on 3 of 13
  spots, mp_bloc on 1 of 14; every omni light 1. VERIFIED (`--example
  spot_lights`). That it is `canUseShadowMap`, which a spot must hold to
  be a candidate, is INFERRED (`ComPrimaryLight`,
  `R_AddPotentiallyShadowedLight`). That the shadowed light view takes a
  spot's cone, so vcod shadows no omni light, is INFERRED.
- The comparison takes the lookup's z unprojected, so the map holds clip
  z (world units up to the far plane), not z over w, and the polygon
  offset's `(bias / 4, scale)` (`R_DrawSpotShadowMapArray`) is in those
  units. INFERRED (read off the test).
- Retail's choice of shadowed spots per frame, out of the lights some
  visible surface stores. INFERRED (`R_ChooseShadowedLights`,
  `R_ShadowedSpotLightScore`, `R_FadeOutShadowHistoryEntries`,
  `R_AddShadowedLightToShadowHistory`, `R_AddSpotShadowsForLight`,
  `R_SetViewParmsForLight`, `R_GetSpotShadowLookupMatrix`):
  - Score: radius times the colour's intensity (0.2989, 0.587, 0.114) over
    one plus the distance from a point `sm_lightScore_eyeProjectDist`
    ahead of the eye to one `sm_lightScore_spotProjectFrac` of the radius
    down the beam. The best `sm_maxLights` are kept.
  - History, each frame: an entry whose light no visible surface stores
    goes at once. One still stored starts fading out (down `dt /
    sm_spotShadowFadeTime` a frame from the next, gone under 0.01) unless
    it is a candidate again, where it fades in (capped at 1). A candidate
    not held joins while fewer than `sm_maxLights` are held, at the
    frame's step when its light was stored last frame, else at 1. A frame
    at last frame's time moves nothing (0x5fbc81..0x5fbc8a). `dt` is unsigned
    ms (2^32 is added to a negative one at 0x5fbd00), so a clock set back, as
    after a load, ends every fade at once. VERIFIED (the instructions).
  - Each held entry takes a tile in order, its fade `lightSpotFactors.w`.
    A spot draws into a 512 tile of a 512 x 2048 map (pixel adjust
    (1/2048, 1/4096, 1/1024, -1/8192)) from its origin down the beam, near
    plane 1, far its radius, the outer cone's tangent both ways. The
    lookup is the light's view projection with x onto 0..1 and y onto its
    tile. `R_GetAllowShadowMaps` gates all of it.
- The light's view (0x639cb0): forward is the light's `dir` negated, up the
  world axis along which forward's component is smallest (x before y before
  z when equal) made square to it (0x55fed0), left up cross forward; near is
  1, the tangent `sqrt(1 - c * c) / c` of `cosHalfFovOuter` (+ 0x2c). The
  view matrix (0x561470) takes left negated as its x. The lookup (0x639df0)
  is x and y onto 0..1 of the tile with no part of a texel added. VERIFIED
  (the disassembly). The axes show in the picture: a D3D9 map is drawn half
  a texel off its lookup, along the map's own axes. With u mirrored the
  shadows on the landing of `bloc_stairs` (3.6.2) lay one texel off.
  VERIFIED (retail's shot).

vcod: `crate::cod4_spotshadow` keeps retail's history (`History`).

- The used lights are the primary lights of the frame's visible world and
  static model batches (`mesh::Batch::light`; entities do not mark
  theirs); candidates are their `canUseShadowMap` spots, best scored
  first, up to `sm_maxLights`.
- `SunShadowPass::encode_spot` draws, from each held light, the casters the
  map lists for it (3.6.1; world surfaces; static models under
  `r_spotLightSModelShadows`, alpha-tested ones cut) and, under `r_spotLightEntityShadows`, the
  entities into its 512 tile of the column right of the sun's partitions
  in their atlas (the world pipeline has no sampled texture slot left for
  a map of its own), storing clip z over the far plane. Lookups and taps
  run in retail's 512 x 2048 map coordinates, each tap's texels kept to its
  tile.
- `cod4_spot_shadow` (`cod4_sunshadow_recv.wgsl`) takes technique 11 in
  `cod4_lit` and `fs_cod4_model` and 13 in `cod4_model` for an `sm` set
  whose spot holds a tile. The maps run only under `sm_enable`,
  `r_spotLightShadows` and `sm_spotEnable`.
- A tile's static casters draw into a depth cache of its own, redrawn when
  its light, the casters, `r_spotLightSModelShadows` or the polygon offset
  change; each frame copies it into the atlas and draws over it the
  entities its light's frustum reaches (cod4-client-perf.md 9).
- `--example spot_lights` lists each map's spots and the surfaces that
  store them. A change of held lights logs `cod4 spot shadow: lights [..]`
  at debug.
- Cost, VERIFIED (our runs): `tools/cod4_perf.sh` on mp_carentan's dm (40
  s, lavapipe, 1280x772, 4x MSAA, `sm_enable 1` set in game) read the sun
  and spot passes at 64.6 GPU ms with `sm_spotEnable` 1 and 60.7 with 0,
  about 4 ms for the spot's tile. With the history, `sm_maxLights` 4 read
  61.1 (up to four tiles held, `[15, 23, 35, 4]` among them) and 1 read
  57.1; the views followed a bot, so they differ. Not measured on a real
  GPU.

#### 3.5.2 Where a spot's or omni's colour comes from

`R_SetLightProperties` (0x649200) reads its colour from the comworld's
`ComPrimaryLight`. Only the sun's slot is replaced by `GfxWorld::sunLight`
(9.6.1).

- 0x602cd0 fills a `GfxLight` array, 0x40 a light, for each index below
  `primaryLightCount` (`GfxWorld` + 0xdc). It copies the `ComPrimaryLight`
  (0x44 apart from `[0x1435cc4]`): the type and the byte after it, the
  colour (+ 4), dir (+ 0x10), origin (+ 0x1c), radius (+ 0x28) and the
  two cosines (+ 0x2c, + 0x30), all at the same offsets. The exponent
  byte at + 2 goes zero-extended to + 0x34. The def at + 0x40 goes
  through 0x634c20 or 0x634b10 to + 0x3c. Past the loop it copies 0x10
  dwords from `[GfxWorld + 0xc8]` over the slot `[GfxWorld + 0xd8]` when
  that index is not 0. VERIFIED (the instructions, 0x602cd0-0x602db9).
- The array is the cgame refdef's at 0x7976c0, + 0xc0 from the refdef at
  0x797600: 0x440337 and 0x44b3f0 pass it to 0x602cd0. 0x42f868 hands
  0x797600 to 0x5faf00 (the jump at 0x42f8cc). 0x5faa20 stores the
  refdef + 0xc0 at the view's + 0x9c (0x5fabbc-0x5fabc3). 0x5f9c24-0x5f9c3c
  copies `primaryLightCount * 0x40` bytes from that pointer into the
  frontend data at + 0x13ac. 0x6493d0 hands the slot `+ 0x13ac + index *
  0x40` to 0x649200 (0x649407, 0x649516), which reads the colour at + 4.
  VERIFIED (the instructions). That 0x602cd0 runs once at the level's
  start is INFERRED (its two callers set up the level's cgame state).
- A light entity overrides its slot. 0x4346c0 writes the slot at
  `0x7976c0 + [cent + 0x154] * 0x40`. Its colour is two sets of three
  colour bytes (+ 0xb0, + 0x120) times 1/255 (the double at 0x70aea0)
  times their intensity (+ 0xb4, + 0x124), lerped by the float at
  0x794458 (0x4346c0-0x434811). VERIFIED (the instructions). That these
  are the previous and next entity states and the lerp is the frame's
  interpolation is INFERRED (`CG_PrimaryLight`).
- The server seeds those bytes from the same comworld colour. 0x4c0c30
  looks up the spawn key `pl#` (string at 0x6d8db4, default `0` at
  0x6d0f4c) and takes that `ComPrimaryLight`. 0x5626d0 divides its
  colour by its largest channel and returns that channel, stored as the
  intensity at + 0x58. 0x4c0ad0 stores each normalized channel as the
  `fistp` of `c * 255 + 2^-30` (0x70aee0, 0x70b088), clamped to 0..255, at
  + 0x54. VERIFIED (the instructions, 0x4c0c69-0x4c0ca4, 0x5626d0-0x562738,
  0x4c0ad0-0x4c0b73). An entity without `pl#` is freed (0x4c0c64).
  INFERRED (the jump to 0x4e3a50).
- Stock light entities with `pl#`: mp_cargoship's three
  `lights_hallway_lower` (pl# 3, 4, 5) and mp_broadcast's
  `interactive_tv_light` (pl# 18). No other stock map has one, and no
  stock gsc in the map zones or `common_mp` sets a light's colour or
  intensity. VERIFIED (the zones' entity strings and rawfiles, 20 maps).
  The quantized colour equals the comworld colour except mp_broadcast's
  light 18, green 1.3824 against 1.3835. VERIFIED (our arithmetic on
  the zones' values).

vcod: `mapworld::model_lights` takes each spot's and omni's colour from
`Map::primary_lights`, as 0x602cd0 does. The server spawns each light
entity as `SP_light` does (3.5.2.1, `game/cod4/light.rs`), and the client
rewrites the slot each frame as 0x4346c0 does (3.5.2.2,
`light_entity::client_slot`), so mp_broadcast's light 18 draws the
quantized green.

##### 3.5.2.1 The server's light entity (`SP_light`)

The dedicated server's spawn and wire, read in `cod4_lnxded` (code
addresses also hold for `cod4_lnxded-bin`; data addresses do not).

- The spawn table row at 0x821fa80 pairs the classname `light` (0x822a743)
  with 0x80b88da. VERIFIED (the table's words).
- 0x80b88da reads `G_SpawnInt` (0x80c84d4) of `pl#` (0x821b07b, default
  `0` at 0x82155c1). With no key it frees the entity (the call to
  0x80cc040). The light is `[0x88a5248] + n * 0x44`, with no bound check
  on `n`. The entity's `s.index` (+ 0x88) takes `n`'s low 16 bits.
  VERIFIED (the instructions, 0x80b88da-0x80b8930).
- 0x8193bcc divides the light's colour by its largest channel in x87
  extended precision and returns that channel. A black colour gives white
  and 0. The return goes to + 0x58 (`data[1]`, the intensity). VERIFIED
  (the instructions).
- Each normalized channel goes to + 0x54..0x56 as `clamp(floor(c * 255 +
  0.5), 0, 255)`: 255.0f at 0x820a324, 0.5f at 0x8209628, `frndint`
  under a round-down control word, then `fistp`. The light's exponent byte
  (+ 2) then overwrites + 0x57. VERIFIED (the instructions). The 1.7
  client's 0x4c0ad0 adds 2^-30 instead (3.5.2); over the stock lights
  both give the same bytes. VERIFIED (the capture below).
- `data[2..5]` (+ 0x5c, + 0x60, + 0x64) take the light's radius and two
  cosines (+ 0x28, + 0x2c, + 0x30). VERIFIED (the instructions).
- The angles are `vectoangles` (0x8191a72) of the negated direction, set
  through 0x80ca276; the origin is the light's (+ 0x1c), set through
  0x80ca218. Neither snaps. `r.mins` (+ 0x108) is `-radius` on each axis
  and `r.maxs` (+ 0x114) `radius`. VERIFIED (the instructions).
- The eType (+ 4) is 10, `ET_PRIMARY_LIGHT`, and the handler byte (+
  0x16e) 0x14. The entity links (0x817e3f0). VERIFIED (the instructions).
  Row 20 of the handler table at 0x826cee0 (0x28 bytes a row) sets only +
  4, 0x809ac0e, the same as rows 5 and 6. VERIFIED (the table's words).
- 1.7 MP has no light builtins. `setlightcolor`, `setlightintensity` and
  their siblings are strings in iw3sp.exe only, in neither `cod4_lnxded`
  nor iw3mp.exe. VERIFIED (the strings). The scriptent verbs (`moveto` at
  0x809b606 and the rest, `solid`, `notsolid`, `physicslaunch`) accept a
  light: their class test takes `script_brushmodel` (0x836f10e),
  `script_model` (0x836f110), `script_origin` (0x836f112) and `light`
  (0x836f0f2), and else raises 0x8216948, "entity %i is not a
  script_brushmodel, script_model, script_origin, or light", from 10 call
  sites. VERIFIED (the instructions and the string).
- The wire. Retail's handshakes on mp_cargoship and mp_broadcast
  (`crates/cod4/tests/fixtures/net/handshake-1.7-cargoship.txt`,
  `handshake-1.7-broadcast.txt`, the probe in
  `crates/cod4/tests/fixtures/gsc/primary_light/`) carry the lights as
  baselines: mp_cargoship's 134, 137 and 141 (pl# 3, 4, 5) and
  mp_broadcast's 173 (pl# 18), each with eType 10, the index, the seed
  words and the pose above. The origin goes out whole, `floor(x + 0.5)`
  (`MSG_WriteOriginFloat`, 0x813decc): light 134 at x -2382.5 reads
  -2382. VERIFIED (the captures and the probe's log).

vcod: `light_entity::LightState::spawn` builds the seed. `SpawnRules`
names `cod4::light::spawn` for the `light` classname, and
`Cod4Level::light_entities` writes the eType, index and seed onto the
host's entity. `crates/server/src/cod4/light_ab.rs` holds the baselines
against both captures.

##### 3.5.2.2 The client's override (0x4346c0)

- The eType dispatch at 0x435491 reads the next state's eType (`cent +
  0xd0`) and jumps through the table at 0x435590; case 10 (0x43554a) calls
  0x4346c0 with the centity. VERIFIED (the instructions and the table).
- The fields it reads: the current state's colour bytes at `cent + 0xb0`,
  intensity + 0xb4, radius + 0xb8, cosines + 0xbc and + 0xc0; the next
  state's at + 0x120, + 0x124, + 0x128, + 0x12c, + 0x130; the index at
  + 0x154, `pos` at + 0xd8 and `apos` at + 0xfc. VERIFIED (the
  instructions). That + 0x64 is the current `LerpEntityState` and + 0xcc
  the next `entityState_t` is INFERRED (the offsets line up with the
  wire's field table).
- The colour (3.5.2): each byte times the f32 of 1/255 (the double at
  0x70aea0, 0.003921568859368563), times its intensity, stored f32, then
  `cur + f * (next - cur)` with `f` the float at 0x794458, written to the
  slot's + 4..+ 0xc. VERIFIED (the instructions).
- The direction. When the comworld light's rotation limit (+ 0x38) is
  below 1, 0x40bd70 evaluates the next state's `apos` at the time at
  0x794460, and the direction is `-(cp cy, cp sy, -sp)` (`fsincos` of the
  angles times the float pi/180 at 0x70b2d0). When the limit is above -1
  (0x70ad40), 0x4345e0 holds it within the limit of the comworld
  direction: `dot = (y + x) + z` stored f32; at `limit <= dot` the
  direction stands; else `perp = base * -dot + dir`, `s = sqrtf((1 -
  l^2) / (1 - dot^2))` (0x401050) and `dir = base * l + perp * s`.
  VERIFIED (the instructions, 0x4346c0-0x434a40, 0x4345e0-0x4346bf).
- The origin. When the translation limit (+ 0x3c) is above 0, the origin
  is the next state's `pos` evaluated at the same time, and 0x434530
  holds it within the limit: `d = o - base`, `dist2 = (yy + xx) + zz`
  stored f32; at `f32(l^2) > dist2` the origin stands; else `s = l /
  sqrtf(dist2)` stored and `o = s * d + base`. VERIFIED (the
  instructions, 0x434530-0x4345df).
- Radius and cosines lerp as `(next - cur) * f + cur`; the exponent is
  `cur + _ftol2((next - cur) * f)` (0x68b360), truncated. VERIFIED (the
  instructions). Nothing restores the slot when the entity leaves the
  snapshot: it keeps the last frame's values until 0x602cd0 refills the
  array. INFERRED (no other writer to the slot was found).

vcod: `play::cod4::scene::light_slots` picks each light entity's two
states (its newer one alone when it is new or its teleport bit toggled)
and calls `light_entity::client_slot`. The renderer rewrites that light's
row and its entry in the CoD4 light set, so the world, the models and
the spot shadow read the same values (`Renderer::set_cod4_light_slots`).

### 3.6 The sun shadow map

How a lit set with `sm` in its name (`wc_l_sm_*`, `mc_l_sm_*`) draws the
sun's shadow while it is on: technique 9 (`lm_sm_sun_*_sm3.hlsl` for the
world, `lp_sm_sun_*_sm3.hlsl` for a model) over an atlas technique 3
(`build_shadowmap_color_*`) fills each frame. Shaders are mp_crash's
(`--example techset_shaders mp_crash wc_l_sm_r0c0` and `mc_l_sm_t0c0n0`,
`tools/re/d3d9dis.py`).

The receivers. VERIFIED (bytecode of `lm_sm_sun_tc0_sm3.hlsl`,
`lp_sm_sun_tc0n0_dtex_sm3.hlsl`; `def c5`, `c1.w`, `c6`, `c7`; `ifc_ge`
1, `ifc_lt` 0.75):

- The vertex shader writes `shadowLookupMatrix` (c24..c27) times the
  world position into texcoord `s` (four `dp4`s), so `s` is affine in the
  world position.
- The 4-tap test reads `shadowmapSamplerSun` with `texldl` at `s.xy` plus
  (-1/2048, 1/8192), (1/4096, 1/4096), (-1/4096, -1/4096), (1/2048,
  -1/8192); a tap is 1 where its red is at or past `s.z` (`cmp` on the
  difference); the four average (`dp4` with 0.25).
- `s.w` at or below 1 reads the near partition at `s.xy`; past 0.75 the
  far one is read too at `s.xy * shadowmapSwitchPartition.w +
  shadowmapSwitchPartition.xy`, blended toward the far by `4 s.w - 3`.
  Past 1 the far one alone at those coordinates, with the edge `max(|x -
  0.5| shadowmapScale.x, |y - 0.75| shadowmapScale.y)`: at or past 8 the
  baked visibility as is, else the far test blended into it by
  `saturate(edge - 7)`.
- The baked visibility is the primary lightmap's red on the world and the
  model block's alpha on a model. The world shader takes no sun where the
  primary reads 0 (`cmp` on `-abs(r1.x)`, then `ifc_ne`); the model shader
  has no such test. In the near partition the test replaces the baked
  visibility outright. The result scales the sun's `N.L` diffuse as the
  baked visibility does under technique 8.

The casters:

- `shadowmap_build.hlsl` writes the clip position and its z into a
  texcoord; `shadowmap_build_sm3.hlsl` stores `z + shadowmapPolygonOffset.x
  + shadowmapPolygonOffset.y (|ddx z| + |ddy z|)` into the colour target
  (`dsx`, `dsy`). The `atest` variants read the colour map first.
  VERIFIED (bytecode of `wc_l_sm_r0c0`'s technique 3).
- A material can cast when it has a technique 3 state entry; which of them
  the world and the static models do cast with: 3.6.1. Over the 21
  stock maps' world and static model materials those are the lit `r0` and
  `t0` sets except the flag ones, both `shadowcaster` sets and
  `mc_ambient_t0c0`. Every one draws both faces, alpha-tested at 128 when
  its set is a `t0` (or `mc_shadowcaster`, `mc_ambient_t0c0`), polygon
  offset field 0 or 1. VERIFIED (`crates/cod4/tests/sunshadow_census.rs`).
- `R_DrawSunShadowMap` gives partition `p` the viewport (0, 1024 p, 1024,
  1024): the atlas stacks near over far, 1024 x 2048. INFERRED.
- 0x65ad10 sets code constant 9 (`shadowmapPolygonOffset`) per partition
  to (`sm_polygonOffsetBias` (`[0xd569850]`) times 0.25 (double at
  0x70b058) times the partition's float at +0x5798,
  `sm_polygonOffsetScale` (`[0xd5695f0]`), 0, 0); on the other arm, when
  `[0xd5696c0]` reads 0 and `[0xcc9f470]` reads 3, to (bias times 4
  (0x70b340) times that float, 0, 0, 0). VERIFIED (0x65ad92-0x65ae0f).
  That the float is the partition's projection `m22` and the arm is
  `r_rendererInUse` 0 with the colour build technique is INFERRED
  (`R_DrawSunShadowMap`).

The dvars:

- `sm_sunSampleSizeNear` (name at 0x706b8c) registers 0.25 (0x70b2b4) in
  0.0625 (0x700be0) to 32 (0x6c62fc), handle `[0xd569738]`. VERIFIED (the
  float loads at 0x62c335-0x62c390).
- `sm_enable` (0x7068c0) registers the byte in `bl`, which `mov ebx, 1` at
  0x629df3 sets. INFERRED (register flow).
- `sm_polygonOffsetScale` (0x706b30) registers 2.0 (0x700c0c),
  `sm_polygonOffsetBias` (0x706b60) 0.5 (0x6be648). INFERRED (which load
  precedes which call).

Where the partitions go (`R_SetupSunShadowMaps`, 0x639900):

- It calls 0x63dc10 (`R_GetSunAxes`), 0x6386c0
  (`R_SetupSunShadowMapProjection`), per partition 0x638240 and 0x638040
  with the sample size times `[0xcc9f440]` between the two, then 0x6397a0
  (`R_GetSunShadowLookupMatrix`). VERIFIED (the calls in
  0x639900-0x639ac7).
- 0x63dc10: forward is the vector at front end data + 0x11e6e0 negated;
  the up seed is z, or x when forward's squared horizontal length is below
  0.1 (double at 0x70b040); right is up cross forward, normalized; up is
  forward cross right. VERIFIED (0x63dc10-0x63dcdb). That vector is the
  sun light's direction, toward the sun. INFERRED (`R_GetSunAxes`).
- 0x638240: `m00` and `m11` are 2 over the sample size times 1024
  (0x70b1e8; 2.0 at 0x70ae50), `m30` and `m31` the snapped view origin's
  clip position, `m22` 1 over (far - near + 2), `m32` -(near - 1) times
  that, `m33` 1. VERIFIED (0x638240-0x6382d3). Near and far are the
  world's bounds along forward. INFERRED (`R_GetSceneExtentsAlongDir`).
- 0x6382f0: the near sample size times `zNear` (view parms + 0x138) times
  its argument; forward (+0x110) times the reciprocal of that; w the view
  origin (+0x100) dotted with the result, negated. The result is 1 where
  the near partition's reach along the view ends. VERIFIED
  (0x6382f0-0x638380). The argument is 1023 over the near box's longer
  side (`[esp+0xb4]`, 0x63976a). INFERRED.
- 0x6397a0: x maps clip -1..1 onto 1/2048 .. 1 + 1/2048, y onto 0.5 +
  1/4096 .. 1/4096 (doubles at 0x70aec8, 0x70aec0, 0x70aeb8, 0x70aeb0; 0.5
  at 0x70ace8); z is the near partition's clip z, w the fraction above.
  Each of the first two columns is the near view-projection's column
  times the scale plus its fourth column times the shift; the third is
  copied, the fourth the fraction. VERIFIED (0x6397a0-0x6398fa).
- 0x6386c0 puts the view origin and the near plane's corners (0x637d90) on
  the sun's plane, x `-(p . right)`, y `p . up`. The near box spans the
  corners then the origin; the far box the corners then each corner
  pulled toward the origin by 0.75 (0x70b0c8) over the partition ratio
  (`[0xcc9f440]`); boxes seed at plus and minus `FLT_MAX` (0x70af58,
  0x70af5c). VERIFIED (0x6386c0-0x638d3e). The origin snaps to
  `floor(o / snap) * snap` (0x401020, 0x68b360), the snap the scale's
  numerator (`[0xcc9f438]`) times the far sample size, the near one
  (`sm_sunSampleSizeNear`) times the ratio. VERIFIED (0x638d89-0x638e1f).
- The far square runs from `(1024 - sunShadowSize) / 2` to 1024 less
  that, its middle texel their mean (512). The fit is 1023 (0x70b9b8)
  over the near box's longer side; the far share is the size times 1/1024
  (0x70af38). The near viewport's width and height are `ceil(1024 /
  maxSize * extent - 0.001)` (0x70af98, ceil 0x6715d0), at partition +
  0x1ec and + 0x1f0. VERIFIED (0x638e1f-0x638fe8).
- Per axis (x when the origin lies below the near box's middle, y when
  above; 0x639009, 0x639263). VERIFIED (0x639009-0x6394c4):
  - First arm: the near partition starts at 0; the origin's texel is its
    distance from that side (x the low, y the high) times the fit, plus 1
    (1.0 at 0x70ad08). The far partition's texel is `begin + 1 + distance
    * fit * share`, start `max(floor(fit * gap + begin), begin)` for the
    far box's start edge past the near box's, length the far end less the
    start.
  - Other arm: the near viewport ends at 1024 and the texel is 1023 less
    the distance to the other side times the fit. The far texel is `end -
    1 - distance * fit * share`, start `begin`, length `ceil(end - fit *
    gap) - begin` for the near box's end edge past the far box's, capped
    at the size.
  - A centre (`sm_sunShadowCenter` not 0 0 0; three `fucom`s at
    0x638eb5-0x638edd) makes the far texel 512 plus (first arm) or minus
    the origin's offset from the centre over the far sample size, the
    start `begin`, and on the other arm the length the size.
  - Without `rg.sunShadowFull` the far viewport copies the near one.
- The far viewport is at partition + 0x3e4 .. + 0x3f0. VERIFIED. 1.7
  stores a negative far length as is; vcod's empty span is 0
  (`Fit::place`).
- Each partition's origin texel is `floor(shift.x + texel.x)` and
  `floor(texel.y - shift.y)`, the shift the snapped origin less the origin
  over the partition's sample size, times 1/1024.
  `shadowmapSwitchPartition` is (far x - near x w, (far y - near y w + 1)
  / 2, 0, w), w the ratio's reciprocal; `shadowmapScale` (16, 32, 0, 0)
  over the scale (0x70b1f8, 0x70b120); each partition's clip origin `(2 x
  - 1, 1 - 2 y)` (2.0 at 0x70ae50). The sun's view matrix's columns are
  right negated, up and forward, the translation the snapped origin
  negated. VERIFIED (0x6394ca-0x639720). vcod's arithmetic is `f32`, the x87's
  double precision aside (cod4-player-anims.md 11). INFERRED.
- A surface or model whose primary light is the sun draws technique 9
  while the map is on, else 8. INFERRED (`R_UpdateDrawMethod`,
  `litTechType`).

The far partition's scale (`R_GenerateSortedDrawSurfs`, 0x5f9900 on):

- `rg.sunShadowFull` (`[0xcc9f430]`) is `r_rendererInUse` (`[0xd5696c0]`)
  equal to 1, shader model 3 (0x5f994a-0x5f995a). VERIFIED. With it set,
  `sm_sunShadowScale` (`[0xd569844]`) is replaced by the nearest fraction
  `num / den`, `den` 1 to 10, `num = (int) floor(den * scale + 0.5)`, the
  first with the least `|num / den - scale|` kept. `rg.sunShadowmapScale`
  (`[0xcc9f434]`) takes the fraction, `[0xcc9f438]` its numerator,
  `rg.sunShadowSize` (`[0xcc9f43c]`) `ceil(scale * 1024)`,
  `rg.sunShadowPartitionRatio` (`[0xcc9f440]`) `4 / scale`. Without it the
  size is 1024, both scales 1, the ratio 4.0 (0x6bdf00). VERIFIED
  (0x5f9966-0x5f9afe; floor 0x401020, fabs 0x401000, ceil 0x6715d0, 1024
  at 0x70b1e8, 4 at 0x70b340).
- `sm_sunShadowScale` (name at 0x706c08, "Sun shadow scale optimization")
  registers 1 (`fld1` at 0x62c3da) with 0.25 (0x70b2b4) loaded beside it,
  flags 0x1080. `sm_sunShadowCenter` (0x706bd4, "Sun shadow center, 0 0 0
  means don't override") registers a vec3 of 0 in -FLT_MAX..FLT_MAX
  (0x70af58, 0x70af5c), flags 0x1080, handle `[0xd569768]`. VERIFIED
  (0x62c3a3-0x62c438). That 0.25 is the scale's minimum and 1 its maximum
  is INFERRED (argument order).
- In the projection the scale numerator times the far sample size is the
  view's snap. The far square is `sunShadowSize` texels centred in its
  1024, its texels scaled by `size / 1024`; a centre other than 0 0 0
  puts the square's middle (texel 512) on that point instead of fitting
  it to the view; `shadowmapScale` is (16, 32) over the scale. VERIFIED
  (0x6386c0, above).

The casters' cull (`R_SetupSunShadowMaps`'s partition loop,
0x6399b0-0x639a9d):

- Per partition: 0x638240 (the projection), 0x638040
  (`R_SunShadowMapClipSpaceClipPlanes`: the bounding polygon at partition
  + 0x58, the partition index, the sample size), then 0x60b850
  (`R_SetupShadowSurfacesDpvs`) with its planes. VERIFIED (the calls).
- `R_SetupSunShadowBoundingPoly` (0x637e80, called at 0x639730 and
  0x639765) takes the hull (`Com_ConvexHull`, 0x55ad30) of the near box's
  five points (near plane corners, view origin) or the far box's eight
  (corners, corners pulled toward the view), scales each by `2 / maxSize`
  about the view origin (2.0 at 0x70ae50) onto the partition's snapped
  clip origin, and marks a point near when it is one of the points from
  index 4 on, compared for equality. VERIFIED (0x637e80-0x637f86). So
  scaled, the near polygon is the view frustum on the sun's plane cut
  where the near partition's reach ends, the far one between 0.75 of that
  reach and the far partition's. INFERRED (the arithmetic).
- 0x637fc0 (`R_SunShadowMapBoundingPoly`) shifts the points by the snap,
  `2 / (sampleSize * 1024)` times the view's offset from its snapped
  origin. VERIFIED (0x637fc0-0x638035).
- 0x638040 makes a plane of each edge, `(y1 - y0, x0 - x1, 0, -(a x0 + b
  y0))`: on the near partition for every edge, on the far one only for
  edges with a near point when `rg.sunShadowFull` is set. On the far
  partition with it set it adds four planes of the square at plus and
  minus `rg.sunShadowmapScale`, each coefficient times that scale (-1 and
  -2 at 0x70b2d8, 0x70b3f8). VERIFIED (0x638040-0x638227).
- 0x60b850 takes the clip planes to the world through the partition's
  view-projection (0x605e70, `R_FrustumClipPlanes`). It adds the
  partition's near region plane (`[0xd064f00]`, 0x14 a partition) when its
  normal dotted with the sun's forward (shadow view + 0x110) is below 0;
  on the near partition (or with `sunShadowFull` clear) its far region
  plane (`[0xd064ed8]`) under the same test; and each of the view's four
  side planes (`[0xd070148]`, 0x14 apart) under it. VERIFIED
  (0x60b850-0x60ba50).
- The region planes (0x638390): the near ones (`[0xd064f00]`,
  `[0xd064f14]`) are the partition fraction (the lookup's w row) less 0
  and 0.75 (0x70b0c8) in w, each times the reciprocal of its normal's
  length; the far ones (`[0xd064ed8]` on) the fraction less 1 and less the
  ratio, times -1 (0x70b2d8) over that length. 0x605e70 scales each clip
  plane brought to the world by its reciprocal length too. VERIFIED
  (0x638390-0x6386bf, 0x605f14-0x605f64).
- A cell, a surface tree node and a static model are dropped when their
  box lies at or past one plane (`<= 0` at its corner farthest along the
  normal). INFERRED (`R_AddWorldSurfacesFrustumOnly`).
- `sm_strictCull` (name 0x706c34, handle `[0xd569620]`) walks only the
  cells `cellCasterBits` lists for a visible cell, the bits built at load
  by a portal walk from each cell toward the sun
  (`R_GenerateShadowMapCasterCells`). `sm_fastSunShadow` (0x706c54,
  `[0xd5696d4]`) walks a presorted surface list while the sun's direction
  holds. INFERRED. Both register with flags 0x80 (0x62c46a, 0x62c4b0).
  VERIFIED.

vcod:

- `vcod_cod4::sunshadow::setup` (0x639900's steps; `Fit::place` per axis)
  is the placement and the cull planes (`Partition::cull`) at
  `sm_sunSampleSizeNear`, `sm_sunShadowScale` and `sm_sunShadowCenter`
  (`Settings`), with `rg.sunShadowFull` set; `visibility` is the
  receivers' arithmetic on the CPU.
- The client (`crate::cod4_sunshadow`, `sm_enable` 1) draws a
  `Depth32Float` atlas each frame. The casting world and static model
  soups group in 128-unit cells (`sunshadow::caster_groups`: solid ones,
  then by alpha-tested material); a cell draws into a partition when its
  planes keep its box, each partition's viewport a scissor, the rest
  cleared to 1. Then every live entity whose posed box the partition's
  planes keep draws its casting surfaces (`CookieRole::sun_caster`),
  skinned, an alpha-tested one through its first tested stage's image at
  128.
- The pixel writes the stored depth through `frag_depth`, so the depth
  test runs on the offset depth where retail's tests the plain one and
  writes the offset into R32F. The casters shift half a texel up and left
  (D3D9's texel centres against wgpu's), so the lookup's half texel lands
  where retail's does.
- `cod2_world.wgsl`'s `cod4_lit` and `fs_cod4_model` and
  `cod2_model.wgsl`'s `cod4_model` read it through
  `cod4_sunshadow_recv.wgsl` (camera group bindings 18 to 20, the view
  model's group 0 at the same numbers). The gun takes the map as any model:
  on an M4 in the shade on mp_crash the sleeve is as dark as
  retail's. VERIFIED (pictures of one demo in both clients).
- Each partition's static casters draw into a depth cache of their own,
  redrawn only when the partition's matrix, viewport, offset, cull planes
  or casters change; each frame copies it into the atlas and draws the
  entities over it (cod4-client-perf.md 10).
- Not ported: `sm_strictCull`'s caster cells, `sm_fastSunShadow`'s list,
  retail's per-surface and per-static-model cull (the 128-unit cells stand
  in). Spot shadow maps (11, 13): 3.5.
- F3's `sunshadow` line gives the world triangles drawn of all, the
  entity surfaces and the passes' GPU ms.

Caster cull, from each stock spawn point's standing view (80 degrees
across at 16:9, along the spawn's yaw), thousands of caster triangles
drawn on average. VERIFIED (`sunshadow_census`'s
`caster_culling_from_the_spawn_views`):

| Map (casters) | Near, far under 512-unit squares | Near, far under the planes at 128 |
|---|---|---|
| mp_crash (940) | 120, 262 | 28, 121 |
| mp_bog (773) | 109, 222 | 16, 104 |

The lavapipe frame over mp_crash in `pipeline_check` drew 537k triangles
in 60.7 ms under the squares and 73k in 47.9 ms under the planes, the
image the same to the byte sum. Not measured on a real GPU.

Static models cast at the LOD the camera picks, as 1.7's sun shadow pass
does: its loop (0x63b0b0, once a partition, 0x5fa006 and 0x5fa012) reads
the origin and the rigid ramp at 0xcc9f348..0xcc9f358 that the camera pass
(0x63ac70) reads. VERIFIED (0x63b0ba-0x63b10e, 0x63acb7-0x63ad15). It drops
a placement at or past its `cullDist` (0x63b210-0x63b220) and picks through
`XModelGetLodForDist` (0x63b2a4). VERIFIED. The spot pass (0x63b3d0) picks
by the view's distance too, off the copy at 0xcc9f32c (0x63b3da-0x63b42b),
so vcod's spot tiles take the same picks. VERIFIED.
`sunshadow::smodel_casters` keeps every LOD's casting runs;
`SunShadowPass::pick_smodel_lods` picks them each frame through
`StaticLod::pick` (9.10), and the caches key on the picked models. From
the spawn views the partitions hold 36k static model triangles a view on
mp_crash and 29k on mp_bog at the picks, 70k and 78k at LOD 0
(`caster_culling_from_the_spawn_views`). The sun shadow gate's world holds
no static model, so the picks do not move its atlas.

#### 3.6.1 Which surfaces cast

A technique 3 is not enough for the world and the static models:

- 0x63a900, which queues a static model's surfaces for both shadow passes,
  skips a material whose byte + 4 (`gameFlags`) lacks 0x40
  (0x63a966-0x63a96a). VERIFIED.
- Both passes skip a placement whose `flags` (+ 0x48) has bit 0: the sun's
  at 0x63b19e, the spot's at 0x63b493. VERIFIED.
- The world's surfaces pass the same material test through the draw surface
  key, whose bits 24..28 (`customIndex`, 12) are that flag: 0x63c96c, and
  0x61a4d2 where the load builds `surfaceCastsSunShadow` (`GfxWorld` +
  0x2a4). VERIFIED. That list also asks for bit 0 of the surface's `flags`
  (+ 0x17, 0x61a4de) and is read under `sm_fastSunShadow` (0x63c85f,
  0x63c8a1). VERIFIED.
- An entity's surface (0x5f8780, 0x5f8b10) and a brush model's (0x5f84f0)
  ask for the technique alone. VERIFIED (0x5f87fb, 0x5f8c11, 0x5f8547).
- The materials without the flag, over the 21 maps: the tree canopies
  (birch, oak, pine), ivy, river reeds, the green grasses, one bush, one
  canopy pole and two barrel labels. Every casting world material and every
  one of `common_mp` has it. The dry grasses, shrubs and trunks cast. 218
  placements on five maps have flag 1: small rocks, lamps, window frames.
  VERIFIED (a census).
- The alpha test is the pixel shader's: `texkill` on the colour map's alpha
  times the vertex colour's, less 0.50196. VERIFIED (bytecode of
  `mc_l_sm_t0c0n0s0`'s and `mc_l_sm_t0c0n0`'s technique 3). Every casting
  static model vertex has alpha 255; world surfaces fade theirs. VERIFIED
  (a census).

vcod: `to_mapworld` gives no `SunCaster` to a material without the flag and
no `casts` to a placement with flag 1; `cod4_sunshadow.wgsl` kills on the
product. The surfaces' bit 0 is not read: without those surfaces 0 to 21
pixels of the six day and night shots change (dev/retail.md). VERIFIED.

A spot's pass draws only what `shadowGeom` (`GfxWorld` + 0x23c, 0xC a light:
surface count, model count, two u16 lists) names for its light: indices into
the surfaces (0x63cb40, through `GfxWorld` + 0x2a0) and the static model
instances (0x63b484), culled by nothing but the rules above. VERIFIED. Of the
136 shadowed spots a surface stores, 56 have casters in their frustum that
the map leaves out and that would darken what they light: walls and railings
near the lamp. VERIFIED (a census, against `bloc_shaft`, 53.3% of blocks off
with all of them and 5.4% with the list). vcod: `MapWorld::spot_casters`.

Against retail's shots, share of blocks off without and with the first
rule: `creek_water` 22.2% and 8.2%, `overgrown_grass` 11.4% and 4.0%,
`farm_fog` 1.7% and 1.1%. VERIFIED.

#### 3.6.2 The hardware shadow map path

3.5.1 and 3.6 describe the `sm` sets, which 1.7 draws with where the card
samples no depth texture. Any current card, and Wine's, takes the other path.

- At start-up 1.7 asks `CheckDeviceFormat` for a depth texture (0x5f38d0).
  With one, `[0xcc9f464]` is 1, the casters' technique `[0xcc9f470]` 2 and
  the maps' sampler state `[0xcc9f474]` 0x62, linear and clamped. Without
  one they are 0, 3 and 0x61, the nearest texel and clamped (0x5f396a,
  0x5f3996). 0x615b29 sets that state for the sun's map and the spots'.
  VERIFIED (the disassembly).
- With the flag every `sm` set is drawn as its `hsm` twin (0x6191e0, the
  names at 0x6b1698). VERIFIED.
- `lm_hsm_sun_*` and `lm_hsm_spot_*` take the taps of the `sm` shaders at the
  same offsets and average them, but have no `cmp`: each tap is the card's
  own compare, which with a linear filter mixes the results of the four
  texels round it. VERIFIED (bytecode; the mix is Direct3D's for a depth
  format). So an edge is a ramp about two texels wide and not steps of a
  quarter.
- Technique 2 (`wc_l_hsm_t0c0n0`, `mc_l_hsm_t0c0n0`) outputs the colour map
  times the vertex colour and leaves the test at 128 to the state, the same
  cut as technique 3's. The world's state for it draws both faces, the
  static models' culls the back ones. VERIFIED (bytecode, mp_bloc's state
  bits).
- The casters' offset is then the device's: `D3DRS_DEPTHBIAS`
  `sm_polygonOffsetBias` / 65536 (0x70b408) and the slope scale
  `sm_polygonOffsetScale` (0x632db0). VERIFIED.
- The colour map is read through its material's own sampler state (9.11). A
  thin card nearly edge-on to the light shows it: without its anisotropy the
  test reads a small mipmap, and the rebar over mp_bloc's stairs casts a
  wedge and not a bar. VERIFIED (retail's shot).

vcod takes this path's filter on both maps (`receive_sampler`) and each
caster's own sampler. It keeps the `sm` path's offset and draws both faces:
with the device's offset the two shots below moved by under 0.5% of their mean
difference, with the back faces culled not at all.

The offset stays on purpose. The device takes the larger of the caster's two
slopes, the `sm` path their sum, and under the larger one a lit side at a
grazing angle shadows itself. In retail that darkens the window posts of
`farm_fog`. With `sm_polygonOffsetScale` 8 or `sm_enable` 0 retail lights them
as vcod does, and with the larger slope vcod darkens them as retail does.
VERIFIED (shots). Blocks off with the sum and with the larger slope:
`farm_fog` 0.4% and 0.1%, `crash_cars` 1.4% and 1.1%, `overgrown_grass` 0.1%
and 0.0%, the other six the same.

Against retail's shots, share of blocks off: `bloc_shaft` 5.4% before, 5.1%
with the filter, 4.8% with the casters' samplers too, 4.3% with the light's
axes (3.5.1); `bloc_stairs` (mp_bloc, eye 1191 -4574 358, pitch 35, yaw 270,
no fixture) 10.1%, 9.5%, 7.0% and 1.2%. VERIFIED.

### 3.7 Dynamic lights: techniques 21 to 23

What an effect's light element does to the picture. Addresses are
`iw3mp.exe`'s, function names INFERRED.

- Who makes one: `R_AddOmniLightToScene` (0x5f7e30) has one caller, the omni
  light element's draw (0x4984c0, called from 0x49854d), and the spot's
  (0x5f7ee0) one, the spot element's (0x498560). VERIFIED (every `call` in the
  binary). So no script, missile, entity or primary light adds one, and
  because no stock MP zone holds a spot element (cod4-effects.md 5), every
  dynamic light of a stock map is an omni. INFERRED.
- The element hands over its place, its current size as the radius, and its
  colour's three bytes over 255; the colour's alpha is not read. VERIFIED
  (0x4984d9..0x49854d). A light whose radius is 0 is not added, nor one past
  the 32nd of a frame ("MAX_ADDED_DLIGHTS(32) exceeded."). VERIFIED
  (0x5f7e30..0x5f7ed1). The falloff is the light def `light_dynamic`
  (0x5f3df5), whose image is `falloff_linear`: 32 texels, 255 up to the third,
  then close to straight down to 0 at the last. VERIFIED (`common_mp`, the
  iwi).
- The choice, once a frame and only with `r_dlightLimit` (default 4, range 0
  to 4, 0x62b34d) not 0 and the shader model 3 renderer (`[0xd584070]` 3,
  0x5fa0c0): 0x60b620 drops a light whose sphere lies outside a plane of the
  view; 0x634db0 keeps them all up to the limit, past it the ones 0x634d10
  puts first. Its order (0x634c30) is a spot before an omni, then the smaller
  `distance^2 / radius^2` from the eye, compared as cross products. VERIFIED
  (the instructions). So a far explosion beats a near spark.
- What a light reaches, each only if this frame's camera draws it and its set
  has a technique 22: world surfaces whose box is within the radius (0x635510,
  the test 0x6354c0), static models by their box (0x635af0, 0x635a60), then
  0x636010's scene entities by their box, scene and dynamic entity models by
  their sphere, and brush models by their box. VERIFIED (the instructions).
  The view weapon is among the scene entities: an AK-47's flash in a dark room
  lights the sleeve that holds it by 2.5 steps. VERIFIED (a capture). Nothing
  adds a mark or an effect to a light's list. VERIFIED (the code that names
  its address, 0xd024cd8). A light's list ends at 1024 world surfaces
  (0x622db0) and 1024 static models (0x622bb0): past them retail leaves the
  rest unlit. VERIFIED (the instructions).
- Which sets have it: every `wc_l_*`, `mc_l_*` and `mc_ambient_*` set. The
  unlit, water, sky, effect and distortion sets have none. VERIFIED
  (`common_mp`, mp_crash, mp_backlot, mp_carentan).
- The pass: `RB_DrawPointLights` (0x649fe0, from 0x64ad80) runs after the lit
  stage, the decal stage and the sun, before the copy a heat haze reads and the
  emissive stage (0x64b1f9..0x64b372). VERIFIED (the calls); the stages' names
  are INFERRED. The decal stage merges lists 3 to 8 (0x5fa45b..0x5fa496), the
  marks' own (cod4-effects.md 21) among them, so a scorch lies under the light
  and not over it. VERIFIED (the instructions, a capture). For each light it
  sets the scissor to the light's sphere on the screen, clears the target's
  alpha there with the material `clear_alpha_stencil` (alpha write alone, no
  depth test), and draws the light's list, sorted with the highest sort key
  first (0x61aa20, called at 0x6368f8). VERIFIED (the instructions, the
  material's state).
- The state of technique 22 is one blend for every set, `InvDestAlpha, One`
  with alpha written, no depth write; the depth test is equal for an opaque or
  alpha tested material, less or equal for a blended one, and the cull, the
  alpha test and the offset are the lit technique's. VERIFIED (the four
  zones). So the layers composite from the front: a blended decal takes its
  share and leaves the ground below it the rest. CoD2 masks the alpha out and
  every layer adds its own (cod2-materials.md 9.15).
- `l_omni_*.hlsl`, `L` the unit vector to the light, `d` the distance times
  `1 / radius`: `colour map * vertex colour * attenuation(d) * saturate(N . L)
  * light colour`, then the vertex's fog towards black (the constant
  `fogColor` is a literal 0). The normal map and the detail map count as they do in
  technique 7, the specular map and the lightmap do not. VERIFIED (bytecode).
  - `t0`: a texel under half alpha is cut. `b0`: the colour times the alpha
    `a = map * vertex`, the normal map's x and y times `a`, the alpha `a`.
    `a0`: the colour times the vertex alpha, the alpha 0. `r0`: the alpha 1.
    VERIFIED (bytecode).
  - `l_omni_flag_*` takes `abs(N . L)`; `l_omni_skin_*` and
    `mc_ambient_t0c0` are as the plain ones. VERIFIED (bytecode).
  - `l_spot_*` (21) adds the cone of 3.5 and `l_spot_shad_*` (23) its shadow
    map. An omni casts no shadow: its record's shadow byte is 0 (0x5f7ec5) and
    0x6368b0 gives it technique 22 always. VERIFIED (the instructions).
- The stock lights: a muzzle flash is (255, 182, 158) at 200 units, down to 1
  in 100 ms; a frag (190, 161, 7) at 800 down to 100 and to black in 100 ms; a
  flashbang and a cluster bomb 400 for 500 ms; `aerial_explosion` 1750 and
  `aerial_explosion_large` 3500, both down to 0 in 1 s; for as long as they
  burn a car's `car_damage_blacksmoke_fire` and `firelp_small_pm` 27 to 38 and
  mp_convoy's tanks (`tank_fire_hatch`) 150; the flag bases and pickups 125.
  VERIFIED (the elements of the 22 zones).

vcod: `cod4_fx::drawn_lights` makes the choice, `Renderer::encode_points` draws
the pass, all the lights at once: the alpha a layer leaves does not depend on
the light. World surfaces and static models are its world batches, culled by
their boxes, entities are culled by theirs, and the gun by a box round the eye.
What differs from 1.7: no end at 1024 surfaces a light, on purpose (a wall past
it stays dark in an explosion that lights its neighbours). The falloff is a
straight line within 4 / 255 of the image's texels.

## 4. Technique sets by name

The world surfaces of the 21 maps use 34 techsets. VERIFIED. The names
spell what they draw; `vcod_cod4::techset::classify` reads them (INFERRED
from the names alone, not the shaders):

| Part | Meaning |
|---|---|
| `wc_`, `mc_` | world set, model set; a leading `,` marks a name stub resolved from an earlier zone |
| `l`, then `sm` and letter-digit codes | lit, sun shadow map; `r0` opaque, `t0` alpha test, `b0` blend, `a0` add; `c0` colour, `n0` normal, `s0` specular, `d0` detail map. Most used: `wc_l_sm_r0c0n0s0` (235878 surfaces over the 21 maps) |
| `skin`, `flag`, `scroll` after `sm` or `hsm` | variants of the plain lit model set: the view hands, waving flags (3.4), a moving texture (below) |
| `unlit` and a suffix | none, `replace`, `nofog`, `distfalloff` read as opaque; `alphatest`, `blend`, `add`, `falloff_add`, `multiply`. The state bits override the name's blend (section 8): `distfalloff` doubles the framebuffer (9.4). `multiply` (decals) is the second most used family (37145 surfaces) |
| `mc_effect_[zfeather_][falloff_]add`, with `_nofog`, `_eyeoffset` (`mc_effect_add_eyeoffset` too) | static models' effect sets: unlit add sets whose vertex shader adds the named extras (9.5) |
| `effect_*` | the effects' own sets, same grammar without the prefix (`effect_zfeather_add_nofog`); `effect`, `effect_zfeather`, `effect_falloff` without the add are blended sets whose shaders do not premultiply (cod4-effects.md 13) |
| `sky`, `water`, `distortion_scale_zfeather` | their own paths |
| `tools`, `shadowcaster` | draw nothing in the lit view |

The `mc_l_sm_scroll_*` and `mc_l_hsm_scroll_*` sets (`t0`, `r0` and `b0`
codes, 20 names) are in 14 single-player zones and `cargoship`, none in a
multiplayer one: tank and BMP treads and a ship's wake. Every pixel
shader of `mc_l_sm_scroll_t0c0n0s0` is `mc_l_sm_t0c0n0s0`'s byte for byte
(18 techniques, airlift), so they are lit as the plain sets. The sun
technique's vertex shader differs by one term: the texcoords' v falls by
`gameTime.z`. VERIFIED (zones and bytecode, `--example techset_shaders
airlift <set>`). vcod lights them and holds the texture still.

Unclassified: `wc_default` (20 surfaces) and `wc_ambient_t0c0` (266).
VERIFIED (`map_census`). Both draw through the stage path under their
state bits (9.5). A set's actual blend lives in its material's state bits
(section 8).

A texture def's `nameHash` is `R_HashString` of the sampler name, `h = (c
| 0x20) ^ (33 * h)`: colorMap 0xA0AB1041 (semantic 2), detailMap
0xEB529B4D (2), normalMap 0x59D30D0F (5), specularMap 0x34ECCCB3 (8). The
formula is INFERRED. The four values match mp_crash's materials. VERIFIED.

## 5. Images

- A zone image whose load def has a nonzero `resourceSize` carries its
  pixels: each face's levels largest first, face after face, filling
  `resourceSize` exactly. The level count is `Image_CountMipmaps`': one
  under the load def's flag 0x2 (`IMG_FLAG_NOMIPMAPS`), else down to 1x1.
  INFERRED (`Load_Texture`). VERIFIED by size on every stock map's zone
  images. The reflection probes (A8R8G8B8 64x64 cubes, flags 4) hold seven
  levels per face (131064 bytes) while their `levelCount` byte says 1.
  VERIFIED.
- `format` is a `D3DFORMAT`: the stock map zones use 21 (A8R8G8B8, stored
  B G R A), 22 (X8R8G8B8), 50 (L8) and `DXT1`, `DXT3`, `DXT5`. Only the
  lightmaps, reflection probes and `$outdoor` carry pixels in a map zone
  (mp_crash: 22 of its 823 images; over the 21 maps 64 lightmap images,
  407 probes, 21 `$outdoor`). VERIFIED.
- A lightmap is two zone images: `*lightmap<n>_primary`, L8 at twice the
  width (mp_crash: 1024 x 2048), and `*lightmap<n>_secondary`, A8R8G8B8
  (512 x 2048). VERIFIED. Shaders: 9.2.
- Every other image's pixels are `images/<name>.iwi` in the iwds, named as
  the zone spells it (`~ch_asphalt01_spc-rgb&ch_asph~5b25deb6`), a stub's
  `,` dropped. VERIFIED (`map_census`: every image a stock map names is in
  its zone or the iwds, but two).
- The two are the water materials' `watersetup0` (12 maps) and
  `watersetup1` (one), with no pixels anywhere. VERIFIED (their absence).
  The engine makes them at run time from the material's `water_t`.
  INFERRED (`Load_Texture` creates a category-water image without data).
- `.iwi` version 6 keeps version 5's 28-byte header (`IWi`, version,
  format, flags, three u16 dimensions, four u32 `fileSizeForPicmip`) and
  format numbers (1-5 bitmaps, 6-10 wavelet, 11-13 DXT1/3/5), and stores
  the smallest level first. `fileSizeForPicmip[k]` is the file's size with
  `k` levels dropped. VERIFIED (`iwi_census`: all 6561 iwis on the search
  path decode, each read stopping where those sizes say). The stock iwds
  use formats 1, 2, 3, 4, 6, 7, 8, 9, 11, 12 and 13; 48 are cubes.
  VERIFIED.
- The flags add 0x10 streaming, 0x20 legacy normals, 0x40 and 0x80 clamp
  to v5's 1, 2, 4, 8. INFERRED. Stock files carry 0x20, 0x40, 0x80, 0xC0,
  0xC3, 0xC6 among others. VERIFIED.
- The wavelet decoder is CoD2's: `iw3mp.exe` carries its three prefix-code
  tables byte for byte (FNV-1a hashes as CoD2's) at 0x6A1E08, 0x6A5E08
  and 0x6A9E08. VERIFIED. vcod reads them from the install's `iw3mp.exe`;
  the 25 wavelet iwis decode to clean pictures (looked at: `sun_flare`,
  `auto_adjust`, `logo_cod2`).

## 6. Collision map

`vcod_cod4::map::check_clip` decodes every stored pointer of the clip map
into an index and range-checks every index; the 21 maps pass with 58960
(mp_shipment) to 885110 (mp_carentan) checks. VERIFIED. Layouts INFERRED
(`cbrushside_t`, `cNode_t`, `cLeaf_t`, `cLeafBrushNode_s`,
`CollisionPartition`, `CollisionAabbTree`, `cmodel_t`, `cbrush_t`). What
the data showed:

- The clip map's `planes` slot is an offset token into the render world's
  `dpvsPlanes.planes`, which the zone loads first: one plane array serves
  both. VERIFIED (mp_crash; `map_spots` compares them).
- Brush sides, nodes and brushes store real pointers (offset tokens) to
  planes, sides and edges, each on an entry boundary. VERIFIED.
- `numClusters` is 1 on every stock MP map, with one PVS row of
  `clusterBytes` (mp_crash 120), while a leaf's `cluster` (i16 at 0x28)
  runs past 1 (mp_crash up to 947): a cluster is a bit of that one row.
  VERIFIED (every leaf cluster is below `8 * clusterBytes`).
- A leaf brush node with a positive `leafBrushCount` is a leaf whose list
  is inline or an offset into the map's leaf brushes. The last node's list
  holds brush number `numBrushes`, the box model's leaf naming the box
  brush. VERIFIED (only each map's last node does it). That the number is
  the box brush is INFERRED (Q3's `CM_InitBoxHull` numbers it so).
- A node with a negative count tests `node + 1` then its children, one
  with 0 only its children, each `childOffset` nodes on. INFERRED
  (`CM_PointContentsLeafBrushNode_r`). Every such offset stays in the
  array. VERIFIED.
- A brush with no adjacent-side edges (all six `edgeCount` 0) may point
  `baseAdjacentSide` anywhere; stock ones point at the brush sides' start
  (mp_countdown brush 6785, mp_crossfire). VERIFIED. Every brush with
  edges keeps its six axial runs inside the edge array. VERIFIED.
- A partition's borders pointer names the border array; an AABB tree with
  children names `childCount` trees from `u`, one without names a
  partition. VERIFIED (in range on all 21).
- `leafsurfaces` is empty on mp_crash. VERIFIED.

The trace over these records, and its census: `cod4-collision.md`.

## 7. Entities and the mp_crash spot values

The entity string (`MapEnts`, inside the clip map) parses with the `{
"key" "value" }` grammar after its trailing NUL is dropped; every map's
first block is `worldspawn`. VERIFIED (all 21).

mp_crash (`map_spots`, VERIFIED):

| What | Value |
|---|---|
| name, bounds | `maps/mp/mp_crash.d3dbsp`, (-4160, -4736, 0) .. (4864, 5632, 2176) |
| render | 166418 vertices, 347493 indices, 5558 surfaces, 134 world materials (278 with the static models'), 23 cells, 180 portals, 4038 static models, one lightmap |
| entities | 309 (19 `mp_tdm_spawn`) |
| surface 0 | `wc/me_wire_black` (`wc_l_sm_r0c0`, colour map `me_wire_black`, a 256 x 32 DXT iwi), 14 triangles at index 214692 |
| static model 0 | `me_corrugated_metal4x8` at (1332, -14, 292.5) |
| collision | 11400 planes, 10978 brushes, 21774 sides, 2130 nodes, 2165 leafs, 12075 leaf brush nodes, 19627 leaf brushes, 2508 AABB trees, 1028 partitions, 10220 verts, 14977 triangles, 34 submodels, 516 dynamic entities, 296199 indices checked |

Exported to OBJ (`crates/cod4/examples/map_obj.rs` at commit
`e4203eef5`), its top-down view shows the town's streets and blocks.

## 8. State bits

A material's `stateBitsEntry[34]` names, per technique type, an entry of
its `GfxStateBits` array (`loadBits[2]`). `vcod_cod4::state` decodes one;
`draw_state` takes the entry of `TECHNIQUE_LIT` (7), else
`TECHNIQUE_UNLIT` (4), else `TECHNIQUE_EMISSIVE` (5). The technique
numbers are INFERRED (`MaterialTechniqueType`). That 7 is the lit one is
VERIFIED by its pixel shader's name, `lm_r0c0_sm3` (9.2).

The bit layout is INFERRED:

| Word | Bits | Field |
|---|---|---|
| 0 | 0x0000000F | colour source factor |
| 0 | 0x000000F0 | colour destination factor |
| 0 | 0x00000700 | colour blend op, 0 for no blending |
| 0 | 0x00000800 | alpha test off |
| 0 | 0x00003000 | alpha test: 0x1000 `> 0`, 0x2000 `< 128`, 0x3000 `>= 128` |
| 0 | 0x0000C000 | cull: 0x4000 none, 0x8000 back, 0xC000 front |
| 0 | 0x07FF0000 | the alpha channel's factors and op, same layout |
| 0 | 0x18000000 | colour and alpha writes |
| 1 | 0x00000001 | depth write |
| 1 | 0x00000002 | depth test off |
| 1 | 0x0000000C | depth test: 0 always, 4 less, 8 equal, 0xC less-equal |
| 1 | 0x00000030 | polygon offset: 1 and 2 the decal offsets (cod2-materials.md 3.1), 3 the shadow map's |
| 1 | 0xFFFFFFC0 | stencil |

The tables that turn the fields into D3D9 render states sit in
`iw3mp.exe`'s `.rdata` in 60 copies, the first at 0x6A1270: cull (0, 1,
3, 2: none `D3DCULL_NONE`, back `D3DCULL_CCW`, front `D3DCULL_CW`), blend
factors 0..10 and ops 0..5 each onto the same `D3DBLEND`/`D3DBLENDOP`
value, depth tests (8, 2, 3, 4: `ALWAYS`, `LESS`, `EQUAL`, `LESSEQUAL`),
two stencil tables 1..8. VERIFIED (bytes). Which field indexes which
table is INFERRED.

On mp_crash the stock world sets' lit states agree with their names, one
word pair per set except the polygon offset. VERIFIED (the `state` unit
test pins them):

| Set | Word 0 | Word 1 | Reads |
|---|---|---|---|
| `wc_l_sm_r0c0*` | 0x18128812 | 0xD | no blend, back cull, depth write |
| `wc_l_sm_t0c0*` | 0x1812B012 | 0xD | alpha `>= 128` |
| `wc_l_sm_b0c0*` | 0x19289162 | 0xC | (One, InvSrcAlpha), no depth write |
| `wc_unlit_multiply` | 0x19288931 | 0xC | (Zero, SrcColor) |
| `wc_unlit_falloff_add` | 0x1812492A | 0xC | (InvDestColor, One), no cull |
| `wc_unlit_distfalloff` | 0x19288939 | 0xC | (DestColor, SrcColor) |
| `wc_sky` | 0x18128812 | 0xC | no blend, no depth write |

A word 1 of 0x1D carries polygon offset 1. VERIFIED (mp_crash's model
sets).

### 8.1 Premultiplied colour

The add and `b0` pixel shaders write colour times alpha, so a source
factor of One reads as SrcAlpha on an unpremultiplied colour, but for the
`b0` sets with a specular map (glass, below):

| Shader | Sets | Writes | Label |
|---|---|---|---|
| `vertcol_simple_add_fog.hlsl` | `wc_unlit_add`, `wc_unlit_falloff_add` (technique 7, mp_backlot, mp_crash) | `rgb = lerp(fogColor, tex * vertex, fog) * a`, `a = tex.a * vertex.a` | VERIFIED (bytecode, `--example techset_shaders`, `tools/re/d3d9dis.py`) |
| `vertcol_simple_add.hlsl` | `mc_effect_falloff_add_nofog` (technique 4, mp_backlot) | the same without fog | VERIFIED (bytecode) |
| `zfeather_add_nf.hlsl` | `mc_effect_zfeather_*` (mp_bog) | the same without fog, alpha also times the depth feather | VERIFIED (bytecode) |
| `lm_b0c0d0n0_sm3.hlsl` | `wc_l_sm_b0c0d0n0` (mp_bog) | lit colour times `tex.a * vertex.a`, written with that alpha | VERIFIED (bytecode) |
| `lm_a0c0_sm3.hlsl`, `lm_sm_sun_a0c0_sm3.hlsl` | `wc_l_sm_a0c0` (mp_bloc, mp_carentan, mp_farm: 12 surfaces) | lit as any `lm_*` set (9.2), the colour scaled by the vertex alpha, alpha 0, the fog whole | VERIFIED (bytecode) |

The other `b0` sets without `s0`, stubs in the map zones, are INFERRED to
match `lm_b0c0d0n0_sm3`.

Glass: `mc_l_sm_b0c0s0`, `mc_l_sm_b0c0n0s0` and the `wc_l` two multiply the
diffuse alone by the alpha `a = tex.a * vertex.a` and add the specular whole:
`rgb = lerp(fogColor * a, diffuse * a * light + specular, fog)`, 0 where `a`
is 0, under (One, InvSrcAlpha). The specular is 9.6's with `spec.rgb` times
`vertex.a`, and with `spec.a` and the four `envMapParms` times
`saturate(10 (spec.r + spec.g + spec.b)) * vertex.a`. VERIFIED (bytecode of
techniques 7 to 10 in `common_mp`; the scaling read off technique 8 of the
two `b0c0s0` sets). `wc_l_sm_r0c0n0s0` has no such scaling. VERIFIED
(bytecode). On the crash_cars and snow_night windows vcod is then within one
step of retail's mean colour. VERIFIED (`retail_shot_diff.sh cod4`).

vcod: `Cod4Lit::glass` has the lit world and the entity and view model
shaders write the colour premultiplied under the blend's own One, an impact mark's
(`gfx_impact_glass01`, `_metal01`, `_blood_spatter01`) too. Every other
stage colour is not premultiplied: a premultiplying
set's (One, d) draws as (SrcAlpha, d), and (InvDestColor, One), where no factor can carry the
alpha, multiplies it in the shader (`StageVariant::AdditiveInvDst`). The add
shaders lerp to `fogColor` before the alpha; vcod fogs an additive stage to
black, the same where the fog colour is black. `wc_l_sm_a0c0` draws through the lit
world (`Cod4Layer::Added`), its fog as retail's: mp_bloc's lamps and mp_carentan's
sign are within a level of retail's mean colour, where the stage path had the lamps 8
to 17 over. VERIFIED (demos in both clients).

## 9. Fly mode: the map as vcod's world

`vcod mp_crash --game cod4` loads the zone (`cod4_fly`), converts it with
`vcod_cod4::mapworld::to_mapworld` into the neutral `MapWorld` and draws
it through the CoD2 world path with the materials `vcod_cod4::materials`
compiles. `mapworld_census` converts all 21 stock maps and range-checks
every index the renderer and the cell vis follow. VERIFIED (census).

### 9.1 Soups, cells and the cell lookup

- Soup `k` is `sortedSurfIndex[k]`'s surface, so a tree's or cull group's
  range is a soup range. No surface is reached twice by the leaf ranges
  and cull groups, and every surface is reached by one of them or by a
  brush model. VERIFIED (all 21).
- A surface's `vertexCount` reaches far past the vertices its triangles
  use: mp_crash's surfaces sum to 36176362 against 172936 used. VERIFIED.
  Each soup copies the span its indices use and rebases them.
- An inner tree's range covers its children's (mp_crash cell 0's root
  holds 0+2283 over nine children). VERIFIED. Only a leaf's surfaces and
  static models are added. INFERRED (`R_AddAabbTreeSurfacesInFrustum_r`).
  vcod lays each cell's trees out in preorder and gives inner nodes no
  soups.
- A portal's `DpvsPlane` is `coeffs . (p, 1)`, positive out of the owning
  cell: the owning cell's centre lies behind it on 158 of mp_crash's 180
  portals. VERIFIED.
- `R_CellForPoint` walks `dpvsPlanes.nodes` as u16 entries from the
  first: an entry no larger than `cellCount` is a leaf naming cell `entry
  - 1` (0 for none); a larger one tests plane `entry - cellCount - 1` and
  steps 2 entries on in front (`d > 0`), `node[1]` entries on behind or on
  it. INFERRED. The walk puts 22 of mp_crash's 23 cell centres in their
  own cell and 5057 of its 5558 surface centres in the cell whose tree
  lists them (348 in none). VERIFIED. vcod turns the walk into a tree of
  nodes and leafs; the census checks the two agree on every fifth surface
  centre of every map. VERIFIED.
- Static models draw as soups: each placement's first LOD turned into the
  world (`origin + scale * (x forward + y left + z up)`, the placement's
  axis rows), one cull group a placement, listed by the cells whose trees
  list the model. That `XSurface` vertices are in model space is INFERRED
  (a placement carries no bones). LOD 0 is `numsurfs` surfaces from
  `surfIndex`. INFERRED (`XModelLodInfo`).
- Packed texture coords are two 16-bit floats, u in the high half: sign,
  5-bit exponent and 10-bit mantissa go into an f32's with the exponent
  plus 112; only an all-zero half reads 0 (no denormal or infinity case).
  VERIFIED (iw3mp.exe 0x5648e0).
- `skySurfIndices` names lit surfaces (mp_crash: corrugated metal,
  planks), not the sky's. VERIFIED. The sky is the `wc_sky` material's
  surfaces.

### 9.2 Lightmaps

The pixel shader of `wc_l_sm_r0c0`'s technique 7, `lm_r0c0_sm3.hlsl` in
mp_crash's zone (its constant table names the samplers;
`tools/re/d3d9dis.py`, `--example techset_shaders`). VERIFIED. With `(u,
v)` the vertex's lightmap coords:

- `A = secondary(u, v / 2)`, `B = secondary(u, v / 2 + 0.5)`: the merged
  secondary's two halves;
- `x = 4.08 A.a - 2.08`, `y = 4.0645161 B.a - 2.0645161`;
- light `= A.rgb + B.rgb * saturate(1 / sqrt(1 + x^2 + y^2))`;
- colour `= colorMap * vertex rgb * light`, then the fog lerp; alpha 1.

Technique 8 (`lm_sun_r0c0_sm3`) adds `primary(u, v).r *
saturate(dot(sunPosition, normalize(normal))) * sunDiffuse`. VERIFIED
(same zone). `B`'s weight is the z of the normalized `(x, y, 1)`: the
secondary holds ambient light plus one direction's, the primary the sun's
visibility. INFERRED.

`R_LoadLightmaps` stacks the BSP's 512 x 512 lightmaps into tiles, `wide`
across and `high` down, the secondary's `A` halves over its `B` halves,
the primary at twice the resolution, and rescales each surface's lightmap
coords into its tile. INFERRED. On mp_crash no surface has triangles in
two tiles, and 2 of its 115526 triangles touch a tile edge. VERIFIED.

vcod makes each tile a CoD2 lightmap page and takes comworld primary light
`sunPrimaryLightIndex` as the sun. That `sunPosition` is that light's
direction is INFERRED; `sunDiffuse` is `GfxWorld::sunLight`'s colour, not that
light's (9.6.1). Its direction is worldspawn's `sundirection` as a vector
(mp_crash: -50 240, (-0.321, -0.557, 0.766)). VERIFIED. 1432 of mp_crash's
524288 secondary texel pairs exceed 1, at most 1.876, so the light must not be
clamped there. VERIFIED.

### 9.3 Materials

`vcod_cod4::materials` gives each material one stage: colour map times
vertex colour (and the lightmap on a lit world set) under the section 8
state (blend, alpha test, cull, depth write and test, polygon offset). A
lit world set that replaces, alpha tests or blends draws through the CoD2
lit pipeline (9.2). (One, InvSrcAlpha) draws as (SrcAlpha, InvSrcAlpha):
the `b0` shaders premultiply (8.1). The multiply decals draw as CoD2's
`mul.hlsl`, whose name the technique shares. INFERRED. `wc_sky` draws as
CoD2's cube sky: `sky.hlsl` samples `skyMapSampler`, a cube, along the
vertex's world position as a direction. VERIFIED (mp_crash's bytecode).

### 9.4 The doorway lighteners (`distfalloff`)

mp_crash's `wc/hdrportal_lighten` (`wc_unlit_distfalloff`, sort key 43,
colour map `$white`) covers the doorways and windows between its
buildings and the outside: 30 surfaces, each listing the openings of one
wall (surface 5541 is the door at x 506..566, y 1112, z 137..239 of the
building that is cell 9). VERIFIED (`map_spots`).

- Lit technique 7 is `vertcol_simple_dfalloff_fog`: vertex shader
  `vertcol_simple_fog_df.hlsl`, pixel shader `vertcol_simple_fog.hlsl`.
  VERIFIED (mp_crash's zone, `--example techset_shaders mp_crash
  wc_unlit_distfalloff`, `tools/re/d3d9dis.py`).
- The vertex colour is the vertex colour times `lerp(falloffEndColor,
  falloffBeginColor, saturate(falloffParms.x * d + falloffParms.y))`, `d`
  the xy distance from the eye (`inverseWorldViewMatrix`'s translation,
  c28.w and c29.w) to the vertex's texture coords; the alpha is the vertex
  alpha times the same weight. The pixel shader multiplies the colour map
  by it and lerps to the fog colour. VERIFIED (bytecode).
- A triangle's three vertices carry one texture coordinate, an xy point
  inside the surface's bounds (surface 5538's face at y 1930..1974 reads y
  1952). VERIFIED (`map_spots`, all 30 surfaces). That the point is the
  centre of the opening it covers is INFERRED from those values.
- Constants: `falloffBeginColor` (0.811765, 0.811765, 0.803922, 1),
  `falloffEndColor` (0.498039, 0.498039, 0.498039, 0.5), `falloffParms`
  (0.005882353, -0.1764706, ...); name hashes (section 4) 0x3D05A1F2,
  0x6B1DA6FA, 0xBDDE5CF5. VERIFIED.
- Drawn (DestColor, SrcColor) (section 8), the framebuffer comes out times
  twice the colour: about 1 (0.996) within 30 units of an opening, rising
  to 1.62 from 200 units on, so the outside seen through a doorway from
  deep inside is brightened. The weight's direction is VERIFIED (the
  constants). The intent, an eye adapted to the dark, is INFERRED.

vcod draws such a material (`Material::dist_falloff`) through the stage
pipeline's `Multiply2x` variant, (Dst, Src) on the colour with the
destination alpha kept, the falloff in `StageParams::falloff` applied in
`shader.wgsl`'s `vs_stage`. Trap: drawn as the alpha blend, the white
colour map at alpha 1 paints every doorway white.

### 9.5 The material census

`renderer::cod4_census` (client tests, `COD4_DIR`) takes every world and
static model surface of the 21 maps and compares what its draw
technique's state bits (section 8) and set name (section 4) say retail
draws with what vcod's pipelines draw for its compiled material: blend,
premultiply (8.1), depth write, alpha test, cull, polygon offset, the
vertex shader's colour (distance or angle falloff, eye offset, feather),
fog and lighting, and a lit set's normal, specular, probe and detail
inputs (9.6). 100 combinations over 285304 surfaces; a differing
combination fails unless the allow list names its set and reason.
VERIFIED (census). It also holds vcod's sort to the blended draws'
`sortKey` order (9 to 48 on these maps). VERIFIED (census). What it made
vcod change:

- Light shafts and hotspots, `wc_unlit_falloff_add` (139 surfaces) and the
  static models' `mc_effect_*falloff_add*` (323):
  `vertcol_simple_fog_foa.hlsl` (mp_crash) turns the normal into the
  world, takes `c = dot(normalize(vertex - eye), normal)` and `w =
  saturate(falloffParms.z * c^2 + falloffParms.w)`, and writes the vertex
  colour times `w * lerp(falloffEndColor, falloffBeginColor, w)`, vertex
  alpha unchanged. VERIFIED (bytecode); `*_foa_dtex` and
  `zfeather_foa_nf_eo_dtex` read the same. A sheet seen edge on fades out:
  `wc/ch_godray01`'s `falloffParms.zw` are (2.128, -0.064), so `w` is 0
  below `c^2 = 0.03`. Most draw (InvDestColor, One), 8.1's screen blend;
  `wc/ch_hotspot02` and kin (One, One). Without the falloff they draw at
  full strength as (SrcAlpha, One).
- The add sets' (One, One) draws as (SrcAlpha, One) (8.1): `wc_unlit_add`
  (364 surfaces, the cargo container numbers and lit windows),
  `mc_unlit_add`, the effect sets.
- The `eyeoffset` effect sets (194 static model surfaces, floodlight
  flares and beams): `zfeather_foa_nf_eo_dtex.hlsl` moves the clip
  position's z and w `eyeOffsetParms.x` nearer (15 on
  `mc/gfx_floodlight_beam_godray75`, 20 on the lens flare, 12 on
  `godray80`) and scales x and y by `(w - e) / w`, so the vertex keeps its
  pixel and draws in front of the lamp it sits in. VERIFIED (bytecode,
  constants). vcod moves the vertex `e` nearer along its view ray.
- `wc_distortion_scale_zfeather` (mp_overgrown's `wc/office_brickglass`,
  20 surfaces). Techniques 5 and 6 (`distortion_scale_zfeather.hlsl`)
  sample the colour map at the screen position bent by the normal map,
  under an opaque state; technique 4, which `draw_state` reads, is a plain
  `vertcol_simple`. VERIFIED (bytecode). That the emissive technique (5)
  is the one drawn, its colour map the resolved frame, is INFERRED
  (`TECHNIQUE_EMISSIVE`). Technique 5's vertex shader is the effects'
  (cod4-effects.md 17) with the tangent read off the vertex (`v4`, decoded
  by `(1/127, -1)`), the binormal `tangent x normal` (`v3`), and the clip
  z passed on for the depth test. Its pixel shader writes the copy at the
  bent lookup where the copy's `floatZ` there is not nearer than that z,
  else at the plain one, times the vertex blue. VERIFIED (bytecode,
  mp_overgrown's zone, `--example techset_shaders mp_overgrown
  wc_distortion_scale_zfeather`). vcod: `renderer::cod4_worldfx` draws the
  stage past the frame's split through `vs_world_distort` and
  `fs_world_distort` (`shader.wgsl`) over `crate::scene_copy` and the soft
  particles' depth, the map's tangent stream in vertex buffer 1; under
  `r_distortion` 0 it draws none, as retail skips a technique that needs
  the copy. `cod4_live_overgrown_glass_bends_the_scene` joins
  vcod-server's war on mp_overgrown, looks through the panes at the bricks
  (cod4-effects.md 17) and checks the glass bends the frame against
  `r_distortion` 0. VERIFIED (the test, ours).
- The `zfeather` effect sets on world surfaces and static models (287
  surfaces: the floodlight beams, lens flares and god rays of
  `mc_effect_zfeather_falloff_add_nofog*`): `zfeather_foa_nf_eo_dtex.hlsl`
  and `zfeather_add_nf.hlsl` (mp_crash) fold `saturate(w *
  featherParms.x)` into the vertex alpha and multiply colour and alpha by
  `saturate(|abs(floatZ) * featherParms.x - w * featherParms.x|)`.
  VERIFIED (bytecode). vcod: `cod4_worldfx` draws a blended stage of such
  a set past the split through `fs_stage_feather` (the alpha), `_rgb` (the
  colour too, for (One, One) and colour multiplies) or
  `fs_stage_premul_feather`, reading the soft particles' depth; the near
  fade runs per pixel on the view depth, not per vertex. A stage sorted
  before the split, or under `r_zFeather` 0, draws plain.
  `cod4_live_crash_floodlight_beams_feather_and_a_tracer_draws_its_corkscrew`
  faces a mp_crash lens flare on the live path and checks it fades against `r_zFeather` 0. VERIFIED
  (the test, ours).
- The `nofog` sets keep `Material::nofog`.

The allow list (`ALLOWED`), what vcod still draws unlike retail:

- Material stubs (`,mc/lambert1`, 55 static model surfaces on 7 maps):
  the material lives in another zone, which the map load does not read.

`cod4_weapon_and_effect_materials_draw_as_retail` allows no weapon or
entity set past those (`ENTITY_ALLOWED` is empty: the entity passes bind
the probes, 9.7), and no effect.

`wc_ambient_t0c0` (119) draws the colour map times the vertex colour.
`vertcol_shaded_fog.hlsl` lerps that to `materialColor.rgb` by
`materialColor.a`, and the alpha is 0 in the world's passes:

- `materialColor` is not a material's constant but code constant 0x28 (an
  argument of type 5 onto c1), and no material of the 21 maps or
  `common_mp` holds one of that name. VERIFIED (bytecode and arguments,
  mp_creek; the zones).
- A code constant lies at + 0x800 + 16 times its index in the command
  buffer's source state (0x63b6e0). Constant 0x28 has two writers, both
  on the global state at 0xd53f5f0: the render command handler 0x6136e0
  (0x6136f9-0x61371c) and 0x633a00, which stores ones
  (0x633a5f-0x633a76). VERIFIED (the instructions).
- A world pass sets its state up anew: 0x633430 clears it and copies 0x430
  bytes from the view's input at `GfxViewInfo` + 0x6380 (0x649af2,
  0x64ad91) onto + 0x800, and keeps constant 0x28 as copied (index 0x20
  up, 2 in the table at 0x6afde8). VERIFIED (the instructions,
  0x63343c-0x6334ab).
- No store reaches the view input's + 0x280, and the views lie in the
  executable's zeroed data (0xcedc500, `imul 0x19ec0` at 0x5f64f0), so the
  constant is (0, 0, 0, 0) and the lerp keeps the colour. INFERRED (the
  absence of a store).

### 9.6 Normal, specular and detail maps

The pixel shader of `wc_l_sm_r0c0n0s0`'s technique 8,
`lm_sun_r0c0n0s0_sm3.hlsl` in mp_crash's zone; its vertex shader
`lm_sun_s_tc0n0_sm3.hlsl` passes the normal, tangent, binormal
(`cross(normal, tangent)` times the vertex's sign) and eye-relative
position. VERIFIED (bytecode, `--example techset_shaders`,
`tools/re/d3d9dis.py`). With `A`, `B`, `x`, `y` as in 9.2:

- The normal map's alpha and green decode as the direction does: `nx =
  4.08 n.a - 2.08`, `ny = 4.0645161 n.g - 2.0645161`.
- Light `= A.rgb / |(nx, ny, 1)| + B.rgb * saturate((x nx + y ny + 1) /
  (|(x, y, 1)| |(nx, ny, 1)|))`: `B` by the cosine between the lightmap's
  direction and the normal, `A` by the normal's z. A flat normal gives
  9.2's light.
- World normal `normalize(N + nx T + ny B)`; sun diffuse `primary.r *
  saturate(dot(sunPosition, n)) * sunDiffuse`.
- Specular, `v` the normalized eye-to-surface vector and `r = v - 2 (v .
  n) n`: `primary.r * saturate(exp((dot(r, sunPosition) - 0.99925) *
  (exp2(9.3775177 spec.a) + 7))) * envMapParms.w * sunSpecular`, plus the
  reflection probe's cube at `r`, mip `6 - 8 spec.a`, times its alpha; the
  sum times `spec.rgb` and the fresnel `lerp(envMapParms.x, envMapParms.y,
  (1 - |v . n|)^envMapParms.z)`.
- Colour `= colorMap * vertex rgb * light + specular`, then the fog.

`lm_sun_r0c0d0n0s0_sm3.hlsl` (`wc_l_sm_r0c0d0n0s0`) adds the detail map
first: `(detailMap(uv * detailScale) + colorMap - 0.5) * vertex`, as
CoD2's `_dtl`. VERIFIED (bytecode). A set's last name part says which maps
it reads: `n0` normal, `s0` specular (and the probe), `d0` detail
(`vcod_cod4::techset::classify`). INFERRED (the sets' shader names).

`R_SetSunConstants` stores `sunDiffuse` as the sun's colour and
`sunSpecular` as it times `r_specularColorScale`. INFERRED. Where that
colour comes from: 9.6.1.
`r_specularColorScale` (name at 0x705180) registers 1: the 1.0 stored at
0x62a89e ahead of the call at 0x62a8f6. INFERRED (instruction order).

vcod: every lit world set's `PhongLit` carries `Cod4Lit` (normal map,
`envMapParms`) and the specular and detail switches; `cod2_world.wgsl`'s
`cod4_lit` runs the arithmetic above, the probe as 9.7 binds it. Gate:
`cod4_normal_and_specular_mapped_surface_matches_the_hlsl`. The census
(9.5) checks each lit set's inputs.

#### 9.6.1 The sun's colour is `GfxWorld::sunLight`'s

- 0x5fac70 copies 0x10 dwords from the `GfxLight` that `[0xcc9a320] +
  0xc8` points to into the frontend data at + 0x11e6d0. VERIFIED (the
  instructions, 0x5fac70-0x5fac8f). That `0xcc9a320` is `rgp.world` (a
  levelshot reads the map name at its + 4) and + 0xc8 (200) is
  `GfxWorld::sunLight`, the pointer the zone walk follows there, is
  INFERRED.
- Script overrides then replace parts of the copy: three floats at + 4
  when the byte at 0xcc9f365 is set, three at + 0x10 when 0xcc9f366 is,
  from a lerp (0x5fabe0) when 0xcc9f367 is also set. VERIFIED (the
  instructions, 0x5fac91-0x5fad1b). That these are `setSunLight` and
  `setSunDirection` is INFERRED.
- 0x5f9700 reads that copy through the frontend pointer at backend +
  0x428: the four floats at + 0x10 into + 0x230 (`sunPosition`), the
  colour at + 4 into + 0x240 with w 1 (`sunDiffuse`), and the colour
  times `[[0xd5695c0] + 0xc]` (`r_specularColorScale`) into + 0x250 with
  w 1 (`sunSpecular`). VERIFIED (the instructions,
  0x5f9700-0x5f97b7). The constant names are INFERRED (9.2's and 9.6's
  shaders read them).
- `GfxWorld::sunLight`'s colour (+ 4) is dimmer than the comworld's
  primary light `sunPrimaryLightIndex`; their directions agree. VERIFIED
  (the zones):

  | Map | `sunLight` colour | comworld primary light | `suncolor` |
  |---|---|---|---|
  | mp_crash | (0.64, 0.5888, 0.5632) | (0.9457, 0.8869, 0.8247) | 1 0.92 0.88 |
  | mp_overgrown | (0.75, 0.7232, 0.5179) | (0.9224, 0.9284, 0.7191) | 0.84 0.81 0.58 |
  | mp_bog | (0.3624, 0.3837, 0.405) | (0.5280, 0.5619, 0.6294) | .68 .72 .76 |
  | mp_backlot | (0.575, 0.529, 0.506) | (0.9244, 0.8792, 0.8341) | 1 0.92 0.88 |

  On each map `sunLight`'s colour is worldspawn's `suncolor` times one
  factor (0.64, 0.893, 0.533, 0.575). VERIFIED (the zones). No single
  worldspawn key (`sunlight`, `diffusefraction`, `sunRadiosity`) gives
  that factor, so the map compiler computes it. INFERRED.
- The scene's light array takes the same copy: 0x602cd0 writes
  `GfxWorld::sunLight` over the sun's slot, and every other slot copies
  its `ComPrimaryLight`. VERIFIED (the instructions, 0x602d9b-0x602db7;
  3.5.2).

The same `sunDiffuse` lights the world's `lm_sun` (9.2), static models
and entities (3.3). vcod's `MapSun` takes `GfxWorld::sunLight`'s colour
and the primary light's direction (`vcod_cod4::mapworld`). Gate:
`cod4_renderer_builds_and_draws_without_validation_errors` checks
mp_crash's sun and the light sets an entity drew under.

#### 9.6.2 A blended layer's alpha scales its bend

- A `b0` set's shaders multiply `(nx, ny)` of 9.6 by the layer's alpha, colour map times
  vertex, before anything reads them: the lightmap's cosine and `1 / |(nx, ny, 1)|`, the
  world normal for the sun, a spot, an omni and the reflection, and technique 22's light.
  So a layer that fades out also loses its relief. `r0` and `t0` do not. VERIFIED
  (bytecode of `wc_l_sm_b0c0n0`, `wc_l_sm_b0c0n0s0` and `mc_l_sm_b0c0n0s0` in `common_mp`,
  techniques 7 to 13 and 21 to 23).
- Where it shows: the half faded grounds. On mp_backlot's `me_ground_dirt04_decal` seen
  from above half the picture moves by 2 levels or more, at most by 39; an opaque layer
  hardly moves. VERIFIED (vcod, the bend scaled and whole).
- vcod: `cod4_bend` in `cod2_world.wgsl`, `cod4_normal` in `cod2_model.wgsl`
  (`Cod4Layer::Blended`). On three grounds of mp_backlot the pixels it moves come from 9.4,
  10.2 and 5.7 levels off retail to 7.8, 8.9 and 3.9. VERIFIED (demos in both clients).

#### 9.6.3 `r_lightTweakSunLight`

- A float, 1, 0 to 4, flags 0x280 (a cheat's 0x80), registered at 0x62ad4f. VERIFIED
  (the pushes). `R_LoadWorld` sets it to the map's own `sunLight` (0x60bd6d in 0x60bf60),
  so the 1 is never seen in a map. VERIFIED (the calls).
- The map's own numbers are at `GfxWorld` + 72 (`sunParse`): `ambientScale` + 0x40,
  `diffuseFraction` + 0x50, `sunLight` + 0x54. VERIFIED (0x60bb7e, 0x60bb8a..0x60bb93,
  0x60bd41..0x60bd80).
- A set of the dvar runs 0x60bc30 on the next frame (the modified byte, 0x5f7319). 0x60bb70
  works out the baked part `d = (sunLight - ambientScale) * diffuseFraction +
  ambientScale` from the map's numbers, and takes the dvar for `sunLight` with the
  `diffuseFraction` that leaves `d` as it was; at `d` or less the fraction is 1. 0x602bc0
  scales the sun's colour by `(sunLight - ambientScale) * (1 - diffuseFraction)`, which is
  `dvar - d`. VERIFIED (the instructions). So the lightmaps and the light grid stand and
  `sunDiffuse` alone scales, by `(dvar - d) / (sunLight - d)`, 0 at least.
- vcod: `MapSun::colour_at`; the map's value is the dvar's default
  (`Shell::set_default`), so an untouched dvar changes nothing. Left out: the light a lit
  effect takes from the grid at its start keeps the map's sun.

#### 9.6.4 `r_normalMap` and `r_specularMap`

- Enums, `Flat`, `Unchanged` and `Black`, `Unchanged`, `White`, `Gray` (the lists at
  0x71c64c and 0x71c638), default 1, `Unchanged`, flags 0x80, registered at 0x62a87a and
  0x62a899. VERIFIED (the pushes).
- 0x64bfc0 puts `$identitynormalmap` (0xcc9a29c) in the place of every normal map a material
  binds, and `$black`, `$white` or `$gray` in the place of a specular map. VERIFIED (the
  instructions). It asks for the texture's semantic, so models and the view weapon follow
  too. INFERRED (its one caller binds any material's textures, 0x64c0ce).
- A black specular map leaves no specular: every term of 9.6 carries its colour.
- vcod: `Cod4Options::normal_maps`, `specular` and `white_specular`. Left out: `Gray`, which no
  mod sets.

### 9.7 Reflection probes

- `GfxReflectionProbe` is 0x10: origin, then the cube image at 0xC.
  INFERRED. The walk reads the image there on every stock map. VERIFIED.
- Every probe image is a 64 x 64 A8R8G8B8 cube of seven levels a face in
  the map's zone (section 5). Every world surface's and static model's
  `reflectionProbeIndex` is below the map's probe count (mp_crash 19
  probes, mp_cargoship 47, mp_creek 8). VERIFIED (`mapworld_census`).
- The `s0` pixel shaders read `reflectionProbeSampler` (s1, `dcl_cube`)
  with `texldl` at the reflected view `r`, level `6 - 8 spec.a`, and add
  its colour times its alpha to the sun's specular before the specular map
  and fresnel multiply (9.6, 3.2). VERIFIED (bytecode of
  `lm_sun_r0c0n0s0_sm3`, `lp_i_sun_r0c0d0n0s0_sm3`). A draw binds its
  surface's or static model's probe. INFERRED (the field names).
- A scene model's probe (`R_CalcReflectionProbeIndex`, 0x6077c0): the cell
  its lighting origin is in (`R_CellForPoint`, 0x607140), then the nearest
  of that cell's probes by squared distance, the first on a tie (`bestDist
  > dist`, from `FLT_MAX` at 0x70af58; 0x607490, probes at `GfxWorld` +
  0xe8 stepped by 0x10). Outside every cell, the nearest of all probes but
  probe 0 (0x607710, from index 1 below `GfxWorld` + 0xe4).
  `R_AllocModelLighting` calls it as it takes a block (0x62ee03) and keeps
  the index at `GfxLightingInfo` + 1 (0x62ee11). VERIFIED.
- The static models' load (0x63ff40) runs the same two functions at the
  model's bounds' centre and stores the index at `GfxStaticModelDrawInst`
  + 0x44. VERIFIED. On all 21 maps every stock static model's stored probe
  is the one `ProbeFinder::at` picks at its lighting origin. VERIFIED
  (`lightgrid_census`).

vcod:

- World: `MapWorld::reflection_probes` holds the cubes with their levels,
  `soup_probes` each soup's probe. World batches split by probe as well as
  material and lightmap (`mesh::build_batches`; every soup probe is 0 off
  CoD4), and a specular set reads its batch's cube as `probes[i]` (the
  tables group's binding 9) at the probe index of its lighting record.
  `cod2_world.wgsl`'s `cod4_specular` samples it through `S_PROBE`,
  retail's state 0x72 (9.11).
  Gate: `cod4_model_shades_its_volume_block_as_the_hlsl_does` (the probe's
  face along `r`).
- Entities and the view model: `vcod_cod4::map::ProbeFinder` picks the
  probe at the lighting origin, `entity_light::pack_cod4` writes its index
  into the light set, and `cod2_model.wgsl`'s `cod4_model` samples it out
  of every probe bound as one cube array (`EntityMaterials::set_probes`,
  the tables group's `ent_probes`). Gate:
  `cod4_entity_set_lights_a_normal_mapped_sphere_as_the_hlsl_does` (a
  two-layer array, layer 1's face along `r`).
- The array takes six layers a probe; wgpu's default limit is 256 layers,
  42 probes. Trap: mp_cargoship has more, so on the default limit the
  array failed to build and every entity bind group with it (1974
  validation errors in a `war` level of the map sweep,
  `cod4-map-sweep.md`). VERIFIED (the sweep, lavapipe). Both devices ask
  for the adapter's own `max_texture_array_layers`, and a probe past the
  device's limit is left out. VERIFIED
  (`entity_material::tests::probes_past_the_layer_limit_leave_a_valid_array`).

### 9.8 Water: `water_l_sun`

- `wc_water`'s lit techniques (7, 8, 14, 15) are all `water_l_sun.hlsl`
  (mp_backlot). The vertex shader passes the texture coords, eye-relative
  position and fog; the pixel shader reads `normalMapSampler`,
  `reflectionProbeSampler` (a cube), `waterColor`, `envMapParms`,
  `sunPosition` and `sunDiffuse`, no colour map and no lightmap. VERIFIED
  (bytecode, `--example techset_shaders mp_backlot wc_water`,
  `tools/re/d3d9dis.py`).
- With `v` the normalized eye-to-surface vector and `N(uv)` the normal
  map's red. VERIFIED (bytecode):
  - coords move to `uv + (0.5 - N(uv / 2)) v.xy 0.0234375`;
  - height `h(uv)` is three octaves, `N` at `uv`, `3.7 uv`, `13.69 uv`
    weighted 1, 0.6, 0.36 (`defi` 3, `rep`);
  - normal `normalize(h(uv + (1/256, 0)) - h(uv), h(uv + (0, 1/256)) -
    h(uv), 1)`; `r = v - 2 (v . n) n`;
  - reflection: the probe at `(r.x, r.y, |r.z|)` times its alpha times 4,
    saturated; `f = saturate(lerp(envMapParms.x, envMapParms.y, (1 - |v .
    n|)^envMapParms.z))`;
  - colour `lerp(waterColor n.z, reflection, f) + (f max(r . sunPosition +
    0.00075, 0))^64 sunDiffuse envMapParms.w`, then fog; alpha the vertex
    alpha.
- No time constant reaches the shaders: the water moves through its normal
  map, the runtime `watersetup` image (section 5), rebuilt from the
  material's `water_t`. INFERRED (`R_SetPixelSamplerFromMaterial` uploads
  a water map's texture before binding it).
- The zone stores `water_t`'s spectrum, `H0` (M x N complex) and `wTerm` (M
  x N), inline; all 21 maps' water materials carry it, square and a power
  of two. VERIFIED (`mapworld_census`). Every stock water material carries
  `waterColor` and `envMapParms` (mp_backlot's `wc/day_water_mud`: (0.4,
  0.35, 0.3, 1) and (0, 0.45, 4, 2.5)). VERIFIED (`cod4_census`).
- 1.7's frequencies at time `t` (0x616240): `t` times the double
  162.9746551513672 (0x70b208) stored as a float; each texel with a
  non-zero `wTerm` at phase `(int)(wTerm * that)` under the truncating
  control word, `& 0x3ff`; its `H0` real part times the sine table at `(p
  + 255) & 0x3ff`, its imaginary part at `p`. VERIFIED (0x616240-0x6162dc).
- Then an FFT of each row and, transposed, each column (0x616370, `_FFT`
  at 0x56f2f0, tables at 0xd4f4100 and 0xd4f3900). VERIFIED (the calls).
  That `_FFT` is CoD2's radix-4-first transform is INFERRED.
- The pixels (0x616420): the magnitude, stored, times the stored `1 / (M
  N)`, 1 past 1, times 255.99899 (0x70b5c8, a double), truncated.
  VERIFIED (0x616420-0x61655c). The mips box-filter as CoD2's. INFERRED
  (the mip build). The time is the scene's `floatTime` in seconds.
  INFERRED.

### 9.9 The cell walk

- `R_AddWorldSurfacesPortalWalk` is 0x60afd0. It clears the cell bits and
  returns at once under `r_skipPvs` (dvar 0xd56977c, name 0x705f0c). For
  an eye in no cell it adds every cell's surfaces and cull groups against
  the view frustum; in a cell under `r_singleCell` (dvar 0xd5695e0, name
  0x706098, read at 0x60b042) it adds that cell alone; otherwise it calls
  the portal walk (0x60a2f0) and returns. INFERRED (control flow,
  0x60aff6-0x60b094). No pass after the walk marks a cell the portals did
  not reach. INFERRED (the same).
- vcod's cell walk (`vcod_common::vis`) adds two passes after its portal walk
  for CoD1's mp_ship decks. A CoD4 world has to skip both
  (`MapWorld::portals_only`).
- The portal walk queues portals; it does not recurse per path. A cell's
  portals still in view are chopped to its planes and their points added
  to the portal's hull. A portal not yet queued goes on a min-heap keyed by
  its winding's furthest point along the view plane; one already queued
  only gathers the points (and loses its single parent). Each pop opens
  the portal once, through the convex hull of everything gathered, and
  visits its cell. An eye within 1/8 unit of a portal's plane and inside
  its winding enters it unnarrowed. The heap holds 256 (`More than %i
  queued portals`, 0x70031c, beside `r_portalWalkLimit` 0x706100 and
  `r_portalMinRecurseDepth` 0x7061dc). INFERRED (`R_VisitPortals`,
  `R_VisitPortalsForCell`, `R_EnqueuePortal`). The three strings are
  VERIFIED in iw3mp.exe.
- A CoD4 world walks the queue (`WorldVis::walk_queued`). Trap: a
  recursive walk that opens a portal once per path and stops at 8 visits a
  cell spends its budget in mp_overgrown's sky cell (cell 0, 80 portals).
  From the ground floor of the two-storey house at -718.5 -3784.5 -48
  (cell 24), yaw 225, pitch 25, it spent 241 visits before the stair
  hole's portal to cell 21 and drew the upper floor's walls as sky; 103 of
  the views a ring round every spawn looks along hit the cap. The queue's
  walk visits 6 cells from that view and reaches 21. Across 2748 eyes the
  views where a ray's first front face is a soup the walk dropped fell
  from 238 to 235, none new; the rest are sight lines through hedges and
  fences no portal covers. VERIFIED (`vis_rays`,
  `overgrown_stair_hole_shows_the_upper_floor`).
- `R_PortalClipPlanes` is 0x606680. A winding of more than 10 points gets
  the bevel planes alone (`cmp $0xa` at 0x606697). VERIFIED. After the
  side planes it copies the near plane (`dpvsGlob.nearPlane`, read at
  0x606be3), takes the winding's nearest point along it (0x605af0,
  `R_NearestPointOnWinding` by its name) and, when that is past 0, pulls
  the plane's distance in by it (0x606c21-0x606c38), then appends the far
  plane when one is set (0xd065394, 0x606c3f). VERIFIED (the stores). So a
  cell entered through a portal culls what lies nearer than the opening.
- The moved plane is what ends the walk of an eye in a portal, as in CoD2
  (cod2-client-perf.md 9). The near plane starts 0.1 behind the eye
  (0x60ac55, the double at 0x70b040). The visit (0x609f50) skips a portal
  that is an ancestor, has the eye past its plane (over 0) or has no point
  ahead of one of the visit's planes (0x609b70, 0x607230), and only then
  tests the 1/8 unit (0x60a067, -0.125 at 0x70ba40). A portal entered at once
  loses its parent (0x60a0c6). VERIFIED (disassembly).
- 1.7's chop (0x607270) cuts 0.001 inside each plane and drops a winding
  with no point 0.002 past it (0x70af98, 0x70b278). VERIFIED. vcod cuts at
  the plane.
- vcod cuts portals by the moved plane only in the second walk of a view whose
  first does not end, because the rule also loses soups a player would see
  (cod2-client-perf.md 9).
- For surfaces vcod's `walk_queued` keeps the camera's near plane in both
  walks. Moved as 1.7 moves it, a few walls and decals vanish on mp_overgrown
  that only the sky cell (cell 0) lists, below its floor portal at z -64 in
  cell 1, from -568.8 734.8 -116 yaw 45 pitch -20 (soups 2573, 2583, 2595)
  and -815.9 444.8 -112 yaw 225 pitch -20: through portal 99 that cell's hull
  is a sliver 600 units out. Whether 1.7 drops them too needs a retail
  screenshot at those spots; until then vcod keeps them.
- The small-portal rule is CoD2's (cod2-client-perf.md 9).
  `r_portalMinClipArea` registers at 0x62b7f6 (name 0x706174, float,
  default 0.02 from 0x70b880, flags 0, dvar at 0xd569778), help text
  "Don't clip child portals by a parent portal smaller than this fraction
  of the screen area." (0x706118). VERIFIED (disassembly, rodata).
- 0x605fd0 projects the hull through the view-projection: a point under
  0.125 of clip w (0x700be8) leaves the children clipped; otherwise the NDC
  rectangle times 0.25 (0x70b058, 0x606143) under the dvar unclips them,
  and past it the shoelace sum times 0.125 (0x70b038, 0x606226) is held
  against it again. VERIFIED (the compares at 0x606151 and 0x606234, the
  stores of 0 and 1). `R_PortalClipPlanes` (0x606680) calls it whenever
  the dvar is over 0 (0x6066f0..0x606722). VERIFIED.
- The walk (0x60a2f0) then forces the flag on for a portal whose stored
  depth (byte +2) is under `r_portalMinRecurseDepth` (0x60a6ca..0x60a6e0;
  int, default 2, 0 to 100, registered at 0x62b83c, name 0x7061dc, dvar at
  0xd55b0e4) and hands it to the cell visit (0x609f50) with that depth
  plus one. A visit with the flag off lists the cells beyond (0x609ea0)
  instead of queueing portals (0x609fcb). VERIFIED (disassembly). A portal
  keeps the depth of the visit that first queued it, lowered to a later
  visit's when that is shallower (0x60a289, 0x60a2aa); the walk starts at
  depth 0 (the push at 0x60a33c). VERIFIED.
- In vcod a portal the eye stands in is entered at the visit's depth plus one,
  where 1.7 adds one to the portal's own stored byte. INFERRED (the push at
  0x60a0b9).
- No stock map script sets a cull distance (`setCullDist`, configstring 6,
  `R_SetCullDist`): mp_crash's, mp_creek's, mp_crossfire's and
  mp_overgrown's rawfiles have none. VERIFIED (the zones). The far plane is
  then `r_zfar`, 0 by default, and the walk has none: a view across the
  map draws to the map's edge in 1.7 too. INFERRED (`R_GetFarPlaneDist`,
  `R_SetupDpvsForPoint`).
- The heavy views are long views, not over-marking. mp_crossfire's
  heaviest 5% of spawn views (110k triangles, 2.9k soups, 16 cells against
  a median of 25k) look along the main street from the east end (5232 -888
  240, yaw 225 and 270): 22 to 24 cells, 554 static models at the 9.10
  picks (80k of the 150k triangles), each under its `cullDist` (1000000
  for these). 1.7's rules draw the same set except the near plane.
  INFERRED (`cull_census`, cod4-client-perf.md 1: vcod's walk against this
  section's and 9.10's rules).
- With vis off the renderer draws every static model at LOD 0; with it on,
  at the 9.10 picks. The trees that change between the two modes change
  LOD, not visibility. VERIFIED (renderer `cull`; the same view's walk
  misses nothing).
- The white rectangle on mp_overgrown (-1553 -3414 -61, yaw 61) is a
  static model, `com_barrier_tall1` at -1418 -3317.5 -139
  (`mc/mtl_barrier`, `mc_l_sm_r0c0n0s0`; its maps `barrier`,
  `barrier_norm` and the composite spec map all decode). The first ray
  hits it in both vis modes. VERIFIED (`vis_rays` scratch picks). Through
  the live draw path (lavapipe, `cod4_live`'s harness) it is textured and
  lit to about 0.87 of white before the vision set: the light grid gives
  (50, 52, 43) below and up to (71, 74, 66) above, the sun's colour (0.92,
  0.93, 0.72); mp_overgrown's film tweak then clips it to white, with or
  without the specular. VERIFIED (the scratch frames). Whether retail's
  barrier is as bright is pending a retail screenshot at that spot.

### 9.10 Static model LODs and `cullDist`

- `R_UpdateLodParms` is 0x5fadf0. The LOD origin is the view origin (the
  locked one under `r_lockPvs`); the rigid ramp is `scale =
  r_lodScaleRigid * f`, `bias = r_lodBiasRigid * f`, `f` the refdef's
  float at +0x14 (`tanHalfFovY`) times the double 2.118673086166382 at
  0x70b220. VERIFIED (0x5fae2f-0x5fae7f: the `fmul` by 0x70b220, the
  stores to +0xc and +0x10). `r_lodScaleRigid` is the dvar at 0xd569790,
  `r_lodBiasRigid` at 0xd56972c. VERIFIED (their registrations store
  there, 0x62a2ac and 0x62a314). The corrected copy the static model
  passes read is 0xcc9f32c: origin, then rigid scale at 0xcc9f338 and bias
  at 0xcc9f33c. VERIFIED (0x5faeac, 0x63b3da, 0x63b3ea).
- The entities' ramps are of the same `f`: 0x5fadf0 makes a second pair of
  `r_lodScaleSkinned` and `r_lodBiasSkinned` (0xd569724, 0xd569638), and the
  entity path picks one by the model's byte +7 (0x604e7e..0x604eb2). VERIFIED (the
  instructions). At the defaults both are `f` and 0, 4/3 of the true distance at
  80 degrees across 4:3 and 1 across 16:9. vcod: `LodView::new`, off the rigid pair.
- The camera's static model pass (0x63ac70) takes every placement the
  cell walk marked and computes `d = |origin - lodOrigin| * scale + bias`
  (`GfxStaticModelDrawInst` origin +4). VERIFIED (0x63adb2-0x63ae29). A
  placement with `d` at or past its `cullDist` (+0) is unmarked and not
  drawn. INFERRED (compare and jump at 0x63ae31-0x63ae3d). Under it, `d /
  scale` (the placement's scale, +0x34) picks the first of the model's
  `numLods` (`XModel` +0xc4) whose `lodInfo[].dist` (from +0x28, 0x1c
  apart) is greater; with none the placement is unmarked. INFERRED
  (0x63aed8-0x63af35). This pass has no test for a distance of 0, unlike
  `XModelGetLodForDist` (0x5911c0), which the entity path calls
  (0x604ebd). INFERRED (the same).
- vcod: each placement's every LOD is a run of soups inside its cull group
  (`MapWorld::static_lods`); the renderer's cull keeps the run
  `StaticLod::pick` names at `mapworld::cod4_lod_ramp`'s ramp. The
  `vc_shadows` casters and an unculled view (F4 off) draw LOD 0 alone; the
  sun shadow casters take the camera's picks (3.6). At the war spot on
  mp_crossfire the live client draws 133671 triangles instead of 263289.
  VERIFIED (`tools/cod4_perf.sh`). The sun shadow pass's own loop: 3.6.

### 9.11 The sampler state byte

`MaterialTextureDef::samplerState` (+6): bits 0 to 2 the filter, bits 3 and
4 the mip filter, 0x20, 0x40 and 0x80 clamp u, v and w. `R_SetSampler`
(0x6324a0) looks the low five bits up in a table of 24 device states
(0xd584010) that `R_SetTexFilter` (0x631740) builds. VERIFIED (the
disassembly).

- With `max` the card's limit under `r_texFilterAnisoMax` and `min`
  `r_texFilterAnisoMin` under `max` (VERIFIED, the disassembly):

  | filter | sampled |
  |---|---|
  | 1 | nearest texel |
  | 2, no mip filter | linear |
  | 2, with one | linear, `min` anisotropy |
  | 3 | the larger of `min` and 2, under `max` |
  | 4 | the larger of `min` and 4, under `max` |

  An anisotropy of 1 is plain linear.
- The mip filter goes through the table at 0x6af7ac by
  `r_texFilterMipMode`: Unchanged keeps none, nearest and linear (0, 1, 2),
  Force Trilinear makes both linear, Force Bilinear both nearest, and
  `r_texFilterDisable` none and the nearest texel for all. VERIFIED (the
  table's words, the disassembly). Its default is 0, flags 0x80 (0x629fb6). The view
  weapon's reflections stay smooth under it all the same. VERIFIED (a demo in the 1.7
  client). Perhaps the probe's state byte, the same before and after, is not set again.
  INFERRED. vcod keeps the probe's own filter.
- The level is the device's: the states set are the filters, the anisotropy,
  the address modes and the mip bias (0x633360, state 8). The bias is
  `r_texFilterMipBias` (0xd569714 to 0xcc9d0d4), 0 by default. VERIFIED (the
  disassembly). So a nearest mip filter reads level `round(log2(texels a
  pixel))`, where the image has that level. INFERRED (Direct3D's rule; the
  HUD's pictures agree).
- Of the 7222 colour maps the stock zones' materials name, 5283 are filter 3
  with nearest mips, 1758 filter 3 with linear ones, 33 filter 4, 132 filter
  2 and 16 filter 1, neither with mips. 108 images of filter 2, icons and
  effects, carry mips in their files all the same.
  Three backdrop materials (`mtl_facade_building_*`) are filter 1.
  VERIFIED (a walk of the 21 maps, `common_mp` and `ui_mp`).
- The reflection probe's sampler is state 0x72, linear with linear mips,
  u and v clamped (0x646157, 0x646d39, 0x6489be, 0x655410), a lightmap's
  0x62 (0x631f04). VERIFIED (the pushed constants).
- vcod: `Filters::cod4` holds one filter for each byte the stock maps use,
  `Handle::filtered` puts a texture's on its image handle, and a colour map
  without a mip filter loads without mips. wgpu takes anisotropy only with
  linear mips, so a texture of filter 3 or 4 blends its mips whatever its
  byte says, unless `r_texFilterAnisoMax` is 1. The world's plain stages and
  effects share the common byte's filter (3, nearest mips), but for the clouds
  of filter 4 (cod4-effects.md 5). The HUD draws flat, so it leaves out the
  anisotropy and keeps the nearest mip (`TexSamplers::hud`).
- The water's height map says filter 2 without mips; vcod reads it with
  mips.

### 9.12 `r_fullbright`

- A switch, 0, flags 0x80 (a cheat), registered at 0x62a0bc. VERIFIED (the pushes).
- With it 0x633250 makes every light type's technique 4 (`unlit`) in place of 7 to 13; no
  point light is added to a surface (0x61a641) and the glow is off (0x63b7f0). VERIFIED (the
  instructions).
- The mode it sets (0xd584070 to 1) sends the frame to a draw of its own (0x64b7bc to
  0x649aa0), past 0x64b3a0, whose 0x64ad20 alone runs the post effects. VERIFIED (the
  calls). So the vision set's film is off too: mp_crash's ground reads 116 110 103 in retail,
  where the film would make it 143 159 165. VERIFIED (a picture of both clients, one demo).
- Technique 4 of the lit sets is `vertcol_shaded_fog.hlsl`: `lerp(fogColor, colour map *
  vertex colour, fog)`, the alpha both alphas' product; `materialColor`'s alpha would
  blend that colour in; it is taken as 0, as the pictures show no tint. A set with a detail
  map reads none in it. VERIFIED (bytecode of `wc_l_sm_r0c0`; the shader's name in the `r0`,
  `b0`, `t0`, `d0`, `n0` and `s0` sets of mp_crash, mp_backlot and mp_cargoship).
- The fog stays on.
- vcod: the lit shaders take light 1 and no specular (`unlit` in `cod2_world.wgsl`,
  `cod4_switches` in `cod2_model.wgsl`). Left out: the water sets, whose technique 4 is a plain
  colour map, keep their own shader.

## 10. Open

- The vertex layer data.
- Entities marking their primary light used for the spot history (3.5).
- The census's allow list (9.5): material stubs.
- Water: the sampler state retail sets on the height map and the probe
  (9.8). Fog and vision sets: section 11.
- Collision: nothing open here (cod4-collision.md).

## 11. Fog and vision sets

What a level draws over its surfaces: the exp fog of configstring 9 and
the film tweak and glow of the vision set configstring 824 names
(`vcod_cod4::look`, the client's `cod4_look`). How `setExpFog` and
`visionSetNaked` write the two slots: `cod4-gsc.md`.

### 11.1 Fog

- Configstring 9 reads `<start> <density> <r> <g> <b> <ms>`, the density
  `ln 2 / halfwayDist`: the prematch capture's `500 0.000198042 0.501961
  0.501961 0.45098 0` for mp_crash's `setExpFog(500, 3500, ...)`.
  VERIFIED (capture; `cod4-gsc.md`).
- The cgame turns the colour into bytes (`v * 255` rounded to nearest)
  and reads fog off when no second token follows the first, the first
  then being the fade out in ms. INFERRED (`CG_ParseFog`).
- `R_SetFrameFog` (0x63db00) stores `fogColor` from the colour bytes and
  `fogConsts` (0, 1, -density, start * density), the start at +0xc, the
  density at +0x10. VERIFIED (0x63db2f-0x63dbdf: the `fldz`, `fld1`,
  `fchs` and `fmul` stores to code constants 0x2a and 0x29). The other
  arm, taken when `r_fog` (0xd569848) reads 0, stores `fogConsts` (0, 1,
  0, 0). INFERRED (the branch at 0x63db09).
- Every fogged world technique's vertex shader computes `fog =
  saturate(exp2((d * fogConsts.z + fogConsts.w) * log2 e))`, `d` the
  eye-relative position's length; the pixel shader writes `lerp(fogColor,
  colour, fog)`. The colour keeps `exp(-density * (d - start))` of itself
  past `start`, all of it nearer, half at `start + halfwayDist` (mp_crash:
  4000 units). VERIFIED (`wc_l_sm_r0c0`'s `lm_tc0_sm3.hlsl` and
  `lm_r0c0_sm3.hlsl` bytecode, `--example techset_shaders`,
  `tools/re/d3d9dis.py`).
- The sky is never fogged: `wc_sky`'s `sky.hlsl` reads no `fogConsts`.
  VERIFIED (bytecode). A `nofog` set's shaders read none either (9.5).
  VERIFIED.
- A new fog fades from the drawn one over its time, lerping start,
  density and colour bytes on the cgame's clock; the first fog, or one
  while the drawn density is 0, snaps. INFERRED (`R_SwitchFog`,
  `R_UpdateFrameFog`). vcod fades the colour as floats.
- `r_fog` defaults to 1. INFERRED (its registration).
- Census (`tests/look_census.rs`): 19 of the 21 stock maps' scripts set a
  fog; mp_cargoship's call is commented out and mp_killhouse has none.
  mp_strike spells its colour as `233/255`. VERIFIED (the zones).

### 11.2 Vision sets

- The vision files are rawfiles `vision/<name>.vision`: 97 in
  `common_mp`, among them `default`, `mpintro` and the first sixteen
  maps'; mp_broadcast, mp_carentan, mp_crash_snow, mp_creek and
  mp_killhouse carry theirs in their own zone. VERIFIED (the zones).
- `visionDefFields` at 0x727610: sixteen (name, offset, type) rows.
  VERIFIED (the table, `tools/re/cod4_vision_fields.py`):

  | Offset | Field | Type |
  |---|---|---|
  | 0 | `r_glow` | bool |
  | 4 | `r_glowBloomCutoff` | float |
  | 8 | `r_glowBloomDesaturation` | float |
  | 12, 16 | `r_glowBloomIntensity0`, `1` | float |
  | 20, 24 | `r_glowRadius0`, `1` | float |
  | 28, 32 | `r_glowSkyBleedIntensity0`, `1` | float |
  | 36 | `r_filmEnable` | bool |
  | 40, 44, 48 | `r_filmBrightness`, `r_filmContrast`, `r_filmDesaturation` | float |
  | 52 | `r_filmInvert` | bool |
  | 56, 68 | `r_filmLightTint`, `r_filmDarkTint` | vec3 |

- A file is one key and a quoted value a line, keys case-blind and each
  read once; a bool reads `%i`, a float `%f`, a vec3 `%f %f %f`; an
  unknown key (`cg_fov`) is skipped. A missing file reads `default`'s.
  INFERRED (the vision file parse, the raw file read). mp_bloc,
  mp_cargoship, mp_shipment and mp_vacant leave out four glow keys.
  VERIFIED (census).
- Configstring 824 reads `"<name>" <ms>`: `"mpintro" 0` at the join,
  `"mp_crash" 2000` when the prematch ends at level time 19850. VERIFIED
  (capture). The cgame eases to a set named with a time by `sin(frac * pi
  / 2)` on every number, bools taking the new set's at once; the first
  set, or one with no time, snaps; until a set is named it draws
  `default`. INFERRED (`CG_VisionSetStartLerp_To`, `LerpFloat`'s
  `VISIONSETLERP_TO_SMOOTH`).
- Fly mode draws `vision/<map>.vision`, the set the game type names after
  the prematch.
- Configstring 825 is the night channel (`"default_night" 1000` in the
  handshake capture, `cod4-handshake.md`), blended as 824 is. The cgame
  draws it while `CG_LookingThroughNightVision`: the predicted
  playerstate's `weapFlags` 0x40, or weapon state 25 (wear) or 26 (remove)
  inside its weapon's power-up and power-down times. A channel no
  configstring named turns film and glow off. The refdef's glow takes the
  set's `r_glowBloomIntensity0` and `r_glowRadius0`. INFERRED
  (`CG_VisionSetApplyToRefdef`, `CG_LookingThroughNightVision`). vcod
  reads 825 and draws its set while the drawn playerstate's `weapFlags`
  has 0x40 (`cod4_look::night_vision`). The test's addresses and the
  wear and remove states, which 1.7 MP never enters and which hold the
  fade at 1 outside them: cod4-hud.md 25.

### 11.3 The film tweak

- `postfx_color.hlsl` (`code_post_gfx_mp`'s `postfx_color` set): `out = (c
  * colorBias.w + lum) * (colorTintBase + colorTintDelta * lum) +
  colorBias.rgb`, `lum = dot(c, (0.299, 0.587, 0.114))`. VERIFIED
  (bytecode).
- `R_UpdateColorManipulation` (0x5f8e90): `d = max(desaturation,
  1/4096)`, `colorBias = (brightness + 0.5 - contrast / 2, ..., 1/d - 1)`,
  `colorTintBase = darkTint * contrast * d`, `colorTintDelta = (lightTint
  - darkTint) * contrast * d`. VERIFIED (0x5f8ef6-0x5f9062; 0.5 at
  0x70ace8, 1/4096 at 0x70b464). Its other stores are bias (0, 0, 0,
  4095), base 1/4096, delta 0. VERIFIED (0x5f8e9c-0x5f8eec; 4095 at
  0x70b468). The first runs when the film's enable byte is set, the second
  when not; `invert` negates the scale and adds 1 to the bias. INFERRED
  (the branches at 0x5f8e9a and 0x5f8f73).
- The film's fields sit at view info +0x5648 (enable), +0x564c
  brightness, +0x5650 contrast, +0x5654 desaturation, +0x5658 invert,
  +0x565c dark tint, +0x5668 light tint. VERIFIED (same range).
- `R_SetFilmInfo` (0x5f9070) copies the scene's film or reads the
  `r_filmTweak*` dvars (the branch on `r_filmUseTweaks`, 0xd5695d8, at
  0x5f907b; INFERRED), then computes `desaturation *= (1 - desaturation) *
  r_desaturation + desaturation`, `contrast *= r_contrast`, `brightness +=
  r_brightness`. VERIFIED (0x5f9128-0x5f9179). Those three dvars default
  to 1, 1 and 0, so a stock setup draws the set as written. INFERRED
  (instruction order: the values 1, 0 and 1 stored at 0x62c962, 0x62c9bf
  and 0x62ca1c reach the registrations of `r_contrast`, `r_brightness` and
  `r_desaturation`, names at 0x706f04, 0x706f28, 0x706f50).
- mp_crash's film (contrast 1.4, brightness 0.134, desaturation 0.265,
  light tint (1.179, 1.086, 1.024), dark tint (0.7, 1.0215, 1.265)) lifts
  black to -0.066, clamped to 0, and white to the light tint times 1.4
  less 0.066. `mpintro`'s (contrast 1.8, desaturation 1) is the grey
  prematch. VERIFIED (the rawfiles; `look::tests`).
- vcod runs it in the post pass (`post.wgsl`'s `film`) on the display
  value, clamped as the 8-bit target clamps, before vcod's own grade.
  Gate: `post::tests::film_runs_as_retail_postfx_color`.

### 11.4 Glow

- Eight stock maps' sets turn the glow on: mp_bloc, mp_bog, mp_cargoship,
  mp_citystreets, mp_convoy, mp_crash_snow, mp_pipeline, mp_vacant;
  `default` and mp_crash leave it off. Level-0 radii run from 1
  (mp_citystreets) to 25.27 (mp_bog, mp_convoy). VERIFIED (`look_census`,
  which prints each set's cutoff, desaturation, intensity and radius).
- `R_SetGlowInfo` (0x5f9190) keeps the glow at view info +0x5674
  (enable), +0x5678 cutoff, +0x567c desaturation, +0x5680 intensity,
  +0x5684 radius, from the `r_glowTweak*` dvars when `r_glowUseTweaks` is
  set (branch at 0x5f919c), else from the scene. With the intensity not 0
  it stores `glowSetup` (cutoff, `1 / (1 - cutoff)`, 0, desaturation) at
  +0x6630 and `glowApply` (0, 0, 0, intensity) at +0x6640. VERIFIED
  (0x5f921d-0x5f9286).
- `glow_consistent_setup.hlsl` (`code_post_gfx_mp`): four taps at the
  target texel's corners (`uv +- renderTargetSize.zw / 2`), each `c`
  weighted by `saturate(lum(c) - glowSetup.x) * glowSetup.y` times `c`
  through the film tweak's arithmetic (11.3: `colorBias`,
  `colorTintBase`, `colorTintDelta`), averaged, then lerped to its luma by
  `glowSetup.w`; alpha 1. `glow_apply_bloom.hlsl` writes the texel times
  `glowApply.w` under (One, One). The `filter_symmetric_N` sets add N tap
  pairs of `filterTap[i].w * (tex(uv + filterTap[i].xy) + tex(uv -
  filterTap[i].xy))`. VERIFIED (bytecode; the materials' technique 4 state
  bits through `--example techset_shaders code_post_gfx_mp <set>`).
- `RB_GlowFilterImage` (0x651970) scales the radius by the post effect
  target's width over the resolved scene's (target 11 over 4 in the
  render target table at 0xd573eb0, 20 bytes a row, width at +12) and
  calls `RB_ApplyGlowFilter` (0x651860). That scales it by 0.25 again
  (0x70b058), turns it into pixels as `sceneHeight * r / 480` (480.0 at
  0x70ae90), x times the scene pixel aspect (0xcc9d0fc), and lays the
  chain out on the target's own size, the setup its first pass. VERIFIED
  (0x651860-0x651962, 0x651970-0x6519e3).
- The chain (`RB_GenerateGaussianFilterChain`, 0x651310) and its points
  (0x650e70) carry CoD2's constants: 1.3895605 (0x70b6f4), 6.4977503 and
  its square 42.22076 (0x70b6e8, 0x70b6d8, doubles), 0.3295051 (0x70b6f0),
  -0.5 (0x70b0b0), 0.001 (0x70b278). VERIFIED. The rest of the layout
  matches `cod2-materials.md` 9.9. INFERRED (the constants,
  `RB_GaussianFilterPoints1D`).
- The post effect and ping-pong targets are a quarter of the scene. The
  frame runs the film tweak (`postfx_color`, from the resolved scene),
  then the glow from the same resolved scene, then adds it over the film.
  INFERRED (`R_InitRenderTargets`, `RB_ProcessPostEffects`). No sky bleed
  set exists in `code_post_gfx_mp`. VERIFIED (the set list).
- The glow draws while the set enables it and its intensity and radius are
  not 0. INFERRED (`R_UsingGlow`, which also needs `r_glow` and
  `r_glow_allowed`).
- `r_glow` ("Enable glow.", name 0x6ce344) registers at 0x62c669 as a
  bool of `bl`, flags 0x80; `r_glow_allowed` ("Allow glow.", 0x706cec) at
  0x62c5dc of `bl`, flags `ebx`; `r_glow_allowed_script_forced`
  (0x706d34) at 0x62c623 of 0, flags 0x1000. VERIFIED (the pushes ahead of
  each `call 0x56c350`). `ebx` is 1 through that function, so both default
  on and `r_glow_allowed` is archived. INFERRED (as `r_zFeather`'s and
  `r_distortion`'s registrations read, cod4-effects.md 17).

The cutoff decides how much blooms: mp_bloc's 0.23 blooms a third of the frame
at the spawn's view, mp_bog's 0.93 only a fire's brightest flicker.

### 11.5 The tweak dvars

What a script's `setClientDvar` puts in the vision set's place (Promod's "Graphics" page).
VERIFIED (the pushes ahead of each `call 0x56c350` and `0x56c4c0`, 0x62c6b5 to 0x62cc09):

| Dvar | Default | Domain | Flags |
|---|---|---|---|
| `r_glowUseTweaks`, `r_glowTweakEnable` | 0 | switch | 0x80 |
| `r_glowTweakRadius0` | 5 | 0 to 32 | 0x80 |
| `r_glowTweakBloomIntensity0` | 1 | 0 to 20 | 0x80 |
| `r_glowTweakBloomCutoff` | 0.5 | 0 to 1 | 0x80 |
| `r_glowTweakBloomDesaturation` | 0 | 0 to 1 | 0x80 |
| `r_filmUseTweaks` | 0 | switch | 0x80 |
| `r_filmTweakEnable`, `r_filmTweakInvert` | 0 | switch | 0x1000 |
| `r_filmTweakContrast` | 1.4 | 0 to 4 | 0x1000 |
| `r_filmTweakBrightness` | 0 | -1 to 1 | 0x1000 |
| `r_filmTweakDesaturation` | 0.2 | 0 to 1 | 0x1000 |
| `r_filmTweakLightTint` | 1.1 1.05 0.85 | 0 to 2 | 0x1000 |
| `r_filmTweakDarkTint` | 0.7 0.85 1 | 0 to 2 | 0x1000 |

- 0x80 is the cheat flag, so without cheats a player's console moves the film's numbers and
  not the switch that uses them; a server's set passes (`Dvar_SetVariant` tests it for the
  console's source alone, 0x56b373). VERIFIED (the instructions).
- With a `UseTweaks` on, the dvars replace the whole film or glow, under night vision too: an
  enable of 0 turns the vision set's off. VERIFIED (0x5f907b to 0x5f910e, 0x5f919c to
  0x5f91e7).
- `r_glowRadius0`, `r_glowBloomIntensity0`, `r_glowBloomCutoff`,
  `r_glowBloomDesaturation` and `r_glowSkyBleedIntensity0` are keys of a vision file and no
  dvars: the only reference to each name is the table at 0x727610. VERIFIED (a scan of the
  binary). A mod that sets them makes new dvars that nothing reads.
- vcod: `cod4_look::Tweaks`. `r_contrast`, `r_brightness` and `r_desaturation` (11.3) stay at
  their defaults.

## 12. The draw-surf key and the lit list's order

What order 1.7 draws a frame's lit surfaces in, and how vcod's world
batches follow it (`vcod_cod4::drawsurf`, cod4-client-perf.md 33).

### 12.1 The key

A `GfxDrawSurf` is a 64-bit key. Its fields, low bit first, as the code
that packs them shifts and masks them:

| bits | field | packed at |
|---|---|---|
| 0..15 | `objectId` | 0x61a728 (`mov WORD PTR [ecx],bp`) |
| 16..23 | `reflectionProbeIndex` | 0x61a767 (byte 2) |
| 24..28 | `customIndex` | 0x61a72f (`and al,0x1f`, `shl 0x18`, `and 0xe0ffffff`); 0x6216a1 |
| 29..39 | `materialSortedIndex` | 0x6216cd (`and 0x7ff`, `shld`/`shl 0x1d`, `and 0x1fffffff`, `and 0xffffff00`) |
| 40..41 | prepass | 0x621681 (`and 3`, `shl 8` into the high dword, `and 0xfffffcff`) |
| 42..49 | `primaryLightIndex` | 0x61a4be, 0x61a773 (`shl 0xa` into the high dword, `and 0xfffc03ff`) |
| 50..53 | surface type | 0x61a752 (`and 0xffefffff`, `or 0x2c0000`); 0x5f8556 (`and 0xffdbffff`, `or 0x180000`) |
| 54..59 | `primarySortKey` | 0x621642 (`and dl,0x3f`, `shl 0x16` into the high dword) |

VERIFIED (the disassembly's shifts and masks). The field names are
`GfxDrawSurfFields`'s, INFERRED.

- `Material_Sort`'s numbering pass (0x621600..0x6216f9) clears each
  material's key at `Material`+8 and writes `sortKey` (`Material`+5), the
  prepass key (0x6211d0's return), `gameFlags` 0x40 as `customIndex`, and
  the material's place in the sorted list as `materialSortedIndex`.
  VERIFIED (the stores). The list is sorted first by `std::sort`
  (0x640ba0) with comparator 0x621250 (`push 0x621250` at 0x62160f).
  VERIFIED (the push). That the numbering follows the sort is INFERRED
  (instruction order).
- A world surface's key (0x61a450, filling the array at `GfxWorld`+0x2a0
  by surface index) is its material's key with the surface's
  `primaryLightIndex` (`GfxSurface`+0x16) in bits 42..49. VERIFIED (the
  loads and stores). So a world draw surface carries no probe and no
  lightmap in its key.
- The camera walk (0x63c4d0) reads each visible surface's key out of that
  array and marks the primary light it names in a bit set at 0xcff4280
  (`shr eax,0xa`, `and 0xff` on the high dword, 0x63c575). VERIFIED (the
  arithmetic).
- `R_SortDrawSurfs` (0x61a8d0, ten callers) is a quicksort, a selection
  sort under nine entries (0x61abe0), comparing the 64-bit key unsigned,
  high dword first. VERIFIED (`jb`/`ja` on the high dword, `jbe` on the
  low). So a sorted list ascends by sort key, surface type, primary light,
  prepass, material, `customIndex`, probe and object. INFERRED (the bit
  order above). A second sort (0x61aa20, one caller at 0x6368f8) flips
  bits 54..59 before comparing (`not`, `shl 0x16`, `xor`, `and 0xfc00000`,
  `xor`), so sort keys descend there. VERIFIED (the arithmetic). It sorts a
  dynamic light's list (3.7).

### 12.2 The material order

`Material_Compare` (0x621250) as the sort reads it, first difference
wins. INFERRED (control flow):

1. A material with a lit technique (`techniques[7]`, set+0x28) first.
2. Lit: `sortKey` ascending, a lightmapped one (`gameFlags` 0x2) first.
   Unlit: one with an emissive technique (`techniques[5]`, set+0x20)
   first, then `sortKey`.
3. The prepass key (0x6211d0) ascending.
4. A depth writer (`stateFlags` 0x8) first.
5. The lit (else emissive) technique's first pass's pixel shader name
   (`strcmp`).
6. Its pixel constants (0x621200 into 0x64cbf0), for a lit material only
   when it writes depth.
7. Its vertex shader name.
8. Not read on 1.7: the technique set's name and the material's.

- 0x6211d0: 3 when the set has no `techniques[0]` and no `[1]`, 2 with
  `[1]` alone; with `[0]`, 3 when `stateFlags` 0x4, else 1 unless the
  technique's flags (+4) hold 0x4, then 0. VERIFIED (the arithmetic:
  `neg`/`sbb`/`add 3`, `shr 2`/`not`/`and 1`).
- 0x64cbf0 per pass: past the per-primitive (+0xc) and per-object (+0xd)
  arguments, of the stable ones (+0xe) it skips those of a type below 5
  and collects the code constant index (`WORD` at +4) of each of type 5.
  0x64cb30 then skips below 6 and collects type 6 (the material's constant
  at `Material`+0x48 whose hash matches +4, its literal at +0x10) and type
  7 (the literal +4 points to), each by destination register (+2) through
  0x64cae0. VERIFIED (the loads and compares). The comparison: the code
  index counts, the indices, the literal counts, then per literal the
  register and the four floats, smaller first (`fcompp`, `test ah,0x41`
  returns -1). INFERRED (control flow).
- Checked against every stock map's zone, whose world surfaces were sorted
  by materials in this order when the zone was linked (12.3):
  `drawsurf_census` resolves each stub technique set from `common_mp` and
  holds the order's ranks to the zone's material runs. Over the 21 maps
  5750 neighbouring material pairs, all in order (mp_crossfire's 494;
  without the pixel constants 69 of those were out). VERIFIED (the census;
  per-map counts in its output). The comparator reads each set through
  `MaterialTechniqueSet`+8 (`remappedTechniqueSet`) before its techniques;
  vcod reads the set's own, which the census bears out for the stock
  zones. INFERRED.

- Blending has no say in it. mp_vacant's floor paper `wc/me_decal_papers`
  (key 14, alpha tested) covers `wc/me_trash01` (key 12, blended) on the
  same plane. VERIFIED (retail's shot, `vacant_hall`). vcod:
  `materials::sort_of`, the unblended keys 3 and 4 as one opaque sort. In its
  one list whatever has a technique 7 ends at the decals' sort, whatever its key,
  and the emissive stage comes after it.

### 12.3 The world's surfaces and the lit list

- `R_CompareSurfaces` (0x5ff060), the comparator `R_SortSurfaces`
  (0x5ff180) hands its sort (`push 0x5ff060` at 0x5ff208) over the
  0x30-byte surfaces: lit first, emissive, the material's
  `primarySortKey` (high dword `>> 0x16 & 0x3f`), `primaryLightIndex`
  (+0x16), `materialSortedIndex` (bits 29..39), `reflectionProbeIndex`
  (+0x15), `lightmapIndex` (+0x14), `firstVertex` (+4), then the word at
  +8. VERIFIED (the fields it loads). The order of the compares is
  INFERRED (control flow).
- A zone's world surfaces (model 0's run; the brush models' surfaces
  follow it) are stored in that order: on all 21 stock maps the surfaces
  of one (sort key, primary light) group fall into runs of one material
  each, no material's run splits, and within a run probe, lightmap and
  first vertex rise. VERIFIED (`drawsurf_census`). The camera walk visits
  surfaces by index, so the world draws in that order. INFERRED (9.9's
  walk).
- The draw-surf list merge is iw3mp.exe 0x63cce0: of the lists from a
  first index on that hold anything, it takes the lowest primary sort key
  among their heads (`key >> 54 & 0x3f`, 0x63cd7d..0x63cdb8), copies each
  list's run of that key in list order (0x63cc80), and repeats until all
  are empty; a lone list is copied whole (0x63ce24). VERIFIED (the
  instructions). The camera's lit stage merges lists 0, 1 and 2 (0x5fa2a6
  pushes the count 3, 0x5fa2d8 the first index 0). VERIFIED.
- List 1's count (0xcff438c) is stored by address only at 0x63b086, in
  0x63ac70; list 2's (0xcff4390) only at 0x607c12, in 0x607800; 0x607c60
  stores the count of a list its caller names (0x607e77). VERIFIED (the
  stores by address). That list 0 is the world's surfaces, 1 the static
  models' and 2 the scene entities' (brush models among them) is
  INFERRED, so per key the world draws first, then static models, then
  entities. The static models' list is sorted by the key
  (`R_SortDrawSurfs`). INFERRED.

## 13. Dynamic entities

A map's physics props (bottles, cans, cinder blocks, crates, tyres,
fruit, plates, televisions) are its clip map's dynamic entities. They are
not script entities and not static models: each client loads, draws,
pushes and breaks its own copy. Addresses are `iw3mp.exe` 1.7's (md5
`8c40cde102a9d8297a8674cb149f96ed`) unless named `cod4_lnxded`, read
with `objdump`; `vcod_cod4::dynent` is vcod's.

### 13.1 Where they live

- `clipMap_t` holds two lists: the counts as two u16 at +244, the
  `DynEntityDef` lists at +248 and +252, then in block 1 the runtime
  poses (0x20 each, +256), clients (0xC, +264) and collision links
  (0x14, +272) per list (cod4-fastfile.md, `col_map_mp`). VERIFIED (the
  walk). The client keeps the counts at 0x14099b4, the def lists at
  0x14099b8, the poses at 0x14099c0, the clients at 0x14099c8 and the
  links at 0x14099d0, two each (0x48d017..0x48d055). VERIFIED (the
  loads).
- `DynEntityDef`, 0x60: `type` (+0), the pose (+4: a quaternion x, y, z,
  w, then the origin), the xmodel (+0x20), two u16 brush model indices
  (+0x24, +0x26), `destroyFx` (+0x28), `destroyPieces` (+0x2c, an
  `XModelPieces` of 0x10-byte model pieces), `physPreset` (+0x30),
  `health` (+0x34), a `PhysMass` (+0x38..+0x5b) and `contents` (+0x5c).
  The handles and the pose are VERIFIED (the walk and `dynent_dump` on
  every stock map); the copy of +4..+0x1f into the pose is VERIFIED
  (`rep movs` of 7 dwords at 0x48d06a); the health read is VERIFIED
  (0x48d080); the quaternion's w last is VERIFIED (0x561100 builds the
  axis's first row as `1 - 2(y y + z z), 2(x y + z w), 2(x z - y w)`);
  `contents` is VERIFIED (tested against the walk's mask at 0x48ff57 and
  0x48d4b1).
- The type table (0x6bdb70, 8 bytes a type): `invalid` 0, `clutter` 1,
  `destruct` 2. Its byte 4 sets client flag 1 at load (0x48d088), byte 6
  lets a blast or a round push it (0x48e967, 0x48e2f7), byte 7 lets them
  damage it (0x48eaac, 0x48e359): `clutter` 1, 0, 1, 0; `destruct` 1, 0,
  1, 1. VERIFIED (the bytes and the tests).
- The census (`dynent_dump`, every `mp_` zone): only list 0, the model
  list, holds anything; no def names a brush model, an `XModelPieces` or
  a non-zero `PhysMass`; `contents` is 1, 0x10 (the televisions' 81) or
  0x11. mp_crash 498 clutter and 18 destruct; mp_shipment the most,
  1901; mp_crossfire 957 and 92. The destructibles are watermelons (10
  health, `props/watermelon`), televisions (`com_tv1_screen`, 1,
  `explosions/tv_explosion_mp`), copy paper boxes (200,
  `props/copypaper_box_exp`) and plates (75, no effect). Their presets
  are the map's or, named `,bottle_plastic` and kin, `common_mp`'s.
  VERIFIED (the census).

### 13.2 Load and draw

- `DynEntCl_InitEntities` (0x48d000) runs from 0x4402f3 (in 0x43fad0)
  and from `CG_MapRestart` (0x44b350, which prints `CG_MapRestart`;
  its call at 0x44b3eb), which the `n` and `B` server commands reach
  (0x44c12e, 0x44c31a). VERIFIED (the calls and the jump table at
  0x44c530). It sets each pose
  copied from its def, the client's body handle 0, its flags 2 (drawn),
  or 3 with the type's byte 4, its health the def's; then each is linked
  (0x48c9a0), which sets the pose's +0x1c to the model's radius
  (`XModel` +0xa8, 0x48c9d0) and links its bounds turned by the pose.
  VERIFIED (the stores). That flag 2 is drawn is INFERRED (the break
  clears both, 0x48de69).
- A body is made on a dynent's first push only (`DynEntCl_CreatePhysObj`
  0x48dca0): `Phys_ObjCreate` in world 0 (cod4-gsc.md 3.6) at the pose
  at rest, then 0x490240 gives it the model's `physGeoms` through
  `Phys_ObjSetCollisionFromXModel` (0x5a5710), else a box on the model's
  bounds (0x48fd00, 0x5a5240) or, with the preset's +0x28 byte set, a
  cylinder on them (0x5a54a0). VERIFIED (the calls). No stock dynent
  preset sets the byte. VERIFIED (`phys_dump`). The bounds box takes no
  flat-axis widening: that is in 0x5a5710's own no-geom path
  (0x5a587a), which 0x490282 does not take. INFERRED.
- Each frame `DynEntCl_ProcessEntities` (0x48d110, called from 0x5fa38d)
  copies a woken entity's body state into its pose (0x5a6ec0 in world
  0), destroys the body when its `+0x18` bit 2 is set
  (0x48d16d..0x48d180), relinks one whose origin moved past 0.01
  (0x55f4d0 with 0x6df494), then calls 0x5a6d50 with world 0 and
  `cg.time`. VERIFIED (the calls). That the bit is ODE's disabled body
  and 0x5a6d50 runs the world to the time is INFERRED (3.6's names).
  World 0's `msecStep` follows 3.6's rule, 17 to 67 ms by its bodies
  awake (cod4-gsc.md 3.6).
  vcod's `DynEnts::advance` does the same in that order: the pose
  (`PhysWorld::pose`), the drop, then world 0 run to the drawn time
  (`PhysWorld::run_to_time`, cod4-gsc.md 3.6.7). The relink is not
  ported: the walks read the pose directly.

vcod lights each drawn dynent from 4 units above its origin, as its other
entities; that is its own.

### 13.3 Blasts

`DynEntCl_ExplosionEvent` (0x48e670) runs after `Ragdoll_ExplosionEvent`
in each explode arm of `CG_EntityEvent` (cod4-gsc.md 3.6): `(local
client, cylinder, origin, inner, outer, direction, scale, inner damage,
outer damage)`. VERIFIED (the pushes at 0x436b58..0x436b79,
0x436c7d..0x436cb6, 0x437249..0x437284, 0x4372d6..0x437311,
0x437361..0x43736f). The two calls per arm, the ragdoll's then this one:
grenade 0x436b3e and 0x436b79, rocket 0x436c75 and 0x436cb6, custom
0x436e24 and 0x436e65, `physicsExplosionSphere` 0x437241 and 0x437284,
cylinder 0x4372ce and 0x437311, jolt 0x437359 and 0x437311 (its jump to
0x4372e6). VERIFIED (the calls). The arms:

| Arm | Inner | Outer | Direction | Scale | Damage |
|---|---|---|---|---|---|
| grenade | 0 | `explosionRadius` | none | 1 | `explosionInnerDamage`, `..OuterDamage` |
| rocket, custom | `explosionRadius` | `explosionRadius` | none | 1 | the same |
| `physicsExplosionSphere` | `u` word 0 | `eventParm` | none | `u` word 1 | 0, 0 |
| `..Cylinder` | the same, level | | none | `u` word 1 | 0, 0 |
| `physicsJolt` | `u` word 0 | `eventParm` | `u` words 1..3 | 1 | 0, 0 |

- Nothing with `dynEnt_active` 0 or an outer radius of 0 (0x48e67a,
  0x48e6d6). VERIFIED.
- The candidates: live entities (flag 1) whose `contents` meet 0x802013
  and whose cube (origin plus or minus the pose's radius) meets the box
  `origin +- outer sqrt 2`, unbounded in z for a cylinder (0x48e72d,
  0x48e786, 0x48db30, 0x48ff50). Past `dynEnt_explodeMaxEnts` of them
  the nearest that many by the squared distance to the cube (level for a
  cylinder) are kept (0x48e5be, the sort at 0x48ef40 with 0x48e540).
  VERIFIED.
- Per candidate at squared distance `d` under `outer^2` (0x48e829): the
  scale is the arm's, times `(outer - sqrt d) / (outer - inner)` when
  `d` is past `inner^2` (0x48e841..0x48e86c); the force is the preset's
  `explosiveForceScale` (+0x18) times that times `dynEnt_explodeForce`
  (0x48e88e..0x48e895). With no direction a force under
  `dynEnt_explodeMinForce` does nothing, and the direction is the pose's
  origin less the blast's (z 0 for a cylinder), normalized, plus
  `dynEnt_explodeUpbias` on z, normalized again (0x48e8d8..0x48e942); a
  jolt's direction is its vector as given. VERIFIED.
- A type that pushes gets its body (0x48e995) and
  `Phys_ObjAddForce(force times direction)` (0x48eaa1) at the body's
  position plus, per axis, `(r 2 / 32768 - 1) dynEnt_explodeSpinScale`,
  `r` the high 15 bits of `x 0x343fd + 0x269ec3` on the shared state at
  0x7209a8 (0x48e9a7..0x48ea9d). VERIFIED.
- A type that breaks takes `(inner damage - outer damage) scale + outer
  damage`, truncated (0x48eab6..0x48ead7), when it is not 0 (0x48de30).
  VERIFIED.

| Dvar | Default | Range |
|---|---|---|
| `dynEnt_active` | 1 | bool |
| `dynEnt_bulletForce` | 1000 | 0..1e6 |
| `dynEnt_explodeForce` | 12500 | 0..1e6 |
| `dynEnt_explodeUpbias` | 0.5 | 0..2 |
| `dynEnt_explodeSpinScale` | 3 | 0..100 |
| `dynEnt_explodeMinForce` | 40 | 0..FLT_MAX |
| `dynEnt_explodeMaxEnts` | 20 | 0..4096 |
| `dynEntPieces_velocity`, `..angularVelocity` | (0, 0, 0) | +-1000, +-180 |
| `dynEntPieces_impactForce` | 1000 | 0..1e6 |

VERIFIED (the registrations at 0x48c1e0 and 0x490e00, the floats at
0x70bae8, 0x70bba0, 0x6be648, 0x6c6310, 0x6c6304, 0x70b280, 0x700c0c,
0x6f9e58, 0x70af58, 0x70bb9c, 0x70b698, 0x70b728).

### 13.4 Rounds

- `DynEntCl_EntityImpactEvent` (0x48e0f0) takes a round's start, end
  and its weapon's `damage` (`WeaponDef` +0x34c, 0x455b9e) from the
  client-side round's walk (0x455bbe, 0x456183), from 0x4587f9 (in
  0x458790, under `sv_clientSideBullets` 0, 0x4587de) and from 0x458db2
  (in 0x458cf0, under `sv_clientSideBullets` 0 too, 0x458d93); the
  melee swipe (0x48e3a0, from `CG_EntityEvent` 0x4367a9) tries five rays
  through it (13.9). VERIFIED (the calls and the tests). That 0x458790
  and 0x458cf0 play the server's bullet hit events is INFERRED (the
  dvar test; 13.10).
- The walk's legs: the first only when `BulletTrace` (0x4558e0) met
  something (0x455ae5; a miss draws its tracer and returns, 0x455b19),
  from the leg's start (`BulletFireParams` +0x1c) to the contact (the
  walk's hit point, frame +0x78); a weapon whose `weapType` (`WeaponDef`
  +0x12c) is set skips it (0x455b6d). Then, in the penetration loop,
  each entry contact the walk plays: right after that entry's hit event
  (0x456154), from the leg's start (past the surface it left) to the
  entry (0x456183). The loop's paths that play no entry (a contact
  within `bullet_penetrationMinFxDist`, 0x455ec1 and 0x456094; no next
  contact, 0x455e77 and 0x456104) skip both. VERIFIED (the branches).
  The hit event returns at once on a player under
  `sv_clientSideBullets` (cod4-effects.md 12.2); the dynent call after
  it still runs, so a leg that ends on a player pushes what it passed.
  VERIFIED (the order). A round into the open sky pushes nothing it
  passed. VERIFIED (0x455ae5).
- It traces the dynents alone (0x48d6c0 under 0x802013): a live one
  whose cube's sphere the ray meets (0x4f6e70) is traced in its frame
  (0x490020) through its model's collision surfaces (0x58c5b0, nothing
  with `collLod` below 0); the hit is type 2 for list 0, 3 for list 1,
  with the index (0x4900cf). VERIFIED. The round's own world trace does
  not stop at them. INFERRED (the separate trace).
- On a hit, 0x48dd00 runs on the hit's surface type, or 0x43f460 for a
  melee. VERIFIED (the calls). That they play the impact effect and
  sound is INFERRED (0x48dd00's effect tables).
- Then a body for a type that pushes and `Phys_ObjBulletImpact(world 0,
  body, dynEnt_bulletForce, the preset's bulletForceScale)` at the hit
  along the round (0x48e329..0x48e34f, the formula cod4-gsc.md 3.6's),
  and the weapon's damage for a type that breaks (0x48e381). VERIFIED.

### 13.5 Breaking

`DynEntCl_EntityDamage` (0x48de30): health less the damage; at 0 or
under, flags 1 and 2 cleared, the body destroyed, the entity unlinked
(0x48f990) and taken out of the renderer's lists (0x608f80, 0x5fc400),
then `destroyFx` played at the pose's origin and axis at `cg.time`
(0x4a1560) and the pieces spawned (0x4912e0). VERIFIED (the calls). The
renderer calls are INFERRED by their place. With no stock piece list,
a stock destructible breaks into its effect alone or, a plate, into
nothing. VERIFIED (13.1's census).

### 13.6 Nothing on the wire

- The client's arrays are filled from its own clip map and changed only
  by its own events, rounds and frames (13.2..13.5). VERIFIED (the
  callers).
- `cod4_lnxded` registers no `dynEnt_` dvar and holds no `DynEntCl`
  string; its dynent strings are an entity parse's (`Dyn Entity xmodel
  [%s] has no collision LOD set.`, the missing preset error at
  0x8075e84, `momofinertia`). VERIFIED (the strings).
- One server command breaks one outright: `j <index> <list> <x y z>
  <dx dy dz>` (`CG_ServerCommand`'s case at 0x44c055, then 0x48ee40,
  which breaks without a health test). `cod4_lnxded` never sends it: no
  format string starts `j `, and no command send passes `0x6a`. INFERRED
  (the strings and the immediates).
- So two clients' props part ways after a blast: each draws its own
  random push points and steps its own world. INFERRED.

### 13.7 vcod against retail

- Ported: the load, the type table, the walks' masks, the cube distance,
  the nearest twenty, the falloff, the force and its direction, the push
  point's random offset (from vcod's own seed), the round's trace through
  the model's collision, its push and damage, its impact effect and sound
  as the world's on the struck surface, the break and its effect,
  a sleeping body dropped where it lies, and `CG_MapRestart`'s restart
  on `n` and `B` (a `fast_restart`, which sends no gamestate) and on a new
  gamestate. VERIFIED (the code against the above; `dynent::tests`,
  `dynent_census`, `cod4_live_a_frag_flings_the_maps_clutter_and_breaks_a_plate`,
  `cod4_live_fast_restart_puts_the_dynents_back`).
- `CG_MapRestart` (0x44b350) calls `Phys_Shutdown` (0x5a6ff0, at 0x44b3dd)
  and `Phys_Init` (0x5a2cd0, at 0x44b3e2), which destroy and remake all three
  worlds: the block from 0xcc54478 (0x23cd0 bytes) is cleared, each world's
  sleep flag set and idle steps and clock start and time zeroed. VERIFIED
  (the instructions). vcod remakes worlds 0 and 1 in `restart_dynents` and
  world 2 through `Cod4Session::restarts` (`Ragdolls::restart_world`: no
  bodies, `msecStep` 17, the seed 0x89abcdef, every slot free, the ragdoll
  clock at 0xd5ec534 kept, as only `Ragdoll_Update` writes it). VERIFIED
  (the code against the above; `ragdoll::tests::pool::a_restart_remakes_world_2_and_frees_its_slots`).
  That retail frees the slots
  (0xcc78a00, `Ragdoll_Init` 0x5ba820 clears them only from `CG_Init`,
  0x43fbe2) is not read: nothing in the restart's calls touches them, so the
  corpses' entities letting go does, INFERRED; vcod frees them with the
  world, as their bodies die with it.
- The rest of `CG_MapRestart`, in its order: 0x43a9c0 clears the local
  entities (0x744740, 0x2800 bytes), 0x4a1d60 kills every effect, 0x4a0a50
  sets the effect system and its marks up again, 0x44b2f0 zeroes the trigger
  of each `ET_FX` and `ET_LOOP_FX` entity, 0x5c6220 with 0 stops every
  voice and stream, 0x43f200 starts the ambient off configstring 821, and
  last 0x424c10 plays the createfx effects again
  (`maps/createfx/<map>_fx.gsc`). Only a `B` (argument 0; `n` passes 1, the
  test at 0x44b4d3) also closes the menus (0x54b060, each one's `onClose`
  run) and clears the scores (0x79dc14) and team scores (0x79dbe4). VERIFIED
  (the instructions). vcod does the first list in
  `Cod4Client::map_restart`, on a new gamestate too, and the `B`'s in
  `Cod4Hud::update` and `ScriptMenus::command`, in the commands' order
  (`cod4_live_entity_loops_stop_when_their_entity_goes`,
  `a_restart_ends_the_loops_and_starts_the_ambience_again`).
- The body is world 0 of the ODE port (cod4-gsc.md 3.6.3 to 3.6.7):
  `DynEntCl_CreatePhysObj`'s body and collision
  (`PhysWorld::create_from`), the blast's `Phys_ObjAddForce` and the
  round's `Phys_ObjBulletImpact` at world 0's `msecStep`, the jitter's
  region (`PhysWorld::add_jitter`), every geom meeting the world under
  0x2806c91, and the impact sounds. VERIFIED (the code against 13.2 to
  13.4, 13.8).
- mp_crash's pots stand inside an item clip brush (contents 0x400, in
  0x2806c91) over their table; retail passes no contents by a def's
  centre. On the port the 9 props whose centre starts in clip, each jolted alone,
  settle within 10 s, none more than 64 units down
  (`dynent_census::mp_crashs_props_started_in_clip_wake_and_settle`).
  VERIFIED (the run, ours).
- Four pots shot along that table in a demo, 20 frames a second: from 1.7's words
  and pushes the port agrees with its world 0 to the bit (position, quaternion,
  flags, seed) on all 1152 steps, two of 25 ms a frame, until each slept.
  VERIFIED (a gdb dump, the port run against it).
- Ported since: the walk's legs as 13.4 gives them (the first only on a
  contact, then each entry the walk plays, `cod4_fx::BulletHit::dyn_legs`),
  the swing (13.9, `DynEnts::melee`) and `physicsJitter` (13.8,
  `DynEnts::jitter`, world 0's contact pass) on the client and
  its builtin on vcod-server. VERIFIED (the code against 13.4, 13.8 and
  13.9; `dynent::tests`, `cod4_fx::tests::the_penetration_walk_holds_on_mp_crash`,
  `hardpoint_tests::physics_launch_and_the_explosion_sphere_go_out`).
  The work per round stays bounded: six legs at most, each the
  dynent trace already run per round. vcod's. Frame time is not
  measured here (no Vulkan on the machine that ported it).
- Left out: list 1 (no stock map holds one), pieces (none stock), the
  `j` command (no server sends it, 13.6), and `sv_clientSideBullets` 0
  as a whole (13.10).

### 13.8 `physicsJitter`

- `Scr_PhysicsJitter` (`cod4_lnxded` 0x80bce34): five arguments
  ("Incorrect number of parameters", 0x80bce45); a temp entity
  `EV_PHYS_JITTER` (60) at the origin (0x80bce6f); `eventParm` the outer
  radius (`Scr_GetInt`, 0x80bce82); `lerp.u` word 0 (+0x54) the inner
  radius, "Radius is negative" below 0 (0x80bceff) and "Inner radius is
  outside the outer radius" past the parm read unsigned (0x80bcea9,
  0x80bcef1); words 1 and 2 (+0x58, +0x5c) the least and the most push,
  "Maximum jitter is less than minimum jitter" when the first is larger
  (0x80bcedf). VERIFIED (the code and the strings). No stock MP script
  calls it: of every zone's rawfiles only `airplane.gsc` (SP) does,
  `physicsJitter(level.player.origin, 5000, 2500, .45, .9)`. VERIFIED
  (`rawfile_dump` over `zone/english`).
- The client (0x48eb50, from `CG_EntityEvent`'s case 60,
  `EV_PHYS_JITTER`: the jump table at 0x43740c sends 60 to 0x437374,
  whose call is 0x4373ab): nothing under `dynEnt_active` 0 or an
  outer radius of 0 (0x48ebb4). For each list the live entities whose
  contents meet 0x802013 and whose cube meets the box `origin +- outer
  sqrt 2` (the double at 0x70ae78), unbounded in z (0x70af5c,
  0x70af58), through 0x48db30; past `dynEnt_explodeMaxEnts` the nearest
  that many by the level distance (0x48fe80, the sort at 0x48ef40). Each
  whose type pushes and has no body gets one at rest (0x5a4fb0 in world
  0, 0x490240), else "DynEntCl_CreatePhysObj: Unable to create physic
  object." (0x6d3c90). No push and no damage there. Then 0x5a7730 with
  the origin, the inner and outer radii and the two pushes. VERIFIED
  (the code).
- 0x5a7730 keeps up to five regions per world (count 0xcc54494, 0x24
  bytes each from 0xcc5449c; a sixth overwrites the fifth, 0x5a773d):
  the origin, both radii squared and plain, the two pushes; and wakes
  every body of world 0 whose position lies within the outer radius,
  level (0x5a77ec). VERIFIED (the stores). The step zeroes the count
  right after the call at 0x5a66f0 (0x5a66ff), so a region lasts one
  step. INFERRED (0x5b7270 read as ODE's world step).
- The push, in the contact callback (0x5a23e0, called per contact at
  0x5a2918): for a body against the world whose contact normal z is at
  least 0.7 (0x70b0e8), per region whose outer radius squared exceeds the
  contact's level distance squared: the falloff 1 within the inner
  radius, else `(outer - d) / (outer - inner)`; a draw `u = rand() /
  32768` (0x670622, the double at 0x70af90); the mass `m'` the body's
  (`dxBody` +0x20) capped at `phys_jitterMaxMass` (0xcc7815c, default
  200, 0.1..FLT_MAX, registered at 0x5a41f3); then `Phys_ObjAddForce`
  (0x5a25a1) at the contact of `(0, 0, (min + u (max - min)) falloff
  m' (1 - (m' / 200)^3) 1000 / msecStep)`. `Phys_ObjAddForce` scales by
  `1000 / msecStep` again (0x5a5900), and the step being collided spends
  the force over its length (cod4-gsc.md 3.6), so the impulse keeps one
  such factor when the step is `msecStep` long. VERIFIED (the code; the x
  and y the double 0 at 0x70adf0 times it). The SP call above lifts a light prop 26 to 53
  units/s per contact at 17 ms. INFERRED (the formula).
- vcod: `DynEnts::jitter` makes the bodies and hands world 0 the region
  (`PhysWorld::add_jitter`, 0x5a7730's wake included); world 0's contact
  pass pushes as 0x5a23e0 does (`collide::Jitter`, cod4-gsc.md 3.6.7),
  its draws off the session's CRT stream (`Cod4Session::crt_rand`).
  `physicsJitter` on vcod-server sends retail's words. VERIFIED (the
  code; `dynent::tests`, `part_edges::a_crate_flat_on_the_floor_takes_a_jitter_at_its_kept_contacts`).

### 13.9 The knife's swing

- `EV_FIRE_MELEE` (31; the jump table's entry at 0x437484) calls
  0x48e3a0 with the event's entity (0x4367a5). Nothing under
  `dynEnt_active` 0 or with the swinger's weapon 0 (`centity_t` +0x190,
  0x48e3ff). The eye: the drawn view's (the struct 0x4584c0 returns,
  +0x492e0) when 0x4584c0 finds the swinger is the snapshot's client
  with bits 6 of its word +0x20 set, else the entity's origin
  (`centity_t` +0xe4) raised 11 prone (`eFlags` 8), 40 crouched (4) or
  60 (the doubles at 0x70b370, 0x70b380, 0x70b2f8) for a client number
  under 64 (0x458550). The axis: `AngleVectors` (0x563460) of the view's
  angles (+0x46244) or the client's (0x4584f0). VERIFIED (the code).
  That the first is our own view, or the one we follow, is INFERRED
  (the word read as `otherFlags`).
- Five rays from the eye to `eye + forward player_meleeRange + right
  (a player_meleeWidth) + up (b player_meleeHeight)` for `(a, b)` the
  pairs at 0x6d3cc8, (0, 0), (1, 1), (-1, 1), (1, -1), (-1, -1), each
  through 0x48e0f0 with the weapon's `meleeDamage` (`WeaponDef` +0x354,
  0x48e40e) and the melee flag, until one meets a dynamic entity
  (0x48e521). The dvars are at 0x7323ec, 0x734b28 and 0x7322a0, 64, 10
  and 10 (registered at 0x40b801..0x40b8ca). VERIFIED (the code and the
  floats).
- With the melee flag 0x48e0f0 plays `melee_knife_hit_other` (the handle
  at 0x84db74, registered at 0x43e5dd) at the contact on the world
  (0x48e2c8) in place of 0x48dd00's impact, then pushes and damages as
  for a round (13.4). VERIFIED (the code).
- vcod: `DynEnts::melee` with the drawn view's eye and angles for our own
  swing, another's `lerp.pos.trBase` raised by his stance and his
  `apos.trBase` pitch and yaw (the snapshot's, where 1.7 reads its drawn
  origin and its client angles); the cue plays at the contact.
  VERIFIED (`a_swing_tries_its_five_rays_until_one_meets_a_prop`, ours).

### 13.10 The server's bullet events

- Both callers that play the server's bullet hit events (0x4587f9 in
  0x458790, 0x458db2 in 0x458cf0) reach 0x48e0f0 only under
  `sv_clientSideBullets` 0 (0x4587de, 0x458d93); so does the launched
  part's push in 0x48e060, through 0x48e0f0's own test (0x48e142).
  VERIFIED (the tests). Under 1 the client's own walk pushes, and only it
  (13.4). Both retail's stock server and vcod-server send 1 in the
  systeminfo (cod4-handshake.md), so the event paths push nothing in a
  stock match. VERIFIED (the capture's key).
- Under 0 `DrawBulletImpacts` (0x456620) does not run at all (0x457cec),
  and the server's events carry every round. VERIFIED (the test; the
  events, cod4-effects.md 12.4). Their leg runs from the event's
  `lerp.u` words 0 to 2, which 1.7's server leaves 0, so it starts at the
  world's origin. INFERRED (cod4-effects.md 12.4). vcod's client reads
  the dvar off the systeminfo and runs the events' legs so
  (`cod4_fx::server_round`). vcod's.

## 14. The sun: `sunflare_t`

1.7 keeps CoD2's sun (cod2-materials.md 9.16) under CoD2's dvar names. A map
carries it compiled, so a client reads no `.sun` file: only the developer
commands `r_loadsun` and `r_savesun` do (0x637ae0, 0x637bc0). VERIFIED (the
instructions).

- The block is 0x60 bytes at `GfxWorld` + 380: a valid flag, the sprite's and
  the flare's material, `spriteSize` (392), `flareMinSize`, `flareMinDot`,
  `flareMaxSize`, `flareMaxDot`, `flareMaxAlpha`, the fade times in whole
  milliseconds (416, 420), five fields each for the blind (424) and the glare
  (444) in the order least dot, most dot, share, fade in, fade out, and the
  unit vector toward the sun (464). Sizes are half of what the dvars say, dots
  the cosines of their angles. VERIFIED (0x637700, which fills it from the
  dvars, and 0x6344d0, 0x6345b0, which read it).
- Eleven of the 21 stock MP maps have one. All blind with 0.18502 between 30
  and 5 degrees, 2.5 s in and 6 s out. No stock map has a glare: its share is 0
  on every one. VERIFIED (the zones).

| Map | Flare | Disc size | Sizes | Angles | Share | In, out ms |
|---|---|---|---|---|---|---|
| mp_backlot, mp_crash, mp_showdown, mp_strike | `sun_flare_icbm` | 1 | 83.4, 559.5 | 90, 0 | 0.59 | 418, 461 |
| mp_vacant | `sun_flare_rainbow` | 1 | 83.4, 559.5 | 90, 0 | 0.59 | 418, 461 |
| mp_convoy | `sun_flare_icbm` | 1 | 83.4, 559.5 | 90, 0 | 0.37 | 418, 461 |
| mp_cargoship | `sun_flare_rainbow` | 1 | 83.4, 559.5 | 90, 0 | 0.27 | 418, 461 |
| mp_crossfire | `sun_flare_icbm` | 1 | 83.4, 182.2 | 90, 0 | 1 | 110, 461 |
| mp_countdown | `sun_flare_icbm` | 14.6 | 65.9, 350 | 45, 2 | 0.62 | 700, 362 |
| mp_pipeline | `sun_flare_rainbow` | 14.6 | 65.9, 350 | 45, 2 | 0.44 | 752, 780 |
| mp_overgrown | `sun_flare_rainbow` | 1 | 65.9, 479.7 | 45, 2 | 0.40 | 700, 362 |

- The rules are CoD2's: the query of 16 pixels (0x634070), the disc
  (0x6341e0), the flare (0x6344d0), the washes (0x6347b0), the image on its
  side (0x633bb0). Two numbers differ: the query lies at depth 0.9995 (the
  -0.0005 at 0x70b400), and the washes' bytes are rounded, not cut (0x493530).
  VERIFIED (the instructions).
- The three materials are in the set `2d`, whose vertex shader puts 1 in place
  of w (`mad r0, v0.xyzx, c8.xxxy, c8.yyyx`, `code_post_gfx_mp`). The code still
  hands it CoD2's vertices, so the disc and the flare come out otherwise.
  VERIFIED (the bytecode):
  - The disc's corners have w 0, a point at infinity. With 1 they lie one unit
    from the map's origin, so no disc shows. On mp_pipeline, whose disc would be
    26 pixels wide at 800x600, retail's pictures have none. VERIFIED.
  - The flare's corners are clip coordinates, and nothing divides them by w,
    the cosine of the angle between the view and the sun. The flare is smaller
    by it and nearer the screen's centre: at 800x600 17 pixels at 21 degrees and
    48 at 30. VERIFIED (retail's pictures).
  - On a 16:9 window the flare is a third wider than high: its half width is a
    share of the window's, over 640, its half height over 480. VERIFIED
    (retail's pictures at 1280x720).
  - The query draws with `$additive` of the set `tools`, which keeps w, so it
    looks where the sun is. VERIFIED (the bytecode).
- The order too: the lit surfaces, the sun (0x64b2e6), the point lights, the
  emissive surfaces; then the film and the glow, and the flare and the washes
  over them (0x64b55c). VERIFIED (the calls).

vcod (`crate::sun_flare`, `Rules::of`) draws the flare as on CoD2, round, sized by
the window's height and on the sun, and no disc. It cuts the washes' bytes as on
CoD2, one level of 255 in the middle of a fade. The dropped w and the ellipse are
1.7's bugs and not copied. So with the sun off the centre the flare lies further
out than retail's, by the pixels above, and is larger: 212 pixels high for 192 at
30 degrees. At 1280x720 that is 60 pixels, and 256 by 256 for 300 by 220.

Five filmed demos on mp_crash, mp_countdown and mp_pipeline: once a fade is over
the mean difference to retail's pictures is under 3 of 255 on mp_crash and
mp_pipeline, up to 38 without the sun, and up to 4 with the sun off the centre. On
mp_countdown the dust in the air differs from run to run and leaves up to 9.

## 15. The half pixel

1.7's 3D picture lies half a pixel right of and below what its projection gives
on wgpu or OpenGL, as CoD2's does (cod2-materials.md 9.17).

- The scene's projection (0x5f8330, for `R_SetViewParmsForScene`'s tail at
  0x5fa9ee) clears the matrix and stores 0.99951 over each half angle's tangent,
  the depth scale 0.99951, 1 and the near plane. 3D mode (0x6337c0) copies the
  view's 0x50 words into the command state and adds nothing. VERIFIED (the
  instructions).
- 2D mode (0x6336e0, the matrix at 0x6335b0) takes the half pixel off: `-1 - 1/w`
  and `1 + 1/h` of the viewport. VERIFIED (the instructions). Names, waypoints
  with an offscreen material and the crosshair are placed on the CPU and drawn
  there (cod4-hud.md 17), so they are on their pixels.
- `clipSpaceLookupOffset` (+0xb40, written at 0x632a6f) is half the target plus
  half a texel, so a 3D surface that reads the scene or `floatZ` reads its own
  pixel. VERIFIED (the instructions).
- Measured at 800x600 on the nine held spots: the shift that fits vcod's old
  picture best to retail's is 0.45 to 0.58 of a pixel right and 0.44 to 0.54
  down, on the view weapon 0.26 to 0.46 and 0.33 to 0.59. Since vcod has it, 0.07
  at most, on the weapon 0.14. VERIFIED (shots of both).

vcod: `camera::d3d9_pixels`.
