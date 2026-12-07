//! A mounted gunner's placement off his gun's turret anim group: the rows
//! both 1.7 builds read ([`turret_rows`]) and `CG_PlayerTurretPositionAndBlend`
//! as `iw3mp.exe` computes it (0x444c70..0x445365, cod4-gsc.md 9.2.3), at
//! the client's 53-bit precision: every kept value an `f64`, every store
//! rounded to `f32` where the client stores. The server's chain is
//! `cod4_lnxded`'s own (9.2.2).

use std::sync::Arc;

use glam::Vec3;
use vcod_common::animtree::PlayerAnims;
use vcod_common::xanim::XAnim;

/// One column leaf of a turret group's row: its root translation at time
/// 0 and the delta quat's `z` and `w` words as 0x58a270 hands them to the
/// blend: the shorts, unscaled.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TurretLeaf {
    pub trans: Vec3,
    pub rot: [f32; 2],
}

/// The turret group's rows, each its column leaves at time 0, rows and
/// columns in engine child order; `None` when the legs anim is no turret
/// group or a clip does not load.
pub fn turret_rows(
    anims: &PlayerAnims,
    mut clip: impl FnMut(&str) -> Option<Arc<XAnim>>,
    legs_anim: i32,
) -> Option<Vec<Vec<TurretLeaf>>> {
    let tree = &anims.tree;
    let node = anims.index.node_id(legs_anim)?;
    if !anims.script.is_turret_anim(&tree.nodes[node].name) {
        return None;
    }
    let children = |n: usize| tree.nodes[n].children.iter().rev().copied();
    children(node)
        .map(|row| {
            children(row)
                .map(|leaf| {
                    let anim = clip(&tree.nodes[leaf].name)?;
                    let at = anim.frame_pos(0.0, anim.looping);
                    let (t, q) = anim.root.as_ref().map_or((None, None), |r| r.sample(at));
                    // The loader keeps the root's key normalized; the
                    // shorts come back off it to the nearest. No key reads
                    // (0, 32767) (0x58a313).
                    let rot = q.map_or([0.0, 32767.0], |q| {
                        [q.z, q.w].map(|c| (c * 32767.0).round())
                    });
                    Some(TurretLeaf {
                        trans: t.unwrap_or(Vec3::ZERO),
                        rot,
                    })
                })
                .collect()
        })
        .collect()
}

/// What the client's placement leaves for a watched gunner.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientPlaced {
    /// The body's origin before the trace (0x445263).
    pub origin: Vec3,
    /// The body's yaw: the blend's root yaw plus `tag_weapon`'s world yaw,
    /// stored (0x44527b), before 0x561b00 and 0x561b50 turn it to an axis
    /// and back.
    pub yaw: f32,
    /// The body's angles: `yaw` after that round trip ([`body_angles`]).
    pub angles: [f32; 3],
    /// The point trace's start, at the gun's height, and end, the origin
    /// (0x4452a6..0x44530b, mask 0x2810011).
    pub trace: (Vec3, Vec3),
    /// The goal weights it sets, a weight under `XAnimSetGoalWeight`'s
    /// 0.001 already 0.
    pub weights: Weights,
}

/// Goal weights: each weighted row's engine index and weight with its
/// columns' `(index, weight)`.
pub type Weights = Vec<(usize, f32, Vec<(usize, f32)>)>;

impl ClientPlaced {
    /// The origin after the point trace's `fraction`: under 1 its z is
    /// `Vec3Lerp`'s from the trace's start to its end (0x445314..0x445348).
    pub fn traced(&self, fraction: f32) -> Vec3 {
        if fraction < 1.0 {
            let (a, b) = self.trace;
            Vec3::new(self.origin.x, self.origin.y, lerp(a, b, fraction).z)
        } else {
            self.origin
        }
    }
}

/// `CG_PlayerTurretPositionAndBlend`'s origin, yaw and weights: `tag_weapon`'s
/// world origin and first axis (`CG_DObjGetWorldTagMatrix` 0x434070), the
/// gun's pose origin and angles, the gunner's pose origin, the group's
/// rows ([`turret_rows`]) and the gun's `animHorRotateInc`. `None` without
/// rows or columns.
pub fn place_client(
    tag_origin: Vec3,
    tag_axis0: [f32; 2],
    gun_origin: Vec3,
    gun_angles: [f32; 3],
    player: Vec3,
    rows: &[Vec<TurretLeaf>],
    inc: f32,
) -> Option<ClientPlaced> {
    if rows.is_empty() || rows.iter().any(Vec::is_empty) {
        return None;
    }
    let tag_yaw = vectoyaw(tag_axis0);
    let yaw = angle_delta(tag_yaw, gun_angles[1]);
    let axis = angles_to_axis(gun_angles);
    // 0x444e3a..0x444eac: each difference stored, the height kept, stored.
    let (p, g) = (player.to_array(), gun_origin.to_array());
    let dv: [f32; 3] = std::array::from_fn(|k| s(d(p[k]) - d(g[k])));
    let a2 = axis[2];
    let h = s((d(a2[1]) * d(dv[1]) + d(a2[0]) * d(dv[0])) + d(a2[2]) * d(dv[2]));
    let target = s(d(h) - (d(tag_origin.z) - d(g[2])));
    let weights = search(rows, yaw, inc, target);
    let (rot, t) = abs_delta(rows, &weights);
    let (rx, ry) = rotate_z([t.x, t.y], tag_yaw);
    let origin = Vec3::new(
        s(d(tag_origin.x) + d(rx)),
        s(d(tag_origin.y) + d(ry)),
        s(d(g[2]) + d(h)),
    );
    let yaw = s(d(rot_yaw(rot)) + d(tag_yaw));
    Some(ClientPlaced {
        origin,
        yaw,
        angles: body_angles(yaw),
        trace: (Vec3::new(origin.x, origin.y, g[2]), origin),
        weights,
    })
}

fn d(x: f32) -> f64 {
    f64::from(x)
}

/// A store: the 53-bit stack value rounded to a float.
fn s(x: f64) -> f32 {
    x as f32
}

/// The client's doubles, each a float's value (`.rdata`).
const DEG2RAD: u32 = 0x3c8e_fa35; // 0x70b2d0
const RAD2DEG: u32 = 0x4265_2ee0; // 0x70b4c0
const PI: u32 = 0x4049_0fdb; // 0x70b080
const INV360: u32 = 0x3b36_0b61; // 0x70b4b8
const INV32767: u32 = 0x3800_0100; // 0x70b2a0
/// `XAnimSetGoalWeight`'s floor (0x584fd0, the float at 0x70b278): a goal
/// under it is 0.
const MIN_WEIGHT: f32 = 0.001;

fn k(bits: u32) -> f64 {
    d(f32::from_bits(bits))
}

/// x87 `fsincos` on a stored float, each output stored. The 53-bit
/// `sin` and `cos` stand in for it: they part only past a float's bits.
fn sincos(rad: f32) -> (f32, f32) {
    let (sn, cs) = d(rad).sin_cos();
    (s(sn), s(cs))
}

/// `vectoyaw` (0x55fb00): 0 for a zero flat vector, else `atan2` stored,
/// times 180 over pi kept, stored.
fn vectoyaw(v: [f32; 2]) -> f32 {
    let [x, y] = v;
    if y == 0.0 && x == 0.0 {
        return 0.0;
    }
    let a = s(d(y).atan2(d(x)));
    s(d(a) * 180.0 / k(PI))
}

/// The body's angles off its yaw (0x445286..0x44529a, cod4-gsc.md
/// 9.2.3.1): 0x561b00's flat axis, the radians stored and `fsincos`, then
/// 0x561b50's angles of it. Pitch and roll come back +0; the yaw is
/// `vectoyaw` of the first axis, plus 360 when negative, stored.
pub fn body_angles(yaw: f32) -> [f32; 3] {
    let (sn, cs) = sincos(s(d(yaw) * k(DEG2RAD)));
    let y = vectoyaw([cs, sn]);
    let wrap = if y < 0.0 { 360.0 } else { 0.0 };
    [0.0, s(d(y) + wrap), 0.0]
}

/// `AngleDelta` (0x561690): the difference, its turns, the turns' nearest
/// whole and the rest in degrees, each stored.
fn angle_delta(a: f32, b: f32) -> f32 {
    let diff = s(d(a) - d(b));
    let turns = s(d(diff) * k(INV360));
    let near = s(d(turns) + 0.5).floor();
    s((d(turns) - d(near)) * 360.0)
}

/// `AnglesToAxis` (0x5635c0): each angle's radians stored, `fsincos`,
/// each element's products kept and stored once.
fn angles_to_axis(angles: [f32; 3]) -> [[f32; 3]; 3] {
    let trig = |deg: f32| {
        let (sn, cs) = sincos(s(d(deg) * k(DEG2RAD)));
        (d(sn), d(cs))
    };
    let (sy, cy) = trig(angles[1]);
    let (sp, cp) = trig(angles[0]);
    let (sr, cr) = trig(angles[2]);
    let srsp = sr * sp;
    let crsp = cr * sp;
    [
        [s(cp * cy), s(cp * sy), -s(sp)],
        [s(cy * srsp - cr * sy), s(srsp * sy + cr * cy), s(sr * cp)],
        [s(cy * crsp + sy * sr), s(crsp * sy - sr * cy), s(cr * cp)],
    ]
}

/// The turn about z (0x560f40): the radians stored, `fsincos`, both
/// outputs off the unturned point, each stored.
fn rotate_z(p: [f32; 2], yaw: f32) -> (f32, f32) {
    let (sn, cs) = sincos(s(d(yaw) * k(DEG2RAD)));
    let [x, y] = p.map(d);
    let (sn, cs) = (d(sn), d(cs));
    (s(x * cs - sn * y), s(cs * y + sn * x))
}

/// The yaw of the blend's root quat words (0x5613f0): `z z`, the norm,
/// `2 / norm`, the sine and cosine of the double angle and its degrees,
/// each stored.
fn rot_yaw([z, w]: [f32; 2]) -> f32 {
    let zz = s(d(z) * d(z));
    let norm = s(d(w) * d(w) + d(zz));
    let k2 = s(2.0 / d(norm));
    let sin = s(d(k2) * (d(w) * d(z)));
    let cos = s(1.0 - d(k2) * d(zz));
    let a = s(d(sin).atan2(d(cos)));
    s(d(a) * k(RAD2DEG))
}

/// `Vec3Lerp` (0x432700): `(b - a) f + a` kept, stored.
fn lerp(a: Vec3, b: Vec3, f: f32) -> Vec3 {
    let c = |a: f32, b: f32| s((d(b) - d(a)) * d(f) + d(a));
    Vec3::new(c(a.x, b.x), c(a.y, b.y), c(a.z, b.z))
}

/// One row's column pick (0x444f24..0x444fb2): `yaw / inc + n / 2` stored,
/// clamped to 0 and `n - 1`; the column it truncates to and the rest,
/// stored.
fn column(n: usize, yaw: f32, inc: f32) -> (usize, f32) {
    let x = s(d(yaw) / d(inc) + n as f64 * 0.5);
    let x = if x < 0.0 {
        0.0
    } else {
        let last = (n - 1) as f32;
        if last > x { x } else { last }
    };
    let i = x as usize;
    (i, s(d(x) - i as f64))
}

/// The weights the search sets (0x444ee1..0x445207): the rows from the
/// engine's last on, the first whose blended root height reaches `target`
/// weighted against the row before by `(target - below) / (z - below)`
/// kept and stored, the last row alone when none reaches, the first alone
/// when it does. Each row's columns take `1 - frac` and `frac`, a zero
/// `frac` leaving the second unset.
fn search(rows: &[Vec<TurretLeaf>], yaw: f32, inc: f32, target: f32) -> Weights {
    let cols = |i: usize, frac: f32| {
        let mut c = vec![(i, s(1.0 - d(frac)))];
        if frac != 0.0 {
            c.push((i + 1, frac));
        }
        c
    };
    let n = rows.len();
    let mut below: Option<(usize, usize, f32, f32)> = None;
    let mut last = (0, 0, 0.0);
    let mut out = None;
    for step in 0..n {
        let r = n - 1 - step;
        let row = &rows[r];
        let (i, frac) = column(row.len(), yaw, inc);
        let a = row[i].trans;
        let t = if frac != 0.0 {
            lerp(a, row[i + 1].trans, frac)
        } else {
            a
        };
        last = (r, i, frac);
        if target <= t.z {
            out = Some(match below {
                None => vec![(r, 1.0, cols(i, frac))],
                Some((br, bi, bfrac, bz)) => {
                    let w = s((d(target) - d(bz)) / (d(t.z) - d(bz)));
                    vec![(r, w, cols(i, frac)), (br, s(1.0 - d(w)), cols(bi, bfrac))]
                }
            });
            break;
        }
        below = Some((r, i, frac, t.z));
    }
    let mut weights = out.unwrap_or_else(|| vec![(last.0, 1.0, cols(last.1, last.2))]);
    let floor = |w: &mut f32| {
        if *w < MIN_WEIGHT {
            *w = 0.0;
        }
    };
    for (_, w, cols) in &mut weights {
        floor(w);
        cols.iter_mut().for_each(|(_, w)| floor(w));
    }
    weights
}

/// The delta walk's accumulator (0x5835c0): the root quat's two words,
/// the weights' sum and the translation.
#[derive(Clone, Copy, Default)]
struct Acc {
    rot: [f32; 2],
    wsum: f32,
    t: [f32; 3],
}

/// A node of the weighted group as the walk sees it.
enum Node<'a> {
    Leaf(&'a TurretLeaf),
    Inner(Vec<(f32, Node<'a>)>),
}

/// `1 / sqrt(norm)` of the words, the bit trick and one Newton step
/// (0x583871..0x5838b6), times `w`, stored; `None` for a zero norm.
fn rot_scale(rot: [f32; 2], w: f32) -> Option<f32> {
    let norm = s(d(rot[1]) * d(rot[1]) + d(rot[0]) * d(rot[0]));
    if norm == 0.0 {
        return None;
    }
    let half = s(d(norm) * 0.5);
    let y0 = f32::from_bits(0x5f37_59df_u32.wrapping_sub(((norm.to_bits() as i32) >> 1) as u32));
    let y1 = s(d(y0) * (1.5 - (d(half) * d(y0)) * d(y0)));
    Some(s(d(y1) * d(w)))
}

/// The walk (0x5835c0) with `cl` (clear the output first) and `ch` (a
/// child call). A leaf (0x581720) adds its words times `w / 32767` and its
/// translation times `w`, that product stored; a node with one weighted
/// child hands it its own `w`; a node with more walks them into the output
/// (or a scratch one under `!cl`), then the top call scales the
/// translation by the stored `1 / sum`, and a child call normalizes the
/// words to `w`, scales the translation by the stored `w / sum` and, under
/// `!cl`, adds both into the output.
fn walk(node: &Node, w: f32, out: &mut Acc, cl: bool, ch: bool) {
    match node {
        Node::Leaf(leaf) => {
            if cl {
                *out = Acc::default();
            }
            let cw = s(d(w) * k(INV32767));
            for i in 0..2 {
                out.rot[i] = s(d(leaf.rot[i]) * d(cw) + d(out.rot[i]));
            }
            let t = leaf.trans.to_array().map(|t| s(d(t) * d(w)));
            out.wsum = s(d(w) + d(out.wsum));
            for i in 0..3 {
                out.t[i] = s(d(out.t[i]) + d(t[i]));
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
                            let inv = s(1.0 / d(out.wsum));
                            out.t = out.t.map(|t| s(d(t) * d(inv)));
                        }
                    } else if cl {
                        if let Some(f) = rot_scale(out.rot, w) {
                            out.rot = out.rot.map(|r| s(d(r) * d(f)));
                        }
                        if out.wsum != 0.0 {
                            let k = s(d(w) / d(out.wsum));
                            out.t = out.t.map(|t| s(d(k) * d(t)));
                            out.wsum = w;
                        }
                    } else {
                        if let Some(f) = rot_scale(scratch.rot, w) {
                            for i in 0..2 {
                                out.rot[i] = s(d(scratch.rot[i]) * d(f) + d(out.rot[i]));
                            }
                        }
                        if scratch.wsum != 0.0 {
                            let k = s(d(w) / d(scratch.wsum));
                            for i in 0..3 {
                                out.t[i] = s(d(k) * d(scratch.t[i]) + d(out.t[i]));
                            }
                            out.wsum = s(d(w) + d(out.wsum));
                        }
                    }
                }
            }
        }
    }
}

/// `XAnimCalcAbsDelta` (0x583e90) over the group under `weights`, its rows
/// and each row's columns in engine order: the root quat's words, `(0, 1)`
/// for none, and the translation.
fn abs_delta(rows: &[Vec<TurretLeaf>], weights: &Weights) -> ([f32; 2], Vec3) {
    let group = rows
        .iter()
        .enumerate()
        .map(|(r, row)| {
            let picked = weights.iter().find(|(wr, _, _)| *wr == r);
            let cols = row
                .iter()
                .enumerate()
                .map(|(c, leaf)| {
                    let cw = picked
                        .and_then(|(_, _, cols)| cols.iter().find(|(i, _)| *i == c))
                        .map_or(0.0, |(_, w)| *w);
                    (cw, Node::Leaf(leaf))
                })
                .collect();
            (picked.map_or(0.0, |(_, w, _)| *w), Node::Inner(cols))
        })
        .collect();
    let mut out = Acc::default();
    walk(&Node::Inner(group), 1.0, &mut out, true, false);
    let rot = if out.rot == [0.0; 2] {
        [0.0, 1.0]
    } else {
        out.rot
    };
    (rot, Vec3::from_array(out.t))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `iw3mp.exe`'s placement run in x87emu on the SAW's rows
    /// (`tools/re/cod4_gunner_place_client.py`): the two frames the
    /// server's gdb log pins, the barrel at either arc, the rows' three
    /// branches, a column rest under the weight floor and a turned gun; and
    /// the body yaw's round trip alone on 27 yaws.
    const VECTORS: &str = include_str!("../tests/fixtures/gunner_place/client-vectors.txt");

    fn f(h: &str) -> f32 {
        f32::from_bits(u32::from_str_radix(h, 16).unwrap())
    }

    fn v3(p: &[&str]) -> Vec3 {
        Vec3::new(f(p[0]), f(p[1]), f(p[2]))
    }

    #[test]
    fn a_watched_gunner_is_placed_to_the_bit_as_iw3mp_places_him() {
        let (mut inc, mut rows, mut cases, mut turns) = (0.0, Vec::<Vec<TurretLeaf>>::new(), 0, 0);
        let mut placed = std::collections::HashMap::new();
        let mut turned = std::collections::HashMap::new();
        let bits = |v: &[f32]| {
            v.iter()
                .map(|x| format!("{:08x}", x.to_bits()))
                .collect::<Vec<_>>()
        };
        for line in VECTORS.lines() {
            let p: Vec<&str> = line.split_whitespace().collect();
            match p.first().copied() {
                Some("inc") => inc = f(p[1]),
                Some("leaf") => {
                    let r: usize = p[1].parse().unwrap();
                    rows.resize_with(rows.len().max(r + 1), Vec::new);
                    rows[r].push(TurretLeaf {
                        trans: v3(&p[3..6]),
                        rot: [f(p[6]), f(p[7])],
                    });
                }
                Some("case") => {
                    let at = place_client(
                        v3(&p[3..6]),
                        [f(p[7]), f(p[8])],
                        v3(&p[10..13]),
                        [f(p[14]), f(p[15]), f(p[16])],
                        v3(&p[18..21]),
                        &rows,
                        inc,
                    )
                    .unwrap();
                    placed.insert(p[1].to_string(), at);
                }
                Some("turn") => {
                    turned.insert(p[1].to_string(), body_angles(f(p[2])));
                }
                Some("out") if turned.contains_key(p[1]) => {
                    let ours = format!("angles {}", bits(&turned[p[1]]).join(" "));
                    assert_eq!(ours, p[2..].join(" "), "turn {}", p[1]);
                    turns += 1;
                }
                Some("out") => {
                    let at = &placed[p[1]];
                    let mut weights = at.weights.clone();
                    weights.sort_by_key(|(r, _, _)| *r);
                    let weights: Vec<String> = weights
                        .iter()
                        .map(|(r, w, cols)| {
                            let cols: Vec<String> = cols
                                .iter()
                                .map(|(c, w)| format!("{c}:{:08x}", w.to_bits()))
                                .collect();
                            format!("{r}:{:08x}/{}", w.to_bits(), cols.join(","))
                        })
                        .collect();
                    let ours = format!(
                        "origin {} yaw {:08x} angles {} trace {:08x} weights {}",
                        bits(&at.origin.to_array()).join(" "),
                        at.yaw.to_bits(),
                        bits(&at.angles).join(" "),
                        at.trace.0.z.to_bits(),
                        weights.join(";")
                    );
                    assert_eq!(ours, p[2..].join(" "), "case {}", p[1]);
                    assert_eq!(at.trace.1, at.origin);
                    cases += 1;
                }
                _ => {}
            }
        }
        assert_eq!((cases, turns), (8, 27));
    }
}
