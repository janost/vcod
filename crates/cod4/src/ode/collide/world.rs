//! A capsule geom (class 14) against the clip map, IW's colliders in
//! iw3mp.exe 1.7: the world collider's capsule arm (0x5a8721) and walk
//! (0x5a8110), a brush (0x59ea10) and a partition's triangles (0x59ed10);
//! cod4-player-anims.md 10.6.

use glam::Vec3;

use super::ContactGeom;
use super::capsule::{self, Local, Seg, Tri};
use crate::collision::{BrushFaces, ClipMap, Piece};
use crate::ode::math::{V3, dot, neg, w};

/// A capsule geom as the world collider's context holds it: position (+0x38), its axis's rotation
/// column (named at +4, from +0x44), radius (+0x8c) and half length (+0x94).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capsule {
    pub centre: V3,
    pub axis: V3,
    pub radius: f32,
    pub half_len: f32,
}

impl Capsule {
    fn seg(&self) -> Seg {
        Seg::new(self.centre, self.axis, self.radius, self.half_len)
    }

    /// 0x5a8721..0x5a87d6 and 0x5a8370: the box the walk takes, a cube of
    /// the larger of `r` and `2 r + h` (the double 2.0 at 0x70ae50) grown
    /// by 1 round the centre.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let (r, h) = (self.radius, self.half_len);
        let e = (w(r) * 2.0 + w(h)) as f32;
        let ext = if ((w(r) - w(e)) as f32) < 0.0 { e } else { r };
        let e1 = w(ext) + 1.0;
        let c = self.centre;
        (
            Vec3::from(c.map(|x| (w(x) - e1) as f32)),
            Vec3::from(c.map(|x| (e1 + w(x)) as f32)),
        )
    }
}

/// 0x59e940: the lesser of the segment's ends' heights over the plane
/// less the radius (`n . e - d - r`); `-FLT_MAX` when the centre lies
/// behind it.
fn plane_depth((n, d): ([f32; 3], f32), s: &Seg) -> f32 {
    let sc = (w(dot(s.c, n)) - w(d)) as f32;
    if sc < 0.0 {
        return -f32::MAX;
    }
    let e = |p: V3| ((w(dot(p, n)) - w(d)) - w(s.r)) as f32;
    let (e0, e1) = (e(s.p0), e(s.p1));
    if ((w(e1) - w(e0)) as f32) < 0.0 {
        e1
    } else {
        e0
    }
}

/// 0x59e790: the segment crosses the plane, or its nearer end lies
/// within the radius of it.
fn touches((n, d): ([f32; 3], f32), s: &Seg) -> bool {
    let a0 = (w(dot(s.p0, n)) - w(d)) as f32;
    let a1 = (w(dot(s.p1, n)) - w(d)) as f32;
    if w(a1) * w(a0) < 0.0 {
        return true;
    }
    let m = if ((w(a1.abs()) - w(a0.abs())) as f32) < 0.0 {
        a1.abs()
    } else {
        a0.abs()
    };
    s.r > m
}

/// The most corners 0x59ea10 lets 0x5998e0 build (the 0x100 it pushes).
const MAX_WINDING: usize = 0x100;

/// 0x59ea10 (cod4-player-anims.md 10.6): the deepest face with edges whose plane the centre lies in
/// front of (0x59e940, 0x59e790, winding 0x5998e0), as a triangle or a fan. Retail's slip: the
/// fan's last end starts at `w[n-3]`, not `w0` (0x59ecbc: `eax` is `&w[n-3]`).
pub fn brush(out: &mut Vec<ContactGeom>, max: usize, s: &Seg, f: &BrushFaces) {
    let mut locals: Vec<Local> = Vec::new();
    let mut best = -f32::MAX;
    let mut r = None;
    for (i, &p) in f.planes.iter().enumerate() {
        let d = plane_depth(p, s);
        if d >= 0.0 {
            return;
        }
        if !f.adjacent[i].is_empty() && best < d {
            best = d;
            r = Some(i);
        }
    }
    let Some(r) = r else { return };
    let plane = f.planes[r];
    if !touches(plane, s) {
        return;
    }
    let wv = f.winding(r, MAX_WINDING);
    let n = wv.len();
    if n == 0 {
        return;
    }
    let surf = f.surface[r];
    let tri = |locals: &mut Vec<Local>, kind, v: [V3; 3]| {
        capsule::triangle(kind, locals, s, plane, v, surf);
    };
    if n == 3 {
        tri(&mut locals, Tri::All, [wv[0], wv[2], wv[1]]);
    } else {
        tri(&mut locals, Tri::End, [wv[0], wv[2], wv[1]]);
        for k in 3..n - 1 {
            tri(&mut locals, Tri::Mid, [wv[0], wv[k], wv[k - 1]]);
        }
        tri(&mut locals, Tri::End, [wv[n - 3], wv[n - 1], wv[n - 2]]);
    }
    capsule::process(&locals, out, max);
}

/// 0x59ed10: each triangle that 0x596c70 passes against a sphere of `cull` round the centre and
/// whose plane the capsule touches (0x59e790) goes to 0x59dd90 as `(t0, t2, t1)`, their contacts
/// through one 0x59c710. Nothing when `out` is full.
pub fn tris(
    out: &mut Vec<ContactGeom>,
    max: usize,
    s: &Seg,
    cull: f32,
    tris: &[[Vec3; 3]],
    surface: u32,
) {
    if out.len() >= max {
        return;
    }
    let mut locals: Vec<Local> = Vec::new();
    for t in tris {
        let t = t.map(|v| v.to_array());
        let Some(plane) = super::cull::tri(&t, s.c, cull) else {
            continue;
        };
        if touches(plane, s) {
            capsule::triangle(Tri::All, &mut locals, s, plane, [t[0], t[2], t[1]], surface);
        }
    }
    capsule::process(&locals, out, max);
}

/// The world a capsule meets: what 0x5a8110 walks.
pub trait Pieces {
    /// [`ClipMap::world_pieces`].
    fn pieces(&self, centre: Vec3, lo: Vec3, hi: Vec3, mask: u32) -> Vec<Piece>;
    /// [`ClipMap::brush_faces`].
    fn brush(&self, b: usize) -> BrushFaces;
}

impl Pieces for ClipMap {
    fn pieces(&self, centre: Vec3, lo: Vec3, hi: Vec3, mask: u32) -> Vec<Piece> {
        self.world_pieces(centre, lo, hi, mask)
    }

    fn brush(&self, b: usize) -> BrushFaces {
        self.brush_faces(b)
    }
}

/// 0x5a8110 for a geom at `centre`: the world pieces round `bounds` under `mask` (0x5a882c), a
/// brush only while there is room (0x5a79b0). Each normal is turned round (0x5a9651), so it points
/// out of the world.
pub(crate) fn walk(
    world: &dyn Pieces,
    centre: V3,
    (lo, hi): (Vec3, Vec3),
    mask: u32,
    max: usize,
    mut brush: impl FnMut(&mut Vec<ContactGeom>, &BrushFaces),
    mut tris: impl FnMut(&mut Vec<ContactGeom>, &[[Vec3; 3]], u32),
) -> Vec<ContactGeom> {
    let mut out = Vec::new();
    for piece in world.pieces(Vec3::from(centre), lo, hi, mask) {
        match piece {
            Piece::Brush(b) => {
                if out.len() < max {
                    brush(&mut out, &world.brush(b));
                }
            }
            Piece::Tris { tris: t, surface } => tris(&mut out, &t, surface),
        }
    }
    for c in &mut out {
        c.normal = neg(c.normal);
    }
    out
}

/// `dCollide(o1 = the capsule's geom, o2 = the world)` (0x5a95a0) for the near callback (0x5a5f20).
pub fn collide_world(world: &dyn Pieces, cap: &Capsule, mask: u32, max: usize) -> Vec<ContactGeom> {
    let s = cap.seg();
    let (lo, hi) = cap.bounds();
    let cull = super::cull::radius(lo, hi, cap.centre);
    walk(
        world,
        cap.centre,
        (lo, hi),
        mask,
        max,
        |out, f| brush(out, max, &s, f),
        |out, t, surface| tris(out, max, &s, cull, t, surface),
    )
}
