# CoD 1 xmodel format (version 14)

Byte layouts of the three files that make up a CoD 1 model. Facts are VERIFIED unless a line carries its own label: the retail kar98k viewmodel (`xmodel/viewmodel_kar98k`) and hands (`xmodel/viewmodel_hands_new`), all six files of them, parse to exact EOF under these layouts, cross-checked against the cod-asset-importer project.

- Parser: `crates/common/src/xmodel.rs`; where this doc and the parser disagree, the parser is right.
- `crates/common/src/skeleton.rs` grafts several models into one skeleton and builds the inverse binds.
- Little-endian; `cstr` is NUL-terminated.

## 1. The three files

| pk3 entry | Holds |
|---|---|
| `xmodel/<name>` | descriptor: bounds, LOD slots, collision mesh, texture list per LOD |
| `xmodelparts/<lod>` | bone hierarchy and bind pose |
| `xmodelsurfs/<lod>` | surfaces: triangle strips and vertices in bone space |

The first present LOD's name selects the parts entry; every present LOD names its own surfs entry ("LOD selection"). Texture filenames resolve under `skins/` (`skins/viewmodel@woodk98.dds`, `skins/viewhands@default.jpg`), as dds, jpg or tga.

## 2. `xmodel/<name>` (descriptor)

```
u16 version                 // 14
f32 mins[3], maxs[3]        // bounds (kar98k: +-36.2, hands: +-23.7)
3 x { f32 dist; cstr name } // LOD slots; empty name = unused
i32 collision_lod           // -1 when the model has no collision mesh
u32 surf_count
surf_count x {              // collision surfaces, see "Collision block"
  u32 tri_count
  tri_count x { f32 plane[4]; f32 svec[4]; f32 tvec[4] }
  f32 mins[3], maxs[3]      // bone space
  i32 bone; u32 contents; u32 surf_flags
}
per present LOD: u16 tex_count; tex_count x cstr   // texture filenames, one per surface
```

- Surface `i` of a LOD uses texture `i`; the parser refuses a model whose surface and texture counts differ.
- kar98k: one LOD `viewmodel_kar982`, five textures `viewmodel@woodk98.dds, viewmodel@K98.dds, viewmodel@K98.dds, viewmodel@stockviewk98.dds, metal@k98clip.dds`. Hands: one LOD `viewmodel_hands_new4`, four times `viewhands@default.jpg`.
- The LOD name's last character is the model type: `'0'` rigid, `'1'` animated, `'2'` viewmodel, `'3'` playerbody, `'4'` viewhands. The parser reads it off the LOD name.
- `viewhands@default.jpg` is a 4x4 white placeholder the engine replaces per surface at run time. Hands surfaces 0 and 1 are the left and right hand meshes (UVs match the `viewhands@hand.dds` atlas); 2 and 3 are the sleeves (UVs match the 512x512 `viewhands@vsleeve_<nation>` textures). vcod substitutes `viewhands@hand.dds` and `viewhands@vsleeve_whermact.tga` only when a model's materials are exactly the four placeholders.

### 2.1 Collision block

The layout is CoD2's `XModelCollSurf_s` / `XModelCollTri_s` unchanged. VERIFIED on every descriptor in the stock paks (1018 models): each parses to exact EOF, and every reconstructed vertex but 9 of 544k lies inside its surface bounds within 0.5.

- `collision_lod` is -1 on the 624 models without collision, which have `surf_count` 0. Otherwise it names the LOD the mesh came from; 308 use LOD 0.
- A triangle is a unit `plane` (`n·p = d`) and two barycentric edge planes: `u = svec·p - svec.w`, `v = tvec·p - tvec.w`, inside when `u >= 0`, `v >= 0`, `u + v <= 1`. The vertices solve `{n, svec.xyz, tvec.xyz} · p = {d, u + svec.w, v + tvec.w}` at (u,v) = (0,0), (1,0), (0,1); `coll_tri_verts` solves it in f64. The stored normal equals `normalize(cross(v2 - v0, v1 - v0))` (181k of 181k non-degenerate triangles), so the parser emits (v0, v2, v1). A crate floor decodes to its two exact halves.
- Coordinates and the per-surface `mins`/`maxs` are in `bone`'s space. Rigid props use bone 0 (1161 of 1449 surfaces). Vehicles and artillery spread surfaces across bones; only the bone world bind (`pos = bone.rot * p + bone.pos`, as for render vertices) puts a tank's tracks on the ground instead of 23 units under it.
- `contents` seen: 0x1 (solid, 1418 surfaces), 0x0 (288: tree canopies, hanging signs), 0x10 (112, on 38 models: lamp and headlight glass; meaning unverified). A tree is one solid trunk surface plus canopy surfaces at 0, which is why a player walks through a canopy in retail. vcod collides on the solid bit only.
- VERIFIED (the instructions), the engines' loaders: each surface's `mins`/`maxs` are kept grown by 0.001 on every axis (1.1d `cod_lnxded` 0x80c1381..0x80c13ba, the constant at rodata 0x80db8b4; 1.5b 0x80ce342, 0x80e5f34; `coduo_lnxded` 0x80c36d6, 0x80ea854), and its `contents` as `& 0xdfff7ffb` (1.1d 0x80c13c7, 1.5b 0x80ce413, UO 0x80c37a7). A surface flat on one axis then has bounds 0.002 thick, which the surface walk's slab test can enter (`cod11-combat.md` 2.7.2). vcod's parser stores both the way the loaders do.
- `surf_flags` seen: 0xd00000 (942), 0x1500000 (247, trunks and crates), 0xd04000, 0x4000 (canopies), 0x900000 (glass), 0x400000, 0xb00000, 0x4010, 0x0. Not decoded. INFERRED: they look like the BSP material surface flags. The parser keeps them on `CollSurf`.
- The render mesh is far denser: `barrel_high0` has 372 triangles, its collision surface 28.
- Stock MP maps place 7168 `misc_model`s over 235 models; 2700 placements (184 models) carry collision. The 51 placed models without (`bookrow`, `grasstuft`, `bottle_wine`, `doorknobcrystal`, `boxhedge`) are passable in retail too. `spawnflags` on those entities is only 0 or 2, mostly on winter trees; INFERRED, not verified: it is unrelated to collision. vcod ignores it.

## 3. `xmodelparts/<lod>`

```
u16 version                 // 14
u16 num_bones               // non-root
u16 num_root_bones          // root bones have identity local transform and parent -1
num_bones x { i8 parent; f32 pos[3]; i16 rot[3] }
(num_root + num_bones) x { cstr name; f32 hit_mins[3]; f32 hit_maxs[3] }   // root bones first
(num_root + num_bones) x u8 hit_location
```

- The 24 bytes after each bone name are its hit box in its own frame; the trailing byte per bone is its hit location, an index into the 19 names of `cod11-combat.md` section 3. The engine's locational trace slab-tests the boxes on the posed skeleton; an all-zero box turns a bone off. All 725 non-empty `xmodelparts` entries in `pak0-6` parse to exact EOF under this layout, and the trailing byte takes only 0..18.
- `xmodelparts/USAirborne3`, LOD 0 of all 17 `playerbody_*` models: `bip01 l thigh`'s box is `[-2.07 -6.69 -5.04 .. 17.41 7.49 4.97]` at hit location 13 (`left_leg_upper`), and its child `bip01 l calf` sits at local `(17.51, 0, 0)`, so the box runs down +X to the next joint. The body's own `bip01 head` and `bip01 neck` boxes are all zero, as is every `tag_*`. The head boxes live in the attached head model: `xmodelparts/basehead21` gives `bip01 head` `[-0.29 -4.90 -4.11 .. 9.09 5.63 4.16]` at code 2. `tag_weapon_left` and `tag_weapon_right` carry code 18, `gun`.
- Rotation: `q_xyz = rot / 32768.0`, `q_w = sqrt(max(0, 1 - x^2 - y^2 - z^2))`. The clamp is needed: the largest observed `|xyz|^2` is 1.00003.
- Parents precede children, so world transforms compose in file order: `world_pos = parent.world_pos + parent.world_rot * local_pos`, `world_rot = parent.world_rot * local_rot`. The parser keeps local and world transforms per bone; `skeleton.rs` inverts the world bind (`Mat4::from_rotation_translation(rot, pos).inverse()`) to skin against.
- kar98k gun: 6 bones, root `tag_weapon`, then `kar98`, `tag_brass`, `tag_flash`, `k98 clip` (with the space, also the anim track name), `kar98_bolt`. Hands: 55 bones, root `tag_view`, containing `tag_view > tag_torso > tag_weapon`.
- Viewhands quirk (model type `'4'`): the stored bind positions of hand bones are placeholders the engine re-poses at run time. Before composing worlds the parser zeroes the local position (rotation kept) of every bone named `tag_view`, `tag_torso` or `tag_weapon`, starting with `bip01 `, containing `webbing`, or starting with `r cuff` or `r wrist`: all 55 observed hands bones. The gun (type `'2'`) needs nothing. So every shipped `viewmodel_*` model has all-zero bind local positions (the translation-key gotcha in `xanim-v14-format.md`).

## 4. `xmodelsurfs/<lod>`

```
u16 version                 // 14
u16 surface_count
per surface:
  u8 tiling_class
  u16 vertex_count; u16 triangle_count
  skip 2
  u16 default_bone          // 65535 = rigged (per-vertex bones), then skip 4
  packed triangle strips until triangle_count triangles are emitted
  vertex_count x {
    f32 normal[3]; f32 uv[2]
    if rigged: u16 weight_count; u16 bone
    f32 pos[3]              // in that bone's space
    if weight_count != 0: f32 primary_influence
  }
  per vertex, weight_count x { u16 bone; skip 12; f32 influence }   // extra weights, second pass over all vertices
```

- Triangle strips: each packet is `u8 count` then `count` u16 indices. The first three form a triangle emitted as `(i3, i2, i1)`; each further index forms a triangle with the two before it, alternating winding, and a triangle with a repeated index is dropped. `decode_tri_strip` is the exact port; decoding stops once `triangle_count` triangles are out.
- An unrigged surface (`default_bone != 65535`) has no per-vertex bone or weight fields; every vertex belongs to `default_bone`.
- The first byte is the surface's tiling class. VERIFIED, census of the 1.1 stock models: 0 keeps every coordinate in 0..1, 1 strays past it by at most 0.0475, 2 tiles. 1.1's client reads it to decide whether the skin may go on a texture sheet (`cod11-front-end.md` 14.4.2). vcod keeps whether it is 2 (`model::Surface::tiles`).
- The 12 bytes inside each extra weight are the vertex's position in that weight's bone space. On `xmodelparts/USAirborne3`, whose bind is real, `bone.rot * pos + bone.pos` through each extra weight lands within 1e-4 (median; 0.18 worst over 732 weights) of the point through the primary bone. Influences sum to 1.0 (max deviation 3e-8). On the hands most vertices have `weight_count` 0, many 1, a few 2, so four slots suffice. The parser keeps the four largest influences per vertex, renormalized.
- Viewhands blend against a bind the file does not store. With the zeroed placeholder positions the weights of one `viewmodel_hands_new4` vertex disagree by 1.8 units at the median and 12.1 at worst (`bip01 r upperarm` against `bip01 r forearm`). Skinning against that bind drags every blended vertex toward its secondary bone's origin: broad slab sleeves reaching toward screen centre, fingers split off the hands. The per-weight positions imply the real bind: over every vertex pairing two bones, `primary.rot * primary_pos - other.rot * other_pos` (the offset between the two bones' bind positions) is constant per pair to 0.003 (standard deviation, all 1014 extra weights). `recover_viewhands_bind` places each bone that shares a vertex at the offset the mesh gives it from a neighbour; the mesh is baked and skinned against that bind, and the animation still starts from the zeroed locals. INFERRED: retail skins the hands this way, since its hands draw with narrow sleeves and whole fingers, which only a skin honouring the per-weight positions produces.
- Bake: `pos = bone.world_rot * pos + bone.world_pos`, `normal = bone.world_rot * normal`, through the vertex's primary bone.
- UVs are used raw, no v-flip: the engine's v-down convention matches the BSP pipeline. The reference importer flips for Blender's v-up; do not copy that. Gun UVs run outside 0..1 (-0.99..1.98), so sample with wrap.
- Totals: gun 5 surfaces, 1125 vertices, 1001 triangles; hands 4 surfaces, 1914 vertices, 2924 triangles. Every baked vertex lies inside the descriptor bounds within 0.5.

## 5. LOD selection

All CoDMP.exe 1.1. Each claim carries its own label.

### 5.1 Loading

- VERIFIED, the descriptor reader 0x48b020: the three LOD slots are `{f32 dist; cstr name}` pairs copied raw into a parse buffer of 0x404-byte records (name, then dist at +0x400).
- VERIFIED, the loader 0x48b290: per slot it copies the name, stores the dist at `xmodel+4 + i*0x14` and the name pointer at `+8 + i*0x14`, and increments the LOD count at `xmodel+0x64` (a short). INFERRED, off the `je 0x48b53c` on an empty name at 0x48b414: the count stops at the first empty slot. VERIFIED by a census: the stock paks have no gap (1012 descriptors).
- VERIFIED: 0x48b290 loads `xmodelparts` once, from LOD 0's name (0x48ac80 with `xmodel+8`, the string `xmodelparts/%s` in 0x48ac80's body), then `xmodelsurfs` once per present LOD (0x48aac0 into `+0xc + i*0x14`). INFERRED, off the `goto` to the free path: a LOD whose surfs fail to load fails the whole model.
- VERIFIED (asset census, `pak0`-`pak6`): 710 of the 719 coarse LODs ship no `xmodelparts` entry (`USAirborneA_LOD13`, `Blake0`, `lowpoly0`, `k98_lod_med0`), so a coarse LOD's vertex bone ids index LOD 0's bones. vcod bakes every LOD against LOD 0's bind (`model::Model::lods`).
- VERIFIED (census): 546 of 1012 descriptors have every dist 0, each with a single LOD, and always draw LOD 0; 41 of the 43 `*viewmodel*` descriptors are among them (`viewmodel_ammo` has one LOD at 5000, `vehicle_tank_t34_viewmodel` `1000 3000`). Common tables:

  | Models | Dists | Count |
  |---|---|---|
  | heads | `400 800 3000` | 134 |
  | player bodies | `800 1200 0` | 70 |
  | world weapons | `150 500 1000` | 18 |
  | `crate_misc1a` | `512 0` | 1 |

### 5.2 The per-frame inputs

- VERIFIED, `RE_RenderScene` (0x4e9cb0), at 0x4e9f6b..0x4ea02d: the view's `lodBias` is `r_lodbias->value` (cvar pointer 0x16c3750) and its `lodScale` is `tan(min(fov_x, fov_y) * pi/360) / tan(0.6981317)` times `r_lodscale->value` (0x16c37a4). The constants are the float pi/360 at 0x56904c and the double 0.6981317 (40 degrees) at 0x569190; `fov_x`/`fov_y` are the refdef's (0x16c5648, 0x16c564c). The min is an `fcomp` of the two with `test ah,0x41; jp`, picking `fov_y` only when `fov_x` is larger. The pair lands at viewParms +0x140/+0x144, which `R_RenderView` (0x4d5310) copies to `tr.viewParms` at 0x16c5350, so 0x16c5490 / 0x16c5494.
- So at `cg_fov 80` across 4:3 (64.4 tall) a table is read at 0.75 of the true distance, a scope's zoom reads it nearer still, and `r_lodscale 0` reads every model at distance `r_lodbias`.
- VERIFIED, registration (0x4b3300): `r_lodbias` "0" and `r_lodscale` "1", flags 1. Model Detail writes them (`ui/options_performance.menu`, `cod11-front-end.md`):

  | Model Detail | `r_lodscale` | `r_lodbias` |
  |---|---|---|
  | Aggressive | 4 | -200 |
  | Low | 2 | -100 |
  | Normal | 1 | 0 |
  | High | 0.5 | 0 |
  | Off | 0 | 0 |

### 5.3 The pick

- VERIFIED, 0x4ea0c0 (refEntity in `esi`): `lodDist = lodScale * |viewOrigin - ent.origin| + lodBias`, divided by the float at refEntity +0x40 when that is non-zero. `viewOrigin` is `tr.viewParms`' first vector (0x16c5350); `ent.origin` is refEntity +0x44.
- VERIFIED, 0x48bd70: walks the LODs in order and returns the first whose dist is 0 or greater than `lodDist` (`fcomp` then `test ah,0x5; jnp`, so strictly greater); past the last it returns -1. No hysteresis, no per-entity state.
- VERIFIED: 0x505260 (a single-model refEntity, `reType` 2) returns without drawing on -1. 0x50e3e0 (a DObj, `reType` 1: players, corpses, script models) computes one `lodDist` for the entity and picks per attached model with that model's own table (0x50e448..0x50e46b). VERIFIED (the instructions), 0x482330 and 0x4823e0: a part whose pick is below 0 adds no surfaces while the rest draw (5.3.2), so a distant player keeps his body (last dist 0) and loses his head past 3000 and his rifle past 1000.
- VERIFIED: these are the only callers of 0x4ea0c0 and 0x48bd70, so every xmodel draw goes through the pick. Static models (`misc_model`) reach it as refEntities: the cell walk at 0x50b4c4..0x50b50f pushes each cell's static-model records through `RE_AddRefEntityToScene` (0x4e9a00, which copies 0x9c bytes). VERIFIED: the refEntity +0x40 divisor is the static model's scale, which 0x504a20 sets to the largest `modelscale_vec` axis (0x42dea0) and leaves 0 when all three are 1 (0x504b55), and 0x504cc0 copies into the refEntity (0x504e3e, 0x504e52). The path, the other refEntities that set +0x40 and how vcod reads it: 5.3.2.
- VERIFIED, the cheats `r_highLodDist` "-1", `r_mediumLodDist` "0", `r_lowLodDist` "0", `r_lodViewDist` "0" (flags 0x200, 0x4b3300) override the pick: 5.3.1.

#### 5.3.1 The cheat overrides

- VERIFIED, registration (0x4b4128..0x4b419f): `r_highLodDist` (string 0x557a88) "-1" (0x568bb4), `r_mediumLodDist` (0x557a78), `r_lowLodDist` (0x557a68) and `r_lodViewDist` (0x557a58) "0" (0x56871c), each flags 0x200 (`CVAR_CHEAT`); pointers 0x16c3a1c, 0x16c3848, 0x16c37ac, 0x16c3998.
- VERIFIED (the instructions), `R_RenderView` (0x4d5310) each frame (0x4d5337..0x4d53ee): `r_highLodDist`'s value to 0xa9ce18 and a flag at 0xa9ce14 set when it is 0 or more, the value then raised to 0; `r_mediumLodDist` to 0xa9ce2c and `r_lowLodDist` to 0xa9ce40, each raised to 0; `r_lodViewDist` to 0xa9ce10, 0 when it is 0 or less. 0xa9ce18, 0xa9ce2c and 0xa9ce40 are 0x14 apart, the stride of a model's LOD records.
- VERIFIED (the instructions), 0x48bd70: with the flag set it walks that table instead of the model's (`xmodel+4`), still for the model's own LOD count (`xmodel+0x64`, at most three, 5.1); a non-zero 0xa9ce10 replaces the `lodDist` it was passed. The walk is the same: the first entry that is 0 or above the distance.
- So `r_highLodDist` 100 draws every model's LOD 0 to 100 and its LOD 1 beyond (medium's 0 never runs out), and a one-LOD model past 100 is not drawn; `r_lodViewDist` reads every table at its own distance, wherever the model is.

vcod: `model::LodForce` holds the four values as 0x4d5310 stores them and `LodView::pick` is 0x48bd70 with them; the renderer applies it to entities and static models on CoD1 (`Renderer::lod_force`). The viewmodel pass still draws LOD 0, where retail's DObj pick would take the forced table too.

#### 5.3.2 The refEntity scale and a part's own drop

All CoDMP.exe 1.1 unless a line names CoDUOMP.exe or the cgame (`cgame_mp_x86.dll`, image base `0x30000000`). Each claim carries its own label.

**The keys.**

- VERIFIED (the instructions), the static-model pass 0x4dbae0 (strings `modelscale_vec` 0x564c2c, `modelscale` 0x564c20, `%f %f %f` 0x564c44, default `1 1 1` 0x54d30c): it looks `modelscale_vec` up and reads it with 0x5261bc and the `%f %f %f` format (0x4dbc01..0x4dbc39). Only when that key is absent (`edi` cleared at 0x4dbc18, tested at 0x4dbc3c) does it look `modelscale` up and store one value in all three axes (0x4dbc40..0x4dbc6b): 0x526353's result, or 1.0 (0x568e60) without the key. Nothing tests the value for 0. So `modelscale_vec` wins whatever the key order, and `modelscale "0"` is a scale of 0.
- INFERRED: 0x526353 is the CRT's `atof`. VERIFIED (the instructions) its shape: it skips blanks through 0x525c59 (0x52635f..0x52636c), calls 0x52b460 and 0x52b5ec, and returns the double at +0x10 of the result (0x526382). So a value reads as its longest leading number.
- VERIFIED (the instructions), CoDUOMP.exe 0x50cc05..0x50cc6f: the same shape, with `modelscale_vec` 0x595fc4, `modelscale` 0x595fb8, `%f %f %f` 0x58e6a8, the `atof`-shaped 0x56d8d7 (its blank skip at 0x56d8e3..0x56d8f0) and 1.0 at 0x5b9b38.
- VERIFIED (census, the `.bsp` entity strings of 1.1's `main/` and UO's `uo/` paks): 42278 `modelscale` and 12458 `modelscale_vec` values. None is 0 or negative. Four maps hold values that are not plain numbers: mp_uo_stanjel's 11 `grasstuft2` tufts `"1.25'"` (no `modelscale_vec`), pathfinder's `"2'"` and `"1.3'"`, truckride's six `"1..5"` and kursk's `"1/5"`. `atof` reads them as 1.25, 2, 1.3, 1 and 1. `grasstuft2` has LODs to 1300 and 2300, so on mp_uo_stanjel a tuft draws at 1.25 times its size and to 2875 instead of 2300.

**The static model's refEntity.**

- VERIFIED (the instructions), 0x504a20 (called at 0x4dbcba; strings `Model '%s' is not an xmodel` 0x546444, `xmodel` 0x56408c): it allocates a 0xa0-byte record (0x504a8c..0x504a91) and stores the origin at +0x40 (0x504b31..0x504b45) and the axis from the angles at +0x4c (0x430640). It clears the scale at +0x70 (0x504b55). When any of the three scale values is not the bits of 1.0f (0x3f800000, 0x504b5c..0x504b6f), it multiplies axis row `i` by value `i` (0x504b71..0x504bbc) and stores 0x42dea0's result at +0x70 (0x504bbf..0x504bc4). The record links into the list at 0x14072ec through +0x9c (0x504c7b..0x504c87).
- VERIFIED (the instructions), 0x42dea0: the largest of three floats, two `fcomp` / `test ah,0x1` picks (0x42dea1..0x42dedc). A tie keeps the earlier value.
- VERIFIED (the instructions), 0x504cc0, run for each record on 0x14072ec (0x5051da..0x505201): it allocates the static model (0x504dc4) and zeroes its first 0x27 dwords, the 0x9c-byte refEntity (0x504dce..0x504dd5). It copies the record's origin to refEntity +0x44 (0x504df6..0x504e05), its axis to +0x1c..+0x3c (0x504e08..0x504e3b) and its +0x70 scale to +0x40 (0x504e3e, 0x504e52). `reType` is 2 when the record holds the +0x80 pointer that 0x504930 fills (0x504c5e..0x504c75, read at 0x504cc9..0x504cfa). Otherwise it is 1, with a DObj built (0x504cff..0x504db7). The frame stamp at +0xb4 starts at 0 (0x505049).
- VERIFIED (the instructions): the cell walk (0x50b4f0..0x50b50f) stamps +0xb4 and passes the object to 0x4e9a00, which copies its first 0x9c bytes into the scene (0x27 dwords, `rep movs` at 0x4e9ab1..0x4e9ab6). 0x4ea0c0 then compares +0x40 with 0.0 (0x568e64) and skips the divide only when they are equal (`test ah,0x44; jnp`, 0x4ea12b..0x4ea142). So any non-zero scale divides, a negative one included.
- So `lodDist` is undivided at `1 1 1`, read at half the distance at `modelscale 2`, at twice the distance at `0.5`, and at `modelscale_vec "1 1 0.5"` divided by 1. INFERRED: `modelscale "0"` zeroes every axis row and leaves the divisor 0, so the model collapses to its origin and nothing shows.

**The other refEntities.**

- VERIFIED (the instructions): the cgame's `trap_R_AddRefEntityToScene` is syscall 61 (`push 0x3d`). The engine's syscall switch (0x401e22, table 0x4041f0) sends case 61 to 0x402d58, which calls `[0x14328a0]`. That is slot +0x40 of the refexport copy at 0x1432860 (copied from 0xca26c8 at 0x411aac..0x411ac5), and 0x4b4b46 stores 0x4e9a00 there.
- INFERRED, from a scan of the `esp`-relative stores in each cgame function that clears a refEntity (0x27 dwords) and sends it through syscall 61 (clears at 0x3001abb1, 0x3001ae7c, 0x3001b34b, 0x3001b4d1, 0x3001b620, 0x3001b789, 0x3001b89e, 0x3001b965, 0x3002744b, 0x3002827f, 0x3002847a, 0x30036d81): only the item model writes +0x40. A store through another register would escape the scan.
- VERIFIED (the instructions), the item model (0x3001ae7c..0x3001aef8, strings `Bad item index %i on entity` 0x30064de8, `No XModel loaded for item index %i (%s)` 0x30064dc0): it stores 1.0 at +0x40 (0x3001aea6) when the item record's +0x20 is 1. A divide by 1 changes nothing. INFERRED: local entities (refEntity at +0x50, sent at 0x300200b1 and 0x30020196) keep 0. A scan for writes to +0x90 found none on them.
- VERIFIED (the strings): the 1.1d game module (`game.mp.i386.so`) has no scale key or builtin beyond pmove's and the weapon sway scales. INFERRED: no script sets an entity's model scale in 1.1.
- VERIFIED (the instructions), the effects' `Emitter` model (`efx-grammar.md` R9, `useModel`): `CEmitter::Update` (0x48f9e0) scales the model's axis rows by the instance's size at +0xb8 (0x48fb30..0x48fb6f). It then stores that size in refEntity +0x40, with the refEntity at instance +0x3c (0x48fb71..0x48fb7b, and again at 0x48fcc3..0x48fccd). The refEntity goes to the scene at 0x48f9cf. So a debris model reads its table at `lodDist / size`, and undivided when the size is 0.
- VERIFIED (census of 1.1's and UO's `.efx` files): five effects carry a debris model with more than one LOD or a non-zero last distance: `fx/test/barrelblast.efx` (`barrel_black2`), UO's `fx/map_trenches/sand_bagsa.efx` (`mg42_nobipod`, one LOD at 1000), `lofx/test.efx` (`mp_crate_misc1`, `mp_crate_misc1_stalingrad`) and `lofx/vehicle/headlight_willyjeep.efx` (`v_us_lnd_willysjeep_d`). Each has a size of 0: no `size` block, or one with no non-zero `start` or `end` (efx-grammar.md R7). Every other debris model has one LOD at 0.

**A part past its last LOD.**

- VERIFIED (the instructions), 0x50e3e0: refEntity +0x90 is the DObj. Its model count is the byte at DObj +0x16 and its models are at +0x18. One `lodDist` from 0x4ea0c0 (0x50e448) goes to 0x48bd70 once per model, and the picks fill a stack array (0x50e460..0x50e47a).
- VERIFIED (the instructions), 0x482330 (called at 0x50e484): it counts the surfaces. It walks the parts from last to first, and a part whose pick is below 0 (`jl 0x482360` at 0x482345) adds nothing while the others add their LOD's count. 0x4823e0 (called at 0x50e4e7) fills the surfaces under the same test (`jl 0x4825b8` at 0x482429), which goes on to the next part. Nothing else in 0x50e3e0 tests the picks. So a part drops alone and the rest of the DObj draws. A DObj whose parts all drop draws no surfaces.

**vcod.**

- `props::placements` reads `modelscale` with `text::atof`, so mp_uo_stanjel's tufts are at 1.25. `PropLod::scale` is 0 at `1 1 1`, else the largest axis. A scale of 0 stays 0 (5.3.2.1). `uo_scaled_prop_reads_its_lod_table_at_its_scale` (`renderer/pipeline_check.rs`) proves the divide on the live pick.
- `pick_dynamic_lods` divides by `DynamicModelInstance::lod_scale`, the refEntity's +0x40. Every entity's is 0, as the cgame leaves +0x40, and each part drops alone, as 0x482330 does.
- An `Emitter` debris model carries its size as its `lod_scale` (`FxModel::lod_scale`, CoD1 only; CoD2's and CoD4's are 0, their divisor unread), so it reads its table at `lodDist / size` as retail does. `cod1_debris_model_reads_its_lod_table_at_its_size` (`renderer/pipeline_check.rs`) proves it on the live pick. Stock data shows no change: every multi-LOD debris model's size is 0.

##### 5.3.2.1 A scale of 0

All CoDMP.exe 1.1 unless a line names `cod_lnxded` (1.1d). Each claim carries its own label.

- VERIFIED (the instructions), the draw: neither key's read tests for 0 (0x4dbc01..0x4dbc6b, "The keys" above). 0x504a20 compares the three values with the bits of 1.0f (0x504b5c..0x504b6f), so a 0 takes the multiply: each axis row times its value (0x504b71..0x504bbc), and +0x70 gets 0x42dea0's largest axis, 0 when all three are 0 (0x504bbf..0x504bc4). 0x4ea0c0 then skips the divide (0x4ea12b..0x4ea142).
- INFERRED: at `modelscale "0"` every vertex lands on the origin and every triangle has no area, so nothing shows. With one axis at 0 (`modelscale_vec "1 1 0"`) the model flattens onto the plane of the other two rows and draws as a sheet, its LOD read at the largest axis.
- VERIFIED (the instructions), the clip: the server's `misc_model` pass compares each key with `strcasecmp` in entity-string order. `modelscale_vec` (0x80cd1d9) goes through `sscanf` with `%f %f %f` (0x80cd1c9, 0x8051883..0x80518bb), `modelscale` (0x80cd1e8) through `__strtod_internal` into all three axes (0x80518c3..0x80518fa). Neither tests for 0, and both write the same three floats, so the later key wins. It calls the loader 0x8051420 per placement (0x8051950).
- VERIFIED (the instructions and the strings), `cod_lnxded` 0x8051420, before anything else: an empty or missing name (`ebx`, 0x8051432..0x8051439) calls `Com_Error` (0x806b93c) with code 1 and `Invalid static model name` (0x80cd0e0). Then it compares each scale axis with 0.0 (`fldz`, `fucompp`, `and ah,0x44; xor ah,0x40; jne`), x at 0x805144d..0x805145e, y at 0x8051473..0x8051485, z at 0x805149a..0x80514ac, and on a match calls `Com_Error` with code 1, `Static model [%s] has x scale of 0.0` (0x80cd100), `y` (0x80cd140) or `z` (0x80cd180) and the name (0x8051460..0x80514be). Each string starts with a 0x15 byte, so the text sits one byte past the pushed address. An earlier read of this loader searched for the text's own address and missed the test. A NaN axis is unordered, which leaves `ah` 0x04 after the `xor`: no error.
- VERIFIED (the instructions), the pass: it copies the `model` value into a 64-byte buffer at `ebp-0x40` and passes `ebp-0x39` as the name (0x805193f), seven bytes in, so the name past `xmodel/` without a test of the prefix. It calls the loader only for a block whose `classname` is `misc_model` (`ebp-0xf0`, set at 0x80517e9, tested at 0x805191e), one block at a time in entity order, so the first zero axis of the first such block is the error.
- VERIFIED (the instructions and the strings): the pass (0x80515d4) is the last call of the function at 0x804b3c0 (call at 0x804b79b), which holds `CM_LoadMap( %s, %i )` (0x80cca7e) and `CM_LoadMap: NULL name` (0x80cca44). VERIFIED (the strings), 0x806b93c is `Com_Error`: it holds `recursive error after: %s` (0x80cf3e3) and `com_errorMessage` (0x80cf3d2). INFERRED: code 1 is `ERR_DROP`; cod11-movers.md 18 reads that path on this server (the `ERROR:` banner, `SV_Shutdown` with no final message, the process idle).
- VERIFIED (the instructions and the strings), the 1.5b (`cod_lnxded`, md5 `d3ac406b33acf2c9278a813d5f011b46`) and UO 1.51b (`coduo_lnxded`, md5 `ab76f7d54388fc1ef0823b328f6fb4ec`) servers make the same three tests in the same order (`fucompp`, `sahf`, `jp` / `je`), with the same strings each one byte past a 0x15:

  | | 1.1d | 1.5b | UO 1.51b |
  |---|---|---|---|
  | loader | 0x8051420 | 0x80537ea | 0x8053692 |
  | name test | 0x8051432..0x805144a | 0x80537f1..0x805380e | 0x8053699..0x80536d7 |
  | axis tests | 0x805144d..0x80514be | 0x8053813..0x80538a1 | 0x80536dc..0x805376a |
  | x, y, z strings | 0x80cd100, 0x80cd140, 0x80cd180 | 0x80d6f00, 0x80d6f40, 0x80d6f80 | 0x80dc720, 0x80dc760, 0x80dc7a0 |
  | `Com_Error` | 0x806b93c | 0x806fe74 | 0x80704ac |
  | pass, its call | 0x80515d4, 0x804b79b | 0x8053a56, 0x804b6ef | 0x805391f, 0x804b76f |
  | `CM_LoadMap` | 0x804b3c0 | 0x804b3a9 | 0x804b429 |

  1.5b's and UO's `Com_Error` hold `recursive error after: %s` (0x80d9203, 0x80deae3); their `CM_LoadMap` holds `CM_LoadMap( %s, %i )` (0x80d68f8, 0x80dc0f8). UO's name error adds the origin (`Invalid static model name @ %f %f %f`, 0x80dc6e0). Both passes hand the loader `ebp-0x58+7` (1.5b 0x8053e96..0x8053e99, UO 0x8053d5f..0x8053d62).
- So every CoD1 engine, the Windows clients (5.3.2.2) and the three dedicated servers, drops the map load on a `misc_model` with a clip scale axis at 0.
- VERIFIED (the instructions), `cod_lnxded` 0x8051420, past the tests: it multiplies the angles' axis rows by the three values (0x80514f6..0x8051557) and inverts the matrix with 0x8063f38 (call at 0x805155c), a cofactor inverse whose one divide, `1 / det` (`fld1` .. `fdivp`, 0x8063f84..0x8063f8a), has no zero test. It then boxes each surface's stored bounds through the scaled axis (0x80c241c at 0x805156d) and links the model when its contents allow (0x80c2b48, 0x80594c4). INFERRED: past the tests the determinant is the rotation's 1 times the product of three non-zero axes, so it is 0 only when that product underflows.
- VERIFIED (census, the `.bsp` entity strings of 1.1's `main/` and UO's `uo/` paks, and of CoD2 1.3's `main/` iwds): no `modelscale` or `modelscale_vec` value is 0 or negative.

vcod:

- `props::placements` keeps a 0 (`finite_or_one` turns only a non-finite parse into 1). CoD2 shares the parse; its retail reads are not checked.
- `props::build` bakes nothing for a placement whose three axes are 0: no vertex, no range, a zero box and an empty LOD table. Its `PropLod::scale` is 0, as retail's +0x70.
- `bake` turns normals through the scale's cofactors when an axis is 0, which keeps a flattened prop's face normal; a normal in the plane comes out zero, never NaN. With every axis non-zero it divides as before.
- The CoD1 server and client refuse the map. `props::static_model_error` runs the pass of 5.3.2.3 and returns the first zero axis of a tested block's clip scale, in entity order, as the engines' text without the 0x15. Retail's server drops its level at step 15 and idles; `Server::spawn_server` tests it ahead of the teardown and keeps the level (`LoadFailure::KeptLevel`), on purpose (cod11-map-cycle.md 5.4.1). At start-up the server ends with the error instead, as it does on a missing map. The client's drop: 5.3.2.3. `a_zero_clip_scale_axis_names_the_first_placement` (`props.rs`) and `a_zero_scale_static_model_refuses_the_map` (`server/map_cycle.rs`, an mp_brecourt with one more `misc_model`) hold it.
- `Placed::static_models` leaves out a placement whose scaled axis has a zero determinant, which only the offline viewer and the tools still load: a locational trace clips nothing there. `area_bounds` keeps the collapsed box. Nothing outside `props.rs` reads `Placement::scale`: the server's world, which the bots and nav trace, takes the props through `static_models` and `area_bounds` alone, and only a locational trace meets a static model (cod11-combat.md 2.7.2). `a_zero_scale_prop_draws_and_clips_nothing` and `a_flattened_prop_bakes_its_face_normal` (`props.rs`) hold it.
- The clip map's later-key rule and the 1.5 and UO engines' reads: 5.3.2.2.

##### 5.3.2.2 The clip map's scale key order

The Windows engines' clip map pass, read in CoDMP.exe 1.1, CoDMP.exe 1.5 (md5 in cod15-protocol-diff.md 1) and CoDUOMP.exe 1.51 (coduo-diff.md 1). The dedicated servers' are in 5.3.2.1. Each claim carries its own label.

| | CoDMP.exe 1.1 | CoDMP.exe 1.5 | CoDUOMP.exe 1.51 |
|---|---|---|---|
| pass | 0x41f950 (call 0x419ec1) | 0x421850 (call 0x41bdb7) | 0x4232f0 (call 0x41d3b6) |
| scale seeded 1.0 | 0x41fb81..0x41fb91 | 0x421a81..0x421a91 | 0x423521..0x423531 |
| `modelscale_vec` | 0x564c2c, 0x41fd37..0x41fd6d | 0x5a3fbc, 0x421c33..0x421c6d | 0x595fc4, 0x4236d3..0x42370d |
| `modelscale` | 0x564c20, 0x41fd72..0x41fda5 | 0x5a3fb0, 0x421c72..0x421ca5 | 0x595fb8, 0x423712..0x423745 |
| `%f %f %f` | 0x564c44 | 0x5a7ff4 | 0x58e6a8 |
| loader | 0x41f780 (call 0x41fdd1) | 0x421680 (call 0x421cd1) | 0x423100 (call 0x423771) |
| `Com_Error` | 0x435ad0 | 0x437f70 | 0x43a020 |

- VERIFIED (the instructions), all three: the pass walks a `misc_model` block's pairs in their order. On `{` it seeds the three scale floats with 1.0f (0x3f800000) and loops a key and a value per turn until `}` (1.5: 0x421aa0..0x421ae5). Each key goes through one string compare per name (`classname`, `model`, `origin`, `angles`, `modelscale_vec`, `modelscale`), and each arm jumps back to the loop head. `modelscale_vec` reads the value with `sscanf` and `%f %f %f` into the three floats; `modelscale` reads it with the `atof`-shaped call (1.1 0x526353, 1.5 0x55ece4, UO 0x56d8d7) and stores the one result into the same three (`fst`, `fst`, `fstp`). At `}` a block whose classname matched passes the three floats to the loader (1.5: 0x421caa..0x421cd1). So the later of the two keys wins, as in `cod_lnxded` 1.1d (5.3.2.1), and the three versions agree.
- VERIFIED (the instructions): the loader multiplies the angles' axis rows by the three values (1.5: 0x42177c..0x4217dc), calls 0x4311a0 on the scaled axis and boxes the model's bounds through it (0x491970 at 0x4217f3), then links it when the model's +0x48 is non-zero (0x428f40 at 0x421842). INFERRED: 0x4311a0 is the inverse, matching `cod_lnxded` 0x8063f38's place in 0x8051420.
- VERIFIED (the instructions and the strings): before that, each loader compares each axis with 0.0 (`fcomp` or `fucompp`, `test ah,0x44; jp`) and calls `Com_Error` with code 1 on a match, with `Static model [%s] has x scale of 0.0` (1.1 0x564cb8, 1.5 0x5a403c, UO 0x59604c), `y` and `z` beside it (1.5: 0x4216a5..0x421705; 1.1: 0x41f7a0..0x41f805; UO: 0x423140..0x4231ab). INFERRED: code 1 is `ERR_DROP` (cod11-front-end.md 1107), so on these engines a `misc_model` with an axis at 0 drops the map load rather than loading a NaN inverse. The three dedicated servers make the same test (5.3.2.1).
- INFERRED: the function holding 1.5's call 0x41bdb7 loads the map's lumps first (calls 0x41bd08..0x41bdb2), so the pass is the clip map load, which a listen server's game and its client's prediction both trace against. It is not the draw pass, which reads the keys again: 0x4dbae0 (1.1) and 0x50cc05 (UO) in 5.3.2, and VERIFIED (the instructions), 1.5's 0x5007a0, which reads `modelscale` (0x500900..0x50092b) only when `modelscale_vec` is absent (`edi` cleared at 0x5008d8, tested at 0x5008fc). So on all three the draw lets `modelscale_vec` win and the clip takes the later key.
- VERIFIED (the instructions): the 1.5b and UO dedicated servers take the later key too. Their `modelscale_vec` arms `sscanf` into `ebp-0x108`, `-0x104` and `-0x100` (1.5b 0x8053de3..0x8053e18, UO 0x8053cac..0x8053ce1), their `modelscale` arms store `atof`'s result into the same three (1.5b 0x8053e49..0x8053e60, UO 0x8053d12..0x8053d29), and each arm jumps back to the loop head (1.5b 0x8053c31, UO 0x8053afa).
- VERIFIED (census, MP maps, 5.3.2.1): no 1.1 map has a placement with both keys; 68 on 1.5's `main/` (bonneville) and UO's `uo/` do, 66 with different values, 33 of those with `modelscale` last (mp_foy 12, mp_ponyri 6, bonneville 7, mp_rhinevalley 4, mp_kursk 2, mp_italy 1, mp_uo_stanjel 1).

vcod:

- `Placement::scale` is the draw's, `modelscale_vec` first. The clip takes its scale from `props::clip_blocks`, the pass of 5.3.2.3, which walks the block's pairs in order, keys matched without case, and keeps the later. `Placed::static_models` and `Placed::area_bounds` read that one, so on the 33 placements the bots' traces and the server's locational traces meet the model at the engine's size while the client draws it at its own. `a_prop_clips_at_its_later_scale_key` (`props.rs`) holds it.
- The server and the client fail the map load on a zero axis (5.3.2.1, 5.3.2.3). No stock map has one.

##### 5.3.2.3 The clip pass's blocks and the model name

Which blocks the clip map's `misc_model` pass hands its loader, and the name it gives it. `cod_lnxded` 1.1d unless a line names another engine; the six passes and loaders are in the tables of 5.3.2.1 and 5.3.2.2. Each claim carries its own label.

| | block start (`{` test, buffer clear) | key token empty or `}` | value token empty | name passed |
|---|---|---|---|---|
| 1.1d | 0x805196b, 0x805175e | 0x805190f..0x8051918 | 0x805179f..0x80517a2 | `ebp-0x39`, 0x805193f |
| 1.5b | 0x8053bd5, 0x8053bde | 0x8053c42..0x8053c51 | 0x8053c7d..0x8053c82 | `ebp-0x58+7`, 0x8053e96..0x8053e99 |
| UO 1.51b | 0x8053a9e, 0x8053aa7 | 0x8053b0b..0x8053b1a | 0x8053b46..0x8053b4b | `ebp-0x58+7`, 0x8053d5f..0x8053d62 |
| CoDMP.exe 1.1 | 0x41fb42, 0x41fb4a | 0x41fbda..0x41fbe5 | 0x41fc35..0x41fc37 | `esp+0xb4+7`, 0x41fdca |
| CoDMP.exe 1.5 | 0x421a42, 0x421a4a | 0x421ada..0x421ae5 | 0x421b35..0x421b37 | `esp+0xb8+7`, 0x421cca |
| CoDUOMP.exe 1.51 | 0x4234e2, 0x4234ea | 0x42357a..0x423585 | 0x4235d5..0x4235d7 | `esp+0xb4+7`, 0x42376a |

**The blocks.**

- VERIFIED (the instructions), all six: the pass reads a token and runs a block only while it is `{`; any other token returns. A block starts with its flag clear, origin and angles at 0 and the scale at 1.0 (0x8051720..0x8051778). It then reads a key and a value per turn. An empty key, `}` or an empty value goes straight to the block's end, where a set flag calls the loader (0x805191e..0x8051950), and the pass reads its next token there.
- VERIFIED (the instructions): the flag is set by a pair whose key is `classname` (0x80cd1a7) and whose value is `misc_model` (0x80cd1b1), both through `strcasecmp` (0x80517be..0x80517e9; UO 0x8053b76..0x8053b9d). Another `classname` pair leaves it as it was. The other arms are `model`, `origin`, `angles`, `modelscale_vec` and `modelscale` (1.1d 0x80517fb..0x80518fa, UO 0x8053bac..0x8053d2f): no arm reads `angle`, so a block with that key alone clips at yaw 0. One stock block has it, on the single-player chateau. INFERRED: the Windows passes' 0x53549f (1.1), 0x56efbe (1.5) and 0x57e52f (UO) are `stricmp`.
- VERIFIED (the instructions): UO's tokenizer (`cod_lnxded` 0x8085836, wrapped by 0x8085e0b) returns an empty token for `""` (0x80859d5..0x8085a39), and so does CoDUOMP.exe's (0x44eab3..0x44eaed, ending at 0x44ed12). INFERRED: the 1.1 and 1.5 tokenizers do too, as Q3's `COM_ParseExt` does.
- So a pair with an empty key or value ends its block, which is still tested on the keys read so far, and the next token is the following key, not `{`: the pass ends there. No later block reaches the loader.
- VERIFIED (census, the `.bsp` entity strings of 1.1's `main/`, 1.5's `main/` and UO's `uo/` paks): of the MP maps, only UO's mp_foy holds an empty value, `"model" ""` on two `script_model` blocks (1123 and 1125, counting worldspawn as 0). It has 1404 `misc_model` blocks, 1090 before block 1123 and 314 after it. Of the single-player maps only UO's sicily1 does, at block 2075: 1004 of its 1617 `misc_model` blocks come before it.

**Measured on mp_foy.** VERIFIED, live (retail UO 1.51b, 2026-12-27, `client-probes/probe_miscmodel`, fixture `crates/server/tests/fixtures/miscmodel/mp_foy-miscmodel.txt`): a `bulletTrace` straight down through the middle of six props ahead of block 1123 stops on each prop, and through six props past it stops on the floor or terrain below, at the fraction the world alone gives. A second trace beside each prop meets the same ground. The last column is where vcod's clip of the prop stops the same trace. So mp_foy's clip map holds the first 1090 `misc_model`s only: 710 with collision, and the 213 past the block clip nothing.

| ahead of 1123 | stops at | past it | stops at | the prop's clip |
|---|---|---|---|---|
| 1119 `mp_chair_office` | 0.202815 | 2079 `mp_walltable1` | 0.229904 | 0.091897 |
| 695 `mp_tree_winter_pine` | 0.449192 | 1148 `tree_winter_pine` | 0.682354 | 0.449892 |
| 807 `mp_vehicle_tank_panzeriv_d` | 0.104588 | 1264 `mp_german_field_radio` | 0.163494 | 0.099785 |
| 667 `mp_barrel_black2snowy` | 0.095189 | 1390 `mp_couch` | 0.255463 | 0.158819 |
| 990 `mp_toilet` | 0.169378 | 1375 `mp_crate_misc1` | 0.199899 | 0.096433 |
| 109 `o_us_nat_haystack` | 0.063552 | 1211 `o_us_nat_haystack` | 0.428795 | 0.067538 |

VERIFIED, live (the same server, a `--probe-uo-weapon direct` client with a sighted kar98k, the impact events it was sent): a real round agrees with the script trace. It stops on the `mp_fullbed` of block 160 and the Kübelwagen of block 8, and goes through the `mp_couch` of block 1126, the `mp_bed_bunk` of 1231 and the `mp_fullbed` of 1263 into the wall or floor behind.

**CoD2 1.3 reads on.** VERIFIED (the instructions), `cod2_lnxded`: its pass (0x80585fe) compares the same six keys through `strcasecmp`, but where the CoD1 passes test the token's first byte it tests the parse pointer for 0 (0x8058838..0x805883c, 0x8058871..0x8058877), which the tokenizer clears only at the end of the string (0x80b6841..0x80b6844, 0x80b68b0..0x80b68b9). So an empty key or value ends nothing. A set flag calls the loader (0x80584f0) only for a `model` value that starts with `xmodel/` (0x80c5dfc: `strncasecmp` over six bytes, then `/`; calls at 0x805874e and 0x8058a73). The loader makes the name and axis tests of 5.3.2.1 (0x80584f6..0x805858e) with 1.1's texts, each a 0x15 ahead and a line break behind (0x8140120, 0x8140140, 0x8140180, 0x81401c0). VERIFIED (census, CoD2 1.3's `main/` iwds): mp_harbor holds an empty value in block 0, ahead of all its 613 `misc_model`s, and so do the single-player 88ridge, duhoc_assault, duhoc_defend and elalamein further on.

**The name.**

- VERIFIED (the instructions): the `model` arm (0x80cd1bc) runs for a block of any classname and copies the value with `strcpy` into the 64-byte buffer at `ebp-0x40` (0x80517f8..0x8051815). The pass writes that buffer nowhere else; the block start clears its first byte only (0x805175e). It sits in the pass's own frame (`sub esp,0x10c`, 0x80515d7), above every callee's, so it keeps its bytes from block to block.
- So the name is the value past its seventh byte, whatever those bytes are: no test of the `xmodel/` prefix. A value of seven bytes leaves an empty name. A shorter value, or a block with no `model` pair, leaves bytes 7 on as an earlier block's value wrote them: a spawn point's `xmodel/airborne` or a brush entity's `*1` (which leaves the bytes past its terminator) alike.
- INFERRED: before the first `model` pair the buffer holds what `CM_LoadMap`'s earlier calls left on the stack, so a block that reads it then names something no binary fixes.
- VERIFIED (census, the same paks): every `misc_model` block has a `model` value of more than seven bytes. 41 of UO's spell it `xmodel\` (kursk, ponyri); the pass cuts them the same way.

**The order.**

- VERIFIED (the instructions), 0x8051420: the name test (`Invalid static model name`, 0x80cd0e0), then the x, y and z axes (5.3.2.1), then the model load 0x80c13f8 (call at 0x80514ce). CoDMP.exe 1.1 0x41f780 has the same order: the name (0x41f78b..0x41f79b, string 0x564ce0), the axes (0x41f7a9..0x41f805), the load 0x48b290 (0x41f816). VERIFIED (the instructions and the strings): UO's name text adds the block's origin, `Invalid static model name @ %f %f %f` (CoDUOMP.exe 0x596074), its three floats pushed as doubles off the loader's second argument (0x423115..0x42312c), which the pass fills from the `origin` arm's `sscanf` (0x42366b..0x423687, call 0x423752..0x423771).
- INFERRED: `Com_Error` with code 1 does not return (cod11-movers.md 18), so the first failure is the only text.

**A model the search path lacks.**

- VERIFIED (the instructions and the strings), 0x80c13f8: it looks `xmodel/<name>` up through 0x8061558 (`xmodel` 0x80db8b8). When that returns 0 (0x80c1423) and the word at 0x80e6448 is 0, it prints `ERROR: Cannot precache 'xmodel/%s'` (0x80db920) and returns the default model (0x80c1440..0x80c146d); when the word is set, it calls `Com_Error` with code 1 and `Cannot precache 'xmodel/%s'.` (0x80db8c0). A found entry with no model yet is read as `xmodel/%s` (0x80db943); a failed read is `Com_Error` code 1 with `Cannot find 'xmodel/%s'.` (0x80db94d, 0x80c14a3..0x80c14ba).
- VERIFIED (the instructions and the strings): 0x80e6448 is `cl_xmodelcheck`'s integer, registered with default `0` and flags 0x21 (0x808a232..0x808a247, string 0x80d5462, stored by 0x80c2560). CoDMP.exe 1.1 0x48b290 makes the same two branches (0x48b2c6..0x48b314, `Cannot find` at 0x48b346..0x48b35a) on 0x572d68, which it fills from `cl_xmodelcheck` (string 0x566d10, default 0x56871c `0`, at 0x4115d0..0x4115e4 and 0x458774..0x458793).
- INFERRED: 0x8061558 finds a file on the search path by its directory and name (it formats `%s/%s%s`, 0x80cddd1, and walks pak hash tables), so with `cl_xmodelcheck` at its default a model outside `xmodel/`, or a misspelt one, loads the default model and the map loads.
- VERIFIED (the instructions): the default model is `DEFAULT` (0x80db600), built by 0x80c07e4 (UO 0x80c2646) over a zeroed block at 0x8318084 (UO 0x8456824) whose collision surface count at `+0x44` no instruction writes. The box 0x80c241c returns 0 on a count of 0 (0x80c242e..0x80c2434; UO 0x80c4cb2 at 0x80c4cc4), and the loader then skips the link (0x8051575..0x8051577; UO 0x8053882..0x8053886). So a model the search path lacks clips nothing.

vcod:

- `props::clip_blocks` is the pass, for every reader: each block that the pairs reach, the `classname` matched without case, the name past byte 7 of a buffer kept across blocks, the origin, angles and later scale, and on CoD1 an empty key or value ending the pass. `static_model_error` returns the engines' text without the 0x15 for the first block with no name or a zero axis, over the game's own pass, with UO's origin when the caller says UO. The buffer starts empty, so a tested block before any `model` pair is an empty name. `the_clip_pass_tests_every_misc_model_block_it_reaches` (`props.rs`) holds it. No stock map of 1.1's, 1.5's or UO's paks returns a text (an ad hoc run over the installs, 2026-12-12).
- `Placed::static_models` and `Placed::area_bounds` clip those blocks: a locational trace and the area tree hold 710 of mp_foy's props, on the server and in the client's world. The client still draws every prop (`props::placements`). The draw pass matches the classname without case too: VERIFIED (the instructions), CoDMP.exe 1.1 0x4dc614..0x4dc624 calls 0x53549f with `misc_model` (0x564c50) and hands a match to 0x4dbae0; INFERRED, `stricmp` by its other uses. So a `Misc_Model` block draws and clips. VERIFIED (census of every map of the stock 1.1, 1.5, UO and CoD2 paks, 2026-12-28): none spells it another way. `a_static_model_clips_surface_by_surface_on_uo` (`miscmodel_ab.rs`) replays the measurement.
- The server tests it at step 15 and at start-up (5.3.2.1). The client's `load_map` tests it after the bsp read, where `CM_LoadMap` runs, and fails the load with the text behind a 0x15; the frame hands the error to `disconnect`, which localizes it as `Com_Error` does and shows it in the error popup, as a map no pak holds does. `a_bad_static_model_drops_with_the_engines_text` (`lib.rs`) holds it.
- The CoD2 server tests it where it reads a map (`Cod2Level::map_parts`), ahead of the running level's end: `map` keeps the level and names the model, `map_rotate` goes on to the next, and a start ends with the text, as on a missing map. `a_cod2_map_that_does_not_load_keeps_the_level` (`cod2/tests.rs`, an mp_toujane with one more `misc_model`) holds it. None of CoD2 1.3's 62 stock maps is refused (an ad hoc run over the iwds). The CoD2 client does not test it, and whether `CoD2MP_s.exe` does is not read.
- The offline viewer logs the text as a warning and loads the map: it has no server or session to drop, and it is the tool for looking at a broken map.
- A model that fails to load clips nothing and draws nothing.

##### 5.3.2.4 Props without collision that hide a man

The census: every `misc_model` of the stock MP maps whose model has no collision surface, the triangles of its first LOD and the alpha of their skins, seen level from 8 sides in cells of 4 units. The number is the longest stretch over which the drawn texels cover 95% of a standing man (32 x 72 units), his feet at most 40 units over the model's foot, from the model's broadest side at its own size. The rows, each VERIFIED (the census):

| Game | Hedge walls | Units | Placed | The widest bush | Units |
|---|---|---|---|---|---|
| CoD1 1.1 | `brush_hedgrowwall1` | 148 | 236 | `fullspikeyshrub` | 68 |
| UO 1.51 | the same, `MP_brush_hedgrowwall1`, `trenches_hedgrowwall1` | 148 to 156 | 1542 | the `fullspikeyshrub` family | 68 |
| CoD2 1.3 | `caen_hedge_wall_1`, `_2`, `_3`, `caen_hedge_wall_group_1` | 128 to 760 | 454 | `brush_egypt_desert_1` | 52 |
| CoD4 1.7 | `foliage_hedge_wall_1`, `_2`, `_3`, `foliage_hedge_wall_group_1` | 130 to 758 | 273 | `jeepride_shrubgroup_01` | 58 |

- VERIFIED (the census): no grass model covers 95% of him anywhere.
- VERIFIED (the census): past 100 units stand, beside the hedge walls, the ship flags of mp_ship and mp_powcamp (232), a plane wreck on UO's mp_kharkov (104), the cargo ship and the destroyer off CoD2's mp_harbor, and on CoD4 building fronts and two banners.
- VERIFIED (the census): the maps with the most hedge walls are UO's mp_bocage (454) and mp_ponyri (338), mp_brecourt (161 on CoD1 and UO, 158 on CoD2), CoD4's mp_overgrown (108) and CoD2's mp_farmhouse (103).

vcod's bots do not look through one that hides a man over 100 units or more (`props::hide`), on every game but CoD4. The cut lies between the bushes' 68 and the hedge walls' 128. A bot's line stops at the whole leaf card, its clear texels too, or it would glimpse a man through a hedge every second.

### 5.4 vcod

- `model::LodView` (`distance`) and `model::select_lod` are the two functions above. The renderer picks each entity part's LOD at the start of `Renderer::render` (`pick_dynamic_lods`) from the instance's origin, at scale 0, and draws nothing for one past its last LOD; `vc_shadows`' entity casters are the drawn instances, so they agree. Props bake every LOD into the map buffers (`props::Props::ranges` carries the LOD); the gather keeps the one picked at the prop's origin and scale, with `modelscale` read by `atof` (5.3.2). An effect's debris model divides by its size, as retail's does (5.3.2). A prop at scale 0 bakes and clips nothing in the offline viewer, and the server and the client refuse its map (5.3.2.1, 5.3.2.3). The static `vc_shadows` layer casts LOD 0, since it is cached across views.
- The viewmodel is a DObj in retail too. INFERRED: it sits at the eye, so its `lodDist` is about `r_lodbias` and a stock gun or hands model (one LOD at 0, or `viewmodel_ammo` at 5000) never drops; vcod's viewmodel pass draws LOD 0. Model Detail Aggressive's -200 only lowers the distance.
- Collision is untouched: the collision mesh is the descriptor's own, and hit boxes ride LOD 0's `xmodelparts`, shared by every LOD.

## 6. Weapon files

`weapons/mp/<name>` is `\key\value\key\value...` text. The leading backslash is optional. The shipped files open with a bare `WEAPONFILE` token before the first key, which shifts every pair by one if kept. `kar98k_mp` names `gunModel viewmodel_kar98k` and `handModel viewmodel_hands_new`.

## 7. Model space and the view basis

Viewmodels are authored around `tag_view` at the eye with X forward, Y left, Z up. Tags point +X forward, so the muzzle direction is `tag_flash`'s rotation applied to +X. View space is X right, Y up, -Z forward; the remap in `crates/client/src/viewmodel.rs` sends model +X to view -Z, +Y to -X and +Z to +Y. Its determinant is +1, a rotation, so the models' one-sided winding survives.

No view model or its clips in 1.1, 1.5 or UO 1.51 has the bone `tag_camera`, by which CoD2's and CoD4's hands turn the view (cod2-hud.md 17.5), and no cgame or client binary of the three names it. VERIFIED (every `xmodelparts` and `xanim` of the stock paks; the strings).

The gun hangs off the hands' `tag_weapon` whatever its own root is called. VERIFIED: the viewmodel setup in `cgame_mp_x86.dll` (1.1) at 0x30034cf0 builds a two-model list from the weapon def's strings at +0x14 and then +0x10, each prefixed `xmodel/`, and stores the literal `"tag_weapon"` in the second entry beside its model handle. VERIFIED (table entries 0x30075588 and 0x3007557C): the module's weapon field table names +0x14 `handModel` and +0x10 `gunModel`. INFERRED (from its slot): the literal is the tag the gun attaches at. VERIFIED (`xmodelparts`): the gun's root name varies, `tag_weapon` in `viewmodel_kar98k` and `tag_origin` in `viewmodel_m1carbine`. `viewmodel.rs` grafts the gun at an explicit `tag_weapon`, so a `tag_torso`-only ADS anim moves either gun; a graft by root name leaves the carbine as a separate root at the eye. Elsewhere a graft without a tag aliases a later model's root to the base bone of the same name, and a root name the base skeleton lacks becomes a new root with a warning.

## 8. The view fov

Retail draws the viewmodel with the world's own fov. A fixed viewmodel fov matches retail's gun size at the hip of a 4:3 window only and leaves the gun unzoomed down the sight.

- `cg_fov` defaults to `"80"` (cvar table entry 0x300749e0 in `cgame_mp_x86.dll` 1.1, vmCvar at 0x30298c60, value at 0x30298c68).
- The function at 0x30032e20 (1.5 0x300344c0, UO 0x3003ffc0) returns the view fov. Its constants are 90.0 (0x3006947c), 80.0 (0x30069574), 160.0 (0x30069480) and 55.0 (0x300695a4), and it reads the held weapon def's +0x2cc (`aimDownSight`), +0x218 (`adsZoomFov`), +0x21c (`adsZoomInFrac`) and +0x220 (`adsZoomOutFrac`) (field table entries 0x30075c48, 0x30075dc8, 0x30075dd4, 0x30075de0).
- INFERRED, off its branches:
  - 90 when 0x30207160, `pm_type`, is 5, the end of a match. VERIFIED (live: retail's pictures of a match's end, on each build, are vcod's at 90);
  - else `cg_fov` clamped to 80..160;
  - for a weapon with `aimDownSight`: `adsZoomFov` at a sight fraction (0x30207214) of exactly 1; between 0 and 1, `t = frac - (1 - X)` with `X` the in-frac when the flag at 0x30209458 is set and the out-frac otherwise, the fov moving `t / X` of the way to `adsZoomFov` once `t > 0`. So the zoom runs over the last `X` of the fraction: the carbine (`adsZoomInFrac 0.42`) starts zooming at 58% up;
  - last, 55 whenever `eFlags & 0xc000` (0x302071dc, the mounted-gun bits), overriding the rest.

  The flag at 0x30209458 is the sight direction the crosshair reads (`cod11-hud-protocol.md`, "Crosshair").
- INFERRED, off the `fptan`/`fpatan` sequence at 0x30032f40: the refdef keeps that value as `fov_x` (0x3020958c) and stores `fov_y = atan2(height, width / tan(fov_x / 2))` (0x30209590), from the refdef's integer width (0x30209584) and height (0x30209588); the scale constants are pi/360 (0x3006946c, 0.0087266) and 360/pi (0x3006967c, 114.59). So `cg_fov` is horizontal across the whole view and a wider window loses height: 80 across 4:3 is 64.4 tall, across 16:10 55.3.
- The first-person weapon is added at 0x30036cf0 through trap 0x3d with renderfx 0x8c and no fov of its own. INFERRED: 0x8c is Q3's `RF_FIRST_PERSON | RF_DEPTHHACK | RF_LIGHTING_ORIGIN`.
- VERIFIED: `CoDMP.exe` builds the view projection at 0x4d3cb0 from the refdef's `fov_x` (0x16c5648) and `fov_y` (0x16c564c) into 0x16c5498, and a second one at 0x16c54d8 with a `rep movs` of those 16 floats. The only differing element is `[14]`: -2 times `r_znear` (default `"4"`) in the first, -2 times `r_znear_depthhack` (default `"0.1"`) in the second (stores at 0x4d3dbc and 0x4d3dd2). INFERRED, off the order: the depth-hack store follows the copy, so the two matrices share their fov. INFERRED (from the branch): the backend at 0x4d6710 loads the matrix at 0x16d8cd0 as `GL_PROJECTION` for a surface whose entity flags carry 0x8 and sets the depth range to 0..0.2, restoring 0x16d8c90 and 0..1 after. INFERRED (it sits 0x40 past the main matrix's copy): 0x16d8cd0 is the backend's copy of 0x16c54d8.

`weapon::view_fov_x` (`crates/common/src/weapon.rs`) is the rule above. The viewmodel draws with the world's fov in the viewport depth range 0..0.2.

vcod's own, not retail's: with `vc_widescreen 1` (the default) a viewport wider than 4:3 widens `fov_x` to keep the vertical fov a 4:3 view of it would have (`camera::view_fov_x`, Hor+), world and viewmodel alike; the mouse's zoom scale still reads the unwidened fovs. `vc_widescreen 0` keeps `fov_x` (cod11-hud-protocol.md section 10).
