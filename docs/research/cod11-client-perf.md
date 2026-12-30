# CoD1 and UO client frame time

What retail's CoD1 renderer does per pass and per pixel, and the rules
vcod's CoD1 and UO frame follows because of a measurement.
`cod4-client-perf.md` 1 has the profile, `tools/cod4_perf.sh`'s header the
recipe (`GAME=cod1` or `GAME=uo`).

On CoD1 and UO the spectator stands still at the map's spectator spot, so
two runs draw the same triangles. A player's view goes where the spawn and
the fight put it: fps moves up to 2x between runs of one build.

Retail 1.1 under Wine draws mp_carentan's spectator spot at about 700 fps at
2048 x 1536 (4:3) on a card where vcod drew it at 660 at 1600 x 900. A 4:3 view holds 3.56 fragments a pixel there, vcod's Hor+ one 4.29.
VERIFIED (runs on one card). Whether the GPU holds retail's frame is not
known.

## 4. The GPU frame against retail's renderer

Retail CoD1 is a Q3-lineage OpenGL renderer: one draw per shader stage
over a shader-sorted list, a texture and lightmap pair collapsed into one
multitexture draw, no depth prepass, and the gamma ramp (with the
overbright shift) in the display hardware (`cod11-gamma.md`).

### Multisampling

- CoDMP.exe asks for no multisampling. `R_Register` (0x4b3300) registers
  `r_ati_fsaa_samples` at 0x4b33e4 with the default "1" (0x5685e4) and
  flags 1, and stores the handle at 0x16c39a4 (0x4b3407); no instruction
  in the module reads 0x16c39a4. VERIFIED (the disassembly).
- The pixel format comes from GDI's `ChoosePixelFormat` (called in
  0x461390), whose descriptor has no sample field; the
  `wglChoosePixelFormatARB` string sits only in the GL entry point names
  and their error lines, and no decompiled function calls it. VERIFIED
  (the decompile and strings).
- vcod's default is retail's 1 in every game (`Shell::register_aa_samples`).
  An unstamped vcod config's `seta r_aaSamples "4"` loads as 1; any other
  value it holds stays (cod11-console.md 8).

### The depth prepass

Retail has none. `r_vc_depthprepass` (cod4-client-perf.md 12) is off by
default on CoD1 and UO, where it takes no world draws (`takes_prepass`):
drawing the entities' first stages twice costs more than it saves, 8 to 10%
of the opaque pass on lavapipe. The bytes are the same either way.
VERIFIED (`cod1_identity_ramp_frame_matches_the_gamma_pass_and_the_prepass`).

### Draws and stages

- A world draw is retail's: one a batch (shader and lightmap page) a stage,
  in the sorted list's order. Two batches never share a bind group, so
  there is nothing to join. A world fragment is one or two texture reads,
  too cheap for a world prepass to pay. INFERRED.
- A two-stage lightmapped surface is one draw. On mp_carentan all but 6 of
  the 194 materials have no script stages and draw texture times lightmap
  in one fragment; of the 6 only `paper_fleur_wcoldpapr1_nodlight` is
  CollapseMultitexture's lightmap-then-filter row (0x4fb530), which
  `parse_shader` folds. mp_harbor: 4 scripted, none collapse; mp_depot: none
  scripted; mp_cassino: 7, none; mp_foy: 16, the same pair. VERIFIED (a
  census over the maps' materials and the shader library).

### The gamma pass

- Full screen, retail's ramp doubles every byte after the 2D has blended
  in the framebuffer, so vcod's ramp must run after the HUD. INFERRED
  (cod11-gamma.md 4).
- At an identity ramp (windowed, `r_gamma` 1) a frame with no post pass,
  bloom, shafts, `vc_ssao` or `vc_shadows` draws the scene and the 2D
  straight into the swapchain (`scene_direct`). It needs the swapchain in
  `Rgba8Unorm`, which the client's `swapchain` log line names; lavapipe's
  Wayland surface lists none, so runs there keep the pass.

## 5. Fill per pixel against retail

mp_carentan's spectator spot shades about 1 screen of world and 3 of static
models, nearly all of them foliage cards in front of the eye.

### A static model is one-sided

- `GL_Cull` (CoDMP.exe 0x4d5670) takes the shader's cull type in esi:
  2 is `glDisable(GL_CULL_FACE)` (0xb44), 1 `glCullFace(GL_BACK)`
  (0x405), 0 `glCullFace(GL_FRONT)` (0x404); the mirror flag at
  0x16d8c50 swaps the two faces. VERIFIED (the disassembly).
- The type is the shader's dword at +0xa8 (the parse buffer 0x11e6778,
  its cull 0x11e6820): every stage iterator loads `[shader+0xa8]` into
  esi before the call (0x500c26 in `RB_StageIteratorGeneric`, 0x5057cc,
  0x505a5c and 0x505cc9 in the static model surface's). VERIFIED (the
  disassembly). `cull`'s parse sets it to 2 on one triple of names and
  to 1 on another (decompile at the "missing cull parms" warning), the
  strings `none`, `twosided`, `disable` and `back` beside them. VERIFIED;
  which names make which triple is INFERRED from Q3's `ParseShader`.
- A shader starts zeroed (0x4fc6ba, `rep stos` over 0x66 dwords from
  0x11e6778), so a skin with no `cull` draws one-sided. VERIFIED (the
  disassembly). No 1.1 model shadertype says `cull` (all of
  `shadertypes/model/*.stype` in pak0-6); UO's `*_cullnone*`,
  `cloth_maskcullnone`, `foliage_blend2` and the propellers do.
  VERIFIED (the paks).
- vcod culls a prop whose skin's template is not `cull none`
  (`prop_skin_two_sided`), on CoD1 and UO only. Drawn two-sided, the inner
  faces of foliage show through the cut, and the spot above shades nearly
  twice the prop fragments.
- An xmodel's faces wind opposite to the map's. The load turns a prop's
  triangles round, so one cull serves the map and the props. VERIFIED (ours).
- A prop whose skin draws through stages (a `skins/` block, or a template of
  more than one stage or a blend) is one-sided like the rest, its sprites
  aside. VERIFIED (the iterators above). mp_chateau's staff car has its
  mudguards, running boards and roof as two sheets back to back, surface 2
  lit outwards and surface 0 inwards. Drawn two-sided, the inner sheet lands
  over the outer one: a mudguard read 21 21 23 for retail's 65 63 59.
- VERIFIED (census of every `misc_model` of the 1.1, 1.5 and UO paks): of the
  opaque staged skins only the staff car has such sheets, and UO's potted plants
  of mp_cassino have blended ones. The glass of 29 vehicle models and of
  mp_ship's yacht is an `_in` and an `_out` shell, of which retail draws the one
  that faces the eye.
- An entity's draw culls the same way (`Material::entity_cull`), sprites
  aside. Every US, German and British helmet of 1.1 is two shells on the same
  vertices, the second wound and lit inwards (`USAirborneHelmet`: 97 of its 194 triangles). Drawn
  two-sided, the inner shell lands last on equal depth and the helmet is lit
  from behind, near black. VERIFIED (the paks; retail's shot of a US helmet
  in mp_carentan).
- The view model culls the same way. Drawn two-sided, the Thompson shows the
  open end of its left sleeve as a beige flap at the bottom of the screen,
  standing and prone. VERIFIED (retail's first-person shots of 1.1, 1.5 and
  UO, which show the ground there). UO's bazooka has a disc in its sight that
  faces away from the eye: two-sided, it blacks the sight out. VERIFIED (a
  retail demo with the sights up, 50 ms a frame).

### The alpha test where nothing is cut

A shader with a `discard` keeps a GPU from writing depth before it runs. A
CoD1 world or prop image none of whose uploaded levels holds alpha under 128
draws through `fs_main_solid` or `fs_prop_solid`, the same colour with no
discard (`uploads_cutout`): a sample filtered from texels all at 128 or more
never falls under 0.5, so no pixel changes. VERIFIED (a frame comparison,
ours).

## 6. The static models' pick, cull and order

- LOD. `xmodel/FullSpikeyShrub`, the bushes at that spot, lists 1500 / 2500
  / 0 and stands at 245 to 536 units at `modelscale 2`. Retail's pick
  (`lodDist = lodScale * d / 2`, xmodel-v14-format.md "LOD selection") is
  LOD 0 whatever `r_lodscale` up to 3. VERIFIED (the descriptor; the rule).
- Cull. Retail adds a static model when its box passes the visited
  cells' frustums (0x4e4440 over a cell's list at +0x38, 0x4e42b0 the
  plane tests); vcod's `prop_visible` is the same test.
- Order. Retail sorts a shader's surfaces by entity number (the world's is
  0x3fe, its shifted 0x3fe00, stored at 0x16c5344 / 0x16c5348 by
  0x50b427 and 0x50b431), and a static model's number is its place in the
  `RE_AddRefEntityToScene` calls; the add loop at 0x50b4c4 walks the
  cells in index order and each cell's list in turn. VERIFIED (the
  disassembly). INFERRED: so retail's order within one skin follows the
  cell list, not the distance. vcod's follows the entity lump.
- Measured, not kept: a skin's placements nearest first cut the prop
  fragments by 4 to 5%, moved no time, and moved a pixel where coincident
  placements tie. VERIFIED (lavapipe, ours).
- The cached cull misses when the predicted eye moves by one float step,
  about one frame in six for a standing spectator. A miss runs the full
  walk, which retail runs every frame.

## 7. The own body, and what a drawn body's sum costs

- The own view's body joins the drawn pair so that `playFxOnTag` finds its
  tags (`cod11-events-and-fx.md`, `playFxOnTag`). Every body's clocks, swings
  and controllers step every frame, because they carry state; the own one's
  pose is taken only when a tag is read (`HeldPose`, `EntityScene::tag_pose`).
- Any other live body off a gun is posed when its box meets the frame's
  frustum, `vc_shadows` is on or the frame reads its tags
  (`EntityScene::finish_bodies`, `LiveCx::tagged_bodies`). 30 to 76% of the
  bodies stay held, and `bodies` loses 28 to 69% of its instructions, the
  main thread 12 to 27%. No pixel moves. VERIFIED (four demos of 12 to 60
  bots on 1.1 and UO, all 3569 frames compared, ours).
- A drawn body poses through the engine's records alone and builds its locals
  off them (`playerpose::pose_player_engine`), because that is the client's
  clip sum (cod11-movers.md 15.8.3). The slerped blend beside it, which the
  records overwrote, was 13 to 17% of `bodies`. VERIFIED (instruction counts
  of the four demos above, ours). Skinning off the records' worlds would drop
  the way back through the locals, with other last bits.
- A cell's occluder volumes are built once a walk: they depend on the cell
  and the eye alone, and the walk visits mp_carentan's 22 cells 137 times.
  The visits themselves are retail's, each path narrowing the frustum
  differently.

## 8. What a frame lights

- A model off the grid samples of the map's compile traces up to eight
  points (cod11-light-grid-and-leaf-lights.md 7), a ray a leaf light and
  nine to the sky each. That was 80% of the main thread on mp_kursk and 94%
  on mp_rhinevalley. The rays start in the leaf walk
  (bsp-ibsp59-format.md, "The leaf walk"), and only a model in the view has
  them traced (`StaticLighting::settle`, `Renderer::write_entity_lights`).
- A placement under a flash is lit again at the LOD the frame draws
  (`renderer/prop_relight.rs`).
- Instructions of the main thread before and after, millions a frame,
  mean / 99th percentile / worst, `timedemo 1` and `cl_avidemo 20` on
  lavapipe. No pixel moves. VERIFIED (all 7063 pictures compared, ours). In
  "turns" the player turns half round every 1.25 s.

| Demo | `build` before | after | main thread before | after |
|---|---|---|---|---|
| UO mp_rhinevalley ctf, 30 bots, turns | 135.9 / 553 / 901 | 6.8 / 60 / 92 | 143.9 | 14.8 |
| UO mp_kursk ctf, 20 bots, turns | 17.9 / 67.6 / 195 | 2.1 / 22.9 / 53 | 22.2 | 6.4 |
| UO mp_kursk ctf, 20 bots | 14.9 / 64.4 / 236 | 0.9 / 5.8 / 31 | 18.6 | 4.6 |
| UO mp_carentan, 60 bots | 8.4 / 24.0 / 28 | 1.2 / 1.6 / 2 | 16.6 | 9.4 |
| 1.1 mp_carentan, 40 bots, turns | 2.4 / 13.7 / 26 | 0.8 / 4.0 / 8 | 8.6 | 7.0 |
| 1.1 mp_carentan, 60 bots | 2.2 / 12.0 / 21 | 1.2 / 3.6 / 9 | 10.8 | 9.8 |
| 1.1 mp_carentan, 12 bots | 1.2 / 9.1 / 14 | 0.4 / 1.3 / 2 | 4.8 | 4.1 |

- The worst frames left are those after a respawn or a turn, in which many
  models come into the view at points nobody has read.
- Measured, not kept: tracing up to four waiting points a frame for models
  outside the view. At 100 frames a second it took 15% off the 99th
  percentile on both UO maps and added 25 to 46% to the mean.
