//! The CoD2-family collision model and its world traces, as `cod2_lnxded` walks them
//! (`docs/research/cod2-d3dbsp-format.md`, "What the trace reads" and "The trace"). A game's loader
//! fills a [`ClipMap`]; the kernels read only the runtime records here. Model 0 only: a submodel
//! clips through its entity.
//!
//! An `f64` is a value the binary keeps on the x87 stack; `as f32` stands where it stores one.

mod kept;
mod mesh;
mod mesh4;
mod pos4;
mod reach;
mod trace;

pub use reach::Reach;

use std::cell::RefCell;

use glam::Vec3;

use crate::collision::WorldClip;

/// `surfaceparm` content bits, from the material compiler's table (Mac
/// `.data` 0x348820; `cod2-d3dbsp-format.md`, "Contents and surface flags").
pub const CONTENTS_SOLID: u32 = 0x1;
pub const CONTENTS_FOLIAGE: u32 = 0x2;
pub const CONTENTS_GLASS: u32 = 0x10;
pub const CONTENTS_WATER: u32 = 0x20;
pub const CONTENTS_CANSHOOTCLIP: u32 = 0x40;
pub const CONTENTS_MISSILECLIP: u32 = 0x80;
pub const CONTENTS_VEHICLECLIP: u32 = 0x200;
pub const CONTENTS_ITEMCLIP: u32 = 0x400;
pub const CONTENTS_SKY: u32 = 0x800;
pub const CONTENTS_AI_NOSIGHT: u32 = 0x1000;
pub const CONTENTS_CLIPSHOT: u32 = 0x2000;
pub const CONTENTS_PLAYERCLIP: u32 = 0x1_0000;
pub const CONTENTS_MONSTERCLIP: u32 = 0x2_0000;
/// `mantleOn` and `mantleOver`.
pub const CONTENTS_MANTLE: u32 = 0x100_0000;
/// A player's own contents; no material carries it.
pub const CONTENTS_BODY: u32 = 0x200_0000;
pub const CONTENTS_DETAIL: u32 = 0x800_0000;
pub const CONTENTS_STRUCTURAL: u32 = 0x1000_0000;
pub const CONTENTS_NODROP: u32 = 0x8000_0000;

/// `surfaceparm` surface bits (same table); the sound material rides bits
/// 20-24.
pub const SURF_NODAMAGE: u32 = 0x1;
pub const SURF_SLICK: u32 = 0x2;
pub const SURF_SKY: u32 = 0x4;
pub const SURF_LADDER: u32 = 0x8;
pub const SURF_NOIMPACT: u32 = 0x10;
pub const SURF_NOMARKS: u32 = 0x20;
pub const SURF_NOSTEPS: u32 = 0x2000;
pub const SURF_NONSOLID: u32 = 0x4000;
pub const SURF_MANTLE_ON: u32 = 0x200_0000;
pub const SURF_MANTLE_OVER: u32 = 0x400_0000;
/// The sound material's bits.
pub const SURF_MATERIAL_MASK: u32 = 0x1f0_0000;

/// CoD1's and CoD2's sound materials, in the bits' order: `Com_SurfaceTypeToName`'s table
/// (`cod2_lnxded` 0x8182dec).
pub const SURFACE_NAMES: [&str; 23] = [
    "default", "bark", "brick", "carpet", "cloth", "concrete", "dirt", "flesh", "foliage", "glass",
    "grass", "gravel", "ice", "metal", "mud", "paper", "plaster", "rock", "sand", "snow", "water",
    "wood", "asphalt",
];

/// The material a ladder's rung footstep and jump carry without one of
/// their own (1.7's immediate 0x15, pmladder.rs and cod4 `Jump_AddSurfaceEvent`).
pub const LADDER_SURFACE: u32 = 0x15;

/// The sound material a surface's flags carry (bits 20-24).
pub const fn surface_material(flags: u32) -> u32 {
    (flags & SURF_MATERIAL_MASK) >> 20
}

/// A live player's `pm->tracemask` (`ClientThink_real`, Mac 1.3): SOLID,
/// GLASS, PLAYERCLIP, BODY and 0x800000, which no material carries.
pub const MASK_PLAYERSOLID: u32 = 0x281_0011;
/// A dead player's (`pm_type` 6 and up): the live mask without BODY.
pub const MASK_DEADSOLID: u32 = 0x81_0011;
/// `Bullet_Fire_Extended`'s and `Melee_Trace`'s `G_LocationalTrace` mask:
/// SOLID, GLASS, WATER, SKY, CLIPSHOT, BODY and 0x800000.
pub const MASK_SHOT: u32 = 0x280_2831;
/// `CanDamage`'s blast probes: the shot mask with MISSILECLIP for WATER and
/// no BODY.
pub const MASK_BLAST: u32 = 0x80_2891;

/// Which binary's float model a trace keeps: what its kernels store to a
/// float and what stays on the x87 stack.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TraceFloats {
    /// `cod2_lnxded` 1.3: each value stored.
    #[default]
    Cod2,
    /// `cod4_lnxded` 1.7: the set-up and the brushes keep their values on
    /// the stack (cod4-collision.md 2).
    Cod4Server,
    /// `iw3mp.exe` 1.7, the client: its set-up and brushes store as CoD2's,
    /// and its triangle, border and cull kernels store nearly every value
    /// (cod4-collision.md 2, 3).
    Cod4Client,
}

/// What a trace met: `trace_t` without `entityNum` and the hit-part fields,
/// which the entity clip fills.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipTrace {
    /// 1 when the sweep reached its end.
    pub fraction: f32,
    pub normal: Vec3,
    pub surface_flags: u32,
    pub contents: u32,
    /// The lump-0 material the contact reported.
    pub material: Option<u16>,
    pub allsolid: bool,
    pub startsolid: bool,
    /// CoD4's `trace_t.walkable`: an indexed triangle's edge bits set it
    /// ([`IndexedMesh::walkable`]), a brush or a face clears it. `vcod_cod4::collision` applies
    /// `CM_Trace`'s closing rule over it.
    pub walkable: bool,
}

impl ClipTrace {
    /// `CM_BoxTrace`'s fresh trace: zeroed, fraction 1.
    pub fn clear() -> ClipTrace {
        ClipTrace {
            fraction: 1.0,
            normal: Vec3::ZERO,
            surface_flags: 0,
            contents: 0,
            material: None,
            allsolid: false,
            startsolid: false,
            walkable: false,
        }
    }
}

/// A plane with `CMod_LoadPlanes`' type byte: 0..2 when that normal
/// component is exactly 1, else 3; and its sign bits.
#[derive(Clone, Copy, Debug)]
pub struct CPlane {
    pub normal: Vec3,
    pub dist: f32,
    pub kind: u8,
    pub signbits: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct CNode {
    pub plane: u32,
    pub children: [i32; 2],
}

/// The 0x2c-byte runtime leaf `CMod_LoadBrushRelated` builds.
#[derive(Clone, Copy, Debug)]
pub struct CLeaf {
    pub first_aabb: u16,
    pub aabb_count: u16,
    /// OR of its brushes' masked contents.
    pub brush_contents: u32,
    /// OR of its AABB roots' materials' contents.
    pub terrain_contents: u32,
    /// Its brushes' union widened by 0.125.
    pub mins: Vec3,
    pub maxs: Vec3,
    /// Root of its brush tree in [`ClipMap::brush_nodes`]; 0 for none.
    pub brush_node: u32,
}

/// A brush: its axial bounds, masked contents, the sides past the six
/// axial ones, and the axial sides' materials (`[is_max][axis]`).
#[derive(Clone, Debug)]
pub struct CBrush {
    pub mins: Vec3,
    pub maxs: Vec3,
    pub contents: u32,
    pub sides: Vec<(u32, u16)>,
    pub axial_material: [[u16; 3]; 2],
}

/// A lump-30 edge as `CMod_LoadCollisionEdges` keeps it: `dir` scaled by
/// `1 / length`.
#[derive(Clone, Copy, Debug)]
pub struct CEdge {
    pub origin: Vec3,
    pub axis: [Vec3; 2],
    pub dir_scaled: Vec3,
}

/// Lump 31.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CollTri {
    /// Normal, dist.
    pub plane: [f32; 4],
    /// `s = dot(p, svec.xyz) - svec.w`
    pub svec: [f32; 4],
    /// `t = dot(p, tvec.xyz) - tvec.w`
    pub tvec: [f32; 4],
    /// Into lump 29; -1 = none.
    pub verts: [i32; 3],
    /// Into lump 30; -1 = none.
    pub edges: [i32; 3],
}

/// Lump 32.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CollBorder {
    /// a, b, c: `a*x + b*y = c`.
    pub dist_eq: [f32; 3],
    pub z_base: f32,
    pub z_slope: f32,
    pub start: f32,
    pub length: f32,
}

/// Lump 33.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollPartition {
    pub unused: u16,
    pub tri_count: u8,
    pub border_count: u8,
    pub first_tri: i32,
    pub first_border: i32,
}

/// Lump 34.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CollAabbTree {
    pub origin: Vec3,
    pub half_size: Vec3,
    /// Into lump 0.
    pub material: u16,
    /// 0 for a leaf.
    pub child_count: u16,
    /// First child (into lump 34) with children, else a partition (lump 33).
    pub child_or_partition: i32,
}

/// One 20-byte runtime node, in retail's allocation (preorder) order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BrushNode {
    /// Clips `count` brushes of the list from `first`, in order.
    Leaf {
        first: u32,
        count: u16,
        contents: u32,
    },
    /// With `straddlers` (retail's count -1) the next node is the subtree of the brushes crossing
    /// `dist`, walked first. `children` are offsets in nodes from this one: [0] the side above
    /// `dist`, [1] below.
    Split {
        axis: u8,
        dist: f32,
        clearance: f32,
        straddlers: bool,
        children: [u16; 2],
        contents: u32,
    },
}

impl BrushNode {
    pub fn contents(&self) -> u32 {
        match *self {
            BrushNode::Leaf { contents, .. } | BrushNode::Split { contents, .. } => contents,
        }
    }
}

/// The world's collision model, built from the map's collision lumps.
#[derive(Clone, Debug)]
pub struct ClipMap {
    pub planes: Vec<CPlane>,
    pub nodes: Vec<CNode>,
    pub leafs: Vec<CLeaf>,
    /// Every leaf's brush tree, node 0 a placeholder as retail's pool has.
    pub brush_nodes: Vec<BrushNode>,
    /// Lump 27 as the trees rewrote it.
    pub leaf_brush_list: Vec<u16>,
    pub brushes: Vec<CBrush>,
    /// `(surface_flags, content_flags)` per lump-0 material.
    pub materials: Vec<(u32, u32)>,
    pub verts: Vec<Vec3>,
    pub edges: Vec<CEdge>,
    pub tris: Vec<CollTri>,
    pub borders: Vec<CollBorder>,
    pub partitions: Vec<CollPartition>,
    pub aabbs: Vec<CollAabbTree>,
    /// CoD4's triangles, which carry no planes: with it the AABB trees'
    /// partitions index these, not [`tris`](Self::tris).
    pub indexed: Option<IndexedMesh>,
    /// What the walks pass subtrees by, built on the first sweep.
    pub reach: std::sync::OnceLock<Reach>,
}

/// CoD4 1.7's collision triangles (`clipMap_t` `verts`, `triIndices`,
/// `triEdgeIsWalkable`; `docs/research/cod4-collision.md`).
#[derive(Clone, Debug, Default)]
pub struct IndexedMesh {
    pub verts: Vec<Vec3>,
    pub tris: Vec<[u16; 3]>,
    /// One bit per triangle edge, bit `3 tri + k` for the edge opposite
    /// vertex `k`, LSB first within each byte.
    pub walkable: Vec<u8>,
}

impl IndexedMesh {
    /// Whether edge bit `bit` (`3 tri + k`) is set.
    pub fn edge_walkable(&self, bit: usize) -> bool {
        self.walkable
            .get(bit >> 3)
            .is_some_and(|b| b >> (bit & 7) & 1 != 0)
    }
}

/// A sight sweep that nothing stopped.
fn unmet(t: ClipTrace) -> bool {
    t.fraction >= 1.0 && !t.startsolid
}

impl ClipMap {
    /// What the kernels take on trust, checked once by the loaders: the BSP nodes, the AABB trees
    /// and the brush trees are trees whose links stay in their arrays. Offset 0 in a brush node
    /// would name itself.
    pub fn check_trees(&self) -> anyhow::Result<()> {
        use crate::treecheck::{check_bsp, check_forest, check_forest_walks};
        use anyhow::{Context, ensure};
        ensure!(!self.nodes.is_empty(), "clip map has no nodes");
        check_bsp(self.nodes.len(), self.leafs.len(), |n| {
            self.nodes[n].children
        })
        .context("bsp nodes")?;
        for (i, l) in self.leafs.iter().enumerate() {
            ensure!(
                usize::from(l.first_aabb) + usize::from(l.aabb_count) <= self.aabbs.len()
                    && (l.brush_node == 0 || (l.brush_node as usize) < self.brush_nodes.len()),
                "leaf {i}: aabb trees or brush node out of range"
            );
        }
        let children = |n: usize| {
            let first = i64::from(self.aabbs[n].child_or_partition);
            first..first + i64::from(self.aabbs[n].child_count)
        };
        check_forest(self.aabbs.len(), children).context("collision aabb trees")?;
        let roots = (self.leafs.iter()).map(|l| (l.first_aabb.into(), l.aabb_count.into()));
        check_forest_walks("leaf collision aabbs", self.aabbs.len(), children, roots)?;
        check_forest(self.brush_nodes.len(), |n| {
            let k = n as i64;
            match self.brush_nodes[n] {
                // CoD4's placeholder node 0 links to itself: its zero
                // contents stop the kernels, and the other walks skip root 0.
                BrushNode::Split { contents: 0, .. } if n == 0 => [None; 3],
                BrushNode::Split {
                    straddlers,
                    children,
                    ..
                } => [
                    straddlers.then_some(k + 1),
                    Some(k + i64::from(children[0])),
                    Some(k + i64::from(children[1])),
                ],
                BrushNode::Leaf { .. } => [None; 3],
            }
            .into_iter()
            .flatten()
        })
        .context("brush trees")
    }

    /// The boxes the walks pass subtrees by, built on the first sweep.
    pub(crate) fn reach(&self) -> &Reach {
        self.reach.get_or_init(|| Reach::of(self))
    }

    /// `CM_BoxTrace` on model 0: a sweep of the box `mins..maxs` from
    /// `start` to `end` under `mask`, as the capsule the box makes; a zero
    /// box is a point. `start == end` is a position test.
    pub fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> ClipTrace {
        self.trace_as(self.server_floats(), start, end, mins, maxs, mask)
    }

    /// The server's float model: CoD4's for a map with indexed triangles.
    fn server_floats(&self) -> TraceFloats {
        if self.indexed.is_some() {
            TraceFloats::Cod4Server
        } else {
            TraceFloats::Cod2
        }
    }

    /// [`Self::trace`] in `floats`' arithmetic.
    pub fn trace_as(
        &self,
        floats: TraceFloats,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
    ) -> ClipTrace {
        let sw = trace::Sweep::new(start, end, mins, maxs, mask, floats);
        self.trace_sweep(sw, start == end)
    }

    fn trace_sweep(&self, sw: trace::Sweep, still: bool) -> ClipTrace {
        self.with_cx(sw, |cx, tr| {
            if still {
                cx.position_test(tr);
            } else {
                cx.sweep(tr);
            }
        })
    }

    /// Whether `CM_BoxSightTrace` (CoD2 0x805cefe, 1.7 0x4f66d0, its server 0x811c4ee) sees from
    /// `start` to `end`. Its brush test (0x805bbe6, 0x4f5640, 0x811b414) meets a start in the
    /// brush, and no end short of it.
    pub fn sees(&self, start: Vec3, end: Vec3, mask: u32) -> bool {
        unmet(self.trace_sweep(self.sight_sweep(start, end, mask), start == end))
    }

    /// [`Self::sees`] on a submodel, as [`Self::trace_in_leaf`] sweeps it.
    pub fn sees_in_leaf(&self, leaf: &CLeaf, start: Vec3, end: Vec3, mask: u32) -> bool {
        unmet(self.sweep_leaf(self.sight_sweep(start, end, mask), leaf, start == end))
    }

    fn sight_sweep(&self, start: Vec3, end: Vec3, mask: u32) -> trace::Sweep {
        let floats = self.server_floats();
        let mut sw = trace::Sweep::new(start, end, Vec3::ZERO, Vec3::ZERO, mask, floats);
        sw.brush_eps = 0.0;
        sw
    }

    /// `CM_BoxTrace` on a submodel: the same sweep through `leaf` alone
    /// (a `cmodel_t`'s, `CM_TraceThroughLeaf`), or `CM_TestInLeaf` when
    /// `start == end`. The points are in the model's frame.
    pub fn trace_in_leaf(
        &self,
        leaf: &CLeaf,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
    ) -> ClipTrace {
        let sw = trace::Sweep::new(start, end, mins, maxs, mask, self.server_floats());
        self.sweep_leaf(sw, leaf, start == end)
    }

    fn sweep_leaf(&self, sw: trace::Sweep, leaf: &CLeaf, still: bool) -> ClipTrace {
        self.with_cx(sw, |cx, tr| {
            if still {
                cx.test_in_leaf(*leaf, tr);
            } else {
                cx.trace_in_leaf(*leaf, tr);
            }
        })
    }

    /// One trace over this map with its stamps.
    fn with_cx(
        &self,
        sw: trace::Sweep,
        f: impl FnOnce(&mut trace::Cx, &mut ClipTrace),
    ) -> ClipTrace {
        let mut tr = ClipTrace::clear();
        STAMPS.with(|s| {
            let mut stamps = s.borrow_mut();
            stamps.prepare(self);
            let mut cx = trace::Cx::new(self, &mut stamps, sw);
            f(&mut cx, &mut tr);
        });
        tr
    }

    /// `CM_BoxLeafnums` on model 0: the leaves the box `lo..hi` touches, front child first, at most
    /// 0x400. A map with indexed triangles lists them as 1.7's client does (`iw3mp.exe` 0x4f2c60;
    /// cod4-collision.md 3.5).
    pub fn box_leafs(&self, lo: Vec3, hi: Vec3) -> Vec<usize> {
        let floats = if self.indexed.is_some() {
            TraceFloats::Cod4Client
        } else {
            TraceFloats::Cod2
        };
        let mut out = Vec::new();
        if !self.nodes.is_empty() {
            trace::box_leafnums(self, lo, hi, 0, floats, &mut out);
        }
        out
    }

    /// `CM_PointContents` on model 0: the OR of the contents of every brush
    /// of the point's leaf that holds it. Triangles add nothing.
    pub fn point_contents(&self, p: Vec3) -> u32 {
        trace::point_contents(self, p)
    }

    /// `CM_PointContents` on a submodel: the brushes of its `leaf`.
    pub fn point_contents_in_leaf(&self, leaf: &CLeaf, p: Vec3) -> u32 {
        trace::leaf_contents(self, leaf, p)
    }

    /// Whether a material carries [`SURF_LADDER`]: every hit's flags are a material's.
    pub fn has_ladder(&self) -> bool {
        (self.materials.iter()).any(|&(surf, _)| surf & SURF_LADDER != 0)
    }

    /// The bounds of every brush with a side whose material carries
    /// [`SURF_LADDER`], what a climb's trace reads off the side it meets.
    pub fn ladder_boxes(&self) -> Vec<(Vec3, Vec3)> {
        let ladder = |m: u16| {
            self.materials
                .get(usize::from(m))
                .is_some_and(|&(surf, _)| surf & SURF_LADDER != 0)
        };
        self.brushes
            .iter()
            .filter(|b| {
                b.axial_material.iter().flatten().any(|&m| ladder(m))
                    || b.sides.iter().any(|&(_, m)| ladder(m))
            })
            .map(|b| (b.mins, b.maxs))
            .collect()
    }
}

impl WorldClip for ClipMap {
    fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> ClipTrace {
        ClipMap::trace(self, start, end, mins, maxs, mask)
    }

    fn point_contents(&self, p: Vec3) -> u32 {
        ClipMap::point_contents(self, p)
    }

    fn shot_mask(&self) -> u32 {
        MASK_SHOT
    }

    fn ladder_boxes(&self) -> Vec<(Vec3, Vec3)> {
        ClipMap::ladder_boxes(self)
    }

    fn has_ladder(&self) -> bool {
        ClipMap::has_ladder(self)
    }
}

/// The stamps that keep a trace from testing an edge, vertex or partition twice (retail's
/// `checkcount` arrays). A stamp is a trace number, so arrays sized for another map hold nothing
/// current.
#[derive(Default)]
struct Stamps {
    count: u32,
    edges: Vec<u32>,
    verts: Vec<u32>,
    parts: Vec<u32>,
}

impl Stamps {
    fn prepare(&mut self, map: &ClipMap) {
        self.count = self.count.wrapping_add(1);
        if self.count == 0 {
            self.edges.fill(0);
            self.verts.fill(0);
            self.parts.fill(0);
            self.count = 1;
        }
        let grow = |v: &mut Vec<u32>, n: usize| {
            if v.len() < n {
                v.resize(n, 0);
            }
        };
        grow(&mut self.edges, map.edges.len());
        grow(&mut self.verts, map.verts.len());
        grow(&mut self.parts, map.partitions.len());
    }
}

thread_local! {
    static STAMPS: RefCell<Stamps> = RefCell::new(Stamps::default());
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod walk_vectors;
