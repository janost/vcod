//! iw3mp.exe 1.7's cull of a partition triangle against a sphere round
//! the geom (0x596c70), which the brush, cylinder and capsule triangle
//! colliders run before each triangle, and its radius (0x5a88cf);
//! cod4-gsc.md 3.6.11.

// Each negated compare sends a NaN the way the x87 flags do.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use glam::Vec3;

use crate::ode::math::{V3, cross, dot, sub};
use crate::ode::phys::normalize;

#[inline]
fn w(x: f32) -> f64 {
    x as f64
}

/// `p` unless `p - q` stored is under 0 (or NaN), then `q`: the larger,
/// as 0x596c70 picks it.
fn larger(p: f32, q: f32) -> f32 {
    let d = (w(p) - w(q)) as f32;
    if !(d >= 0.0) { q } else { p }
}

/// The cull's radius (the context's +0x30), 0x5616f0 then 0x401050 at
/// 0x5a88cf: the length of the walk's box `lo..hi` from `c`, each axis's
/// larger reach `|hi - c|` or `|lo - c|`, the square and root stored.
pub fn radius(lo: Vec3, hi: Vec3, c: V3) -> f32 {
    let m: V3 = std::array::from_fn(|k| {
        let a = ((w(hi[k]) - w(c[k])) as f32).abs();
        let b = ((w(lo[k]) - w(c[k])) as f32).abs();
        if !(a >= b) { b } else { a }
    });
    let l2 = dot(m, m);
    w(l2).sqrt() as f32
}

/// 0x596c70: the plane of the triangle `t` and whether a sphere of `r`
/// round `c` can meet it; `None` when the triangle's bounds lie `r` or
/// more off `c` along an axis, its plane `r` or more from `c`, or `c` `r`
/// or more outside one of its edges. The plane is `(t0 - t1) x (t2 - t0)`
/// normalized (0x4076d0) and its distance at `t0` (0x5a18c0); the
/// operands' order sets the sign of a zero part.
pub fn tri(t: &[V3; 3], c: V3, r: f32) -> Option<(V3, f32)> {
    let d = sub(t[0], t[1]);
    let lo: V3 = std::array::from_fn(|k| {
        let m = if !(d[k] >= 0.0) { t[0][k] } else { t[1][k] };
        if !(((w(t[2][k]) - w(m)) as f32) >= 0.0) {
            t[2][k]
        } else {
            m
        }
    });
    let hi: V3 = std::array::from_fn(|k| {
        let m = if !(d[k] >= 0.0) { t[1][k] } else { t[0][k] };
        larger(m, t[2][k])
    });
    let below = sub(lo, c);
    let above = sub(c, hi);
    let out_above = larger(larger(above[0], above[1]), above[2]);
    let out_below = larger(larger(below[0], below[1]), below[2]);
    if r <= larger(out_below, out_above) {
        return None;
    }
    let e1 = sub(t[2], t[0]);
    let (n, _) = normalize(cross(d, e1));
    let v = sub(c, t[0]);
    let dist = dot(v, n).abs();
    if r <= dist {
        return None;
    }
    // Each edge's in-plane normal `n x e`, `c` at least `r` behind it
    // culls: `t0 - t1` and `t2 - t0` from `t0`, `t1 - t2` from `t1`.
    let v1 = sub(c, t[1]);
    for (e, v) in [(d, v), (e1, v), (sub(t[1], t[2]), v1)] {
        let (m, _) = normalize(cross(n, e));
        let s = dot(m, v);
        if -r >= s {
            return None;
        }
    }
    Some((n, dot(t[0], n)))
}
