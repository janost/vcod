//! `G_PlayerTurretPositionAndBlend`'s origin as `cod4_lnxded` 1.7 computes
//! it (0x80b7c59..0x80b855e), every kept value on the x87 stack at 64 bits
//! ([`F80`]) and every store rounded where 1.7 stores (cod4-gsc.md 9.2.2).

use std::sync::Arc;

use glam::Vec3;
use vcod_cod4::skel::{AnimMat, PosedLocal, SkelModel, angles_to_quat, calc_posed};
use vcod_common::animtree::PlayerAnims;
use vcod_common::playerpose::Cod4Arith;
use vcod_common::turretpose::TurretRow;
use vcod_common::x87::F80;
use vcod_common::xanim::XAnim;

fn f(x: f32) -> F80 {
    F80::from_f32(x)
}

/// `M_PI / 180`, the double 1.7's angle helpers multiply by (0x820a288).
const RAD_PER_DEG: f64 = std::f64::consts::PI / 180.0;

/// `tag_weapon` in the gun's model space (`G_DObjGetLocalTagMatrix` 0x80ca7dc): the base locals
/// with `turret_controller` (0x80b742c) setting `tag_aim`, `tag_aim_animated` and `tag_flash`.
/// `angles2` is the barrel as the frame before left it. `None` without one of the four tags.
pub(super) fn tag_weapon(skel: &SkelModel, names: &[String], angles2: [f32; 3]) -> Option<AnimMat> {
    let bone = |n: &str| names.iter().position(|b| b.eq_ignore_ascii_case(n));
    let aim = [angles2[0], angles2[1], 0.0];
    let controls = [
        (bone("tag_aim")?, aim),
        (bone("tag_aim_animated")?, aim),
        (bone("tag_flash")?, [angles2[2], 0.0, 0.0]),
    ];
    let weapon = bone("tag_weapon")?;
    let mut parents = vec![-1i32; skel.roots];
    parents.extend(skel.parents.iter().map(|&p| p as i32));
    let mut binds = vec![[0.0f32; 3]; skel.roots];
    binds.extend(skel.trans.iter().copied());
    let locals: Vec<PosedLocal> = skel
        .base_locals()
        .iter()
        .enumerate()
        .map(|(b, m)| match controls.iter().find(|(c, _)| *c == b) {
            Some((_, angles)) => PosedLocal {
                quat: angles_to_quat(*angles),
                trans: [0.0; 3],
                control: true,
            },
            None => PosedLocal {
                quat: m.quat,
                trans: m.trans,
                control: false,
            },
        })
        .collect();
    calc_posed(&parents, &locals, &binds, Cod4Arith::Server)
        .get(weapon)
        .copied()
}

/// The yaw of a bone matrix's first axis (0x80b7cda): `y y` and `z w` stored, the rest kept; 0 when
/// the axis has no flat part.
fn tag_yaw(m: &AnimMat) -> f32 {
    let [x, y, z, w] = m.quat.map(f);
    let s = f(m.trans_weight);
    let (xs, ys, zs) = (x * s, y * s, z * s);
    let yy = (y * ys).to_f32();
    let zz = z * zs;
    let xy = xs * y;
    let zw = (w * zs).to_f32();
    let ax = (f(1.0) - (f(yy) + zz)).to_f32();
    let ay = (f(zw) + xy).to_f32();
    if ay == 0.0 && ax == 0.0 {
        return 0.0;
    }
    let a = f64::from(ay).atan2(f64::from(ax));
    (F80::from_f64(a) * f(180.0) / F80::from_f64(std::f64::consts::PI)).to_f32()
}

/// `AnglesToAxis` (0x818e910): each angle's radians stored, glibc's
/// `sinf` and `cosf`, the second and third axes' products kept.
pub(super) fn angles_to_axis(angles: [f32; 3]) -> [Vec3; 3] {
    let trig = |deg: f32| {
        let r = (F80::from_f64(RAD_PER_DEG) * f(deg)).to_f32();
        (f(vcod_common::libm::sinf(r)), f(vcod_common::libm::cosf(r)))
    };
    let (sy, cy) = trig(angles[1]);
    let (sp, cp) = trig(angles[0]);
    let (sr, cr) = trig(angles[2]);
    let srsp = sp * sr;
    let crsp = sp * cr;
    [
        Vec3::new((cy * cp).to_f32(), (sy * cp).to_f32(), -sp.to_f32()),
        Vec3::new(
            (cy * srsp - sy * cr).to_f32(),
            (srsp * sy + cy * cr).to_f32(),
            (cp * sr).to_f32(),
        ),
        Vec3::new(
            (cy * crsp + sy * sr).to_f32(),
            (crsp * sy - sr * cy).to_f32(),
            (cr * cp).to_f32(),
        ),
    ]
}

/// The turret group's rows' root translations at time 0
/// ([`vcod_cod4::gunner_place::turret_rows`]), engine child order.
pub(super) fn turret_rows(
    anims: &PlayerAnims,
    clip: impl FnMut(&str) -> Option<Arc<XAnim>>,
    legs_anim: i32,
) -> Option<Vec<Vec<Vec3>>> {
    let rows = vcod_cod4::gunner_place::turret_rows(anims, clip, legs_anim)?;
    Some(
        rows.into_iter()
            .map(|r| r.into_iter().map(|l| l.trans).collect())
            .collect(),
    )
}

/// One row's column pick (0x80b7e9a..0x80b7eef): `n / 2 + yaw / inc`
/// kept, 0 below 0, `n - 1` at or past it; the column the stored float
/// truncates to and the kept rest, stored.
fn column(n: usize, yaw: f32, inc: f32) -> (usize, f32) {
    let x = f(0.5) * F80::from_f64(n as f64) + f(yaw) / f(inc);
    if f(0.0) > x {
        return (0, 0.0);
    }
    let last = F80::from_f64((n - 1) as f64);
    let x = if x >= last { last } else { x };
    let i = x.to_f32() as usize;
    (i, (x - F80::from_f64(i as f64)).to_f32())
}

/// A row's two columns blended by `frac` (0x80b8275..0x80b82ab): `a + (b -
/// a) frac` kept, stored.
fn blend(a: Vec3, b: Vec3, frac: f32) -> Vec3 {
    let c = |a: f32, b: f32| (f(a) + (f(b) - f(a)) * f(frac)).to_f32();
    Vec3::new(c(a.x, b.x), c(a.y, b.y), c(a.z, b.z))
}

/// The weights the search leaves on the group: each weighted row's
/// engine index and weight with its columns' `(index, weight)`.
pub(super) type Weights = Vec<(usize, f32, Vec<(usize, f32)>)>;

/// The row search (0x80b7f9f): the first row whose blended root height reaches `target`, weighted
/// against the row before by the height's fraction. The last row alone when none reaches, the first
/// alone when it does.
fn search(rows: &[Vec<Vec3>], yaw: f32, inc: f32, target: f32) -> Option<Weights> {
    let pick = |row: &[Vec3]| -> Option<(usize, f32, Vec3)> {
        let (i, frac) = column(row.len(), yaw, inc);
        let a = *row.get(i)?;
        let t = if frac != 0.0 {
            blend(a, *row.get(i + 1)?, frac)
        } else {
            a
        };
        Some((i, frac, t))
    };
    let cols = |i: usize, frac: f32| {
        let mut c = vec![(i, (f(1.0) - f(frac)).to_f32())];
        if frac != 0.0 {
            c.push((i + 1, frac));
        }
        c
    };
    let n = rows.len();
    let mut below: Option<(usize, usize, f32, f32)> = None;
    for k in 0..n {
        let r = n - 1 - k;
        let (i, frac, t) = pick(&rows[r])?;
        if t.z >= target {
            return Some(match below {
                None => vec![(r, 1.0, cols(i, frac))],
                Some((br, bi, bfrac, bz)) => {
                    let w = (f((f(target) - f(bz)).to_f32()) / (f(t.z) - f(bz))).to_f32();
                    vec![
                        (r, w, cols(i, frac)),
                        (br, (f(1.0) - f(w)).to_f32(), cols(bi, bfrac)),
                    ]
                }
            });
        }
        below = Some((r, i, frac, t.z));
    }
    let (r, i, frac, _) = below?;
    Some(vec![(r, 1.0, cols(i, frac))])
}

/// `XAnimCalcAbsDelta`'s accumulator: the weights' sum and the
/// translation (the rotation's two words are left out: the origin never
/// reads them).
#[derive(Clone, Copy, Default)]
struct Acc {
    wsum: f32,
    t: [f32; 3],
}

/// A node of the weighted group as the delta walk sees it.
enum Node {
    Leaf(Vec3),
    Inner(Vec<(f32, Node)>),
}

/// The delta walk (0x81b72d8) with `cl` (clear the output first) and `ch` (a child call: hand the
/// parent a sum scaled to `w`). A node with one weighted child passes it its own `w`; the top call
/// divides by the sum.
fn walk(node: &Node, w: f32, out: &mut Acc, cl: bool, ch: bool) {
    match node {
        Node::Leaf(t) => {
            if cl {
                *out = Acc::default();
            }
            out.wsum = (f(w) + f(out.wsum)).to_f32();
            for k in 0..3 {
                out.t[k] = (f(w) * f(t[k]) + f(out.t[k])).to_f32();
            }
        }
        Node::Inner(kids) => {
            let kids: Vec<&(f32, Node)> = kids.iter().filter(|(kw, _)| *kw != 0.0).collect();
            match kids.as_slice() {
                [] => {
                    if cl {
                        *out = Acc::default();
                    }
                }
                [(_, only)] => walk(only, w, out, cl, ch),
                [first, rest @ ..] => {
                    let mut scratch = Acc::default();
                    {
                        let sub = if cl { &mut *out } else { &mut scratch };
                        walk(&first.1, first.0, sub, true, true);
                        for (kw, kid) in rest {
                            walk(kid, *kw, sub, false, true);
                        }
                    }
                    if !ch {
                        if out.wsum != 0.0 {
                            let inv = f(1.0) / f(out.wsum);
                            out.t = out.t.map(|t| (f(t) * inv).to_f32());
                        }
                    } else if cl {
                        if out.wsum != 0.0 {
                            let k = f(w) / f(out.wsum);
                            out.t = out.t.map(|t| (f(t) * k).to_f32());
                            out.wsum = w;
                        }
                    } else if scratch.wsum != 0.0 {
                        let k = f(w) / f(scratch.wsum);
                        for i in 0..3 {
                            out.t[i] = (f(scratch.t[i]) * k + f(out.t[i])).to_f32();
                        }
                        out.wsum = (f(w) + f(out.wsum)).to_f32();
                    }
                }
            }
        }
    }
}

/// The group's root translation under the search's weights, its rows and
/// each row's columns walked in engine order (0x81b7ba0).
fn abs_delta(rows: &[Vec<Vec3>], weights: &Weights) -> Vec3 {
    let mut group: Vec<(f32, Node)> = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        let picked = weights.iter().find(|(wr, _, _)| *wr == r);
        let cols = row
            .iter()
            .enumerate()
            .map(|(c, t)| {
                let cw = picked
                    .and_then(|(_, _, cols)| cols.iter().find(|(i, _)| *i == c))
                    .map_or(0.0, |(_, w)| *w);
                (cw, Node::Leaf(*t))
            })
            .collect();
        group.push((picked.map_or(0.0, |(_, w, _)| *w), Node::Inner(cols)));
    }
    let mut out = Acc::default();
    walk(&Node::Inner(group), 1.0, &mut out, true, false);
    Vec3::from_array(out.t)
}

/// `weights` on the turret group `legs_anim` plays, by the tree's nodes: what the goals leave on
/// the gunner's own tree (0x81be388, each at goal time 0).
pub(super) fn leaf_rows(
    anims: &PlayerAnims,
    legs_anim: i32,
    weights: &Weights,
) -> Option<(usize, Vec<TurretRow>)> {
    let nodes = &anims.tree.nodes;
    let child = |n: usize, i: usize| nodes[n].children.iter().rev().nth(i).copied();
    let group = anims.index.node_id(legs_anim)?;
    let row = |(r, w, cols): &(usize, f32, Vec<(usize, f32)>)| {
        let row = child(group, *r)?;
        let cols = cols.iter().map(|&(c, w)| Some((child(row, c)?, w)));
        Some((*w, cols.collect::<Option<_>>()?))
    };
    Some((group, weights.iter().map(row).collect::<Option<_>>()?))
}

/// The gunner's origin before the trace down and the group's weights: the gun's axis and origin,
/// `tag_weapon`'s matrix in the gun's frame, the gunner's origin, the
/// group's rows ([`turret_rows`]) and the gun's `animHorRotateInc`.
pub(super) fn place(
    axis: &[Vec3; 3],
    gun: Vec3,
    tag: &AnimMat,
    player: Vec3,
    rows: &[Vec<Vec3>],
    inc: f32,
) -> Option<(Vec3, Weights)> {
    let yaw = tag_yaw(tag);
    // 0x80b7df0..0x80b7e39: the first product stored, the height kept
    // into the target.
    let d = |k: usize| f(player[k]) - f(gun[k]);
    let h1 = (d(0) * f(axis[2].x)).to_f32();
    let h = (f(h1) + d(1) * f(axis[2].y)) + d(2) * f(axis[2].z);
    let target = (h - f(tag.trans[2])).to_f32();
    let weights = search(rows, yaw, inc, target)?;
    let t = abs_delta(rows, &weights);
    // `RotatePointAroundZ`'s twin (0x819558e): the radians stored, glibc's
    // `sinf` and `cosf`, both outputs off the unturned point.
    let rad = (F80::from_f64(RAD_PER_DEG) * f(yaw)).to_f32();
    let (s, c) = (
        f(vcod_common::libm::sinf(rad)),
        f(vcod_common::libm::cosf(rad)),
    );
    let x = (c * f(t.x) - s * f(t.y)).to_f32();
    let y = (c * f(t.y) + s * f(t.x)).to_f32();
    let local = [
        (f(x) + f(tag.trans[0])).to_f32(),
        (f(y) + f(tag.trans[1])).to_f32(),
        h.to_f32(),
    ];
    // `MatrixMultiply43` (0x818f29e)'s origin row.
    let o = |j: usize| {
        (((f(local[0]) * f(axis[0][j]) + f(local[1]) * f(axis[1][j]))
            + f(local[2]) * f(axis[2][j]))
            + f(gun[j]))
        .to_f32()
    };
    Some((Vec3::new(o(0), o(1), o(2)), weights))
}
