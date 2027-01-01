//! The static models (`misc_model`) a locational trace clips after the
//! world: each placement one BVH prim, its surfaces walked in file order
//! (docs/research/cod11-combat.md 2.7.2).

use super::clip::{ModelSurf, clip_surfs, model_tri_box};
use super::walk::TraceInput;
use super::{BoxTree, CollisionWorld, ModelTri, Prim, Trace};
use crate::bounds::Bounds;
use crate::clipmap::ClipTrace;
use crate::treecheck::spend;
use glam::{Mat3, Vec3};
use std::ops::Range;
use std::sync::Arc;

/// The placed static models [`CollisionWorld::with_statics`] clips, each
/// model's surfaces stored once in its own frame.
#[derive(Clone, Default)]
pub struct StaticModels {
    /// Every model's collision triangles in the model's frame.
    pub tris: Vec<ModelTri>,
    /// Every model's surfaces, runs into `tris` in file order.
    pub surfs: Vec<ModelSurf>,
    pub placed: Vec<StaticModel>,
}

/// One `misc_model`: where it stands and which surfaces it clips.
#[derive(Clone, Debug)]
pub struct StaticModel {
    pub origin: Vec3,
    /// Model frame to world, `modelscale` in: the angles' axis with each
    /// row scaled, whose inverse retail stores (`cod_lnxded` 0x80514f1..
    /// 0x805155c).
    pub axis: Mat3,
    /// Into [`StaticModels::surfs`].
    pub surfs: Range<usize>,
}

impl StaticModels {
    /// World-space triangles, each its own placement, unculled by bounds:
    /// a clip a triangle at a time, for hand-built worlds.
    pub fn loose(tris: &[ModelTri]) -> Self {
        let mut out = StaticModels::default();
        for mt in tris {
            let [a, b, c] = mt.tri;
            if (b - a).cross(c - a).length_squared() < 1e-6 {
                continue;
            }
            let i = out.tris.len();
            out.tris.push(*mt);
            out.surfs.push(ModelSurf {
                tris: i..i + 1,
                rot: glam::Quat::IDENTITY,
                pos: Vec3::ZERO,
                mins: Vec3::NEG_INFINITY,
                maxs: Vec3::INFINITY,
            });
            out.placed.push(StaticModel {
                origin: Vec3::ZERO,
                axis: Mat3::IDENTITY,
                surfs: i..i + 1,
            });
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.placed.is_empty()
    }
}

/// A placement as the world keeps it.
#[derive(Clone, Debug)]
pub(super) struct StaticPlacement {
    origin: Vec3,
    /// World to model frame: retail's stored inverse (0x8063f38).
    to_model: Mat3,
    surfs: Range<usize>,
}

/// The most collision surfaces a map's placements may have, each model's once for each of its
/// placements: 3,018 on the map with the most.
const MAX_PLACED_SURFS: u64 = 1 << 24;

/// Each placement's BVH prim, boxing every surface's stored bounds (its
/// triangles where it has none), and the placements.
pub(super) fn static_prims(
    statics: &StaticModels,
) -> (Vec<(Prim, Vec3, Vec3)>, Vec<StaticPlacement>) {
    let mut prims = Vec::with_capacity(statics.placed.len());
    let mut placed = Vec::with_capacity(statics.placed.len());
    let mut left = MAX_PLACED_SURFS;
    for p in &statics.placed {
        if !spend(&mut left, p.surfs.len() as u64) {
            log::warn!(
                "the placed models have over {MAX_PLACED_SURFS} surfaces, the rest stop nothing"
            );
            break;
        }
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        let mut grow = |v: Vec3| {
            let w = p.axis * v + p.origin;
            lo = lo.min(w);
            hi = hi.max(w);
        };
        for s in &statics.surfs[p.surfs.clone()] {
            if s.mins.is_finite() && s.maxs.is_finite() {
                let to_model = s.rot.inverse();
                for corner in 0..8 {
                    let pick = |bit: u32, k: usize| {
                        if corner & bit == 0 {
                            s.mins[k]
                        } else {
                            s.maxs[k]
                        }
                    };
                    let c = Vec3::new(pick(1, 0), pick(2, 1), pick(4, 2));
                    grow(to_model * (c - s.pos));
                }
            } else {
                for mt in &statics.tris[s.tris.clone()] {
                    mt.tri.iter().for_each(|&v| grow(v));
                }
            }
        }
        if lo.cmpgt(hi).any() {
            continue;
        }
        prims.push((
            Prim::Static(placed.len() as u32),
            lo - Vec3::splat(0.25),
            hi + Vec3::splat(0.25),
        ));
        placed.push(StaticPlacement {
            origin: p.origin,
            to_model: p.axis.inverse(),
            surfs: p.surfs.clone(),
        });
    }
    (prims, placed)
}

/// A tree over each surface's triangles, none for a small one.
pub(super) fn tri_trees(statics: &StaticModels) -> Arc<[Option<BoxTree>]> {
    let tree = |s: &ModelSurf| {
        let tris = statics.tris.get(s.tris.clone())?;
        BoxTree::over_tris(tris.iter().map(model_tri_box))
    };
    statics.surfs.iter().map(tree).collect()
}

impl CollisionWorld {
    /// A hash of all the static pass clips: every model's triangles and
    /// surfaces and each placement. One toolchain gives one world the same
    /// value in every process; the bots' graphs on disk are keyed by it.
    pub fn statics_hash(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let bits = |v: Vec3| v.to_array().map(f32::to_bits);
        let mut h = DefaultHasher::new();
        for t in &self.model_tris {
            (t.tri.map(bits), t.contents, t.surface_flags).hash(&mut h);
        }
        for s in &self.static_surfs {
            let rot = s.rot.to_array().map(f32::to_bits);
            (&s.tris, rot, [s.pos, s.mins, s.maxs].map(bits)).hash(&mut h);
        }
        for p in &self.statics {
            let to_model = p.to_model.to_cols_array().map(f32::to_bits);
            (bits(p.origin), to_model, &p.surfs).hash(&mut h);
        }
        h.finish()
    }

    /// The static models' pass of a locational trace, after the world: each placement the segment
    /// reaches, nearest first (`cod_lnxded` 0x8051984). The surface gate reads the fraction the
    /// world and the models before it left (combat doc 2.7.2).
    pub(super) fn clip_statics(&self, sw: &TraceInput, trace: &mut Trace) {
        if self.models_root != u32::MAX {
            self.static_node(self.models_root, sw, trace);
        }
        if let Some(clip) = &self.world_clip {
            let mut t = ClipTrace {
                fraction: trace.fraction,
                ..ClipTrace::clear()
            };
            if clip.trace_static_models(sw.start, sw.end, sw.mask, sw.stop, &mut t) {
                trace.take_clip(&t);
            }
        }
    }

    fn static_node(&self, i: u32, sw: &TraceInput, trace: &mut Trace) {
        let meets = |b: &Bounds, fraction: f32| sw.reach(fraction).meets(b) && !sw.misses(b);
        let node = &self.nodes[i as usize];
        if trace.fraction <= sw.stop || !meets(&node.bounds, trace.fraction) {
            return;
        }
        if node.count > 0 {
            let first = node.first as usize;
            for &(prim, ref bounds) in &self.prims[first..first + node.count as usize] {
                if let Prim::Static(p) = prim
                    && meets(bounds, trace.fraction)
                {
                    self.clip_static(p as usize, sw, trace);
                }
            }
            return;
        }
        let along = |n: u32| (self.nodes[n as usize].mid - sw.start).dot(sw.end - sw.start);
        let (near, far) = if along(node.first) <= along(node.second) {
            (node.first, node.second)
        } else {
            (node.second, node.first)
        };
        self.static_node(near, sw, trace);
        self.static_node(far, sw, trace);
    }

    /// `SV_Trace` clips the static models after the world and before the entities, each taking only
    /// a nearer fraction, so a static model wins a tie with a submodel and loses one with model 0
    /// (bsp-ibsp59-format.md, "The leaf walk").
    fn clip_static(&self, p: usize, sw: &TraceInput, trace: &mut Trace) {
        let s = &self.statics[p];
        let (start, end) = (
            s.to_model * (sw.start - s.origin),
            s.to_model * (sw.end - s.origin),
        );
        let takes_tie = match trace.hit {
            Some(Prim::Brush(b)) => self.brushes[b as usize].model != 0,
            Some(Prim::Terrain(p)) => self.terrain_model[p as usize] != 0,
            Some(Prim::Patch(p)) => self.patches[p as usize].model != 0,
            _ => false,
        };
        let surfs = &self.static_surfs[s.surfs.clone()];
        let trees = &self.static_trees[s.surfs.clone()];
        if clip_surfs(
            trace,
            start,
            end,
            &self.model_tris,
            surfs,
            trees,
            &self.static_normals,
            sw.mask,
            sw.stop > 0.0,
            takes_tie,
        ) && s.to_model != Mat3::IDENTITY
        {
            // The hit's normal back through the inverse's transpose
            // (0x80663e4), then normalized (0x8065a38).
            trace.normal = (s.to_model.transpose() * trace.normal).normalize();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placed_surfaces_stop_at_their_budget() {
        let surf = ModelSurf {
            tris: 0..0,
            rot: glam::Quat::IDENTITY,
            pos: Vec3::ZERO,
            mins: Vec3::ZERO,
            maxs: Vec3::ONE,
        };
        let placed = StaticModel {
            origin: Vec3::ZERO,
            axis: Mat3::IDENTITY,
            surfs: 0..1 << 14,
        };
        let statics = StaticModels {
            tris: Vec::new(),
            surfs: vec![surf; 1 << 14],
            placed: vec![placed; 1500],
        };
        assert_eq!(static_prims(&statics).1.len(), 1 << 10);
    }
}
