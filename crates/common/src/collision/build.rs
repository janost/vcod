//! Contains routines ported from the Quake III Arena GPL source, Copyright (C) 1999-2005 Id Software, Inc..
//! See NOTICE.
//!
//! `CollisionWorld::build`: the primitives, the volumes and the BVH.

use super::entities::ModelSpan;
use super::live::{Live, LiveList, Stamp};
use super::masks::{
    CLIP_BRUSH, CONTENTS_NODROP, CONTENTS_SOLID, CONTENTS_WATER, NO_ENTITY_CONTENTS, SURF_LADDER,
};
use super::walk::TraceInput;
use super::{BrushPlanes, CollisionWorld, ModelTri, Prim, StaticModels, WorldClip, WorldPatch};
use crate::bounds::Bounds;
use crate::contents::CONTENTS_TERRAIN;
use crate::leafwalk::{Item, LeafWalk};
use crate::mapworld::{Brush, MapWorld, Partition};
use crate::net::protocol::ENTITYNUM_WORLD;
use crate::patch::{Arith, PatchCollide, TraceBuild};
use crate::terrain::Terrain;
use anyhow::{Result, ensure};
use glam::Vec3;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64};

/// The work one map's patches and terrain may take to build, in plane tests
/// and leaf listings read: about 12 s. The largest map (dam, single player)
/// takes 0.28 G, the largest multiplayer one 0.07 G.
const MAP_WORK: u64 = 1 << 33;

/// A terrain partition's contents word, `None` for one no trace mask meets. Bare terrain 0x4 is
/// solid (bsp-ibsp59-format.md, "Soup-side content words").
fn tri_contents(content_flags: u32) -> Option<u32> {
    if content_flags == CONTENTS_TERRAIN {
        return Some(CONTENTS_SOLID);
    }
    (content_flags & (CLIP_BRUSH | CONTENTS_WATER) != 0).then_some(content_flags)
}

/// Per lump-24 terrain partition and patch of `bsp`, the model whose
/// lump-23 run lists it (lump 27 bytes 32..40); 0 where none does.
pub(super) fn partition_owners(bsp: &MapWorld) -> (Vec<u32>, Vec<u32>) {
    let mut terrain = vec![0; bsp.terrain.len()];
    let mut patches = vec![0; bsp.patches.len()];
    for (mi, model) in bsp.models.iter().enumerate().skip(1) {
        let (first, count) = model.partitions;
        let Some(run) = bsp
            .leaf_partitions
            .get(first as usize..first as usize + count as usize)
        else {
            continue;
        };
        for part in run {
            match *part {
                Partition::Terrain(i) => terrain[i as usize] = mi as u32,
                Partition::Patch(i) => patches[i as usize] = mi as u32,
            }
        }
    }
    (terrain, patches)
}

#[derive(Clone)]
pub(super) struct BvhNode {
    pub(super) bounds: Bounds,
    /// The middle of the box, which orders two children.
    pub(super) mid: Vec3,
    /// leaf: absolute prim index; internal: left child
    pub(super) first: u32,
    /// internal: right child; leaf: unused
    pub(super) second: u32,
    /// 0 = internal, otherwise leaf covering `count` prims starting at `first`
    pub(super) count: u32,
    /// What the subtree holds, as the bits below.
    pub(super) kinds: u8,
}

impl BvhNode {
    pub(super) const BRUSH: u8 = 1;
    /// Anything but a brush.
    pub(super) const PART: u8 = 2;
    /// The same of a submodel, all the walk after
    /// [`CollisionWorld::clip_leaf_walk`] clips.
    pub(super) const MODEL_BRUSH: u8 = 4;
    pub(super) const MODEL_PART: u8 = 8;
    /// A brush or a patch, which [`TraceInput::misses`] never culls.
    pub(super) const LOOSE: u8 = 16;

    fn new(lo: Vec3, hi: Vec3, first: u32, second: u32, count: u32) -> BvhNode {
        BvhNode {
            bounds: Bounds::new(lo, hi),
            mid: (lo + hi) * 0.5,
            first,
            second,
            count,
            kinds: 0,
        }
    }
}

/// A brush as clip planes plus its axial bounds for the cheap reject: a
/// water volume, or a pane at build time.
#[derive(Clone)]
pub(super) struct Volume {
    pub(super) planes: Vec<(Vec3, f32)>,
    pub(super) lo: Vec3,
    pub(super) hi: Vec3,
    /// Per side, its material's surface flags: kept for water, which a
    /// missile's splash reads (`water_hit`), empty otherwise.
    pub(super) side_flags: Vec<u32>,
}

const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];

/// A lump-4 brush's sides as clip planes, offset to `origin` (docs/research/bsp-ibsp59-format.md,
/// "Lump 4, brushes"), plus its axial bounds. Sides 0..6 are the bit-cast bounds, the rest index
/// `MapWorld::planes`. A point is inside iff n·p <= d for every plane.
pub fn brush_side_planes(
    bsp: &MapWorld,
    brush: &Brush,
    origin: Vec3,
    out: &mut Vec<(Vec3, f32)>,
) -> (Vec3, Vec3) {
    let sides = &bsp.brush_sides[brush.first_side as usize..][..brush.num_sides as usize];
    out.reserve(sides.len());
    let mut lo = Vec3::ZERO;
    let mut hi = Vec3::ZERO;
    for axis in 0..3 {
        let axis_lo = f32::from_bits(sides[axis * 2].plane_or_dist) + origin[axis];
        let axis_hi = f32::from_bits(sides[axis * 2 + 1].plane_or_dist) + origin[axis];
        // Retail zeroes the side's normal and stores -1 on the axis
        // (`cod_lnxded` 0x8054fd1), so the other components are +0.0.
        let mut down = Vec3::ZERO;
        down[axis] = -1.0;
        out.push((down, -axis_lo));
        out.push((AXES[axis], axis_hi));
        lo[axis] = axis_lo;
        hi[axis] = axis_hi;
    }
    for s in &sides[6..] {
        let p = &bsp.planes[s.plane_or_dist as usize];
        let n = Vec3::from_array(p.normal);
        out.push((n, p.dist + n.dot(origin)));
    }
    (lo, hi)
}

/// Where a submodel's entity stands at spawn, and whether it is a `trigger*`, which retail leaves
/// hollow to movement.
#[derive(Clone, Copy, Default)]
struct Placement {
    origin: Vec3,
    trigger: bool,
}

/// Per lump-27 model its [`Placement`], off the entity string.
fn placements(bsp: &MapWorld) -> Vec<Placement> {
    let mut out = vec![Placement::default(); bsp.models.len()];
    for block in crate::bsp::entity_blocks(&bsp.entities) {
        let model = (block.get("model"))
            .and_then(|m| m.strip_prefix('*')?.parse::<usize>().ok())
            .filter(|&m| m != 0);
        let Some(p) = model.and_then(|m| out.get_mut(m)) else {
            continue;
        };
        if let Some(origin) = block.get("origin").and_then(crate::bsp::parse_vec3) {
            p.origin = Vec3::from(origin);
        }
        p.trigger |= (block.get("classname")).is_some_and(|c| c.starts_with("trigger"));
    }
    out
}

/// One entry of the BVH under construction and its box.
type BuildPrim = (Prim, Vec3, Vec3);

/// The brushes that clip, and the volumes [`CollisionWorld::point_contents`] alone reads.
#[derive(Default)]
struct Brushes {
    clip: Vec<BrushPlanes>,
    water: Vec<Volume>,
    nodrop: Vec<Volume>,
    spans: Vec<ModelSpan>,
}

/// Per side of `brush`, its own material's surface flags.
fn side_flags(bsp: &MapWorld, brush: &Brush) -> Vec<u32> {
    let own = bsp.materials[brush.material as usize].surface_flags;
    bsp.brush_sides[brush.first_side as usize..][..brush.num_sides as usize]
        .iter()
        .map(|s| (bsp.materials.get(s.material as usize)).map_or(own, |m| m.surface_flags))
        .collect()
}

fn brushes(bsp: &MapWorld, placed: &[Placement], prims: &mut Vec<BuildPrim>) -> Brushes {
    let names: Vec<Arc<str>> = bsp
        .materials
        .iter()
        .map(|m| m.name.as_str().into())
        .collect();
    let mut out = Brushes::default();
    for (mi, (model, place)) in bsp.models.iter().zip(placed).enumerate() {
        let first = out.clip.len() as u32;
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        let run = (bsp.brushes.iter().enumerate())
            .skip(model.first_brush as usize)
            .take(model.num_brushes as usize);
        for (bi, b) in run.filter(|_| !place.trigger) {
            let mat = &bsp.materials[b.material as usize];
            let has = |bits| mat.content_flags & bits != 0;
            if !has(CLIP_BRUSH | CONTENTS_WATER | CONTENTS_NODROP) {
                continue;
            }
            let mut planes = Vec::new();
            let (blo, bhi) = brush_side_planes(bsp, b, place.origin, &mut planes);
            let volume = |side_flags| Volume {
                planes: planes.clone(),
                lo: blo,
                hi: bhi,
                side_flags,
            };
            if mi == 0 && has(CONTENTS_NODROP) {
                out.nodrop.push(volume(Vec::new()));
            }
            if has(CONTENTS_WATER) {
                out.water.push(volume(side_flags(bsp, b)));
            }
            if has(CLIP_BRUSH) {
                prims.push((Prim::Brush(out.clip.len() as u32), blo, bhi));
                (lo, hi) = (lo.min(blo), hi.max(bhi));
                out.clip.push(BrushPlanes {
                    planes,
                    surface_flags: mat.surface_flags,
                    side_surface_flags: side_flags(bsp, b),
                    content_flags: mat.content_flags,
                    bsp_index: bi as u32,
                    material: names[b.material as usize].clone(),
                    model: mi as u32,
                });
            }
        }
        let mut span = ModelSpan {
            origin: place.origin,
            brushes: (first, out.clip.len() as u32),
            ..ModelSpan::default()
        };
        if span.brushes.1 > first {
            span.lo = lo - place.origin;
            span.hi = hi - place.origin;
        }
        out.spans.push(span);
    }
    out
}

/// The lump-24 parts of one kind that clip: their model, and per part of the lump its index among
/// them when the world owns it.
struct Owned {
    model: Vec<u32>,
    world: Vec<Option<u32>>,
}

impl Owned {
    fn new(parts: usize) -> Owned {
        Owned {
            model: Vec::new(),
            world: vec![None; parts],
        }
    }

    /// The next part that clips is the lump's `part`, of `model`.
    fn push(&mut self, part: usize, model: u32) {
        if model == 0 {
            self.world[part] = Some(self.model.len() as u32);
        }
        self.model.push(model);
    }
}

/// Whether a part of `model` clips: a model-0 part no leaf lists never does (`listed`), a
/// submodel's are its entity's.
fn part_clips(model: u32, listed: Option<bool>, placed: &[Placement]) -> bool {
    (model != 0 || listed != Some(false)) && !placed[model as usize].trigger
}

/// `count` collision vertices from `first` on, where `place` puts them.
fn part_points(bsp: &MapWorld, first: u32, count: usize, place: Placement) -> Vec<[f32; 3]> {
    bsp.collision_verts[first as usize..][..count]
        .iter()
        .map(|p| (Vec3::from_array(*p) + place.origin).to_array())
        .collect()
}

/// The terrain, a triangle's fields parallel to its records.
struct Tris {
    tris: Vec<[Vec3; 3]>,
    surf: Vec<u32>,
    contents: Vec<u32>,
    terrain: Terrain,
    parts: Owned,
}

/// Each terrain partition's triangles in lump order, wound as `CM_GenerateTerrainCollide` takes its
/// plane (`cross(c - a, b - a)`), the outside the side the sphere clip faces. The BVH pads a box by
/// 0.25, so the query finds one the box merely touches.
fn terrain(
    bsp: &MapWorld,
    placed: &[Placement],
    (owner, listed): (&[u32], Option<&[bool]>),
    arith: Arith,
    prims: &mut Vec<BuildPrim>,
) -> Tris {
    let mut out = Tris {
        tris: Vec::new(),
        surf: Vec::new(),
        contents: Vec::new(),
        terrain: Terrain::default(),
        parts: Owned::new(bsp.terrain.len()),
    };
    for (i, (part, &model)) in bsp.terrain.iter().zip(owner).enumerate() {
        let mat = &bsp.materials[part.material as usize];
        let idx = &bsp.collision_indices[part.first_index as usize..][..part.index_count as usize];
        let tris = idx.as_chunks::<3>().0;
        let Some(contents) = tri_contents(mat.content_flags) else {
            continue;
        };
        if tris.is_empty() || !part_clips(model, listed.map(|l| l[i]), placed) {
            continue;
        }
        let place = placed[model as usize];
        let points = part_points(bsp, part.first_vert, part.vert_count as usize, place);
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for tri in tris {
            let [a, c, b] = tri.map(|i| Vec3::from_array(points[i as usize]));
            lo = lo.min(a).min(b).min(c);
            hi = hi.max(a).max(b).max(c);
            out.tris.push([a, b, c]);
            out.surf.push(mat.surface_flags);
            out.contents.push(contents);
        }
        let pad = Vec3::splat(0.25);
        let added = out.terrain.add_partition(&points, tris, arith);
        prims.push((Prim::Terrain(added), lo - pad, hi + pad));
        out.parts.push(i, model);
    }
    out
}

/// `CM_LoadMap` builds every patch whatever its contents; the trace's mask test skips the ones it
/// does not meet.
fn patches(
    bsp: &MapWorld,
    placed: &[Placement],
    (owner, listed): (&[u32], Option<&[bool]>),
    build: TraceBuild,
    prims: &mut Vec<BuildPrim>,
    work: &mut u64,
) -> Result<(Vec<WorldPatch>, Owned)> {
    let mut out = Vec::new();
    let mut parts = Owned::new(bsp.patches.len());
    for (index, (part, &model)) in bsp.patches.iter().zip(owner).enumerate() {
        if !part_clips(model, listed.map(|l| l[index]), placed) {
            continue;
        }
        let mat = &bsp.materials[part.material as usize];
        let (w, h) = (part.width as usize, part.height as usize);
        let points = part_points(bsp, part.first_vert, w * h, placed[model as usize]);
        let collide = PatchCollide::generate(w, h, part.tolerance, &points, build, work);
        ensure!(
            *work > 0,
            "patch {index} of {} is past the work one map's collision may take",
            bsp.patches.len()
        );
        let Some(collide) = collide else {
            log::warn!("lump 24 patch {index} ({w}x{h}) builds no collision");
            continue;
        };
        prims.push((
            Prim::Patch(out.len() as u32),
            Vec3::from_array(collide.mins),
            Vec3::from_array(collide.maxs),
        ));
        parts.push(index, model);
        out.push(WorldPatch {
            collide,
            content_flags: mat.content_flags,
            surface_flags: mat.surface_flags,
            index: index as u32,
            model,
        });
    }
    Ok((out, parts))
}

/// The world's tree over `prims[..split]` and the static models' over the rest: mixed in they widen
/// every box a player's sweep enters. The nodes, then the two roots. `model` names the lump-27
/// model of a prim.
fn join_trees(
    prims: &mut [BuildPrim],
    split: usize,
    model: impl Fn(Prim) -> u32,
) -> (Vec<BvhNode>, u32, u32) {
    let mut nodes = Vec::new();
    let (world_prims, model_prims) = prims.split_at_mut(split);
    let mut tree = |prims: &mut [BuildPrim], base| {
        if prims.is_empty() {
            u32::MAX
        } else {
            build_bvh(prims, base, &mut nodes)
        }
    };
    let world_root = tree(world_prims, 0);
    let models_root = tree(model_prims, split as u32);
    let kinds = |prim: Prim| {
        let (own, of_model) = match prim {
            Prim::Brush(_) => (BvhNode::BRUSH, BvhNode::MODEL_BRUSH),
            _ => (BvhNode::PART, BvhNode::MODEL_PART),
        };
        let of_model = if model(prim) != 0 { of_model } else { 0 };
        let loose = if TraceInput::tight(prim) {
            0
        } else {
            BvhNode::LOOSE
        };
        own | of_model | loose
    };
    // Children sit after their parent, so one pass from the back sees both
    // before it.
    for i in (0..nodes.len()).rev() {
        let n = &nodes[i];
        nodes[i].kinds = if n.count > 0 {
            prims[n.first as usize..][..n.count as usize]
                .iter()
                .fold(0, |all, p| all | kinds(p.0))
        } else {
            nodes[n.first as usize].kinds | nodes[n.second as usize].kinds
        };
    }
    (nodes, world_root, models_root)
}

/// Retail's leaf lists over what clips, each listing with its prim's box, and per terrain triangle
/// [`CollisionWorld::tri_listed`]. `prims` stand as built: brushes, terrain, patches.
fn mark(
    bsp: &MapWorld,
    brushes: &[BrushPlanes],
    t: &Tris,
    patches: &Owned,
    prims: &[BuildPrim],
    work: &mut u64,
) -> Result<(Option<LeafWalk>, Vec<bool>)> {
    let mut world_brush = vec![None; bsp.brushes.len()];
    for (i, b) in brushes.iter().enumerate().filter(|(_, b)| b.model == 0) {
        world_brush[b.bsp_index as usize] = Some(i as u32);
    }
    let (nb, nt) = (brushes.len(), t.terrain.parts.len());
    let bounds = |item: Item| {
        let (_, lo, hi) = prims[match item {
            Item::Brush(i) => i as usize,
            Item::Terrain(i) => nb + i as usize,
            Item::Patch(i) => nb + nt + i as usize,
        }];
        (lo.to_array(), hi.to_array())
    };
    let terrain = &t.parts.world;
    let walk = LeafWalk::new(bsp, &world_brush, terrain, &patches.world, bounds);
    let mut listed = Vec::with_capacity(t.tris.len());
    for (p, part) in t.terrain.parts.iter().enumerate() {
        let leaves = walk.as_ref().filter(|_| t.parts.model[p] == 0);
        for i in part.first..part.first + part.count {
            let (lo, hi) = t.terrain.tri_bounds(i as usize);
            let (lo, hi) = (lo.map(|x| x - 1.0), hi.map(|x| x + 1.0));
            let item = Item::Terrain(p as u32);
            listed.push(leaves.is_some_and(|w| w.box_lists(lo, hi, item, work)));
        }
    }
    ensure!(
        *work > 0,
        "the leaf lists are past the work one map's collision may take"
    );
    Ok((walk, listed))
}

impl CollisionWorld {
    /// [`Self::with_statics`] as 1.1d's server clips it, `model_tris` a triangle at a time
    /// ([`StaticModels::loose`]): for a map without patches, and tests.
    pub fn build(bsp: &MapWorld, model_tris: &[ModelTri]) -> Self {
        let build = TraceBuild::server(Arith::Kept);
        Self::with_statics(bsp, &StaticModels::loose(model_tris), build)
    }

    /// [`Self::try_with_statics`] for a map known to be in its budget: panics
    /// past it.
    pub fn with_statics(bsp: &MapWorld, statics: &StaticModels, build: TraceBuild) -> Self {
        Self::try_with_statics(bsp, statics, build).expect("a map within its budget")
    }

    /// The world of a map off the disk or a server as `build` makes and traces it, refused past
    /// [`MAP_WORK`]. `statics` clip against a locational trace alone. Every model's brushes enter
    /// but those of `trigger*` entities; no render soup does.
    pub fn try_with_statics(
        bsp: &MapWorld,
        statics: &StaticModels,
        build: TraceBuild,
    ) -> Result<Self> {
        Self::within(bsp, statics, build, MAP_WORK)
    }

    /// [`Self::try_with_statics`] in `work` units.
    pub(super) fn within(
        bsp: &MapWorld,
        statics: &StaticModels,
        build: TraceBuild,
        mut work: u64,
    ) -> Result<Self> {
        let placed = placements(bsp);
        let listed = LeafWalk::listed(bsp);
        let listed = listed.as_ref();
        let (terrain_owner, patch_owner) = partition_owners(bsp);
        let mut prims = Vec::new();
        let b = brushes(bsp, &placed, &mut prims);
        let owned = (&terrain_owner[..], listed.map(|l| &l.terrain[..]));
        let t = terrain(bsp, &placed, owned, build.arith, &mut prims);
        let owned = (&patch_owner[..], listed.map(|l| &l.patches[..]));
        let (patches, parts) = patches(bsp, &placed, owned, build, &mut prims, &mut work)?;
        let (leaf_walk, tri_listed) = mark(bsp, &b.clip, &t, &parts, &prims, &mut work)?;
        let split = prims.len();
        let (static_prims, statics_placed) = super::statics::static_prims(statics);
        prims.extend(static_prims);
        let (nodes, world_root, models_root) = join_trees(&mut prims, split, |prim| match prim {
            Prim::Brush(i) => b.clip[i as usize].model,
            Prim::Terrain(i) => t.parts.model[i as usize],
            Prim::Patch(i) => patches[i as usize].model,
            _ => 0,
        });
        let models = || bsp.models.iter();
        Ok(CollisionWorld {
            brushes: b.clip,
            tris: t.tris,
            model_tris: statics.tris.clone(),
            static_surfs: statics.surfs.clone(),
            static_trees: super::statics::tri_trees(statics),
            static_normals: statics
                .tris
                .iter()
                .map(super::clip::model_tri_normal)
                .collect(),
            statics: statics_placed,
            tris_surf: t.surf,
            tris_contents: t.contents,
            terrain: t.terrain,
            terrain_model: t.parts.model,
            patches,
            leaf_walk,
            tri_listed,
            nodes,
            world_root,
            models_root,
            prims: prims
                .into_iter()
                .map(|(prim, lo, hi)| (prim, Bounds::new(lo, hi)))
                .collect(),
            water: b.water,
            nodrop: b.nodrop,
            model_linked: models().map(|_| Live::new(1)).collect(),
            model_entity: models().map(|_| AtomicU32::new(ENTITYNUM_WORLD)).collect(),
            model_contents: models()
                .map(|_| AtomicU64::new(NO_ENTITY_CONTENTS))
                .collect(),
            model_posed: models().map(|_| Live::new(0)).collect(),
            model_span: b.spans,
            poses: LiveList::new(),
            copies: LiveList::new(),
            instances: LiveList::new(),
            build,
            has_ladder: (bsp.materials.iter()).any(|m| m.surface_flags & SURF_LADDER != 0),
            stamp: Stamp::new(),
            world_clip: None,
            source: 0,
            unclipped: None,
        })
    }

    /// Hands the world's clip to `clip`: every trace, position test and
    /// contents query meets it first. The [`MapWorld`] this was built from
    /// must leave model 0's brushes and partitions out.
    pub fn set_world_clip(&mut self, clip: Arc<dyn WorldClip>) {
        self.has_ladder |= clip.has_ladder();
        self.world_clip = Some(clip);
        self.stamp = Stamp::new();
    }

    /// Takes the drawn props that stop no round
    /// ([`Placed::unclipped_models`](crate::props::Placed::unclipped_models)), which
    /// [`Self::sight_trace`] alone meets, in 1.1d's arithmetic whatever the world's.
    pub fn set_unclipped(&mut self, props: &StaticModels) {
        let (none, build) = (MapWorld::default(), TraceBuild::server(Arith::Kept));
        self.unclipped =
            (!props.is_empty()).then(|| Arc::new(Self::with_statics(&none, props, build)));
    }

    /// Names the map file the world was built from by a checksum of its
    /// bytes, which the server's bots key their graph on disk by.
    pub fn set_source(&mut self, checksum: u64) {
        self.source = checksum;
    }

    /// [`Self::set_source`]'s checksum, 0 when none was set.
    pub fn source(&self) -> u64 {
        self.source
    }

    pub fn world_clip_ladders(&self) -> Vec<(Vec3, Vec3)> {
        self.world_clip
            .as_ref()
            .map_or_else(Vec::new, |c| c.ladder_boxes())
    }
}

/// `base` is the absolute index of prims[0]. Splits by the surface area heuristic: a few large
/// brushes or terrain sheets widen a median split's boxes until a small sweep enters most of the
/// tree.
fn build_bvh(prims: &mut [(Prim, Vec3, Vec3)], base: u32, nodes: &mut Vec<BvhNode>) -> u32 {
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    let (mut clo, mut chi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for (_, plo, phi) in prims.iter() {
        lo = lo.min(*plo);
        hi = hi.max(*phi);
        let c = (*plo + *phi) * 0.5;
        clo = clo.min(c);
        chi = chi.max(c);
    }
    let idx = nodes.len() as u32;
    nodes.push(BvhNode::new(lo, hi, base, 0, prims.len() as u32));
    if prims.len() <= 4 {
        return idx;
    }
    const BINS: usize = 16;
    let area = |lo: Vec3, hi: Vec3| {
        let e = (hi - lo).max(Vec3::ZERO);
        e.x * e.y + e.y * e.z + e.z * e.x
    };
    let span = chi - clo;
    let bin_of = |axis: usize, p: &(Prim, Vec3, Vec3)| {
        let c = (p.1[axis] + p.2[axis]) * 0.5;
        (((c - clo[axis]) / span[axis] * BINS as f32) as usize).min(BINS - 1)
    };
    // (cost, axis, first bin of the right half)
    let mut best: Option<(f32, usize, usize)> = None;
    for axis in 0..3 {
        if span[axis] <= 0.0 {
            continue;
        }
        let mut bins = [(0usize, Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)); BINS];
        for p in prims.iter() {
            let b = &mut bins[bin_of(axis, p)];
            b.0 += 1;
            b.1 = b.1.min(p.1);
            b.2 = b.2.max(p.2);
        }
        // Right-to-left sweep first, so the left one can price each split.
        let mut right = [0.0f32; BINS];
        let (mut n, mut rlo, mut rhi) = (0, Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for i in (1..BINS).rev() {
            n += bins[i].0;
            rlo = rlo.min(bins[i].1);
            rhi = rhi.max(bins[i].2);
            right[i] = n as f32 * area(rlo, rhi);
        }
        let (mut n, mut llo, mut lhi) = (0, Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for i in 1..BINS {
            n += bins[i - 1].0;
            llo = llo.min(bins[i - 1].1);
            lhi = lhi.max(bins[i - 1].2);
            if n == 0 || n == prims.len() {
                continue;
            }
            let cost = n as f32 * area(llo, lhi) + right[i];
            if best.is_none_or(|(c, _, _)| cost < c) {
                best = Some((cost, axis, i));
            }
        }
    }
    let mid = match best {
        Some((_, axis, split)) => {
            // In-place partition: bins below `split` to the front.
            let mut mid = 0;
            for i in 0..prims.len() {
                if bin_of(axis, &prims[i]) < split {
                    prims.swap(i, mid);
                    mid += 1;
                }
            }
            mid
        }
        // Every centroid in one spot: any halving will do.
        None => prims.len() / 2,
    };
    let (l, r) = prims.split_at_mut(mid);
    let li = build_bvh(l, base, nodes);
    let ri = build_bvh(r, base + mid as u32, nodes);
    nodes[idx as usize].first = li;
    nodes[idx as usize].second = ri;
    nodes[idx as usize].count = 0;
    idx
}
