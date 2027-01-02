# CoD4 client frame time

What 1.7's renderer does that sets the cost of its frame, and the rules
vcod's CoD4 client follows because a measurement decided them. Addresses
are iw3mp.exe's. `tools/cod4_perf.sh`'s header has how to measure,
`docs/dev/testing.md` (Performance) how to compare two builds.

Retail 1.7 on a Radeon 780M at 1920 x 1080 draws mp_crossfire at 190 to 230
fps and the spot beside mp_crash's intact red sedan (`setviewpos -279 1396
233 -15 28`) at 220 to 260, with no smoke or fire in view there. VERIFIED
(the retail client, a screenshot of the second).

## 1. The profile

`VCOD_FRAME_PROFILE`'s stages, counts and GPU groups are described on
`frame_prof::Stage`, `Count`, `GPU_NAMES` and `Group`.

- On `dm` the spectator follows a bot, so two runs differ. On `war` it
  stands still. A GPU comparison takes `war`.
- The held view is mp_crossfire's main street from its east end,
  `setviewpos 5232 -888 180 225 0`, among the map's heaviest views: about
  150k triangles, where a spawn view has 34k on average. VERIFIED
  (`cull_census`, ours: `crates/cod4/tests/cull_census.rs` at commit
  `e4203eef5`).

## 7. What a drawn body and an acquire cost

- A drawn body poses without the 1.5 and UO engine records
  (`PoseBuffer::drawn`): only those servers' bone traces read them, and the
  walk was 96% of a pose. The pose is the same bits
  (`skeleton::tests::a_drawn_pose_matches_the_recorded_one`).
- `r_swapInterval 0` is `AutoNoVsync` with a frame latency of 2: an
  acquire blocks only while two frames are queued, so a long `acquire` is
  the GPU behind, not a wait at the wrong place.

## 9. The spot light shadow tiles

A spot tile draws its static casters into a depth cache of its own only
when its light, its casters, `r_spotLightSModelShadows` or the polygon
offset change. Each frame copies the cache into the atlas and draws the
entities over it (`cod4_sunshadow::SpotStatic`, cod4-world.md 3.5).

## 10. The sun shadow's partitions

- A partition's origin snaps to its texels, so a still view keeps its
  matrix, viewport and cull planes bit for bit. Its static casters go into
  a depth cache that is drawn again only when one of those or the casters
  change (`cod4_sunshadow::SunStatic`). The atlas is the same bits.
- A turn redraws both partitions in full: `sunshadow::setup` fits each
  square to the view's near corners and culls by the view's side planes,
  so the planes change on nearly every turned frame. A layer kept over a
  turn would be rasterized from another matrix and would not be the same
  bytes. INFERRED (the code).

## 12. The opaque depth prepass (`r_vc_depthprepass`)

vcod's own dvar, default 1, not archived; nothing in retail. A depth-only
pass takes the opaque lit world draws and the first stage of every entity
surface that is unblended, writes depth and tests LessEqual. Those draws
then test EQUAL and write no depth. Draws that alpha test, carry a polygon
offset or blend never take it. `vs_main`'s position is `@invariant` in both
shaders, so the two passes' depths are the same bits and the frame is the
same byte for byte. Under a feather CoD4 runs it as the `floatZ` prepass
(35).

It is on because it pays on a card, 19% of the opaque pass at four samples.
Lavapipe loses 10 to 40% with it. VERIFIED (runs on a card and on
lavapipe, ours).

## 15. Close to a car

- The surfaces of parts `hidePart` hid are not drawn (cod4-client-view.md
  15): a sedan has two glass pairs, and 1.7 shows one of them.
- An effect element spawns only within its `spawnRange` of the camera
  (cod4-effects.md 5). Without a camera every element spawns, an effect's
  far LOD on top of its near one.
- `fx_draw` is 1.7's cheat dvar ("Toggles drawing of effects after
  processing", registered at 0x49943a). VERIFIED. 0 runs the effects and
  draws none.

## 17. The first frame after the join

`Cod4Client::prewarm` loads the HUD's and the script menus' zones, takes
the level's effects and uploads every model of the entity model set before
the first frame. Built on first use they made one frame of 600 to 1300 ms.
Retail registers the level's models in `CG_Init`, before its first frame.
INFERRED (the Q3 lineage's `CL_InitCGame`; not read out of iw3mp.exe).

## 18. A hidden part's model

Each hidden-part state (`hidePart`, cod4-client-view.md 15) draws from a
handle that shares the prewarmed model's buffers and materials and lists
only the kept surfaces (`Renderer::dynamic_model_hiding`). As a model of
its own each state uploaded in play, even for an intact car: mp_crash's
sedans start with ten later-state tags hidden.

## 19. Anti-aliasing and retail's own prepass

- `r_aaSamples` is registered at 0x62b1cb with default and minimum 1
  (`ebx` 1 from 0x629df3) and maximum 16. VERIFIED (the disassembly).
  vcod's CoD4 default is 1 too (`Shell::register_aa_samples`).
  `vcod_mp.cfg` archives it, and an unstamped config's 4 loads as 1
  (cod11-console.md 8).
- `r_depthPrepass` ("Enable depth prepass (usually improves performance)")
  is registered at 0x62b9b3, a bool, default 0. VERIFIED. Its `zprepass`
  technique (0) is `transform_only.hlsl` with `null.hlsl`. VERIFIED (the
  bytecode names).
- A CoD2 frame a feathered effect draws in keeps its entities out of the
  prepass (`frame_prof::Count::Feathered`). A CoD4 one keeps them in (20).

## 20. The feather's depth, and `sv_cheats` on the client

- 1.7's `floatZ` is drawn by the depth prepass over the lit and decal
  lists (35.1), so it holds the models. A CoD4 feather's depth copy
  therefore waits for the split, after the opaque entities and the gun.
  CoD2's `floatZ` is without the models, and its copy goes before the first
  one (cod2-materials.md 9.5).
- The client applies configstring 1 as `CL_SystemInfoChanged` (0x473ab0)
  does: `sv_cheats` 0 puts every cheat dvar back, then every key is
  force-set. INFERRED (CoD1's `CL_SystemInfoChanged`). A demo sets none.
  VERIFIED (cod4-demos.md 11). Without it `fx_draw` and `r_glow`
  stay locked while `setviewpos`, which the server checks, works.

## 21. Draws, binds and the lit pixel

- Prepass draws join where their index ranges touch, because a depth-only
  LessEqual pass does not depend on order: world draws per set, sidedness
  and flag wave; an instance's rigid surfaces while
  `renderer::prepass_reads` matches, which compares the cull bit and, in
  the `floatZ` prepass, an alpha-tested stage's row and image. Touching
  surfaces of one stock model do differ in both (tree trunks beside
  two-sided leaves, the UAZ's tires). VERIFIED (a census over the 1966
  xmodels of the MP zones, ours).
- wgpu-core drops a pipeline set twice in a pass, and a bind group set
  twice without a dynamic offset, before it records either. So a draw sets
  what it reads and keeps no record of the last one's. VERIFIED (wgpu-core
  31.0.1, `RenderPass::set_pipeline` and `set_bind_group`).
- An entity whose posed box misses the frustum is skipped
  (`instance_seen`). A deforming or waving instance always draws, and the
  shadow casters keep every instance.
- The main pass draws one call a batch, keyed by material, lightmap,
  probe and primary light. Joining batches across those keys would change
  coplanar pixels. 1.7's surface key carries the same four fields
  (cod4-world.md 12.1), so its lit list splits where vcod's does. 1.7
  instances its static models where vcod bakes them into the batches.
  INFERRED.
- Technique 9 reads seven maps on the world
  (`lm_sm_sun_r0c0n0s0_sm3.hlsl`: normal, specular, probe `texldl`,
  primary, secondary twice, colour; 19 fetches and 112 other instructions
  in the bytecode) and five on a static model
  (`lp_sm_sun_r0c0n0s0_sm3.hlsl`: normal, colour, specular, the lighting
  volume, probe; 17 and 99), plus four shadow taps, eight in the partition
  fade band, none where the primary reads 0. VERIFIED (bytecode,
  `--example techset_shaders`, `tools/re/d3d9dis.py`). Each vcod shader
  reads a map only under the switch that uses it, as retail.

## 22. World draws per material: 1.7's `r_pretess`

- `r_pretess` ("Batch surfaces to reduce primitive count", name at
  0x704a18, description 0x7049ec) registers at 0x62a245 as a bool with
  default `bl` = 1 (set at 0x629df3), handle `[0xd5697ec]`. VERIFIED (the
  disassembly).
- The camera walk (0x63c4d0) visits the lit surfaces in `sortedSurfIndex`
  order and starts a draw surface on each change of draw-surf key or every
  128 surfaces (`cmp eax,0x80` at 0x63c5ad). INFERRED.
- With `r_pretess` on (`[0xd5697ec]+0xc` read at 0x63c448), 0x63c220
  copies the run's indices into the pretess buffer and writes an entry per
  change of `firstVertex` (`GfxSurface`+4), lightmap (+0x14) or probe
  (+0x15); surfaces are 0x30 bytes (`lea *3; shl 4` at 0x63c25b).
  INFERRED.
- The lit pretess draw (0x655384 loop) sets the probe (0x6324a0) and
  lightmap (0x631eb0) on a change and the stream at `firstVertex * 0x2c`
  (0x6554b2) for every entry, one indexed draw each. INFERRED.
- mp_crossfire has 8646 surfaces behind 14920 `sortedSurfIndex` entries;
  3848 sorted neighbours share a `firstVertex`, and no run of one key
  changes vertex base. VERIFIED (the zone). So with `r_pretess` 1.7 joins
  only neighbours that share a key and a vertex base, and issues about
  four times vcod's world draws: vcod's `build_batches` puts every soup of
  a key into one contiguous range at load. INFERRED (`cull_draws`, beside
  `cull_census`, ran this model against vcod's batches).

## 23. The resident set and the player rigs

- Player rigs take their body and head meshes from one `RigParts`, shared
  over every weapon and head a body is seen with: a new pair costs its
  skeleton and its gun. The server's hit-pose rigs key on the character
  without a weapon.
- The sound bank keeps every decoded file, bounded by the install.
- To read what grows, run the soak under jemalloc
  (`MALLOC_CONF=prof:true,lg_prof_sample:17`; it dumps a profile at each
  load) and compare a late load with an early one: `jeprof --base`.

## 24. The frame's passes and targets against 1.7's

1.7's frame:

- The scene is the back buffer. `R_InitFrameBufferRenderTarget`
  (0x630650) asks for `D3DFMT_A8R8G8B8` (0x15 pushed at 0x63066d for
  "Requested frame buffer to be %s", 0x707b3c), shares target 1 into
  target 2 (0x630660..0x630668: `R_RENDERTARGET_FRAME_BUFFER` into
  `R_RENDERTARGET_SCENE`), then makes one full-screen target in the
  device's returned format (image type 9, 0x63070a: the resolved scene).
  VERIFIED (the constants); what the calls do is INFERRED.
- `R_InitRenderTargets` (0x630740) makes a full-screen `D3DFMT_R32F`
  target (0x72 pushed at 0x63078f) under the dvar at `[0xd5695c4]`
  (`r_floatz`, name 0x706320, registered at 0x62b92f), shares the
  resolved scene into two more ids (0x6307bb, 0x6307c8), and makes the
  saved screen in the frame buffer's format, the sun's shadow map (1024,
  two partitions, 0x630822) and the spot's (512, four tiles, 0x630838).
  VERIFIED (the constants); the ids' meanings INFERRED. No floating-point
  colour target besides `floatZ`.
- No gamma pass: `r_gamma` goes to the device's gamma ramp. INFERRED
  (`R_SetColorMappings`).
- With a feathered effect in view (`needsFloatZ`) 1.7 runs the depth
  prepass whatever `r_depthPrepass`, drawing the lit and decal lists into
  `floatZ` and the depth buffer; at one sample the scene then clears only
  its colour. INFERRED (`RB_Draw3DInternal`, `R_DepthPrepassCallback`;
  the addresses are in 35).
- Film and depth of field run as a resolve and one full-screen pass back,
  the glow at a quarter size each way (`RB_ProcessPostEffects`,
  INFERRED): the same two full-screen writes as vcod's post pass.
- `r_vsync` is registered at 0x62b20e (name 0x705a3c), a bool with flags
  0x21 and default `bl` = 1 from 0x629df3. VERIFIED (the disassembly).
  vcod's `r_swapInterval` defaults to 1 (wgpu's `AutoVsync`), as retail.
  One back buffer, `PresentationInterval` 1 or immediate by `r_vsync`
  (`R_SetD3DPresentParameters`, INFERRED); vcod asks for frame latency 2.

A single-sampled renderer keeps its multisampled target at one texel instead
of a second full-screen colour target.

## 25. The sweep: a setting a pass at one view

`SWEEP=1 tools/cod4_perf.sh` (its header has the command) toggles one
setting a pass in one client session. The switches that are not plain
retail dvars:

- `r_fog`: 1.7 registers it at 0x62a50c (`Dvar_RegisterNew` 0x56c350,
  name at 0x704cb8, flags 0x80, `DVAR_CHEAT`). VERIFIED (iw3mp.exe). Its
  default 1 and that 0 draws no fog are INFERRED (`R_RegisterDvars`).
  vcod's 0 writes fog mode 0 into the camera block; the clear colour and
  the cull keep the fog's.
- `r_vc_normalMaps`: 0 lights every CoD4 set by its vertex normal and
  reads no normal map. 1.7 has its own `r_normalMap` (name at 0x7050e4,
  pushed at 0x62a86b). VERIFIED (iw3mp.exe). That one swaps in a flat map
  and still reads it, so it would not show the read's cost. INFERRED
  (`R_RegisterDvars`).
- `r_vc_film`: 0 drops the vision set's film grade, so a frame with no
  glow and no depth of field runs no post pass.

### 25.3 Reading the columns

- Vulkan writes a timestamp at the bottom of the pipe: a group's time runs
  from the end of the last group's work to the end of its own, so draws
  that overlap on the card land in the later group. Every stamp inside a
  pass costs a little; `VCOD_GPU_GROUPS=0` drops the finer groups.
- A CoD4 stretch of world items stamps once, under its first item's group,
  so `world` and `smodel` split CoD4's world time by stretch and not by
  shader. CoD2 stamps each change of group.

## 26. The opaque shaders' arithmetic against 1.7's

### 26.2 The table

Slots with the ps/vs 3.0 macros expanded (`nrm`, `pow` 3, `lrp` 2, `m4x4`
4, `sincos` 8). Retail's off the bytecode (`tools/re/d3d9dis.py --count`
over what `--example techset_shaders` writes): both arms of each branch,
so the shader's size and not one pixel's path. vcod's off
`renderer::shader_ops`, which commit 2474f2332 still has: one material's
path. Technique 9 is the sun with its
shadow map, 7 no primary light, 8 the sun without the map, 11 a spot with
its map. VERIFIED (retail: the bytecode; vcod: the counter, ours):

| path | retail ps instr / fetch / flow / slots | retail vs slots | vcod fs slots |
|---|---|---|---|
| `wc_l_sm_r0c0n0s0` t9 | 131 / 19 / 11 / 140 | 37 | 125 |
| `wc_l_sm_r0c0n0s0` t7 | 41 / 6 / 0 / 48 | 33 | 87 |
| `wc_l_sm_r0c0n0s0` t8 | 57 / 7 / 0 / 64 | 33 | 87 |
| `wc_l_sm_r0c0n0s0` t11 | 89 / 12 / 0 / 99 | 37 | 192 |
| `mc_l_sm_r0c0n0s0` t9 | 116 / 17 / 8 / 125 | 47 | 110 |
| `mc_l_sm_r0c0n0s0` t11 | 78 / 10 / 0 / 88 | 47 | 178 |
| `mc_l_sm_r0c0n0` t9 | 92 / 15 / 8 / 96 | 46 | 76 |
| `mc_l_t0c0n0s0` t8 | 53 / 5 / 0 / 61 | 43 | 73 |

Retail's vertex stage decodes packed normals (`mad v3, c8.xxxy, c8.zzzw`
and the `cross` for the binormal), which vcod reads as floats, so its 33 to
47 slots against vcod's 15 are no gap. 1.7's lit shaders are `_pp`
throughout.

### 26.3 What the bytecode fixes

- Fog is per vertex: every fogged technique computes `saturate(exp2((d *
  fogConsts.z + fogConsts.w) * log2 e))` in the vertex shader (`exp
  o3.w_sat` in `lm_sm_sun_s_tc0n0_sm3.hlsl` and
  `lp_sm_sun_s_tc0n0_dtex_sm3.hlsl`; cod4-world.md 11.1) and the pixel
  lerps by the interpolated value. VERIFIED (bytecode).
- The normal-mapped normal is `N + x T + y B` off the vertex's frame (`mov
  r1, v2; mad r1, r0.x, v4, r1; mad r1, r0.y, v3, r1; nrm`), where CoD2
  sends `N - T - B, 2T, 2B`. VERIFIED (bytecode).
- Retail asks no texture for its size. vcod's image handle carries the
  sampler the image takes, so a fetch needs no `textureNumLevels`.

## 27. The model lighting block in one volume fetch

1.7 reads a model's block with one `texld` of `modelLightingSampler` (s4,
`dcl_volume`): `texld r1_pp, r1, s4` in `mc_l_sm_r0c0n0s0` technique 9's
pixel shader, at the block centre `v7` plus the normal over its longest
axis times `lightingLookupScale` (`mul r1.xyz, r1, c5; mad r1.xyz_pp, r1,
r0.y, v7`). VERIFIED (bytecode, `tools/re/d3d9dis.py`). The image is one
256 x height x 4 A8R8G8B8 volume (`CreateVolumeTexture` at 0x62f6dd,
cod4-world.md 3.2). VERIFIED. vcod reads its volumes in one fetch too; the
hardware filter weights at fixed-point precision, so a lit model may stand
up to 2 levels from the HLSL's arithmetic.

## 28. The sun shadow taps

`wc_l_sm_r0c0n0s0` technique 9 (mp_crossfire) runs each call as four
`add`s of a tap to `s`, four `texldl` of `shadowmapSamplerSun` (s4,
`dcl_2d`), one `add` of `-s.z` to the four reds, one `cmp` to 1 or 0 and a
`dp4` with 0.25: 11 instructions plus four `mov`s gathering the reds, 14
slots. The taps are `def c8` (1/2048, -1/8192) and `def c7.z` (1/4096) both
ways: (-0.5, 0.25), (0.25, 0.5), (-0.25, -0.5), (0.5, -0.25) texels of the
1024 x 2048 map. The compare is ALU work; the sampler only filters (point)
and addresses (clamp). VERIFIED (bytecode). That is the path of a card with no
depth texture; a current one filters the four compares of each tap
(cod4-world.md 3.6.2).

vcod takes the same four taps through a linear comparison sampler. The sampler
clamps at the atlas's 1535 and not at the sun's 1023, which only the far
partition's edge fade reaches. The spot taps clamp half a texel inside the
light's 512 tile, which keeps four lights' tiles apart in one column.

## 29. One lit pipeline per path, as 1.7 compiles a technique

1.7 compiles one shader per technique and material combination. A CoD4
world or model set takes a pipeline keyed by `renderer::cod2::LitPath`: its
material's switches and alpha test and its group's light kind, as pipeline
constants. One shader for all paths compiled 2.4 times the slots and three
times the branches of the split t9 path, whose split stages hold no
`discard`. VERIFIED (`shader_ops` at 2474f2332, ours). `vs_main` reads no constant, so
the prepass keeps one vertex stage and its `@invariant` depths. The load
compiles every key before the first frame, on eight threads.

`lit_pipeline_register_census` (ignored, `renderer/cod2/tests.rs` at
090800851) built each path behind a `LIT_REGS` line for a driver that prints
shader statistics.
RADV does without a card under `VK_DRIVER_FILES=<radeon_icd.json>
RADV_FORCE_FAMILY=navi21 RADV_DEBUG=shaderstats`.
`VCOD_LIT_SPLIT=0` at load keeps the one shader.

## 30. No gamma pass at an identity ramp

- 1.7 has no overbright bits: its dvar names hold `r_gamma` (0x7046d8) and
  `r_ignorehwgamma` (0x7046f8) and no `r_overBrightBits`; the only
  "overbright" string is a spot light dvar's description. VERIFIED
  (strings). `gamma::overbright_bits` says 0 for CoD4 whatever the window.
- At an identity ramp (`GammaPass::identity`) a frame whose last pass can
  write the swapchain draws the post pass and the 2D straight into it. The
  swapchain must be opaque and `Rgba8Unorm`: the 2D's blends leave alpha
  below 1, which the gamma pass overwrote. No shellshock capture may read
  the gamma scene that frame. Every other frame keeps the gamma pass
  (cod11-gamma.md 4).

## 31. The held cull and the ragdolled corpse

- The cull is kept while the eye, the view and the LOD ramp hold bit for
  bit: a held view walks no cells.
- A corpse whose ragdoll runs or sleeps draws the ragdoll's skins. The
  death anim is posed under it, unskinned, for the bones the ragdoll does
  not set (cod4-player-anims.md 10.7.2).
- wgpu defers an encoder's work to `CommandEncoder::finish`, which
  validates and records into the driver, so the profile times `finish`
  apart from `submit`.

## 32. Effects culled and faded as 1.7's

cod4-effects.md 18 has the spawn and draw path. At the sedan spot of this
doc's head 1.7's two rules drop or fade what vcod had drawn whole.
VERIFIED (cod4-effects.md 18, `fx_ranges`):

- `fire/firelp_small_pm` element 2 (`gfx_smk_white_atlas`), 1182 units off:
  alpha 23/255 (fade in 1000 + 200).
- `dust/dust_wind_slow_yel_loop` element 1 (`gfx_smk_white_atlas`), 1600
  units off behind the view: culled by its frustum (flag 0x4, radius 250).

No cell, portal or visibility test stands between an effect and its pixels
(cod4-effects.md 18). Per fragment 1.7's `zfeather.hlsl` and vcod's
`fs_soft*` match: one `floatZ` read, shaded once a pixel under MSAA,
blended per sample.

## 33. 1.7's draw order, and the HUD's dvars

- A CoD4 batch draws at its first soup's place in 1.7's order (cod4-world.md
  12), with a fifth to a third of the pipeline changes of a sorted shader
  list. Pixels move only where two surfaces meet at one depth and
  the later draw takes the pixel: mp_crash's arcade floor overlay and
  mp_crossfire's bullet-hole decals on the plaster wall. There retail's
  order decides. VERIFIED (the frames, ours). No retail capture of those
  views was made. `VCOD_C4_DRAW_ORDER=0` at load keeps the shader list.
- The HUD's menus ask about 94 dvars a frame. A walk over the 128 name
  slots took 19 k instructions a call, 1.8 M of the 2.35 M a frame of the
  `hud` stage. `Cod4Hud::mirrored_dvars` is a table by lowercased name, read
  again when `Gamestate::mirror_version` moves, as it does with every `d`
  into those slots.

## 34. Loading

Every load logs its timeline at info (`laps::begin_load`; `VCOD_LOAD_PROFILE`
appends it to a file). A load starts at the process start under `--connect`,
at a `connect` or at a map change, and ends at the first frame whose session
is live. The gamestate's fragments come 350 ms apart at `sv_maxRate` 5000 as
1.7 paces them (cod4-handshake.md 3): about 3 s of a CoD4 join is no client
cost.

### 34.3 What 1.7 does at load

- Zones load on a database thread: the setup at 0x50b480 calls
  `CreateThread` (import 0x6911b4) with entry 0x48ade0 stored at
  0x14e8a00; `"Failed to create database thread"` (0x6d39d4) is pushed at
  0x4ff2f6 on failure. VERIFIED (disassembly). That the main thread draws
  the loading screen meanwhile is INFERRED from the thread split.
- `"Loading fastfile %s"` (0x6d38a4) is printed at 0x48a0bf for each zone
  in turn. VERIFIED (disassembly).
- `r_preloadShaders` registers at 0x62d42e (dvar pointer 0xd569744; help
  text at 0x707618: "Force D3D to draw dummy geometry with all shaders
  during level load; may fix long pauses at level start."). 0x488bb2
  tests its value after a loaded asset (0x489e50 with type 5) and, when
  set, stores it in a 1024-entry ring at 0xd53e5e0. VERIFIED (disassembly
  and string). That the ring feeds the dummy draws is INFERRED. So 1.7
  leaves shader warm-up to a dvar; vcod's prewarm is that warm-up always
  on.

### 34.4 What a load skips

- A level's prewarm uploads its models as one batch
  (`upload_dynamic_models`): the skins' pipelines are built and their images
  decoded on every core first, in the same upload order.
- An image nothing binds is not read. The pak its read would have flagged
  is flagged without reading (`assets::mark_material_image`,
  `mark_skin_image`, `prop_skin::mark_colour_map`), so the `cp` list holds.
- The client drops the parsed `MapWorld` once the renderer has loaded it. A
  renderer rebuild (`vid_restart`, `r_applyPicmip`) reads the map again.
- CoD1's leaf light trace world is its own build (`StaticLighting::
  collision_for`): the play world traces under the client's patch
  arithmetic with its brush models unlinked, and offline modes build none.
- A CoD4 session is out of the game while a map change loads under the
  loading screen, so the profile times the load, and `--exec-in-game` and
  `cl_avidemo` wait for it.

### 34.5 The heap trim

glibc keeps the pages a load's parses and decodes freed, the worker threads'
arenas included, until `malloc_trim`. The client calls it on a thread of its
own after each load's first frame (`laps::trim_heap`): some 480 MB of a CoD4
client's 1.2 GB go back.

### 34.6 What the trim costs the next load

The next load takes its buffers from fresh pages, 40 to 100 ms of a CoD4
map change, against some 500 MB less resident between loads. glibc has no
trim that keeps pages for the next load. VERIFIED (scratch timer and page
fault counts, ours). `VCOD_HEAP_TRIM=0` turns it off.

### 34.7 The zone cache

`zone_cache::ZoneCache` keeps the walk of each zone under the file's path,
length, modification time and `Keep`, and between loads holds one
level's zones. A map change reuses the stock zones' walks, a map loaded
again its own too. It costs 200 to 265 MB of resident set and takes 0.7 to
1.0 s off a map change on a slow box. VERIFIED (live runs, ours). The
`_load` zone is walked each time. The cache is off in the client's unit
tests, whose live tests run under a memory cap. A `map` of the running map
is no level load in the client.

## 35. `floatZ` written in the depth prepass

### 35.1 What 1.7's prepass draws

- `R_DepthPrepassCallback` (0x658f40, handed to the draw call at
  0x6590fb) turns the scissor on (render state 0xae), then reads the
  view's `needsFloatZ` byte (`GfxViewInfo`+0x13a8, 0x658fa6). Set, it
  binds render target 5 (`mov eax,0x5`, 0x658fb4, into 0x632b60), draws
  the clear quad with the material at 0xcc9a2cc (0x636e90), writes (0, 0,
  0, 1) into the code constant at `+0xb60` (`depthFromClip`,
  0x658fe0..0x658ff9) and takes technique 1; clear, target 6 and
  technique 0. It then draws two surface lists through `R_DrawSurfs`
  (0x612260), `GfxViewInfo`+0x6304 and +0x632c, each a copy with the
  technique patched in (0x659021, 0x65904e). VERIFIED (the code). The
  names (`R_RENDERTARGET_FLOAT_Z`, `TECHNIQUE_BUILD_FLOAT_Z`, `litInfo`,
  `decalInfo`) are INFERRED.
- `R_SetupMaterial` (0x648f10) sends a technique of 1 or less to
  `R_SetPrepassMaterial` (0x648df0): a draw surface's prepass key (bits
  40..41, `shr ecx,0x8; and ecx,0x3` on the high dword) of 3 draws
  nothing; the material is `sortedMaterials[materialSortedIndex]`
  (0xcc98280), on key 0 with `stateFlags` 0x1 (`Material`+0x3d) the one at
  0xcc9a2e0 (`depthPrepassMaterial`); a null `techniques[1]` (`+0x40`,
  `+0xc + 4 * technique`) draws nothing. VERIFIED (the code).
- So the prepass draws the lit and decal lists, world, static models and
  entities alike: every surface whose material has prepass key 0, 1 or 2
  (0x6211d0, cod4-world.md 12.2) and a `build floatz` technique. Blended
  materials have key 3 (every blended world material of mp_crash and
  mp_crossfire, a scratch census of `MaterialOrder::prepass`). VERIFIED
  (the census).
- Key 1 is the alpha-tested ones: their technique 1 is
  `build_floatz_test`, whose pixel shader (`floatz_build_atest.hlsl`)
  `texkill`s on the colour map's alpha times the vertex alpha minus
  0.50196 and writes the vertex shader's `depthFromClip` dot as `oC0`; its
  state has no alpha test and no polygon offset, as every technique 1
  state on those maps. VERIFIED (`--example techset_shaders` on
  `wc_l_sm_t0c0n0s0` through `tools/re/d3d9dis.py`, and the states). A
  model material with a polygon offset in its lit state draws there
  unoffset when its key allows (`mc/mtl_brush_toujanebigbushy`, key 2)
  and not at all with key 3 (`mc/mtl_canopy_metal`). VERIFIED (the keys).
- The view model draws in the lit list behind its depth hack
  (`primarySortKey` lowered, `R_AddDObjSurfaces`), so 1.7's `floatZ`
  likely holds the gun too. INFERRED. vcod's prepass leaves the gun out;
  where the gun covers a pixel the sprites behind it fail the depth test
  either way.

### 35.2 What vcod does

A CoD4 frame at one sample with a feathered effect or world surface in view
and `r_zFeather` 1 writes `floatZ` in the prepass (`fs_floatz`), over the
draws 1.7's prepass takes (`Material::floatz`), alpha-tested ones with the
material's test. Water stays out: its vertex stream is its own. The scene
pass then neither splits for the feather nor copies.

The split's depth copy stays for four samples (a fragment's write is not
the copy's sample 0), for `vc_softParticles` (it fades every sprite, not
1.7's), for distortion alone, for CoD2, and under `VCOD_C4_FLOATZ=0`.

The two differ in `floatZ` where a surface 1.7's set leaves out lies in
front, a polygon-offset one with key 3 (`mc/mtl_canopy_metal`): the copy
holds it. INFERRED (which material). No frame pixel moved at the four
views `floatz_against_the_copy` draws, two on mp_crash and two on
mp_crossfire (`cod4_worldfx_live.rs`); it fails past 200.

## 36. The view moving, and the ragdoll's steps

A held view's cull never walks (31), so a frame time that stands for play
needs `TURN=<deg/s>`.

- A cell's cull groups are a box tree built at load
  (`WorldVis::cell_groups`): a CoD4 static model placement is one cull
  group, and a cell lists hundreds to thousands.

### 36.5 The ragdoll's steps

- 1.7's ragdoll world steps in `Phys_RunToTime` (0x5a6dfb..0x5a6e6b):
  `maxIter` 2 (0x5a6dfb), each step `max(msecStep, (timeNow -
  timeLastUpdate) / maxIter)` (0x5a6e06..0x5a6e19), its time in seconds to
  `Phys_RunFrame` (0x5a6440), `timeLastUpdate` advanced by it, until it
  reaches `timeNow`. VERIFIED (disassembly).
- `g_phys_msecStep` is 0x71e798 (17, 17, 17), set each frame to `min +
  (max - min) * f` from the tables at 0x71e7a4 (17, 17, 17) and 0x71e7b0
  (67, 67, 34) (0x5a6791..0x5a67bb). VERIFIED (.data, disassembly). That
  `f` rises from 0 past 32 awake bodies, and that the ragdoll world is the
  third, is INFERRED (`Phys_RunFrame`, `PHYS_WORLD_RAGDOLL`).
- `ragdoll_fps` (int, default 20, 0 to 100, registered at 0x5ba3f8, dvar
  at 0xcc789ec, "Ragdoll update frames per second") is stored and never
  read: no other instruction names 0xcc789ec. VERIFIED (disassembly).
- So 1.7 steps 17 ms at most twice a frame: at 200 fps one step every
  third or fourth frame, at 10 fps two 50 ms steps; the bodies between
  steps are interpolated (`timeNowLerpFrac`). INFERRED (the loop).

## 37. The sedan's prepass set and its glass

- The stub technique sets are resolved again once the entity and effect
  materials are in (`Map::resolve_material_orders`). The sedan's are stubs
  in mp_crash's zone: unresolved they keep key 3 and no `build floatz`
  technique, and the body falls out of the prepass, which doubled the
  spot's entity time.
- The sedan (`vehicle_80s_sedan1_red_destructible_mp`, 32 drawn surfaces
  here) is 20 opaque surfaces (`mc/mtl_80s_econ_red`,
  `mtl_80s_econ_green_rubber`, `mtl_engine`, `mtl_80s_econdestroy_green`;
  `mc_l_sm_r0c0n0*`, prepass key 0, a `build_floatz_dtex` technique) and
  12 blended ones (`mc/mtl_80s_econ_glass_outside`, sort 39, and
  `_glass_inside`, sort 38; `mc_l_sm_b0c0s0`, `(One, InvSrcAlpha)`, alpha
  test `> 0`, back cull, no depth write, key 3). VERIFIED (the zone, a
  scratch dump through `MaterialOrder`). The glass is two coincident
  sheets a window, outside facing out and inside facing in, both back
  culled (`GFXS0_CULL_BACK`, handed to D3D as `D3DCULL_CCW`;
  cod4-world.md 8), so from outside 1.7 draws the near windows' outside
  sheets and, through them, the far ones' inside sheets. INFERRED (the
  states).
- A CoD4 material whose lit state culls back faces culls on a world entity
  and on the view model too (`Material::entity_cull`). INFERRED for the view
  model (the same material states; no retail shot compared). Drawn two-sided,
  the M4's reload shows the inside of the left sleeve over a sixth of the
  screen. VERIFIED (ours).
  `VCOD_C4_ENTITY_CULL=0` draws every entity two-sided.

## 38. Recording a frame

- `calls` counts each draw of a multi-draw; `draws` counts sorted items, a
  joined entity run once.
- The sun and spot passes' entity casters set state only on a change and
  join an instance's next surface on the same image when its indices follow
  on: a depth-only pass keeps the nearest depth in any order. Pool
  allocations never share rows, so the same indices and base vertex are the
  same rows.
- A shadow layer keeps the static models it drew with their LOD picks.
  While its other inputs hold, comparing the picks replaces a cull test and
  a hash over every caster.
- A corpse keeps its skins against its ragdoll's version, its rig and its
  transform: a ragdoll steps 17 ms at a time (36.5), so at a high frame
  rate most frames draw the last skins.
- The grenade indicators' ceiling trace runs only for a frag that passes
  the indicator's other tests.

### 38.1 The cards the measurements ran on

In the 12-bot fight a Radeon 780M and a desktop RTX 4080 SUPER are held by
the CPU at 1920 x 1080. A Renoir iGPU (Ryzen 7 PRO 5850U) is held by
its GPU, so a cut on the CPU does not reach its frame rate. VERIFIED (live
runs on the three cards, ours). A rule measured on one of them names it.

## 39. The live frames repeat run to run

Every "byte for byte" claim rests on two runs of one build writing the same
frames. A live test that writes frames goes through `run_held` with the
`tests::{clk_now, clk_sleep, since}` clock and sleeps at the top of each
frame loop. Server and client on the wall clock differed on half of the
files, because which snapshot a capture saw rode the frame time, and the
bots' nav graph landed on a tick the wall chose. `run_held` sets
`wait_for_graph` for that.

`cod4_join_menu_draws_offscreen`'s `join.tga` differs every run: its
browser draws a wall-clock ping.

## 41. The map's dynamic entities

516 on mp_crash, 678 on mp_backlot, 1901 on mp_shipment, 141 distinct models
over the stock maps. A map's defs come grouped by model: 28 runs over 28
models on mp_crash, 35 over 35 on mp_backlot, 9 over 9 on mp_shipment.
VERIFIED (the zones, `dynent_dump`). They lead the frame's instances so
their indices hold while bodies come and go (cod4-world.md 13).

A held one's inputs are the same bits frame after frame, so its light box,
its light set and its sorted draws are kept, and only the instances after
the held ones sort again (`EntSorted`). A test build checks each kept
result against a fresh one. What they cost a frame is CPU time, no GPU time
past the runs' spread. `VCOD_NO_DYNENTS=1` leaves them out.

### 41.2 One draw per model's run of instances

A run of entity items and each next run that is the next instance of the
same model on the same surfaces draw as one call, in the scene, the prepass
and the shadow casters. An instanced draw rasterizes its instances in
order, so the same fragments meet the depth test and the blend in the same
order as one call each (the Vulkan spec's primitive order; INFERRED for
every backend wgpu drives). Only a one-stage skin repeats: a second stage
draws after its own instance's first, not after every instance's.

## 42. Entity lighting held across frames

`Cod4EntityLight::frame_sets` keeps each lookup while its lighting origin
and world box hold: the lighter reads the world's clip map alone, no movers.
1.7's `R_AllocModelLighting` keeps a model's block while its lighting origin
holds (cod4-world.md 3.3, INFERRED there).

### 42.1 Writes by their changed span

The light sets, instances, bones and block rows are written from the first
element whose bytes changed to the last one. On a Radeon 780M `finish` rose
0.03 to 0.25 ms with it on the maps that draw dynamic entities, for no
known cause, while `build` fell 0.5 to 2 ms. VERIFIED (live runs, one a
side, ours). `VCOD_WRITE_ALL=1` writes the lists whole, to tell the partial
writes from the rest.

## 44. The 60-bot fight's long frames

The gunner's fight (`MG=`) is mp_carentan's crouch SAW at -508.1 1895.1
178.6, angles 0 314.9 0, from the spot `MG="-526 1913 215 315 3"`. From the
map's other two SAWs the enemies stay behind buildings. It shows the two
kinds of long frame: a body that fills the screen, and a view that turned.

### 44.4 An array indexed by value goes to scratch memory

A `LightSet` is 656 bytes. `light_sets[i]` passed by value and its `lights`
indexed at run time put the whole set into scratch memory on RADV (Mesa
26.3.1): 81920 bytes and 256 VGPRs in the entity pixel shader, one subgroup
a SIMD, 36 ns a fragment, so a body that filled the screen cost 33 ms.
Reading the element in the buffer, or through a run-time index into the
uniform, takes no scratch, 84 VGPRs and 6 ns. A `switch` of constant picks
clears the scratch but holds the set in every register. VERIFIED
(`RADV_DEBUG=shaderstats` and live runs, ours).
`renderer::tests::wgsl_indexes_no_array_value_at_run_time` fails on the
pattern.

A WGSL `const` array indexed at run time costs a copy too: naga copies it
into a local at every index, 80 copies in one `noise_get4f`, and lavapipe
then took 2 to 4 s a stage pipeline, 19 s for all. `noise.wgsl` keeps its
tables in private variables. VERIFIED (timed builds, ours).

## 45. The turned view's walk

- The walk visits a cell once for each portal into it that it opens, and
  tests the cell's tree again under that portal's frustum: 41 visits of 14
  cells from the gun of 44. 1.7's walk does the same (cod4-world.md 9.9).
  INFERRED (9.9's `R_VisitPortals`).
- `Planes4` (`vis.rs`) tests a box against four planes at once, in
  `Frustum::intersects_aabb`'s order of products and sums, so every answer
  is the same bit for bit.
- Tried and dropped: a node wholly inside a plane passing its children that
  plane untested. A portal's frustum is narrow against the tree's boxes,
  so few lie wholly inside one, and the walk got slower. VERIFIED (a
  replay of logged views, ours).

## 46. Reading a pipeline's registers on RADV

### 46.1 The method

- `RADV_DEBUG=shaderstats,nocache` and `MESA_SHADER_CACHE_DISABLE=true` on
  the client. Without `nocache`, RADV prints no stats for a pipeline whose
  stages it already holds: 107 of a CoD4 session's 309. VERIFIED (the
  runs, ours).
- RADV's block names the stage, not the entry point, and the client builds
  its pipelines on several threads, whose blocks interleave. Print each
  `create_render_pipeline`'s label and create one at a time, or use the two
  census tests, which do (29, 54.9).

After 44.4 no stage in any game uses scratch or spills. The entity pipeline
is the widest, 84 VGPRs at 3 waves a SIMD; the world's pixel shaders run at
7 to 10. VERIFIED (shader stats, Renoir iGPU, ours).

## 47. The sun shadow's static redraw

A pixel shader that writes `frag_depth` runs its depth test after itself, so
every covered fragment of the casters launches it: the near partition's
solid casters cover its square about 17 times. Two changes together cut the
redraw to about 40%, and neither helps as much alone. VERIFIED (a scratch
probe on a Renoir iGPU, ours):

- `fs_cast_sun` and `fs_cast_sun_cut` carry
  `@early_depth_test(greater_equal)`. `stored` adds `shadowmapPolygonOffset`
  to the rasterized depth, so with both offsets at or over zero the depth
  written is never less, and a fragment the test would fail on its
  rasterized depth fails on the written one too. The spot tiles keep
  `fs_cast`: their z is clip z times a scale, not the rasterized depth.
- The casters draw nearest the sun first. The order alone changes nothing.

## 48. Render bundles over a turned view: not kept

A world run that holds across a turn needs an indirect draw per batch, with
every batch of the map recorded whether in view or not. The bundle costs 1.9
to 2.2 ms of `finish` on every frame (3090 batches on mp_carentan, a Renoir
iGPU), because wgpu replays it into the driver and tracks each bind group
again. VERIFIED (live runs, ours). A turn changes nearly every batch in view
(852 of 888), since a material's batch holds its soups over the whole map.

## 49. The gather and the walk's revisits

- `WorldGpu::dlight_soups` lists, at load, the soups whose batch takes
  dlights: filtering every soup each frame cost 0.2 ms and kept none on
  mp_carentan. Now that an effect's light falls on the world (cod4-world.md
  3.7) it lists most soups, and only a frame with a light in view walks it. The
  gathered ranges are kept while the cull's key (31) and the props' LOD picks
  hold.
- The walk marks a cull group's soups at most once.
- Tried and dropped for the index copy, one cache miss a range: 2 or 4
  threads, and reading each range's first index ahead. Both were slower.
  VERIFIED (scratch builds, ours).

## 50. The entity pixel shader split by path: not kept

An override constant that folds the paths away takes the CoD2 and CoD4 probe
path from 84 VGPRs to 64 (4 waves for 3) on RADV, but the fight's entity
time did not move: the bodies' vertex work and their draws set it. VERIFIED
(shader stats and live runs on a Renoir iGPU, ours).

## 51. Posing only the bodies the view can show

`Cod4Players::posed_where` steps every body and poses only those a frame
needs: about 40% of a 60-bot fight's live bodies are held.

- `Reach` keeps a body whose sphere (36 units over its origin, radius 112)
  meets the view swept toward the sun, or the sphere of a spot light that
  can take a shadow map and itself meets the view. A shadow texel a visible
  point samples lies on the ray from that point toward the sun, and a
  caster that changes it lies on that ray. INFERRED (the geometry).
- The view is the frame's widest (`widest_view_fov`): the sight's ease steps
  after the bodies pose, so the frame's own fov is not known yet.
- A held body still flashes and traces from its tags, and a name may draw
  over its head. `Cod4Players::finish` and `head` pose it for those alone,
  through the drawn pose's `bone_worlds`, before their readers.
- A corpse (its ragdoll reads the death anim's pose), a gunner on a gun (the
  placement moves him), and every body with a free camera or before the
  first drawn view always pose.

## 53. Lit world and entity runs as multi-draws

Consecutive draws on one pipeline and geometry push their args into one
per-frame buffer and go as one `multi_draw_indexed_indirect`
(`renderer/multidraw.rs`). A run ends at a direct draw, a pass end, a GPU
group stamp and where a fragment count's query begins or ends. Ending it
before every item while the profile counts fragments made the profile
measure the break.

### 53.3 The fight's spread

Four rounds of one build, alternated with another's, spread by 13 to 20% of
their median in the fight and up to 40% in the turn. In `mg60` they stay
under 10%, so a change of a few percent shows there alone. VERIFIED (live runs on a Renoir iGPU, ours).

## 54. Bindless tables

### 54.1 What the renderer binds

- The renderer requires texture binding arrays, non-uniform indexing of
  them and of storage buffers, partially bound arrays,
  `INDIRECT_FIRST_INSTANCE` and the indirect execution downlevel flag
  (`renderer/gpu_caps.rs`). There is no fallback path.
- Image buckets (`renderer/image_buckets.rs`): each 2D image the lit world,
  the entities, the view model and the casters sample is a layer of a
  `texture_2d_array` that holds one (format, width, height, mip count). A
  full bucket doubles by a GPU copy, a map unload resets them all.
- The tables group (`renderer/tables.rs`, `tables.wgsl`, group 1) holds the
  buckets, the probe cubes, the lighting volumes and the storage tables. A
  draw's `first_instance` is its record: a world record is fixed at load,
  one per lit batch, an entity record is written each frame.
- Only the stage path's draw, a `cod4_worldfx` draw and a `vc_shadows` cut
  bind a world stage batch's own groups; a lit batch that is none of them
  builds none (`world_load::reads_tables_alone`).

### 54.2 Why buckets

A bind of an image array costs 34 to 50 ns an element, padding included,
because wgpu-core walks every texture of a bound group. The layout's size
costs nothing. A frame binds the tables in each pass and after each direct
draw, so with one array slot an image a 1500-slot array loses to separate
bind groups past about 8 binds a frame. A bucket makes the walk one texture
a bucket. VERIFIED (a recording bench on wgpu 31.0.1, two adapters, ours).

### 54.3 What the compilers accept

- naga 31 accepts a `binding_array` element passed to a helper that takes
  `texture_2d_array<f32>`, marks the array reads `NonUniform` and reports
  no derivative-uniformity error. `enable wgpu_binding_array;` is
  required. VERIFIED (tests, ours).
- A per-material `binding_array<texture_2d_array<f32>, 4>` of one-layer
  views stopped the client in a pipeline creation on an RTX 4080 SUPER
  (NVIDIA 620.85.02), with no panic. VERIFIED (four runs, ours). Which
  construct NVIDIA's SPIR-V compiler trips on is not known, and RADV and
  lavapipe cannot catch it. A change to the tables' shaders needs a run on
  an NVIDIA card before it merges.

### 54.5 The spread of an A/B

The frame rate held within 3% on the Renoir iGPU over the whole change while
the run medians of the fight's GPU total spread by 20%. The first run of an
evening on the 4080 ran at half the later ones' rate: leave it out. VERIFIED
(live runs, ours).

### 54.8.5 The buckets fitted to their use

- Doubling leaves about a third of the layers spare after a load. The load's
  first frame in game shrinks each bucket whose spare layers hold
  `FIT_MIN_SPARE` (1 MiB) or more, which frees 46 to 133 MiB a map. On
  mp_crossfire 16 of 75 buckets hold 98% of the spare bytes; fitting every
  one took up to 63 ms on the main thread.
- Until the GPU has run a copy the old array and the new one are both
  alive. In one submit that peak was 340 MiB over the load's own figure, so
  the buckets go in batches of at most `FIT_BATCH` (64 MiB) of new arrays,
  each waited on: 86 MiB over, for about 20 ms more. VERIFIED (wgpu's
  `texture_memory` counter on a Renoir iGPU, ours).
- An image placed after the fit doubles its bucket again. Runs of CoD1, UO
  and CoD2 saw that once, two buckets in under 2 ms. VERIFIED (a log line
  of the time, since removed; lavapipe).

### 54.9 The record index in the fragment stage

- ACO compiles a flat input as a per-lane value: a pixel wave may hold
  several primitives, each with its own. A fragment stage that reads the
  tables at a flat index therefore chains per-lane loads, with a wait
  before its first sample. The vertex stage reads the record and hands its
  fields on flat (`load_flat`): 3% off the held view's opaque pass, 40 to 36
  VGPRs on the sun paths. VERIFIED (the ISA under `RADV_DEBUG=shaders`, and
  live runs on a Renoir iGPU, ours).
- What stays is a loop around every image read over the bucket index
  (`v_readfirstlane_b32`, `s_load_dwordx8` of the descriptor, the sample).
  `subgroupBroadcastFirst` would end it only if a pixel wave never holds two
  draws of one multi-draw, which is not known. INFERRED (the ISA).
- `lit_pipeline_register_census` and `table_pipeline_register_census`
  (`renderer/cod2/tests.rs` at 090800851, ignored) built the pipelines one
  group at a time behind a `LIT_REGS` line.
- `push_world_records` copies a brush model's whole span of records, though
  a draw reads only its own batches' rows: at most 34 KiB and 38 us a load
  over the stock maps.
