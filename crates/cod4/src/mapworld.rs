//! A CoD4 [`Map`] as the engine's neutral [`MapWorld`], what the client's
//! renderer and cell vis read: the soups, the cells' surface trees in
//! preorder, the portals, the cell lookup tree, the static models placed
//! as soups, and the lightmaps in CoD2's page form. What each conversion
//! rests on: `docs/research/cod4-world.md` section 9.

use crate::drawsurf::List;
use crate::map::{Map, NO_LIGHTMAP};
use anyhow::{Result, bail, ensure};
use std::collections::HashMap;
use vcod_common::assets::{Image, ImageData};
use vcod_common::contents::SURF_NOMARKS;
use vcod_common::fguard;
use vcod_common::mapworld::{
    self, AabbNode, Cell, CullGroup, DrawVert, LIGHTMAP_SIZE, Leaf, LightmapBasis, MapSun,
    MapWorld, Material, Model, Node, Plane, Portal, SpotCasters, StaticLod, SunCaster,
    TriangleSoup,
};
use vcod_common::treecheck::{NESTED_RUN_FOLD, RUN_FOLD, check_runs};

/// A lightmap's two images, decoded: the L8 primary (as RGBA) and the
/// A8R8G8B8 secondary.
pub struct LightmapImages {
    pub primary: Image,
    pub secondary: Image,
}

/// One 512 x 512 tile of a merged lightmap: which lightmap and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Tile {
    lightmap: usize,
    x: usize,
    y: usize,
}

/// A merged lightmap's tile grid, off its secondary's size: 512 texels a
/// tile across, two 512-texel halves (`A` over `B`) of `high` tiles down.
fn grid(img: &Image) -> Result<(usize, usize)> {
    let (w, h) = (img.width as usize, img.height as usize);
    ensure!(
        w % LIGHTMAP_SIZE == 0 && h % (2 * LIGHTMAP_SIZE) == 0 && w > 0 && h > 0,
        "secondary lightmap {w}x{h} is not 512 x 1024 tiles"
    );
    Ok((w / LIGHTMAP_SIZE, h / (2 * LIGHTMAP_SIZE)))
}

fn rgba(img: &Image) -> Result<&[u8]> {
    match &img.data {
        ImageData::Rgba8(px) => Ok(px),
        _ => bail!("lightmap image is not a bitmap"),
    }
}

/// The light `lm_r0c0` puts on a flat surface at one secondary texel pair:
/// `A.rgb + B.rgb / sqrt(1 + x^2 + y^2)`, the alphas carrying `x = 4.08 A.a
/// - 2.08`, `y = 4.064516 B.a - 2.064516`.
pub fn secondary_light(a: [u8; 4], b: [u8; 4]) -> [f32; 3] {
    let x = f32::from(a[3]) / 255.0 * 4.08 - 2.08;
    let y = f32::from(b[3]) / 255.0 * 4.064_516 - 2.064_516;
    let w = (1.0 / (1.0 + x * x + y * y).sqrt()).min(1.0);
    [0, 1, 2].map(|c| (f32::from(a[c]) + f32::from(b[c]) * w) / 255.0)
}

/// The lightmap tiles' pages in the basis form `lm_*_sm3.hlsl` reads (images 0 and 1 the
/// secondary's halves `A` and `B` as stored, 2 the flat light, the primary the sun visibility), and
/// the flat light's RGB form.
fn pages(
    lightmaps: &[LightmapImages],
    tiles: &[Tile],
) -> Result<(Vec<LightmapBasis>, Vec<Vec<u8>>)> {
    let lm = LIGHTMAP_SIZE;
    let mut basis = Vec::with_capacity(tiles.len());
    let mut rgb = Vec::with_capacity(tiles.len());
    for t in tiles {
        let l = &lightmaps[t.lightmap];
        let (wide, high) = grid(&l.secondary)?;
        let sec = rgba(&l.secondary)?;
        let pri = rgba(&l.primary)?;
        let (sw, pw) = (l.secondary.width as usize, l.primary.width as usize);
        ensure!(
            l.primary.width as usize == 2 * lm * wide && l.primary.height as usize == 2 * lm * high,
            "primary lightmap {}x{} for a {wide}x{high} grid",
            l.primary.width,
            l.primary.height
        );
        let mut coeffs: [Vec<u8>; 3] = Default::default();
        coeffs.iter_mut().for_each(|c| c.reserve(lm * lm * 4));
        let mut page = Vec::with_capacity(lm * lm * 3);
        for row in 0..lm {
            for col in 0..lm {
                let px = |r: usize| {
                    let i = 4 * (r * sw + t.x * lm + col);
                    [sec[i], sec[i + 1], sec[i + 2], sec[i + 3]]
                };
                let a = px(t.y * lm + row);
                let b = px((high + t.y) * lm + row);
                let light = secondary_light(a, b)
                    .map(|v| fguard::clamp((v * 255.0).round(), 0.0, 255.0) as u8);
                coeffs[0].extend(a);
                coeffs[1].extend(b);
                coeffs[2].extend([light[0], light[1], light[2], 255]);
                page.extend(light);
            }
        }
        let mut sun = Vec::with_capacity(4 * lm * lm);
        for row in 0..2 * lm {
            let r = t.y * 2 * lm + row;
            for col in 0..2 * lm {
                sun.push(pri[4 * (r * pw + t.x * 2 * lm + col)]);
            }
        }
        basis.push(LightmapBasis { coeffs, sun });
        rgb.push(page);
    }
    Ok((basis, rgb))
}

/// The most vertices and indices a map's surfaces and placed static models
/// may bake: the largest stock maps bake 9.1 million and 14.4 million.
const MAX_BAKED_VERTS: u64 = 32 << 20;
const MAX_BAKED_INDICES: u64 = 64 << 20;

/// Refuses a map whose records list its arrays many times over, or bake
/// more than a map may: counted before anything is copied.
fn check_folds(map: &Map) -> Result<()> {
    let surfaces = &map.surfaces;
    // A surface's `vertexCount` reaches far past the span it uses, so its
    // copies are held to the baked total alone.
    let models = map.brush_models.iter().map(|&(_, n)| n.into());
    check_runs("brush model surfaces", models, surfaces.len(), RUN_FOLD)?;
    let sorted = map.sorted_surfaces.len();
    let trees = map.cells.iter().flat_map(|c| &c.aabb_trees);
    let trees = trees.map(|t| t.surface_count.into());
    check_runs("cell tree surfaces", trees, sorted, NESTED_RUN_FOLD)?;
    let groups = map.cull_groups.iter().map(|g| g.surface_count.into());
    check_runs("cull group surfaces", groups, sorted, NESTED_RUN_FOLD)?;

    let (mut verts, mut indices) = (0u64, map.indices.len() as u64);
    for (si, s) in surfaces.iter().enumerate() {
        // A soup counts its indices in a u16, as the static models' do.
        ensure!(
            3 * usize::from(s.tri_count) <= usize::from(u16::MAX),
            "surface {si}: {} triangles",
            s.tri_count
        );
        let run = &map.indices[s.base_index as usize..][..3 * usize::from(s.tri_count)];
        let (lo, hi) = (run.iter()).fold((u16::MAX, 0), |(lo, hi), &i| (lo.min(i), hi.max(i)));
        verts += u64::from(hi.saturating_sub(lo)) + 1;
    }
    // Each model's own total, a surface without vertices counted as one.
    let baked: Vec<(u64, u64)> = (map.models.iter())
        .map(|m| {
            (std::iter::once(&m.surfaces).chain(&m.coarser).flatten()).fold((0, 0), |(v, i), s| {
                (v + s.vertices.len() as u64 + 1, i + s.indices.len() as u64)
            })
        })
        .collect();
    for m in map.static_models.iter().filter_map(|sm| sm.mesh) {
        verts += baked[m].0;
        indices += baked[m].1;
    }
    ensure!(
        verts <= MAX_BAKED_VERTS && indices <= MAX_BAKED_INDICES,
        "the surfaces and static models bake {verts} vertices and {indices} indices"
    );
    Ok(())
}

/// Counts of what [`to_mapworld`] built, for the census.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Built {
    /// Leaf tree ranges and cull group runs that reach a surface a second
    /// time through another `sortedSurfIndex` entry.
    pub repeated_surfaces: usize,
    /// Surfaces no tree, cull group or brush model reaches: drawn as
    /// model 0's own soups after the trees'.
    pub loose_surfaces: usize,
    pub static_soups: usize,
    pub tiles: usize,
}

/// `map` as a [`MapWorld`]. Soup `k` below `sortedSurfIndex`'s length is
/// that entry's surface, so a tree's range is a soup range; the surfaces
/// none reaches, the brush models' and the static models' follow.
pub fn to_mapworld(map: &Map, lightmaps: &[LightmapImages]) -> Result<(MapWorld, Built)> {
    let mut built = Built::default();
    ensure!(
        lightmaps.len() == map.lightmaps.len(),
        "{} lightmaps for the map's {}",
        lightmaps.len(),
        map.lightmaps.len()
    );
    check_folds(map)?;
    let grids: Vec<(usize, usize)> = lightmaps
        .iter()
        .map(|l| grid(&l.secondary))
        .collect::<Result<_>>()?;

    let materials: Vec<Material> = map
        .materials
        .iter()
        .map(|m| Material {
            name: m.name.clone(),
            surface_flags: if m.nomarks { SURF_NOMARKS } else { 0 },
            content_flags: 0,
        })
        .collect();

    // Only the span a surface's triangles use is copied: its `vertexCount` reaches far past it.
    let mut verts: Vec<DrawVert> = Vec::new();
    let mut tangents: Vec<[[f32; 3]; 2]> = Vec::new();
    let mut indices = map.indices.clone();
    let mut tile_pages: HashMap<Tile, u16> = HashMap::new();
    let mut tiles: Vec<Tile> = Vec::new();
    let mut blocks: Vec<TriangleSoup> = Vec::with_capacity(map.surfaces.len());
    for s in &map.surfaces {
        let tris = s.base_index as usize..s.base_index as usize + 3 * s.tri_count as usize;
        let (lo, hi) = indices[tris.clone()]
            .iter()
            .fold((u16::MAX, 0u16), |(lo, hi), &i| (lo.min(i), hi.max(i)));
        let lo = lo.min(hi);
        let mut page = mapworld::NO_LIGHTMAP;
        let mut shift = (0.0, 0.0, 1.0, 1.0);
        if s.lightmap != NO_LIGHTMAP {
            let l = s.lightmap as usize;
            let (wide, high) = grids[l];
            // the tile the triangles' lightmap coordinates centre on
            let (mut su, mut sv) = (0.0f64, 0.0f64);
            for &i in &indices[tris.clone()] {
                let v = &map.vertices[s.first_vertex as usize + usize::from(i)];
                su += f64::from(v.lm_uv[0]);
                sv += f64::from(v.lm_uv[1]);
            }
            let n = tris.len().max(1) as f64;
            let x = ((su / n * wide as f64).floor().max(0.0) as usize).min(wide - 1);
            let y = ((sv / n * high as f64).floor().max(0.0) as usize).min(high - 1);
            let tile = Tile { lightmap: l, x, y };
            page = *tile_pages.entry(tile).or_insert_with(|| {
                tiles.push(tile);
                tiles.len() as u16 - 1
            });
            shift = (x as f32, y as f32, wide as f32, high as f32);
        }
        let first_vertex = verts.len() as u32;
        let first = s.first_vertex as usize;
        let span = if s.tri_count == 0 {
            first..first
        } else {
            first + usize::from(lo)..first + usize::from(hi) + 1
        };
        for v in &map.vertices[span] {
            verts.push(DrawVert {
                pos: v.pos,
                uv: v.uv,
                lm_uv: [
                    v.lm_uv[0] * shift.2 - shift.0,
                    v.lm_uv[1] * shift.3 - shift.1,
                ],
                normal: v.normal,
                color: v.color,
            });
            let (n, t) = (v.normal, v.tangent);
            let b = [
                n[1] * t[2] - n[2] * t[1],
                n[2] * t[0] - n[0] * t[2],
                n[0] * t[1] - n[1] * t[0],
            ]
            .map(|c| c * v.binormal_sign);
            tangents.push([t, b]);
        }
        indices[tris].iter_mut().for_each(|i| *i -= lo);
        blocks.push(TriangleSoup {
            material: s.material as u16,
            lightmap: page,
            first_vertex,
            vertex_count: if s.tri_count == 0 { 0 } else { hi - lo + 1 },
            index_count: 3 * s.tri_count,
            first_index: s.base_index,
        });
    }
    let soup_of = |si: usize| {
        let b = &blocks[si];
        TriangleSoup {
            material: b.material,
            lightmap: b.lightmap,
            first_vertex: b.first_vertex,
            vertex_count: b.vertex_count,
            index_count: b.index_count,
            first_index: b.first_index,
        }
    };

    let mut soups: Vec<TriangleSoup> = Vec::new();
    // each soup's reflection probe, its surface's or static model's
    let mut soup_probes: Vec<u8> = Vec::new();
    // each soup's primary light, its surface's or static model's, the
    // technique it draws by
    let mut soup_lights: Vec<u8> = Vec::new();
    // each soup's place in 1.7's lit draw order (cod4-world.md 12)
    let mut soup_order: Vec<u64> = Vec::new();
    let ranks = crate::drawsurf::ranks(
        &map.materials
            .iter()
            .map(|m| m.order.clone())
            .collect::<Vec<_>>(),
    );
    let order_of = |list, material: u32, light, probe, id| {
        let m = &map.materials[material as usize];
        crate::drawsurf::soup_key(
            list,
            m.sort_key,
            light,
            ranks[material as usize],
            m.order.custom,
            probe,
            id,
        )
    };
    let surface_order = |list, si: usize| {
        let s = &map.surfaces[si];
        order_of(
            list,
            s.material,
            s.primary_light,
            s.reflection_probe,
            si as u32,
        )
    };
    // Which sorted entries a leaf range or cull group reaches.
    let mut reached = vec![false; map.sorted_surfaces.len()];
    for c in &map.cells {
        for t in c.aabb_trees.iter().filter(|t| t.child_count == 0) {
            let start = usize::from(t.start_surf_index);
            reached[start..start + usize::from(t.surface_count)].fill(true);
        }
    }
    // An empty group's start may lie past the list (Map::from_assets).
    for g in map.cull_groups.iter().filter(|g| g.surface_count > 0) {
        let start = g.start_surf_index as usize;
        reached[start..start + g.surface_count as usize].fill(true);
    }
    let mut seen = vec![false; map.surfaces.len()];
    // a soup of each surface, for the spots' casters
    let mut soup_at = vec![None; map.surfaces.len()];
    for (k, &si) in map.sorted_surfaces.iter().enumerate() {
        soup_at[si as usize] = Some(soups.len() as u32);
        soups.push(soup_of(si as usize));
        soup_probes.push(map.surfaces[si as usize].reflection_probe);
        soup_order.push(surface_order(List::World, si as usize));
        soup_lights.push(map.surfaces[si as usize].primary_light);
        if reached[k] {
            if seen[si as usize] {
                built.repeated_surfaces += 1;
            }
            seen[si as usize] = true;
        }
    }
    // Model 0's soups: the sorted entries, then the surfaces none of them
    // reaches that no brush model owns either.
    let brush_models = brush_model_ranges(map);
    let mut owned = vec![false; map.surfaces.len()];
    for r in &brush_models {
        owned[r.clone()].fill(true);
    }
    for si in 0..map.surfaces.len() {
        if !seen[si] && !owned[si] {
            soups.push(soup_of(si));
            soup_probes.push(map.surfaces[si].reflection_probe);
            soup_lights.push(map.surfaces[si].primary_light);
            soup_order.push(surface_order(List::World, si));
            built.loose_surfaces += 1;
        }
    }
    let world_soups = soups.len() as u32;
    let mut models = vec![Model {
        mins: map.mins,
        maxs: map.maxs,
        first_soup: 0,
        num_soups: world_soups,
        first_brush: 0,
        num_brushes: 0,
        partitions: (0, 0),
    }];
    for r in &brush_models {
        let first = soups.len() as u32;
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for si in r.clone() {
            soups.push(soup_of(si));
            soup_probes.push(map.surfaces[si].reflection_probe);
            soup_lights.push(map.surfaces[si].primary_light);
            soup_order.push(surface_order(List::BrushModel, si));
            let s = &map.surfaces[si];
            for k in 0..3 {
                lo[k] = lo[k].min(s.mins[k]);
                hi[k] = hi[k].max(s.maxs[k]);
            }
        }
        models.push(Model {
            mins: lo,
            maxs: hi,
            first_soup: first,
            num_soups: r.len() as u32,
            first_brush: 0,
            num_brushes: 0,
            partitions: (0, 0),
        });
    }

    // An inner node holds no soups of its own: only a leaf's range is drawn. The static models'
    // cull groups follow the map's own.
    let mut aabb_nodes = Vec::new();
    let mut cells = Vec::with_capacity(map.cells.len());
    let mut portals = Vec::new();
    let mut portal_verts = Vec::new();
    let mut planes: Vec<Plane> = map
        .dpvs_planes
        .iter()
        .map(|p| Plane {
            normal: p.normal,
            dist: p.dist,
        })
        .collect();
    let mut cull_groups: Vec<CullGroup> = map
        .cull_groups
        .iter()
        .map(|g| CullGroup {
            mins: g.mins,
            maxs: g.maxs,
            first_soup: if g.surface_count == 0 {
                0
            } else {
                g.start_surf_index
            },
            soup_count: g.surface_count,
        })
        .collect();

    // Each placement's LODs as world-space soups, LOD 0's first, under one cull group; the frame
    // keeps one LOD's (`StaticLod`).
    let mut smodel_group: Vec<Option<u32>> = vec![None; map.static_models.len()];
    let mut static_lods = Vec::new();
    let mut lod_at = vec![None; map.static_models.len()];
    for (i, sm) in map.static_models.iter().enumerate() {
        let Some(mesh_at) = sm.mesh else {
            continue;
        };
        let mesh = &map.models[mesh_at];
        let first_soup = soups.len() as u32;
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        let mut lods = Vec::with_capacity(mesh.lod_dists.len());
        for (lod, surfaces) in std::iter::once(&mesh.surfaces)
            .chain(&mesh.coarser)
            .enumerate()
        {
            let lod_first = soups.len() as u32;
            for s in surfaces {
                let first_vertex = verts.len() as u32;
                let first_index = indices.len() as u32;
                for v in &s.vertices {
                    let p = v.pos.map(|c| c * sm.scale);
                    let n = v.normal;
                    let mut pos = sm.origin;
                    let mut normal = [0.0; 3];
                    for k in 0..3 {
                        pos[k] +=
                            p[0] * sm.axis[0][k] + p[1] * sm.axis[1][k] + p[2] * sm.axis[2][k];
                        normal[k] =
                            n[0] * sm.axis[0][k] + n[1] * sm.axis[1][k] + n[2] * sm.axis[2][k];
                        lo[k] = lo[k].min(pos[k]);
                        hi[k] = hi[k].max(pos[k]);
                    }
                    verts.push(DrawVert {
                        pos,
                        uv: v.uv,
                        lm_uv: block_centre(i, map.static_models.len()),
                        normal,
                        color: v.color,
                    });
                    let t = v.tangent;
                    let tangent: [f32; 3] = std::array::from_fn(|k| {
                        t[0] * sm.axis[0][k] + t[1] * sm.axis[1][k] + t[2] * sm.axis[2][k]
                    });
                    let b = [
                        normal[1] * tangent[2] - normal[2] * tangent[1],
                        normal[2] * tangent[0] - normal[0] * tangent[2],
                        normal[0] * tangent[1] - normal[1] * tangent[0],
                    ]
                    .map(|c| c * v.binormal_sign);
                    tangents.push([tangent, b]);
                }
                ensure!(
                    s.indices.len() <= usize::from(u16::MAX)
                        && s.vertices.len() <= usize::from(u16::MAX),
                    "{}: a surface of {} indices",
                    mesh.name,
                    s.indices.len()
                );
                indices.extend_from_slice(&s.indices);
                soup_probes.push(sm.reflection_probe);
                soup_lights.push(sm.primary_light);
                soup_order.push(order_of(
                    List::StaticModel,
                    s.material,
                    sm.primary_light,
                    sm.reflection_probe,
                    i as u32,
                ));
                soups.push(TriangleSoup {
                    material: s.material as u16,
                    lightmap: mapworld::NO_LIGHTMAP,
                    first_vertex,
                    vertex_count: s.vertices.len() as u16,
                    index_count: s.indices.len() as u16,
                    first_index,
                });
                built.static_soups += 1;
            }
            lods.push((
                mesh.lod_dists[lod],
                lod_first,
                soups.len() as u32 - lod_first,
            ));
        }
        lod_at[i] = Some(static_lods.len() as u32);
        static_lods.push(StaticLod {
            origin: sm.origin,
            axis: sm.axis,
            scale: sm.scale,
            mesh: mesh_at as u32,
            cull_dist: sm.cull_dist,
            casts: sm.flags & 1 == 0,
            lods,
        });
        smodel_group[i] = Some(cull_groups.len() as u32);
        cull_groups.push(CullGroup {
            mins: lo,
            maxs: hi,
            first_soup,
            soup_count: soups.len() as u32 - first_soup,
        });
    }
    debug_assert_eq!(tangents.len(), verts.len());

    let mut cull_indices = Vec::new();
    for c in &map.cells {
        let first_aabb = aabb_nodes.len() as u32;
        if !c.aabb_trees.is_empty() {
            preorder(&c.aabb_trees, 0, &mut aabb_nodes, 0)?;
        }
        let first_portal = portals.len() as u32;
        for p in &c.portals {
            let cell = p.cell.expect("checked by the map build");
            // `DpvsPlane` is `coeffs . (p, 1)`, facing out of the owning
            // cell as vis wants.
            planes.push(Plane {
                normal: [p.plane[0], p.plane[1], p.plane[2]],
                dist: -p.plane[3],
            });
            portals.push(Portal {
                plane: planes.len() as u32 - 1,
                cell,
                first_vert: portal_verts.len() as u32,
                vert_count: p.vertices.len() as u32,
            });
            portal_verts.extend_from_slice(&p.vertices);
        }
        let first_cull_index = cull_indices.len() as u32;
        cull_indices.extend(c.cull_groups.iter().map(|&g| g as u32));
        let mut listed: Vec<u32> = c
            .aabb_trees
            .iter()
            .flat_map(|t| t.smodel_indexes.iter())
            .filter_map(|&m| smodel_group.get(m as usize).copied().flatten())
            .collect();
        listed.sort_unstable();
        listed.dedup();
        cull_indices.extend(listed);
        cells.push(Cell {
            mins: c.mins,
            maxs: c.maxs,
            first_aabb,
            first_portal,
            portal_count: portals.len() as u32 - first_portal,
            first_cull_index,
            cull_count: cull_indices.len() as u32 - first_cull_index,
            first_occluder: 0,
            occluder_count: 0,
        });
    }

    let (nodes, leafs) = cell_tree(map)?;
    let (lightmap_basis, lightmaps) = pages(lightmaps, &tiles)?;
    built.tiles = tiles.len();
    // The colour is GfxWorld's sunLight, not the primary light's
    // (cod4-world.md 9.6.1).
    let [ambient, diffuse, light] = map.sun_parse;
    let sun = map.sun().map(|s| MapSun {
        dir: s.dir,
        colour: map.sun_colour,
        light,
        baked: (light - ambient) * diffuse + ambient,
    });
    Ok((
        MapWorld {
            materials,
            lightmaps,
            lightmap_basis,
            soups,
            verts,
            tangents,
            indices,
            name: map.bsp_name.clone(),
            entities: map.entity_string.clone(),
            cull_groups,
            cull_indices,
            portal_verts,
            aabb_nodes,
            cells,
            portals,
            portals_only: true,
            // `r_portalMinClipArea` and `r_portalMinRecurseDepth` at their
            // 1.7 defaults (cod4-world.md 9.9)
            portal_min_clip_area: 0.02,
            portal_min_recurse_depth: 2,
            static_lods,
            planes,
            nodes,
            leafs,
            models,
            sun,
            sun_file: map.sun_flare.clone(),
            soup_lights,
            soup_probes,
            soup_order,
            sun_casters: map
                .materials
                .iter()
                .map(|m| {
                    let st = m.caster_state.filter(|_| m.order.custom)?;
                    Some(SunCaster {
                        alpha_test: st.alpha_func.is_some(),
                        image: match crate::materials::color_image(m) {
                            vcod_common::material::ImageRef::Path(p) => p,
                            _ => String::new(),
                        },
                    })
                })
                .collect(),
            mark_materials: map.mark_materials.clone(),
            surface_types: map.materials.iter().map(|m| m.surface_types).collect(),
            spot_casters: map
                .shadow_geom
                .iter()
                .map(|[surfaces, models]| SpotCasters {
                    soups: surfaces
                        .iter()
                        .filter_map(|&s| soup_at[usize::from(s)])
                        .collect(),
                    static_lods: models
                        .iter()
                        .filter_map(|&m| lod_at[usize::from(m)])
                        .collect(),
                })
                .collect(),
            // square power-of-two spectra only, as `water_t`'s FFT takes
            waters: map
                .materials
                .iter()
                .filter_map(|m| {
                    let w = m.water.as_ref()?;
                    (w.m == w.n && w.m.is_power_of_two()).then(|| {
                        let s = mapworld::WaterSpectrum {
                            width: w.m,
                            h0: w.h0.clone(),
                            omega: w.w_term.clone(),
                        };
                        (m.name.clone(), s)
                    })
                })
                .collect(),
            ..MapWorld::default()
        }
        .checked()?,
        built,
    ))
}

/// Blocks along a row of the model lighting volume: its 256 texels.
const VOLUME_ROW: usize = 64;

/// The model lighting volume's size for `count` static models: 256
/// texels across, four rows of texels a row of blocks, at least one.
fn volume_size(count: usize) -> (u32, u32) {
    (
        4 * VOLUME_ROW as u32,
        4 * count.div_ceil(VOLUME_ROW).max(1) as u32,
    )
}

/// Static model `i`'s block centre in the volume's x and y, retail's
/// `R_SetModelLightingCoords` for entry `i` (`baseLightingCoords`; its z
/// is 0.5, the slices' middle).
pub fn block_centre(i: usize, count: usize) -> [f32; 2] {
    let (w, h) = volume_size(count);
    [
        ((4 * (i % VOLUME_ROW)) as f32 + 2.0) / w as f32,
        ((4 * (i / VOLUME_ROW)) as f32 + 2.0) / h as f32,
    ]
}

/// Model `i` in block `i` ([`block_centre`]): a ground lit model's packed colour, else the light
/// grid at its lighting origin, `blocked` tracing the `needsTrace` corners (cod4-world.md 3.2).
/// `None` without a grid.
pub fn model_lighting(
    map: &Map,
    blocked: &(dyn Fn([f32; 3], [f32; 3]) -> bool + Sync),
) -> Option<mapworld::ModelLightVolume> {
    let grid = map.light_grid.as_ref()?;
    let n = map.static_models.len();
    let (w, h) = volume_size(n);
    let mut rgba = vec![0u8; (w * h * 4 * 4) as usize];
    let blocks: Vec<[[u8; 4]; 64]> =
        vcod_common::laps::par_map(&(0..n).collect::<Vec<_>>(), |&i: &usize| {
            let sm = &map.static_models[i];
            if sm.ground_lighting != [0; 4] {
                crate::lightgrid::ground_texels(sm.ground_lighting)
            } else {
                let l = grid.lighting_at(sm.lighting_origin, sm.primary_light, blocked);
                crate::lightgrid::block_texels(&l)
            }
        });
    for (i, texels) in blocks.iter().enumerate() {
        let (bx, by) = (4 * (i % VOLUME_ROW), 4 * (i / VOLUME_ROW));
        for (t, px) in texels.iter().enumerate() {
            let (x, y, z) = (t & 3, (t >> 2) & 3, t >> 4);
            let row = z * h as usize + by + y;
            let at = 4 * (row * w as usize + bx + x);
            rgba[at..at + 4].copy_from_slice(px);
        }
    }
    Some(mapworld::ModelLightVolume {
        width: w,
        height: h,
        rgba,
    })
}

/// The light an effect that starts at a point takes ([`crate::lightgrid::LightGrid::average_at`]).
pub type PointLight =
    std::sync::Arc<dyn Fn([f32; 3]) -> [u8; 3] + Send + Sync + std::panic::RefUnwindSafe>;

/// `None` without a grid.
pub fn effect_light(
    map: &Map,
    blocked: std::sync::Arc<
        dyn Fn([f32; 3], [f32; 3]) -> bool + Send + Sync + std::panic::RefUnwindSafe,
    >,
) -> Option<PointLight> {
    let (grid, sun) = (map.light_grid.clone()?, map.sun_colour);
    Some(std::sync::Arc::new(move |p| {
        grid.average_at(p, sun, &*blocked)
    }))
}

/// `R_AllocModelLighting` (cod4-world.md 3.3): the grid at the entity's lighting origin, the
/// nearest probe of its cell, the first spot or omni light that reaches its box. The entities' mode
/// 1 reads as a static model's mode 0 while `r_showMissingLightGrid` is off.
pub fn entity_lighter(
    map: &Map,
    blocked: std::sync::Arc<
        dyn Fn([f32; 3], [f32; 3]) -> bool + Send + Sync + std::panic::RefUnwindSafe,
    >,
) -> Option<mapworld::EntityLighter> {
    let grid = std::sync::Arc::new(map.light_grid.clone()?);
    let probes = map.probe_finder();
    let lights = crate::primarylight::PrimaryLights::of(map);
    Some(mapworld::EntityLighter(std::sync::Arc::new(
        move |p, [mins, maxs]: [[f32; 3]; 2]| {
            // R_AllocModelLighting_Box (0x62eeb0): the box's mid point and
            // half size
            let mid = [0, 1, 2].map(|k| (mins[k] + maxs[k]) * 0.5);
            let half = [0, 1, 2].map(|k| mid[k] - mins[k]);
            let l = grid.lighting_at(p, lights.for_box(mid, half), &*blocked);
            mapworld::EntityLight {
                texels: crate::lightgrid::block_texels(&l),
                probe: probes.at(p),
                primary: l.primary_light,
            }
        },
    )))
}

/// `R_SetLightProperties` (1.7 0x649200, cod4-world.md 3.5) for each spot and omni light,
/// `attenuation` reading a light def's row by name; `None` for the sun, light 0 and any other type.
pub fn model_lights(
    map: &Map,
    attenuation: &dyn Fn(&str) -> Option<Vec<[u8; 4]>>,
) -> Vec<Option<mapworld::ModelLightSource>> {
    map.primary_lights
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let spot = l.kind == crate::primarylight::SPOT;
            if i as u32 <= map.sun_light_index || !(spot || l.kind == 3) {
                return None;
            }
            let scale = 1.0 / (l.cos_half_fov_inner - l.cos_half_fov_outer);
            Some(mapworld::ModelLightSource {
                spot,
                can_shadow: l.can_shadow,
                origin: l.origin,
                inv_radius: 1.0 / l.radius,
                colour: l.color,
                dir: l.dir,
                spot_factors: [scale, -scale * l.cos_half_fov_outer, f32::from(l.exponent)],
                attenuation: l.def.as_deref().and_then(attenuation).unwrap_or_default(),
            })
        })
        .collect()
}

/// As [`model_lights`] builds it, with a light entity's slot over `base`.
pub fn slot_source(
    base: &mapworld::ModelLightSource,
    s: &crate::light_entity::Slot,
) -> mapworld::ModelLightSource {
    let scale = 1.0 / (s.cos_half_fov_inner - s.cos_half_fov_outer);
    mapworld::ModelLightSource {
        origin: s.origin,
        inv_radius: 1.0 / s.radius,
        colour: s.colour,
        dir: s.dir,
        spot_factors: [scale, -scale * s.cos_half_fov_outer, s.exponent as f32],
        ..base.clone()
    }
}

/// Each brush model's surface range past the world's (`GfxBrushModel`
/// `startSurfIndex`, `surfaceCount`); model 0 is the world itself.
fn brush_model_ranges(map: &Map) -> Vec<std::ops::Range<usize>> {
    map.brush_models
        .iter()
        .skip(1)
        .map(|&(start, count)| {
            if count == 0 {
                0..0
            } else {
                start as usize..start as usize + count as usize
            }
        })
        .collect()
}

/// Appends tree `i` of a cell's array and its children in preorder.
fn preorder(
    trees: &[crate::assets::world::GfxAabbTree],
    i: usize,
    out: &mut Vec<AabbNode>,
    depth: usize,
) -> Result<()> {
    ensure!(depth < 128, "cell tree deeper than 128");
    let t = &trees[i];
    let leaf = t.child_count == 0;
    out.push(AabbNode {
        first_soup: if leaf {
            u32::from(t.start_surf_index)
        } else {
            0
        },
        soup_count: if leaf { u32::from(t.surface_count) } else { 0 },
        child_count: u32::from(t.child_count),
    });
    if !leaf {
        let first = i + t.children_offset as usize / 0x2C;
        for c in first..first + t.child_count as usize {
            preorder(trees, c, out, depth + 1)?;
        }
    }
    Ok(())
}

/// `dpvsPlanes.nodes` as [`Node`]s over the dpvs planes, a [`Leaf`] naming its cell (-1 for none):
/// the same descent as [`Map::cell_at`].
fn cell_tree(map: &Map) -> Result<(Vec<Node>, Vec<Leaf>)> {
    let cells = map.cells.len();
    let n = &map.dpvs_nodes;
    let mut nodes: Vec<Node> = Vec::new();
    let mut leafs: Vec<Leaf> = Vec::new();
    let mut leaf_of: HashMap<i32, i32> = HashMap::new();
    let mut leaf = |cell: i32, leafs: &mut Vec<Leaf>| -> i32 {
        *leaf_of.entry(cell).or_insert_with(|| {
            leafs.push(Leaf {
                cluster: if cell < 0 { -1 } else { 0 },
                area: if cell < 0 { -1 } else { 0 },
                cell,
            });
            -(leafs.len() as i32)
        })
    };
    // (entry, parent node, side) still to place
    let Some(&root) = n.first() else {
        return Ok((nodes, leafs));
    };
    if usize::from(root) <= cells {
        // a tree that is one leaf: a node whose sides both name it
        let l = leaf(i32::from(root) - 1, &mut leafs);
        nodes.push(Node {
            plane: 0,
            children: [l, l],
            mins: [0; 3],
            maxs: [0; 3],
        });
        return Ok((nodes, leafs));
    }
    let mut stack: Vec<(usize, Option<(usize, usize)>)> = vec![(0, None)];
    let mut steps = 0;
    while let Some((k, parent)) = stack.pop() {
        steps += 1;
        ensure!(steps <= 2 * n.len() + 2, "cell tree revisits its nodes");
        let Some(&v) = n.get(k) else {
            bail!("cell tree entry {k} past {}", n.len());
        };
        let v = usize::from(v);
        let child = if v <= cells {
            leaf(v as i32 - 1, &mut leafs)
        } else {
            let plane = v - (cells + 1);
            ensure!(plane < map.dpvs_planes.len(), "cell tree plane {plane}");
            let off = *n
                .get(k + 1)
                .ok_or_else(|| anyhow::anyhow!("cell tree node at the end"))?;
            nodes.push(Node {
                plane: plane as u32,
                children: [0, 0],
                mins: [0; 3],
                maxs: [0; 3],
            });
            let me = nodes.len() - 1;
            stack.push((k + usize::from(off), Some((me, 1))));
            stack.push((k + 2, Some((me, 0))));
            me as i32
        };
        if let Some((p, side)) = parent {
            nodes[p].children[side] = child;
        }
    }
    Ok((nodes, leafs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::world::{GfxAabbTree, GfxCell};
    use crate::map::{CullGroup, MapMaterial, Surface};

    fn surface(tri_count: u16, first_vertex: u32) -> Surface {
        Surface {
            material: 0,
            lightmap: NO_LIGHTMAP,
            reflection_probe: 0,
            primary_light: 0,
            flags: 0,
            first_vertex,
            vertex_count: 0,
            tri_count,
            base_index: 0,
            mins: [0.0; 3],
            maxs: [0.0; 3],
        }
    }

    fn map(surfaces: Vec<Surface>) -> Map {
        Map {
            surfaces,
            materials: vec![MapMaterial::default()],
            ..Default::default()
        }
    }

    #[test]
    fn an_empty_cull_group_past_the_sorted_list_converts() {
        let mut m = map(vec![]);
        m.cull_groups.push(CullGroup {
            mins: [0.0; 3],
            maxs: [0.0; 3],
            surface_count: 0,
            start_surf_index: 1000,
        });
        to_mapworld(&m, &[]).unwrap();
    }

    #[test]
    fn a_surface_with_no_triangles_at_the_vertex_end_converts() {
        to_mapworld(&map(vec![surface(0, 0)]), &[]).unwrap();
    }

    #[test]
    fn a_leaf_range_past_u16_converts() {
        let mut m = map(vec![surface(0, 0)]);
        m.sorted_surfaces = vec![0; 0x10001];
        m.cells.push(GfxCell {
            aabb_trees: vec![GfxAabbTree {
                start_surf_index: u16::MAX,
                surface_count: 2,
                ..Default::default()
            }],
            ..Default::default()
        });
        to_mapworld(&m, &[]).unwrap();
    }

    #[test]
    fn a_world_surface_past_a_u16_of_indices_is_refused() {
        let e = to_mapworld(&map(vec![surface(21846, 0)]), &[]).unwrap_err();
        assert!(format!("{e:#}").contains("21846 triangles"), "{e:#}");
    }

    #[test]
    fn records_that_copy_one_run_over_and_over_are_refused() {
        let refused = |m: &Map| format!("{:#}", to_mapworld(m, &[]).unwrap_err());
        let mut m = map(vec![surface(0, 0); 10]);
        m.brush_models = vec![(0, 10); 4];
        to_mapworld(&m, &[]).unwrap();
        m.brush_models = vec![(0, 10); 5];
        let e = refused(&m);
        assert!(e.contains("brush model surfaces overlap"), "{e}");

        let mut m = map(vec![surface(1, 0)]);
        m.indices = vec![0; 3];
        m.vertices = vec![Default::default()];
        // No cell lists it, so it is drawn once more as a loose one.
        m.sorted_surfaces = vec![0; 3];
        to_mapworld(&m, &[]).unwrap();
        m.sorted_surfaces = vec![0; 4];
        let e = refused(&m);
        assert!(e.contains("soup indices overlap"), "{e}");

        let vertex = crate::map::ModelVertex::default();
        let mut m = map(vec![]);
        m.models = vec![crate::map::ModelMesh {
            surfaces: vec![crate::map::ModelSurface {
                material: 0,
                vertices: vec![vertex; 60_000],
                indices: vec![0; 3],
            }],
            lod_dists: vec![0.0],
            ..Default::default()
        }];
        let placed = crate::map::StaticModel {
            mesh: Some(0),
            ..Default::default()
        };
        m.static_models = vec![placed; 100_000];
        let e = refused(&m);
        assert!(e.contains("bake 6000100000 vertices"), "{e}");
    }

    /// `R_AddAllStaticModelSurfacesSunShadow` (0x63b0b0; cod4-world.md 3.6.1).
    #[test]
    fn the_sun_map_takes_the_static_models_retail_does() {
        let material = |custom| MapMaterial {
            caster_state: Some(crate::state::GfxState::decode([0x1812_8812, 0xD])),
            order: crate::drawsurf::MaterialOrder {
                custom,
                ..Default::default()
            },
            ..Default::default()
        };
        let mesh = |material| crate::map::ModelMesh {
            surfaces: vec![crate::map::ModelSurface {
                material,
                vertices: vec![Default::default(); 3],
                indices: vec![0, 1, 2],
            }],
            lod_dists: vec![100.0],
            ..Default::default()
        };
        let mut m = map(vec![]);
        m.materials = vec![material(true), material(false)];
        m.models = vec![mesh(0), mesh(1)];
        for (mesh, flags, casts, why) in [
            (0, 0, true, "a trunk"),
            (1, 0, false, "leaves, whose material lacks gameFlags 0x40"),
            (0, 1, false, "a placement with flag 1"),
        ] {
            m.static_models = vec![crate::map::StaticModel {
                mesh: Some(mesh),
                flags,
                ..Default::default()
            }];
            let (w, _) = to_mapworld(&m, &[]).unwrap();
            let casters = crate::sunshadow::smodel_casters(&w);
            assert_eq!(!casters.is_empty(), casts, "{why}");
        }
    }

    fn cells(m: &mut Map, n: usize) {
        m.cells = vec![GfxCell::default(); n];
    }

    #[test]
    fn a_one_leaf_cell_tree_is_one_node() {
        let mut m = map(vec![]);
        cells(&mut m, 2);
        m.dpvs_nodes = vec![2];
        let (nodes, leafs) = cell_tree(&m).unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].children, [-1, -1]);
        assert_eq!(leafs[0].cell, 1);
    }

    #[test]
    fn a_three_entry_cell_tree_splits_two_cells() {
        let mut m = map(vec![]);
        cells(&mut m, 2);
        m.dpvs_planes = vec![crate::map::Plane {
            normal: [1.0, 0.0, 0.0],
            dist: 0.0,
        }];
        m.dpvs_nodes = vec![3, 3, 1, 2];
        let (nodes, leafs) = cell_tree(&m).unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].plane, 0);
        assert_eq!(nodes[0].children, [-1, -2]);
        assert_eq!(leafs.iter().map(|l| l.cell).collect::<Vec<_>>(), [0, 1]);

        m.dpvs_nodes = vec![3, 0];
        assert!(cell_tree(&m).is_err());
        m.dpvs_nodes = vec![4, 2, 1, 2];
        assert!(cell_tree(&m).is_err(), "plane 1 of 1");
    }

    #[test]
    fn a_cell_surface_tree_flattens_in_preorder_and_stops_past_128() {
        let node = |child_count, children_offset| GfxAabbTree {
            child_count,
            children_offset,
            ..Default::default()
        };
        let leaf = |start_surf_index, surface_count| GfxAabbTree {
            start_surf_index,
            surface_count,
            ..Default::default()
        };
        let trees = [node(2, 0x2C), leaf(4, 2), leaf(6, 1)];
        let mut out = Vec::new();
        preorder(&trees, 0, &mut out, 0).unwrap();
        let got: Vec<_> = out
            .iter()
            .map(|n| (n.first_soup, n.soup_count, n.child_count))
            .collect();
        assert_eq!(got, [(0, 0, 2), (4, 2, 0), (6, 1, 0)]);

        let mut chain: Vec<GfxAabbTree> = (0..129).map(|_| node(1, 0x2C)).collect();
        chain.push(leaf(0, 1));
        assert!(preorder(&chain, 0, &mut Vec::new(), 0).is_err());
    }
}
