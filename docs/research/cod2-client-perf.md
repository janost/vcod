# CoD2 client frame time

What retail CoD2 compiles, draws and registers per level, beside vcod's
renderer, and the rules vcod follows because of a measurement.
`cod4-client-perf.md` 1 has the profile, `GAME=cod2 tools/cod4_perf.sh` the
run. Lavapipe's GPU times rank nothing here: they follow the geometry and
the fill it rasterizes on the CPU, and two runs of one build spread by 10 to
30%.

## 5. The soak

`tools/cod2_soak.sh <outdir> [map...]` runs `tools::cod2_soak`: per map,
vcod-server `--game cod2` with six shooting bots rotates through dm, tdm, sd,
ctf and hq, and the client plays through `main`'s `Mode::Session` frame. It is
the CoD4 soak (`cod4-map-sweep.md` 5) on the same harness, and `soak.md`
also counts the frames past a level's first 5 s that built a mark material
or loaded an fx image (`first-use builds`). A slow client frame at a level's
start is the load, as retail's behind its loading screen.

Lines that are no fault of vcod's:

- `shock/hold_breath.shock` names `cg_shock_viewKickFadeTime`, unknown to
  the shock parser. Retail warns the same and ignores it (cod2-hud.md 16).
- The CoD2 front end asks for eleven menu files the stock iwds do not hold
  (`ui_mp/ingame.menu`, `ui_mp/ingame_options.menu` and nine more). Retail
  skips them silently (cod2-fonts-menus.md 2).

### 5.1 What a level registers up front

Retail builds a level's assets inside the loading screen, so none loads
in the frame that first draws it:

- `CG_RegisterGraphics` (Mac `cod2mp_mac13_i386` 0x14374a) registers
  configstring models 1 to 255 up to the first empty slot, configstring
  effects 1 to 63 up to the first empty slot,
  `fx/props/american_smoke_grenade.efx`, the impact table
  (`CG_RegisterImpactEffects`) and `fx/impacts/flesh_hit_noblood.efx`.
  INFERRED (control flow of the decompile).
- `CG_RegisterWeapon` (Mac 0x1d85cc) registers each CS 7 weapon's world
  and projectile models and its view flash, world flash, shell eject,
  last-shot eject and projectile explosion effects. INFERRED (control flow
  of the decompile).

vcod does the same once a gamestate (`Cod2Draw::preload`,
`Cod2Fx::level_effects`, `Renderer::prewarm_marks`, `prewarm_fx`), and
uploads the HUD's images there (`Cod2Hud::level_images`).

### 5.3 The resident set

- `PlayerRig::assemble_with` takes a rig's parts from a `RigParts` map
  shared across the session: a rig per body and held weapon baked its own
  copy of the body's and head's meshes, and grew 56 MB over ten levels.
- The sound bank keeps every file it decoded, bounded by the install, and is
  not cleared on a map change: a cleared bank decodes in the frame that
  first plays a sound.

#### 5.3.1 The server over a map rotation

VmRSS of `vcod-server` with eight bots, 5 s after each `map` over three
rounds of stock maps (cod1 8, UO 6, cod2 8, cod4 6), the nav graphs cached,
the runs side by side on one loaded machine. "Later" is the mean from the
second round on.

| MB | first map | later | most | change, ms | CPU a change, ms |
|---|---|---|---|---|---|
| 1.1, glibc's defaults | 69 | 181 | 209 | 220 | 198 |
| 1.1, both bounds 1 MB | 54 | 123 | 169 | 216 | 198 |
| UO, defaults | 110 | 366 | 407 | 542 | 980 |
| UO, 1 MB | 74 | 238 | 289 | 577 | 910 |
| CoD2, defaults | 93 | 451 | 514 | 292 | 233 |
| CoD2, 1 MB | 72 | 149 | 166 | 435 | 336 |
| CoD4, defaults | 324 | 462 | 504 | 650 | 473 |
| CoD4, 1 MB | 323 | 433 | 462 | 645 | 487 |

- A load runs on a thread a core, each with its own malloc arena. glibc
  raises its mmap threshold as big blocks are freed, up to 32 MB, so later
  loads' files and meshes land in the arenas and stay resident once freed.
- `laps::steady_heap`, `main`'s first line, sets `M_MMAP_THRESHOLD` and
  `M_TRIM_THRESHOLD` to 1 MB, which also stops the raise. Bounds of 2 MB
  measured the same, 4 and 8 MB kept 30 to 90 MB more on CoD2 and UO.
- The price is page faults: about 20000 more a CoD2 change, the 140 ms
  above. A settled level's ticks fault on nothing under either.
- The client sets the same bound and calls `laps::trim_heap` after a load
  (5.3.2).

#### 5.3.2 The client over a map rotation

The window client on vcod-server with six bots, three stock maps by four
rounds with a kill, spectating, `vid_restart`, an `r_aaSamples` change and a
reconnect between them, 26 s after each load. MB at the first, second, third
and fourth visit of one map, on lavapipe, whose own heap is in `RssAnon` and
in malloc's live bytes; its textures are in neither. On glibc's defaults,
without the bound below:

| map | `RssAnon` | malloc, live | vcod's own live | GPU allocations |
|---|---|---|---|---|
| 1.1 mp_carentan | 841, 972, 1117, 1138 | 803, 857, 834, 834 | 100, 118, 103, 103 | 242, 243, 240, 240 |
| UO mp_foy | 982, 1169, 1366, 1386 | 922, 998, 962, 961 | 206, 254, 224, 232 | 413, 415, 416, 415 |
| CoD2 mp_toujane | 985, 1215, 1390, 1470 | 952, 1093, 1034, 1043 | 156, 213, 172, 172 (another run) | 309, 317, 314, 314 |
| CoD4 mp_crash | 1974, 2167, 2372, 2465 | 1739, 1923, 1945, 1950 | 609, 640, 672, 678 | 739, 747, 722, 660 |

- Nothing leaks: open files, threads, voices, effects and GPU allocations
  come back too. vcod's own bytes move with the sounds decoded (5.3) and
  CoD4's zone cache (cod4-client-perf.md 34.7).
- `RssAnon` grows because free pieces stay between live blocks, which
  `malloc_trim` cannot hand back. Most of it comes in the first three rounds.
- `laps::steady_heap`, the client's first line, against that. Side by side,
  loads alone, from the second round on:

| | `VmRSS` | a load to its first frame |
|---|---|---|
| CoD2 | -240 MB (-13%) | +5.4 to +6.1% a map, 36 to 48 ms |
| UO | -230 MB (-14%) | +4.7 to +8.1% a map, 47 to 57 ms |
| CoD4 | -230 MB (-5%) | +2.5 to +4.6% a map, 43 to 76 ms |

  A 4 MB bound saves 200 to 250 MB for 3 to 5.5%.
- The bound does not replace `laps::trim_heap`: blocks under 1 MB still fill
  the arenas. Without the trim the bound's `VmRSS` is 100 MB higher on CoD2,
  130 MB on UO and 2.1 GB on CoD4, and no load is faster beyond the noise.

## 6. The sd level's first frame

A census of every stock xmodel's materials (732, over 1534 models) draws
with five pipeline keys (blend, depth write, depth test), all `LessEqual`.
VERIFIED (the paks, `cod2_model_pipelines_cover_every_stock_model`):

| key | stages |
|---|---|
| opaque | 642 |
| `SrcAlpha OneMinusSrcAlpha` | 57 |
| `SrcAlpha One` | 27 |
| `Zero SrcColor` | 5 |
| `One One` | 1 |

The preload builds the five first (`COD2_MODEL_PIPELINES`), so a later
level's new model builds none. Before, sd's gamestate on the same map took
over 100 ms for one: `mp_tntbomb_obj` (sd.gsc's `precacheModel`) is the
first model with a `SrcAlpha One` stage. An sd round's `fast_restart` clears
the effects and rebuilds nothing.

## 7. The view weapon's first draw

Retail builds a weapon's view models with the level:

- `CG_RegisterItems` (Mac 0x1d9652) walks configstring 8's item bits and
  calls `CG_RegisterItemVisuals` (0x1d9580) for each set one, which for a
  weapon item calls `CG_RegisterWeapon` (0x1d85cc). INFERRED (control flow
  of the decompile).
- `CG_RegisterWeapon` registers the weapon file's `handModel` and
  `gunModel` (`CL_RegisterModel` of `xmodel/` + each name) and builds the
  view anim tree, once: a second call returns on the registered flag
  (`weaponInfo` +0xa8). `CG_UpdateViewWeaponAnim` (0x1dd3fe) calls it every
  frame for the drawn weapon, so a weapon no item registered builds on
  first draw there. INFERRED (control flow of the decompile).
- The hands a character script's `setViewmodel` names (every stock one
  `xmodel/viewmodel_hands_*`, six of them) are configstring models, which
  `CG_RegisterGraphics` registers (section 5.1). VERIFIED (the stock
  `character/*.gsc` scripts).

vcod does the same at each gamestate: `Cod2View::preload` reads each
configstring 7 weapon's `gunModel`, `handModel` and view clips and every
`xmodel/viewmodel_*` configstring model, and `Renderer::preload_viewmodel`
uploads the models. On first use a frag's view model held a frame for 53 ms.

## 8. The lit and cookie shaders against retail's compiled ones

### Retail's compiled shaders

The 1.3 iwds ship HLSL source only (`materials/shaders/*.hlsl` in
`iw_07.iwd`; no `shader_bin/` and no compiled bytecode in any iwd), and
`gfx_d3d_mp_x86_s.dll` carries D3DX9's compiler (`Microsoft (R) D3DX9
Shader Assembler 5.04.00.2904`), so the PC client compiles each
technique's shaders at load. VERIFIED (`unzip -l` of every iwd, `strings`
of the DLL).

The Mac 1.3 build embeds its translation of each compiled shader as an ARB
program, followed by the name of every HLSL file that uses it
(cod2-materials.md 0). `tools/re/cod2_macarb.py` writes them out and
counts them; its `--count` leaves out the declarations and what the
translation adds (the fixed-function fog stand-in at a fragment program's
end, `MOV oFog.x, 1`, and the `.vsa` programs' `Null` clears). Per pixel,
at the Mac binary's file offsets of the names. VERIFIED (program text):

| technique (techset) | name at | instr | fetch | ALU |
|---|---|---|---|---|
| `lmap` (`phong_replace`) | 0x2a560c | 28 | 8 | 20 |
| `lmap_s` (`phong_replace_spec`) | 0x2ab35c | 40 | 10 | 30 |
| `lmap_dtl` (`phong_replace_detail`) | 0x2a9b78 | 32 | 9 | 23 |
| `lmap_s_dtl` (`phong_replace_spec_detail`, 59% of world triangles, section 8 of cod2-materials.md) | 0x2abad4 | 44 | 11 | 33 |
| `lprobe_smc_s` (cached static model) | 0x2bd628 | 39 | 5 | 34 |
| `lprobe_smc_s_dtl` | 0x2bdde0 | 43 | 6 | 37 |
| `shadowcookie_caster` | 0x2c5af0 | 3 | 0 | 3 |
| `shadowcookie_receiver` | 0x2c5dc0 | 6 | 1 | 5 |
| `shadowcookie_blur` | 0x2c59d0 | 9 | 4 | 5 |

- `lmap.pse` reads eight: the normal map, the sun visibility, the dynamic
  shadow (`TXP`), the weights at the normal, the three coefficient images
  and the colour map. The specular map and the specularity table come only
  with `_s`, the detail map only with `_dtl`. VERIFIED (program text).
- The fog is per vertex: each fogged vertex program ends in its fog write
  (`lmap_lfog.vsn`'s `MAD oFog, r0.w, c11.x, c11.y`, the exp programs'
  `EX2 oFog, r0.w`, section 9) and the D3D pixel shader has none, as
  `lib/fog.hlsl`'s `Fog_VertexCalc` writes the factor to the `FOG` output
  and the fixed-function fog blends it (`FOG_SEMANTIC` is `FOG` off the
  Xbox 360, `lib/globals.hlsl`). VERIFIED (program text, HLSL).
- A receiver pixel costs one fetch and five ALU per cookie, and retail
  draws a cookie's receivers once for that cookie: the receiving surfaces
  whose bounds pass the cookie's five planes (section 9.8 of
  cod2-materials.md, 0x10027980). The vertex program is the transform and
  `shadowLookupMatrix` (`shadowcookie_receiver.vsn`, 0x29b384, 7
  instructions). VERIFIED (program text; the cull from 9.8).

### vcod's

Counted by `renderer::shader_ops`, which commit 2474f2332 still has: exp fog,
the sun lighting, each material's own path. VERIFIED (the counter, ours;
retail: program text):

| path | retail fetch / ALU | vcod fetch / ALU / slots |
|---|---|---|
| `lmap` | 8 / 20 | 8 / 20 / 22 |
| `lmap_s` | 10 / 30 | 10 / 26 / 31 |
| `lmap_s_dtl` | 11 / 33 | 11 / 29 / 34 |
| world `vs_main` | 0 / 42 (`lmap_s_dtl.vsn`) | 0 / 27 / 34 |
| entity `lprobe` | 5 / 25 (`lprobe.pse`, 0x2ad690) | 5 / 24 / 27 |
| entity `lprobe_s` | 7 / 35 (`lprobe_s.pse`, 0x2b5c44) | 7 / 31 / 37 |
| entity `lprobe_s_dtl` | 8 / 38 | 8 / 34 / 40 |
| entity `vs_main` | 0 / 22 (`lprobe.vsn`, skinned on the CPU) | 0 / 83 / 90 |
| effect `vertcol_simple` | 1 / 5 (0x2c7168) | 1 / 4 / 5 |

- A lit draw takes a pipeline split by its material's switches (`LitPath`,
  cod4-client-perf.md 29), as retail compiles one shader per technique.
  `VCOD_LIT_SPLIT=0` keeps the one shader.
- A static model reads the light cache's two z layers (`fs_smodel`) where
  retail reads one volume texture, one fetch more.
- vcod draws the visible receivers once, each draw testing only the cookies
  its box can reach (`Cookies::receiver_masks`). A cookie off the mask would
  fail the square test at every pixel of the draw.

## 9. The fog per vertex, the cell walk as retail's

### Retail's fog

Every fogged CoD2 technique computes the fog per vertex. `lib/fog.hlsl`'s
`Fog_VertexCalc` writes `Fog_VertexFactor` (`lib/fogcalc.hlsl`: the
radial view distance, `useRadialFog` true; `exp(d * fogConsts.z)` under
`FOG_EXP`, `d * fogConsts.x + fogConsts.y` under `FOG_LINEAR`) into the
`FOG` output off the Xbox 360. The pixel shader holds no fog; the
fixed-function fog blends the interpolated factor. `lightmap.hlsl`,
`lightprobe.hlsl`, `lightprobe_sm.hlsl`, `vertex_color_simple.hlsl`,
`water.hlsl` and the other fogged libraries all call it. VERIFIED (HLSL,
`iw_07.iwd`).

The Mac build's programs do the same. `lmap_a_efog.vsn` (name at 0x2806a0)
and `vertcol_simple_efog.vsn` (0x29c87c) end `EX2 oFog, r0.w` on the
distance times `c11.z` and log2 e; `lmap_lfog.vsn` (0x282958) ends
`MAD oFog, r0.w, c11.x, c11.y`; each fragment program ends by clamping
`fragment.fogcoord` to 0..1 and `LRP`ing toward `state.fog.color`.
VERIFIED (program text).

No CoD2 shader declares identityLight (cod2-materials.md 9.3), and vcod
draws CoD2 at identityLight 1 (`gamma::overbright_bits`); CoD4 likewise.
VERIFIED (HLSL; code).

vcod's vertex stages write the same (`VsOut::fog`, `vertex_fog`), the world's
as the fog colour times one less the keep and identityLight times the keep,
so a pixel spends one multiply-add. CoD1 fogs per pixel, and so do CoD4's
entities and effects. Where a triangle crosses a linear fog's ends vcod
clamps each vertex's factor, the D3D9 `FOG` output's range. INFERRED (no
shader text carries the clamp). The Mac programs clamp after the
interpolation instead. VERIFIED (program text).

### The cell walk

Retail CoD2 walks the portals through a nearest-first queue, as CoD4 1.7
does (cod4-world.md 9.1). VERIFIED (decompile; the constants read out of
the Mac binary).

- `R_VisitPortalsForCell` (Mac 0xf042e) chops each portal of the cell by
  the entering portal's plane and the frustum, appends the chopped points
  to that portal's gather, and pushes a portal not yet queued by its
  furthest point along the view.
- `R_VisitPortals` (0xf14c0) pops the nearest, builds the convex hull of
  its gather (`Com_ConvexHull`, at most 0x40 points) and visits its cell.
- A portal whose plane the eye is past is skipped. One within 0.125 of the
  eye whose winding holds the eye is entered at once under the same
  frustum (rodata 0x326438, -0.125; `WindingContainsCoplanarPoint`). The
  queue holds 0x100.

Before the visit `R_VisitPortals` projects the hull through the
view-projection. VERIFIED (decompile; constants 0x3261bc 0.25, 0x3261c8
0.125).

- A point under 0.125 of clip w queues the cell's portals.
- Otherwise the NDC bounding rectangle times 0.25, and past it the
  shoelace area times 0.125, is held against `r_portalMinClipArea` (0.02,
  registered as 0x3ca3d70a). A smaller hull visits its cell with
  `DpvsClipChildren` 0.
- Such a visit queues no portal: `R_GetFurtherCellList_r` (0xef68a) lists
  the cells beyond the cell's portals depth first, each once (a stack
  array of 384), every portal chopped by the same entering plane and
  frustum, and their surfaces are added under that frustum.

`r_portalWalkLimit` defaults to 0, no limit. VERIFIED (dvar registration).

What ends a walk whose eye stands in a portal: the near plane. It starts 0.1
behind the eye (0x326388). For each popped portal `R_VisitPortals` copies it
behind the hull's side planes and moves it to the hull's nearest point when
that lies ahead of it (0x3261a0, 0). `R_VisitPortalsForCell` skips a portal
with no point ahead of any one plane it is given, before the 1/8 unit test,
so a cell reached through an opening does not lead back into the portals
around the eye. VERIFIED (decompile; both constants).

- Which side counts: a portal is skipped when `n . eye + d` is over 0, so an
  eye on the plane passes, from both of its cells. A portal entered at once
  keeps no parent and marks only itself. VERIFIED (decompile).
- `R_ChopPortalWinding` (0xee7fe) cuts 0.001 inside each plane (0x326210),
  and drops a winding with no point 0.002 past it. VERIFIED (decompile).
  vcod cuts at the plane: on six maps the 0.001 ended no walk and changed
  what more views draw.

Without the moved plane a walk goes from a far opening back through the eye's
portals, and two openings queue each other without end (mp_railyard 157 1862
140, yaw 45). vcod moves the plane only when its first walk, which cuts
portals by no near plane, passes 1.3 million steps (`FIRST_WALK_MAX`): the
rule also loses soups a player would see, and vcod keeps its clean picture.

Measured over 183,104 views of the 36 stock CoD2 and CoD4 maps (eyes at
spawns, cell middles, and at each portal's middle and 0.03, 0.2 and 5 units
before it). VERIFIED (the sweep, ours).

- 139 views passed 2^23 steps without the plane. With it in every view none
  did, 3,668 others drew less and 38 more, and from 5 of the 3,668 a ray (128
  x 72 a view) met a soup left out: grass and shrubs on mp_creek, a door on
  mp_vacant.
- 176 views take vcod's second walk, all from within 0.03 units of a portal's
  middle, and all end in it. From 5 of them (2 spots) a ray meets a soup that
  the frustum alone would draw: mp_backlot 23 -2099 182 yaw 45, mp_bloc 656
  -5761.3 680 yaw 135.
- In four bot matches (240,296 eyes on mp_carentan, mp_railyard, mp_backlot
  and mp_pipeline) 79 eyes stood within 1/8 unit of a portal's plane and
  inside its winding, 1 in 3,000. No view took the second walk; the most took
  459,000 steps.

vcod's CoD2 takes the same walk (`MapWorld::portals_only`,
`WorldVis::walk_queued`) with the small-portal rule
(`MapWorld::portal_min_clip_area`, `vis::clips_children`,
`WorldVis::further_cells`). From mp_carentan's intermission view CoD1's
recursive walk made 237 visits of 28 cells, past its cap, and the queue
without the rule reopened portals 2450 times. On mp_toujane and mp_burgundy
the recursive walk left out houses that stand in view. vcod's hull may wind either way, so it
takes the area's size; retail's side planes need its hull wound one way on
screen, which makes its sum positive. INFERRED (`R_GetSidePlaneNormals`,
0xeea9c, crosses consecutive eye vectors). 1.7 has the same rule at the same
default, plus a depth floor CoD2 lacks (cod4-world.md 9.9). VERIFIED
(iw3mp.exe disassembly).

## 10. The probe weight cubes, the dynamic shadow's read, the vertex stage

### The weight cubes

`lprobe.pse` (name at Mac 0x2ad690) reads the eight corner weights as two
`TEX ... CUBE` at the world normal, `$lightgridweights0` and `1`, then
dots each with two of `lightGridColorsR0..B1`. VERIFIED (program text;
`lib/lightprobe.hlsl`'s `ProbeLighting`).

The cubes are built at startup, not loaded. `Image_Load` (Mac 0xfd52a)
matches the two names and calls `Image_GenerateCubemapFunction` (0xfcda6)
with size 0x20, the image number and `Image_GetLightGridWeightsForVector`
(0xfc8d4), which fills each texel from its direction alone; A8R8G8B8, one
level a face. No iwd holds them. VERIFIED (decompile; what the function
computes and the level count are in cod2-materials.md 9.2). So they are
the same on every map.

vcod builds them once the same way (`vcod_cod2::lightgrid::weight_cubes`)
and samples them for every `lprobe*` pixel. The per-vertex fallbacks keep
the computed eased weights. A texel holds the weights at its centre rounded
to 1/255, and the filter reads them linearly between centres: against the
exact ease that is 0.11 of a level a weight on average, 3.95 at worst, where
the basis cube's faces meet. VERIFIED (`weight_cubes_hold_the_eased_weights`).
vcod's cube read is seamless across faces, which D3D9's was not. INFERRED
(the APIs). The sampler is linear, clamped; which filter retail's code
sampler 5/6 sets was not read. INFERRED.

### The dynamic shadow's read

Retail's lit vertex writes `screenCoords`
(`Transform_ClipSpacePosToTexCoords`, `lib/transform.hlsl`: the clip
position times `clipSpaceLookupScale` plus w times
`clipSpaceLookupOffset`), and the pixel reads
`tex2Dproj( dynamicShadowSampler, screenCoords )`: `lprobe.vsn` (name at
Mac 0x282e6c) `MUL r1, r0.w, c28; MAD oT4, r0, c27, r1`, `lprobe.pse` and
`lmap.pse` one `TXP` each, the shadow straight onto the sun. VERIFIED
(program text, HLSL).

vcod's world pixel samples through the same screen coordinates, and the
target holds the share of the sun that is left, as retail's. A model's read
finds a white image on retail (cod2-materials.md 9.8), so vcod's makes none:
one fetch less than section 8's entity rows.

### The entity vertex stage

Retail's `lprobe*.vsn` hold no bone palette: one `worldViewProjection`
(`c23`) and one world 3 x 3 (`c4`), no `ADDRESS` use and no `ARL` in any
`.vsn` (`lprobe.vsn` is 22 instructions). VERIFIED (program text).
Skinning is the CPU's: `R_SkinXModelCmd` (Mac 0xd23de),
`R_SkinXSurfaceSkinned` (0xd1b58) and the skinned vertex cache
(`R_LockSkinnedCache` 0xd0030) write posed vertices that the rigid program
then draws. VERIFIED (symbols). That every skinned surface takes that path
is INFERRED (no skinned vertex program exists to take another).

vcod skins on the GPU, so its `vs_main` carries the skin that retail spends
on the CPU: cheaper for vcod than a CPU skin feeding a dynamic buffer each
frame. The 4079-byte program whose names run from `lprobe_flag_s_lfog.vsn`
to `lprobe_s.vsn` (Mac 0x289b04 to 0x289b3c, 117 instructions) is no skinned
`lprobe_s`: its sine and cosine tables are the flag wave's. INFERRED (the
constants; the extractor keys a name to the text before it).

## 11. The cookie receivers over the world's prepass

### Retail's cookie frame

From `gfx_d3d_mp_x86_s.dll`; cod2-materials.md 9.8 holds the rest.

- The cookie is 128 x 128 `A8R8G8B8` with a 128 x 128 D24S8 depth
  (0x10022f80, 0x10023020, 0x10022cc0), one at a time. At most 24 a frame,
  the candidate list's slots (0x100280f0), the cut-off sliding toward
  `sc_wantCount` 12 with `sc_wantCountMargin` 1; `sc_blur` 2 rounds.
  VERIFIED (the decompile, the dvar pushes 0x1000b57d..0x1000b729). vcod's
  tiles, pick and blur are the same.
- The receivers are a geometry pass of their own, per cookie, not folded
  into the lit pass: for each cookie 0x10027d20 queues a draw-surfaces
  command (cmd 0x17, `FUN_10021c90`) with that cookie's receiver list and
  technique 32 (`shadowcookie receiver`), after its casters' command with
  technique 31. VERIFIED (the command ids written by 0x10021c90 and the
  call's arguments 0x1f, 0x20).
- The list is culled per cookie by surface bounds: 0x10027980 keeps the
  frame's visible surfaces with technique 32, not of the caster's entity,
  whose box passes the five planes at 0x101904a8 (`FUN_10027930`, five
  plane tests of the box's nearest corner). VERIFIED (the decompile).
- No scissor and no stencil: the only rectangle in the cookie's commands
  is the viewport (cmd 0xd, `FUN_10021ff0`), set to 1, 1, 126, 126 around
  the casters and back to 0, 0, 128, 128 before the blur. VERIFIED (the
  command ids 0x10027d20 writes). That the receivers test the scene's
  depth from the world's prepass, LessEqual with no write
  (`shadowcookie_receiver.sm`), is cod2-materials.md 9.8's claim:
  INFERRED (`r_depthPrepassModels` 0, the statemap).

With `r_vc_depthprepass` on (CoD2's default) and one sample vcod draws the
world's part of the prepass, then the cookie receivers over that depth with
no write, then the entities' part (`Renderer::cookie_receivers_on_prepass`).
A receiver fragment behind the world's nearest opaque surface is rejected
before its shader. On a card they are fill: with a depth of their own the
cookies took a third of the GPU's frame at 1920 x 1080. `vs_receive`'s
position is `@invariant`, as `vs_main`'s. With the prepass off or MSAA on
the receivers keep their own depth. A pixel can differ between the two where
a receiver lies behind a nearer opaque surface that receives no cookie; over
the prepass it reads white, as on retail. INFERRED (the same depth test).

Tried and dropped: scissoring the receivers to the rectangles the cookies
can darken. A batch's box is every visible soup of its material, so the
rectangles covered the screen and the repeated draws cost more. VERIFIED
(profiles, ours).

## 12. Retail's prepass, and the receivers per soup

### Retail's prepass

From `gfx_d3d_mp_x86_s.dll` (image base 0x10000000): the main view's
scene, `FUN_10025430`, reached from 0x10025770 through 0x100256f0 when
`r_fullbright` (0x101ce6d8), `r_rendererInUse` dx7 and `r_debugShader`
(0x101ce6b0) are all off.

- It opens with 0x10024e80. With `r_zFeather` (0x101ce694, default 1), a
  dx9 renderer and the `floatZ` target (0x101d489c), it sets target 6,
  clears it through 0x10024e30 and draws the scene's list with technique
  2, `build floatz` (pushes 0, 2 before the 0x10021c90 call at
  0x10024f2a). Without the feather, and only when its third argument is 1
  (the check at 0x10024f62), it sets target 7, clears, and draws the list
  with technique 0, `depth prepass` (pushes 0, 0 before the call at
  0x10024ff2). VERIFIED (the disassembly, the dvar registrations). That
  argument is the flag 0x10025451 tests before the cookies' 0x10027d20,
  set at 0x10025770 from `sc_enable` (0x101ce7cc, default 1) on a non-dx7
  renderer. INFERRED (the register flow through 0x100256f0).
- `build_floatz.sm` writes depth (`depthWrite Enable`, its test the
  material's), and `nocolor.sm`, the depth prepass's, writes depth for an
  unblended material and no colour. VERIFIED (the files, `iw_07.iwd`).
- Then, under `sc_enable`, the cookies (0x10027d20: casters, then each
  cookie's receivers, section 11), then sky (technique 1) and lit (6) over
  the same list (the 0x10021c90 calls at 0x10025505 and 0x10025510), then
  the emissive pass (0x18 or 0x15, 0x10025611). One sorted list carries
  the opaque and the decal surfaces in CoD2; no separate decal list is
  drawn. The prepass takes the list's draws with the same two arguments as
  the lit pass. INFERRED (the registers carried into 0x10024e80, `ebx` and
  its second argument).
- Types 0 and 2 leave models out under `r_depthPrepassModels` 0
  (cod2-materials.md 4.1), so retail's prepass is the world's. That the
  lit and receiver passes test that depth is INFERRED (a colourless
  technique 0 is only of use if its depth stays).

A stock PC client always lays the world's depth before the cookies and the
lit pass: as `build floatz` by default, as the depth prepass with
`r_zFeather 0`. vcod's CoD2 default of `r_vc_depthprepass 1` has retail's
shape: world part before the receivers, entities after.

### The cvar's default

`r_vc_depthprepass` is registered after the config runs, at the game's
default and not archived (`Shell::register_depth_prepass`), so a config's
line for it is dropped and never written back: an earlier build archived it,
and a stale `seta r_vc_depthprepass "0"` turned it off. `set
r_vc_depthprepass 0` holds for the session.

### The receivers per soup

Retail's receivers per cookie keep only the surfaces whose box passes that
cookie's five planes (0x10027980, section 11). So each receiving soup of
vcod's keeps its own range and box (`WorldGpu::cookie_runs`), tests only the
cookies its own box reaches, and draws in runs of abutting soups of one
mask. A batch's box spans a material across the view, so by batch nearly
every one tested every cookie at every pixel. Over the prepass a soup no
cookie reaches is not drawn, as retail's lists leave it out. On the
receivers' own depth it still draws, since its depth hides what is behind
it.
