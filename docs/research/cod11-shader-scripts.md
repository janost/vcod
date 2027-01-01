# CoD 1.1 shader scripts

What CoD's material scripts contain, what vcod implements of them, and where
it diverges on purpose. VERIFIED means measured against the stock assets or a
binary, or seen in the running client; INFERRED means read off the RTCW
sources or asset shape. RTCW references are RTCW-MP's `src/renderer/*.c`, the
closest public ancestor of the CoD 1.1 renderer. vcod's parser and runtime
math live in `crates/common/src/shader.rs`, the drawing in
`crates/client/src/renderer.rs` with `renderer/` and `crates/client/src/sky.rs`.

## 1. What shader scripts are and where they live

CoD 1.1 keeps the Q3/RTCW material-script system: a BSP soup material name is
looked up in a shader library parsed from `scripts/*.shader` blocks across all
mounted paks; a name with no block is used as a plain image path. Block
syntax is Q3's `{ keyword args ... { stage } }`. CoD-specific placements:

- World materials resolve from `scripts/*.shader` in `main/` paks; every
  authored stock block sits in pak4, pak5, pak8 or pak9 of a 1.5 install
  (VERIFIED by census, §2).
- Effect shaders live in `fxshaders/` inside `pak5.pk3`, not `scripts/`, and
  are almost all additive (`blendfunc gl_one gl_one`).
- United Offensive adds its own scripts under `uo/`, e.g. the MP sky blocks in
  `uo/pakuo01.pk3 : scripts/gmi_sky.shader` (VERIFIED: the
  `textures/skies/noville` block read out of that archive).

The renderer never reads a `Shader`: `ShaderLib::materials` compiles each
block into the game-neutral `material::Material` (`Material::from_shader`),
which resolves the sort (section 5), the polygon offset, the dlight draw
(section 3) and the sorting stage's images, and keeps the stages as parsed.
`client_tools material_keys <out>` writes what the renderer derives from every
stock block and `.stype` template.
`cargo run -p vcod-common --example dump_shader -- <shader>...` prints the
parsed stages of named blocks from the install `COD_DIR` names.

## 2. Census

Method: parse every `.shader` entry from the stock `pak[0-9].pk3` of a 1.5
install (assets identical between 1.1 and 1.5) and cross-reference block names
against the soup-material set of every map in those paks.
Counted 2026-08-26. `crates/common/tests/shader_corpus.rs` (needs `COD_DIR`)
reads the stock paks alone, since server downloads drop third-party
`zzz_*.pk3` files into `main/`.

Headline numbers on that install, each VERIFIED (counts):

| measure | value |
|---|---|
| distinct authored blocks in stock paks | 604 |
| distinct world material names across stock maps | 2441 |
| of those with an authored block | 301 (rest are implicit image paths) |
| world-referenced block instances, summed over maps | 302 |

Stage-keyword counts over the stages those world blocks expand to (a block has
one or more stages):

| keyword | share / count |
|---|---|
| rgbGen | 92.9%: exactVertex 180, vertex 88, identity 21, identityLighting 15, const 12, constLighting 11, wave 2 |
| blendFunc | 65.3% |
| alphaGen | 37.3%: vertex 111, const 19 |
| tcMod | 40.7%: scroll 166, scale 93, turb 57, transform 9, rotate 1, stretch 0 |
| tcGen | 26%: vector 90; nv_* only behind `requires` gates; environment ungated in mp_ship's six door and window blocks (§3) and stalin_1wet |
| depthWrite | 18.4% |
| alphaFunc | 18.6%: every occurrence GE128 |
| animMap | one block |

blendFunc pairs in world blocks: src_alpha/one_minus_src_alpha 141,
one/one 51, src_alpha/one 18, dst_color/zero 17, plus the shorthands
(`add`, `filter`, `blend`). `nextbundle` appears in roughly 140 world blocks
(water `$lightmap` bundles, terrain blends, foliage, facades, windows, flags):
two-bundle stages are core CoD grammar.

A `$lightmap` bundle must carry the same overbright as the implicit
texture-times-lightmap path, or coplanar surfaces split in brightness:
`scripts/terrain.shader` overlays (`rgbGen exactVertex` + `alphagen vertex`
over `map $lightmap` `blendFunc filter`, polygonOffset) sit on base ground
soups whose material is the raw image path with no script at all, and the
pair must shade identically for the vertex-alpha cross-fade to read as one
surface (mp_brecourt: 19 staged overlay soups over 65 implicit base soups).
So vcod applies its x2 overbright to `$lightmap` bundles in `fs_stage`
(`shader.wgsl`).
A stage with no `$lightmap` bundle takes that x2 itself unless it, or a
later `$lightmap` stage, multiplies the framebuffer (`cod11-gamma.md`
section 5).

Sky: every stock MP map carries at least one sky-parms material among its soup
materials (pinned by the corpus test's skyless assertion), and every stock
skyParms line is `skyParms env/<name> 512 -`: farbox plus cloud dome at height
512, never an inner box.

## 3. Grammar subset implemented

The parser accepts the keywords below; anything else inside a stage warns once
per (block, message) via `WarnSet` (`shader.rs`) and is skipped. Script
damage retail's own parser warns about, and keywords vcod reads but
approximates, go to `WarnSet::note_once` (debug) instead, so a stock install
of 1.1, 1.5 or UO loads with no shader warning (`shader_corpus.rs`,
`stock_shaders_parse_without_warnings`). A keyword's arguments are the rest
of its line (below). RTCW line anchors from `tr_shader.c` unless noted.

| token | RTCW anchor | vcod notes |
|---|---|---|
| map / clampmap | ParseStage :529 | image resolved through `assets::resolve_bundle_image` (`assets.rs`); the load flags before the name are read (below) |
| animMap | no RTCW form (CoD's own) | `animMap <fps>`, then one `map` line per frame (below) |
| multiplyImage | no RTCW keyword (CoD-only) | folded into the stage's gens (below) |
| nextbundle | no RTCW keyword (CoD-only) | opens bundle 1 of the same stage (`shader.rs` nextbundle arm) |
| blendFunc | ParseStage :529 | full factor pair plus shorthands add/filter/blend; after `nextbundle` the bundle's texture environment instead (below) |
| alphaFunc GE128 | ParseStage :529 | cutout band; GE128 is the only form the corpus uses |
| rgbGen / alphaGen forms | ParseStage :529 | exactVertex, vertex, identity, identityLighting, const(Lighting), wave, entity, oneMinusEntity; alphaGen vertex/const/entity |
| tcMod scroll/scale/turb/transform/rotate/stretch | ParseTexMod :321 | runtime math in §4 |
| tcGen (or `texGen`) vector / lightmap / environment | ParseStage :529 | vector basis dots world position in the VS; environment reflects the view (below); other forms drop the stage with a warning |
| depthFunc lequal / equal / always | no RTCW keyword (CoD-only) | entity and viewmodel stages honour it; a world stage draws `equal` where no stage of its block wrote depth before it, else `LessEqual` (below) |
| depthWrite | ParseStage :529 | explicit keyword beats the blend default (`depth_write()` in `shader.rs`) |
| cull / polygonOffset / nopicmip / nomipmaps / surfaceParm | ParseShader :1367 | surfaceParm sets water/sky flags among others |
| portal | ParseShader :1367 | sort 1; vcod draws no portal view |
| sort | sort-name table tr_shader.c :1224-1242 | mapping in §5 |
| skyParms | ParseSkyParms :1152 | farbox + cloud dome; see §6 |
| sunfile | no RTCW anchor (CoD-only) | argument stored on the block (`Shader::sunfile`), resolved to `scripts/<name>.sun` and drawn as the sun disc (§8) |
| deformVertexes | ParseDeform (tr_shader.c) | wave, flap, bulge, move, normal, autosprite, autosprite2 drawn; syncNormal, projectionShadow, text0-7 consumed inertly (§8, "Vertex deforms") |
| fogvars / skyfogvars / waterfogvars / nofog / tesssize / light / entityMergable / clampTime / radialNormals / fogParms / picmip2 / nolightscale / qer* / q3map* | ParseShader :1367 | consumed as known tokens; script fog values stay inert, MP fog rides configstring 12 (§8) |

CoD-only stage keywords read out of CoDMP.exe 1.1's stage parser
(0x4f8390):

- VERIFIED, 0x4f8990..0x4f89f9: `depthfunc` (string 0x547fac) takes
  `lequal` (0x547f20) for GL state 0, `equal` (0x547f18) for 0x20000 and
  `always` (0x547f10) for 0x40000; anything else warns "unknown depthfunc"
  (0x547ee0), and the keyword is refused inside a `nextbundle` (0x547f6c).
  The GL state setter 0x4d57b0 turns 0x20000 into `GL_EQUAL` and 0x40000
  into `GL_ALWAYS` (`cod11-light-grid-and-leaf-lights.md` section 13).
- VERIFIED, 0x4f9838..0x4f9859: `tcGen environment` (0x5478a8) stores
  texgen 4 in the bundle (`+0xa0`) and ORs 2 into the shader word at
  `0x11e67c8`; `lightmap` (0x54789c) stores 2 and `vector` (0x55b358) 6
  with its two basis vectors at `+0xa4` and `+0xb0`, Q3's `texCoordGen_t`
  numbering.
- VERIFIED, 0x514d40 (called from the texgen switch at 0x500520): per
  vertex, `v = normalize(viewOrigin - xyz)` (0x42dd30, the 0x5f3759df
  reciprocal square root with one Newton step), `d = n . v`,
  `r = 2 d n - v`, then `s = (r.y + 1) * 0.5` (constants 1.0 at 0x568e60,
  0.5 at 0x568e70) and `t = 0.5 - r.z * 0.5`: RTCW's
  RB_CalcEnvironmentTexCoords unchanged. `viewOrigin` is read at
  0x16d8dd8, `+0x30` of the orientation at 0x16d8da8 whose model matrix
  sits at `+0x3c` (0x16d8de4, loaded by the surface loop at 0x4d6ad5).
  INFERRED from that layout, which is RTCW's `orientationr_t`: the eye and
  the vertices are in the entity's frame, so the reflection turns with the
  model, not with the world.
- VERIFIED, 0x4f3660..0x4f3709: the image parse compares `$lightmap`,
  `$whiteimage`, `*white` and `$dlight` through 0x44aa90 (count 99999), which
  upper-cases both sides, so any case matches. Stock
  `objective_incomplete.stype` (`pak4.pk3`) says `$whiteImage`.
- VERIFIED, 0x4f35dc..0x4f3626, the image parse: `only16bit` (0x54a5d4),
  `only32bit` (0x54a5c8) and `noopt` (0x54a5c0) are flags before the image
  name (`noopt` ORs 0x100 into the image flags), so `map noopt
  $texturename` in `viewhands.stype` names `$texturename`.
- VERIFIED, 0x4f34ad..0x4f35ac, the same loop: `nopicmip` (0x54a62c),
  `picmip`, `nomipmaps`, `mipmaps`, `clamp` (0x559bd4, image flags 0x30),
  `clampx` / `clamps` (0x10), `clampy` / `clampt` (0x20) and
  `heightToNormal` (0x54a5e0, flag 0x40), which reads a number after it.
- VERIFIED, 0x4f35aa..0x4f35d7: that number is the line's next token
  through `atof`. A 0 puts the token back (0x4499b0) and leaves the scale
  1.0 (0x3f800000), so the token is the image name. Stock
  `scripts/river_pj.shader` says `map heightToNormal textures/sfx/wave_bump`.
- VERIFIED, 0x4ec490 (the image upload): `GL_TEXTURE_WRAP_S` (0x2802, the
  call at 0x4ec6e9) is `GL_CLAMP_TO_EDGE` (0x812f) when image flag 0x10
  is set and `GL_REPEAT` (0x2901) otherwise; `GL_TEXTURE_WRAP_T` (0x2803,
  0x4ec70f) the same on 0x20. So `clampx` clamps `s` only and `clampy`
  `t` only. vcod keeps them per bundle (`shader::Clamp`) and samples
  through a sampler clamped on that axis (`tex_samplers.wgsl`, stage flags
  `CLAMP_S`/`CLAMP_T` for bundle 0, `CLAMP1_S`/`CLAMP1_T` for bundle 1).

Tokens and lines, CoDMP.exe 1.1 unless noted; CoDMP.exe 1.5 (0x4f8f50)
and CoDUOMP.exe (0x4fea30) parse stages with the same keyword strings:

- VERIFIED, 0x449fc0: every keyword's argument read calls the tokenizer
  0x449c10 with its line-break flag 0, Q3's `COM_ParseExt(text, qfalse)`;
  the keyword reads pass 1 (0x4fa950). 0x44a130 skips to past the next
  `\n`, `SkipRestOfLine`.
- INFERRED from Q3's `COM_ParseExt`, which that call matches: with the
  flag 0 the tokenizer returns an empty token at the end of the line, so
  an argument never comes off the next line and a missing one reads
  empty. The stock corpus agrees: read so, it leaves no token over on
  any install. vcod's tokenizer emits a line-break token
  (`shader::NEWLINE`) and each handler sees only the rest of its line.
  Trap: arguments that run on across lines let stock water's
  three-number `tcMod turb 2.03 0.2 1.03` eat the next line's `rgbGen`,
  and every `rgbGen wave` leave its frequency behind (`unknown token 1.5`,
  49 of them on UO).
- VERIFIED, 0x4f1b40, `tcMod`: each form reads its numbers and returns
  with "missing tcMod turb" (or the form's own message) before counting
  the tcMod when one is empty, so a short `turb` adds no tcMod. vcod drops
  it the same way (`turb` takes four numbers, base first).
- VERIFIED, 0x4f1980, genfuncs: `sin` 1, `square` 2, `triangle` 3,
  `sawtooth` 4, `inversesawtooth` 5, `noise` 6; any other warns "invalid
  genfunc name" and reads as sin (`mov eax,1` at 0x4f1a39). 0x4f1a40 reads
  the four numbers and stops at the first empty one, the rest left 0.
- VERIFIED, 0x4f85a0 and 0x4f9926..0x4f997a, `animMap` and
  `oneshotanimMap`: the rate, then `SkipRestOfLine`. Each `map` after it
  stores its image in the bundle's next frame slot (0x4f84c1, the count
  at bundle `+0x84`), and a second
  `map` in a bundle whose rate is 0 warns "multiple 'map' specifications
  without preceding 'animmap'" and fails the shader. The stock form is
  `animMap 17` over seventeen `map` lines (`fxshaders/pj_fx.shader`,
  `jh_fx.shader`); UO's `bodyFlameAnimating` lists its frames on the
  `animMap` line, which retail skips, so that stage has no image ("bundle
  with no map"). Reading Q3's inline list instead draws the last `map`
  line still.
- VERIFIED, 0x4f946e, `multiplyImage`: up to four arguments off the line,
  each `identityLighting` (the renderer's identityLight, 0x16c55b0) or a
  number; one sets rgb and leaves alpha 1, three set rgb, four rgba. It
  must precede the stage's images, and the factors reach the image loader
  0x4f3410 (its fifth argument), which scales the texels. INFERRED: a
  factor of at most 1 scales the stage's colour the same way, so vcod
  folds it into the gens (`fold_multiply`): the stock use, the three-unit
  window stages of `surfacelight.shader` and UO's `ra_stanjel.shader`
  (`multiplyImage identityLighting` under `rgbGen identity`), is their
  two-unit stage's `rgbGen identityLighting`.
- VERIFIED, 0x4f1890, destination blend names: `GL_ONE`, `GL_ZERO`,
  `GL_SRC_ALPHA`, `GL_ONE_MINUS_SRC_ALPHA`, `GL_DST_ALPHA`,
  `GL_ONE_MINUS_DST_ALPHA`, `GL_SRC_COLOR` (0x30) and
  `GL_ONE_MINUS_SRC_COLOR`; an unknown name warns and reads `GL_ONE`.
  A `blendFunc` with one non-shorthand name warns "missing parm for
  localFunc" and leaves the blend unset (0x4f8b5e); `smokecolumn`'s
  `blendFunc multiply` is that.
- VERIFIED, 0x4f8c21..0x4f8e5b: an unknown `rgbGen` warns and skips the
  line, keeping the stage's gen (`skins/gradient1`'s `rgbGen dot`);
  `alphaGen entity` (0x4f9014) is a form it knows. INFERRED from Q3's
  `AGEN_ENTITY`: the entity's `shaderRGBA` alpha; vcod draws it opaque,
  the world entity's.
- VERIFIED, `rgbGen entity` (0x4f8d11, gen 3) and `oneMinusEntity`
  (0x4f8d30, gen 4): 0x514ac0 copies the current refEntity's `shaderRGBA`
  (`+0x6c`) to every vertex, 0x514b00 writes 255 less each byte. The light
  plays no part. No stock script of 1.1, 1.5 or UO uses either.
- VERIFIED, who writes that colour on a model: the cgame zeroes a refEntity
  (0x27 dwords) before it fills it, and only three places write white over
  the zero: the player (0x30028210), the corpse (0x30028400) and the view
  weapon (0x30036cf0). 1.5 has the same three (0x300295f8, 0x300297f3,
  0x300386fa), and so has UO (0x3003443b, 0x30034746, 0x30045daf). An item,
  a missile, a mover, a script model and a turret keep zero, so `entity`
  draws them black and `oneMinusEntity` at the texture's full colour.
- INFERRED: the world's entity (0x16c508c) and the 2D one (0x16d8e7c) are
  zero too, as nothing in CoDMP.exe writes their colour. vcod draws a world
  stage so; a HUD quad's `entity` stage takes the quad's own colour. An
  effect's debris model is zero as well: no stock emitter has an `rgb` key.
- VERIFIED, 0x4f8f94..0x4f8fcc: `alphaGen const` hands its token to
  0x526353, multiplies by 255 (0x5690c0) and stores the byte at `+0x683`;
  nothing looks at the text past the number. INFERRED: 0x526353 is the
  CRT's `atof` (xmodel-v14-format.md 5.3.2). So `textures/common/mirror`'s
  `alphaGen const 0.1f` is 0.1.
- VERIFIED, 0x4fa950, the shader keywords outside stages: `qer` and
  `q3map` prefixes (3 and 5 letters), `radialNormals`, `tesssize`,
  `fogParms` skip their line; `clampTime` and `light` read one token;
  `portal` sets shader flag 2 and sort 1.0 (0x4fae63); `picmip2` flag
  0x200; any other keyword warns "unknown general shader parameter" and
  fails the shader. CoDUOMP.exe 0x5014c4 adds `nolightscale`, shader
  flag 0x2000, on the flamethrower's sprites (coduo-diff.md 14.1); 1.5's
  parser (0x4fb510) has no such keyword. Neither has `depthFunc less`:
  UO's two stock uses warn and keep `lequal`.

- VERIFIED, 0x4f8a23..0x4f8a46: `perLight` (0x547e98) ORs 0x80 into the
  stage's flag word (`+0x00`; `detail` is 0x2 there) and is refused inside
  a `nextbundle` (0x547e58).
- VERIFIED, 0x500b30, the base stage loop: it walks the shader's stage
  pointers (array at 0x19bffc4, up to eight, stopping at a null) and draws
  a stage (0x5008a0) only when that flag byte's top bit is clear. A
  `perLight` stage never draws in the base pass.
- VERIFIED, 0x500d3a..0x500e19, the stage iterator's tail: after the base
  loop it calls the dlight pass 0x500a10 when the batch's dlight mask
  (0x197ffa0) is non-zero, the shader's sort (`+0x58`) is at most 5.0
  (0x5690f4; `fcomp`, `test ah,0x41`, `jp`) and its word at `+0x5c` has
  neither bit of 0x20004. Otherwise, when the shader's OR of stage flags
  (`+0x54`) has 0x80 and the current light list (pointer 0x16d8e5c) holds
  lights (count `+0xcc`, pairs from `+0xd0`), every `perLight` stage draws
  once per light whose first word is not 8. INFERRED: that list is the
  model light pick's (`cod11-light-grid-and-leaf-lights.md` sections 6
  and 13), so a blended surface (sort above 5) lights per listed light,
  not per dlight.
- VERIFIED, 0x500a10, the dlight pass: for each of the frame's world
  dlights (count 0x16d8b1c, 0x88-byte records at 0x16d8b24) whose bit is
  set in the mask, 0x4ff690 projects the light onto the batch and returns
  the touched triangles. When `+0x54` has 0x80, every `perLight` stage
  draws over those triangles, once per light; otherwise the stage of
  `dlightshader` (registered at 0x4fdb0b, `scripts/gfx.shader`: `$dlight`,
  `blendFunc GL_DST_COLOR GL_ONE`, `depthFunc equal`) draws instead.
- VERIFIED, 0x4fb3c0: a shader left with one stage that passes its checks
  (two bundles, a blend state among 0, 0x12, 0x22, 0x25, 0x65, both
  bundles' `+0x94` at 0x2100) gets a second stage copied from the first,
  bundle 1 bound to the dlight image (0x16c4ddc, built at 0x4f0172 with
  `r_dlightRadius` / `r_dlightShift`), and flag 0x80. INFERRED: so a plain
  texture-times-lightmap surface lights up per dlight through its own
  texture.
- VERIFIED, string search of the stock `maps/MP/*.bsp` against the stock
  blocks: 23 blocks carry `perLight` (`jeff.shader`,
  `surfacelight.shader`); mp_ship references eight (the bridge windows,
  ship doors and the two deck flags), mp_chateau `litwindow1aext`,
  mp_powcamp `barrackswindow3`.

The dlight pass in detail, all CoDMP.exe 1.1:

- VERIFIED, 0x4ff690, per vertex of the batch: `d` is the light's
  origin (`+0x78..+0x80`, carried into the entity's frame) minus the
  vertex; the dlight image's coordinates are `s = d . S / r + 0.5`,
  `t = d . T / r + 0.5` (0.5 at 0x568e70), `r` the intensity at `+0x74`,
  and the depth is `z = d . N`. With `r_dlightQuality` (0x16c3804,
  default "1") `S`, `T` and `N` are the vertex's tangent frame; without
  it `S`, `T`, `N` are the world axes, Q3's projection. The colour is the
  light's raw colour (`+0x04`, times 255.0 at 0x568ec0) times 1 within
  `r / 2` of the plane, `2 (r - |z|) / r` out to `r`, and 0 past it,
  rounded to bytes, alpha 255. It goes into the vertex colour array
  (0x181ff60) and the coordinates into the lightmap's (0x17fff60), the
  call at 0x500a8c passing both in registers.
- VERIFIED, same function: each vertex gets an outcode (s below 0 or
  above 1, t likewise, z above `r` or below `-r`), and a triangle is kept
  unless its three vertices share a bit. A kept triangle draws whole.
  The depth bits test `|z|` only, so a vertex behind the surface's plane
  (`z < 0`, the light on its far side) is kept like one in front.
- VERIFIED, the light's colour: 0x5008a0 fills the colour array GL draws
  from (0x186ff60, `glColorPointer` at 0x500ba0) per stage through
  0x4ffa60, switching on the stage's rgbGen (`+0x664`): 2 (`identity`)
  writes 0xffffffff, 5 (`exactVertex`) copies 0x181ff60, 6 (`vertex`)
  copies it shifted right by 0x16c55b8, and unlisted values (1,
  `identityLighting`) the identityLight byte 0x16c55b4. 0x500a82..0x500a8c
  hands 0x4ff690 0x181ff60 for its colours (0x50d884 too). 0x4fb3c0
  copies stage 0 whole (0x1a2 words), its rgbGen with it, before it swaps
  bundle 1 for the dlight image and the low byte of the state word for
  0x22 or 0x25. So the copy of an `exactVertex` stage draws texture times
  dlight image times the light's colour and depth falloff, and so does
  `dlightshader`; the copy of an `identity` stage draws neither.
- VERIFIED (live, the 1.1 client under gdb at 0x50d820, `cl_avidemo` 20, a
  mounted MG42 on mp_carentan): each of the 15 materials its light reached
  is a `<type>@<image>` whose template (8.3) says `rgbGen exactVertex`:
  rgbGen 5 and alphaGen 4 in stage 0 and in the copy, iterator 0x50d970.
  Retail's pictures show the walls in the light's yellow.
- VERIFIED, 0x4fc440, which builds a surface that has neither a script nor
  an `@` in its name: both stages get rgbGen 2 (0x11e6f84, 0x11e760c), so
  its copy is white and does not fade off the plane.
- VERIFIED, fog: the shader finalize ORs 0x200000 into every stage's state
  word (`+0x684`, 0x4fbc71) unless the shader has flag 0x400 (`nofog`)
  and the stage lacks flag 4. GL_State (0x4d57b0) turns GL fog on for a
  state with that bit (0x4d2a80) and off without it, and after it sets the
  blend (0x4d5b85) calls 0x4d2ad0, which loads a black `GL_FOG_COLOR` when
  the state's destination nibble is 0x20 (`GL_ONE`) and the fog colour
  times identityLight otherwise. The copy keeps stage 0's state word, so a
  fogged surface's copy fogs towards black: its light scales by the fog
  factor. `dlightshader` is `nofog` (`scripts/gfx.shader`), so the blob
  draws unfogged, and a `perLight` stage fogs as its own shader does.
- INFERRED, from 0x4d2ad0 and the per-stage GL_State call: the black fog
  colour holds for every fogged stage whose destination factor is
  `GL_ONE`, world, model or effect, whatever its source factor, so an
  additive stage fades to nothing with distance instead of greying
  towards the fog colour. vcod: `STAGE_FLAG_FOG_BLACK` (`renderer/stage.rs`),
  set by `stage_params` for a stage blended onto `GL_ONE`, makes
  `fs_stage` scale by `1 - fog` (`shader.wgsl`), as `fx.wgsl`'s additive
  draw does. Entities and the view model read it and `nofog` as the world
  does.
- VERIFIED (the decompile), the fog distance: where the card has
  `GL_NV_fog_distance` and `r_nv_fog_dist` (0x16c3760, default 1) is not 0
  (0x509260), 0x4b2950 sets `GL_FOG_DISTANCE_MODE_NV` (0x855a) to
  `r_nv_fogdist_mode`'s `GL_EYE_RADIAL_NV` (0x855b): the fog runs on the
  length of the eye-to-vertex vector, in GL_EXP and GL_LINEAR alike.
  `r_nv_fog_dist 0` sets `GL_EYE_PLANE_ABSOLUTE_NV` (0x855c). INFERRED: the
  driver interpolates that length between the vertices and takes the factor
  at the pixel. vcod's `camera_fog.wgsl` does so, and its frames lie closer
  to retail's than with the length taken at the pixel (llvmpipe, four 1.1
  shots). vcod does not read `r_nv_fog_dist`.
- VERIFIED (the decompile), what fogs: 0x500810 sets the scene's fog and
  asks for nothing but the view's refdef flags, so entities and the view
  model fog as the world does. Without fog: `nofog` shaders, among them the
  `flareShader` of the coronas and dlight flares, the sky with the sun's disc
  (8.4.2), and the 2D. The sun's flare fogs (8.4).
- VERIFIED, GL_State 0x4d57b0, the blend: a state whose low byte is 0
  disables `GL_BLEND`; otherwise the low nibble picks the source factor
  (1 `GL_ZERO`, 2 `GL_ONE`, 3 `GL_DST_COLOR`, 4 `GL_ONE_MINUS_DST_COLOR`,
  5 `GL_SRC_ALPHA`, 6 `GL_ONE_MINUS_SRC_ALPHA`, 7 `GL_DST_ALPHA`, 8
  `GL_ONE_MINUS_DST_ALPHA`, 9 `GL_SRC_ALPHA_SATURATE`) and the next the
  destination (0x10 `GL_ZERO`, 0x20 `GL_ONE`, 0x30 `GL_SRC_COLOR`, 0x40
  `GL_ONE_MINUS_SRC_COLOR`, 0x50 `GL_SRC_ALPHA`, 0x60
  `GL_ONE_MINUS_SRC_ALPHA`, 0x70 `GL_DST_ALPHA`, 0x80
  `GL_ONE_MINUS_DST_ALPHA`), straight into `glBlendFunc`. 0x4d2ad0 runs
  only when that byte changes. INFERRED: nothing maps or premultiplies the
  script's pair, so an effect sprite blends as its script says, and the
  source colour is texture times vertex colour under `GL_MODULATE`, its
  alpha the texture's alpha times the gen's.
- VERIFIED, the stage parser, 0x4f8d4f..0x4f8d7e: `rgbGen vertex` (gen 6)
  and `exactVertex` (gen 5, joining at 0x4f8d70) set `alphaGen` (`+0x67c`)
  to 4, `vertex` (the code `alphaGen vertex` stores at 0x4f9069), when it
  is still 0; `alphaGen identity` stores 0 (0x4f9009). INFERRED: so every
  stock fx stage, all `rgbGen vertex` or `exactVertex`, takes the sprite's
  vertex alpha, as Q3's parser does.
- VERIFIED, the stock 1.1, 1.5 and UO `scripts/`, `fxshaders/` and
  `shadertypes/` blocks parsed with and without the rule: no stock stage
  writes `alphaGen identity` after a vertex rgbGen, so 0x4ffa60's
  identityLight-1 case below never arises. The world materials whose
  changed stage reads alpha (a `GL_SRC_ALPHA` blend factor or an
  alphaFunc) on a stock `maps/mp/` map, with lump-8 vertex alphas read
  off each map's soups: mp_bocage's
  `textures/normandy/ground/decal_rockface_blades1`..`3` (1064 of 2861
  vertices under 255, down to 0) and `textures/global_use/cratered_ground`
  (62 of 1301, down to 223), mp_rhinevalley's
  `textures/sfx/shoreline_ripple_rv` (111 of 212, down to 0, `GL_SRC_ALPHA
  GL_ONE`) and mp_sicily's `textures/sfx/wave_shorline_a` (all 300, down
  to 0, `GL_SRC_ALPHA GL_ONE`). The others, mp_ship's railings, doors and
  bridge windows, the foliage cards on mp_brecourt, mp_bocage,
  mp_neuville, mp_tigertown, mp_cassino, mp_foy, mp_italy, mp_kursk and
  mp_ponyri, `128windowborder01`, `neuville_window`, mp_berlin's
  `mpberlinwater`, mp_rhinevalley's `truck_single` and mp_uo_stanjel's
  `dove_anim`, carry alpha 255 on every vertex, so the rule changes nothing there.
- VERIFIED, the stock `.efx` `Decal` elements' shader lists: the rule
  reaches every stock mark material but UO's `impact/bullet_sand_a`
  (`rgbgen identity`): 1.1's `gfx/impact/bullethit_*`, `bullethole1`,
  `2`, `cratered*`, `stone_piece1`, `stone_singleshot1`, UO's
  `impact/bullet_*`, `impact/scorch_*` and `misc/lamp_oil`, all `rgbGen
  vertex` under `GL_SRC_ALPHA GL_ONE_MINUS_SRC_ALPHA`. INFERRED, with
  `CG_AddMarks` (events-and-fx 9.3): their alpha fade draws (without the
  rule they stay opaque to the end of their life), and so does the
  corona's `zfadeout` ramp (`flareShader`, section 8).
- vcod ignores the stage flag 4 that 0x4fbc6b also tests, as the world's
  `STAGE_FLAG_NOFOG` does.
- VERIFIED, string search of the stock 1.1, 1.5 and UO paks' `scripts/`
  and `fxshaders/` blocks against the `.efx` `shaders` lists and
  `fx::flame`'s names: the fx materials whose draw depends on those
  rules are UO's, `flamethrowerFire1`..`46` in `pakuo01.pk3`
  `scripts/flamethrower.shader` (`GL_ONE GL_ONE_MINUS_SRC_COLOR`, `nofog`;
  `fx::flame` draws 2..44), `flameSmoke1`..`6` there (blend, `nofog`) and
  the nine `.efx` materials `smoke/smk_{p_out,p_top,t}_fire_{a,b,c}`
  (`pakuo00.pk3` `fxshaders/smoke.shader`, `add`, `nofog`). No stock
  `.efx` material has `GL_SRC_ALPHA GL_ONE` on a base stage. The 57 that
  carry it on a second stage over a blended first (`gfx/impact/bullethit_*`,
  `bullethole*`, `cratered*`, `stone_singleshot1`, UO's `impact/bullet_*`
  and `impact/scorch_*`, `misc/lamp_oil`) flag that stage `perLight`
  with `$dlight` in bundle 1, so it is a dlight-pass stage, never the
  base loop's (below).

The fx pass's stage loop, all CoDMP.exe 1.1:

- VERIFIED, the sprite emitter 0x50fe20 (efx-grammar.md R4) writes its
  quad's indices into the batch's index array at 0x17a7f60, flushing
  through 0x5027c0 and restarting through 0x4ff570 when 4 more vertices
  or 6 more indices would pass 0x2000 or 0xc000. 0x500d3a hands that same
  array to the base loop. INFERRED: an effect sprite draws through the
  generic stage iterator 0x500ba0, as a world or model surface does.
- VERIFIED, the base loop 0x500b30: it walks the batch's stage pointers
  (0x19bffc4, at most 8, a null one ends it), skips a stage whose first
  byte has its top bit (`cmp byte [esi],0`, `js`; the `perLight` flag
  0x80 that 0x4fb3c0 sets), and draws every other one through 0x5008a0.
  `r_lightmap` (0x16c36d4) stops it after the first stage that reads the
  lightmap. So every base stage of an effect material draws, in script
  order, once each over the whole batch.
- VERIFIED, 0x5008a0, one stage: colours (0x4ffa60), texture coordinates
  with the bundle's tcGen and tcMods (0x500400), then for a single-bundle
  stage the image (0x4fe0e0) and GL_State on the stage's state word
  (`+0x684`) before the draw (0x4fe070). Each stage has its own blend,
  colour gen, image and tcMods.
- VERIFIED, 0x4ffa60, the colour gens (`+0x664`): 2 (`identity`) fills
  0xffffffff, alpha included; 5 (`exactVertex`) copies the vertex colour;
  6 (`vertex`) copies it with rgb shifted right by the overbright bits
  (0x16c55b8) and alpha kept; 0xc (`const`) the stage's colour word
  (`+0x680`); unlisted values (0, 1 `identityLighting`) the identityLight
  byte (0x16c55b4) in all four bytes. The alpha gens (`+0x67c`): 0 sets
  alpha 255 unless the rgbGen is 2, or 6 with identityLight 1.0; 4
  (`vertex`) copies the vertex alpha unless the rgbGen is 6, which kept
  it already; 9 (`const`) the colour word's alpha byte (`+0x683`).
  INFERRED, with the parser rule above (0x4f8d4f): a `vertex` or
  `exactVertex` stage fades with the sprite, and an `identity` or
  `identityLighting` stage ignores the sprite's colour and fade (UO's
  `impact/bullet_sand_a`, `rgbgen identity`, draws full strength until
  the sprite dies).
- VERIFIED, 0x4f3660..0x4f36a2: `$lightmap` in a material whose
  lightmap index (0x11e67b8) is negative binds the white image
  (0x16c4de8). An effect material registers at index -4 (refexport
  0x4fca80), so the impacts' `nextbundle map $lightmap` modulates by
  white and changes nothing.
- VERIFIED, 0x4fe0e0, the image: an `animMap` bundle with more than one
  frame picks `fistp(shaderTime (0x197ff98) * fps * 1024) >> 10`, at
  least 0, modulo the frame count (or held on the last frame when byte
  `+0xc6` is set).
- No stock effect stage has `depthFunc` or a blended `depthWrite`.
  `jh_animfire`'s `tcMod scale -1 1` mirrors, so bundle 0 repeats unless
  `clamp`.
- VERIFIED, string search of the 1.1, 1.5 and UO paks' `.efx` materials,
  what the stage loop draws beyond a first-image-stage-only pass: the second stage
  draws on `gfx/effects/smoke/roller` and `smoke_bck` (two blended
  layers) and UO's `impact/bullet_fabric_a` and `_b` (an additive glow,
  `rgbGen wave`); the tcMods draw on those, `smoke_frnt` (`rotate`),
  `gfx/effects/mg42_m`, `gfx/effects/misc/cloudflash_stalingradm`,
  `gfx/misc/rocketplume` (`transform -1 0 0 1 1 0`, mirrored) and
  `gfx/effects/animated/jh_animfire` (`scale -1 1`);
  `gfx/effects/animated/animfire`, `jh_animfire` and `jh_animfire2`
  animate; the debris (`bark_gib`,
  `bark_gib2`, `foliage_stick`, `grass_piece1`, `grass_piece2`,
  `stonegib1`, `c47_singledetail`, `c47formation1`, `parachute1`, all
  `alphaFunc GE128` and `depthWrite`, unblended) cut out at 128 and
  write depth, as `gfx/impact/dusty` (`alphaFunc GE128`) cuts out; and
  `impact/bullet_sand_a` draws white and unfaded.
- INFERRED: an effect sprite's `perLight` stages never draw: no effect
  writes the dlight mask, and the light list branch finds an effect
  record's count 0 (3.1.6.1). vcod draws none on fx quads.
- VERIFIED, which surfaces a light reaches: the world walk (0x4e4c10)
  visits the cells the portals show (0x4e44d0), tests each surface against
  the frustum and portal planes (0x4e3070, 0x4e4120) and hands it to
  0x4e1760, which for surface kinds above 0x17 (every soup's vertex
  storage kind, 0x18..0x1c at 0x4da980) keeps a light when the box test
  0x4e16d0 passes: the origin within the intensity of the box on every
  axis (`o + r > min`, `o - r < max`, the record's `+0x74` and `+0x78`).
  The bits go to the surface's `+0x08`, which 0x5122f2 ORs into the batch
  mask. Nothing tests the light's own cell, the surface's plane or which
  way it faces. INFERRED: so retail lights the visible face of any wall
  whose box the light's cube reaches, from behind the wall too.
- VERIFIED, 0x4907f0: the efx `Light` colour lerps from `rgb start` to
  `end` only under the curve's `linear` flag (bit 0x10 of `+0x18`);
  without it the colour holds `start`. `fx/explosions/grenade2.efx` (the
  frag's default `grenade_explode` row) is `rgb { start 0.8392 0.8118
  0.6627 end ... }`, unflagged, and `size { start 800 flags linear }`.
- VERIFIED, 0x515680, called from the soup loader 0x4da2e0: the tangent
  frame is built once per soup at load. Per triangle, 0x5155d0 takes
  `(t1 - t2) P0 + (t2 - t0) P1 + (t0 - t1) P2` (t the base texture's
  second coordinate), the in-plane direction along which t holds,
  normalized with the fast reciprocal square root (0x42dd30); the sum
  over a vertex's triangles is normalized (0x42db90) when more than one
  met there, and `T = N x S`, normalized. The surface keeps `S` at `+0x28`
  and `T` at `+0x2c`; 0x512490 copies them in for the pass. A surface
  without them builds a frame from the normal alone (0x4fde50, called
  only from 0x4ff690).
- VERIFIED, 0x4f853d..0x4f8556: a bundle whose image is the lightmap, the white
  image or the dlight image gets the byte at `+0xc4`, which makes it read
  the lightmap's coordinates. So `$dlight` samples at the projected
  coordinates in the pass.
- VERIFIED, 0x4f0150, the dlight image: 64x64, `r_dlightRadius`
  "0.1124278" and `r_dlightShift` "0.3162278"; a texel `d` half-widths
  from the centre (`(x - 31.5)^2 + (y - 31.5)^2` times 0.0010078106 at
  0x569188, 1/31.5^2) reads `K / (d^2 + s^2) - K / (1 + s^2)`, truncated
  and clamped to 0..255 in all three colour bytes, alpha 255, with `K`
  making `d = r_dlightRadius` read 255. It saturates within about three
  texels of the centre and is black from a half-width out.
- VERIFIED, the surface flags the parser ORs into the shader's `+0x5c`
  (table at 0x5717a0, 16-byte rows, the third word): `nodlight` is
  0x20000 and `sky` 4, the two bits 0x500d3a tests.
- VERIFIED, 0x4fc440, the shader built for a surface with no script: for
  a lightmapped surface, stage 0 is the lightmap (rgbGen identity) and
  stage 1 the texture under `filter` (rgbGen identity), which the
  collapse below turns into one stage, texture times lightmap, opaque, so
  0x4fb3c0 gives it the copy. A vertex-lit one (lightmap index -2) has
  the white image in stage 0 without the lightmap byte, so no copy, and
  the pass draws `dlightshader` there.
- VERIFIED, CollapseMultitexture 0x4fb530: two single-bundle stages fold
  into one when their blend pair is in the table at 0x5404d8 (stage 0,
  stage 1, texture environment, result): (none, `GL_ZERO GL_SRC_COLOR`)
  and (none, `filter`) modulate to none; four `filter`/`GL_ZERO
  GL_SRC_COLOR` pairs modulate to `filter`; (none, `add`) and (`add`,
  `add`) take `GL_ADD`; (none, `blend`) takes `GL_DECAL`. The rgbGen and
  alphaGen must match, or stage 1's be identity under `GL_MODULATE`. A
  lightmap in stage 0 swaps behind the texture. Only the two rows that
  end unblended under `GL_MODULATE` leave something 0x4fb3c0 copies.
  `parse_shader` does the (none, `filter`) row (`collapse`), so the pair
  draws in one pass and fogs once, as retail's does. Stage 0 may hold more
  than one bundle: the test is its count plus one against the card's units
  (0x16c3a78), so mp_ship's deck flags (`flagaft`, `flagfore`: two images,
  then the lightmap) fold to three on any card of today. Every pair it folds
  in the stock scripts ends in the lightmap. VERIFIED (the decompile; a
  census of the 1.1, 1.5 and UO paks).
- VERIFIED (the decompile), FinishShader 0x4fba30 calls 0x4fb530 in a loop
  until it folds nothing more. Both stages need the same alphaFunc, depthFunc
  and polygon offset bits (`(state0 ^ state1) & 0xfffffe00`), `GL_ADD` needs
  `rgbGen identity` on both, and a stage of pair 0x65 or 0x25 without an
  alphaFunc got `GT0` before, so the `blend` row takes no plain base.
- VERIFIED (census of every block of the 1.1, 1.5 and UO paks): past that
  first pair one shape folds, the lit window's: glass times lightmap, then a
  glow under `multiplyImage identityLighting`, `add` and `rgbGen identity`, on
  the third unit. The blocks are `barrackswindow2`, `barrackswindow3`,
  `litbarrackswindowext`, `litwindow1aext`, `snowywindow1` and UO's
  `backlit_window`. On MP maps: mp_powcamp, mp_chateau, mp_uo_powcamp and
  mp_uo_stanjel.
- Trap: a glow drawn in a pass of its own adds up where two such surfaces lie in
  one plane, as retail's single pass does not. mp_powcamp has two sheds whose outer
  windows are double (soups 136 and 528, 137 and 534, at y -440), mp_uo_powcamp
  the same two (148 and 573, 149 and 572); no other stock map has one (census).
  VERIFIED (pictures, 800x600): the upper left pane reads 214 185 163 in retail and
  in one pass, 255 255 254 in two. Soup 534's texture is 2 texels
  beside 137's, and retail shows 137 where vcod shows 534: its quicksort
  (section 5) leaves equal keys in no order of the map's.
  vcod: `collapse_glow` (`shader.rs`); the stage's second image is the glow, and
  the lightmap goes by `StageParams::fx`.
- A stage that blends otherwise draws at its own pair
  (`StageVariant::Filter`, `BlendUnder`), never as an alpha blend: at alpha 1
  that replaces what is behind. On the stock maps those are UO's
  `simple_water` and the `metal_env` props' second stage. VERIFIED (the same
  census).
- VERIFIED, the nextbundle arm of the stage parser (0x4f8ba3, 0x4f8bce, 0x4f8bf3):
  a `blendFunc` after `nextbundle` sets that bundle's texture
  environment (`+0x90`) and restores the stage's own blend: `add` is
  `GL_ADD` (0x104, refused without a `requires` for
  `GL_ARB_texture_env_add`), `filter` and `GL_ZERO GL_SRC_COLOR`
  `GL_MODULATE` (0x2100), `blend` `GL_DECAL` (0x2101), anything else
  "WARNING: bad blendFunc for nextbundle".
- INFERRED: under 0x500ba0 a blended surface with `perLight` stages
  takes the second branch of 0x500d3a, whose list for a world surface is
  the one at 0x16c508c (`0x4d6810`: entity 0x3fe), which nothing found
  here fills. The default iterators give it the dlight pass instead
  (3.1.3), as vcod does.

`Shader::dlight_draw` picks what the pass draws per material, a world type's
template included, and `dlight.rs`
with `vs_dlight`/`fs_dlight` draws it; a light reaches a soup by the cube test
of 0x4b59f0. RTCW-MP's `ProjectDlightTexture` differs: it draws unfogged and
so adds a light's full brightness in fog.

Trap: a `nextbundle`'s `blendFunc` is the bundle's texture environment, never
the stage's blend, or terrain.shader's trench blocks draw `filter`.

VERIFIED, string search of the 12 stock `maps/MP/*.bsp` against the stock
script blocks: one map references a world block with an
ungated `tcGen environment`, mp_ship, six of them
(`textures/battleship/bridgewindowbroken`, `bridgewindow2broken`,
`shipdoor3a`, `shipdoor3b_trans`, `textures/battleship2a/shipdoor2a`,
`shipdoor2a_trans`): an opaque `environmap_1day` stage under the blended
door or window texture with its lightmap. None references a block with
`depthFunc`; its stype users are `objective_masked` and `pickup_masked`
(`depthfunc equal` on their glow stages). The env stype users are
`metal_env` and `wood_env`.

UO's mp_sicily has the one world block that opens with `depthfunc equal`:
`textures/sfx/wave_shorline_a`, whose first stage lies in the plane of the
sea. VERIFIED (the script, the BSP; and live, retail's shore waves are one
stage bright over the bump-mapped sea). The bump-mapped sea (7.1) blends and
writes no depth, so that stage meets no equal depth and draws nothing. Over
the opaque sea of the old cards' stages it draws in hard-edged squares where
the two planes' depths happen to agree, on retail too with
`GL_ATI_fragment_shader` hidden.

Classification and ordering: `Shader::classify_stage` sorts each stage into
Opaque / Blend / Additive (dst factor One or SrcAlphaSaturate means additive),
which picks the stage's pipeline (`renderer/stage.rs` `stage_draw_facts`). Where a
draw goes in the frame is its shader's sort and sorted index, not its class
(§5); retail sorts nothing by depth, so no per-batch centroid order.
Per-stage state rides to the GPU in 240-byte `StageParams` slots
(`renderer/stage.rs`; size pinned by a const assert), one bind group per stage, with
animated stages re-evaluated per frame.

Each bundle of a stage picks its own sampler from its clamp bits, so a
repeating bundle 0 beside a clamped bundle 1 keeps wrapping.

### 3.1 The stage iterators and the dlight pass per batch

The dlight text above reads the plain stage iterator 0x500ba0. It is the
fallback: on a current driver retail runs another, and the two disagree
on blended surfaces. All CoDMP.exe 1.1 unless named.

#### 3.1.1 Which iterator runs

- VERIFIED (the instructions), 0x4b8420..0x4b889c: the iterator pointer
  0x16d8890 starts at 0x500ba0 and stays there while `r_optimize`
  (cvar pointer 0x16c383c, registered at 0x4b4389, default "1") is 0.
  With it on, 0x4b8718 checks 0x16c3aa8; set, and with
  `r_optimizeBackend` (0x16c39fc, 0x4b43a0, default "1") on, the pointer
  becomes 0x50d970 (0x4b874a) on both of 0x4b8744's paths. Without
  0x16c3aa8 the other extension flags (0x16c3abc, 0x16c3ac0, 0x16c3ad8)
  pick 0x50c870 (0x4b882a, 0x4b887a) or 0x50b9c0 (0x4b8892).
- VERIFIED, 0x4b8221: 0x16c3aa8 gates a call through 0x16c4104 with
  0x8892 (`GL_ARRAY_BUFFER`). INFERRED: it is the
  `GL_ARB_vertex_buffer_object` entry point, which every current driver
  has, so a player's client runs 0x50d970.
- VERIFIED, 0x4fbdb7 and 0x4fb0d0: the shader finalize stores 0x16d8890
  at the shader's `+0x174` (0x11e68ec in the shader under construction,
  whose `+0x40` lightmap index is 0x11e67b8), 0x4e84d0 instead when byte
  `+0x4c` has 8. The batch start 0x4ff570 copies `+0x174` to 0x19bffc0
  (0x4ff5af).

#### 3.1.2 One batch, then its lights

- VERIFIED (the instructions), 0x5027c0..0x5028df: the batch flush calls
  0x19bffc0 (`call eax` at 0x5028df), once per batch, before the next
  batch begins at 0x4ff570. Its argument is 1 when 0x19bffb4 is set and
  0x5026f0 drew the base stages already (0x5027d0).
- VERIFIED (the instructions), 0x50d970..0x50da3b: the iterator returns
  at once when its argument is set and the batch's dlight mask
  (0x197ffa0) is zero (0x50d987..0x50d995); with argument 0 it draws the
  base stages (0x50d7b0, from 0x50d9f8), then the dlight pass 0x50d820
  (0x50da30). 0x50b9c0 (0x50ba48, 0x50ba80) and 0x50c870 (0x50c8f8,
  0x50c930) have the same shape.
- INFERRED: so a batch's light draws right after its own stages and before
  any later batch. A batch blended over a lit one (a terrain layer, an
  overlay, a window) blends over the light, and its own light adds after
  it.
- VERIFIED, 0x50d820: the pass is 0x500a10's: per light whose bit is set
  in the mask, 0x4ff690 projects it (0x50d88e); with `+0x54` byte's top
  bit (0x50d8a6) every `perLight` stage draws once (0x50d8e3 or 0x50d8f1,
  0x50c9d0 or 0x50d460 by 0x16d8888), otherwise `dlightshader`'s stage
  (0x16c4e14, `+0x154`).

With `vc_shadows` on, vcod holds back the lights of the batches and marks
before its split until after the shadow mask, which must not darken them.

#### 3.1.3 Blended surfaces with a perLight stage

- VERIFIED (the instructions), 0x50d9fd..0x50da3b: with a mask, a shader
  sorting at most 5.0 (`fcomp` 0x5690f4, `test ah,0x41`, `jnp` 0x50da1c)
  or one whose `+0x54` byte has 0x80 (0x50da1e) takes the dlight pass
  unless `+0x5c` has a bit of 0x20004 (`nodlight`, `sky`); a shader past
  5.0 without 0x80 returns (0x50da21). Without a mask, or with those
  bits, only a shader with 0x80 reaches the light list branch
  (0x50da3c). 0x500ba0 instead sends every sort past 5.0 to the list
  branch (0x500d64).
- VERIFIED, 0x4fbda4..0x4fbdad: the finalize makes the automatic copy
  (0x4fb3c0) only when no stage has 0x80 already.
- VERIFIED: the world walk sets a soup's bits by its box alone (0x4e1760,
  above), whatever its sort.
- INFERRED: under the default iterators a blended surface lights per
  dlight through its `perLight` stages (mp_ship's bridge windows and
  see-through doors, mp_powcamp's `barrackswindow3`) or the copy of a
  blended texture-times-lightmap stage, which blends `GL_SRC_ALPHA
  GL_ONE`. One with neither draws no light; `dlightshader` never draws
  past sort 5.

#### 3.1.4 The light queue's order

- VERIFIED (the instructions), `cgame_mp_x86.dll` 0x30033deb..0x30033e16:
  the frame calls 0x3001bd00, then 0x300238f0, 0x300201b0, 0x300371f0 and
  0x3002d5d0, then cgame trap 0xe6 (0x30033e11). 0x3001bd00's packet
  entity loops call 0x3001d5f0 (0x3001bfc1, 0x3001c004), which queues an
  entity's `constantLight` and a missile's `projectileDLight` (light grid
  doc 11).
- VERIFIED, CoDMP.exe's cgame syscall switch (0x401e22, jump table
  0x4041f0, entry 0xe6 at 0x404588): trap 0xe6 runs 0x404104, which calls
  0x493f40 on the effect system 0x14075a0; 0x493f40 walks its effect list
  and jumps to 0x49f1e0 (0x494035), whose element loop calls each
  element's draw slot `+0x10` (0x49f2a9). The `Light` element's slot
  (vtable 0x559f64, `+0x10` 0x490600) queues its light (0x490625).
- INFERRED: so the cgame's lights queue first and the efx lights after
  them, and the 32 cap of 0x4e9b00 drops efx lights first.

#### 3.1.5 Marks

- VERIFIED, 0x4e98d0 (`RE_AddPolysToScene`, string 0x54c3e4): a poly's
  surface record takes type 2 (0x4e9995), the shader handle, the vertex
  count and the vertices (32 bytes each). The surface table at 0x571140
  sends type 2 to 0x5105b0.
- VERIFIED (the instructions), 0x5105b0..0x510768: after copying the
  vertices into the batch, when world dlights exist (0x16c5794) and the
  shader's `+0x54` byte has 0x80 (0x5106ae), each light not yet in the
  mask (records from 0x16c579c, origin at `+0x78`) gets its bit when one
  of the poly's vertices lies closer to its origin than its intensity
  (squared distance against `+0x74` squared, `fcomp`, `test ah,0x5`,
  0x510721..0x510730). Besides the batch start's zero (0x4ff58c), only
  the soups (0x5122ff, 0x51264f) and this (0x510748) write 0x197ffa0.
- VERIFIED: 0x4ff690 projects on the tangent frame only when
  `r_dlightQuality` and 0x197ff84 are set (0x4ff7a0..0x4ff7b8); otherwise
  `s = dx / r + 0.5`, `t = dy / r + 0.5`, `z = dz` on the world axes
  (0x4ff835..0x4ff876). 0x197ff84 is the shader's `+0x50` bit 2
  (0x4ff5c7), which only `alphaGen dot`, `oneMinusDot`, `onePlusDot`
  (0x4f912b, 0x4f9151, 0x4f9177) and `bumpmapFrame` (0x4f1bf6) set, and
  which a soup or model surface sets when it copies its tangent frame
  (0x51238c, 0x512553, 0x505640). The poly surface never does.
- INFERRED: a mark whose shader has a `perLight` stage (1.1's
  `gfx/impact/bullethole*`, `bullethit_*`, `cratered*`,
  `stone_singleshot1`; UO's `impact/bullet_*`, `impact/scorch_*`,
  `misc/lamp_oil`) takes the dlight pass under the default iterators
  (its sort past 5.0, its 0x80 flag, 3.1.3), projected on the world axes.
  0x4ff690 overwrites the colours, so the light's stage draws at the
  light's colour and alpha 255, without the mark's fade.
- VERIFIED (the instructions), UO 1.51: CoDUOMP.exe's type 2 surface
  (0x4f1850, table 0x5ce970) picks a poly's lights as 0x5105b0 does
  (0x4f1944..0x4f1a12), and the passes 0x4ecd80 and 0x51d360 draw its
  `perLight` stages, 0x4ecc10 with GL_State (0x4bdcf0) on the stage's own
  state word (0x4ecd1b), so with the script's blend.
- VERIFIED (live, retail UO beside vcod on llvmpipe, one demo with an efx
  light by a wall): `impact/bullet_fabric_a` and `_b`, whose `perlight`
  stage says `blendfunc blend`, are dark in a light: the stage covers the
  hole's orange glow. `impact/scorch_fabric_a` and `_b` blend alike, and no
  stock effect names them.

#### 3.1.6 The light list branch and models

- VERIFIED (the instructions), 0x50da3c..0x50daf1 (0x50ba8c in 0x50b9c0):
  without the dlight pass, a shader whose `+0x54` byte has 0x80 draws
  each `perLight` stage once per entry of the light list 0x16d8e5c
  (count `+0xcc`, light and weight pairs from `+0xd0`) whose light's
  first word is not 8, the light at 0x16d8e60 and the weight at
  0x16d8e64.
- VERIFIED: no instruction addresses 0x16c5158, the world entity's
  (0x16c508c) count. INFERRED: it stays 0, so a world surface or a mark
  that no light reached draws nothing there.
- VERIFIED, a string search of every `xmodel*` file in the stock 1.1,
  1.5 and UO paks for the names of the blocks with a `perLight` stage (37
  in 1.1, 87 in 1.5 and UO): no model names one. No stock entity
  therefore draws a `perLight` stage per picked light, and vcod has no
  such draw.

##### 3.1.6.1 Effect sprites

Whether an effect's sprites, oriented sprites, lines, tails and cylinders
take a dynamic light. All CoDMP.exe 1.1.

- VERIFIED, 0x411aac..0x411ac5: the client copies the refexport table
  0xca26c8 (0x39 dwords) to 0x1432860, so 0x14328a0 is its `+0x40`
  (0x4e9a00, `RE_AddRefEntityToScene`), 0x14328a4 its `+0x44` (0x4e9830,
  one poly: a type 2 record like 0x4e98d0's) and 0x14328ac its `+0x4c`
  (0x4e9b00).
- VERIFIED, the spawn switch 0x4954f1 (jump table 0x4970a0, by block type,
  `efx-grammar.md` R1): its cases build the element through 0x49f360
  (particle), 0x49f740 (line), 0x49fc60 (tail), 0x49ffb0 (cylinder),
  0x4a02c0 (emitter), 0x49f9d0 (electricity), 0x4a08d0 (oriented particle),
  0x4a06f0 (light) and 0x4a0fa0 (types 0xc and 0xd), or call the cgame
  (decal, 3.1.5). Every geometry element's draw slot (`+0x10` of vtables
  0x559f10, 0x559ebc, 0x559f2c, 0x559ed8, 0x559ef4, 0x559f9c, 0x559f48,
  0x55946c; the particle's 0x48de70 at 0x48de83) adds its `refEntity_t`
  through 0x14328a0.
- VERIFIED: in the effect code (0x48c000..0x4a3000) 0x14328a4 is called
  at 0x490c17 and 0x490dae (0x490a80, the draw of vtable 0x559450),
  0x491034 (0x490fa0, vtable 0x559ea0) and 0x49a3c3 (0x49a3c0) alone; the
  cgame syscalls (0x402d78, 0x418575) are the module's other callers. The
  two vtables are written at 0x49e0ca, 0x490f21 and 0x4a0d46 alone, the
  first two from 0x49f104 and 0x49f12c in 0x49ee40. No call and no stored address in the module reaches 0x49ee40,
  0x4a0d00 or 0x49a3c0 (`tools/re/xref.py`). INFERRED: dead code (a
  save-restore path among it), so no effect adds a poly.
- VERIFIED (the instructions), 0x4e9a74..0x4e9ad3: 0x4e9a00 copies the
  0x9c-byte `refEntity_t` into a 0x2b8-byte scene record and zeroes its
  `+0xa1` byte and its light count `+0xcc`.
- VERIFIED (the instructions), 0x4d5170..0x4d5286 (jump table 0x4d5290,
  index bytes 0x4d52a8): the entity walk sends `reType` 4 to 15 but 11 to
  0x4d51f7, which adds the draw surface (0x4d4fb0, surface 0x5716b8) with
  the entity's `customShader` and no light pick. Past that zero only
  0x4b7290 (0x4b7307), the pick 0x4b69f0 (0x4b7156) and its fold 0x4b5ed0
  (0x4b61e6) write a record's `+0xcc`; 0x4b7290's one caller 0x4b7320 is
  called from 0x4b7463 (the static model pick) and 0x50e81c (in 0x50e3e0,
  `reType` 1) alone, and 0x4b69f0 from 0x4b72f7 and 0x4b74ae.
- VERIFIED (the instructions), 0x4d682d..0x4d684a: the batch walk points
  0x16d8e5c at the surface's entity record (sort bits 8..17, 0x3fe the
  world entity 0x16c508c). The entity surface 0x5128a0 and its sprite,
  oriented sprite, line and cylinder paths (0x5101d0, 0x5103c0, 0x511250,
  0x511350) write no dlight mask: 0x197ffa0's only writers are 3.1.5's.
- VERIFIED (the instructions), 0x4d67e2..0x4d68d9: the walk flushes
  (0x4d6814) before it moves 0x16d8e5c, and a surface that differs from the
  batch only by entity joins it without a flush when the shader's `+0x4c`
  byte has 4 (0x4d6806), moving 0x16d8e5c to its own record (0x4d68d9).
  The batch start saves 0x16d8e5c to 0x197ff9c (0x4ff5bb..0x4ff5c1), and
  the quad emitter 0x50fe20 flushes a full batch (0x50fe57) and restores
  it from there (0x50fe5c..0x50fe68). INFERRED: so at an effect batch's
  flush 0x16d8e5c names one of its own surfaces' records, which an effect
  or the world entity owns unless a model shares the sprite's shader.
- VERIFIED (the instructions), 0x50da0c and 0x50da3c..0x50da5b: with no
  mask the iterator skips the dlight pass, and a shader with 0x80 at
  `+0x54` finds the entity's count 0 and returns. 0x500ba0 (0x500d84..
  0x500d9a), 0x50b9c0 (0x50ba95..0x50baa7) and 0x50c870 (0x50c94f) read
  the same count.
- INFERRED: so retail lights no effect sprite, with or without a
  `perLight` stage; vcod's fx pass draws none either.
- VERIFIED, a string search of every `fx/*.efx` file in the stock 1.1 paks
  (459) and the 1.5 and UO paks (1224) for the names of the `scripts/`
  blocks with a `perLight` stage: no effect names one.

## 4. Runtime math

- Wave forms index a 1024-entry sin table built over SIZE-1 degrees of arc, so
  entry 256 is sin(90.088 deg), not exactly 1: `tr_init.c` :1150 builds
  `tr.sinTable` with `i * 360 / (FUNCTABLE_SIZE - 1)`, the /1023 divisor;
  vcod mirrors it in a const table (`build_sin_table`, `shader.rs`) and pins it
  against libm over the full range in a unit test.
- Index rounding is nearest-even: WAVEVALUE (`tr_shade_calc.c` :34) feeds
  `myftol`, which is x87 fistp on the Windows client and rounds to nearest, so
  511.9 indexes 512 where a truncating cast would take 511. Under
  linux-i386 non-asm builds myftol compiles to plain truncation, so table
  lookups are config-dependent in retail itself. vcod uses
  `round_ties_even` (`wave_value`, `shader.rs`), choosing the Windows-client
  behaviour.
- tcMod scroll clamps to the fractional part before adding
  (RB_CalcScrollTexCoords, `tr_shade_calc.c` :1041); scale is RB_CalcScale...:
  1028; transform is RB_CalcTransformTexCoords :1062; stretch is
  RB_CalcStretchTexCoords :88. All affine, so vcod composes them into one
  2x3 matrix per bundle (`bundle_affine`, `shader.rs`).
- tcMod turb is not affine: s rides `(x + z)` and t rides y, both divided by
  1024 (= 1/128 * 0.125 in the C), offset by phase + time*freq, scaled by
  amplitude through the sin table (RB_CalcTurbulentTexCoords,
  `tr_shade_calc.c` :1009). vcod ships `[amp0, now0, amp1, now1]` in
  StageParams and does `sin(worldpos_axis/1024 + now)` in the VS
  (`shader.wgsl`), s on `x + z` as in the C.

- VERIFIED, CoDMP.exe 0x514c00 (RB_CalcWaveColor, the `rgbGen wave`
  case 8 of the colour switch at 0x4ffa60): a table wave is `(base + amp *
  table[fistp((rate * shaderTime + phase) * 1024) & 1023]) *
  identityLight` (the float at 0x16c55b0), then clamped to 0 (0x568e64)
  and 1 (0x568e60) and stored as `fistp(v * 255)` (0x568ec0) in r, g and
  b, alpha 0xff. The clamp follows the identityLight scale, so with
  overbright on (identityLight 0.5) a wave of 1.5 draws 0.75 and only
  past 2 does it saturate.
- Trap: clamping a wave to 1 before the identityLight scale draws 0.5 for 1.5.
- vcod keeps the time as an `f64` (`material::ShaderClock`) and past 3840 s
  hands each term the time less a whole number of its own cycles, so an uptime
  of days keeps every phase.

### The noise wave

- VERIFIED, CoDMP.exe 0x4dd490 (R_NoiseInit): `srand(0x3e9)` (0x526324
  stores the MSVC `_holdrand`), then 256 times one `rand()` for the value
  table at 0x11a3640, `r * c + r * c - 1.0` with `c` the float 1/32767 at
  0x568ed8 and 1.0 the double at 0x568e40, and one for the permutation at
  0x11a3240, `(r * 256) >> 15 & 0xff`. Not Q3's `rand() / RAND_MAX * 255`
  permutation. CoDUOMP.exe 0x50e7d0 is the same loop (its 1/32767 at
  0x5b9b90, VERIFIED).
- VERIFIED, 0x4dd4f0 (R_NoiseGet4f): each coordinate's integer part is a
  `fistp` of `v - 0.49999999` (the double 0x3fdfffffff000000 stored at
  0x4dd4f7), a floor under round-to-nearest; the value is Q3's: trilinear
  in x, y, z over `table[perm[x + perm[y + perm[z + perm[t]]]]]`, then
  linear between `t` and `t + 1`.
- VERIFIED, 0x514c00 (RB_CalcWaveColor): genfunc 6 takes `base + amp *
  noise(0, 0, 0, (shaderTime + phase) * freq)` and skips the identityLight
  factor (0x16c55b0) the table waves take, then clamps to 0..1 like them.
  CoDUOMP.exe 0x522c20 is the same.
- VERIFIED, 0x5133d0 (TableForFunc): genfuncs 1..5 only; 6 errors. The
  `alphaGen wave` (0x513470), `tcMod stretch` and deform paths go through
  it, so noise reaches only `rgbGen wave`.
- Census: UO `ba.shader` (pakuo01) `textures/ardennes/windows/firewindow`
  (`rgbgen wave noise 0.4 0.1 0 10`) and `firewindow1` (`0.4 0.05 0 12`);
  no 1.1 block.
- On 1.1 and 1.5 a noise wave holds its base in vcod, where retail errors.

## 5. Sort tokens and the draw order

CoD 1.1 has its own sort enum, not RTCW's. VERIFIED, CoDMP.exe 1.1's
`sort` keyword (0x4fa5d0..0x4fa85a) compares the token case-blind against
a name table and stores a float at the shader's `+0x58` (0x11e67d0 while
parsing); a token that is not a name goes through `atof`, else "WARNING:
bad shader sort" (0x5470c4):

| name | sort | name | sort |
|---|---|---|---|
| portal | 1 | underwater | 10 |
| sky | 2 | water | 11 |
| ocean | 3 | corona | 12 |
| boathull | 4 | innerBlend | 13 |
| opaque | 5 | outerBlend | 14 |
| decal | 6 | blend | 15 |
| seeThrough | 7 | blend2, blend3, blend4 | 16, 17, 18 |
| banner | 8 | additive | 19 |
| | | nearest | 22 |

So `ocean` (mp_ship's two ocean blocks) and `boathull` (the yacht interior
skins) draw before opaque, and inner and outer blends before plain blends.
VERIFIED, FinishShader 0x4fba30 fills an unsorted block: `sky` 2 (flag 8,
0x4fba64 area), polygonOffset 6, then for a blended stage 0 seeThrough 7
while it writes depth (0x4fbcd1), additive 19 when its destination factor
is `GL_ONE` (0x4fbce3), blend 15 otherwise (0x4fbcef), and opaque 5 for
everything left (0x4fbd3f). The stock blocks name `water` 15 times,
`nearest` 9, `innerBlend` and `outerBlend` 5 each, `additive` and `corona`
3 each, `ocean`, `boathull` and `seeThrough` 2 each, `underwater` once
(string search). `map_sort_token` and `Shader::sort_value` (`shader.rs`)
follow both tables, not RTCW's numbers.

The draw list, VERIFIED from CoDMP.exe 1.1:

- Every draw surface, world or entity, is one 8-byte entry `(key,
  surface)` appended at 0x16c57b4 (count 0x16c57b0, at most 0x10000).
  The world's (0x4d4fb0, through 0x4e1760) and an xmodel's (0x50db20,
  from the entity add 0x50e3e0) build the key the same way:
  `((shader+0x48 | vb << 12) << 18) | entity << 8 | low bits`, the
  entity number shifted at 0x16c5348 (`0x3fe00`, entity `0x3fe`, for
  the world: 0x4e4c7d), bit 2 set for xmodel surfaces.
- 0x4d5070 sorts the entries by the whole key, unsigned (the quicksort at
  0x4d4e70, called at 0x4d50a8); the draw loop 0x4d6710 decodes the
  shader from bits 18..29 and the entity from bits 8..17.
- `shader+0x48` is the sorted index R_SortNewShader (0x4fb790) assigns: it
  inserts the new shader after every shader whose sort (the float at
  `+0x58`) is lower, ties broken by the first stage's image numbers
  (`image+0x58`, bundle 0 then bundle 1), and bumps the index of every
  shader it passes.
- `vb` (bits 30-31) is the surface's vertex buffer kind:
  `0x16d8868` for an xmodel, set by 0x4b8420 to 3 and to 1 or 2 only on
  the NV_vertex_array_range path without `GL_ARB_vertex_buffer_object`.
  INFERRED: with VBOs every surface carries 3, so the order is the shader
  sort first, then the shader, then the entity, and within one shader the
  entities (lower numbers) draw before the world (`0x3fe`).
- The entity number is the refEntity's index in the scene. VERIFIED,
  RE_AddRefEntityToScene (0x4e9a00) copies the refEntity to slot
  `0x16dca2c` (stride 0x2b8, at most 0x3fd: "too many visible models")
  and bumps the count; R_AddEntitySurfaces (0x4d5170) walks the scene's
  entities in that order and stores `index << 8` at 0x16c5348 before each
  add (xmodel `reType` 1 goes to 0x50e3e0). Nothing in the key marks a
  depth-hack entity. INFERRED: the same loop skips a `renderfx & 4`
  (first person) entity while the flag at 0x16c5454 is set, Q3's
  `isPortal`.

So a blended entity surface is not depth-sorted: it draws in its
material's sort among the world's surfaces, and an opaque entity draws
before the world's translucent ones. A world surface of one shader draws
all its stages there, whatever each stage's blend: the draw loop
0x4d6710 hands a run of one shader to the stage iterator, so an additive
glow stage over an opaque base draws at sort 5, and an alphaFunc cutout
of `sort blend` among the blends (INFERRED from the key: no stage state
enters it).

R_SortNewShader's tie-break in detail. VERIFIED, 0x4fb790 walks back from
the shader count minus two over the sorted array at 0x16cf84c and puts
the new shader after the first one that either sorts lower (`+0x58`), or
sorts the same with a stage 0 (`+0x154`) whose bundle 0 image (`+4`)
number is lower, or the same bundle 0 number and a bundle 1 image
(`+0xcc`) whose number is no higher; every shader it passes moves up one
(`+0x48` incremented, 0x4fb82c). A shader with the same sort and no stage
0 is passed, and so is one with the same bundle 0 and no bundle 1. A
missing bundle 0 skips straight to the bundle 1 test. The new shader's
own missing images read 0. VERIFIED, 0x4ec310 (image create) sets
`image+0x58` to the image count plus 0x400 and bumps the count (at most
0x800), so the number is the image's load order. GeneratePermanentShader
0x4fb850 calls it once per shader, after FinishShader, so the stages it
reads are already collapsed. The world's shaders register in the shader
lump's order, and each one's lightmaps from none up: 0x4dae60 walks the lump,
then the lightmap pages, and looks for surfaces of the pair. VERIFIED (the
loops; `R_FindShader` 0x4fc5c0 once a pair with surfaces). The lightmap images
load before them (INFERRED). So shaders of one sort order by their texture's
first load, then by lightmap page.

vcod's `sorted_places` replays this order at the map load. Three things are
its own: the props and, at more than one sample, the script-less
`*_masked@` overlays keep sort 5 and sort after every other opaque;
images loaded before the map (the UI's, the console's) are not numbered, so a
world shader that reuses one sorts later than in retail; and of CollapseMultitexture's table vcod folds the
(none, `filter`) row and a lit window's (none, `add`).

Entity surfaces (CoD1, `ShaderList`, `EntSkin::order` and `anchor`): the
world's list stays past the load, and each entity or viewmodel skin
registers into it as its material builds, R_SortNewShader's walk with its
stages' images numbered on through the world's `ImageNumbers`
(`$texturename` as `skins/<skin>` cut at its first `.`). A skin's place
among the model shaders orders the entity list (sort, place, then
instance), and a skin that the walk put before a world shader of its own
sort (its sorting image numbered lower, as an image the world loaded or
`$white` is) carries that world rank as its anchor: `merge_by_place` draws
it ahead of that rank's draws, where every other model draws after the
world's draws of its sort. A registration that moves the places drops the
kept entity sort (`DynamicPass::ent_sorted`). Each surface draws its
stages back to back. CoD2 and CoD4 keep load order and the world first on
a tie.

The images numbered before the map. VERIFIED, 0x4f057e..0x4f06ea (the
builtin images, after 0x4f057e calls `R_CreateDefaultImage` 0x4f0380):
`*default` (0x54b57c), then `*white` (0x54ba3c), `*identityLight`
(0x54b564), `*gray` (0x54ba34) and the `*scratch` images (0x54b558), each
through the image create 0x4ec310, so they take the first numbers.
INFERRED: the UI's and the console's images follow before any map
image. vcod numbers the five builtins first (`$white` for `*white`),
which shifts every world number alike and leaves the world's order as it
was; a model stage on `$whiteimage` takes `*white`'s low number. Still
vcod's own: a world shader whose missing image falls back to `<default>`
numbers by its own path, not `*default`'s; the UI's and console's images
are not numbered; a prop batch without a script registers with no image
numbers, so an entity skin it shares sorts after it.

The viewmodel. VERIFIED, cgame `0x30036cf0` builds the gun's refEntity
with `reType` 1 and `renderfx` 0x8c (`0x30036e27`, `0x30036e2f`) and
adds it through syscall `0x3d`; `0x300371f0` is called at `0x30033e04`,
after the packet entities (`0x30033df5`, `0x30033dfa`). VERIFIED,
CoDMP.exe's draw loop `0x4d6710` switches on the surface entity's
`renderfx & 0x18` (`0x4d69bd`, table `0x4d6c78`/`0x4d6c88`): 0 sets the
depth range 0..1 (`0x4d6a56`), 8 loads the projection at `0x16d8cd0` and
sets 0..0.2 (`0x4d6a5d`-`0x4d6a83`), 0x10 and 0x18 set 0..0.5
(`0x4d6a8a`); leaving 8 restores the projection at `0x16d8c90`
(`0x4d6a98`). INFERRED: the gun has no list of its own; its surfaces sort
by material with the world's and the entities', after the entities within
one shader (a later entity number), and draw in the front fifth of the
depth range with the depth-hack projection (`xmodel-v14-format.md`, "The
view fov"). So an opaque gun draws before the world's translucent
surfaces, which then fail the depth test against it, and a blended gun
surface draws before a world surface of a higher sort. INFERRED: within
one sort, R_SortNewShader's image-number tie puts the gun's materials
after the world's (the cgame registers its weapon models after the world
load), and on a material it shares with a packet entity the gun draws
after it, since the gun is added later (`0x30033e04`). vcod
(`sorted_ent_draws`, `merge_by_place`): the live entities'
and the gun's surfaces form one list sorted by material sort, load order,
then entity with the gun last; it merges with the world's draws by sort,
a world draw first on a tie unless the skin's anchor puts it ahead
("Entity surfaces" above). The gun's runs draw in the viewport depth
range 0..0.2 under its own camera, the rest in 0..1. A batch's dlights
draw right after its stages (3.1.2).

Effects. VERIFIED: an efx sprite, tail or line is a refEntity (`reType`
4..15 but 11) that 0x4d5170 adds through its `customShader` with the entity's
index, so it takes the same key as a model: material sort, then the
shader's sorted index, then the scene's order. No distance is read. The
places the effects' materials get, and the order within one:
`cod11-events-and-fx.md` 10. The stock `gfx/...` blocks (effects and HUD art) sort
blend 15 (70 blocks), additive 19 (87), nearest 22 (8) or opaque 5 (15). vcod
(`merge_by_place`, `FxOrder`, `set_fx_quads` in `renderer/draw_list.rs` and
`renderer/fx_pass.rs`): the fx quads order by material sort, place, then pool
slot, and merge into the frame's one list with the world's draws and the entity
and viewmodel surfaces by sort; on a tie the world first, then the
models, then the fx (the fx-after-models tie is vcod's guess). A
script-less effect material sorts additive when the fx pass
draws it additive, blend otherwise. Still vcod's own: the effects' places are
counted apart from the world's and the models'; the fx test against the
gun's depth.

## 6. Sky

Stock skies are always farbox + cloud dome: `skyParms env/<name> 512 -`, no
inner box anywhere in the corpus (§2). The geometry is transcribed from
`tr_sky.c`:

- Cube axis to env-image suffix comes from ParseSkyParms loading
  {rt, bk, lf, ft, up, dn} into outerbox[0..5] while DrawSkyBox renders axis i
  with outerbox[sky_texorder[i]] and sky_texorder is {0,2,1,3,4,5}
  (`tr_sky.c` :374), giving +x rt, -x lf, +y bk, -y ft, +z up, -z dn
  (`AXIS_SUFFIX`, `sky.rs`).
- Box distance is zFar/1.75 ("div sqrt(3)") with a 2*zNear floor so it never
  near-clips (`box_size`, `sky.rs`).
- Cloud UVs come verbatim from R_InitSkyTexCoords (`tr_sky.c` :749,
  radiusWorld 4096): intersect the ray with the sphere of radius
  radiusWorld+height centred at (0,0,-radiusWorld), re-centre, normalise, acos
  x and y (`cloud_uv`, `sky.rs`). The raw radians are the UVs; stage tcMods
  scale them onto the repeating cloud texture.
- The dome is five cube faces (FillCloudBox skips the bottom), grid indices in
  FillCloudySkySide's pattern (`tr_sky.c` :571, index loop :597).
- As in RB_StageIteratorSky (`tr_sky.c` :994), if the farbox's first side
  image fails to load the whole box is skipped; the dome still draws through
  the stage path (`Renderer::draw_sky`, `renderer/frame.rs`).
- Which block owns the sky pass: highest soup reference count wins, ties to the
  alphabetically first name (`pick_sky`, `sky.rs`).

noville carries the only prominent scrolling cloud stage in the corpus:
`map textures/skies/noville_clouds.tga`, src_alpha blending, tcMod scroll
0.004 0.004 then scale 3 3, gated `requires cvar scr_gmi_fast == 0`
(VERIFIED: read out of `uo/pakuo01.pk3 : scripts/gmi_sky.shader`,
`textures/skies/noville`).

## 7. CoD-only grammar and requires-gating

Four pieces of the corpus have no RTCW parser counterpart:

- `nextbundle` (two-bundle stages), everywhere: §2 numbers.
- `requires <atom> [|| atom]...` stage gating. Atoms are GL extension
  identifiers, optionally with a relational operator and number, or
  `cvar <name> <op> <value>`; a top-level requires attaches to the following
  stage only. The census hits are NV/ATI hardware paths: GL_NV_texture_shader,
  GL_NV_register_combiners, GL_ATI_fragment_shader, texEnvCombine variants,
  `waterMap`, cubemap nextbundles, tcGen
  environment / nv_dot_product_reflect_cube_map_eye_from_qs_*, sunHalfAngle,
  all confined to requires-gated stages except the ungated `tcGen
  environment` of stalin_1wet and mp_ship's door and window blocks, which
  vcod draws (§3).
- CoD sort names (§5).
- `sunfile <map>` on sky blocks.

vcod reads a block's gates for one of two cards (`Card`). The 26 water blocks
with a register combiner program (7.1) get `NV_WATER`, a GeForce 3 or 4: four
texture units, the NV and ARB extensions, no `GL_ATI_fragment_shader`, and a
`sys_cpuMHz` that passes. Every
other block gets `TWO_UNITS`, which keeps the stages the scripts carry for
machines without the extensions: the six NV/ATI/cubemap extensions count
absent, GL_MAX_TEXTURE_UNITS_ARB is 2 and `sys_cpuMHz >= N` is false. Other
cvars are true for both. Trap: at 4
units six three-bundle stages pass (`ash_embers`, `charred_embers`,
`solidcharred_embers`, `sewercaustic` and mp_ship's two deck flags' `perLight`
stage) and would draw their third bundle's blend over the second's. No other
stock stage differs between 2 and 4 (every parsed block, 1.1 and UO). The
profile is INFERRED from the assets; retail's evaluation order is unread.

### 7.1 Bump-mapped water

`scripts/water.shader` (the same 13 blocks in 1.1 and 1.5) and UO's
`gmi_water`, `kursk`, `pi_ukraine`, `ra_stanjel` and `sicily2` (13 more) hold
all of it. Each block has the old cards' stages, one stage for
`GL_NV_texture_shader` with `GL_NV_register_combiners`, and one for
`GL_ATI_fragment_shader`. VERIFIED (the scripts).

| Map | Block | Old cards' stages |
|---|---|---|
| mp_harbor, mp_uo_harbor | `sfx/damwater` | `damwater.jpg`, two overlays added |
| mp_ship | `sfx/mp_ship_ocean`, with a `wave` deform | the same |
| mp_arnhem, mp_rhinevalley, mp_sicily, mp_italy | `sfx/arnhemwater`, `rhinewater`, `mp_sicilywater`, `mp_italywater` | the same, times the lightmap |
| mp_ponyri | `sfx/sicily2fountain`: a 128 square map, `alphaGen const .6` | the same |
| mp_berlin | `sfx/mpberlinwater` | `sewerwater_base`; its two stages of scum draw on every card |
| mp_uo_stanjel, mp_streets | `ra_stanjel/poolwater` | `mpitalylake`; its `$lightmap` filter draws on every card |

VERIFIED, the material and soup lumps of every stock MP map. All of these lie
flat but a few of mp_berlin's triangles and the sides of mp_italy's. mp_italy's
has an underside too, and mp_uo_stanjel's pool one of another block
(`sfx/simple_water`, a plain `filter` stage). The other blocks are the single
player maps'.

The normal map:

- `waterMap <columns> <rows> <length> <length> <wind speed> <wind x> <wind y>
  <amplitude>` (0x4f3b20): both sizes a power of two from 4 to 256
  (0x4f3b30, 0x4f3b35), the lengths, the speed and the amplitude above 0, the
  direction normalized (0x42dc20) and not `0 0`, gravity 800. VERIFIED (the
  instructions). At most 16 setups, one between equal defs (0x5077f0,
  0x5076f0). VERIFIED (the instructions, the string `map uses more than %i
  waterMap textures`).
- The spectrum (0x507270), the field at `cg.time` in seconds (0x507430), the
  FFT (0x506fb0) and its row and column passes (0x507520) are CoD2's
  (`cod2-materials.md` 9.12), but the phase rounds with `fistp`. VERIFIED (the
  instructions).
- 0x5075b0 makes RGBA8 normals of the field's magnitude `h`: the vector
  `(h[x-1] - h[x], h[y-1] - h[y], columns * rows)`, wrapped at the edges,
  scaled to length 127 and stored off 127. VERIFIED (the instructions).
- 0x507950 writes it into the texture once a frame, when a stage binds it
  (0x4fe0e0). The image has flags 0 (0x5077f0 to 0x4ec310), so it wraps, has
  no mipmaps and filters `GL_LINEAR` (0x4ebf20). VERIFIED (the instructions).

The cube maps (0x4ee0c0): `<name>_rt`, `_lf`, `_bk`, `_ft`, `_up` and `_dn` go
up as +X, -X, +Y, -Y, +Z and -Z. VERIFIED (the suffixes stored from 0x4ee0e8 on, the
target `0x8515 + i`). Before that the rows and columns of `rt`, `up` and `dn`
are transposed, those of `lf` transposed and flipped both ways, `bk` flipped
top to bottom and `ft` left to right (0x4ee5ce to 0x4ee634). VERIFIED (the
instructions). They have mipmaps. The exe's own `cubemapShot` help says what
they hold: the first a "diffuse water color cubemap", the second the
surroundings with "the reflection factor" in its alpha. VERIFIED (the strings
at 0x5657b0 and 0x565870).

What each card draws:

- NV: `dot_product_cube_map_and_reflect_cube_map_eye_from_qs`: the map's
  normal through a frame of the triangle's s axis, `N x T` and the vertex
  normal (0x5152b0) reads the first cube, the eye's reflection about it the
  second. The combiners blend them by the second's alpha, times the stage
  colour, then the fog. VERIFIED (the scripts, the instructions).
- ATI: the same reflection off the map's normal in world axes, and the same
  blend, but the first cube is read at `r2`, which no line writes: the lines
  that turned the normal into it are commented out. VERIFIED (the scripts).
- What a card held in `r2` is not known. Mesa reads one fixed texel for the
  whole surface: mp_harbor's water is (92, 103, 112) there, close to the
  middle of `watercolor_bk`, where the cube's top, which the normal points
  at, holds (48, 61, 69). On mp_ship that colour comes out as the fog's, so
  the ocean seems to be missing. VERIFIED (live, the cube).
- With `r2 = mov(r0 * 2 - 1);` behind `r1 = tex(tc1);` in the ATI stages (a
  pak that sorts last), Mesa's retail client draws dark blue water on
  mp_harbor and an ocean on mp_ship. VERIFIED (live).

vcod draws the NV stage (`fs_water`): it is the one whole program, the ATI one
is meant to do the same, and `GL_NV_fog_distance` (section 3) is of the same
cards. The two stages also differ in seven blocks of 1.1 and three of UO: the
NV one takes `rgbGen identitylighting` for `vertex`, no blend, or on
`rhinewater` lower waves. The stock combiners' two endings, `out.a = col0.a`
and `tex3.a`, draw alike, as no block with the second blends. A block with
another program keeps the old cards' stages.

Differences left: vcod's waves are its own (which `rand()` state the load
meets is not recoverable), and the slopes run along the world's axes, as the
`tcGen vector` does, where NV turns them with the base texture (mp_berlin's
puddles). Against the whole ATI program without `GL_NV_fog_distance` on either
side, mp_harbor's shot passed at 0.5% of blocks off, the water's mean colour
within 0.3 of 255 and its spread within 0.2.

mp_italy's water (`sfx/mp_italywater`, a patch before a wading player, the mean
of 25 pictures): the stock program under Mesa (61.1, 54.8, 46.7), the whole one
(49.1, 42.2, 35.8), vcod (48.5, 41.8, 35.5). VERIFIED (live). So stock retail's
lighter, greener water there is the unwritten `r2` too.

## 8. What vcod leaves out, and what it draws past the grammar

What vcod leaves out or substitutes, each with its census justification,
first; then what it draws beyond section 3's keywords: vertex deforms
(8.1), model skin scripts (8.2), world shader types (8.3), the sun (8.4),
coronas (8.5), `r_flares` (8.6) and `vc_sunShafts` (8.7).

- The ATI stages and the `texEnvCombine` ones (sunHalfAngle). Every
  occurrence but stalin_1wet sits behind a `requires` gate vcod's two cards
  fail. The ungated `tcGen environment` stages
  (stalin_1wet, mp_ship's doors and windows) draw (§3).
- Fog: the script keywords stay inert, but stock MP fog does not come from
  them. `fogvars` / `skyfogvars` occur only in SP sky blocks (pak4/pak9
  `sky.shader`), `waterfogvars` nowhere at all. `nofog` sits only on fx,
  gfx and sprite blocks (`flareShader`, `sunFlareShader`, `markShadow`,
  `dlightshader`, the head icons).
- VERIFIED, 0x4faf39: the parser sets shader flag 0x400 for `nofog`.
- INFERRED from RTCW's `noFog`, which drops the fog pass: such a shader
  takes no fog. The read of 0x400 is not traced. vcod's stage path skips
  fog for it.
- The fog every MP map shows is set by gsc
  (`setCullFog` / `setExpFog`, e.g. `mp_ship.gsc`) and reaches the client as
  configstring 12, which vcod parses and applies (wire format in
  docs/protocol-1.1.md, mode rules from RTCW-MP tr_main.c R_SetFog).
  The exp-fog density rides the wire raw: retail's mp_chateau `re` gamestate
  carries `0 1 1e-05 0 0 0 0` for `setExpFog(0.00001, 0, 0, 0, 0)`
  (`crates/server/tests/fixtures/configstrings/mp_chateau-re.txt`, VERIFIED).
  Whether the client adds RTCW's +0.1 before `R_SetFog` is a client question
  this capture does not answer.
- Missing images bind retail's `*default`: 16x16 of RGBA (32, 32, 32, 32)
  inside a one-pixel opaque black border. `R_CreateDefaultImage`, CoDMP.exe
  1.1 @ 0x4f0380 (`mov eax,0x20202020` + `rep stos` over 0x400 bytes, then the
  four border runs written RGB 0 / alpha 0xff, registered 16x16 under the
  `.rdata` string `*default` @ 0x54b57c). `R_FindShader` reaches it through the
  `Couldn't find image for shader %s` branch @ 0x4fc7fc, which flags the
  material and lets FinishShader return the default shader. INFERRED from
  decompilation; a side-by-side with a retail frame is pending (human).
  `assets::default_image` matches those bytes, so a material whose file no
  pak ships reads as a dark surface, not a placeholder pattern (e.g.
  `textures/cod2/egypt_wire_black` on the custom map mp_burgundy, which
  ships it in neither of the server's referenced paks).
- `$dlight` bundle images: the engine-generated dlight image
  (`assets::dlight_blob`, retail's formula from 0x4f0150), never a file
  on disk (corpus whitelist in `shader_corpus.rs`, which cites the pak9
  window.shader occurrence). Every stock one sits in a `perLight` stage,
  drawn by the dlight pass (section 3). The mp_ship flag decks bind 1x1
  white because `textures/battleship/deckflag_np.tga` (flagfore/flagaft's
  second bundle) ships in no stock pak under any extension; retail binds
  its own default image there too, so both stay in the corpus whitelist.
- `heightToNormal` is ignored (a debug note). (`clampy` sits on stock
  foliage and water, `clampx` on seven `shadertypes/world/*_clampx.stype`;
  both clamp their one axis, section 3.)
- `nolightscale` (UO) is consumed and its flag 0x2000 dropped: it
  only skips the overbright doubling of uncompressed images, and every
  stock use maps DDS ones (coduo-diff.md 14.1). `portal` sorts but draws
  no portal view. The stage `detail` flag and `fog on|off` are consumed
  inertly.

### 8.1 Vertex deforms

The 1.1 stage parser hands `deformVertexes` to 0x4f9d20, which stores up to
three deforms per shader in 0x34-byte records and warns
`MAX_SHADER_DEFORMS` past that (VERIFIED, the string at 0x54742c and the
`cmp 3` before it). The subtype strings it compares, in order, with the
deform number each stores (VERIFIED, the `mov ecx,<string>` before each
compare at 0x4f9dc2..0x4fa24f and the stores after them):

| subtype | args | deform | runtime (switch at 0x5149b0) |
|---|---|---|---|
| projectionShadow | - | 8 | 0x513290 |
| autosprite | - | 9 | 0x514080 |
| autosprite2 | - | 10 | 0x514330 |
| text0..text7 | - | 11..18 | 0x513c20 |
| bulge | width height speed | 6 | 0x513ad0 |
| wave | div func base amp phase rate | 1 | 0x513570 |
| flap | s, x, t or y, then div func base amp phase rate | 2 (s, x) or 3 (t, y) | 0x5136e0 |
| normal | amplitude frequency | 4 | 0x513990 |
| syncNormal | scale | 5 | 0x513870 |
| move | x y z func base amp phase rate | 7 | 0x513b70 |

- VERIFIED, the record (stores in 0x4f9d20): deform at +0x00, move vector
  at +0x04, wave form +0x10, base +0x14, amplitude +0x18, phase +0x1c,
  rate +0x20, spread (`1 / div`) +0x24, bulge +0x28..+0x30. A div of 0
  warns "illegal div value of 0" and stores 100.0 (0x42c80000) as the
  spread.
- VERIFIED: `syncNormal` warns "must follow deformVertexes wave" unless the
  previous record is a wave (deform 1), copies it and scales its amplitude.
- VERIFIED, 0x513570 and 0x5136e0: when the rate is 0 the table index is
  `phase * 1024` for every vertex (no spread term); otherwise
  `(t * rate + (x + y + z) * spread + phase) * 1024`, rounded by `fistp`.
  The vertex moves along its normal by `base + amp * table[index & 1023]`.
- VERIFIED, 0x5136e0 and its two call sites: flap is that wave times the
  vertex's base texture coordinate, `s` for deform 2 (`eax` 0 at 0x514a01)
  and `t` for deform 3 (`eax` 1 at 0x514a0a), indexing the 2-float
  texcoord array at 0x17dff60. A flag's hoist edge (s = 0) holds still.
- VERIFIED, 0x514080 (autosprite): every four tess vertices become one
  quad. The centre is their average (`* 0.25`, 0x568ed0); the half-width
  is the first vertex's distance to it times 0.707 (0x5691cc); the quad is
  stamped through 0x50fe20 along the view's left and up axes (0x16d8b60,
  0x16d8b6c) with texture coordinates 0,0 to 1,1, the same in the texture's
  array and the lightmap's (0x17dff60, 0x17fff60), and the first vertex's
  colour. A vertex count not a multiple of 4 warns "Autosprite shader %s
  had odd vertex count".
- VERIFIED, 0x514330 (autosprite2): per six indices it measures the six
  triangle edges, takes the two shortest as the quad's ends, and moves
  each end's two vertices to its midpoint plus and minus
  `normalize((mid1 - mid0) x forward) * 0.5 * |end|` (forward 0x16d8b54,
  the 0.5 at 0x568f38). It writes neither array of texture coordinates, so
  the ribbon keeps its place in the lightmap. INFERRED, from the decompile's pointer shuffling:
  which vertex of an end takes the minus side follows the edge's direction
  in the index list, as Q3's AutospriteDeform2 does.

- VERIFIED, 0x513ad0 (bulge): `now` is the integer at 0x16d8a08 times
  the speed (+0x30) times 0.001 (0x568e6c); per vertex the index is
  `(width (+0x28) * s + now) * 162.97466` (0x568e68, 1024 / 2pi) through
  `_ftol` (0x538be0), masked to 1023 into the sin table at 0x16d3850, and
  the vertex moves along its normal by that times the height (+0x2c).
  INFERRED: 0x16d8a08 is the refdef's millisecond time (0x4d6d98 stores a
  `Milliseconds` call there and 0.001 of it at 0x16d8a10, Q3's
  `backEnd.refdef.time` / `floatTime` pair).
- VERIFIED, 0x513b70 (move): one table wave (0x5133d0 by the form at
  +0x10, index `fistp((rate * shaderTime + phase) * 1024) & 1023`, times
  the amplitude plus the base) scales the vector at +0x04..+0x0c, added to
  every vertex.
- VERIFIED, 0x513990 (normal): per vertex, each normal component adds the
  amplitude (+0x18) times `R_NoiseGet4f(0.98 x + k, 0.98 y, 0.98 z,
  shaderTime * frequency (+0x20))` with `k` 0, 100 (0x568eb0) and 200
  (0x569074) for x, y and z (0.98 at 0x569078), then 0x42dd30
  renormalizes. The positions do not move.
- VERIFIED, 0x4f9d20: bulge with fewer than three numbers warns "missing
  deformVertexes bulge parm" and stores no deform; normal with fewer than
  two warns "missing deformVertexes parm". `move` reads three numbers into
  +0x04.. and then the wave.

Census over the stock 1.1 paks (VERIFIED, `pak[0-9].pk3` script blocks
cross-referenced against BSP materials and the skin names in every
`misc_model` xmodel of the 12 stock MP maps):

- `wave`: `textures/sfx/mp_ship_ocean` and `ship_ocean` (mp_ship's sea),
  `raildisc`, `textures/sfx/stalingradwater_pj` (with `syncNormal`).
- `flap`: `skins/shipflag_np` (mp_ship) and `skins/shipflag2_np`
  (mp_powcamp), `flap s 32 sin 4 8 0 .75`; `skins/russianboatflag` and
  `skins/firetexture` on models no MP map places.
- `autosprite`: `skins/light_sprite`, the glow card of every lit lamp model
  (`light_cagelight_white_on`, `light_hangingbulb_on`,
  `light_ind_ceiling1on`/`2on`, `light_lantern_on`, ...), placed on all 12
  MP maps; `skins/green_corona` (holophane lamps, no MP map) and the four
  `textures/sfx/corona_*` blocks (no stock BSP references them).
- `autosprite2`: `skins/searchlight_beam` (`searchlight_large_on`, no MP
  map) and `textures/germany/foliage/treespritetest` (test.shader, no
  reference).
- `bulge`, `move`, `normal`, `projectionShadow`, `text0-7`: no stock block.

vcod (`vcod_common::deform`, `vs_stage` in `shader.wgsl`):

- wave and flap displace in the vertex shader from their record through
  the form's 1024-entry table (`deform.wgsl`'s `table_entry`, the sin entry
  `sin(i * 2pi / 1023)` as `build_sin_table`), indexed at `round` of the
  phase times 1024, which rounds ties to even as `fistp` does, masked to
  1023. The form rides the kind's upper bits (`renderer::deform_form`);
  a noise form holds its base where retail errors. The CPU sends the
  phase `phase + t * rate` as its fraction, which indexes the table as
  the whole would. flap scales by `uv.x` or `uv.y`. A rate of 0 drops the
  spread term, as retail does.
- autosprite: at load each quad's vertices take the centre as position,
  their stamp corner as both coordinates and a normal as long as the
  half-width, and the quad's indices become the stamp's (0, 1, 3, 3, 1, 2). The vertex shader offsets
  along the view's right and up, read off `view_proj`'s first two rows.
  Props are encoded in `props::build`, map soups in
  `encode_world_sprites` (renderer).
- autosprite2: at load each vertex takes its end's midpoint and, as its
  normal, the axis between the midpoints, as long as half the end and turned
  about on one side; the vertex shader crosses it with the view forward. vcod picks each
  vertex's side as the one that puts it back where it was seen face on.
- Deformed props draw two-sided like every prop; a stock autosprite stage
  is additive, so winding does not show.
- bulge rides its record (`[width, height, t * speed]`, the sin table
  at the truncated index as `_ftol` takes it), move its vector with its
  wave in `deform_ext` (`[base, amp, phase + t * rate, rate]`, read
  through the form's table in the shader, a noise form holding its base),
  normal its record with the noise in `noise.wgsl` (the tables
  `shader::NOISE_TABLE` / `NOISE_PERM`, held equal by a test). The normal
  feeds `tcGen environment` and the dlight projection.
- VERIFIED, 0x5149b0 (RB_DeformTessGeometry): a loop over the shader's
  record count (`+0xac`) from record 0 at `+0xb0`, 0x34 bytes apart,
  switching on each record's deform number; every case works in place on
  the tess arrays, so a record reads the positions and normals the one
  before it wrote. VERIFIED, 0x4f9d20: a fourth `deformVertexes` warns
  `MAX_SHADER_DEFORMS` after reading only its subtype; every stored
  subtype, the sprites, `projectionShadow`, `text0-7` and `syncNormal`
  included, takes a record. A bulge or normal short of numbers, a bad
  flap axis and a `syncNormal` not after a wave store none.
- VERIFIED, the four stage iterators (Generic 0x500ba0, ATI 0x50b9c0, NV
  0x50c870, ARB 0x50d970, each by its `--- RB_StageIterator...( %s )`
  string) call 0x5149b0 first; 0x4b8420 picks one of them into
  0x16d8890 for the GL path, and FinishShader (0x4fba30, the store at
  0x4fbdbc) copies it into every shader's iterator pointer except a
  sky's (shader flag 8, which takes 0x4e84d0, 0x4fbdca). INFERRED: so a model's surfaces, which
  fill the same tess arrays (0x505580 above), run their shader's deforms
  as world surfaces do; the deform reads the tess positions, which for
  a model are its own frame's (the entity's transform rides the GL
  modelview).
- `deform.wgsl` runs the records. The viewmodel's bones are view space, so
  there the wave's `x + y + z` and the normal's noise read view-space
  coordinates; no stock viewmodel skin deforms. Trap: each record runs on the
  normal the previous one wrote, in script order, never one per kind in a
  fixed order.
- Inert: syncNormal, projectionShadow, text0-7. None has a stock user.

#### 8.1.1 Deforms on an entity

- VERIFIED (the instructions), CoDMP.exe 0x4d68c4..0x4d68ee: when the
  draw surface list moves to another entity (`ecx`, not the world's
  0x3fe), `floatTime` (0x16d8a10) becomes the frame's time less the
  entity record's `+0x78` (records 0x2b8 bytes from 0x16d8b18), and the
  tess `shaderTime` (0x197ff98) that less the shader's `+0x17c`. The
  surface begin 0x4ff570 stores the same difference again (0x4ff5f3) and
  holds it at the shader's `+0x178` when that is set (0x4ff5ff..0x4ff62b).
  The world's branch (0x4d69ec..0x4d6a2c) takes the frame's time
  unchanged. INFERRED (Q3's `RB_RenderDrawSurfList` and `RB_BeginSurface`
  shape): `+0x78` is the refEntity's `shaderTime`, `+0x17c` the shader's
  `timeOffset`, `+0x178` its `clampTime`.
- VERIFIED: wave (0x513598), flap (0x513712), move (0x513b7e) and normal
  (0x5139b4, 0x5139fc, 0x513a46) read 0x197ff98, so an entity's own
  clock moves them. Bulge (0x513ad1) reads the integer at 0x16d8a08,
  which only 0x4d6d98 writes, once a frame: no entity moves it.
- VERIFIED (the instructions), 0x514080 (autosprite): with the current
  entity (0x16d8e5c) not the world's (0x16c508c, 0x5140e1), the view's
  left and up (0x16d8b60, 0x16d8b6c) go through 0x514010, three dot
  products against the axes at 0x16d8db4, 0x16d8dc0 and 0x16d8dcc, before
  the quads are stamped; the world copies them (0x514113..0x514148). With
  the entity's `+0x40` set (0x51425b) both scale by one over the length
  of its `+0x1c` vector, or by 0 when that is 0 (0x51426b..0x5142df).
  0x514330 (autosprite2) brings the view forward (0x16d8b54) through
  0x514010 the same way for an entity (0x51437f..0x514394). INFERRED (Q3's
  `GlobalVectorToLocal` and `nonNormalizedAxes`): the axes are the
  entity's orientation, `+0x40` its non-normalized flag, `+0x1c` its
  first axis; so the quad faces the view in world space whatever the
  entity's turn, at the entity's scale.
- No stock MP entity skin carries a sprite (8.2, "Entity models"); vcod's
  viewmodel would draw one undeformed.

### 8.2 Model skin scripts

- VERIFIED: the xmodel loader formats `"skins/%s"` (0x54650c, pushed at
  0x504352 and 0x504838) with the surface's skin name and calls
  `R_FindShader` (0x4fc5c0) with lightmap index -1, the model-skin type.
  `R_FindShader` copies the name up to the first `.` before looking it up,
  so `light_sprite.tga` finds the script block `skins/light_sprite`.
- INFERRED, 0x4fc5c0's branch on `strrchr(name, '@')`: a name with an `@`
  goes to the shader-type path (0x4fc0c0, `.stype`), any other to the
  script lookup and then the implicit model skin (0x4fc440 case -1).
- INFERRED, instruction order in 0x4fc5c0: the `@` test reads the copy cut
  at the first `.`, so `lamp.v2@glow.tga` looks up `skins/lamp` as a plain
  skin. 0x4fc0c0 takes the type from between the cut name's last slash and
  its last `@`, and warns "found '/' or '\' after '@'" and returns no
  shader when a slash follows the `@`. When 0x4fc0c0 finds no type or no
  image it returns 0 and 0x4fc5c0 returns the default shader (0x16c4e08).
- VERIFIED, 0x4fc0c0: after the slash test it looks the type up as a
  shader named `@` plus the type's directory (`model/` for a skin,
  `world/` and `2d/` beside it at 0x546c00) and the type (0x4fbe80); on
  a miss it loads the `.stype` (0x4fbf20) and returns 0 when that fails.
- VERIFIED, 0x4fbf20 (asm and decompile): a type name past the buffer
  warns `shader type '%s' too long` and a missing file `could not shader
  file '%s'`, each returning 0, so the skin draws the default shader. A
  file that opens goes to `ParseShader` (0x4fa950); when that fails
  0x4fbf20 frees the file and calls the renderer's `ri.Error` (0x16d8924,
  `Com_Error` 0x435ad0 in the import table `CL_InitRef` fills at
  0x41196b) with 1 and `ERROR: invalid shader type in file '%s'`
  (0x546c48). Code 1 is the drop: `Com_Error` longjmps (0x435ad0's tail)
  rather than quit. `ParseShader` fails on its closing brace when no stage
  was parsed and the shader has no sky (0x4fb071: the stage count at
  `esp+0x18`, zeroed at 0x4fa983 and bumped at 0x4faae9 per stage, then
  bit 8 of the flags at 0x11e67c4), as well as on a missing brace
  (`expecting '{'`, `no concluding '}'`) or a bad stage. So a `.stype`
  with no stage drops the game where a missing one draws the default
  shader. INFERRED, off the two paths. A sky `.stype` with no stage
  parses, and `FinishShader` (0x4fba30) gives a shader of no stage sort 9
  and the count 0 at `+0x150`, which 0x4fc0c0's image loop skips.
  It then loads the skin's image (0x4eed80, by the cut name) for every
  bundle whose image slot holds the `$texturename` marker (`+0x50 ==
  10`), and returns 0 with "WARNING: shadertype '%s' couldn't load image
  for '%s'" when one fails. 0x4fc5c0 returns the default shader
  (0x16c4e08) for any 0.
- VERIFIED, 0x4fd780 builds that default shader, `<default>`: one stage
  of the default image (0x16c4d58), state bits 0x100 (depth write, no
  blend), its rgbGen word (stage `+0x664`) left 0, which the colour
  switch at 0x4ffa60 takes through its default case: identityLight's
  byte (0x16c55b4) in all four channels.
- For a stageless template vcod departs from retail on purpose: a typed skin
  whose template has no stage draws `*default` (`shader::default_shader`),
  where retail drops the game. VERIFIED, census 2026-11-17 of every
  `shadertypes/**/*.stype` in the stock paks (129 files in 1.1's `pak*.pk3`,
  159 in 1.5's and UO's): each has a stage, so only a mod's template can take
  that path. VERIFIED, census: the 5171 typed skin slots of the 1012 stock 1.1
  xmodels all build.
- VERIFIED, census: 12 skins placed on stock MP maps have a `skins/` block:
  `light_sprite` (autosprite, additive), `lightbulb_on`, `ceilinglight1on`,
  `ind_lamp1_on`, `lantern_on`, `exteriorlamp2_on` (all `rgbGen
  identityLighting`, so the lit bulbs ignore the grid's shade),
  `lanternglass` and `whiteglobe` (blended glass), `shipflag_np` and
  `shipflag2_np` (flap, `lightingDiffuse`, alpha-tested),
  `yacht_int_floor` and `yacht_int_side` (`sort boathull`, `depthfunc
  always`).

#### Static props and `type@` templates

- VERIFIED, pak4 `shadertypes/model/metal_env.stype`: stage 1 maps
  `textures/sfx/environmap_1day.jpg` under `tcgen environment`, stage 2
  maps `$texturename` with `blendFunc GL_ONE_MINUS_SRC_ALPHA
  GL_SRC_ALPHA`, both `rgbgen lightingdiffuse`, no `alphaFunc`. The skin's
  alpha is how much of the environment map shows through, not a mask.
- VERIFIED, asset: mp_chateau's `misc_model` `xmodel/staffcar` (origin
  -281 1099 111, the car before the main building) skins its body
  `metal_env@staffcar.tga` (512x512, 32-bit, alpha under 128 on 260713
  of its 262144 texels) and its hubs `metal_env@staffcarhub.dds` (BC2);
  `vehicle_peugeot_static` (1979 675 144) skins `metal_env@car.dds` (BC3).
- VERIFIED, census of every `misc_model` skin on the stock MP maps (1.1
  paks; UO's `uo/` over 1.5's `main/`): the skins whose image has alpha
  under 128 are the alpha-testing types (`metal_masked`, `foliage_masked`,
  `wood_masked`, `cloth_masked`, `foliage_detail`, UO's `*_cullnone*`),
  the blended ones (`glass_blend_in`, `glass_blend_out`, their `_broken`
  forms, `decal` on mp_ship, UO's `foliage_blend` and `foliage_blend2` on
  mp_cassino and mp_kursk), `metal_env` (the three above; `car.dds` on
  UO's mp_bocage too), UO's `concrete@o_br_prp_potted-plant-0[1245]`
  (one opaque stage; mp_cassino, mp_italy, mp_sicily), and skins with a
  `skins/` block. No skin without a block or an `@` cuts.
- VERIFIED (the instructions), `CoDMP.exe` 0x4d5866..0x4d58d3: the GL
  state setter's alpha test calls `glAlphaFunc(GL_GREATER 0x204, 0)` for
  state 0x10000000, `(GL_LESS 0x201, 0.5f)` for 0x20000000 (push
  0x3f000000 at 0x4d58ab) and `(GL_GEQUAL 0x206, 0.5f)` for 0x40000000
  (0x4d58c9). So `LT128` keeps the texels under 0.5 and `GE128` the rest.
- VERIFIED, `shadertypes/model/*.stype` (1.1 pak4; 1.5 pak4; UO
  pakuo01): one stage with `alphaFunc LT128` in `foliage_masked`,
  `foliage_detail` and UO's `foliage_masked_cullnone`; `GE128` in
  `foliage`, `metal_masked`, `cloth_masked`, `wood_masked`,
  `wheel_metal_masked`, `tread_metal_masked`, UO's
  `foliage_masked_cullnone2`, `wood_masked_cullnone`,
  `metal_masked_cullnone`. No model template's live stage says `GT0`
  (UO's airplane types have it commented out).
- VERIFIED, asset (1.1 paks): the `foliage_masked@` skins store their fill
  at alpha 255 and their leaves near 0 (`birchft.tga`, `birch1_cross.tga`
  and the three `treeshdw_oak*.tga` shadow cards: every border texel 255).
  UO's `foliage_masked_cullnone@` DXT3 cards store the same way (the
  first block's alpha 204..255 on `Wfirhighcross#0`, `Wtallpinecross#0`,
  `Wtallpinevert#0`, `bushfront`, `pinebranch`). INFERRED: retail reads
  the skin as stored and the `LT128` test keeps the leaves; nothing
  inverts the image.
- Trap: one alpha cut at 0.5 suits only a template with a single alpha-testing
  stage. Through it the staff car draws only the chrome and the glass blends
  draw as cutouts, and an `LT128` template needs the test turned round by its
  template, not by the image's name.
- VERIFIED, 0x505580 (`RB_SurfaceStaticModel( %s )`, string 0x5463e8):
  the uncached static-model surface copies its vertex positions
  (surface `+0x1c`), texture coordinates (`+0x14`) and, when the shader
  word at `+0x50` has 0x102 set, its normals (`+0x18`) into the tess
  arrays untransformed. 0x4e57e0, the static-model cache builder, takes
  the same `+0x1c` positions through the placement's axis and origin
  (`+0x1c..+0x4c` of its record) into 0x18-byte vertices of coordinates,
  colour and position, with no normal. INFERRED: `+0x1c` is model space,
  so the uncached draw runs under the placement's orientation (the
  surface loop at 0x4d68a2 calls 0x4d3630, Q3's `R_RotateForEntity`, for
  any entity that is not the world), and 0x514d40 reflects in the
  model's frame; the cache, having no normals, cannot carry an
  environment stage.
- VERIFIED (the instructions), `CoDMP.exe` 0x4d3630..0x4d37c9 (Q3's
  `R_RotateForEntity` shape): the orientation takes the entity's origin
  (`+0x44`) and axes (`+0x1c..+0x3c`), and its `viewOrigin` is the eye
  minus that origin dotted with each axis (0x4d3703..0x4d3752). When the
  float at `+0x40` is non-zero (against 0.0 at 0x568e64, 0x4d3755) each
  `viewOrigin` component is divided by its own axis's length
  (0x4d3780..0x4d37c6), so a scaled axis yields the eye in the rotated,
  unscaled frame. INFERRED: `+0x40` is Q3's `nonNormalizedAxes`. Not
  traced: whether a scaled `misc_model`'s placement reaches 0x4d3630
  with scaled axes and that flag, so retail's environment reflection on a
  scaled static model stays open.
- VERIFIED, census of every `misc_model` on the 35 stock MP maps (1.1
  paks; 1.5 `main/`; UO's `pakuo*` and `uomappack00`): three placements
  carry a reflecting skin (a `metal_env`, `wood_env` or airplane/bomber
  template, or a `skins/` block with `tcGen environment`), the two
  mp_chateau cars above and mp_bocage's `vehicle_peugeot_static`, all
  unscaled; 64 models are placed with a non-uniform `modelscale_vec`
  (mp_brecourt's hedgerows and others), none reflecting. So vcod's unit
  `model_axes` (below) differ from retail on no stock prop.
- Trap: reflecting in the world's frame is wrong. The staff car stands at yaw
  93, so its side panels (model normal +/-y, world +/-x) seen straight on
  would reflect `s` 0.5, the bright middle of `environmap_1day.jpg`, where
  retail's reflect `s` 0 or 1, the tree line. VERIFIED, asset: the body skin's
  alpha averages 43 of 255 and sits near 64..100 on the panels, so the panels
  take 25..40% of the map; the map (128x128) has column bands that average 69,
  168, 180, 104 and 51 left to right.
- VERIFIED, the rest of the template against the renderer: both stages
  `rgbGen lightingDiffuse` (gen 10), which 0x4ffa60 writes white under
  `GL_LIGHTING` on a map with lump-19 lights and the cache's lit bytes
  otherwise (`cod11-light-grid-and-leaf-lights.md` sections 8, 9; vcod's
  `F_LIT` takes the baked colour); no `alphaGen`, so the alpha switch's
  case 0 writes 0xff and the blend weights by the skin's alpha alone;
  0x514d40's formula as section 3.
- VERIFIED, 0x4f3783..0x4f37b4: a stage image other than `$whiteimage`,
  `*white`, `$dlight` and `$screen` is swapped for the image at
  0x16c4dec while the cvar at 0x16c3788 is non-zero. That cvar is
  `r_graymap` (registered at 0x4b3c49, default "0"), so stock settings
  load the skin and the map themselves.
- Snapshot entities and the viewmodel already took the template's stages
  (`entity_material::load`); their shaders discard only by a stage's
  `alphaFunc`.

#### Entity models

- VERIFIED: the renderer's model registration export (refexport slot
  0xca26d4, stored at 0x4b4a88) is 0x503400 (`RE_RegisterModel`, its
  failure string names it). A name starting `xmodel/` goes to 0x502bf0,
  which copies `"skins/"` (0x546698, loaded at 0x502cf3) in front of each
  surface's skin and calls `R_FindShader` (call at 0x502d7a) with
  lightmap index -1, the same lookup as the map-model path above. The
  third argument is 1 and the image type is the caller's.
- VERIFIED: CoDMP.exe holds `skins/` twice (0x54650c, 0x546698) with
  three references (0x502cf3, 0x504352, 0x504838); cgame_mp_x86.dll holds
  none. So no client model (player, weapon, viewmodel, pickup, script
  model, corpse) has a second resolution path.
- INFERRED: cgame registers every model through the refexport, so the
  viewmodel and its world model share one material per skin; nothing in
  the draw picks a different shader for the first-person view.
- VERIFIED, `shadertypes/model/*.stype` (1.1 pak4; 1.5 pak4; UO pakuo01):
  `viewmodel`, `viewhands`, `metal_env`, `wood_env`, `wood_masked`,
  `glass_blend_in`, `glass_blend_out` (and their `_broken` and `nofog`
  forms), `cloth_blend_in` and `cloth_blend_out` say `nomipmaps`, as do
  UO's `wood_masked_cullnone`, `bunker_blend` and `bomber_*`. All but
  `viewmodel`, `viewhands` and `metal_env` say `nopicmip` too. The skin is
  the stage's `$texturename` image, so it takes the template's flags
  (`cod11-front-end.md` 14.4): level 0 alone, sampled `GL_LINEAR`, whatever
  levels its `.dds` holds.
- VERIFIED, census of every stock `xmodel/*`: `viewmodel@` skins are on all
  first-person weapons, on the mounted `mg42_bipod`, and on UO's
  `w_ge_lmg_mg42_nopod`, `w_us_lmg_30cal_turret`, `w_us_mac_30cal_*` and
  `w_us_grn_m18_*`. Every other gun another player holds or that lies on
  the ground has plain `metal@` and `wood@` skins, which mipmap; the
  British and Russian grenades there are `metal_env`. The props with an
  unmipped skin are the cars' glass, `metal_env` bodies, UO's
  `bunker_blend` bunkers and the few `wood_masked` ones (book shelves,
  table clock, picture frames).
- Trap: with the stored levels, a gun in the hand reads level 1 or 2 where
  its texels are smaller than a pixel, and its grain is gone. A mean over
  16-pixel blocks hides it.
- VERIFIED, census over every `xmodel/*` in the stock paks (1012
  models): no player, weapon, viewmodel or pickup skin has a `skins/`
  block. The MP entity user is the S&D bomb: `mp_bomb1` (`setmodel` in
  `gametypes/sd.gsc`) names `timer_face.dds`, whose block draws the face
  lit, then `gfx/misc/timer_hand.dds` clamped, `tcmod rotate -6` and
  `alphafunc ge128`, also lit. Other entity-capable models with blocks are
  single-player or unused in MP: `105` (`skins/105mm`, an env map under
  the blended skin; its `setmodel` in `_utility.gsc` is commented out),
  `vehicle_german_yacht_static` (precached by `mp_ship.gsc`,
  `skins/yacht_window`, alpha-tested), the Stuka and Condor propellers
  (`tcMod rotate 5000`, blended), the parachutes, `wallfire` (flap),
  `holophane_lamp*` (`green_corona`, autosprite), the lit lamp models and
  the flags listed above.

##### A model registered after the precache

- VERIFIED, 0x502bf0 opens on the flag at 0x16c4e64, which only the
  refexport 0x503540 (slot 0xca26e4, stored at 0x4b4ac4) sets, before it
  calls 0x4fcf70. While it is 0, the model takes the next number of the
  counter 0x16c4e74 into 0x16c4e68, which the image create (0x4ec7a8)
  copies into each new image's `+0x6c`.
- VERIFIED, once it is set: with `r_errorOnConflicts` (0x16c3874, default
  `"1"`, registered at 0x4b411f) non-zero and the counter 0x16c4e60 at 0,
  0x502c40 raises `model '%s' not precached` (0x54b740) through the
  refimport error call 0x16d8924 with code 1. 0x16c4e60 is the count the
  refexport 0x503570 (slot 0xca26e8) moves up for a non-zero argument and
  down for 0.
- VERIFIED, 0x4fcf70 (the texture sheets): it takes every shader flagged
  0x800 (`+0x4c`), clears the flag, groups them by their image's model
  number (`+0x184`, then `+0x68`) and hands each group to 0x4fcdf0, which
  builds one `*sheet%03i` shader (0x54b5f0, through 0x4fb850), prints
  `merging %i shader(s):` and `-> %s` under `r_debugOptTex` (0x16c3a08,
  registered at 0x4b4420), and sets 0x1000 in each merged shader's `+0x4c`
  with the sheet shader at `+0x180` (0x4fceb8, 0x4fcebe).
- VERIFIED, 0x502d81..0x502d9e: a skin whose `R_FindShader` result has
  0x1000 set warns `WARNING: model '%s' not precached, bad texturing will
  result on some surfaces` (0x546648, print level 2) and takes the sheet
  shader at `+0x180`; a result flagged 1 (`+0x4c`) stores handle 0, any
  other its index at `+0x44`.
- INFERRED: so only a model registered after the precache whose skin's
  shader went into a sheet draws the sheet with its own unremapped
  texture coordinates. Which shaders take 0x800 (`r_optimizeTextures`,
  0x16c3854, default `"2"`, read at 0x4f0d46 against the surface's
  tiling class), the packer and the remap of a precached model are
  `cod11-front-end.md` 14.4.2 to 14.4.4.
- VERIFIED, who closes and brackets the registration: the exe copies the
  refexport table to 0x1432860 (0x411920), so slot 0xca26e4 is called
  through 0x143287c and 0xca26e8 through 0x1432880. The cgame syscall
  switch sends trap 0x2e to the first (0x402b32) and 0x2f to the second
  (0x402b41). `cgame_mp_x86.dll` calls trap 0x2e once, at 0x300233c0 near
  the end of 0x30022f90, after its `LOADING... %s` steps (that this is
  `CG_Init` is INFERRED). Its trap 0x2e and 0x2f thunks (0x30030900,
  0x30030910) have no call and no pointer to them. The exe's own bracket is the effect scheduler's
  `fx/error.efx` for an effect id out of range (0x4938a1..0x4938cc).
- VERIFIED, `RE_RegisterModel` (0x503400, slot 0xca26d4, cgame trap 0x2d)
  returns a model already in the table (0x16c5818) before it reaches
  0x502bf0, so only a name new since the init drops. The cgame's model
  registration (0x30030920) runs from its configstring handler
  (0x3002c6b0, indices 0x10c..0x20b, the 256 `CS_MODELS`) and from the
  player model build (0x30004eb0: the body and up to six attached models,
  by name).
- INFERRED, off those: a 1.1 client drops with `model '%s' not precached`
  when a model configstring changes to a name the gamestate did not carry,
  or a player's model strings name one. A retail server cannot send either:
  `G_ModelIndex` allocates only while `level.initializing`
  (`cod11-gsc-language.md` 9.5).
- vcod builds no texture sheets (the `0x80` sheet path is not ported,
  `cod11-front-end.md` 14.4.5), so no shader carries 0x1000 and the remap
  has nothing to act on. vcod has
  no registration window either: a model a configstring names after the
  gamestate loads when first drawn, where retail drops.

- VERIFIED, census of every `xmodel*` file in the 1.1, 1.5 and UO stock
  paks (5536 on 1.1, 10348 on 1.5 with UO) against every shader block
  with a `nextbundle` (133 and 325 blocks, every `.shader` file): no model
  names one, and the two model `.stype` files with the word
  (`metal_env`, `wood_env`) have it commented out. The census is a byte
  search for each block's name; the same search finds `metal_env@` in 12
  1.1 models.
- VERIFIED: 0x4f3660..0x4f36a2 binds the white image for `$lightmap` in
  a material with a negative lightmap index (section 3, the impacts). A
  model's material is one, so INFERRED: a model's `nextbundle map
  $lightmap` modulates by white and changes nothing.
- vcod: the entity and viewmodel passes (`dynamic_model.wgsl`,
  `viewmodel.wgsl`) sample one image a stage. A second bundle naming
  `$lightmap` changes nothing, as above. Any other on an unblended stage
  draws as a stage of its own, blended as its texture environment combines
  the two (`entity_material::second_textures_apart`): `GL_MODULATE` as
  `filter`, `GL_ADD` as `add`, `GL_DECAL` as `blend`. That fogs twice, where
  retail fogs the pair once. On a blended stage it warns "entity stage
  nextbundle image not drawn" and is dropped. No stock model reaches either;
  mods do: their view model types put `$texturename blendFunc filter` over a
  `tcgen environment` chrome stage, which CollapseMultitexture (section 3)
  folds.

- VERIFIED (the instructions), CoDMP.exe 0x4b4890 (it prints
  "RE_Shutdown( %i )", 0x557828), stored as refexport slot 0 (0x4b4a6a)
  and called through the client's copy at 0x1432860: while the renderer
  is registered (0x16c4d40) it runs its teardown (0x4f09a0, 0x4ea310,
  0x4b4830, 0x4b8220), then 0x4b7840, 0x4b88b0, 0x505220 and 0x4e0c00,
  and clears 0x16c4d40 (0x4b49c9). `CL_DownloadsComplete` calls it with 0
  on every gamestate from a remote server (cod11-front-end.md 17.5).
  INFERRED (Q3's `RE_Shutdown(qfalse)` and `CL_StartHunkUsers` shape):
  the shaders and images go with it, and the new map registers every
  model skin again.

### 8.3 World shader types

- VERIFIED, CoDMP.exe: the shader-type path (0x4fc0c0) builds
  `shadertypes/` (0x546cd4, loaded at 0x4fbf3c) + `world/` (0x546c00,
  loaded at 0x4fc182) or `model/` (0x546c0c, at 0x4fc142), or `2d/`
  for a HUD or menu image (lightmap index -4), + the type +
  `.stype` (0x546ca4), and warns `shader type '%s' is a world shader
  type, but '%s' is %s` (0x546ab0) on a mismatch.
- VERIFIED, pak4 `shadertypes/world/` (71 types): `alphaFunc GE128` in
  `alphashadow`, `autosprite2_masked`, `cloth_masked`, `foliage`,
  `foliage_clamp`, `foliage_clampy`, `foliage_masked`, `foliage_snow`,
  `glass_masked`, `metal_fence`, `metal_fence_nonsolid`, `metal_masked`,
  `metal_masked_solid`, `wood_masked` only. `wood`, `plaster`, `rock`,
  `glass`, `glass_nosight` and the other plain types are one opaque
  `$texturename` stage, `rgbGen exactVertex`, then the lightmap
  `blendFunc filter`: nothing reads the image's alpha.
- VERIFIED, asset: `textures/austria/doors/wood@chateau_exteriordoor.tga`
  (pak1, 256x512, 32-bit) carries alpha 255 on the six panes and 0 on the
  wood; `wood@chateau_extdoorborder.tga` is mostly 0.
- Trap: an alpha cut at 0.5 on these leaves mp_chateau's glazed doors only
  their panes. VERIFIED, a census of every stock `.bsp`'s script-less,
  non-overlay materials whose image has alpha under 128: on the MP maps the
  world type draws `wood@chateau_exteriordoor`, `wood@chateau_extdoorborder`
  and mp_depot's `glass@window2a` opaque.
- VERIFIED (the instructions), `CoDMP.exe` 0x4fc72e..0x4fc779: the shader
  lookup calls strchr (0x528700) on the name for `@` (push 0x40 at
  0x4fc732); with one it builds the shader from its type (0x4fc0c0, called
  at 0x4fc748) and never reads a script (0x4fbde0 runs only on the no-`@`
  branch at 0x4fc775).
- VERIFIED (the instructions), 0x4fc440: a name with no script and no `@` is
  opaque on both branches of a world surface, lightmapped and vertex-lit: no
  alphaFunc and no blend, so nothing reads the image's alpha. VERIFIED, a
  census of every stock MP `.bsp`: no such material has an image with alpha
  under 128.
- VERIFIED (the decompile), 0x4fc5c0: a name without an image file ends in the
  `<default>` shader (0x4fd780), with an `@` or without. The no-`@` branch
  sets the default flag (1 at `+0x4c`, 0x4fc8b0) and the world loader swaps
  such a shader for `<default>`; the type path returns 0 when `$texturename`
  does not load. So does a name whose type has no `.stype`, or a script that
  0x4fa950 refuses (flags 3). `<default>` is one opaque stage of the
  default image, with no lightmap, and it fogs. 1.5 (0x4fd45a, 0x4fcf6c,
  0x4fe351) and UO (0x503265, 0x502d59, 0x504301) do the same. VERIFIED (the
  instructions).
- VERIFIED, a census of the stock MP `.bsp`s: `textures/notexture` (mp_berlin),
  `glass@window2a` (the window frames of mp_depot and mp_uo_depot) and
  `decal_clamp@grunge16` (mp_cassino) have no image file. No stock surface has a
  type without a `.stype`, or a script without its image. VERIFIED (live):
  vcod's pictures of the first two are retail's, in a 300 unit fog too. The
  decal lies in its wall with no offset, so on retail the two fight for depth.
- VERIFIED, pak4 `shadertypes/world/metal_objective.stype`, the one world type
  with stages past the lightmap: a white image added at `rgbGen constLighting
  ( 0.10 0.079 0.031 )`, then once more with `alphaGen wave sin -0.1 1.1 0 .5`
  under `GL_SRC_ALPHA GL_ONE`. Of the stock MP maps UO's mp_streets alone has
  such a surface. vcod draws it by its template; over one pulse of 2 s the
  frame there is in step with retail's, each colour within 2 of 255. VERIFIED
  (live).
- VERIFIED, pak4 `shadertypes/world/` and UO's `pakuo01`: `cloth_blend`,
  `glass_blend_in`, `glass_blend_out`, `foliage_blend` and UO's
  `dirt_blend` are one stage, `map $texturename`, `rgbGen exactVertex`,
  `blendfunc blend`, `nextbundle map $lightmap`; `cloth_blend` adds `cull
  disable`, the glass types `sort innerBlend` / `outerBlend`, `dirt_blend`
  `polygonOffset`.
- VERIFIED, census of every stock MP `.bsp`'s script-less materials whose
  type blends, decals and `*_masked` left out: 1.1 has only mp_chateau's
  `cloth_blend@austriaintwindow`; UO adds `glass_blend_in@shopwin2broken`
  (mp_arnhem, mp_uo_stanjel), `glass_blend_in@snowindow` (mp_cassino),
  `glass_blend_in@` / `glass_blend_out@sm_ind_win2` (mp_kharkov),
  `glass_blend_out@window_broken` (mp_peaks), `cloth_blend@curtains2`
  (mp_sicily), `cloth_blend@clothesline-02` (mp_streets) and
  `dirt_blend@roadgutter_b2` / `riverbank_foy` (mp_foy, mp_peaks).
- At one sample vcod draws the alpha-testing types, the decals and the
  `*_masked` overlays by their templates too (`templated_world_types`): the
  cut at `GE128`, the decals' blend, `nomipmaps` on `metal_fence`,
  `wood_masked`, `cloth_masked` and `glass_masked`. VERIFIED: the fences and
  wires of mp_carentan and mp_depot come out as in retail's shots (llvmpipe,
  windowed).
- Trap: alpha to coverage with a single sample is a dither on llvmpipe, about
  every second pixel of a bar. Above one sample the `*_masked` overlays keep
  `fs_overlay`'s coverage and the fences the mipmapped cut.
- Trap: a stock cutout's solid part is not at alpha 255: `flag_kriegs1_np`
  stores 238, and its coverage at 4 samples is a dither too. So the coverage is
  the cut at 128, one pixel wide at its edge. VERIFIED (llvmpipe, 4 samples
  against 1): inside mp_depot's flag at most 1 step off, 17 with the raw alpha.

### 8.4 The sun: disc, flare, blind and glare

- VERIFIED: worldspawn `sundirection` (string 0x54d1c8) is read with
  `"%f %f %f"` (0x564c44) and passed through AngleVectors (0x42e660, forward
  in `esi` = 0x16c57d0, right and up null) at 0x4dc2c8..0x4dc306. The key
  is pitch, yaw, roll, not a vector. Absent, the direction is (0.45, 0.3,
  0.9) normalised (0x4dd040..0x4dd066). VERIFIED on mp_ship: `-45 110 0`
  read as angles points within 0.999 (dot) of the lump-30 sun light's
  direction (`bsp::mp_ship_sundirection_is_angles_matching_the_sun_light`).
  Read as a vector, it puts mp_ship's moon on the horizon.
- VERIFIED, 0x4e83f0 (called from the sky draw 0x4e8460 when `r_drawSun`
  is set): it returns unless the map has a lump-30 sun light
  (`world+0x114`), and draws the disc (0x4e80c0) and adds the flare
  (0x4e81e0) only while `dot(view forward, 0x16c57d0) > 0`.
- VERIFIED, 0x4e7980: the disc is a quad at unit distance along the sun
  with half-width `r_sunsprite_size * 0.0013110929` (0x569024). vcod scales
  that out to farbox distance; the size is not degrees (read so, the disc
  is several times too large).
- VERIFIED, 0x4e7be0 (run after a `.sun` file loads, 0x4e7f30): it
  registers `r_sunflare_shader` as a shader, halves the flare min and max
  sizes, takes the cosines of the four pairs of angles and turns the six
  fade times from seconds to milliseconds. The cvar defaults are the
  registration strings at 0x4b41b1 on: sprite size 16, flare min size 0,
  max size 2500, min angle 45, max angle 2, max alpha 1, fades 1 and 1;
  blind and glare min angle 30, max angle 5, max 0.75, fade in 0.5, out 3.
- VERIFIED, 0x4e81e0: with `d` the view forward against the sun direction
  and `d > cos(min_angle)`, `f` is 1 past `cos(max_angle)` and linear in
  `d` between; the flare's half-size is `min_size / 2 + f * max_size / 2`
  and its colour (all three channels) `max_alpha * f`.
- VERIFIED, 0x4d9250: the flare's id is -1, its origin the sun light's
  direction with w 0 (a point at infinity, so its depth is 1.0), the
  shader `r_sunflare_shader`, and its pixel radius
  `round(width / 640 * r_sunsprite_size)`; flag 1.
- VERIFIED, 0x4d9310 (the visibility test): the window is `2r + 1` pixels
  square, capped at 65, clipped to the viewport; `glReadPixels` reads its
  depths (GL_DEPTH_COMPONENT, GL_FLOAT) and the fraction is the count of
  depths at or past the flare's depth over the full window area. A window
  entirely off screen reads 1 when the flag is set and 0 otherwise.
- VERIFIED, 0x4d2d90: the visibility eases toward that fraction at
  `dt / fade_in` per millisecond rising and `dt / fade_out` falling.
- INFERRED, 0x4d9770's list walk: a flare not added this frame clears its
  flag, gets depth 2.0 and fades out; it leaves the list at 0.
- VERIFIED, 0x4e8270: blind and glare each ease toward `band * vis` with
  their own fades, where `band` is the 0..1 position of `d` between their
  min and max angle cosines and `vis` the sun flare's raw fraction this
  frame (0x14072fc, written only for id -1); darken is the blind times
  `max_darken`, lighten the glare times `max_lighten`. A max of 0 or less
  reads 0.
- VERIFIED, 0x4d9770 at 0x4d991f..0x4d9a6e: with darken or lighten
  non-zero it draws one viewport quad under GL state 0x10062 (GL_ONE,
  GL_ONE_MINUS_SRC_ALPHA, depth test off; the state setter 0x4d57b0 maps
  bit 0x10000 to `glDisable(GL_DEPTH_TEST)`) with colour (lighten,
  lighten, lighten, darken), then each visible flare's quad (0x4d94b0):
  half-width `size * width / 640`, vertex rgb `identityLight * colour`,
  vertex alpha the faded visibility.
- VERIFIED (the instructions), 0x4d94b0: the four vertices' z is
  `r_znear`'s float (0x16c3b04 `+0x1c`, read at 0x4d95b0), under the
  `glOrtho` with -99999 and 99999 that 0x4d9770 loads at 0x4d98f3. That is
  a window depth of 0.49998, where the world stands 8 units from the eye.
  The quad draws under its shader's state, which has no 0x10000, so it is
  depth tested, and the washes are not. INFERRED, and seen in retail's
  pictures of mp_carentan: the view weapon (depth 0..0.2, section 5) covers
  the flare and takes the washes. 0x4d9770 is called at the end of the draw
  loop 0x4d6710, after the weapon's surfaces.
- VERIFIED, `scripts/sun.shader`: no flare block says `nofog`, so its stage
  carries the fog bit (section 3, 0x4fbc71) and, blended onto `GL_ONE`,
  fogs towards black. INFERRED, off the `glOrtho` at 0x4d98f3 and 0x4d94b0's
  vertices: the eye space is the window's pixels, its origin at the bottom
  left, so under `GL_EYE_RADIAL_NV` a corner's fog distance is its distance
  from that window corner. The flare's strength then falls with the
  resolution. On mp_harbor (`setCullFog` 0..6500) at 800 x 600 the flare's
  middle keeps about 0.9 of its light, and less at a larger size.
- VERIFIED, `pak4.pk3 scripts/sun.shader`: the three flare blocks
  (`gfx/sun/global_flare`, `lowsun_flare`, `moon_flare`) are one clamped
  stage with `blendFunc gl_src_alpha gl_one`, `rgbgen vertex`,
  `alphaGen vertex`.
- VERIFIED, stock MP sky blocks against the `.sun` files in the stock
  paks: mp_carentan, mp_dawnville and mp_harbor name one that exists
  (`global_flare`), mp_chateau names `chateau.sun` (`moon_flare`);
  mp_brecourt, mp_depot, mp_pavlov, mp_powcamp, mp_railyard, mp_rocket and
  mp_ship name `<map>.sun` files no stock pak ships, and mp_hurtgen's sky
  has no `sunfile`.
- VERIFIED, the world load 0x4dd000 zeroes 0x9c bytes at 0x11dbda0 with
  `memset` (0x4dd035..0x4dd040). Those bytes are the derived sun state:
  the disc shader and quad, the flare shader, the angle cosines, sizes,
  maxima and fade times, and the faded values at 0x11dbe30..0x11dbe38.
  The same function writes 0 to the `sunfile` name at 0x16c4e20
  (0x4dd06b); the shader parser's `sunfile` keyword fills that name
  (`strncpy` at 0x4faeeb).
- VERIFIED (the instructions), 0x4dd417..0x4dd424: the world load calls
  0x4e7f30 only when that name's first byte is non-zero after the load.
- VERIFIED (the instructions), 0x4e7f30..0x4e7f94: it reads
  `scripts/%s.sun` (0x54c61c); a failed read prints "^3WARNING: couldn't
  load sun file '%s'" (0x54c5f4) and returns. Otherwise it hands the text
  to the cvar-file loader (refimport `+0x44`, CoDMP.exe 0x438eb0) with the
  twenty names at 0x5713c8 and calls 0x4e7be0, the routine that refills
  the state, only when that returns non-zero. 0x4e7be0's only other
  caller, 0x4e840d, runs while the cheat cvar `r_suntest` is set.
  `r_loadsun` (cheat-protected, 0x54c534) loads a file by name through the
  same 0x4e7f30.
- VERIFIED (the instructions), 0x438eb0..0x4390da: per line, the first
  token is matched against the twenty names (0x53549f; INFERRED: a
  case-blind compare, the MSVC `_stricmp`). A known name sets its cvar
  from the next token on that line (0x439650) and marks it seen; an
  unknown one prints "^3WARNING: unknown cvar '%s' in file '%s'"
  (0x562450). At the end it returns 1 only when all twenty were seen.
  Otherwise it prints "^1ERROR: the following cvars were not specified in
  file '%s'" (0x562410) and each missing name, and returns 0. It never
  resets a cvar to its default.
- VERIFIED: `r_suntest` registers at 0x4b41b1 with default "0".
- VERIFIED (the instructions), 0x4e80c0..0x4e80c7 and 0x4e81e0..0x4e81e8:
  the disc returns on a null shader at 0x11dbda0 and the flare on a null
  shader at 0x11dbde8. INFERRED: the washes (0x4e8270) ease toward maxima
  of 0. So a missing `.sun` file, or one that leaves any of the twenty
  cvars out, draws no disc, no flare and no wash, on the first map of a
  session and after any other map alike. The `r_sun*` cvars keep the
  previous file's values (a partial file sets the ones it names), but
  nothing reads them until a full file loads.
- VERIFIED, census of the 31 `.sun` files in `pak4.pk3`: every one sets
  all twenty keys, so carried-over cvar values could never show anyway.

- VERIFIED, `r_drawSun` registers at 0x4b3965 with default "1" (string
  0x5685e4) and flags 1 (CVAR_ARCHIVE). Its only readers are the sky
  stage iterators 0x4e8460 and 0x4e84d0, each of which calls 0x4e83f0
  (disc and flare) only while its integer is non-zero (0x4e8465,
  0x4e84e4, 0x4e85f9).
- VERIFIED, 0x4e84d0 is the sky shader's stage iterator: the shader
  parser stores it at shader `+0x174` for a block with `skyparms`
  (0x4fb0e3, 0x4fbdca), and the world load collects every soup whose
  shader carries it into the world's sky list (`world+0xa4` count,
  `world+0xa8` list; 0x4db15e..0x4db173), refusing a second sky shader
  ("more than one sky shader", 0x54d474).
- INFERRED, from that call graph: the disc is drawn and the sun's flare
  added only on a frame a sky surface reaches the draw list, between the
  calls at 0x4e8575 (0x4e67e0) and 0x4e8618 (0x4e73f0), the order vcod
  draws box, sun and cloud dome in.
- INFERRED, 0x4e4b70 (called at 0x4e4dfe after the world's cell walk in
  0x4e4c10): with a far plane set it adds every sky-list surface not yet
  added this frame (stamp against 0x16c4d48) whose box lies wholly past
  the plane, the box corner chosen by the plane's sign bytes; no frustum
  or cell test (the branch is read in 8.4.1). The plane is `-forward` at the far distance
  (0x4e4720..0x4e47cf, -1.0 at 0x568e9c); 0x4e1670 returns that distance:
  `r_zfar` (0x16c3710; VERIFIED default "0" at 0x56871c, flags 0x200,
  the cheat flag; 8.4.1), or
  under linear fog (mode 0x2601) the fog's end, raised to 0x11cc18c. At 0
  there is no far plane (0x4e470f) and the sky comes through the walk
  alone.
- VERIFIED, census over the stock paks alone
  (`sun_census.rs`, `stock_mp_suns` and `uo_mp_suns`): on 1.1 mp_carentan, mp_dawnville
  and mp_harbor get the `global_flare` flare and no disc (their files
  set `r_sunsprite_shader "0"`), mp_chateau the `moon_full` disc and
  `moon_flare`; the other eight draw nothing. On UO's 35 MP maps,
  sixteen draw some of it: mp_berlin and mp_chateau the moon, mp_foy
  the `global` disc and flare, mp_sicily the `lowsun` pair, and twelve
  `global_flare` only (mp_carentan, mp_cassino, mp_dawnville, mp_harbor,
  mp_neuville, mp_rhinevalley, mp_stalingrad, mp_tigertown,
  mp_uo_carentan, mp_uo_dawnville, mp_uo_harbor and mp_uo_stanjel).
- INFERRED: UO's client draws its sun by 1.1's rules; its client binary
  is unread.

vcod reads its visibility test back a frame or more late, so its fades start
from a stale fraction. It gates the flare on a sky soup in the walk's visible
set; a sky soup's box spans most of the map, so only a sealed interior drops
the flare. A missing `.sun` file, or one that leaves a cvar out, draws no sun
at all, so the seven stock MP skies above draw no disc, flare or wash.

#### 8.4.1 r_zfar

All CoDMP.exe 1.1.

- VERIFIED, registration: `r_zfar` (string 0x557f94) "0" (0x56871c),
  flags 0x200, pointer 0x16c3710 (0x4b38b4..0x4b38d8), after `r_znear`
  "4" (0x557f9c, 0x56867c; pointer 0x16c3b04, range 0.001..200 through
  0x4b0a30).
- VERIFIED (the instructions), 0x4e1670, the world's far distance: a
  non-zero `r_zfar` is the distance (`fcoms 0; test $0x44; jp`,
  0x4e1678..0x4e1683); at 0 it is linear fog's end (0x16c4c64) when
  0x1407300 is above 0, fog is on (0x16c4c70) and its mode is 0x2601,
  else 0 (0x4e1685..0x4e16a5); then the larger of that and 0x11cc18c
  (`fcoms; test $0x5; jp`, 0x4e16ab..0x4e16ba). 0x4e1670 is also refexport
  `+0x34` (stored at 0x4b4af6).
- VERIFIED, 0x11cc18c's only writer is 0x4e4eb0 (0x4e4ec1, 0x4e4ed0: its
  argument, 0 when that is 0 or less), refexport `+0x50` (stored at
  0x4b4b78 into 0xca2718). The engine's copy of that slot (0x14328b0, the
  trap dispatch's table: `+0x54` is called at 0x402ddf) is never read in
  CoDMP.exe, so in MP the cap stays 0 and a negative `r_zfar` gives no
  far plane.
- VERIFIED (the instructions), 0x4e470a..0x4e47d9: a distance above 0
  builds the plane at 0x11cc170 (normal `-forward`, distance
  `-forward . origin - far - 0.001`, 0x568e6c) and points 0x11cc188 at it;
  otherwise 0x11cc188 is null. Its readers: the world walk's box tests and
  portal clips (ten reads in 0x4e13f3..0x4e434b; 0x4e13f3..0x4e1425 culls
  a box whose corner nearest along forward lies behind the plane), the
  coronas (0x4e4846) and the sky add (0x4e4b14, 0x4e4b71).
- VERIFIED (the instructions), 0x4d2a06..0x4d2a49, in the fog state
  setter beside `GL_FOG_DENSITY` (0xb62) and `GL_FOG_START` (0xb63): a
  non-zero `r_zfar` is `GL_FOG_END` (0xb64), else the fog's own end.
- VERIFIED (the instructions), 0x4d3c40: `viewParms.zFar` (0x16c5568) is
  2048 under refdef flag 1, else `r_zfar` when non-zero, else 524288;
  0x4d39e0 then lowers it to a linear fog's end (0x4d3bc0..0x4d3bd9).
  The projection 0x4d3cb0 reads `r_znear` and no far value: it stores
  -1.0 at 0x16c54c0 and 0x16c54c4 (0x4d3d10, 0x4d3d2e) and `-2` (0x568fa0)
  times the near value at 0x16c54d0 (0x4d3db6). The eight reads of
  0x16c5568 all sit in 0x4d39e0 and 0x4d3c40.
- INFERRED: that projection has an infinite far plane, so `zFar` only
  feeds the `r_speeds 5` lines ("r_zfar value forcing farclip at: %f",
  0x54d7d0), and `r_zfar` above 0 culls the world at that depth along
  the view and, under linear fog, ends the fog there. Entities, which
  the world walk does not cull, keep drawing past it.
- vcod's `Z_FAR` is that 524288. A finite far plane scales the infinite
  one's depth by `far / (far - near)`, 1.00001 here and 1.00007 at the
  60,000 vcod had, so moving it out costs no precision and moves no polygon
  offset near the eye: the near plane sets both. VERIFIED, the stock MP maps
  with a surface over 60,000 units from a spawn: mp_chateau (60,577), UO's
  mp_cassino (117,709) and mp_rhinevalley (89,772).

- VERIFIED (the instructions), 0x4e4bb3..0x4e4be2, the sky add's test:
  the box corner is picked through the plane's sign bytes at `+0x10..+0x12`
  (0x11cc180..0x11cc182), each `0xc` when that normal component is above
  0 and 0 otherwise, plus the axis offset (0x4e4750..0x4e47c4, `setle;
  dec; and $0xc`). The surface is added when that corner's dot with the
  normal is below the plane's distance (`fcomp; test $0x5; jp` skips at or
  above it), the same branch by which 0x4e13f3..0x4e1425 culls a box from
  the walk. INFERRED: the box at the surface data's `+0xc` is mins then
  maxs, so the corner is the one nearest along the view and the add puts
  back exactly the sky surfaces lying wholly past the plane, those the
  walk lost to it; a sky surface the plane does not cut comes through the
  walk alone.
- VERIFIED (the instructions), 0x4e1670's fog: 0x16c4c40 is a 64-byte
  record (mode `+0`, end `+0x24`, a set flag `+0x30`) that 0x4d39e0 fills
  each frame from the record faded from (0x16c4c80) and the target
  (0x16c4cc0): it takes the target's mode and moves the start, end,
  density and colour linearly by the fade's elapsed fraction
  (0x4d3a95..0x4d3b7b), and copies the target whole when one record is
  GL_EXP (0x800) and the other GL_LINEAR (0x4d3a42..0x4d3a8a) or the fade
  is over (0x4d3a27..0x4d3a3c, 0x4d3b9b..0x4d3ba9). So the far plane is
  the faded end during a linear-to-linear fade, and an exp fog gives
  none. 0x4e1670 loads the end itself (0x4e16a5): the plane sits 0.001
  past it, with no other margin. 0x1407300 is the active fog slot: the
  switch at 0x4d2c15..0x4d2c73 stores the slot's index when its record's
  set flag is 1, and 0 for slot 3 (0x4d2c57, 0x4d2c73).
- INFERRED: that record and slot layout is RTCW's `glfog_t` and
  `R_SetFog` by shape. In MP the fog reaching it is configstring 12's
  (docs/protocol-1.1.md): `setCullFog` is linear and gives the plane,
  `setExpFog` is GL_EXP and gives none. The cgame's call into the slots is
  unread.
- VERIFIED (the instructions), 0x4e852f..0x4e8545: the sky stage iterator
  returns without drawing while 0x1407300 is above 0 and the record's
  `+0x34` word is 0. INFERRED: RTCW's `drawsky`; the fog setter 0x4d2b50
  writes 1 there for either kind (8.4.2), so every stock fog keeps the
  sky.
- VERIFIED (the instructions), 0x4e67e0, the iterator's first call: after
  0x4e67a0 it walks the batch's indices three at a time
  (0x4e6800..0x4e68d1), subtracts the view origin (0x16d8b48..0x16d8b50)
  from each corner and hands the triangle to 0x4e6450. INFERRED: Q3's
  `RB_ClipSkyPolygons`. What the box and the cloud layer draw from it,
  and what shows where neither draws, is 8.4.2.

#### 8.4.2 The sky's cells and the clear colour

All CoDMP.exe 1.1. The sky stage iterator is 0x4e84d0 (8.4.1).

- VERIFIED (the instructions), 0x4e84d0..0x4e8545, its gates: with
  `r_fastsky` set (pointer 0x16c389c, registered at 0x4b3925 from the
  name 0x557f5c, default "0") it draws the sun alone (0x4e83f0) when
  `r_drawSun` (0x16c377c, name 0x557f50) is set and returns
  (0x4e84d5..0x4e8508). Where 0x16dca54 is set (0x4e9de7 sets it when a
  scene's refdef flags hold 8) a view without flag 8 in 0x16d8a0c draws
  no sky (0x4e8509..0x4e8519). A view's own fog (0x16d8d98 set) takes its
  flag 0x16d8d9c for the `drawsky` test (0x4e851f..0x4e852d); otherwise
  8.4.1's `+0x34` test.
- VERIFIED (the instructions), 0x4e67a0: 9999.0 (0x461c3c00) into the
  six floats at 0x11dae08 and at 0x11dae20, -9999.0 (0xc61c3c00) into
  those at 0x11dae38 and 0x11dae50.
- VERIFIED (the instructions), 0x4e6450, the clip: more than 62 points is
  an error (`cmp $0x3e`, 0x4e645e; string 0x54c660 "ClipSkyPolygon:
  MAX_CLIP_VERTS"). At stage 6 the polygon goes to 0x4e61d0
  (0x4e647b..0x4e6496). Otherwise each point's dot with that stage's
  plane, of the six at 0x571468 ({1,1,0}, {1,-1,0}, {0,-1,1}, {0,1,1},
  {1,0,1}, {-1,0,1}), sorts it front above 0.1 (0x568fac), back below
  -0.1 (0x568fb0), on between (0x4e64d0..0x4e6534). A polygon short of
  a front or a back point goes on to the next stage whole
  (0x4e6536..0x4e6544, 0x4e6773..0x4e677e). Else an on point goes into
  both halves, an edge from front to back adds the point at
  `d0 / (d0 - d1)` along it to both, and each half is clipped at the next
  stage (0x4e65c0..0x4e6763).
- VERIFIED (the instructions), 0x4e61d0, the add: the points' sum picks
  the side by its largest absolute component, compared strictly, and that
  component's sign: +x 0, -x 1, +y 2, -y 3, +z 4, -z 5
  (0x4e62ad..0x4e633d). Each point is divided by its depth along the side
  through `vec_to_st` at 0x5714b0 ({-2,3,1}, {2,3,-1}, {1,3,2},
  {-1,3,-2}, {-2,-1,3}, {-2,1,-3}); a point whose depth is below 0.001
  (the double at 0x568ea8) is skipped, and the rest widen the side's s
  range (0x11dae08, 0x11dae38) and t range (0x11dae20, 0x11dae50)
  (0x4e633d..0x4e643a).
- INFERRED: 0x4e6450 and 0x4e61d0 are Q3's `ClipSkyPolygon` and
  `AddSkyPolygon` by shape; the two tables equal its `sky_clip` and
  `vec_to_st`.
- VERIFIED (the instructions), 0x4e6a30, the box: per side each of the
  four values becomes floor (0x525630, the mins) or ceil (0x5252a0, the
  maxs) of itself times 4.0 (0x569080), times 0.25 (0x568ed0), stored
  back (0x4e6c40..0x4e6cdd). A side whose s min is not below its s max,
  or t min below t max, draws nothing (0x4e6cd5..0x4e6cfb). Otherwise the
  four times 4, clamped to -4..4 and moved up by 4 (0x4e6d01..0x4e6d9d),
  bound the cells it indexes: one GL_QUADS quad (mode 7) a cell over a
  9 by 9 vertex grid a side, vertex `side * 81 + t * 9 + s`
  (0x4e6da0..0x4e6e53). The side's image is the shader's `+0x64` (or
  `+0x7c` for the inner box) at `sky_texorder` 0x5713b0 ({0,2,1,3,4,5}).
- VERIFIED (the instructions), 0x4e73f0, the clouds: when the shader's
  cloud height `+0x60` is not 0, each of up to 8 stages runs 0x4e71d0,
  which takes sides 0 to 4 (side 5 never, 0x4e71e0), rounds and tests
  them as the box does (0x4e71e9..0x4e729c), clamps them to -4..4
  (0x4e72a2..0x4e73b4) and has 0x4e6f80 emit the vertices and quads of
  those cells alone (0x4e6f97..0x4e71bd).
- VERIFIED (the instructions), 0x4e859d..0x4e8661: the iterator draws
  under `glDepthRange` 1, 1 (0, 0 under `r_showsky`, 0x16c39ec) with
  `GL_FOG` off: the box (0x4e6a30 with 0) when `+0x64` is set and not
  0x16c4d58, the sun under `r_drawSun`, the clouds, the inner box (with
  1), then 0x4d2a80 and `glDepthRange` 0, 1. The qgl slots are named by
  their `GetProcAddress` strings: `glDepthRange` 0x16c46bc
  (0x4c9065..0x4c907e), `glClear` 0x16c46a4 (0x4c8b8d..0x4c8ba4),
  `glClearColor` 0x16c4838 (0x4c8bbc..0x4c8bdf).
- So neither fog kind reaches the sky, its clouds or the sun's disc. VERIFIED:
  retail's shots under `setExpFog` (1.5's mp_neuville and mp_bocage, UO's
  mp_kursk and mp_rhinevalley) hold the sky images' own colours, and
  vcod's match them to a step.
- INFERRED from those: per side, the box and the clouds cover the grid
  cells under the bounding rectangle of the frame's sky triangles, a
  cell touched at all drawn whole. A region outside every such cell is
  drawn by the world or by nothing.
- VERIFIED (the instructions), 0x4d60f0, the view's clear (0x4d6373):
  depth always (0x4d6193), stencil under `cg_shadows` 2 (0x16c36f8) or
  `r_measureOverdraw` (0x16c370c) (0x4d6159..0x4d6179), depth alone under
  `r_uifullscreen` (0x16c3800, 0x4d617e..0x4d618e). Colour
  (`GL_COLOR_BUFFER_BIT`, 0x4000), with 0x16dca54 clear:
  - never with refdef flag 1 (0x4d62ee..0x4d62f9);
  - always under `r_fastsky`, to the current fog's colour
    (0x16c4c50..0x16c4c5c) when that fog is set (0x16c4c70), else
    `identityLight * 0.5` grey (0x4d625b..0x4d6277) (0x4d62fb..0x4d6333);
  - with `r_fastsky` 0, only when the current fog is set and its `+0x38`
    word (0x16c4c78) is not 0 (0x4d633b..0x4d6368).
  The 0x16dca54 branches (0x4d61a1..0x4d62e9) are not read here.
- VERIFIED (the instructions), 0x4d2b50, the fog slot setter: every slot
  it fills gets its colour unscaled (`+0x10..+0x18`, 0x4d2b86..0x4d2ba4),
  `+0x34` 1 and `+0x38` 0 (0x4d2bca..0x4d2bd0). The fade 0x4d39e0 sets
  the current record's `+0x38` when either end's is set
  (0x4d3b7d..0x4d3b8d). The image's other references to the slot table
  0x16c4b00..0x16c4cff are reads, whole-record copies (0x4d2d1e,
  0x4d2d67, 0x50084a, 0x50086d), a slot's zero fill (0x4d2c42) and the
  world load's zeroing of the set flags (0x4dd071..0x4dd089). INFERRED: 0x4d2b50 is RTCW's `R_SetFog` by shape,
  `+0x38` its `clearscreen`, which nothing in MP sets.
- VERIFIED (the instructions), the image's other `glClear` calls:
  0x4d6064 (refdef flag 4, colour), 0x4d8390 (`r_clear`, 0x16c380c, name
  0x557be0, default "0": colour and depth, the clear colour
  `identityLight, 0, identityLight * 0.5`) and 0x4d83b8 (colour, under
  0x16c36bc before an image dump).
- INFERRED: so a stock world frame, `r_fastsky` 0 and `r_clear` 0, clears
  no colour. A pixel neither the world nor the sky's cells draw keeps what
  the back buffer held, the hall-of-mirrors smear, and shows no fog
  colour. The fog colour is the clear only under `r_fastsky`
  (cod11-gamma.md 5).

`r_fastsky` is a server's tool too: BraXi's zombies (1.5) sends its clients
`v r_fastSky "1"` for a black night sky. VERIFIED (a demo of it held in the
retail client: the sky is the fog's black, and with the cvar 0 the same place
shows the sky). 1.5 registers it archived (0x5a7da8, flags 1), UO as a cheat
(0x592144, flags 0x200). VERIFIED (decompile). CoD2 and CoD4 have no such
name. VERIFIED (the executables' strings). vcod registers it on none:
a server's value ends with the connection, where retail 1.1 and 1.5 keep it in
the player's config and show no sky on the next server either. INFERRED (the
archive flag).

vcod (`Renderer::draw_sky`) draws the whole farbox and dome every frame on
purpose, not the cells. Retail's cells leave stale pixels (hall of mirrors)
wherever neither world nor sky draws, a glitch not worth reproducing. Inside
the sky's cells the two give the same pixels. They part mostly above a map's
sky ceiling (mp_brecourt's at 1472, mp_pavlov's at 1224), where no cell covers
the sky above the horizon.

### 8.5 Coronas

The world's `corona` entities are sprites the renderer adds itself, not
flares. None of the 1.1 flare machinery draws them.

- INFERRED, the branch in the world load's entity walk 0x4dbf50: a
  `classname` equal to `corona` (`_stricmp`) calls 0x4dbcd0 (0x4dc664), as `misc_model` calls
  0x4dbae0 (0x4dc631).
- VERIFIED, 0x4dbcd0's record (32 bytes, list capped at 512 by the fatal
  `MAX_MAP_CORONAS(%i) exceeded`, 0x4dbcdb): the shader `flareShader`
  (0x4dbd1d); `origin`, default `0 0 0`; radius `scale` times 25.5
  (0x5691ac), scale default 1, and 0 or less is the fatal "corona scale
  must be > 0"; `zcutoff`, default -0.15 (0x5691a8); `zfadeout`, default
  -0.25 (0x56916c); `dl_color`, default `1 1 1`, as bytes, each `c * 255`
  clamped to 0..255 and truncated by `_ftol2`, alpha 255
  (0x4dbe2f..0x4dbf18). The list sits at `world+0xc0`, its count at
  `world+0xc4`.
- VERIFIED, 0x4e4800 is called at 0x4e4ca0 from the world's view setup
  0x4e4c10. No cvar is read in 0x4e4800.
- VERIFIED, the constants 0x4e4800 uses: `sqrt 3` (0x569104) times the
  radius for the cull box's half-size, 16 (0x568ec8) for the move toward
  the eye; the refEntity it fills has type 4 (0x4e4833), the corona's
  shader, radius and colour bytes.
- INFERRED, 0x4e4800's branches: per corona it normalises the vector
  from the corona to the eye (0x42db90) and skips the corona unless that
  vector's z is below `zcutoff` (0x4e48aa), so a corona shows from below.
  The box is then culled against the frustum and the visited cells'
  portal planes (0x4e48b8..0x4e4a41), as a static model's is. The alpha
  is `(zcutoff - z) * 255 / (zcutoff - zfadeout)` truncated while z is
  above `zfadeout`, 255 at or below it (0x4e4acb..0x4e4af4).
- INFERRED, the entity surface switch 0x5128a0: type 4 goes to 0x5101d0,
  which builds `RB_AddQuadStamp`'s quad (0x50fe20) from the view's left
  and up axes (`0x16d8b60`, `0x16d8b6c`) times the radius (rotation 0
  here), s and t from 0 to 1. So type 4 is a camera-facing sprite.
- VERIFIED, `pak4.pk3 scripts/*.shader` `flareShader`: `nofog`, `cull
  none`, `sort corona`, one stage `map gfx/misc/corona_temp.tga`,
  `blendFunc GL_SRC_ALPHA GL_ONE`, `rgbGen vertex` (so `alphaGen vertex`).
- VERIFIED, stock census: mp_brecourt 5, mp_depot 48, mp_harbor 16,
  mp_hurtgen 13, mp_powcamp 60, mp_railyard 33, mp_rocket 53 and mp_ship
  36 coronas (every mp_ship one at scale .3 under a cage light).

vcod culls by the frustum and the visited cells' bounds (`Vis::prop_visible`),
not retail's portal planes.

### 8.6 r_flares

- VERIFIED, registrations: `r_flares` "1" CVAR_CHEAT (0x4b386b);
  `r_flareSize` "96", `r_flareFadeIn` and `r_flareFadeOut` "0.2", all
  cheat cvars (0x4b3c73..0x4b3caa).
- INFERRED, 0x4d9770's test of `r_flares`: at 0 the whole flare list is
  skipped: no dlight or world flares added, no visibility test, no fade,
  no wash (0x4e8270 is called inside that block) and no flare quad, so
  the sun's flare, blind and glare go too.
- INFERRED, 0x4d8fd0's test: `r_flares` above 1 adds a flare per scene
  dlight (ids from 0x400, shader at 0x16c4e18, size `r_flareSize`).
- INFERRED, 0x4d9100's test: `r_flares` 1 or 3 adds a flare per refdef
  corona (stride 0x30: origin, colour, scale, id, flags; flag 2 picks the
  shader at 0x16c4e1c), size `r_flareSize * scale`.
- VERIFIED, the refdef corona list's only writer is refexport `+0x54`
  (0x4e9c10, at most 32 a frame, ids below 0x400), reached from the
  cgame's trap 0x43 (dispatch case 67 at 0x402dc3). The 1.1 MP cgame's
  wrapper for that trap (0x30030ff0) has no caller and no stored pointer
  (byte search of `cgame_mp_x86.dll`), so in MP the list is always empty
  (`cod11-light-grid-and-leaf-lights.md` says the same).
- So under default, non-cheat settings 1.1 MP draws one flare: the sun's.
  vcod registers `r_flares` "1" as a cheat cvar; 0 stops the sun flare
  and its washes stepping and drawing. `r_flares` 2 and 3 draw the dlight
  flares (8.6.1). Their corona flares never draw in MP, as above; vcod
  adds none.

#### 8.6.1 Dlight flares (`r_flares` 2 and 3)

All CoDMP.exe 1.1.

- VERIFIED, registrations: `r_flareSize` "96" (strings 0x557d54, 0x557d60;
  pointer 0x16c376c), `r_flareFadeIn` ".2" (0x557d40, 0x557d50; 0x16c3864)
  and `r_flareFadeOut` ".2" (0x557d30; 0x16c39d8), each flags 0x200
  (0x4b3c69..0x4b3cc9). `r_flares` is pointer 0x16c36cc.
- VERIFIED (the instructions), 0x4d8fd0: it returns unless `r_flares`'
  integer is 2 or more (`cmp $0x2; jl`, 0x4d8fdb). It walks the refdef's
  light queue (records 0x88 bytes at 0x16d8b24, count 0x16d8b1c) in order
  and calls the flare add 0x4d8ca0 once per light with: id 0x400 plus the
  light's index; shader 0x16c4e18; position the record's `+0x44..+0x4c`
  (the origin `RE_AddLightToScene`, 0x4e9b00, stores) with w its `+0x50`,
  which 0x4e9b00 sets to 1.0; colour `+0x04..+0x0c` (the call's raw
  colour arguments); size `r_flareSize`; window radius 0; fade times
  `r_flareFadeIn` and `r_flareFadeOut` times 1000 (0x569090) plus 2^-30,
  `fistp` to whole milliseconds (0x4d8fff..0x4d907a); flags 1.
- VERIFIED, 0x16c4e18 is `flareShader` (string 0x54d2d0), registered at
  0x4fdb94 in 0x4fdb30, which stores `spotLight` at 0x16c4e1c. So a dlight
  flare draws the corona's shader: `corona_temp.tga`, `blendFunc
  GL_SRC_ALPHA GL_ONE`, `rgbGen vertex` (8.5).
- VERIFIED (the instructions), 0x4d8ca0, the flare add: it finds the
  flare with this id on the list (and this scene and view). Its clip
  position is the view projection times the position; a flare not on the
  list and with a window radius of 0 is dropped unless `-w < x, y, z < w`
  strictly (0x4d8d9d..0x4d8ddc), and a new one is dropped when no free
  record is left or its window lies off the screen (`x + r < 0`,
  `x - r >= width`, the same in y; 0x4d8e02..0x4d8e6f). A new
  flare links at the list's head with intensity 0 and its clock 10 ms
  back (0x4d8ea9..0x4d8eb8). Each add stores the shader, flags, fades,
  frame, colour, size (`+0x40`; the store of the field before it to
  `+0x40` at 0x4d8ef7 is overwritten at 0x4d8efd) and radius
  (0x4d8ebe..0x4d8f03); the window as `_ftol2` of the projected x and y
  plus the viewport's corner (0x4d8f66..0x4d8f87); and the depth
  `(z / w + 1) * 0.5` (0x4d8f9a..0x4d8fb0) when w is not 0, 1.0 when it is
  (0x4d8fb8).
  An old flare skips the clip test, so one behind the eye projects to a
  mirrored window with a depth past 1.
- VERIFIED (the instructions), 0x4d9310, the probe: a window of
  `2r + 1` pixels (1 here) read with `glReadPixels(GL_DEPTH_COMPONENT,
  GL_FLOAT)` (0x4d9400); a pixel counts when the flare's depth is at or
  before the buffer's (`fcoms; test $0x41; jp`, 0x4d9411..0x4d9426). A
  window wholly off the screen reads 1 while flag 1 is set and 0 once it
  is cleared (0x4d9449..0x4d9457). The visibility goes through the fade
  0x4d2d90 (`sun_flare::fade`).
- INFERRED, 0x4d9770's walk (decompiled): a flare not added this frame
  with intensity above 0 has flag 1 cleared and its depth set to 2.0, so
  it reads 0 and fades out; one at 0 is freed, as is one whose fade ends
  at 0. Every other flare draws.
- VERIFIED (the instructions), 0x4d94b0, the quad: half size `size *
  1/640 (0x568fe4) * viewport width` (0x4d9529..0x4d9538), so
  `r_flareSize` 96 is 96 pixels of a 640-wide screen either side; vertex
  colour bytes `_ftol2(identityLight * colour * 255)` stored as a byte
  (0x4d94b9..0x4d9512) and alpha `_ftol2(intensity * 255)`
  (0x4d9517..0x4d953e).

vcod reads its visibility probe a frame or two late, kept per queue slot, so a
new flare's first steps read its slot's last result.

### 8.7 vc_sunShafts (vcod only)

Not retail: `crate::sun_shafts`. Its sun is the flare's direction (the
lump-30 sun light), so it needs a sun flare: a loaded `.sun` file with a
flare image. Three passes after the scene resolves and before `vc_bloom`
blurs it: the sky pixels (MSAA depth sample 0 at the cleared 1.0) above a
display-value threshold near the sun at half resolution, a 64-tap radial
blur toward the sun's screen position, and an additive composite into the
resolved scene. The HUD draws after, single-sampled. The strength fades
out between the sun's NDC reaching the screen edge and 1.6.

### 8.8 2D quads

- INFERRED (the stretch-pic path, `cod11-gamma.md` 5, writes the 2D colour
  into the vertex colours and ends in the same stage loop): a hud element's,
  menu's or cgame's 2D image draws every stage of its script, each with its
  own gens, `tcMod` and `blendFunc`. `R_FindShader` cuts the name at its first
  `.` (`cod11-front-end.md` 14.4.1), so `gfx/x.dds` finds the script `gfx/x`.
- vcod: a script that is one image, straight alpha and `rgbGen vertex`, as
  the stock HUD's are, draws as that image. Any other draws stage by stage
  (`HudUpload::stage_script`). A 2D stage's `alphaFunc`, `tcGen environment`
  and second bundle are not drawn.
- Seen in a mod (a zombie mod for 1.5): a 640x480 hud element on a script of
  `$whiteImage`, `rgbGen constLighting ( 0.11 0 0 )`, `alphaGen wave` and
  `GL_SRC_ALPHA GL_ONE`, a red pulse over the view. Drawn as its image it
  hides the game.

## 9. Verification status

- `stock_shaders_parse_without_warnings` (`shader_corpus.rs`; UO's `uo/` over
  `main/`: `uo_shaders_parse_without_warnings`) parses every stock `.shader`
  and `.stype` of the install and fails on any warning: 0 on each.
- Corpus tests (`crates/common/tests/shader_corpus.rs`, needs `COD_DIR`):
  the every-MP-map-has-a-sky pin, the dlight draw counts, and every stage
  image of every authored MP material resolving through the renderer's probe
  chain, which catches paths scripted as .tga but shipped as .dds (13 of
  them; `assets::resolve_bundle_image` handles both).
- Unit tests cover the wave-table ties-even rounding, the sin table against
  libm over the full range, turb axes, requires gating rules, sort mapping and
  sky geometry (zenith UV = pi/2, bottom face omitted, box spans).
- Live fly-throughs on a 1.5/UO install: mp_pavlov (night sky), mp_harbor,
  mp_bocage (overcast hedgerow sky, fence and foliage cutouts, terrain
  detail blends), noville (dusk cloud dome, scrolling cloud stage visible),
  burnville. Zero missing textures on stock main maps.
- PENDING HUMAN REVIEW: pixel-truth against the retail renderer. The above
  shows surfaces render as authored; only a side-by-side with the real game
  settles the last percent of blending and sky shading.
- Known divergences, in §8 and 8.1: `deformVertexes` syncNormal, projectionShadow and
  text0-7 inert, script fog keywords inert (no stock MP map sets fog from a
  script; the fog every map shows arrives in configstring 12 and is
  rendered), `$dlight` bundles and the mp_ship deckflag image have
  substitutes rather than files, turb axis follows tr_shade_calc.c.
