//! Contains routines ported from the Quake III Arena GPL source, Copyright (C) 1999-2005 Id Software, Inc..
//! See NOTICE.
//!
//! The query entry points: traces, position tests and contents.

use super::build::Volume;
use super::clip::{Capsule, Shape, capsule_sweep, clip_brush_box, clip_brush_capsule};
use super::masks::{CONTENTS_NODROP, CONTENTS_WATER, MASK_MISSILE_MOVE, MASK_PLAYERSOLID};
use super::reach::sweep;
use super::walk::TraceInput;
use super::{CollisionWorld, Prim, Pusher, Trace, cm_endpos, sv_trace_endpos};
use crate::contents::cod1::MASK_SHOT;
use crate::patch::Arith;
use glam::Vec3;

impl CollisionWorld {
    fn trace_world_clip(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
        trace: &mut Trace,
    ) {
        let Some(clip) = &self.world_clip else {
            return;
        };
        trace.take_clip(&clip.trace(start, end, mins, maxs, mask));
    }
}

impl CollisionWorld {
    /// A point trace against the water brushes alone, the mask 0x20 trace
    /// UO's `G_ExplodeMissile` finds the surface with: the nearest water
    /// side the segment enters, as a fraction of it, or `None`.
    pub fn water_trace(&self, start: Vec3, end: Vec3) -> Option<f32> {
        self.water_hit(start, end).map(|t| t.fraction)
    }

    /// [`Self::water_trace`] with the side it entered, its normal and surface flags, for
    /// `G_RunMissile`'s splash (docs/research/cod11-combat.md 12.1). A start inside water reads
    /// fraction 0.
    pub fn water_hit(&self, start: Vec3, end: Vec3) -> Option<Trace> {
        sweep(start, end, Vec3::ZERO, Vec3::ZERO);
        let mut trace = Trace::clear(end);
        for v in &self.water {
            if !(start.min(end).cmple(v.hi).all() && start.max(end).cmpge(v.lo).all()) {
                continue;
            }
            clip_brush_box(
                &mut trace,
                start,
                end,
                Vec3::ZERO,
                Vec3::ZERO,
                &v.planes,
                &v.side_flags,
                Prim::Brush(0),
                self.arith(),
                false,
            );
            if trace.fraction <= 0.0 {
                break;
            }
        }
        trace.endpos = start + (end - start) * trace.fraction;
        (trace.fraction < 1.0).then_some(trace)
    }

    /// The water brushes' half of a world trace whose mask holds [`CONTENTS_WATER`] (UO's prone
    /// check, 0x810031; coduo-movement.md 17.1). A water side that cuts the fraction, or a start
    /// inside water, leaves `hit` at `Prim::Clip(CONTENTS_WATER)`.
    pub fn clip_water(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, trace: &mut Trace) {
        let sweep = capsule_sweep(start, end, mins, maxs);
        let sphere = Capsule::of(mins, maxs).offset;
        let (lo, hi) = (start.min(end) + mins, start.max(end) + maxs);
        let before = trace.fraction;
        for v in &self.water {
            if !(lo.cmple(v.hi).all() && hi.cmpge(v.lo).all()) {
                continue;
            }
            let mut w = Trace::clear(end);
            clip_brush_capsule(
                &mut w,
                &sweep,
                sphere,
                &v.planes,
                &v.side_flags,
                Prim::Clip(CONTENTS_WATER),
                self.arith(),
                false,
            );
            if w.startsolid {
                trace.startsolid = true;
                trace.hit = Some(Prim::Clip(CONTENTS_WATER));
                if w.allsolid {
                    trace.allsolid = true;
                    trace.fraction = 0.0;
                    trace.surface_flags = 0;
                }
            } else if w.fraction < trace.fraction {
                trace.fraction = w.fraction;
                trace.normal = w.normal;
                trace.surface_flags = w.surface_flags;
                trace.hit = Some(Prim::Clip(CONTENTS_WATER));
            }
        }
        if trace.fraction < before {
            trace.copy = None;
            trace.endpos = cm_endpos(start, end, mins, maxs, trace.fraction, self.arith());
        }
    }

    /// `CM_PointContents` over the brushes that made it into the world: `CONTENTS_WATER`,
    /// [`CONTENTS_NODROP`], and the content flags of any solid brush that contains `p`.
    pub fn point_contents(&self, p: Vec3) -> u32 {
        sweep(p, p, Vec3::ZERO, Vec3::ZERO);
        let inside = |v: &Volume| {
            p.cmple(v.hi).all()
                && p.cmpge(v.lo).all()
                && v.planes.iter().all(|&(n, d)| n.dot(p) <= d)
        };
        let mut out = 0;
        if self.water.iter().any(inside) {
            out |= CONTENTS_WATER;
        }
        if self.nodrop.iter().any(inside) {
            out |= CONTENTS_NODROP;
        }
        if let Some(clip) = &self.world_clip {
            out |= clip.point_contents(p);
        }
        if self.world_root == u32::MAX {
            return out;
        }
        // The traces' BVH: pmove samples this on every step.
        out |= self.node_contents(self.world_root, p, false);
        if self.copies.any() {
            let copies = self.copies.read();
            for c in copies.iter().filter(|c| c.contents != 0) {
                out |= self.node_contents(self.world_root, c.to_local(p), true);
            }
        }
        if !self.poses.any() {
            return out;
        }
        let poses = self.poses.read();
        for (model, pose) in poses.iter() {
            if !(p.cmple(pose.hi).all() && p.cmpge(pose.lo).all()) || !self.model_linked(*model) {
                continue;
            }
            let span = self.model_span[*model];
            for brush in &self.brushes[span.brushes.0 as usize..span.brushes.1 as usize] {
                if brush.planes.iter().all(|&pl| {
                    let (n, d) = pose.plane(pl, span.origin);
                    n.dot(p) <= d
                }) {
                    out |= brush.content_flags;
                }
            }
        }
        out
    }

    /// The contents of the spawn-placed brushes under node `i` that hold `p`,
    /// model 0's alone when `world_only`.
    fn node_contents(&self, i: u32, p: Vec3, world_only: bool) -> u32 {
        let node = &self.nodes[i as usize];
        if !node.bounds.holds(p.into()) {
            return 0;
        }
        if node.count == 0 {
            return self.node_contents(node.first, p, world_only)
                | self.node_contents(node.second, p, world_only);
        }
        let first = node.first as usize;
        let mut out = 0;
        for (prim, bounds) in &self.prims[first..first + node.count as usize] {
            if let Prim::Brush(b) = prim
                && bounds.holds(p.into())
            {
                let brush = &self.brushes[*b as usize];
                if self.brush_linked(brush)
                    && self.brush_at_spawn(brush)
                    && (!world_only || brush.model == 0)
                    && brush.planes.iter().all(|&(n, d)| n.dot(p) <= d)
                {
                    out |= brush.content_flags;
                }
            }
        }
        out
    }

    /// [`Self::box_position_test`] against inline model 0 alone: `SV_Trace`'s world clip, which
    /// ends the trace at fraction 0 before any entity is walked (`cod_lnxded` 0x80916f4).
    pub fn world_box_position_test(&self, p: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> bool {
        self.position_walk(p, mins, maxs, mask, true).startsolid
    }

    fn position_walk(&self, p: Vec3, mins: Vec3, maxs: Vec3, mask: u32, world_only: bool) -> Trace {
        sweep(p, p, mins, maxs);
        let mut trace = Trace::clear(p);
        let capsule = Capsule::of(mins, maxs);
        self.trace_world_clip(p, p, mins, maxs, mask, &mut trace);
        self.walk_tree(
            TraceInput {
                world_only,
                boxed: true,
                ..TraceInput::new(p, p, mins, maxs, capsule, mask)
            },
            &mut trace,
        );
        trace
    }

    /// Whether a box at `p` is inside anything under `mask`, as `trap_Trace` with a still box reads
    /// it: brushes against the box, terrain and patches by their capsule position tests.
    /// `G_TryPushingEntity`'s test of a spot (game.mp 0x54b3b, docs/research/cod11-movers.md 20).
    pub fn box_position_test(&self, p: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> bool {
        let mut trace = self.position_walk(p, mins, maxs, mask, false);
        if trace.startsolid {
            return true;
        }
        let shape = Shape::Box(mins, maxs);
        if self.poses.any() {
            let poses = self.poses.read();
            if poses.iter().any(|(m, pose)| {
                self.model_linked(*m)
                    && self
                        .clip_model(*m, Some(pose), p, p, shape, mask)
                        .startsolid
            }) {
                return true;
            }
        }
        if self.copies.any() {
            let copies = self.copies.read();
            if copies.iter().filter(|c| c.contents & mask != 0).any(|c| {
                self.clip_copy(*c, p, p, mins, maxs, mask, true, false)
                    .startsolid
            }) {
                return true;
            }
        }
        self.trace_instances(p, p, shape, mask, None, &mut trace);
        trace.startsolid
    }

    /// `trap_Trace` / `trap_TraceCapsule` (`mins == maxs == ZERO` is a ray): never a static model,
    /// which `cod_lnxded` 0x80916f4 traces only on the locational syscall's flag.
    pub fn box_trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3) -> Trace {
        self.trace_with_mask(start, end, mins, maxs, MASK_PLAYERSOLID, false, None)
    }

    /// [`Self::box_trace`] under pmove's `tracemask`.
    pub fn move_trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        self.trace_with_mask(start, end, mins, maxs, mask, false, None)
    }

    /// A box sweep under `mask` that passes through `pusher`'s clip: a
    /// pushed body's sweep from where it stood to where the push puts it,
    /// which must not stop on the pusher it starts inside.
    pub fn box_trace_except(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
        pusher: Pusher,
    ) -> Trace {
        self.trace_with_mask(start, end, mins, maxs, mask, false, Some(pusher))
    }

    /// Bullet segment, retail's `trap_LocationalTrace`: [`MASK_SHOT`] (on a
    /// world with a clip, its [`WorldClip::shot_mask`](super::WorldClip::shot_mask)) and the static
    /// models.
    pub fn shot_trace(&self, start: Vec3, end: Vec3) -> Trace {
        let mask = self
            .world_clip
            .as_ref()
            .map_or(MASK_SHOT, |c| c.shot_mask());
        self.trace_with_mask(start, end, Vec3::ZERO, Vec3::ZERO, mask, true, None)
    }

    /// Whether [`Self::shot_trace`] reaches `end`: any contact answers, not the nearest.
    pub fn line_clear(&self, start: Vec3, end: Vec3) -> bool {
        let mask = (self.world_clip.as_ref()).map_or(MASK_SHOT, |c| c.shot_mask());
        let capsule = Capsule::of(Vec3::ZERO, Vec3::ZERO);
        let sw = TraceInput {
            stop: 1.0f32.next_down(),
            ..TraceInput::new(start, end, Vec3::ZERO, Vec3::ZERO, capsule, mask)
        };
        let mut trace = Trace::clear(end);
        if self.world_clip.is_some() {
            // CoD2's and CoD4's clip knows only the nearest. Most lines stop there, and a static
            // model costs more than all of it.
            if self.point_trace(start, end, mask, false).fraction < 1.0 {
                return false;
            }
            self.clip_statics(&sw, &mut trace);
            return trace.fraction >= 1.0;
        }
        sweep(start, end, Vec3::ZERO, Vec3::ZERO);
        self.tree_contact(&sw, &mut trace);
        if trace.fraction >= 1.0 {
            self.clip_statics(&sw, &mut trace);
        }
        if trace.fraction >= 1.0 {
            self.trace_moved(&sw, None, &mut trace);
        }
        trace.fraction >= 1.0
    }

    /// What an eye at `start` sees of the segment: [`Self::shot_trace`], and the drawn props a round
    /// flies through.
    pub fn sight_trace(&self, start: Vec3, end: Vec3) -> Trace {
        let shot = self.shot_trace(start, end);
        (self.unclipped.as_ref())
            .and_then(|p| p.static_trace(start, end, MASK_SHOT, shot.fraction))
            .unwrap_or(shot)
    }

    /// Whether [`Self::sight_trace`] reaches `end`.
    pub fn sight_clear(&self, start: Vec3, end: Vec3) -> bool {
        self.line_clear(start, end)
            && self
                .unclipped
                .as_ref()
                .is_none_or(|p| (p.static_trace(start, end, MASK_SHOT, 1.0)).is_none())
    }

    /// A point segment with any mask, with or without the static models:
    /// retail's `trap_Trace` on a zero box is one without them.
    pub fn point_trace(&self, start: Vec3, end: Vec3, mask: u32, statics: bool) -> Trace {
        self.trace_with_mask(start, end, Vec3::ZERO, Vec3::ZERO, mask, statics, None)
    }

    /// What a trace adds to a world pass that stopped at `limit`: the nearest
    /// submodel, world copy or model instance before it, on a world whose model 0
    /// is its [`WorldClip`](super::WorldClip).
    pub fn entity_trace(&self, start: Vec3, end: Vec3, mask: u32, limit: f32) -> Option<Trace> {
        self.clip_before(start, end, mask, limit, |sw, trace| {
            self.walk_tree(*sw, trace);
            self.trace_moved(sw, None, trace);
        })
    }

    /// The nearest static model a point segment meets before `limit`, where the world stopped it.
    pub fn static_trace(&self, start: Vec3, end: Vec3, mask: u32, limit: f32) -> Option<Trace> {
        self.clip_before(start, end, mask, limit, |sw, trace| {
            self.clip_statics(sw, trace)
        })
    }

    fn clip_before(
        &self,
        start: Vec3,
        end: Vec3,
        mask: u32,
        limit: f32,
        clip: impl FnOnce(&TraceInput, &mut Trace),
    ) -> Option<Trace> {
        sweep(start, end, Vec3::ZERO, Vec3::ZERO);
        let mut trace = Trace::clear(end);
        trace.fraction = limit;
        let capsule = Capsule::of(Vec3::ZERO, Vec3::ZERO);
        let sw = TraceInput::new(start, end, Vec3::ZERO, Vec3::ZERO, capsule, mask);
        clip(&sw, &mut trace);
        (trace.fraction < limit).then(|| {
            trace.endpos = sv_trace_endpos(start, end, trace.fraction, self.arith());
            trace
        })
    }

    /// A point segment against inline model 0 alone: `CM_BoxTrace` with model 0, which walks the
    /// world's tree from node 0 (CoDMP.exe 0x424961) where any other model walks its own leaf.
    pub fn world_point_trace(&self, start: Vec3, end: Vec3, mask: u32) -> Trace {
        sweep(start, end, Vec3::ZERO, Vec3::ZERO);
        let mut trace = Trace::clear(end);
        self.trace_world_clip(start, end, Vec3::ZERO, Vec3::ZERO, mask, &mut trace);
        self.walk_tree(
            TraceInput {
                world_only: true,
                ..TraceInput::new(
                    start,
                    end,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    Capsule::of(Vec3::ZERO, Vec3::ZERO),
                    mask,
                )
            },
            &mut trace,
        );
        trace.endpos = cm_endpos(
            start,
            end,
            Vec3::ZERO,
            Vec3::ZERO,
            trace.fraction,
            self.arith(),
        );
        trace
    }

    /// Whether a point segment passes inline model 0: `CM_SightTrace` with model 0 (CoDMP.exe
    /// 0x426130), brushes and patches by the sight tests (cod11-combat.md 14.8.1, 14.8.4).
    pub fn world_sight_clear(&self, start: Vec3, end: Vec3, mask: u32) -> bool {
        self.passes(start, end, mask, true)
    }

    /// Whether a point segment passes the brush entities of a world whose model 0 is its
    /// [`WorldClip`](super::WorldClip): `CM_TransformedBoxSightTrace` on each (CoD2 0x809d4ea into
    /// 0x805d328; cod2-combat.md 9.3).
    pub fn entity_sight_clear(&self, start: Vec3, end: Vec3, mask: u32) -> bool {
        self.passes(start, end, mask, false)
    }

    fn passes(&self, start: Vec3, end: Vec3, mask: u32, world_only: bool) -> bool {
        sweep(start, end, Vec3::ZERO, Vec3::ZERO);
        let capsule = Capsule::of(Vec3::ZERO, Vec3::ZERO);
        let sw = TraceInput {
            world_only,
            sight: true,
            stop: 1.0f32.next_down(),
            ..TraceInput::new(start, end, Vec3::ZERO, Vec3::ZERO, capsule, mask)
        };
        let mut trace = Trace::clear(end);
        self.tree_contact(&sw, &mut trace);
        if !world_only && trace.fraction >= 1.0 {
            self.trace_moved(&sw, None, &mut trace);
        }
        trace.fraction >= 1.0
    }

    /// [`Self::point_trace`] passing through `skip`'s clip: a trace whose
    /// pass entity is a brush model.
    pub fn point_trace_except(
        &self,
        start: Vec3,
        end: Vec3,
        mask: u32,
        statics: bool,
        skip: Option<Pusher>,
    ) -> Trace {
        self.trace_with_mask(start, end, Vec3::ZERO, Vec3::ZERO, mask, statics, skip)
    }

    /// `G_RunMissile`'s `trap_LocationalTrace`: [`MASK_MISSILE_MOVE`] and the static models
    /// (cod11-mantle.md, "Static models are clipped as a segment"; combat doc 12.3: a frag rests on
    /// a crate's mesh).
    pub fn missile_trace(&self, start: Vec3, end: Vec3) -> Trace {
        self.trace_with_mask(
            start,
            end,
            Vec3::ZERO,
            Vec3::ZERO,
            MASK_MISSILE_MOVE,
            true,
            None,
        )
    }

    /// [`Self::missile_trace`] as it runs while brush entity `entity`'s contents read 0.
    pub fn missile_trace_past(&self, start: Vec3, end: Vec3, entity: u32) -> Trace {
        let mut models = self.model_entity.iter();
        let model = models.position(|m| m.load(std::sync::atomic::Ordering::Relaxed) == entity);
        let skip = model.map_or(Pusher::Copy(entity), Pusher::Model);
        self.point_trace_except(start, end, MASK_MISSILE_MOVE, true, Some(skip))
    }

    /// `G_RunItem`'s and `G_BounceItem`'s sweep: the item's box as a capsule (`eFlags` 0x10 picks
    /// `trap_TraceCapsule`), with the static models (docs/research/cod11-items.md, section 8).
    pub fn item_trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        self.trace_with_mask(start, end, mins, maxs, mask, true, None)
    }

    /// `trap_Trace`'s box sweep, passing through `skip`'s clip: brushes take the box, terrain and
    /// patches the capsule ([`Capsule::wide`]; 0x80536c8). What a UO vehicle's slide and probes
    /// sweep.
    pub fn box_sweep(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
        skip: Option<Pusher>,
    ) -> Trace {
        self.trace_shape(start, end, mins, maxs, mask, false, skip, true)
    }

    pub(super) fn trace_with_mask(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
        statics: bool,
        skip: Option<Pusher>,
    ) -> Trace {
        self.trace_shape(start, end, mins, maxs, mask, statics, skip, false)
    }

    pub(super) fn trace_shape(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
        statics: bool,
        skip: Option<Pusher>,
        boxed: bool,
    ) -> Trace {
        if boxed {
            // A wide capsule's spheres can reach past the box's top and
            // floor ([`Capsule::wide`]).
            let (c, h) = ((mins + maxs) * 0.5, ((maxs - mins) * 0.5).max_element());
            sweep(start, end, c - 2.0 * h, c + 2.0 * h);
        } else {
            sweep(start, end, mins, maxs);
        }
        self.repeated(start, end, mins, maxs, mask, statics, skip, boxed, || {
            self.trace_swept(start, end, mins, maxs, mask, statics, skip, boxed)
        })
    }

    /// [`Self::trace_shape`] past its [`sweep`] record.
    fn trace_swept(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
        statics: bool,
        skip: Option<Pusher>,
        boxed: bool,
    ) -> Trace {
        let (skip_model, skip_copy) = match skip {
            Some(Pusher::Model(m)) => (Some(m), None),
            Some(Pusher::Copy(e)) => (None, Some(e)),
            None => (None, None),
        };
        let mut trace = Trace::clear(end);

        let capsule = if boxed {
            Capsule::wide(mins, maxs)
        } else {
            Capsule::of(mins, maxs)
        };
        self.trace_world_clip(start, end, mins, maxs, mask, &mut trace);
        let sw = TraceInput {
            skip: skip_model,
            boxed,
            ..TraceInput::new(start, end, mins, maxs, capsule, mask)
        };
        self.walk_tree(sw, &mut trace);
        // Retail's static clip writes its own end point (`cod_lnxded`
        // 0x8051a5b..0x8051ab9), as an entity's does.
        let world_fraction = trace.fraction;
        if statics {
            self.clip_statics(&sw, &mut trace);
        }
        self.trace_moved(&sw, skip_copy, &mut trace);
        let arith = self.arith();
        trace.endpos = if arith != Arith::Msvc && trace.fraction < world_fraction {
            sv_trace_endpos(start, end, trace.fraction, arith)
        } else {
            cm_endpos(start, end, mins, maxs, trace.fraction, arith)
        };
        trace
    }

    /// The half of a trace the tree does not hold: the posed submodels, the
    /// world copies and the model instances, if the walk goes on to them
    /// ([`Self::walks_entities`]).
    fn trace_moved(&self, sw: &TraceInput, skip_copy: Option<u32>, trace: &mut Trace) {
        if !self.walks_entities(trace) {
            return;
        }
        let TraceInput {
            start,
            end,
            mins,
            maxs,
            capsule,
            mask,
            skip,
            boxed,
            sight,
            ..
        } = *sw;
        let shape = if sight {
            Shape::Sight
        } else if boxed {
            Shape::Box(mins, maxs)
        } else {
            Shape::Capsule(capsule, mins, maxs)
        };
        self.trace_posed(start, end, shape, mask, skip, trace);
        self.trace_copies(start, end, shape, mask, skip_copy, trace);
        self.trace_instances(start, end, shape, mask, skip_copy, trace);
    }

    /// Whether a trace the world left at `world` goes on to the entities. `SV_Trace` walks none at
    /// fraction 0 (1.1d 0x80916f4, 1.5b 0x8099fd1, UO 0x809afc9, CoD2 0x809d884), nor does CoD2's
    /// cgame; 1.1's (0x300290b0), 1.5's (0x3002a420) and UO's (0x30035390) always go on.
    pub(crate) fn walks_entities(&self, world: &Trace) -> bool {
        self.arith() == Arith::Msvc || world.fraction > 0.0
    }
}

impl CollisionWorld {
    /// A one-line name for what a trace hit, for reports.
    pub fn describe(&self, prim: Prim) -> String {
        match prim {
            Prim::Brush(b) => {
                let br = &self.brushes[b as usize];
                format!(
                    "brush {} {} cf={:#x}",
                    br.bsp_index, br.material, br.content_flags
                )
            }
            Prim::Tri(t) => format!(
                "terrain tri {t} sf={:#x} cf={:#x}",
                self.tris_surf[t as usize], self.tris_contents[t as usize]
            ),
            Prim::Terrain(p) => format!("terrain partition {p}"),
            Prim::Patch(p) => {
                let patch = &self.patches[p as usize];
                format!(
                    "patch {} sf={:#x} cf={:#x}",
                    patch.index, patch.surface_flags, patch.content_flags
                )
            }
            Prim::Model(t) => {
                let mt = &self.model_tris[t as usize];
                format!(
                    "xmodel tri {t} cf={:#x} sf={:#x} at {:?} in its model's frame",
                    mt.contents, mt.surface_flags, mt.tri[0]
                )
            }
            Prim::Static(p) => format!("static model {p}"),
            Prim::Body(e) => format!("body {e}"),
            Prim::Clip(cf) => format!("world clip cf={cf:#x}"),
        }
    }
}
