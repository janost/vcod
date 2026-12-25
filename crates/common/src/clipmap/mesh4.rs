//! CoD4 1.7's indexed collision triangles: three vertex indices and no
//! stored plane each, met by a point or a capsule sweep and by the
//! capsule's position test, with a walkable bit per edge
//! (`docs/research/cod4-collision.md` 3). The point and capsule sweeps keep
//! 1.7's float model (what it stores, what stays on the x87 stack), the
//! server's or the client's (`TraceFloats`); both position tests are
//! `pos4`.

// A test written `!(a < b)` keeps the branch a NaN takes.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use glam::{DVec3, Vec3};

use super::kept::{self, Bounded, GROW, Kept, U, dot_k, kf, stk, vk};
use super::trace::{CLIP_EPS, Cx, Sweep};
use super::{ClipTrace, CollBorder, CollPartition, IndexedMesh, TraceFloats};
use crate::x87::F80;

/// Below this share of `b * b` a corner's discriminant is a graze and
/// the corner is passed (doc 3).
const GRAZE: f32 = 0.001;

/// Where a sphere swept at an edge's line meets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EdgeSweep {
    /// Not before the trace's fraction, or moving away.
    Clear,
    /// Between the ends: the strike is written into the trace.
    Struck,
    /// On the line past end 0 or end 1: only that corner is left to meet.
    Beyond(usize),
}

/// What [`Cx::capsule_tri4`] reads of a triangle that no sweep changes: its
/// winding's cross product stored and that one's z as kept, the unit normal
/// and the cross product's length as stored.
#[derive(Clone, Copy, Debug)]
pub(super) struct Face {
    n: Vec3,
    nz: f64,
    normal: Vec3,
    area2: f32,
}

impl Face {
    pub(super) fn of(m: &IndexedMesh, i: usize) -> Face {
        let [a, b, c] = corners(m, i);
        let e01 = a - b;
        let e02k = a.as_dvec3() - c.as_dvec3();
        let nz = e02k.x * f64::from(e01.y) - e02k.y * f64::from(e01.x);
        let n = Vec3::new(
            (f64::from(e01.z) * e02k.y - f64::from(e01.y) * e02k.z) as f32,
            (e02k.z * f64::from(e01.x) - f64::from(e01.z) * e02k.x) as f32,
            nz as f32,
        );
        let (normal, len) = crate::x87::normalize_to_len(n);
        Face {
            n,
            nz,
            normal,
            area2: len as f32,
        }
    }

    /// Whether the sweep closes on the face at a sine over 1/4. The kernel
    /// meets it where the sphere's line pierces it, 0.125 over the sine past
    /// the contact, which only then stays within [`Sweep::near`]'s slack.
    fn steep(&self, sw: &Sweep) -> bool {
        let closing = -f64::from(sw.sweep.dot(self.n));
        closing * 4.0 > f64::from(self.area2) * f64::from(sw.sweep_len)
    }
}

pub(super) fn corners(m: &IndexedMesh, i: usize) -> [Vec3; 3] {
    m.tris[i].map(|v| m.verts[usize::from(v)])
}

/// A value 1.7 stores to a float and loads back.
fn stored(x: f64) -> f64 {
    f64::from(x as f32)
}

/// What 0x81150ae writes into a trace it strikes: the fraction, the
/// normal and, from inside the cylinder, `startsolid`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct EdgeStrike {
    fraction: f32,
    normal: Vec3,
    startsolid: Option<bool>,
}

/// `CM_TraceSphereThroughEdge` (1.7's 0x81150ae) on a stack that keeps
/// `K`: the sphere at `sphere`, radius `r` grown by the clip epsilon,
/// swept by `sweep` at the line `from + s along`, met before `limit`.
/// Where it enters the cylinder round the line, then whether that point
/// lies between the ends; a sphere that starts inside the cylinder and
/// closes on the line meets it at fraction 0, solid when it is within its
/// own radius. Which values are stored floats is the binary's (doc 3).
fn edge_kernel<K: Kept>(
    sphere: Vec3,
    from: Vec3,
    along: Vec3,
    sweep: Vec3,
    r: f32,
    limit: f32,
) -> (EdgeSweep, Option<EdgeStrike>) {
    let k = kf::<K>;
    let rel: [K; 3] = std::array::from_fn(|i| stk(k(sphere[i]) - k(from[i])));
    let al = vk::<K>(along);
    let sw = vk::<K>(sweep);
    let across = [
        al[1] * sw[2] - al[2] * sw[1],
        al[2] * sw[0] - sw[2] * al[0],
        sw[1] * al[0] - sw[0] * al[1],
    ];
    let off = dot_k(rel, across);
    let across2 =
        stk(across[2] * across[2] + stk(across[1] * across[1] + stk(across[0] * across[0])));
    let reach_k = k(CLIP_EPS) + k(r);
    let reach = stk(reach_k);
    let off2 = off * off;
    let room = reach_k * reach_k * across2 - off2;
    let zero = K::of(0.0);
    if zero >= room {
        return (EdgeSweep::Clear, None);
    }
    let len2_k = dot_k(al, al);
    let len2 = stk(len2_k);
    let half = stk((room * len2_k).sqrt() / across2);
    let w = [
        rel[1] * al[2] - rel[2] * al[1],
        rel[2] * al[0] - rel[0] * al[2],
        rel[0] * al[1] - rel[1] * al[0],
    ];
    let mid_scaled = (across[1] * w[1] + across[0] * w[0]) + across[2] * w[2];
    let mid = mid_scaled / across2;
    if zero > half + mid {
        return (EdgeSweep::Clear, None);
    }
    let enter = mid - half;
    if enter >= k(limit) {
        return (EdgeSweep::Clear, None);
    }
    if zero > enter {
        // Inside the cylinder already.
        let s = -((rel[0] * al[0] + al[1] * rel[1]) + rel[2] * al[2]);
        if zero >= s {
            return (EdgeSweep::Beyond(0), None);
        }
        if s >= len2 {
            return (EdgeSweep::Beyond(1), None);
        }
        let q = s / len2;
        let out: [K; 3] = std::array::from_fn(|i| al[i] * q + rel[i]);
        if dot_k(out, sw) >= zero {
            return (EdgeSweep::Clear, None);
        }
        // `Vec3NormalizeTo` (0x8192a64) of the stored offset.
        let out = out.map(stk);
        let len = dot_k(out, out).sqrt();
        let inv = if len > zero {
            K::of(1.0) / len
        } else {
            K::of(1.0)
        };
        let inner = k(r) * k(r) * across2 - stk(off2);
        let ms = stk(mid_scaled);
        let strike = EdgeStrike {
            fraction: 0.0,
            normal: Vec3::from_array(out.map(|c| (c * inv).st())),
            startsolid: Some(len2 * inner > ms * ms),
        };
        return (EdgeSweep::Struck, Some(strike));
    }
    let at: [K; 3] = std::array::from_fn(|i| rel[i] + enter * sw[i]);
    let s = -dot_k(al, at);
    if zero >= s {
        return (EdgeSweep::Beyond(0), None);
    }
    if s >= len2 {
        return (EdgeSweep::Beyond(1), None);
    }
    let q = s / len2;
    let out: [K; 3] = std::array::from_fn(|i| at[i] + al[i] * q);
    let inv = K::of(1.0) / reach;
    let strike = EdgeStrike {
        fraction: enter.st(),
        normal: Vec3::new(
            (out[0] * inv).st(),
            (stk(out[1]) * inv).st(),
            (inv * stk(out[2])).st(),
        ),
        startsolid: None,
    };
    (EdgeSweep::Struck, Some(strike))
}

/// `v` stored, where every value within `e` of it stores the same float.
#[inline(always)]
fn st_near(v: f64, e: f64) -> Option<f64> {
    (e == 0.0 || kept::clear(v, e)).then_some(f64::from(v as f32))
}

/// Whether `a` within `e` of a value compares with `b` as that value does.
#[inline(always)]
fn apart(a: f64, b: f64, e: f64) -> Option<()> {
    (e == 0.0 || (a - b).abs() > e * GROW).then_some(())
}

/// `v` stored, where `v` lies within `k U |v|` of the server's value
/// (under `2 k` of its ulps) and no float midpoint does. A midpoint in
/// `v`'s binade is a double whose low 29 mantissa bits are 2^28; one past
/// it lies 2^27 ulps off or more.
#[inline(always)]
fn st_rel(v: f64, k: i64) -> Option<f64> {
    let b = v.to_bits();
    let exp = (b >> 52 & 0x7ff) as i64;
    let low = (b & ((1 << 29) - 1)) as i64;
    let normal = exp > 1023 - 126 && exp < 1023 + 127;
    (normal && (low - (1 << 28)).abs() > 2 * k + 2).then_some(f64::from(v as f32))
}

/// [`st_rel`]'s float, or failing that `v`'s where `exact` finds `v`
/// exact, or a return of `None`.
macro_rules! st_or {
    ($v:expr, $k:expr, $exact:expr) => {
        match st_rel($v, $k) {
            Some(x) => x,
            None if $exact => f64::from($v as f32),
            None => return None,
        }
    };
}

/// Whether `a + b` is exactly `s`, their double sum (Knuth's two-sum).
#[inline(always)]
fn exact_add(a: f64, b: f64, s: f64) -> bool {
    let bb = s - a;
    (a - (s - bb)) + (b - bb) == 0.0
}

/// A value and its bound.
type Near = (f64, f64);

/// `a + b`, exact for exact terms whose double sum is (Knuth's two-sum).
#[inline(always)]
fn add_near((a, ea): Near, (b, eb): Near) -> Near {
    let s = a + b;
    let exact = ea + eb == 0.0 && exact_add(a, b, s);
    (s, if exact { 0.0 } else { ea + eb + U * s.abs() })
}

/// `a b`, exact for two exact floats.
#[inline(always)]
fn mul_near((a, ea): Near, (b, eb): Near) -> Near {
    let v = a * b;
    let prop = a.abs() * eb + (b.abs() + eb) * ea;
    let exact = prop == 0.0 && (a.to_bits() | b.to_bits()) & ((1 << 29) - 1) == 0;
    (v, if exact { 0.0 } else { prop + U * v.abs() })
}

/// `(a.x b.x + a.y b.y) + a.z b.z` of [`Near`]s.
#[inline(always)]
fn dot_near(a: [Near; 3], b: [Near; 3]) -> Near {
    add_near(
        add_near(mul_near(a[0], b[0]), mul_near(a[1], b[1])),
        mul_near(a[2], b[2]),
    )
}

/// [`edge_kernel`] in doubles, each stored or compared value's distance
/// from the server's 64-bit one bounded off its terms' magnitudes, `U`
/// per rounding: `None` where a store could round otherwise or a compare
/// go the other way, for [`edge_kernel`] in `F80` to answer (doc 3.2).
/// Products of two floats are exact.
fn edge_near(
    sphere: Vec3,
    from: Vec3,
    along: Vec3,
    sweep: Vec3,
    r: f32,
    limit: f32,
) -> Option<(EdgeSweep, Option<EdgeStrike>)> {
    let f = f64::from;
    let (sp, fr) = (sphere.as_dvec3(), from.as_dvec3());
    let al = along.as_dvec3();
    let sw = sweep.as_dvec3();
    // A float less a float rounds only for floats 29 or more bits apart.
    let d = sp - fr;
    let rel = DVec3::new(
        st_or!(d.x, 1, exact_add(sp.x, -fr.x, d.x)),
        st_or!(d.y, 1, exact_add(sp.y, -fr.y, d.y)),
        st_or!(d.z, 1, exact_add(sp.z, -fr.z, d.z)),
    );
    // Each component within `U` of itself, off two exact products.
    let pairs = [
        (al.y * sw.z, al.z * sw.y),
        (al.z * sw.x, sw.z * al.x),
        (sw.y * al.x, sw.x * al.y),
    ];
    let across = DVec3::new(
        pairs[0].0 - pairs[0].1,
        pairs[1].0 - pairs[1].1,
        pairs[2].0 - pairs[2].1,
    );
    let t = rel * across;
    let off = (t.x + t.y) + t.z;
    let e_off = 5.0 * U * t.abs().element_sum();
    // Each square within 3 `U` of itself, each partial sum 4, and exact
    // off exact differences of 26 bits.
    let sq = across * across;
    let exact_sq = |i: usize| {
        let (a, b) = pairs[i];
        exact_add(a, -b, across[i]) && across[i].to_bits() & ((1 << 27) - 1) == 0
    };
    let a0 = st_or!(sq.x, 3, exact_sq(0));
    let s1 = sq.y + a0;
    let a1 = st_or!(s1, 4, exact_sq(1) && exact_add(sq.y, a0, s1));
    let s2 = sq.z + a1;
    let across2 = st_or!(s2, 4, exact_sq(2) && exact_add(sq.z, a1, s2));
    let (eps, rf) = (f(CLIP_EPS), f(r));
    let reach_k = eps + rf;
    let reach = st_or!(reach_k, 1, exact_add(eps, rf, reach_k));
    let off2 = off * off;
    let e_off2 = (2.0 * off.abs() + e_off) * e_off + U * off2;
    // `reach_k` within `U` of itself, its square and the product rounded.
    let aa = reach_k * reach_k * across2;
    let room = aa - off2;
    let e_room = 4.0 * U * aa + e_off2 + U * room.abs();
    apart(room, 0.0, e_room)?;
    if 0.0 >= room {
        return Some((EdgeSweep::Clear, None));
    }
    let a2 = al * al;
    let len2_k = (a2.x + a2.y) + a2.z;
    let e_len2_k = 2.0 * U * len2_k;
    let s01 = a2.x + a2.y;
    let len2 = st_or!(
        len2_k,
        2,
        exact_add(a2.x, a2.y, s01) && exact_add(s01, a2.z, len2_k)
    );
    let x = room * len2_k;
    let e_x = room * e_len2_k + len2_k * e_room + U * x;
    if !(e_x < x) {
        return None;
    }
    let root = x.sqrt();
    let e_root = e_x / root + U * root;
    let hq = root / across2;
    let inv_a2 = 1.0 / across2;
    let half = st_near(hq, e_root * inv_a2 + U * hq)?;
    let w = DVec3::new(
        rel.y * al.z - rel.z * al.y,
        rel.z * al.x - rel.x * al.z,
        rel.x * al.y - rel.y * al.x,
    );
    let tm = across * w;
    let mid_scaled = (tm.y + tm.x) + tm.z;
    let e_ms = 6.0 * U * tm.abs().element_sum();
    let mid = mid_scaled / across2;
    let e_mid = e_ms * inv_a2 + U * mid.abs();
    let hm = half + mid;
    apart(hm, 0.0, e_mid)?;
    if 0.0 > hm {
        return Some((EdgeSweep::Clear, None));
    }
    let enter = mid - half;
    let e_enter = e_mid + U * enter.abs();
    apart(enter, f(limit), e_enter)?;
    if enter >= f(limit) {
        return Some((EdgeSweep::Clear, None));
    }
    apart(enter, 0.0, e_enter)?;
    let alv = [(al.x, 0.0), (al.y, 0.0), (al.z, 0.0)];
    let relv = [(rel.x, 0.0), (rel.y, 0.0), (rel.z, 0.0)];
    let swv = [(sw.x, 0.0), (sw.y, 0.0), (sw.z, 0.0)];
    if 0.0 > enter {
        let (s, e_s) = dot_near(relv, alv);
        let s = -s;
        apart(s, 0.0, e_s)?;
        if 0.0 >= s {
            return Some((EdgeSweep::Beyond(0), None));
        }
        apart(s, len2, e_s)?;
        if s >= len2 {
            return Some((EdgeSweep::Beyond(1), None));
        }
        let q = s / len2;
        let q = (q, e_s / len2 + U * q.abs());
        let out = [
            add_near(mul_near(alv[0], q), relv[0]),
            add_near(mul_near(alv[1], q), relv[1]),
            add_near(mul_near(alv[2], q), relv[2]),
        ];
        let (d, e_d) = dot_near(out, swv);
        apart(d, 0.0, e_d)?;
        if d >= 0.0 {
            return Some((EdgeSweep::Clear, None));
        }
        let o = DVec3::new(
            st_near(out[0].0, out[0].1)?,
            st_near(out[1].0, out[1].1)?,
            st_near(out[2].0, out[2].1)?,
        );
        let len = ((o.x * o.x + o.y * o.y) + o.z * o.z).sqrt();
        let (inv, e_inv) = if len > 0.0 {
            let inv = 1.0 / len;
            (inv, 6.0 * U * inv)
        } else {
            (1.0, 0.0)
        };
        let n = o * inv;
        let e_n = o.abs() * e_inv + U * n.abs();
        let normal = Vec3::new(
            st_near(n.x, e_n.x)? as f32,
            st_near(n.y, e_n.y)? as f32,
            st_near(n.z, e_n.z)? as f32,
        );
        let ri = rf * rf * across2;
        let inner = ri - st_near(off2, e_off2)?;
        let e_inner = U * (ri + inner.abs());
        let ms = st_near(mid_scaled, e_ms)?;
        let l = len2 * inner;
        let m2 = ms * ms;
        apart(l, m2, len2 * e_inner + U * l.abs())?;
        let strike = EdgeStrike {
            fraction: 0.0,
            normal,
            startsolid: Some(l > m2),
        };
        return Some((EdgeSweep::Struck, Some(strike)));
    }
    let en = (enter, e_enter);
    let at = [
        add_near(relv[0], mul_near(en, swv[0])),
        add_near(relv[1], mul_near(en, swv[1])),
        add_near(relv[2], mul_near(en, swv[2])),
    ];
    let (s, e_s) = dot_near(alv, at);
    let s = -s;
    apart(s, 0.0, e_s)?;
    if 0.0 >= s {
        return Some((EdgeSweep::Beyond(0), None));
    }
    apart(s, len2, e_s)?;
    if s >= len2 {
        return Some((EdgeSweep::Beyond(1), None));
    }
    let q = s / len2;
    let q = (q, e_s / len2 + U * q.abs());
    let out = [
        add_near(at[0], mul_near(alv[0], q)),
        add_near(at[1], mul_near(alv[1], q)),
        add_near(at[2], mul_near(alv[2], q)),
    ];
    let inv = (1.0 / reach, U / reach);
    let nx = mul_near(out[0], inv);
    let oy = (st_near(out[1].0, out[1].1)?, 0.0);
    let ny = mul_near(oy, inv);
    let oz = (st_near(out[2].0, out[2].1)?, 0.0);
    let nz = mul_near(inv, oz);
    let strike = EdgeStrike {
        fraction: st_near(enter, e_enter)? as f32,
        normal: Vec3::new(
            st_near(nx.0, nx.1)? as f32,
            st_near(ny.0, ny.1)? as f32,
            st_near(nz.0, nz.1)? as f32,
        ),
        startsolid: None,
    };
    Some((EdgeSweep::Struck, Some(strike)))
}

/// The border's corner as 1.7's 0x811626a inlines it
/// (0x811633c..0x8116735) on a stack keeping `K`: the vertex kernel's
/// tests with the offset from the corner `v`, the reach, the root and the
/// contact point kept; past the near end the point's x is stored first
/// (`x_stored`, doc 3). A contact's fraction, normal and whether it sets
/// `startsolid`.
fn corner_kernel<K: Kept>(
    sphere: Vec3,
    v: Vec3,
    x_stored: bool,
    sweep: Vec3,
    len2: f32,
    r: f32,
    limit: f32,
) -> Option<(f32, Vec3, bool)> {
    let k = kf::<K>;
    let rel: [K; 3] = std::array::from_fn(|i| k(sphere[i]) - k(v[i]));
    let sw = vk::<K>(sweep);
    let closing = dot_k(sw, rel);
    let zero = K::of(0.0);
    if closing >= zero {
        return None;
    }
    let dist2 = dot_k(rel, rel);
    let r = k(r);
    let reach = k(CLIP_EPS) + r;
    let gap = dist2 - reach * reach;
    if zero >= gap {
        let inv = K::of(1.0) / dist2.sqrt();
        let normal = Vec3::from_array(rel.map(|c| (c * inv).st()));
        return Some((0.0, normal, r * r > dist2));
    }
    let a = k(len2);
    let b2 = closing * closing;
    let disc = b2 - gap * a;
    if b2 * k(GRAZE) > disc {
        return None;
    }
    let fraction = (-disc.sqrt() - closing) / a;
    if fraction >= k(limit) {
        return None;
    }
    let mut p: [K; 3] = std::array::from_fn(|i| rel[i] + sw[i] * fraction);
    if x_stored {
        p[0] = stk(p[0]);
    }
    let inv = K::of(1.0) / reach;
    let q = p.map(|c| c * inv);
    let h = (K::of(3.0) - dot_k(q, q)) * K::of(0.5);
    let normal = Vec3::new((q[0] * h).st(), (stk(q[1]) * h).st(), (h * stk(q[2])).st());
    Some((fraction.st(), normal, false))
}

/// The top edge `CM_TraceSphereThroughBorder` (1.7's 0x811626a) hands the
/// edge kernel, on a stack keeping `K`: its two ends, each component
/// rounded once off kept products and the far end's off the kept `start +
/// length`, the edge between them off the unrounded ends
/// (0x811627a..0x81162e3), and the sphere's z, `dz` over `z` (doc 3).
fn border_ends<K: Kept>(b: &CollBorder, dz: f32, z: f32) -> ([Vec3; 2], Vec3, f32) {
    let k = kf::<K>;
    let [nx, ny, dist] = b.dist_eq.map(k);
    let (start, length) = (k(b.start), k(b.length));
    let near = [start * ny + nx * dist, dist * ny - nx * start];
    let s1 = start + length;
    let far = [
        nx * dist + stk(ny * s1),
        ny * dist - s1 * nx,
        length * k(b.z_slope) + k(b.z_base),
    ];
    let ends = [
        Vec3::new(near[0].st(), near[1].st(), b.z_base),
        Vec3::new(far[0].st(), far[1].st(), far[2].st()),
    ];
    let along = Vec3::new(
        (near[0] - far[0]).st(),
        (near[1] - far[1]).st(),
        (k(b.z_base) - far[2]).st(),
    );
    (ends, along, (k(dz) + k(z)).st())
}

impl Cx<'_> {
    /// One indexed partition under the AABB tree walk: each triangle
    /// against the point or the capsule; a capsule moving sideways then
    /// meets the partition's borders, end spheres included (doc 2, 3).
    pub(super) fn trace_indexed_partition(
        &mut self,
        m: &IndexedMesh,
        part: &CollPartition,
        tr: &mut ClipTrace,
    ) {
        let first = part.first_tri as usize;
        let client = self.sw.floats == TraceFloats::Cod4Client;
        let near = self.sw.capsule_reach();
        for i in first..first + usize::from(part.tri_count) {
            if near.apart(&self.reach.tris[i])
                && (self.sw.point || !client && self.reach.faces(m)[i].steep(&self.sw))
            {
                continue;
            }
            match (self.sw.point, client) {
                (true, false) => self.point_tri4(m, i, tr),
                (true, true) => self.point_tri_client(m, i, tr),
                (false, false) => self.capsule_tri4(m, i, tr),
                (false, true) => self.capsule_tri_client(m, i, tr),
            }
        }
        let sideways = self.sw.sweep.x != 0.0 || self.sw.sweep.y != 0.0;
        if self.sw.point || !sideways || self.sw.sphere_z == 0.0 {
            return;
        }
        let map = self.map;
        let first = part.first_border as usize;
        let near = self.sw.border_reach();
        for i in first..first + usize::from(part.border_count) {
            if near.apart(&self.reach.borders[i]) {
                continue;
            }
            let b = &map.borders[i];
            if client {
                self.capsule_border_client(b, tr);
            } else {
                self.capsule_border4(b, tr);
            }
        }
    }

    /// The point sweep against triangle `i` (`CM_TracePointThroughTriangle`,
    /// inlined in 1.7's tree walk at `cod4_lnxded` 0x81169e3..0x81179c8):
    /// a front-to-back crossing inside the edges, with no clip epsilon.
    /// Which differences and products are stored floats, and the
    /// `Vec3NormalizeTo` (0x8192a64) normal, are doc 3's.
    fn point_tri4(&self, m: &IndexedMesh, i: usize, tr: &mut ClipTrace) {
        if let Some((normal, fraction)) = self.point_crossing(corners(m, i), tr.fraction) {
            tr.walkable = false;
            tr.normal = normal;
            tr.fraction = fraction;
        }
    }

    fn point_crossing(&self, tri: [Vec3; 3], limit: f32) -> Option<(Vec3, f32)> {
        let [a, b, c] = tri.map(Vec3::as_dvec3);
        let (ba, ca) = (a - b, a - c);
        let n = DVec3::new(
            ba.z * ca.y - stored(ca.z) * ba.y,
            stored(ba.x) * stored(ca.z) - stored(ba.z) * ca.x,
            ca.x * ba.y - stored(ba.x) * stored(ca.y),
        );
        let sweep = self.sw.sweep.as_dvec3();
        let closing = sweep.dot(n);
        if !(closing < 0.0) {
            return None;
        }
        let kept = a - self.sw.start.as_dvec3();
        let rel = DVec3::new(stored(kept.x), stored(kept.y), kept.z);
        // The depth takes x off the stack, the moment its store.
        let depth = (kept.x * n.x + rel.y * n.y) + rel.z * n.z;
        if !(depth <= 0.0 && depth > f64::from(limit) * closing) {
            return None;
        }
        // The crossing's two edge coordinates, scaled by `closing`: inside
        // when each lies between it and 0 and so does their difference.
        let moment = sweep.cross(rel);
        let (s, t) = (moment.dot(ba), moment.dot(ca));
        let inside = s <= 0.0 && closing <= s && t >= 0.0 && closing <= s - t;
        inside.then(|| {
            let normal = crate::x87::normalize_to(n.as_vec3());
            (normal, (stored(depth) / stored(closing)) as f32)
        })
    }

    /// The capsule against triangle `i` (`CM_TraceCapsuleThroughTriangle`,
    /// inlined in 1.7's tree walk at `cod4_lnxded` 0x8116cd1..0x8117aa6):
    /// its sphere nearer the face against the face 0.125 out; a contact
    /// outside an edge sweeps the sphere at that edge (`v0 v1`, `v0 v2`,
    /// `v1 v2`), and past an edge's end at that corner. An edge contact
    /// takes the edge's walkable bit (`3 i + the opposite corner`), a
    /// corner the AND of the edges swept past. Which values are stored
    /// floats and which stay on the x87 stack (an `f64` here) is the
    /// binary's (doc 3).
    fn capsule_tri4(&self, m: &IndexedMesh, i: usize, tr: &mut ClipTrace) {
        let sw = &self.sw;
        let &Face {
            n,
            nz: nzk,
            normal,
            area2,
        } = &self.reach.faces(m)[i];
        let sweep = sw.sweep.as_dvec3();
        let closing_k =
            (sweep.y * f64::from(n.y) + stored(sweep.x * f64::from(n.x))) + nzk * sweep.z;
        if closing_k >= 0.0 {
            return;
        }
        let closing = stored(closing_k);
        let area2 = f64::from(area2);
        let a = m.verts[usize::from(m.tris[i][0])];
        let a64 = a.as_dvec3();
        // The lower sphere, or the upper under a face turned down.
        let off = if normal.z >= 0.0 {
            sw.sphere_z
        } else {
            -sw.sphere_z
        };
        let start = sw.start.as_dvec3();
        let sphere_z = start.z - f64::from(off);
        let sphere = Vec3::new(sw.start.x, sw.start.y, sphere_z as f32);
        let nk = normal.as_dvec3();
        let r = f64::from(sw.radius);
        let lead = DVec3::new(
            (-r * nk.x + start.x) - a64.x,
            (nk.y * -r + start.y) - a64.y,
            (-r * nk.z + sphere_z) - a64.z,
        );
        let gap = (nk.x * lead.x + nk.y * lead.y) + nk.z * lead.z;
        let (fraction, solid, foot) = if 0.0 > gap {
            // Already through the face's plane: solid when the centre is
            // within a radius of it, measured from its foot on the plane.
            let rel = DVec3::new(start.x - a64.x, start.y - a64.y, sphere_z - a64.z);
            let d = (nk.x * rel.x + nk.y * rel.y) + nk.z * rel.z;
            if d * d >= r * r {
                return;
            }
            let foot = DVec3::new(rel.x + -d * nk.x, rel.y + nk.y * -d, rel.z + -d * nk.z);
            (0.0, true, foot)
        } else {
            let g = -stored(gap - f64::from(CLIP_EPS));
            let f = ((area2 * g) / closing) as f32;
            if f >= tr.fraction {
                return;
            }
            (f, false, lead)
        };
        let mut moment = DVec3::new(
            foot.z * sweep.y - sweep.z * foot.y,
            sweep.z * foot.x - foot.z * sweep.x,
            sweep.x * foot.y - sweep.y * foot.x,
        );
        let [_, b, c] = corners(m, i);
        let (e01, e02) = (a - b, a - c);
        let e01k = e01.as_dvec3();
        let s_k = e01k.z * moment.z + stored(e01k.y * moment.y + stored(e01k.x * moment.x));
        let s = stored(s_k);
        let mut outside = false;
        let mut walk = true;
        let mut corner = None;
        // `None` when the edge is struck (the triangle is done), else the
        // corner past an end, with the edge's walkable bit.
        let edge = |from, along, ends: [Vec3; 2], opposite, tr: &mut ClipTrace| match self
            .sweep_edge(sphere, from, along, tr)
        {
            EdgeSweep::Struck => {
                tr.walkable = m.edge_walkable(3 * i + opposite);
                None
            }
            EdgeSweep::Clear => Some(None),
            EdgeSweep::Beyond(end) => Some(Some((ends[end], m.edge_walkable(3 * i + opposite)))),
        };
        if 0.0 > s_k {
            // The moment goes through a float across the edge's call.
            moment = DVec3::new(stored(moment.x), stored(moment.y), stored(moment.z));
            let Some(beyond) = edge(a, e01, [a, b], 2, tr) else {
                return;
            };
            if let Some((v, bit)) = beyond {
                corner = Some(v);
                walk = bit;
            }
            outside = true;
        }
        let e02s = e02.as_dvec3();
        let t_k = (moment.x * e02s.x + moment.y * e02s.y) + moment.z * e02s.z;
        let mut t = t_k;
        if t_k > 0.0 {
            t = stored(t_k);
            let Some(beyond) = edge(a, e02, [a, c], 1, tr) else {
                return;
            };
            if let Some((v, bit)) = beyond {
                corner = Some(v);
                walk &= bit;
            }
            outside = true;
        }
        if closing > t - s {
            let Some(beyond) = edge(b, b - c, [b, c], 0, tr) else {
                return;
            };
            if let Some((v, bit)) = beyond {
                corner = Some(v);
                walk &= bit;
            }
        } else if !outside {
            tr.normal = normal;
            tr.walkable = false;
            tr.fraction = if -fraction < 0.0 { fraction } else { 0.0 };
            tr.startsolid = solid;
            return;
        }
        if let Some(v) = corner {
            self.vertex4(sphere, v, walk, tr);
        }
    }

    /// The 1.7 client's capsule against triangle `i` (`iw3mp.exe`
    /// 0x4f05c0): [`Self::capsule_tri4`]'s tests in its order, but the
    /// edges, the normal, the closing speed, the sphere's centre, its lead
    /// point, the gap, the foot, the moment and both edge coordinates each
    /// stored, the normal through 0x55f6e0's stored length, and the client's
    /// edge and corner kernels (doc 3).
    fn capsule_tri_client(&self, m: &IndexedMesh, i: usize, tr: &mut ClipTrace) {
        let sw = &self.sw;
        let k = f64::from;
        let [a, b, c] = corners(m, i);
        let (e01, e02) = (a - b, a - c);
        let n = Vec3::new(
            (k(e02.y) * k(e01.z) - k(e02.z) * k(e01.y)) as f32,
            (k(e01.x) * k(e02.z) - k(e01.z) * k(e02.x)) as f32,
            (k(e02.x) * k(e01.y) - k(e01.x) * k(e02.y)) as f32,
        );
        let sweep = sw.sweep;
        let closing = ((k(sweep.y) * k(n.y) + k(n.x) * k(sweep.x)) + k(sweep.z) * k(n.z)) as f32;
        if closing >= 0.0 {
            return;
        }
        let (normal, area2) = crate::x87::normalize_stored_len(n);
        let off = if normal.z >= 0.0 {
            sw.sphere_z
        } else {
            -sw.sphere_z
        };
        let sphere = Vec3::new(sw.start.x, sw.start.y, sw.start.z - off);
        let r = -sw.radius;
        let lead = Vec3::new(
            (k(normal.x) * k(r) + k(sphere.x)) as f32,
            (k(normal.y) * k(r) + k(sphere.y)) as f32,
            (k(r) * k(normal.z) + k(sphere.z)) as f32,
        ) - a;
        // `(y + x) + z`, as the dots here sum.
        let dot = |p: Vec3, q: Vec3| ((k(p.y) * k(q.y) + k(p.x) * k(q.x)) + k(p.z) * k(q.z)) as f32;
        let gap = dot(normal, lead);
        let (fraction, solid, foot) = if !(gap < 0.0) {
            let f = (-(((k(gap) - k(CLIP_EPS)) * k(area2)) / k(closing))) as f32;
            if tr.fraction <= f {
                return;
            }
            (f, false, lead)
        } else {
            let rel = sphere - a;
            let d = dot(rel, normal);
            if (k(sw.radius) * k(sw.radius)) as f32 as f64 <= k(d) * k(d) {
                return;
            }
            let nd = k(-d);
            let foot = Vec3::new(
                (k(rel.x) + nd * k(normal.x)) as f32,
                (k(rel.y) + k(normal.y) * nd) as f32,
                (k(rel.z) + nd * k(normal.z)) as f32,
            );
            (0.0, true, foot)
        };
        let moment = Vec3::new(
            (k(sweep.y) * k(foot.z) - k(foot.y) * k(sweep.z)) as f32,
            (k(foot.x) * k(sweep.z) - k(foot.z) * k(sweep.x)) as f32,
            (k(foot.y) * k(sweep.x) - k(foot.x) * k(sweep.y)) as f32,
        );
        let s = dot(moment, e01);
        let mut outside = false;
        let mut walk = true;
        let mut corner = None;
        let edge = |from, along, ends: [Vec3; 2], opposite, tr: &mut ClipTrace| match self
            .sweep_edge_client(sphere, from, along, tr)
        {
            EdgeSweep::Struck => {
                tr.walkable = m.edge_walkable(3 * i + opposite);
                None
            }
            EdgeSweep::Clear => Some(None),
            EdgeSweep::Beyond(end) => Some(Some((ends[end], m.edge_walkable(3 * i + opposite)))),
        };
        if 0.0 > s {
            outside = true;
            let Some(beyond) = edge(a, e01, [a, b], 2, tr) else {
                return;
            };
            if let Some((v, bit)) = beyond {
                corner = Some(v);
                walk = bit;
            }
        }
        let t = dot(moment, e02);
        if 0.0 < t {
            outside = true;
            let Some(beyond) = edge(a, e02, [a, c], 1, tr) else {
                return;
            };
            if let Some((v, bit)) = beyond {
                corner = Some(v);
                walk &= bit;
            }
        }
        if k(closing) > k(t) - k(s) {
            let Some(beyond) = edge(b, b - c, [b, c], 0, tr) else {
                return;
            };
            if let Some((v, bit)) = beyond {
                corner = Some(v);
                walk &= bit;
            }
        } else if !outside {
            tr.normal = normal;
            tr.walkable = false;
            tr.fraction = if -fraction < 0.0 { fraction } else { 0.0 };
            tr.startsolid = solid;
            return;
        }
        if let Some(v) = corner {
            self.vertex_client(sphere, v, walk, tr);
        }
    }

    /// The 1.7 client's point sweep against triangle `i` (`iw3mp.exe`
    /// 0x4efce0): [`Self::point_tri4`]'s tests with the edges, the normal,
    /// the closing speed, the offset, the depth, the moment and both edge
    /// coordinates each stored, the normal through 0x55f6e0 (doc 3).
    fn point_tri_client(&self, m: &IndexedMesh, i: usize, tr: &mut ClipTrace) {
        let sw = &self.sw;
        let k = f64::from;
        let [a, b, c] = corners(m, i);
        let (e01, e02) = (a - b, a - c);
        let n = Vec3::new(
            (k(e02.y) * k(e01.z) - k(e02.z) * k(e01.y)) as f32,
            (k(e02.z) * k(e01.x) - k(e01.z) * k(e02.x)) as f32,
            (k(e01.y) * k(e02.x) - k(e02.y) * k(e01.x)) as f32,
        );
        let dot = |p: Vec3, q: Vec3| super::trace::dot(p, q) as f32;
        let closing = dot(sw.sweep, n);
        // Each test below lets a NaN through, as the binary's flags do.
        if closing >= 0.0 {
            return;
        }
        let rel = a - sw.start;
        let depth = dot(n, rel);
        if depth > 0.0 || k(tr.fraction) * k(closing) >= k(depth) {
            return;
        }
        let sweep = sw.sweep;
        let moment = Vec3::new(
            (k(sweep.y) * k(rel.z) - k(sweep.z) * k(rel.y)) as f32,
            (k(sweep.z) * k(rel.x) - k(sweep.x) * k(rel.z)) as f32,
            (k(sweep.x) * k(rel.y) - k(sweep.y) * k(rel.x)) as f32,
        );
        let s = dot(moment, e01);
        if s > 0.0 || closing > s {
            return;
        }
        let t = dot(moment, e02);
        if t < 0.0 || k(s) - k(t) < k(closing) {
            return;
        }
        tr.walkable = false;
        tr.normal = crate::x87::normalize_stored_len(n).0;
        tr.fraction = (k(depth) / k(closing)) as f32;
    }

    /// The 1.7 client's `CM_TraceSphereThroughEdge` (`iw3mp.exe`
    /// 0x4eff70): [`Self::sweep_edge`]'s tests in its order, with nearly
    /// every value stored and its own normals (doc 3).
    fn sweep_edge_client(
        &self,
        sphere: Vec3,
        from: Vec3,
        along: Vec3,
        tr: &mut ClipTrace,
    ) -> EdgeSweep {
        let sw = &self.sw;
        let k = f64::from;
        let (rel, al, sweep) = (sphere - from, along, sw.sweep);
        let across = Vec3::new(
            (k(sweep.z) * k(al.y) - k(sweep.y) * k(al.z)) as f32,
            (k(al.z) * k(sweep.x) - k(sweep.z) * k(al.x)) as f32,
            (k(sweep.y) * k(al.x) - k(al.y) * k(sweep.x)) as f32,
        );
        let dot = |p: Vec3, q: Vec3| super::trace::dot(p, q) as f32;
        let off = dot(across, rel);
        let across2 = dot(across, across);
        let reach = (k(sw.radius) + k(CLIP_EPS)) as f32;
        // The square of a stored float is exact in a double.
        let off2 = k(off) * k(off);
        let reach2 = (k(reach) * k(reach)) as f32;
        let room = (k(reach2) * k(across2) - off2) as f32;
        // Each test below lets a NaN through, as the binary's flags do.
        if room <= 0.0 {
            return EdgeSweep::Clear;
        }
        let len2 = dot(al, al);
        let root = crate::x87::sqrt_stored(k(room) * k(len2));
        let half = (k(root) / k(across2)) as f32;
        let w = Vec3::new(
            (k(rel.y) * k(al.z) - k(rel.z) * k(al.y)) as f32,
            (k(rel.z) * k(al.x) - k(rel.x) * k(al.z)) as f32,
            (k(al.y) * k(rel.x) - k(al.x) * k(rel.y)) as f32,
        );
        let mid_scaled = dot(across, w);
        let mid = (k(mid_scaled) / k(across2)) as f32;
        if 0.0 > (k(half) + k(mid)) as f32 {
            return EdgeSweep::Clear;
        }
        let enter = (k(mid) - k(half)) as f32;
        if tr.fraction <= enter {
            return EdgeSweep::Clear;
        }
        let inside = enter < 0.0;
        let at = if inside {
            rel
        } else {
            crate::x87::ma_stored(rel, enter, sweep)
        };
        let s = -dot(al, at);
        if s <= 0.0 {
            return EdgeSweep::Beyond(0);
        }
        if len2 <= s {
            return EdgeSweep::Beyond(1);
        }
        let out = crate::x87::ma_stored(at, (k(s) / k(len2)) as f32, al);
        if inside {
            if dot(sweep, out) >= 0.0 {
                return EdgeSweep::Clear;
            }
            tr.normal = crate::x87::normalize_stored_len(out).0;
            tr.fraction = 0.0;
            let r = k(sw.radius);
            let inner = ((r * r) * k(across2) - off2) as f32;
            tr.startsolid = k(inner) * k(len2) > k(mid_scaled) * k(mid_scaled);
            return EdgeSweep::Struck;
        }
        let inv = (1.0 / k(reach)) as f32;
        tr.normal = Vec3::new(
            (k(inv) * k(out.x)) as f32,
            (k(out.y) * k(inv)) as f32,
            (k(inv) * k(out.z)) as f32,
        );
        tr.fraction = enter;
        EdgeSweep::Struck
    }

    /// The 1.7 client's `CM_TraceSphereThroughVertex` (`iw3mp.exe`
    /// 0x4f0370), which its triangles and its borders call:
    /// [`Self::vertex4`]'s tests with the offset, closing speed, squared
    /// distance, gap, discriminant, fraction and each normal step stored
    /// (doc 3). `walkable` takes `walk`.
    fn vertex_client(&self, sphere: Vec3, v: Vec3, walk: bool, tr: &mut ClipTrace) {
        let sw = &self.sw;
        let k = f64::from;
        let rel = sphere - v;
        let dot = |p: Vec3, q: Vec3| super::trace::dot(p, q) as f32;
        let closing = dot(rel, sw.sweep);
        // Each test below lets a NaN through, as the binary's flags do.
        if closing >= 0.0 {
            return;
        }
        let dist2 = dot(rel, rel);
        let reach = k(sw.radius) + k(CLIP_EPS);
        let gap = (k(dist2) - reach * reach) as f32;
        let r = k(sw.radius);
        if gap <= 0.0 {
            let inv = (1.0 / k(crate::x87::sqrt_stored(k(dist2)))) as f32;
            tr.normal = crate::x87::scale_stored(rel, inv);
            tr.walkable = walk;
            tr.fraction = 0.0;
            if (r * r) as f32 > dist2 {
                tr.startsolid = true;
            }
            return;
        }
        let a = k(sw.sweep_len2);
        let b2 = (k(closing) * k(closing)) as f32;
        let disc = (k(b2) - k(gap) * a) as f32;
        if k(b2) * k(GRAZE) > k(disc) {
            return;
        }
        let root = crate::x87::sqrt_stored(k(disc));
        let fraction = ((-k(root) - k(closing)) / a) as f32;
        if tr.fraction <= fraction {
            return;
        }
        let n = crate::x87::ma_stored(rel, fraction, sw.sweep);
        let n = crate::x87::scale_stored(n, (1.0 / reach) as f32);
        let h = ((3.0 - k(dot(n, n))) * 0.5) as f32;
        tr.normal = crate::x87::scale_stored(n, h);
        tr.walkable = walk;
        tr.fraction = fraction;
    }

    /// The 1.7 server's capsule against a border, inlined in its tree walk
    /// (`cod4_lnxded` 0x8117073..0x8117b06): CoD2's tests
    /// ([`Self::capsule_border`]) with every distance, product and fraction
    /// kept, the reach and the far corner's y stored, and a wall top beside
    /// the straight part but within a radius of an end sphere's centre met
    /// by that sphere ([`Self::border_sphere`]). A straight or corner
    /// contact clears `walkable` (doc 3).
    fn capsule_border4(&self, b: &CollBorder, tr: &mut ClipTrace) {
        let sw = &self.sw;
        let k = f64::from;
        let (nx, ny, dist) = (k(b.dist_eq[0]), k(b.dist_eq[1]), k(b.dist_eq[2]));
        let (sx, sy, sz) = (k(sw.sweep.x), k(sw.sweep.y), k(sw.sweep.z));
        let (px, py, pz) = (k(sw.start.x), k(sw.start.y), k(sw.start.z));
        let (r, half) = (k(sw.radius), k(sw.sphere_z));
        // Each test below lets a NaN through, as the binary's flags do.
        let approach = sx * nx + sy * ny;
        if approach >= 0.0 {
            return;
        }
        let reach = stored(r + k(CLIP_EPS));
        let limit = k(tr.fraction);
        let f = (reach - ((px * nx + py * ny) - dist)) / approach;
        if f >= limit || -reach > k(sw.sweep_len) * f {
            return;
        }
        let along = ((sx * f + px) * ny - (sy * f + py) * nx) - k(b.start);
        // The end the sweep passed, its corner's offset from the start
        // (near: both kept; far: y off the stored corner), and its wall
        // top's height less the start's.
        let end = if 0.0 > along {
            let s = k(b.start);
            let v = [px - (s * ny + dist * nx), py - (dist * ny - s * nx)];
            Some((v, 0.0, stored((k(b.z_base) - pz).abs())))
        } else if along > k(b.length) {
            let s = k(b.start) + k(b.length);
            let v = [px - (ny * s + dist * nx), py - stored(dist * ny - s * nx)];
            let top = k(b.length) * k(b.z_slope) + k(b.z_base);
            Some((v, k(b.length), stored((pz - top).abs())))
        } else {
            None
        };
        let (f, along, hit_z) = match end {
            Some((v, end_along, dz)) => {
                let bb = sx * v[0] + sy * v[1];
                if bb >= 0.0 {
                    return;
                }
                let c0 = v[0] * v[0] + v[1] * v[1];
                let c = c0 - reach * reach;
                if 0.0 > c {
                    if dz > half {
                        return;
                    }
                    tr.normal = Vec3::new(b.dist_eq[0], b.dist_eq[1], 0.0);
                    tr.walkable = false;
                    tr.fraction = 0.0;
                    if r * r > c0 {
                        tr.startsolid = true;
                    }
                    return;
                }
                let len2 = k(sw.sweep_len2);
                let disc = bb * bb - c * len2;
                if 0.0 > disc {
                    return;
                }
                let f = (-bb - disc.sqrt()) / len2;
                if f >= limit || 0.0 >= f {
                    return;
                }
                (f, end_along, sz * f + pz)
            }
            // The hit's z is off the fraction before `fcmovbe` lifts it to
            // 0 (a NaN stays).
            None => (if 0.0 > f { 0.0 } else { f }, along, sz * f + pz),
        };
        let above = (along * k(b.z_slope) + k(b.z_base)) - hit_z;
        if above > half {
            if r + half > above {
                self.border_sphere(b, sw.sphere_z, tr);
            }
        } else if -half > above {
            if above > -half - r {
                self.border_sphere(b, -sw.sphere_z, tr);
            }
        } else {
            tr.fraction = f as f32;
            tr.walkable = false;
            tr.normal = Vec3::new(b.dist_eq[0], b.dist_eq[1], 0.0);
        }
    }

    /// The 1.7 client's capsule against a border (`iw3mp.exe` 0x4f1ae0):
    /// [`Self::capsule_border`]'s tests with 1.7's end spheres, but the
    /// distance off the line, `r^2` and the wall top's height over the hit
    /// stored where the server keeps them, the top's height kept where the
    /// server stores it, and a corner contact clearing `walkable` (doc 3).
    fn capsule_border_client(&self, b: &CollBorder, tr: &mut ClipTrace) {
        let sw = &self.sw;
        let k = f64::from;
        let [nx, ny, dist] = b.dist_eq;
        let approach = (k(sw.sweep.y) * k(ny) + k(nx) * k(sw.sweep.x)) as f32;
        // Each test below lets a NaN through, as the binary's flags do.
        if approach >= 0.0 {
            return;
        }
        let reach = (k(sw.radius) + k(CLIP_EPS)) as f32;
        let d = (k(sw.start.x) * k(nx) + k(sw.start.y) * k(ny)) as f32;
        let d = (k(d) - k(dist)) as f32;
        let mut f = ((k(reach) - k(d)) / k(approach)) as f32;
        if tr.fraction <= f || -k(reach) > k(sw.sweep_len) * k(f) {
            return;
        }
        let mut hit = crate::x87::ma_stored(sw.start, f, sw.sweep);
        let mut along = ((k(ny) * k(hit.x) - k(nx) * k(hit.y)) - k(b.start)) as f32;
        // The end the sweep passed: its distance along the line, kept, its
        // `along` and its wall top's height less the start's.
        let end = if along < 0.0 {
            Some((k(b.start), 0.0, (k(b.z_base) - k(sw.start.z)) as f32))
        } else if b.length < along {
            let top = (k(b.z_slope) * k(b.length) + k(b.z_base)) as f32;
            let s = k(b.length) + k(b.start);
            Some((s, b.length, (k(sw.start.z) - k(top)) as f32))
        } else {
            None
        };
        if let Some((s, end_along, dz)) = end {
            let corner = [
                (k(dist) * k(nx) + k(ny) * s) as f32,
                (k(dist) * k(ny) - k(nx) * s) as f32,
            ];
            let v = [sw.start.x - corner[0], sw.start.y - corner[1]];
            let bb = (k(sw.sweep.x) * k(v[0]) + k(sw.sweep.y) * k(v[1])) as f32;
            if bb >= 0.0 {
                return;
            }
            let c0 = (k(v[0]) * k(v[0]) + k(v[1]) * k(v[1])) as f32;
            let c = (k(c0) - k(reach) * k(reach)) as f32;
            if c < 0.0 {
                if sw.sphere_z < dz.abs() {
                    return;
                }
                tr.normal = Vec3::new(nx, ny, 0.0);
                tr.fraction = 0.0;
                tr.walkable = false;
                if (k(sw.radius) * k(sw.radius)) as f32 > c0 {
                    tr.startsolid = true;
                }
                return;
            }
            let disc = (k(bb) * k(bb) - k(c) * k(sw.sweep_len2)) as f32;
            if disc < 0.0 {
                return;
            }
            let root = crate::x87::sqrt_stored(k(disc));
            f = ((k(-bb) - k(root)) / k(sw.sweep_len2)) as f32;
            if tr.fraction <= f || f <= 0.0 {
                return;
            }
            hit = crate::x87::ma_stored(sw.start, f, sw.sweep);
            along = end_along;
        } else if f < 0.0 {
            f = 0.0;
        }
        let above = ((k(b.z_slope) * k(along) + k(b.z_base)) - k(hit.z)) as f32;
        let sz = sw.sphere_z;
        if sz < above {
            if (k(sz) + k(sw.radius)) as f32 > above {
                self.border_sphere_client(b, sz, tr);
            }
        } else if !(-sz > above) {
            tr.walkable = false;
            tr.fraction = f;
            tr.normal = Vec3::new(nx, ny, 0.0);
        } else if ((k(-sz) - k(sw.radius)) as f32) < above {
            self.border_sphere_client(b, -sz, tr);
        }
    }

    /// The 1.7 client's `CM_TraceSphereThroughBorder` (`iw3mp.exe`
    /// 0x4f19f0): [`Self::border_sphere`] with the wall top's ends each
    /// rounded once, the client's edge kernel, then its corner kernel with
    /// `walk` clear (doc 3).
    fn border_sphere_client(&self, b: &CollBorder, dz: f32, tr: &mut ClipTrace) {
        let k = f64::from;
        let [nx, ny, dist] = b.dist_eq;
        let s1 = k(b.length) + k(b.start);
        let ends = [
            Vec3::new(
                (k(ny) * k(b.start) + k(nx) * k(dist)) as f32,
                (k(dist) * k(ny) - k(nx) * k(b.start)) as f32,
                b.z_base,
            ),
            Vec3::new(
                (k(nx) * k(dist) + k(ny) * s1) as f32,
                (k(dist) * k(ny) - k(nx) * s1) as f32,
                (k(b.z_slope) * k(b.length) + k(b.z_base)) as f32,
            ),
        ];
        let mut sphere = self.sw.start;
        sphere.z += dz;
        if let EdgeSweep::Beyond(end) =
            self.sweep_edge_client(sphere, ends[0], ends[0] - ends[1], tr)
        {
            self.vertex_client(sphere, ends[end], false, tr);
        }
    }

    /// `CM_TraceSphereThroughEdge` (1.7's 0x81150ae): the sphere at
    /// `sphere`, grown by the clip epsilon, swept at the line `from + s
    /// along`, by [`edge_kernel`] at the server's 64 bits: in doubles, run
    /// again in [`F80`] where a store or compare lies within the doubles'
    /// error of going otherwise (doc 3.2). A strike is written into `tr`.
    fn sweep_edge(&self, sphere: Vec3, from: Vec3, along: Vec3, tr: &mut ClipTrace) -> EdgeSweep {
        let (sweep, r, limit) = (self.sw.sweep, self.sw.radius, tr.fraction);
        let (code, strike) = edge_near(sphere, from, along, sweep, r, limit)
            .unwrap_or_else(|| edge_kernel::<F80>(sphere, from, along, sweep, r, limit));
        if let Some(s) = strike {
            tr.fraction = s.fraction;
            tr.normal = s.normal;
            if let Some(solid) = s.startsolid {
                tr.startsolid = solid;
            }
        }
        code
    }

    /// `CM_TraceSphereThroughVertex` as the triangle arm inlines it
    /// (`cod4_lnxded` 0x8117354..0x8117aa6): the sphere at `sphere`, grown
    /// by the clip epsilon, swept at the corner `v`. The nearer root, its
    /// normal one Newton step of the reciprocal length from unit; a sphere
    /// already within reach meets it at fraction 0. `walkable` takes `walk`.
    fn vertex4(&self, sphere: Vec3, v: Vec3, walk: bool, tr: &mut ClipTrace) {
        let sw = &self.sw;
        let rel = sphere.as_dvec3() - v.as_dvec3();
        let sweep = sw.sweep.as_dvec3();
        let closing = (rel.x * sweep.x + rel.y * sweep.y) + rel.z * sweep.z;
        if closing >= 0.0 {
            return;
        }
        let dist2 = (rel.x * rel.x + rel.y * rel.y) + rel.z * rel.z;
        let reach = f64::from(sw.radius) + f64::from(CLIP_EPS);
        let gap = dist2 - reach * reach;
        if 0.0 >= gap {
            let inv = 1.0 / dist2.sqrt();
            tr.normal = (rel * inv).as_vec3();
            tr.walkable = walk;
            tr.fraction = 0.0;
            if f64::from(sw.radius) * f64::from(sw.radius) > dist2 {
                tr.startsolid = true;
            }
            return;
        }
        let a = f64::from(sw.sweep_len2);
        let b2 = closing * closing;
        let disc = b2 - gap * a;
        if b2 * f64::from(GRAZE) > disc {
            return;
        }
        let fraction = (-disc.sqrt() - closing) / a;
        if fraction >= f64::from(tr.fraction) {
            return;
        }
        let n = (rel + fraction * sweep).as_vec3().as_dvec3();
        let inv = 1.0 / (f64::from(CLIP_EPS) + f64::from(sw.radius));
        let k = n * inv;
        let h = (3.0 - ((k.x * k.x + k.y * k.y) + k.z * k.z)) * 0.5;
        tr.normal = Vec3::new(
            (k.x * h) as f32,
            (stored(k.y) * h) as f32,
            (h * stored(k.z)) as f32,
        );
        tr.walkable = walk;
        tr.fraction = fraction as f32;
    }

    /// The border's corner as 1.7's 0x811626a inlines it: [`corner_kernel`]
    /// at the server's 64 bits, in doubles where their bounds say so (doc
    /// 3.2). A contact clears `walkable`.
    fn border_corner(&self, sphere: Vec3, v: Vec3, x_stored: bool, tr: &mut ClipTrace) {
        let sw = &self.sw;
        let (sweep, len2, r, limit) = (sw.sweep, sw.sweep_len2, sw.radius, tr.fraction);
        let hit = kept::exact(
            || corner_kernel::<Bounded>(sphere, v, x_stored, sweep, len2, r, limit),
            || corner_kernel::<F80>(sphere, v, x_stored, sweep, len2, r, limit),
        );
        if let Some((fraction, normal, solid)) = hit {
            tr.normal = normal;
            tr.walkable = false;
            tr.fraction = fraction;
            tr.startsolid |= solid;
        }
    }

    /// The capsule's end sphere `dz` off its middle against a border's
    /// top edge, from the border's start to its end, then the end it
    /// passed (`CM_TraceSphereThroughBorder`, 1.7's 0x811626a, doc 2): the
    /// ends and the edge of [`border_ends`] at the server's 64 bits, then
    /// [`Self::sweep_edge`] and [`Self::border_corner`] (doc 3.2).
    fn border_sphere(&self, b: &CollBorder, dz: f32, tr: &mut ClipTrace) {
        let z = self.sw.start.z;
        let (ends, along, sphere_z) = kept::exact(
            || border_ends::<Bounded>(b, dz, z),
            || border_ends::<F80>(b, dz, z),
        );
        let s = self.sw.start;
        let sphere = Vec3::new(s.x, s.y, sphere_z);
        if let EdgeSweep::Beyond(end) = self.sweep_edge(sphere, ends[0], along, tr) {
            self.border_corner(sphere, ends[end], end == 0, tr);
        }
    }

    /// `CM_PositionTestInAabbTree_r` over indexed triangles, depth first,
    /// the children stopping once one leaves the trace solid (doc 2). A
    /// leaf is solid when the capsule's axis, a point when it has no
    /// length, comes within its radius of a triangle by [`super::pos4`]'s
    /// tests: the client's (`iw3mp.exe` 0x4f2180) or the server's
    /// (`cod4_lnxded` 0x811546a, doc 3.1), each node culled by its walk's
    /// `CM_CullBox` (doc 3.3).
    pub(super) fn position_indexed_r(&mut self, m: &IndexedMesh, tree: usize, tr: &mut ClipTrace) {
        if self.sw.passes(&self.sw.reach, &self.reach.aabbs[tree]) {
            return;
        }
        let node = &self.map.aabbs[tree];
        let culled = if self.sw.floats == TraceFloats::Cod4Server {
            self.cull_box_server(node.origin, node.half_size, true)
        } else {
            self.cull_box(node.origin, node.half_size)
        };
        if culled {
            return;
        }
        if node.child_count > 0 {
            let first = node.child_or_partition as usize;
            let _ = (first..first + usize::from(node.child_count)).any(|child| {
                self.position_indexed_r(m, child, tr);
                tr.startsolid
            });
            return;
        }
        let Some(part) = self.stamp_partition(node.child_or_partition as usize) else {
            return;
        };
        let first = part.first_tri as usize;
        let test = if self.sw.floats == TraceFloats::Cod4Client {
            super::pos4::capsule_in_tri
        } else {
            super::pos4::capsule_in_tri_server
        };
        let sw = &self.sw;
        let touches = (first..first + usize::from(part.tri_count))
            .any(|i| test(sw.start, sw.radius, sw.sphere_z, corners(m, i)));
        if touches {
            tr.fraction = 0.0;
            tr.startsolid = true;
            tr.allsolid = true;
        }
    }
}

#[cfg(test)]
mod vectors;

#[cfg(test)]
mod tests {

    use super::super::{CLeaf, CNode, CPlane, ClipMap, CollAabbTree, MASK_PLAYERSOLID};
    use super::*;

    /// One leaf holding one indexed floor triangle at z 0 with corners
    /// (-200, -100), (-200, 100), (-100, -100); only the long edge
    /// (opposite vertex 0) is walkable.
    pub(super) fn map() -> ClipMap {
        ClipMap {
            planes: vec![CPlane {
                normal: Vec3::Z,
                dist: -1000.0,
                kind: 2,
                signbits: 0,
            }],
            nodes: vec![CNode {
                plane: 0,
                children: [-1, -1],
            }],
            leafs: vec![CLeaf {
                first_aabb: 0,
                aabb_count: 1,
                brush_contents: 0,
                terrain_contents: 1,
                mins: Vec3::ZERO,
                maxs: Vec3::ZERO,
                brush_node: 0,
            }],
            brush_nodes: Vec::new(),
            leaf_brush_list: Vec::new(),
            brushes: Vec::new(),
            materials: vec![(0, 1)],
            verts: Vec::new(),
            edges: Vec::new(),
            tris: Vec::new(),
            borders: Vec::new(),
            partitions: vec![CollPartition {
                unused: 0,
                tri_count: 1,
                border_count: 0,
                first_tri: 0,
                first_border: 0,
            }],
            aabbs: vec![CollAabbTree {
                origin: Vec3::new(-150.0, 0.0, 0.0),
                half_size: Vec3::new(50.0, 100.0, 1.0),
                material: 0,
                child_count: 0,
                child_or_partition: 0,
            }],
            indexed: Some(IndexedMesh {
                verts: vec![
                    Vec3::new(-200.0, -100.0, 0.0),
                    Vec3::new(-200.0, 100.0, 0.0),
                    Vec3::new(-100.0, -100.0, 0.0),
                ],
                tris: vec![[0, 1, 2]],
                walkable: vec![0b001, 0, 0, 0],
            }),
            reach: Default::default(),
        }
    }

    const MINS: Vec3 = Vec3::new(-15.0, -15.0, 0.0);
    const MAXS: Vec3 = Vec3::new(15.0, 15.0, 70.0);

    fn down(x: f32, y: f32) -> (Vec3, Vec3) {
        (Vec3::new(x, y, 100.0), Vec3::new(x, y, -100.0))
    }

    #[test]
    fn a_point_crosses_the_face_with_no_epsilon() {
        let (s, e) = down(-170.0, -50.0);
        let t = map().trace(s, e, Vec3::ZERO, Vec3::ZERO, MASK_PLAYERSOLID);
        assert_eq!((t.fraction, t.normal), (0.5, Vec3::Z));
        let up = map().trace(e, s, Vec3::ZERO, Vec3::ZERO, MASK_PLAYERSOLID);
        assert_eq!(up.fraction, 1.0);
    }

    #[test]
    fn a_capsule_lands_on_the_face_then_on_the_walkable_edge() {
        let (s, e) = down(-170.0, -50.0);
        let t = map().trace(s, e, MINS, MAXS, MASK_PLAYERSOLID);
        assert!((t.fraction - (100.0 - 0.125) / 200.0).abs() < 1e-6, "{t:?}");
        assert!(!t.walkable && !t.startsolid && t.normal == Vec3::Z);
        // 13.4 off the long edge, outside the face: the lower sphere meets
        // the edge, which carries its walkable bit.
        let (s, e) = down(-140.0, 10.0);
        let t = map().trace(s, e, MINS, MAXS, MASK_PLAYERSOLID);
        assert!(t.fraction < 1.0 && t.walkable && t.normal.z < 1.0, "{t:?}");
    }

    #[test]
    fn a_capsule_on_the_face_is_all_solid() {
        let m = map();
        let p = Vec3::new(-170.0, -50.0, -5.0);
        assert!(m.trace(p, p, MINS, MAXS, MASK_PLAYERSOLID).allsolid);
        let clear = Vec3::new(-170.0, -50.0, 0.5);
        assert!(
            !m.trace(clear, clear, MINS, MAXS, MASK_PLAYERSOLID)
                .startsolid
        );
    }

    /// One kernel call on the sweep `start..end` in each model, the
    /// server's then the client's: what it returned and the trace after.
    fn both<R>(
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        f: impl Fn(&mut Cx, bool, &mut ClipTrace) -> R,
    ) -> [(R, Bits); 2] {
        let m = map();
        [TraceFloats::Cod4Server, TraceFloats::Cod4Client].map(|floats| {
            let sw = Sweep::new(start, end, mins, maxs, MASK_PLAYERSOLID, floats);
            let mut out = None;
            let tr = m.with_cx(sw, |cx, tr| {
                out = Some(f(cx, floats == TraceFloats::Cod4Client, tr))
            });
            (out.unwrap(), bits(&tr))
        })
    }

    /// A trace's fraction and normal bits, `startsolid`, `walkable`.
    type Bits = (u32, [u32; 3], bool, bool);

    fn bits(t: &ClipTrace) -> Bits {
        let n = t.normal.to_array().map(f32::to_bits);
        (t.fraction.to_bits(), n, t.startsolid, t.walkable)
    }

    fn v(x: f32, y: f32, z: f32) -> Vec3 {
        Vec3::new(x, y, z)
    }

    // The client's bits in the tests below are its port's, read off the
    // instructions (doc 3); each input is one the two models part on.

    #[test]
    fn the_clients_edge_kernel_stores_what_the_servers_keeps() {
        let edge = |start, end, from, along| {
            both(start, end, MINS, MAXS, |cx, client, tr| {
                let sphere = cx.sw.start;
                if client {
                    cx.sweep_edge_client(sphere, from, along, tr)
                } else {
                    cx.sweep_edge(sphere, from, along, tr)
                }
            })
        };
        // struck from outside the cylinder: its fraction and normal
        let [(srv, s), (cl, c)] = edge(
            v(-33.69728, 7.2417984, -49.376637),
            v(30.9794, -58.248, -98.250404),
            v(-25.127277, -7.4672775, -8.450911),
            v(-51.838074, -27.435295, -1.9985809),
        );
        assert_eq!((srv, cl), (EdgeSweep::Struck, EdgeSweep::Struck));
        assert_eq!(
            s,
            (
                0x3d4df0c9,
                [0xbebe9c7a, 0x3f3e6d81, 0xbf0e1788],
                false,
                false
            )
        );
        assert_eq!(
            c,
            (
                0x3d4df0ca,
                [0xbebe9c79, 0x3f3e6d81, 0xbf0e1788],
                false,
                false
            )
        );
        // from inside, solid: the normal off the foot
        let [(srv, s), (cl, c)] = edge(
            v(18.302322, 7.0408936, -58.477543),
            v(83.80708, 12.852058, -62.49416),
            v(0.118349075, 21.553085, 15.26366),
            v(-26.777023, 30.108574, 44.343323),
        );
        assert_eq!((srv, cl), (EdgeSweep::Struck, EdgeSweep::Struck));
        assert_eq!(s, (0, [0xbe1d48fd, 0x3f459cdb, 0xbf1debc9], true, false));
        assert_eq!(c, (0, [0xbe1d4901, 0x3f459cdc, 0xbf1debc8], true, false));
    }

    #[test]
    fn the_clients_corner_kernel_stores_what_the_servers_keeps() {
        let corner = |start, end, at| {
            both(start, end, MINS, MAXS, |cx, client, tr| {
                let sphere = cx.sw.start;
                if client {
                    cx.vertex_client(sphere, at, true, tr);
                } else {
                    cx.vertex4(sphere, at, true, tr);
                }
            })
        };
        // the nearer root: the normal's Newton step
        let [(_, s), (_, c)] = corner(
            v(-33.69728, 7.2417984, -49.376637),
            v(30.9794, -58.248, -98.250404),
            v(-25.127277, -7.4672775, -8.450911),
        );
        assert_eq!(
            s,
            (
                0x3d4e5136,
                [0xbeb3d331, 0x3f41207a, 0xbf0df6c5],
                false,
                true
            )
        );
        assert_eq!(
            c,
            (
                0x3d4e5136,
                [0xbeb3d331, 0x3f41207b, 0xbf0df6c5],
                false,
                true
            )
        );
        // already within reach: the offset over its stored length
        let [(_, s), (_, c)] = corner(
            v(20.977562, -16.623222, -15.676109),
            v(62.531303, -84.10085, -18.213562),
            v(21.78952, -17.048424, 19.119194),
        );
        assert_eq!(s, (0, [0xbf5d5539, 0x3ee7d004, 0x3e5f31ba], true, true));
        assert_eq!(c, (0, [0xbf5d5539, 0x3ee7d003, 0x3e5f31ba], true, true));
    }

    #[test]
    fn the_clients_point_triangle_stores_what_the_servers_keeps() {
        let mesh = IndexedMesh {
            verts: vec![
                v(19.018867, 47.42945, 40.209267),
                v(-9.361618, -27.26174, -41.67109),
                v(-7.8653793, 17.648804, -15.429317),
            ],
            tris: vec![[0, 1, 2]],
            walkable: vec![0; 4],
        };
        let [(_, s), (_, c)] = both(
            v(12.344925, 39.591454, 37.76329),
            v(25.24379, 46.647255, -39.01197),
            Vec3::ZERO,
            Vec3::ZERO,
            |cx, client, tr| {
                if client {
                    cx.point_tri_client(&mesh, 0, tr);
                } else {
                    cx.point_tri4(&mesh, 0, tr);
                }
            },
        );
        assert_eq!(
            s,
            (
                0x3dee9c4d,
                [0xbf4b087d, 0xbe9322dc, 0x3f097b5e],
                false,
                false
            )
        );
        assert_eq!(
            c,
            (
                0x3dee9c4e,
                [0xbf4b087d, 0xbe9322db, 0x3f097b5e],
                false,
                false
            )
        );
    }

    #[test]
    fn the_clients_border_stores_what_the_servers_keeps() {
        let border = |b: CollBorder, start, end| {
            both(start, end, MINS, MAXS, |cx, client, tr| {
                if client {
                    cx.capsule_border_client(&b, tr);
                } else {
                    cx.capsule_border4(&b, tr);
                }
            })
        };
        // the wall: the distance off the line
        let wall = CollBorder {
            dist_eq: [-0.99523133, -0.09754295, 20.774883],
            z_base: 24.912933,
            z_slope: 0.119893074,
            start: -20.785244,
            length: 62.813374,
        };
        let [(_, s), (_, c)] = border(
            wall,
            v(-55.150715, 13.044403, -5.66142),
            v(13.309484, 12.869331, -8.762568),
        );
        assert_eq!(s, (0x3e852890, [0xbf7ec77b, 0xbdc7c499, 0], false, false));
        assert_eq!(c, (0x3e852891, [0xbf7ec77b, 0xbdc7c499, 0], false, false));
        // the top beside the straight part, met by an end sphere
        let top = CollBorder {
            dist_eq: [0.8676906, -0.49710464, 23.876896],
            z_base: -11.224731,
            z_slope: 0.07241905,
            start: -14.763947,
            length: 42.11246,
        };
        let [(_, s), (_, c)] = border(
            top,
            v(41.254692, -24.032406, -22.882381),
            v(-31.916786, 44.488815, 7.1960907),
        );
        assert_eq!(
            s,
            (
                0x3dcc7739,
                [0x3f52c077, 0xbee2410e, 0x3eb6730c],
                false,
                false
            )
        );
        assert_eq!(
            c,
            (
                0x3dcc773b,
                [0x3f52c076, 0xbee2410c, 0x3eb6730c],
                false,
                false
            )
        );
    }

    /// A bound `1 + 0.75 ulp` against a distance of `1 + 1 ulp`: the
    /// server's kept sum culls the node, the client's stored one rounds up
    /// onto the distance and keeps it.
    #[test]
    fn the_clients_cull_box_stores_its_bounds() {
        let culls = |floats| {
            let mut sw = Sweep::new(Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, 0, floats);
            sw.mid = v(f32::from_bits(0x3f80_0001), 0.0, 0.0);
            sw.half_sweep_abs = v(f32::from_bits(0x33c0_0000), 0.0, 0.0);
            sw.cull_by_axes = true;
            let m = map();
            let mut culled = false;
            m.with_cx(sw, |cx, _| {
                culled = cx.cull_box(Vec3::ZERO, v(1.0, 1.0, 1.0))
            });
            culled
        };
        assert!(culls(TraceFloats::Cod4Server));
        assert!(!culls(TraceFloats::Cod4Client));
    }

    /// A cube's position test is a sphere, which 1.7 meets at the
    /// triangle's point nearest `2 v0 - p` (doc 3.1): 10 over the face's
    /// middle is clear on the server and the client alike, 10 over v0
    /// solid.
    #[test]
    fn the_sphere_position_test_reflects_through_v0() {
        let (mins, maxs) = (Vec3::splat(-15.0), Vec3::splat(15.0));
        let solid = |floats, p| {
            map()
                .trace_as(floats, p, p, mins, maxs, MASK_PLAYERSOLID)
                .startsolid
        };
        for floats in [TraceFloats::Cod4Server, TraceFloats::Cod4Client] {
            assert!(!solid(floats, v(-180.0, 50.0, 10.0)));
            // 10 over v0 itself, where the reflection is the point.
            assert!(solid(floats, v(-199.0, -99.0, 10.0)));
        }
    }
}
