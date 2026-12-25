//! Contacts for iw3mp.exe 1.7's worlds: each geom class against the clip
//! map (`dCollide`, [`collide_geom`]: the capsule, [`world`] and
//! [`capsule`], cod4-player-anims.md 10.6; the box, brush, cylinder and
//! transform, cod4-gsc.md 3.6.4..3.6.6), the near callback that turns the
//! contacts into contact joints (0x5a5f20 and its pass 0x5a2760) with the
//! jitter's pushes (0x5a23e0) and the impact sound after it (0x5a5de0,
//! cod4-gsc.md 3.6.7), and the ragdolls' self collision hook (0x5bd9c0,
//! [`selfcol`]).

pub(crate) mod boxes;
pub(crate) mod brushgeom;
pub mod capsule;
pub mod cull;
pub mod cylinder;
pub(crate) mod poly;
pub mod selfcol;
pub(crate) mod transform;
pub mod world;

#[cfg(test)]
pub(crate) mod tests;

use glam::Vec3;
use vcod_common::rng::MsvcRand;

use super::geom::Geom;
use super::joint::contact::{APPROX1_1, APPROX1_2, BOUNCE, Contact, SOFT_CFM, SOFT_ERP, Surface};
use super::math::{M3, V3, cross, dot, normalize3, sub};
use super::world::{BodyId, World};

pub use world::{Capsule, Pieces, collide_world};

#[inline]
fn w(x: f32) -> f64 {
    x as f64
}

/// A contact as a collider leaves it (ODE's `dContactGeom`, 0x30 bytes,
/// with IW's surface flags at +0x2c): position, normal, depth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactGeom {
    pub pos: V3,
    pub normal: V3,
    pub depth: f32,
    pub surface: u32,
}

/// Room for a collide's contacts (the 0x80 0x5a5f20 pushes).
pub const MAX_CONTACTS: usize = 0x80;
/// The most joints a world holds and contacts its group holds (the 0x1000
/// at 0x5a2a34 and 0x5a2a43): past either the pass prints `Maximum number
/// of ODE physics contact points exceeded.` and stops.
pub const MAX_JOINTS: usize = 0x1000;
/// The contacts' mode, 0x301c (0x5a6040, 0x5a2ba0): bounce, soft ERP and
/// CFM, the friction pyramid.
pub const MODE: u32 = BOUNCE | SOFT_ERP | SOFT_CFM | APPROX1_1 | APPROX1_2;
/// `bounce_vel` on every contact (the float at 0x6b72dc).
pub const BOUNCE_VEL: f32 = 0.1;
/// Two contacts face each other under this dot of their normals (the
/// double at 0x70b268).
const FACING: f64 = -0.990_000_009_536_743_2;
/// A pinched body drops a contact its point leaves faster than this along
/// the normal (the float at 0x6df494).
const SEPARATING: f32 = 0.01;

/// The contact dvars' defaults (their registrations, cod4-gsc.md 3.6).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dvars {
    pub friction_scale: f32,
    pub contact_cfm: f32,
    pub contact_erp: f32,
    pub contact_cfm_ragdoll: f32,
    pub contact_erp_ragdoll: f32,
    pub self_collision_scale: f32,
}

impl Default for Dvars {
    fn default() -> Dvars {
        Dvars {
            friction_scale: 1.0,
            contact_cfm: 1e-5,
            contact_erp: 0.8,
            contact_cfm_ragdoll: 0.001,
            contact_erp_ragdoll: 0.3,
            self_collision_scale: 1.2,
        }
    }
}

/// What the near callback reads and writes on a body's phys object (its
/// userdata, body +0xc): friction (+0x44), bounce (+0x48) and the state
/// (+0x4c): 2 after a collide with no contact, 1 once two of its contacts
/// face each other (0x5a2280).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Obj {
    pub friction: f32,
    pub bounce: f32,
    pub state: i32,
}

/// The ragdolls' world (`PHYS_WORLD_RAGDOLL`), whose contacts take
/// `phys_contact_cfm_ragdoll` and `_erp_ragdoll` (0x5a603d).
pub const RAGDOLL_WORLD: usize = 2;

/// The near callback's surface (0x5a5fbd..0x5a60a4) for a body against
/// the world: `mu` its friction (plus the world's 0) times
/// `phys_frictionScale`, `mu2` 0, bounce the lesser of its own and 1
/// (0x409400), `bounce_vel` 0.1, and the world's contact ERP and CFM.
pub(crate) fn world_surface(obj: &Obj, dv: &Dvars, world: usize) -> Surface {
    let f = (w(obj.friction) + 0.0) as f32;
    let bounce = if ((1.0 - w(obj.bounce)) as f32) < 0.0 {
        1.0
    } else {
        obj.bounce
    };
    let (soft_erp, soft_cfm) = if world == RAGDOLL_WORLD {
        (dv.contact_erp_ragdoll, dv.contact_cfm_ragdoll)
    } else {
        (dv.contact_erp, dv.contact_cfm)
    };
    Surface {
        mode: MODE,
        mu: (w(dv.friction_scale) * w(f)) as f32,
        mu2: 0.0,
        bounce,
        bounce_vel: BOUNCE_VEL,
        soft_erp,
        soft_cfm,
        ..Surface::default()
    }
}

/// `dCollide` (0x5a95a0) of a body's geom against the world geom (class
/// 15) at pose `pos`, `r`, the body at `body`, room for `max`: 0x5a8110's
/// arm for the geom's class (cod4-gsc.md 3.6.1), every normal turned to
/// point out of the world into the geom. `narrow_max` is
/// `phys_narrowObjMaxLength`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collide_geom(
    world: &dyn Pieces,
    g: &Geom,
    pos: V3,
    r: &M3,
    body: V3,
    narrow_max: f32,
    mask: u32,
    max: usize,
) -> Vec<ContactGeom> {
    match g {
        &Geom::Box { sides } => {
            let b = boxes::BoxGeom::new(pos, r, sides, body, narrow_max);
            boxes::collide_world(world, &b, mask, max)
        }
        Geom::Brush { brush, offset } => {
            let b = brushgeom::BrushGeom::new(brush, *offset, pos, r, narrow_max);
            brushgeom::collide_world(world, &b, mask, max)
        }
        &Geom::Cylinder {
            direction,
            radius,
            half_height,
        } => {
            let cy =
                cylinder::Cylinder::new(pos, r, direction, radius, half_height, body, narrow_max);
            cylinder::collide_world(world, &cy, mask, max)
        }
        &Geom::Capsule { radius, half_len } => {
            let cap = Capsule {
                centre: pos,
                axis: [r[0][0], r[1][0], r[2][0]],
                radius,
                half_len,
            };
            collide_world(world, &cap, mask, max)
        }
        Geom::Transform(t) => transform::collide(world, t, pos, r, body, narrow_max, mask, max),
    }
}

/// 0x5a5f20 for a capsule body against the world: its contacts
/// ([`collide_world`] under the ragdoll mask, room for 0x80), then
/// [`near_contacts`] with no jitter.
pub fn near_world(
    world: &mut World,
    body: BodyId,
    obj: &mut Obj,
    cap: &Capsule,
    clip: &dyn Pieces,
    dv: &Dvars,
    world_index: usize,
) -> Vec<ContactGeom> {
    let contacts = collide_world(clip, cap, crate::ragdoll::CLIP_MASK, MAX_CONTACTS);
    near_contacts(world, body, obj, contacts, dv, world_index, None)
}

/// The rest of 0x5a5f20 on a geom's `contacts` from its collide, the body
/// as `b1` and the world as `b2`: none sets the state 2; five or more go
/// through 0x5a2320's cut ([`cut`], at most 15); then [`contact_pass`].
/// Returns the list 0x5a5de0 then reads ([`impact`]): the pass's after its
/// 0x5a25d0, empty when the collide had none.
pub(crate) fn near_contacts(
    world: &mut World,
    body: BodyId,
    obj: &mut Obj,
    contacts: Vec<ContactGeom>,
    dv: &Dvars,
    world_index: usize,
    jitter: Option<&mut Jitter>,
) -> Vec<ContactGeom> {
    if contacts.is_empty() {
        obj.state = 2;
        return contacts;
    }
    let surface = world_surface(obj, dv, world_index);
    let contacts = if contacts.len() >= 5 {
        cut(&contacts)
    } else {
        contacts
    };
    contact_pass(world, contacts, [Some((body, obj)), None], surface, jitter)
}

/// The slots in each impact sound row (0x74 bytes from 0x84db98): one per
/// surface type, `default` and the 28 names at 0x71fbd0.
pub const SURFACE_TYPES: usize = 29;

/// An impact sound 0x5a5de0 plays (0x5c8db0 at 0x5a5f0e): its slot in the
/// rows of [`SURFACE_TYPES`] handles (`row 29 + surface type`, the type
/// off the first contact's flags, so a type past 28 reads the next row's)
/// and the contacts' mean point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impact {
    pub slot: usize,
    pub pos: V3,
}

/// 0x5a5de0 on the near callback's list `c` for `body`, whose object's
/// sound row is `row`: each contact's `n . v` (`v` its point's velocity,
/// [`point_vel`]; [`dot_yx`] stored) summed one add stored at a time, as
/// are the positions; both over the count (`1 / n` stored, times each
/// sum, stored; the dots' sum divided, stored). A sound when that mean
/// times the body's mass is under `-phys_minImpactMomentum`. A row under
/// 0, a preset never registered, plays nothing (vcod's).
pub fn impact(
    body: &super::Body,
    c: &[ContactGeom],
    row: i32,
    min_momentum: f32,
) -> Option<Impact> {
    let first = c.first()?;
    let (mut s, mut p) = (0.0f32, [0.0f32; 3]);
    for g in c {
        let d = dot_yx(g.normal, point_vel(body, g.pos));
        s = (w(d) + w(s)) as f32;
        p = std::array::from_fn(|k| (w(p[k]) + w(g.pos[k])) as f32);
    }
    let n = c.len() as f32;
    let inv = (1.0 / w(n)) as f32;
    let p = p.map(|x| (w(inv) * w(x)) as f32);
    let s = (w(s) / w(n)) as f32;
    let row = usize::try_from(row).ok()?;
    let ty = (first.surface as i32 >> 20) as usize & 0x1f;
    (-w(min_momentum) > w(s) * w(body.mass.mass)).then_some(Impact {
        slot: row * SURFACE_TYPES + ty,
        pos: p,
    })
}

/// A `physicsJitter` region as 0x5a7730 keeps it (0x24 bytes from
/// 0xcc5449c): the origin, both radii squared (+0xc, +0x10) and plain
/// (+0x14, +0x18), the least and most push (+0x1c, +0x20).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JitterRegion {
    pub origin: V3,
    pub inner_sq: f32,
    pub outer_sq: f32,
    pub inner: f32,
    pub outer: f32,
    pub min: f32,
    pub max: f32,
}

impl JitterRegion {
    /// 0x5a7756..0x5a778d: the radii squared and stored.
    pub fn new(origin: V3, inner: f32, outer: f32, min: f32, max: f32) -> JitterRegion {
        JitterRegion {
            origin,
            inner_sq: (w(inner) * w(inner)) as f32,
            outer_sq: (w(outer) * w(outer)) as f32,
            inner,
            outer,
            min,
            max,
        }
    }
}

/// What 0x5a23e0 reads beside a contact: the world's regions, its
/// `g_phys_msecStep` (0x71e798), `phys_jitterMaxMass` (0xcc7815c) and the
/// CRT's `rand()` state (0x670622, the process's one stream).
pub struct Jitter<'a> {
    pub regions: &'a [JitterRegion],
    pub msec_step: i32,
    pub max_mass: f32,
    pub rand: &'a mut MsvcRand,
}

/// The least contact normal z the jitter lifts at (the float at 0x70b0e8).
const JITTER_MIN_Z: f32 = 0.7;

impl Jitter<'_> {
    /// 0x5a23e0 on a contact kept for a body against the world (nothing
    /// for two bodies or a normal z under 0.7; a NaN passes): `m'` the
    /// body's mass, or `phys_jitterMaxMass` when that less the mass stored
    /// is under 0, `q = m' / max` stored, the weight `(1 - q^3) m'` stored,
    /// `1000 / msecStep` stored. For each region whose outer radius
    /// squared is over the level distance squared `(dx^2 + dy^2) + 0`
    /// (each difference stored, the sum stored): the falloff 1, or
    /// `(outer - d) (1 / (outer - inner))` (the inverse stored) when the
    /// inner radius is under `d = sqrt` stored; `u = rand() / 32768`
    /// stored; `(max - min) u + min` stored, times the falloff, the weight
    /// and `1000 / msecStep`, stored, as z with `0` times it as x and y
    /// (0x5a2585), into [`super::phys::obj_add_force`] at the contact.
    fn push(&mut self, world: &mut World, ids: [Option<BodyId>; 2], c: &ContactGeom) {
        let id = match ids {
            [Some(b), None] | [None, Some(b)] => b,
            _ => return,
        };
        if JITTER_MIN_Z > c.normal[2] || self.regions.is_empty() {
            return;
        }
        let body = world.body_mut(id);
        let m = body.mass.mass;
        let max = self.max_mass;
        let m = if ((w(max) - w(m)) as f32) < 0.0 {
            max
        } else {
            m
        };
        let q = (w(m) / w(max)) as f32;
        let weight = ((1.0 - w(q) * (w(q) * w(q))) * w(m)) as f32;
        let per = (1000.0 / self.msec_step as f64) as f32;
        for r in self.regions {
            let dx = (w(c.pos[0]) - w(r.origin[0])) as f32;
            let dy = (w(c.pos[1]) - w(r.origin[1])) as f32;
            let d2 = (w(dx) * w(dx) + w(dy) * w(dy) + 0.0) as f32;
            if w(r.outer_sq) <= w(d2) {
                continue;
            }
            let d = w(d2).sqrt() as f32;
            let falloff = if w(r.inner) < w(d) {
                let inv = (1.0 / (w(r.outer) - w(r.inner))) as f32;
                ((w(r.outer) - w(d)) * w(inv)) as f32
            } else {
                1.0
            };
            let u = (self.rand.next() as f64 * (1.0 / 32768.0)) as f32;
            let l = ((w(r.max) - w(r.min)) * w(u) + w(r.min)) as f32;
            let z = (w(l) * w(falloff) * w(weight) * w(per)) as f32;
            let xy = (0.0 * w(z)) as f32;
            super::phys::obj_add_force(body, self.msec_step, c.pos, [xy, xy, z]);
        }
    }
}

/// 0x5a2320's cut: the contacts it copies out, in its order.
pub(crate) fn cut(c: &[ContactGeom]) -> Vec<ContactGeom> {
    let v: Vec<(Vec3, Vec3, f32)> = c
        .iter()
        .map(|c| (Vec3::from(c.pos), Vec3::from(c.normal), c.depth))
        .collect();
    reduce(&v).into_iter().map(|i| c[i]).collect()
}

/// The contacts 0x5a2320 keeps of a geom's five or more (0x5a5f20 at
/// 0x5a6078), by index into `c` (each its position, normal and depth), in
/// the order it copies them out (cod4-gsc.md 3.6.1): three seeds by normal
/// (0x5a18e0), five k-means rounds over the normals (0x5a1aa0), clusters
/// whose means dot over 0.999 merged (0x5a1cc0), and of each cluster the
/// least and most along two tangents and the deepest, a contact within
/// 0.1 of an earlier one passed over (0x5a1e40). Every dot, sum, length
/// and tangent is stored where the binary stores it (cod4-gsc.md 3.6.4).
pub(crate) fn reduce(c: &[(Vec3, Vec3, f32)]) -> Vec<usize> {
    let n = c.len();
    let mut tags = vec![usize::MAX; n];
    if n == 0 {
        return Vec::new();
    }
    let pos: Vec<V3> = c.iter().map(|x| x.0.to_array()).collect();
    let nrm: Vec<V3> = c.iter().map(|x| x.1.to_array()).collect();
    // 0x5a18e0: the seed 104729 mod the count, the contact whose normal is
    // most against it, then the one most against both.
    let k0 = 104_729 % n;
    let least = |f: &dyn Fn(V3) -> f32| {
        let (mut best, mut at) = (f32::MAX, None);
        for (i, &nm) in nrm.iter().enumerate() {
            let d = f(nm);
            if best > d {
                (best, at) = (d, Some(i));
            }
        }
        at
    };
    let n0 = nrm[k0];
    let k1 = least(&|nm| dot(nm, n0));
    tags[k0] = 0;
    if let Some(k1) = k1 {
        tags[k1] = 1;
        let n1 = nrm[k1];
        // 0x5a1a1a: the larger by 0x4093c0's rule.
        let larger = |a: f32, b: f32| if ((w(a) - w(b)) as f32) < 0.0 { b } else { a };
        if let Some(k2) = least(&|nm| larger(dot(nm, n0), dot(nm, n1))) {
            tags[k2] = 2;
        }
    }
    // Each cluster's normals summed in order, each add stored.
    let sums = |tags: &[usize]| {
        let mut m = [[0.0f32; 3]; 3];
        for (i, &t) in tags.iter().enumerate() {
            if t < 3 {
                m[t] = std::array::from_fn(|k| (w(nrm[i][k]) + w(m[t][k])) as f32);
            }
        }
        m
    };
    // 0x5a1aa0: each cluster's mean normal (0x4076d0, zero stays zero),
    // then each contact to the cluster it dots most with, five times over.
    let means = |tags: &[usize]| sums(tags).map(world::normalize);
    let mut m = means(&tags);
    for _ in 0..5 {
        for (i, t) in tags.iter_mut().enumerate() {
            let (mut best, mut at) = (-f32::MAX, usize::MAX);
            for (k, mk) in m.iter().enumerate() {
                let d = dot(*mk, nrm[i]);
                if ((w(best) - w(d)) as f32) < 0.0 {
                    (best, at) = (d, k);
                }
            }
            *t = at;
        }
        m = means(&tags);
    }
    // 0x5a1cc0: a later cluster whose mean dots over 0.999 (the double at
    // 0x70b270, 0.999f) with an earlier one's joins it, off the means as
    // they were.
    for i in 0..2 {
        for j in i + 1..3 {
            if dot(m[i], m[j]) > 0.999 {
                tags.iter_mut().filter(|t| **t == j).for_each(|t| *t = i);
            }
        }
    }
    // 0x5a1e40: the clusters' normal sums, each normalized (0x55f6e0) and
    // given two tangents (0x5a1d80): `N x u` with `u` z, or y when |z| is
    // 0.5 or more (the float at 0x6be648), and `N x T1`, each normalized
    // (0x4076d0).
    let sums = sums(&tags);
    let mut out = Vec::new();
    for (k, sum) in sums.iter().enumerate() {
        let nm = world::normalize(*sum);
        let (uy, uz) = if nm[2].abs() < 0.5 {
            (0.0, 1.0)
        } else {
            (1.0, 0.0)
        };
        let x = |a: f32, b: f32, c: f32, d: f32| (w(a) * w(b) - w(c) * w(d)) as f32;
        let t1 = world::normalize([
            x(nm[1], uz, uy, nm[2]),
            x(nm[2], 0.0, nm[0], uz),
            x(nm[0], uy, 0.0, nm[1]),
        ]);
        let t = [t1, world::normalize(cross(nm, t1))];
        let (mut lo, mut hi) = ([f32::MAX; 2], [-f32::MAX; 2]);
        let (mut lo_at, mut hi_at) = ([usize::MAX; 2], [usize::MAX; 2]);
        let (mut deepest, mut deep_at) = (-f32::MAX, usize::MAX);
        let mut members = 0;
        for i in 0..n {
            if tags[i] != k {
                continue;
            }
            // The float at 0x70b87c (0x3c23d70b, a hair over 0.01f32) on
            // the squared distance.
            for j in i + 1..n {
                let d = sub(pos[j], pos[i]);
                if tags[j] == k && dot(d, d) < f32::from_bits(0x3c23_d70b) {
                    tags[j] = usize::MAX;
                }
            }
            members += 1;
            for a in 0..2 {
                let p = dot(t[a], pos[i]);
                if lo[a] > p {
                    (lo[a], lo_at[a]) = (p, i);
                }
                if hi[a] < p {
                    (hi[a], hi_at[a]) = (p, i);
                }
            }
            if deepest < c[i].2 {
                (deepest, deep_at) = (c[i].2, i);
            }
        }
        if members == 0 {
            continue;
        }
        let start = out.len();
        for i in [lo_at[0], lo_at[1], hi_at[0], hi_at[1], deep_at] {
            if i < n && !out[start..].contains(&i) {
                out.push(i);
            }
        }
    }
    out
}

/// The contact pass (0x5a2760) on contacts for `b1` against `b2` (a body
/// and its phys object, or the world): 0x5a2280 sets both bodies' state 1
/// when two contacts face each other; with `b1`'s state 1, else `b2`'s,
/// 0x5a25d0 keeps one of each facing pair by that body's position (in
/// place: the list it returns); then each contact a body in state 1 is
/// leaving (its point's velocity, normalized, along the normal over 0.01)
/// is skipped, the rest take the jitter (0x5a2918) and become contact
/// joints, until the world's 0x1000 joints or the group's 0x1000 contacts
/// are reached (0x5a2a34, 0x5a2a43).
pub(crate) fn contact_pass(
    world: &mut World,
    mut c: Vec<ContactGeom>,
    mut bodies: [Option<(BodyId, &mut Obj)>; 2],
    surface: Surface,
    mut jitter: Option<&mut Jitter>,
) -> Vec<ContactGeom> {
    if pinched(&c) {
        for (_, o) in bodies.iter_mut().flatten() {
            o.state = 1;
        }
    }
    let flags = bodies
        .each_ref()
        .map(|b| b.as_ref().is_some_and(|(_, o)| o.state == 1));
    let ids = bodies.each_ref().map(|b| b.as_ref().map(|(id, _)| *id));
    if let Some(k) = (0..2).find(|&k| flags[k]) {
        let p = world.body(ids[k].expect("flagged body")).pos;
        unwedge(&mut c, p);
    }
    'contacts: for g in &c {
        for k in 0..2 {
            if flags[k] {
                let b = world.body(ids[k].expect("flagged body"));
                let v = normalize3(point_vel(b, g.pos));
                if dot_yx(g.normal, v) > SEPARATING {
                    continue 'contacts;
                }
            }
        }
        if let Some(j) = jitter.as_deref_mut() {
            j.push(world, ids, g);
        }
        if world.joint_count() >= MAX_JOINTS || world.contact_count() >= MAX_JOINTS {
            break;
        }
        world.create_contact(
            Contact::new(surface, g.pos, g.normal, g.depth),
            ids[0],
            ids[1],
        );
    }
    c
}

/// `(a1 b1 + a0 b0) + a2 b2` stored, the order 0x5a2874 loads it in.
fn dot_yx(a: V3, b: V3) -> f32 {
    ((w(a[1]) * w(b[1]) + w(a[0]) * w(b[0])) + w(a[2]) * w(b[2])) as f32
}

/// 0x5a2280: two contacts whose normals' stored dot is under -0.99.
fn pinched(c: &[ContactGeom]) -> bool {
    (0..c.len()).any(|i| {
        (i + 1..c.len()).any(|j| {
            let d = ((w(c[j].normal[0]) * w(c[i].normal[0])
                + w(c[j].normal[1]) * w(c[i].normal[1]))
                + w(c[j].normal[2]) * w(c[i].normal[2])) as f32;
            w(d) < FACING
        })
    })
}

/// 0x5a25d0: of a facing pair `i < j` the first stays when `p` lies on
/// its plane or in front (`n_i . p - n_i . x_i` not under 0), else the
/// second takes its slot; the last contact then takes the second's slot,
/// and the walk goes on from the slot after it.
fn unwedge(c: &mut Vec<ContactGeom>, p: V3) {
    let mut i = 0;
    while i + 1 < c.len() {
        let mut j = i + 1;
        while j < c.len() {
            let ni = c[i].normal;
            let d = ((w(c[j].normal[0]) * w(ni[0]) + w(c[j].normal[1]) * w(ni[1]))
                + w(c[j].normal[2]) * w(ni[2])) as f32;
            if w(d) < FACING {
                let a = dot_yx(p, ni);
                let b = dot_yx(ni, c[i].pos);
                if w(a) - w(b) < 0.0 {
                    c[i] = c[j];
                }
                c.swap_remove(j);
            }
            j += 1;
        }
        i += 1;
    }
}

/// `dBodyGetPointVel` (0x5b70d0): `lvel + avel x (p - pos)`, the offset
/// stored.
pub fn point_vel(b: &super::Body, p: V3) -> V3 {
    let r = sub(p, b.pos);
    let (a, l) = (b.avel, b.lvel);
    [
        ((w(a[1]) * w(r[2]) - w(a[2]) * w(r[1])) + w(l[0])) as f32,
        ((w(a[2]) * w(r[0]) - w(r[2]) * w(a[0])) + w(l[1])) as f32,
        ((w(r[1]) * w(a[0]) - w(r[0]) * w(a[1])) + w(l[2])) as f32,
    ]
}
