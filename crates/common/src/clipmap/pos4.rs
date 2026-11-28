//! The 1.7 client's position test of a capsule in an indexed triangle
//! (`iw3mp.exe` 0x4f1930, cod4-collision.md 3.1): a sphere against the
//! triangle's nearest point, a capsule's axis against its face and edges.
//! The client runs at 53-bit precision, so a kept value is an `f64` here
//! and a stored one goes through `f32` (`st`). The server's test
//! (`cod4_lnxded` 0x81158fd) runs the same tests but keeps more:
//! `capsule_in_tri_server`, its kept values in `f64`, or at the server's
//! 64 bits ([`Kept`]) where doubles part from them (doc 3.1).

// A test written `!(a < b)` keeps the branch a NaN takes.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use std::ops::{Add, Div, Mul, Neg, Sub};

use glam::Vec3;

use crate::x87::F80;

/// A value stored to a float.
fn st(x: f64) -> f32 {
    x as f32
}

/// `a - b` per component, each stored.
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(
        st(f64::from(a.x) - f64::from(b.x)),
        st(f64::from(a.y) - f64::from(b.y)),
        st(f64::from(a.z) - f64::from(b.z)),
    )
}

/// `(x + y) + z` of the products, stored.
fn dot(a: Vec3, b: Vec3) -> f32 {
    st(super::trace::dot(a, b))
}

/// Whether the capsule from `start`, its end spheres `sphere_z` above and
/// below, comes within `radius` of the triangle `tri` (0x4f1930). A
/// capsule with no length takes the sphere arm, any other its axis.
pub(super) fn capsule_in_tri(start: Vec3, radius: f32, sphere_z: f32, tri: [Vec3; 3]) -> bool {
    let r2 = st(f64::from(radius) * f64::from(radius));
    if sphere_z == 0.0 {
        return r2 > point_dist2(start, tri);
    }
    let top = Vec3::new(
        start.x,
        start.y,
        st(f64::from(sphere_z) + f64::from(start.z)),
    );
    let bottom = Vec3::new(
        start.x,
        start.y,
        st(f64::from(start.z) - f64::from(sphere_z)),
    );
    segment_meets_tri(top, bottom, r2, tri)
}

/// [`capsule_in_tri`] as `cod4_lnxded` runs it (0x81158fd): the sphere
/// arm [`point_dist2_server`] against the kept `r^2`, the capsule arm
/// [`segment_meets_tri_server`], at the server's 64 bits ([`F80`]) on a
/// triangle with two equal corners, where doubles answer otherwise, and in
/// doubles on any other, where the two agree (doc 3.1).
pub(super) fn capsule_in_tri_server(
    start: Vec3,
    radius: f32,
    sphere_z: f32,
    tri: [Vec3; 3],
) -> bool {
    let r2 = f64::from(radius) * f64::from(radius);
    if sphere_z == 0.0 {
        return r2 > point_dist2_server(start, tri);
    }
    let [v0, v1, v2] = tri;
    if v0 == v1 || v1 == v2 || v0 == v2 {
        segment_meets_tri_server::<F80>(start, sphere_z, st(r2), tri)
    } else {
        segment_meets_tri_server::<f64>(start, sphere_z, st(r2), tri)
    }
}

/// The server's sphere arm (0x81156c1..0x81158c7): [`point_dist2`] with
/// `v2.x - v0.x` and `v2.z - v0.z` kept in `b` and `c`, `a` and `c` off
/// stored partial sums, `p - v0`, the region values, the point and the
/// distance kept, and the offset's y and z stored.
fn point_dist2_server(p: Vec3, [v0, v1, v2]: [Vec3; 3]) -> f64 {
    let k = f64::from;
    let (e1, e2) = (sub(v1, v0), sub(v2, v0));
    let [ex, ey, ez] = e1.to_array().map(k);
    let (e2x, e2z) = (k(v2.x) - k(v0.x), k(v2.z) - k(v0.z));
    let a = k(st(ez * ez + k(st(ex * ex + ey * ey))));
    let b = (ex * e2x + ey * k(e2.y)) + ez * e2z;
    let c = k(st(e2z * e2z + k(st(e2x * e2x + k(e2.y) * k(e2.y)))));
    let dp = p.as_dvec3() - v0.as_dvec3();
    let d = (ex * dp.x + ey * dp.y) + ez * dp.z;
    let e = (dp.x * k(e2.x) + dp.y * k(e2.y)) + dp.z * k(e2.z);
    let (s, t) = nearest_server([a, b, c, d, e]);
    let x = ((k(v0.x) + ex * s) + k(e2.x) * t) - k(p.x);
    let y = k(st(((ey * s + k(v0.y)) + k(e2.y) * t) - k(p.y)));
    let z = k(st(((s * ez + k(v0.z)) + t * k(e2.z)) - k(p.z)));
    (x * x + y * y) + z * z
}

/// The server's region search (0x81157d3..0x8116181): [`nearest`]'s, each
/// value kept. Returns the weights of `e1` and `e2`.
fn nearest_server([a, b, c, d, e]: [f64; 5]) -> (f64, f64) {
    let det = a * c - b * b;
    let s = b * e - c * d;
    let t = b * d - a * e;
    let edge1 = || {
        if d >= 0.0 {
            (0.0, 0.0)
        } else if -d >= a {
            (1.0, 0.0)
        } else {
            (-d / a, 0.0)
        }
    };
    let edge2 = || {
        if e >= 0.0 {
            (0.0, 0.0)
        } else if -e >= c {
            (0.0, 1.0)
        } else {
            (0.0, -e / c)
        }
    };
    let far = || {
        let num = (e + (c - b)) - d;
        if 0.0 > num {
            return (0.0, 1.0);
        }
        let den = (b * -2.0 + a) + c;
        if num >= den {
            return (1.0, 0.0);
        }
        let s = num / den;
        (s, 1.0 - s)
    };
    if det >= s + t {
        if 0.0 > s {
            if !(0.0 > t) {
                edge2()
            } else if 0.0 > d {
                edge1()
            } else {
                edge2()
            }
        } else if 0.0 > t {
            edge1()
        } else {
            let inv = 1.0 / det;
            (s * inv, t * inv)
        }
    } else if 0.0 > s {
        let k0 = c + e;
        if k0 > 0.0 {
            edge2()
        } else if k0 > b + d {
            far()
        } else {
            (0.0, 1.0)
        }
    } else if !(0.0 > t) {
        far()
    } else {
        let k0 = a + d;
        if k0 > 0.0 {
            edge1()
        } else if k0 > b + e {
            far()
        } else {
            (1.0, 0.0)
        }
    }
}

/// The squared distance from `p` to the point 0x4f0b70 returns (0x4f0f90),
/// each offset stored.
fn point_dist2(p: Vec3, [v0, v1, v2]: [Vec3; 3]) -> f32 {
    let d = sub(nearest(p, v0, sub(v1, v0), sub(v2, v0)), p);
    dot(d, d)
}

/// 0x4f0b70: the triangle `v0`, `v0 + e1`, `v0 + e2`'s point nearest
/// `2 v0 - p`, not `p`: it takes `p - v0` where the regions it then picks
/// need `v0 - p` (cod4-collision.md 3.1). Each product sum is stored; the
/// region tests' sums are kept.
fn nearest(p: Vec3, v0: Vec3, e1: Vec3, e2: Vec3) -> Vec3 {
    let (a, b, c) = (dot(e1, e1), dot(e1, e2), dot(e2, e2));
    let dp = sub(p, v0);
    let (d, e) = (dot(dp, e1), dot(dp, e2));
    let [a, b, c, d, e] = [a, b, c, d, e].map(f64::from);
    let det = f64::from(st(a * c - b * b));
    let s = f64::from(st(e * b - d * c));
    let t = f64::from(st(d * b - e * a));
    // `-x` stored, then against `limit`: the fraction it gives, or 1.
    let ratio = |x: f64, limit: f64| {
        let n = f64::from(st(-x));
        if !(n >= limit) { st(n / limit) } else { 1.0 }
    };
    // Along e1 with no e2 (0x4f0ddf), along e2 with no e1 (0x4f0cf6).
    let edge1 = || {
        if 0.0 <= d {
            (0.0, 0.0)
        } else {
            (ratio(d, a), 0.0)
        }
    };
    let edge2 = || {
        if 0.0 <= e {
            (0.0, 0.0)
        } else {
            (0.0, ratio(e, c))
        }
    };
    // Across the far edge (0x4f0e3e).
    let far = || {
        let num = f64::from(st((e + (c - b)) - d));
        if num < 0.0 {
            return (0.0, 1.0);
        }
        let den = f64::from(st(c + (a - (b + b))));
        if den <= num {
            return (1.0, 0.0);
        }
        let s = st(num / den);
        (s, st(1.0 - f64::from(s)))
    };
    let (s, t) = if det >= s + t {
        if s < 0.0 {
            if !(t < 0.0) {
                edge2()
            } else if 0.0 > d {
                edge1()
            } else if e < 0.0 {
                edge2()
            } else {
                (0.0, 0.0)
            }
        } else if t < 0.0 {
            edge1()
        } else {
            let inv = f64::from(st(1.0 / det));
            (st(s * inv), st(inv * t))
        }
    } else if s < 0.0 {
        let k0 = e + c;
        if 0.0 <= k0 {
            edge2()
        } else if d + b < k0 {
            far()
        } else {
            (0.0, 1.0)
        }
    } else if !(t < 0.0) {
        far()
    } else {
        let k0 = d + a;
        if 0.0 <= k0 {
            edge1()
        } else if e + b < k0 {
            far()
        } else {
            (1.0, 0.0)
        }
    };
    let (s, t) = (f64::from(s), f64::from(t));
    Vec3::from(std::array::from_fn::<f32, 3, _>(|k| {
        st((f64::from(e1[k]) * s + f64::from(v0[k])) + f64::from(e2[k]) * t)
    }))
}

/// The triangle's set-up 0x4f1400 passes 0x4f0ec0: the edges from `v0`,
/// their dots, and `e22 e11 - e12^2`, kept.
struct Face {
    v0: Vec3,
    e1: Vec3,
    e2: Vec3,
    e11: f64,
    e12: f64,
    e22: f64,
    det: f64,
}

impl Face {
    /// 0x4f0ec0: whether `q`'s foot on the face lies inside the triangle,
    /// edges included.
    fn holds(&self, q: Vec3) -> bool {
        let dq = sub(self.v0, q);
        let (d1, d2) = (f64::from(dot(self.e1, dq)), f64::from(dot(self.e2, dq)));
        let s = d2 * self.e12 - d1 * self.e22;
        if s < 0.0 {
            return false;
        }
        let t = self.e12 * d1 - d2 * self.e11;
        0.0 <= t && s + t <= self.det
    }
}

/// 0x4f1400: whether the segment `top`..`bottom` comes within
/// `sqrt(r2)` of the triangle: through the face, at an end near the face
/// over it, or at an edge.
fn segment_meets_tri(top: Vec3, bottom: Vec3, r2: f32, [v0, v1, v2]: [Vec3; 3]) -> bool {
    let (e1, e2) = (sub(v1, v0), sub(v2, v0));
    let [ex, ey, ez] = e1.to_array().map(f64::from);
    let [fx, fy, fz] = e2.to_array().map(f64::from);
    let n = Vec3::new(
        st(fz * ey - fy * ez),
        st(fx * ez - fz * ex),
        st(fy * ex - fx * ey),
    );
    let plane = f64::from(dot(v0, n));
    let d_top = f64::from(dot(top, n)) - plane;
    let d_bottom = f64::from(dot(bottom, n)) - plane;
    let (e11, e12, e22) = (dot(e1, e1), dot(e1, e2), dot(e2, e2));
    let [e11, e12, e22] = [e11, e12, e22].map(f64::from);
    let face = Face {
        v0,
        e1,
        e2,
        e11,
        e12,
        e22,
        det: e22 * e11 - e12 * e12,
    };
    let crosses = d_bottom * d_top < 0.0;
    if crosses {
        let f = f64::from(st(d_top / (d_top - d_bottom)));
        let q = Vec3::from(std::array::from_fn::<f32, 3, _>(|k| {
            let (a, b) = (f64::from(top[k]), f64::from(bottom[k]));
            st((b - a) * f + a)
        }));
        if face.holds(q) {
            return true;
        }
    }
    let reach = f64::from(dot(n, n)) * f64::from(r2);
    let top_near = d_top * d_top < reach;
    let bottom_near = d_bottom * d_bottom < reach;
    if !crosses && !top_near && !bottom_near {
        return false;
    }
    if (top_near && face.holds(top)) || (bottom_near && face.holds(bottom)) {
        return true;
    }
    let axis = sub(bottom, top);
    [(v0, e1), (v0, e2), (v1, sub(v2, v1))]
        .into_iter()
        .any(|(from, along)| r2 > segment_dist2(top, axis, from, along))
}

/// A value on the x87 stack as a port keeps it: an `f64` at the client's
/// 53 bits, an [`F80`] at the server's 64.
trait Kept:
    Copy
    + PartialOrd
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + Neg<Output = Self>
{
    /// A float or a double constant, exactly.
    fn of(x: f64) -> Self;
    /// `fstps`.
    fn st(self) -> f32;
    /// `fstpl` and its reload.
    fn dbl(self) -> Self;
}

impl Kept for f64 {
    fn of(x: f64) -> f64 {
        x
    }
    fn st(self) -> f32 {
        self as f32
    }
    fn dbl(self) -> f64 {
        self
    }
}

impl Kept for F80 {
    fn of(x: f64) -> F80 {
        F80::from_f64(x)
    }
    fn st(self) -> f32 {
        self.to_f32()
    }
    fn dbl(self) -> F80 {
        F80::from_f64(self.to_f64())
    }
}

fn kf<K: Kept>(x: f32) -> K {
    K::of(f64::from(x))
}

/// `(a.x b.x + a.y b.y) + a.z b.z`, kept.
fn dot_k<K: Kept>(a: [K; 3], b: [K; 3]) -> K {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn vk<K: Kept>(v: Vec3) -> [K; 3] {
    v.to_array().map(kf)
}

/// The server's set-up for its inside tests: the stored edges and their
/// dots, each a stored double (0x8115b28..0x8115bb0).
struct ServerFace<K> {
    e1: [K; 3],
    e2: [K; 3],
    e11: K,
    e12: K,
    e22: K,
    det: K,
}

impl<K: Kept> ServerFace<K> {
    /// Whether the point `v0 - r` lies inside the triangle, `d1` its
    /// offset `r`'s dot with `e1` (the bottom end's partial sums are
    /// stored, the others kept).
    fn holds(&self, r: [K; 3], d1: K) -> bool {
        let d2 = (r[0] * self.e2[0] + r[1] * self.e2[1]) + r[2] * self.e2[2];
        let s = self.e12 * d2 - self.e22 * d1;
        if K::of(0.0) > s {
            return false;
        }
        let t = self.e12 * d1 - self.e11 * d2;
        if !(t >= K::of(0.0)) {
            return false;
        }
        self.det >= s + t
    }

    /// `r`'s dot with `e1`, kept.
    fn d1(&self, r: [K; 3]) -> K {
        dot_k(self.e1, r)
    }
}

/// The server's capsule arm (`cod4_lnxded` 0x8115919..0x8115e01): the
/// client's tests in its order, but the top's z, `v1.x - v0.x`, `v2.z -
/// v0.z`, the normal's x, the plane, both ends' distances, the crossing's
/// point and the inside tests' dots kept, and the edges' dots stored as
/// doubles. So a triangle with two equal corners keeps a normal off zero
/// (doc 3.1).
fn segment_meets_tri_server<K: Kept>(
    start: Vec3,
    sphere_z: f32,
    r2: f32,
    [v0, v1, v2]: [Vec3; 3],
) -> bool {
    let k = kf::<K>;
    let subk = |a: Vec3, b: Vec3| {
        Vec3::from(std::array::from_fn::<f32, 3, _>(|i| {
            (k(a[i]) - k(b[i])).st()
        }))
    };
    let top_z = k(sphere_z) + k(start.z);
    let top = Vec3::new(start.x, start.y, top_z.st());
    let bottom = Vec3::new(start.x, start.y, (k(start.z) - k(sphere_z)).st());
    let (e1, e2) = (subk(v1, v0), subk(v2, v0));
    let e1x = k(v1.x) - k(v0.x);
    let e2z = k(v2.z) - k(v0.z);
    let nx = e2z * k(e1.y) - k(e1.z) * k(e2.y);
    let ny = k((k(e1.z) * k(e2.x) - k(e2.z) * e1x).st());
    let nz = k((e1x * k(e2.y) - k(e1.y) * k(e2.x)).st());
    let plane = (k(v0.x) * nx + ny * k(v0.y)) + k(v0.z) * nz;
    let xy = k(start.x) * nx + ny * k(start.y);
    let d_top = (top_z * nz + xy) - plane;
    let d_bottom = (xy + k(bottom.z) * nz) - plane;
    let dot = |a: Vec3, b: Vec3| dot_k(vk::<K>(a), vk(b)).dbl();
    let zero = K::of(0.0);
    let crosses = zero > d_top * d_bottom;
    let (e11, e12, e22) = (dot(e1, e1), dot(e2, e1), dot(e2, e2));
    // The crossing's set-up stores `e11 e22` before taking `e12^2` off it
    // (0x8115f36); the near ends' keeps it (0x8115b9a..0x8115bb0).
    let det = if crosses {
        (e11 * e22).dbl() - e12 * e12
    } else {
        e11 * e22 - e12 * e12
    };
    let face = ServerFace {
        e1: vk(e1),
        e2: vk(e2),
        e11,
        e12,
        e22,
        det: det.dbl(),
    };
    // `v0 - p` per component, kept.
    let off = |p: [K; 3]| [k(v0.x) - p[0], k(v0.y) - p[1], k(v0.z) - p[2]];
    if crosses {
        let f = k((d_top / (d_top - d_bottom)).st());
        let along = |a: f32, b: f32| (k(b) - k(a)) * f + k(a);
        let q = [
            along(top.x, bottom.x),
            along(top.y, bottom.y),
            along(top.z, bottom.z),
        ];
        let r = off(q);
        if face.holds(r, face.d1(r)) {
            return true;
        }
    }
    let reach = ((nx * nx + ny * ny) + nz * nz) * k(r2);
    let top_near = reach > d_top * d_top;
    let bottom_near = reach > d_bottom * d_bottom;
    if !crosses && !top_near && !bottom_near {
        return false;
    }
    if top_near {
        let r = off(vk(top));
        if face.holds(r, face.d1(r)) {
            return true;
        }
    }
    if bottom_near {
        let r = off(vk(bottom));
        let part = |e: f32, r: K| k((k(e) * r).st());
        let xy = k((part(e1.x, r[0]) + part(e1.y, r[1])).st());
        if face.holds(r, xy + part(e1.z, r[2])) {
            return true;
        }
    }
    let axis = subk(bottom, top);
    [(v0, e1), (v0, e2), (v1, subk(v2, v1))]
        .into_iter()
        .any(|(from, along)| r2 > segment_dist2_server::<K>(top, axis, from, along))
}

/// 0x4f10e0: the squared distance between the segments `b0 + s d0` and
/// `b1 + t d1`, `s` and `t` in 0..1, as the region it picks evaluates it.
/// Its dots are stored; the determinant, the numerators and the sums are
/// kept.
fn segment_dist2(b0: Vec3, d0: Vec3, b1: Vec3, d1: Vec3) -> f32 {
    let diff = sub(b0, b1);
    let [a, b, c] = [dot(d0, d0), dot(d0, d1), dot(d1, d1)].map(f64::from);
    let [d, e, f] = [dot(d0, diff), dot(d1, diff), dot(diff, diff)].map(f64::from);
    region_dist2([a, b, c, d, e, f])
}

/// The server's 0x8114c40: [`segment_dist2`] with `b0 - b1` and its dots
/// kept, the others stored as doubles.
fn segment_dist2_server<K: Kept>(b0: Vec3, d0: Vec3, b1: Vec3, d1: Vec3) -> f32 {
    let diff = [0, 1, 2].map(|i| kf::<K>(b0[i]) - kf(b1[i]));
    let dot = |a: Vec3, b: Vec3| dot_k(vk::<K>(a), vk(b)).dbl();
    let f = dot_k(diff, diff);
    region_dist2([
        dot(d0, d0),
        dot(d0, d1),
        dot(d1, d1),
        dot_k(vk(d0), diff),
        dot_k(vk(d1), diff),
        f,
    ])
}

/// The segment distance's regions off its six dots (0x4f11c9..0x4f130e).
fn region_dist2<K: Kept>([a, b, c, d, e, f]: [K; 6]) -> f32 {
    let zero = K::of(0.0);
    let det = c * a - b * b;
    let s = e * b - d * c;
    // t = 0, s free (0x4f12aa).
    let along0 = || {
        if zero <= d {
            f
        } else if !(-d >= a) {
            let s = -(d / a);
            ((a * s) + (d + d)) * s + f
        } else {
            (a + (d + d)) + f
        }
    };
    // t = 1, s free (0x4f1377).
    let along1 = || {
        if b <= d {
            f + (c - (e + e))
        } else if !(b - d >= a) {
            let s = (b - d) / a;
            f + ((c + s * ((a * s + (d - b)) + (d - b))) - (e + e))
        } else {
            (((a + c) + ((d - e) - b)) + ((d - e) - b)) + f
        }
    };
    let dist = if zero >= s {
        // s = 0, t free.
        if zero >= e {
            along0()
        } else if e >= c {
            along1()
        } else {
            let t = e / c;
            f + (c * t - (e + e)) * t
        }
    } else if s >= det {
        // s = 1, t free.
        let k = e + b;
        if zero >= k {
            along0()
        } else if k >= c {
            along1()
        } else {
            let t = k / c;
            ((a + (c * t - (k + k)) * t) + (d + d)) + f
        }
    } else {
        let t = e * a - d * b;
        if zero >= t {
            along0()
        } else if t >= det {
            along1()
        } else {
            let inv = K::of(1.0) / det;
            let (s, t) = (inv * s, inv * t);
            let m = d - b * t;
            f + (s * ((a * s) + (m + m)) + t * ((c * t) - (e + e)))
        }
    };
    dist.st()
}

#[cfg(test)]
mod tests;
