//! What pmove traces against: the map plus the other players' capsules and
//! the boxes of solid models, retail's `SV_Trace` world-then-entities walk
//! (docs/research/cod11-player-clip.md).

use crate::collision::{CONTENTS_WATER, Capsule, CollisionWorld, Prim, Trace};
use crate::net::protocol::Cod1Wire;
use crate::patch::Arith;
use crate::pmshared::TouchList;
use crate::x87;
use glam::Vec3;
use std::cell::{Cell, RefCell};

pub use crate::contents::{CONTENTS_BODY, CONTENTS_CORPSE, MASK_DEADSOLID};
/// `SpectatorThink`'s `pm.tracemask` (0x3fbd8): no player clip, no bodies.
pub const MASK_SPECTATOR: u32 = 0x800011;
/// A body hit's backoff along the start normal (docs/research/cod11-player-clip.md 2.2, 9.1).
pub const BODY_RADIUS_EPS: f32 = 0.125;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub entity: u32,
    /// Feet, as `ps.origin`.
    pub origin: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
    pub contents: u32,
    /// `r.svFlags` 0x200, a player's; else the temp model is his box.
    pub capsule: bool,
}

impl Body {
    /// `SV_LinkEntity`'s packing (1.5b 0x8098e48, UO 0x8099dee). 1.1's (0x80908b0) takes
    /// `-mins.z`, the same for feet at the origin.
    pub fn pack_solid(mins: Vec3, maxs: Vec3) -> i32 {
        let x = (maxs.x as i32).clamp(1, 255);
        let zd = ((1.0 - mins.z) as i32).clamp(1, 255);
        let zu = ((maxs.z + 32.0) as i32).clamp(1, 255);
        zu << 16 | zd << 8 | x
    }

    /// `CG_ClipMoveToEntities`' decode: 1.5's and UO's cgame (0x300350d0) take the packed unit off
    /// the feet again, 1.1's (0x30028df0) does not.
    pub fn from_solid(
        p: &Cod1Wire,
        entity: u32,
        origin: Vec3,
        solid: i32,
        contents: u32,
        capsule: bool,
    ) -> Body {
        let x = (solid & 255) as f32;
        let zd = ((solid >> 8) & 255) - i32::from(!p.is_v1());
        let zu = ((solid >> 16) & 255) as f32 - 32.0;
        Body {
            entity,
            origin,
            mins: Vec3::new(-x, -x, -zd as f32),
            maxs: Vec3::new(x, x, zu),
            contents,
            capsule,
        }
    }
}

/// A linked entity's own box as `SV_PointContents` tests it: the server's
/// point contents meet entities, the client's do not. Only United
/// Offensive's `trigger_mount` is handed in (docs/research/coduo-movement.md 11).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContentsBox {
    pub mins: Vec3,
    pub maxs: Vec3,
    pub contents: u32,
}

impl ContentsBox {
    pub fn contents_at(boxes: &[ContentsBox], p: Vec3) -> u32 {
        boxes
            .iter()
            .filter(|b| p.cmpge(b.mins).all() && p.cmple(b.maxs).all())
            .fold(0, |c, b| c | b.contents)
    }
}

/// What one `Pmove` keeps across its steps (docs/research/cod11-player-clip.md 13): `pm->tracemask`
/// once [`MoveWorld::pm_trace`] dropped the bodies from it, and `pm->touchents`. One per cmd,
/// handed to every step's world through [`MoveWorld::in_pmove`].
#[derive(Debug, Default)]
pub struct Pm {
    bodies_off: Cell<bool>,
    touched: RefCell<TouchList>,
}

impl Pm {
    /// [`TouchList::add`].
    pub fn add_touch(&self, entity: u32) {
        self.touched.borrow_mut().add(entity);
    }

    /// The touch list in the order the move first met each entity.
    pub fn touched(&self) -> Vec<u32> {
        self.touched.borrow().clone().into_vec()
    }
}

/// An entity linked as a temp box model that a move clips: its absolute
/// box and contents. CoD2's mantle block (cod2-movement.md 9).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipBox {
    pub entity: u32,
    /// `r.ownerNum`: the mover it lets through (`SV_ClipMoveToEntities`).
    pub owner: u32,
    pub mins: Vec3,
    pub maxs: Vec3,
    pub contents: u32,
}

#[derive(Clone, Copy)]
pub struct MoveWorld<'a> {
    pub world: &'a CollisionWorld,
    pub bodies: &'a [Body],
    /// The mover's own entity, never clipped.
    pub pass: u32,
    /// Entity boxes the point contents add; empty on the client.
    pub boxes: &'a [ContentsBox],
    /// The `Pmove` this world serves, if any.
    pub pm: Option<&'a Pm>,
    /// Box entities the traces clip, after the bodies.
    pub clip_boxes: &'a [ClipBox],
    /// Records every trace and point contents, or answers them instead of
    /// the world ([`crate::tracetape`]).
    pub tape: Option<&'a crate::tracetape::Tape>,
}

impl<'a> MoveWorld<'a> {
    pub fn bare(world: &'a CollisionWorld) -> MoveWorld<'a> {
        MoveWorld {
            world,
            bodies: &[],
            pass: u32::MAX,
            boxes: &[],
            pm: None,
            clip_boxes: &[],
            tape: None,
        }
    }

    pub fn new(world: &'a CollisionWorld, bodies: &'a [Body], pass: u32) -> MoveWorld<'a> {
        MoveWorld {
            world,
            bodies,
            pass,
            boxes: &[],
            pm: None,
            clip_boxes: &[],
            tape: None,
        }
    }

    /// The same world clipping `clip_boxes` too.
    pub fn with_clip_boxes(self, clip_boxes: &'a [ClipBox]) -> MoveWorld<'a> {
        MoveWorld { clip_boxes, ..self }
    }

    /// The same world with entity boxes in its point contents.
    pub fn with_boxes(self, boxes: &'a [ContentsBox]) -> MoveWorld<'a> {
        MoveWorld { boxes, ..self }
    }

    /// The same world traced through `tape`.
    pub fn with_tape(self, tape: &'a crate::tracetape::Tape) -> MoveWorld<'a> {
        MoveWorld {
            tape: Some(tape),
            ..self
        }
    }

    /// The same world serving `pm`'s `Pmove`.
    pub fn in_pmove(self, pm: &'a Pm) -> MoveWorld<'a> {
        MoveWorld {
            pm: Some(pm),
            ..self
        }
    }

    /// `pm->tracemask` as `mask` once this `Pmove`'s [`Self::pm_trace`]
    /// dropped the bodies from it: what `PM_GroundTraceMissed` traces under.
    pub fn pm_mask(&self, mask: u32) -> u32 {
        if self.pm.is_some_and(|pm| pm.bodies_off.get()) {
            mask & !CONTENTS_BODY
        } else {
            mask
        }
    }

    /// 1.5's and UO's `PM_trace` (1.5b 0x1e738, UO 0x23174; docs/research/cod11-player-clip.md 13):
    /// a trace that starts inside a body lists it as touched, drops bodies from the mask for the
    /// rest of the `Pmove` and runs again.
    pub fn pm_trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        let mask = self.pm_mask(mask);
        let t = self.box_trace(start, end, mins, maxs, mask);
        let body = match t.hit {
            Some(Prim::Body(e)) if t.startsolid => e,
            _ => return t,
        };
        if !self
            .bodies
            .iter()
            .any(|b| b.entity == body && b.contents & CONTENTS_BODY != 0)
        {
            return t;
        }
        if let Some(pm) = self.pm {
            pm.add_touch(body);
            pm.bodies_off.set(true);
        }
        self.box_trace(start, end, mins, maxs, mask & !CONTENTS_BODY)
    }

    /// Whether a ladder trace from here can change the move: the map has a ladder, or 1.5's and
    /// UO's [`Self::pm_trace`] (`v15`) may note a body it starts in. A taped move keeps its queries.
    pub fn traces_ladders(&self, v15: bool) -> bool {
        self.world.has_ladder() || v15 && !self.bodies.is_empty() || self.tape.is_some()
    }

    /// `PM_AddTouchEnt` of what `t` stopped on, when a `Pmove` listens.
    pub fn touch(&self, t: &Trace) {
        if let Some(pm) = self.pm {
            pm.add_touch(self.entity_num(t));
        }
    }

    pub fn box_trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        let live = || self.live_trace(start, end, mins, maxs, mask, false);
        match self.tape {
            None => live(),
            Some(tape) => crate::tracetape::cod1::trace(
                tape,
                start,
                end,
                mins,
                maxs,
                mask,
                self.pass,
                live,
                |t| self.entity_num(t),
            ),
        }
    }

    /// `CG_Trace` (1.1 cgame 0x30029030, UO 0x30035310), which passes the capsule argument 0: its
    /// box, not its capsule, meets brushes and players (CoDUOMP.exe 0x427a50; cod11-player-clip.md 2.6).
    pub fn cg_trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        self.live_trace(start, end, mins, maxs, mask, true)
    }

    fn live_trace(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
        boxes: bool,
    ) -> Trace {
        let mut t = match boxes {
            true => (self.world).box_sweep(start, end, mins, maxs, mask, None),
            false => self.world.move_trace(start, end, mins, maxs, mask),
        };
        // A sweep that starts in water reads water, whatever it stops on (coduo-movement.md 17.1).
        let in_water = || {
            let still = (self.world).move_trace(start, start, mins, maxs, CONTENTS_WATER);
            still.startsolid
        };
        if mask & CONTENTS_WATER != 0 && t.startsolid && in_water() {
            t.hit = Some(Prim::Clip(CONTENTS_WATER));
        }
        if !self.world.walks_entities(&t) {
            return t;
        }
        let world_fraction = t.fraction;
        let arith = self.world.arith();
        // Broad phase: the backoff only ever shortens a real hit and startsolid needs overlap, so a
        // body off the padded swept box cannot be hit.
        const PAD: Vec3 = Vec3::splat(1.0);
        let swept_min = start.min(end) + mins - PAD;
        let swept_max = start.max(end) + maxs + PAD;
        for b in self.bodies {
            if b.entity == self.pass || b.contents & mask == 0 || t.allsolid {
                continue;
            }
            let b_min = b.origin + b.mins - PAD;
            let b_max = b.origin + b.maxs + PAD;
            if b_max.cmplt(swept_min).any() || b_min.cmpgt(swept_max).any() {
                continue;
            }
            if boxes || !b.capsule {
                let (lo, hi) = (b.origin + b.mins, b.origin + b.maxs);
                crate::collision::clip_entity_box(
                    &mut t, start, end, mins, maxs, lo, hi, b.contents, b.entity, arith,
                );
                continue;
            }
            let hit = match arith {
                Arith::Kept => kept::clip_capsule(start, end, mins, maxs, b, false),
                Arith::Stored => stored::clip_capsule(start, end, mins, maxs, b),
                Arith::Msvc => body_trace(start, end, mins, maxs, b),
            };
            t.take_entity(hit, arith);
        }
        for b in self.clip_boxes {
            if b.entity == self.pass || b.owner == self.pass || b.contents & mask == 0 {
                continue;
            }
            if (b.maxs + PAD).cmplt(swept_min).any() || (b.mins - PAD).cmpgt(swept_max).any() {
                continue;
            }
            crate::collision::clip_entity_box(
                &mut t, start, end, mins, maxs, b.mins, b.maxs, b.contents, b.entity, arith,
            );
        }
        // `SV_Trace` recomputes the end point only when an entity cut the world's fraction, in one
        // rounding (`cod_lnxded` 0x8091a06-0x8091a51).
        if t.fraction < world_fraction {
            let f = f64::from(t.fraction);
            let lerp = |s: f32, e: f32| (f64::from(s) + (f64::from(e) - f64::from(s)) * f) as f32;
            t.endpos = Vec3::new(
                lerp(start.x, end.x),
                lerp(start.y, end.y),
                lerp(start.z, end.z),
            );
        }
        t
    }

    /// The world's contents at `p` and those of every [`ContentsBox`]
    /// holding it.
    pub fn point_contents(&self, p: Vec3) -> u32 {
        let live = || self.world.point_contents(p) | ContentsBox::contents_at(self.boxes, p);
        match self.tape {
            None => live(),
            Some(tape) => crate::tracetape::cod1::contents(tape, p, live),
        }
    }

    pub fn entity_num(&self, t: &Trace) -> u32 {
        self.world.entity_num(t)
    }
}

/// A capsule sweep against `body`'s capsule alone, the transformed trace
/// against a temp capsule model that the UO cgame's flame chunks run on
/// the local player (docs/research/coduo-diff.md 19.3, "Chunks against bodies").
pub fn body_trace(start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, body: &Body) -> Trace {
    let mut t = Trace::clear(end);
    clip_capsule(
        &mut t,
        start,
        end,
        Capsule::of(mins, maxs),
        (maxs - mins).z * 0.5,
        body,
    );
    t.endpos = start.lerp(end, t.fraction);
    t
}

/// A capsule sweep against `body`'s temp capsule model, clipped into `t` as `SV_ClipMoveToEntities`
/// does, in the kept arm's float model under 1.5b's dispatch. CoD4 1.7's server traces another
/// client so (`CM_Trace`'s temp box arm, `cod4_lnxded` 0x811d29c, docs/research/cod4-pmove.md 15).
pub fn clip_body_kept(t: &mut Trace, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, body: &Body) {
    let hit = kept::clip_capsule(start, end, mins, maxs, body, true);
    t.take_entity(hit, Arith::Kept);
}

/// The mover's centre swept through the Minkowski sum of the two capsules (docs/research/cod11-player-clip.md 2.2).
fn clip_capsule(t: &mut Trace, start: Vec3, end: Vec3, mover: Capsule, hh_m: f32, b: &Body) {
    let c = start + mover.center;
    let c_end = end + mover.center;
    let r_m = mover.radius;

    let bc = Capsule::of(b.mins, b.maxs);
    let o = b.origin + bc.center;
    let top = o + bc.offset;
    let bottom = o - bc.offset;
    let hh_b = (b.maxs - b.mins).z * 0.5;

    let r = bc.radius + r_m;
    let h = hh_b + hh_m - r;
    if h > 0.0 {
        trace_cylinder(t, c, c_end, o, r, h, b.entity);
    }
    // Each mover sphere meets the body's opposite one: bottom on top, top on bottom.
    trace_sphere(t, c - mover.offset, c_end - mover.offset, top, r, b.entity);
    trace_sphere(
        t,
        c + mover.offset,
        c_end + mover.offset,
        bottom,
        r,
        b.entity,
    );
}

/// Retail's cylinder, `cod_lnxded` 0x8055980, half height `h` about `o` (docs/research/cod11-player-clip.md 2.2).
fn trace_cylinder(t: &mut Trace, start: Vec3, end: Vec3, o: Vec3, r: f32, h: f32, entity: u32) {
    let rel = (start - o).with_z(0.0);
    let c = rel.length_squared() - r * r;
    if (start.z - o.z).abs() <= h && c <= 0.0 {
        let end_inside = (end.z - o.z).abs() <= h;
        set_startsolid(t, entity, rel, end_inside);
        return;
    }
    let delta = (end - start).with_z(0.0);
    let Some((f0, f)) = backed_off_root(rel, delta, c) else {
        return;
    };
    if f >= t.fraction || (start.lerp(end, f0).z - o.z).abs() > h {
        return;
    }
    t.fraction = f.max(0.0);
    t.normal = rel.normalize_or_zero();
    t.surface_flags = 0;
    t.hit = Some(Prim::Body(entity));
}

/// Retail's sphere, `cod_lnxded` 0x8055794 (docs/research/cod11-player-clip.md 2.2).
fn trace_sphere(t: &mut Trace, start: Vec3, end: Vec3, o: Vec3, r: f32, entity: u32) {
    let rel = start - o;
    let c = rel.length_squared() - r * r;
    if c <= 0.0 {
        let end_inside = (end - o).length_squared() <= r * r;
        set_startsolid(t, entity, rel, end_inside);
        return;
    }
    let Some((_, f)) = backed_off_root(rel, end - start, c) else {
        return;
    };
    if f >= t.fraction {
        return;
    }
    t.fraction = f.max(0.0);
    t.normal = rel.normalize_or_zero();
    t.surface_flags = 0;
    t.hit = Some(Prim::Body(entity));
}

/// `(raw, backed off)` entry roots, `None` unless closing and hitting; the second may be negative.
fn backed_off_root(rel: Vec3, delta: Vec3, c: f32) -> Option<(f32, f32)> {
    let b = rel.dot(delta);
    if b >= 0.0 {
        return None;
    }
    let a = delta.length_squared();
    let disc = b * b - a * c;
    if disc < 0.0 {
        return None;
    }
    let f0 = (-b - disc.sqrt()) / a;
    Some((f0, f0 + BODY_RADIUS_EPS * rel.length() / b))
}

/// A start inside the bare radius (docs/research/cod11-player-clip.md 2.2).
fn set_startsolid(t: &mut Trace, entity: u32, rel: Vec3, end_inside: bool) {
    t.startsolid = true;
    t.fraction = 0.0;
    t.normal = rel.normalize_or_zero();
    t.hit = Some(Prim::Body(entity));
    if end_inside {
        t.allsolid = true;
    }
}

/// One capsule clip in the body's frame (`traceWork_t`) and what it found so far.
struct Work {
    start: Vec3,
    end: Vec3,
    /// tw+0x18, stored by `CM_Trace`.
    delta: Vec3,
    /// tw+0x24, `deltaLenSq`, stored.
    a: f32,
    /// tw+0xf8 and +0xfc, the mover's radius and half height.
    r_m: f32,
    hh_m: f32,
    fraction: f32,
    normal: Vec3,
    hit: bool,
    startsolid: bool,
    allsolid: bool,
}

/// The primitives, where the float models differ. Each is `false` on a hit or a start inside.
trait Prims {
    /// The mover's sphere from `s` to `e` against the body's at `o`.
    fn sphere(tw: &mut Work, s: Vec3, e: Vec3, o: Vec3, r: f32) -> bool;
    /// The mover's centre against the body's upright cylinder about `o`, half height `h`.
    fn cylinder(tw: &mut Work, o: Vec3, h: f32, r: f32) -> bool;
}

fn up(p: Vec3, dz: f32) -> Vec3 {
    Vec3::new(p.x, p.y, p.z + dz)
}

/// The body's temp capsule model from its own bounds: centre, half the cylinder, radius.
fn body_capsule(b: &Body) -> (Vec3, f32, f32) {
    let c = ((b.mins.as_dvec3() + b.maxs.as_dvec3()) * 0.5).as_vec3();
    let sym = b.maxs - c;
    let radius = if sym.x > sym.z { sym.z } else { sym.x };
    (c, sym.z - radius, radius)
}

impl Work {
    /// `CM_TransformedBoxTrace` (1.5b 0x805b366, UO 0x805b19a; 1.1d 0x80568d8) and `CM_Trace`
    /// (0x805aba1, UO 0x805a9d5; 1.1d 0x8056310), each step stored.
    fn new(start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, b: &Body) -> Work {
        // The mover's box made symmetric about its centre, its points shifted there and then
        // into the body's frame.
        let off = ((mins.as_dvec3() + maxs.as_dvec3()) * 0.5).as_vec3();
        let half = maxs - off;
        let s = (start + off) - b.origin;
        let e = (end + off) - b.origin;
        let delta = e - s;
        Work {
            start: s,
            end: e,
            delta,
            a: x87::dot(delta, delta) as f32,
            r_m: if half.x > half.z { half.z } else { half.x },
            hh_m: half.z,
            fraction: 1.0,
            normal: Vec3::ZERO,
            hit: false,
            startsolid: false,
            allsolid: false,
        }
    }

    /// The mover's two sphere centres off its capsule's.
    fn off_m(&self) -> f32 {
        self.hh_m - self.r_m
    }

    /// 1.5b 0x805a181: a start wholly above the body's top sphere, or below its bottom, tries
    /// that sphere first and stops there on a hit or a move away.
    fn dispatch<P: Prims>(&mut self, b: &Body) {
        let off_m = self.off_m();
        let (st, sb) = (up(self.start, off_m), up(self.start, -off_m));
        let (et, eb) = (up(self.end, off_m), up(self.end, -off_m));
        let (c, offs, radius) = body_capsule(b);
        let top = up(c, offs);
        let bottom = up(c, -offs);
        if sb.z > top.z {
            if !P::sphere(self, sb, eb, top, radius) || self.delta.z >= 0.0 {
                return;
            }
        } else if bottom.z > st.z
            && (!P::sphere(self, st, et, bottom, radius) || 0.0 >= self.delta.z)
        {
            return;
        }
        if !P::cylinder(self, c, offs, radius) {
            return;
        }
        if eb.z > top.z {
            if top.z >= sb.z {
                P::sphere(self, sb, eb, top, radius);
            }
        } else if bottom.z > et.z && st.z >= bottom.z {
            P::sphere(self, st, et, bottom, radius);
        }
    }

    fn trace(&self, end: Vec3, entity: u32) -> Trace {
        let mut t = Trace::clear(end);
        if self.hit {
            t.fraction = self.fraction;
            t.normal = self.normal;
            t.startsolid = self.startsolid;
            t.allsolid = self.allsolid;
            t.hit = Some(Prim::Body(entity));
        }
        t
    }
}

/// 1.1d's capsule through capsule, rounded as its x87 code rounds: `CM_TransformedBoxTrace`
/// (`cod_lnxded` 0x80568d8), `CM_Trace` (0x8056310), the sphere and cylinder (0x8055794, 0x8055980;
/// docs/research/cod11-player-clip.md 2.4).
mod kept {
    use super::{BODY_RADIUS_EPS, Body, Prims, Work, body_capsule, up};
    use crate::collision::Trace;
    use crate::x87;
    use glam::{DVec3, Vec3};

    /// `dispatch` picks the primitives off the z relation as 1.5b's and
    /// CoD4's dispatchers do ([`super::stored`]); 1.1d tries all three.
    pub(super) fn clip_capsule(
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        b: &Body,
        dispatch: bool,
    ) -> Trace {
        let mut tw = Work::new(start, end, mins, maxs, b);
        if dispatch {
            // `cod4_lnxded` 0x811d29c..0x811dc95, as 1.5b's 0x805a181.
            tw.dispatch::<Kept>(b);
        } else {
            let (c, h, r) = body_capsule(b);
            let off_m = tw.off_m();
            let (s, e) = (tw.start, tw.end);
            Kept::cylinder(&mut tw, c, h, r);
            // Each mover sphere meets the body's opposite one.
            Kept::sphere(&mut tw, up(s, -off_m), up(e, -off_m), up(c, h), r);
            Kept::sphere(&mut tw, up(s, off_m), up(e, off_m), up(c, -h), r);
        }
        tw.trace(end, b.entity)
    }

    fn start_solid(tw: &mut Work, rel: Vec3, allsolid: bool) {
        tw.fraction = 0.0;
        tw.normal = x87::normalize(rel);
        tw.hit = true;
        tw.startsolid = true;
        tw.allsolid |= allsolid;
    }

    /// The backed-off entry root (0x80558d5-0x8055942, 0x8055b0d-0x8055bbb): the raw root is
    /// stored, the 0.125 backoff along the start normal added on the stack. `None` when no nearer
    /// than the fraction so far.
    fn root(tw: &Work, rel: Vec3, b: f64, disc: f64, a: f64) -> Option<(f64, f64)> {
        let len = f64::from(x87::dot(rel, rel).sqrt() as f32);
        let back = len * f64::from(BODY_RADIUS_EPS) / b;
        let f0 = f64::from(((-b - disc.sqrt()) / a) as f32);
        let f = f0 + back;
        (f < f64::from(tw.fraction)).then_some((f, back))
    }

    fn store(tw: &mut Work, f: f64, rel: Vec3) {
        tw.fraction = if f > 0.0 { f as f32 } else { 0.0 };
        tw.normal = x87::normalize(rel);
        tw.hit = true;
        // A backoff below 0 takes a later sweep past an earlier start inside.
        tw.startsolid = false;
        tw.allsolid = false;
    }

    pub(super) struct Kept;

    impl Prims for Kept {
        /// 0x8055794, the summed radius squared and stored.
        fn sphere(tw: &mut Work, s: Vec3, e: Vec3, o: Vec3, r: f32) -> bool {
            let rel = s.as_dvec3() - o.as_dvec3();
            let rel_f = rel.as_vec3();
            let rr = ((f64::from(r) + f64::from(tw.r_m)).powi(2)) as f32;
            let c = (rel.x * rel.x + rel.y * rel.y) + rel.z * rel.z - f64::from(rr);
            if c <= 0.0 {
                let d = e.as_dvec3() - o.as_dvec3();
                let inside = (d.x * d.x + d.y * d.y) + d.z * d.z <= f64::from(rr);
                start_solid(tw, rel_f, inside);
                return false;
            }
            let dl = tw.delta.as_dvec3();
            let b = rel.z * dl.z + (rel.x * dl.x + rel.y * dl.y);
            if b >= 0.0 {
                return true;
            }
            let a = f64::from(tw.a);
            let disc = b * b - a * c;
            if disc < 0.0 {
                return true;
            }
            let Some((f, _)) = root(tw, rel_f, b, disc, a) else {
                return true;
            };
            store(tw, f, rel_f);
            false
        }

        /// 0x8055980. The squared summed radius and the squared delta stay on the stack.
        fn cylinder(tw: &mut Work, o: Vec3, h: f32, r: f32) -> bool {
            let (s, e) = (tw.start, tw.end);
            let rel = s.as_dvec3() - o.as_dvec3();
            let rel_f = rel.as_vec3();
            let big_r = f64::from(r) + f64::from(tw.r_m);
            let c = (rel.y * rel.y + rel.x * rel.x) - big_r * big_r;
            let span = f64::from(h) + (f64::from(tw.hh_m) - f64::from(tw.r_m));
            let flat = Vec3::new(rel_f.x, rel_f.y, 0.0);
            if c <= 0.0 {
                if span < rel.z || -span > rel.z {
                    return true;
                }
                let ez = f64::from(e.z) - f64::from(o.z);
                let inside = ez <= span && ez >= f64::from(-span as f32);
                start_solid(tw, flat, inside);
                return false;
            }
            let dl = DVec3::new(f64::from(tw.delta.x), f64::from(tw.delta.y), 0.0);
            let b = rel.y * dl.y + rel.x * dl.x;
            if b >= 0.0 {
                return true;
            }
            let a = dl.y * dl.y + dl.x * dl.x;
            let disc = b * b - a * c;
            if disc < 0.0 {
                return true;
            }
            let Some((f, back)) = root(tw, flat, b, disc, a) else {
                return true;
            };
            let z = f64::from(s.z) + (f - back) * f64::from(tw.delta.z) - f64::from(o.z);
            if z > span || -span > z {
                return true;
            }
            store(tw, f, flat);
            false
        }
    }
}

/// 1.5b's and UO's, every float variable stored (docs/research/cod11-player-clip.md 2.5): the
/// dispatcher (1.5b 0x805a181, UO `coduo_lnxded` 0x8059fb5), its sphere (0x8059bb2, UO 0x80599e6)
/// and cylinder (0x8059e37, UO 0x8059c6b), whose hit ends the dispatch.
mod stored {
    use super::{BODY_RADIUS_EPS, Body, Prims, Work};
    use crate::collision::Trace;
    use crate::x87;
    use glam::Vec3;

    pub(super) fn clip_capsule(start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, b: &Body) -> Trace {
        let mut tw = Work::new(start, end, mins, maxs, b);
        tw.dispatch::<Stored>(b);
        tw.trace(end, b.entity)
    }

    /// The start inside: fraction 0, the normal `rel` normalized.
    fn start_solid(tw: &mut Work, rel: Vec3, allsolid: bool) {
        tw.fraction = 0.0;
        tw.startsolid = true;
        tw.normal = x87::normalize2_stored(rel);
        tw.hit = true;
        tw.allsolid |= allsolid;
    }

    /// A hit at the backed-off root `f`, clamped at 0.
    fn take(tw: &mut Work, f: f32, n: Vec3) {
        tw.fraction = if f > 0.0 { f } else { 0.0 };
        tw.normal = n;
        tw.hit = true;
    }

    /// `VectorNormalize2` (1.5b 0x8066a90): the normal and the length,
    /// each stored.
    fn normalize2(v: Vec3) -> (Vec3, f32) {
        let len = f64::from(x87::dot(v, v) as f32).sqrt() as f32;
        (x87::normalize2_stored(v), len)
    }

    /// `(-b - sqrt(disc)) / a`, stored.
    fn raw_root(b: f32, disc: f32, a: f32) -> f32 {
        ((-f64::from(b) - f64::from(disc).sqrt()) / f64::from(a)) as f32
    }

    pub(super) struct Stored;

    impl Prims for Stored {
        /// 0x8059bb2.
        fn sphere(tw: &mut Work, s: Vec3, e: Vec3, o: Vec3, r: f32) -> bool {
            let rel = s - o;
            let sum = f64::from(r) + f64::from(tw.r_m);
            let rr = (sum * sum) as f32;
            let c = (x87::dot(rel, rel) - f64::from(rr)) as f32;
            if 0.0 >= c {
                let rel2 = e - o;
                start_solid(tw, rel, f64::from(rr) >= x87::dot(rel2, rel2));
                return false;
            }
            let b = x87::dot(tw.delta, rel) as f32;
            if b >= 0.0 {
                return true;
            }
            let a = tw.a;
            let disc = (f64::from(b) * f64::from(b) - f64::from(a) * f64::from(c)) as f32;
            if 0.0 > disc {
                return true;
            }
            let (n, len) = normalize2(rel);
            let f0 = raw_root(b, disc, a);
            let f =
                (f64::from(f0) + f64::from(len) * f64::from(BODY_RADIUS_EPS) / f64::from(b)) as f32;
            if tw.fraction > f {
                take(tw, f, n);
                return false;
            }
            true
        }

        /// 0x8059e37: in the plane, the half span `h` plus the mover's half height less its radius.
        fn cylinder(tw: &mut Work, o: Vec3, h: f32, r: f32) -> bool {
            let rel = tw.start - o;
            let sum = f64::from(r) + f64::from(tw.r_m);
            let rr = (sum * sum) as f32;
            let rx = f64::from(rel.x);
            let ry = f64::from(rel.y);
            let c = ((rx * rx + ry * ry) - f64::from(rr)) as f32;
            let span = || ((f64::from(tw.hh_m) - f64::from(tw.r_m)) + f64::from(h)) as f32;
            if 0.0 >= c {
                let span = span();
                if rel.z > span || -span > rel.z {
                    return true;
                }
                let ez = tw.end.z - o.z;
                start_solid(tw, rel.with_z(0.0), span >= ez && ez >= -span);
                return false;
            }
            let (dx, dy) = (f64::from(tw.delta.x), f64::from(tw.delta.y));
            let b = (dx * rx + dy * ry) as f32;
            if b >= 0.0 {
                return true;
            }
            let a = (dx * dx + dy * dy) as f32;
            let disc = (f64::from(b) * f64::from(b) - f64::from(a) * f64::from(c)) as f32;
            if 0.0 > disc {
                return true;
            }
            let (n, len) = normalize2(rel.with_z(0.0));
            let back = (f64::from(len) * f64::from(BODY_RADIUS_EPS) / f64::from(b)) as f32;
            let f0 = raw_root(b, disc, a);
            let f = f0 + back;
            if tw.fraction > f {
                let span = span();
                let z = (((f64::from(f) - f64::from(back)) * f64::from(tw.delta.z)
                    + f64::from(tw.start.z))
                    - f64::from(o.z)) as f32;
                if z > span || -span > z {
                    return true;
                }
                take(tw, f, n);
                return false;
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collision::MASK_PLAYERSOLID as LIVE;
    use crate::collision::test_world;

    const ARITHS: [Arith; 3] = [Arith::Kept, Arith::Stored, Arith::Msvc];
    const STAND: (Vec3, Vec3) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));

    fn body_at(x: f32, maxz: f32) -> Body {
        Body {
            entity: 1,
            origin: Vec3::new(x, 0.0, 0.0),
            mins: STAND.0,
            maxs: Vec3::new(15.0, 15.0, maxz),
            contents: CONTENTS_BODY,
            capsule: true,
        }
    }

    /// The player's word is off every game's captures, the tree's off UO 1.51's on mp_foy.
    #[test]
    fn solid_round_trips_but_for_1_1s_unit_under_the_feet() {
        use crate::net::protocol::{PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};
        let tree = (Vec3::new(-6.0, -6.0, 0.0), Vec3::new(6.0, 6.0, 128.0));
        for ((mins, maxs), solid) in [(STAND, 6684943), (tree, 10486022)] {
            assert_eq!(Body::pack_solid(mins, maxs), solid);
            for (p, under) in [
                (&PROTOCOL_V1, 1.0),
                (&PROTOCOL_V6, 0.0),
                (&PROTOCOL_V22, 0.0),
            ] {
                let b = Body::from_solid(p, 3, Vec3::ZERO, solid, 1, false);
                assert_eq!((b.mins, b.maxs), (mins - Vec3::Z * under, maxs));
            }
        }
    }

    #[test]
    fn a_walk_into_a_standing_body_stops_one_diameter_short() {
        for arith in ARITHS {
            let w = test_world(&[]).under(arith);
            let bodies = [body_at(100.0, 70.0)];
            let mw = MoveWorld::new(&w, &bodies, 0);
            let t = mw.box_trace(
                Vec3::new(0.0, 0.0, 1.0),
                Vec3::new(200.0, 0.0, 1.0),
                STAND.0,
                STAND.1,
                LIVE,
            );
            assert!(t.fraction < 1.0, "{arith:?}");
            let gap = 100.0 - t.endpos.x;
            assert!(
                (gap - (30.0 + BODY_RADIUS_EPS)).abs() < 0.01,
                "{arith:?}: gap {gap}"
            );
            assert_eq!(mw.entity_num(&t), 1, "{arith:?}");
            assert!(t.normal.x < -0.99, "{arith:?}");
        }
    }

    #[test]
    fn a_clip_box_stops_a_walk_and_lets_its_owner_through() {
        let w = test_world(&[]);
        let blocks = [ClipBox {
            entity: 70,
            owner: 2,
            mins: Vec3::new(85.0, -15.0, 0.0),
            maxs: Vec3::new(115.0, 15.0, 70.0),
            contents: 0x10000,
        }];
        let (s, e) = (Vec3::new(0.0, 0.0, 1.0), Vec3::new(200.0, 0.0, 1.0));
        let walk = |pass| {
            let mw = MoveWorld {
                pass,
                ..MoveWorld::bare(&w)
            }
            .with_clip_boxes(&blocks);
            (mw.box_trace(s, e, STAND.0, STAND.1, LIVE), mw)
        };
        let (t, mw) = walk(0);
        assert!((t.endpos.x - 70.0).abs() < 0.2, "{:?}", t.endpos);
        assert_eq!(mw.entity_num(&t), 70);
        assert!(t.normal.x < -0.99);
        assert_eq!(walk(2).0.fraction, 1.0);
        // A mask without 0x10000 (the spectator's) passes it.
        let mw = MoveWorld::bare(&w).with_clip_boxes(&blocks);
        assert_eq!(
            mw.box_trace(s, e, STAND.0, STAND.1, MASK_SPECTATOR)
                .fraction,
            1.0
        );
    }

    #[test]
    fn a_pass_whose_line_misses_the_bare_radius_is_not_clipped() {
        // Retail backs a hit off the bare radius; it pads nothing, so a pass
        // 30.05 off the axis goes by untouched, inside the 0.125.
        let w = test_world(&[]);
        let bodies = [body_at(100.0, 70.0)];
        let mw = MoveWorld::new(&w, &bodies, 0);
        let (s, e) = (Vec3::new(0.0, 30.05, 1.0), Vec3::new(200.0, 30.05, 1.0));
        assert_eq!(mw.box_trace(s, e, STAND.0, STAND.1, LIVE).fraction, 1.0);
        let (s, e) = (Vec3::new(0.0, 29.95, 1.0), Vec3::new(200.0, 29.95, 1.0));
        assert!(mw.box_trace(s, e, STAND.0, STAND.1, LIVE).fraction < 1.0);
    }

    #[test]
    fn the_pass_entity_and_a_masked_out_body_do_not_clip() {
        let w = test_world(&[]);
        let bodies = [body_at(100.0, 70.0)];
        let (s, e) = (Vec3::new(0.0, 0.0, 1.0), Vec3::new(200.0, 0.0, 1.0));
        assert_eq!(
            MoveWorld::new(&w, &bodies, 1)
                .box_trace(s, e, STAND.0, STAND.1, LIVE)
                .fraction,
            1.0
        );
        assert_eq!(
            MoveWorld::new(&w, &bodies, 0)
                .box_trace(s, e, STAND.0, STAND.1, MASK_DEADSOLID)
                .fraction,
            1.0
        );
    }

    #[test]
    fn a_fall_onto_a_body_lands_on_its_top_sphere() {
        for arith in ARITHS {
            let w = test_world(&[]).under(arith);
            let bodies = [body_at(0.0, 70.0)];
            let mw = MoveWorld::new(&w, &bodies, 0);
            let t = mw.box_trace(
                Vec3::new(0.0, 0.0, 200.0),
                Vec3::new(0.0, 0.0, 0.0),
                STAND.0,
                STAND.1,
                LIVE,
            );
            assert!(t.normal.z > 0.99, "{arith:?}: {:?}", t.normal);
            assert!(
                (t.endpos.z - (70.0 + BODY_RADIUS_EPS)).abs() < 0.01,
                "{arith:?}: {}",
                t.endpos.z
            );
        }
    }

    #[test]
    fn a_start_inside_a_body_is_startsolid() {
        for arith in ARITHS {
            let w = test_world(&[]).under(arith);
            let bodies = [body_at(10.0, 70.0)];
            let t = MoveWorld::new(&w, &bodies, 0).box_trace(
                Vec3::new(0.0, 0.0, 1.0),
                Vec3::new(-50.0, 0.0, 1.0),
                STAND.0,
                STAND.1,
                LIVE,
            );
            assert!(t.startsolid && t.fraction == 0.0, "{arith:?}");
        }
    }

    #[test]
    fn walking_in_at_any_angle_then_pulling_away_clears_at_fraction_one() {
        for arith in ARITHS {
            let w = test_world(&[]).under(arith);
            let bodies = [body_at(0.0, 70.0)];
            let mw = MoveWorld::new(&w, &bodies, 0);
            for i in 0..64 {
                let a = i as f32 / 64.0 * std::f32::consts::TAU;
                let dir = Vec3::new(a.cos(), a.sin(), 0.0);
                let up = Vec3::new(0.0, 0.0, 1.0);
                let t = mw.box_trace(-dir * 200.0 + up, dir * 200.0 + up, STAND.0, STAND.1, LIVE);
                assert!(t.fraction < 1.0, "{arith:?}: angle {a} missed the body");
                // Pull straight back out along the approach direction.
                let away = mw.box_trace(t.endpos, t.endpos - dir * 50.0, STAND.0, STAND.1, LIVE);
                assert!(
                    away.fraction == 1.0 && !away.startsolid,
                    "{arith:?}: angle {a} stuck moving away: {away:?}"
                );
                // Slide along the tangent instead of pulling back.
                let tangent = Vec3::new(-dir.y, dir.x, 0.0);
                let side =
                    mw.box_trace(t.endpos, t.endpos + tangent * 50.0, STAND.0, STAND.1, LIVE);
                assert!(
                    side.fraction == 1.0 && !side.startsolid,
                    "{arith:?}: angle {a} stuck on tangent: {side:?}"
                );
            }
        }
    }

    #[test]
    fn tracing_further_into_a_resting_contact_does_not_pass_through() {
        for arith in ARITHS {
            let w = test_world(&[]).under(arith);
            let bodies = [body_at(0.0, 70.0)];
            let mw = MoveWorld::new(&w, &bodies, 0);
            for i in 0..64 {
                let a = i as f32 / 64.0 * std::f32::consts::TAU;
                let dir = Vec3::new(a.cos(), a.sin(), 0.0);
                let up = Vec3::new(0.0, 0.0, 1.0);
                let t = mw.box_trace(-dir * 200.0 + up, dir * 200.0 + up, STAND.0, STAND.1, LIVE);
                assert!(t.fraction < 1.0, "{arith:?}: angle {a} missed the body");
                let further = mw.box_trace(t.endpos, t.endpos + dir * 50.0, STAND.0, STAND.1, LIVE);
                assert!(
                    further.fraction < 1e-4 && further.endpos.distance(t.endpos) < 0.01,
                    "{arith:?}: angle {a} passed through: {further:?}"
                );
            }
        }
    }

    #[test]
    fn starting_inside_is_allsolid_until_the_end_leaves_the_z_span() {
        // Retail's cylinder reads the end's z alone: a walk out sideways
        // stays allsolid, a move up past the body does not.
        let w = test_world(&[]);
        let bodies = [body_at(0.0, 70.0)];
        let mw = MoveWorld::new(&w, &bodies, 0);
        let start = Vec3::new(0.0, 0.0, 1.0);
        let side = mw.box_trace(start, start + Vec3::X * 200.0, STAND.0, STAND.1, LIVE);
        assert!(side.startsolid && side.allsolid, "{side:?}");
        let up = mw.box_trace(start, start + Vec3::Z * 200.0, STAND.0, STAND.1, LIVE);
        assert!(up.startsolid && !up.allsolid, "{up:?}");
    }

    #[test]
    fn resting_on_the_top_sphere_a_ground_check_and_a_side_step_do_not_stick() {
        let w = test_world(&[]);
        let bodies = [body_at(0.0, 70.0)];
        let mw = MoveWorld::new(&w, &bodies, 0);
        let fall = mw.box_trace(
            Vec3::new(0.0, 0.0, 200.0),
            Vec3::new(0.0, 0.0, 0.0),
            STAND.0,
            STAND.1,
            LIVE,
        );
        assert!(fall.fraction < 1.0);
        let rest = fall.endpos;
        // pmove's 0.25-unit down probe, still resting on the sphere.
        let ground = mw.box_trace(rest, rest - Vec3::Z * 0.25, STAND.0, STAND.1, LIVE);
        assert!(
            ground.fraction < 1.0 && ground.normal.z > 0.7 && !ground.startsolid,
            "{ground:?}"
        );
        let step = mw.box_trace(
            rest,
            rest + Vec3::new(2.0, 0.0, 0.0),
            STAND.0,
            STAND.1,
            LIVE,
        );
        assert!(step.fraction == 1.0 && !step.startsolid, "{step:?}");
    }

    #[test]
    fn the_world_wins_at_fraction_zero() {
        // SV_Trace skips the entity pass when the world trace is already 0.
        let w = test_world(&[]);
        let bodies = [body_at(0.0, 70.0)];
        let t = MoveWorld::new(&w, &bodies, 0).box_trace(
            Vec3::new(0.0, 0.0, -10.0),
            Vec3::new(0.0, 0.0, -20.0),
            STAND.0,
            STAND.1,
            LIVE,
        );
        assert_eq!(t.fraction, 0.0);
        assert_eq!(
            MoveWorld::new(&w, &bodies, 0).entity_num(&t),
            crate::net::protocol::ENTITYNUM_WORLD
        );
    }

    #[test]
    fn a_trace_starting_in_a_body_drops_bodies_for_the_rest_of_the_move() {
        let w = test_world(&[]);
        let bodies = [
            body_at(8.0, 70.0),
            Body {
                entity: 2,
                ..body_at(100.0, 70.0)
            },
        ];
        let pm = Pm::default();
        let mw = MoveWorld::new(&w, &bodies, 0).in_pmove(&pm);
        let start = Vec3::new(0.0, 0.0, 1.0);
        let end = Vec3::new(200.0, 0.0, 1.0);
        assert!(mw.box_trace(start, end, STAND.0, STAND.1, LIVE).startsolid);
        assert_eq!(mw.pm_mask(LIVE), LIVE);
        let t = mw.pm_trace(start, end, STAND.0, STAND.1, LIVE);
        assert!(!t.startsolid && t.fraction == 1.0, "{t:?}");
        assert_eq!(pm.touched(), vec![1]);
        assert_eq!(mw.pm_mask(LIVE), LIVE & !CONTENTS_BODY);
        let t = mw.pm_trace(Vec3::new(50.0, 0.0, 1.0), end, STAND.0, STAND.1, LIVE);
        assert_eq!(t.fraction, 1.0);
        // A fresh move clips both again.
        let pm = Pm::default();
        let mw = MoveWorld::new(&w, &bodies, 0).in_pmove(&pm);
        let t = mw.pm_trace(Vec3::new(50.0, 0.0, 1.0), end, STAND.0, STAND.1, LIVE);
        assert!(t.fraction < 1.0);
        assert!(pm.touched().is_empty());
    }

    #[test]
    fn the_touch_list_skips_the_world_and_repeats_and_holds_32() {
        let pm = Pm::default();
        pm.add_touch(crate::net::protocol::ENTITYNUM_WORLD);
        for e in (0..40).chain(0..5) {
            pm.add_touch(e);
        }
        assert_eq!(pm.touched(), (0..32).collect::<Vec<_>>());
    }
}
