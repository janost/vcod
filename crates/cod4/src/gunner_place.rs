//! A mounted gunner's placement off his gun's turret anim group: the rows
//! both 1.7 builds read ([`turret_rows`]) and `CG_PlayerTurretPositionAndBlend`
//! as `iw3mp.exe` computes it (0x444c70..0x445365, cod4-gsc.md 9.2.3), at
//! the client's 53-bit precision: every kept value an `f64`, every store
//! rounded to `f32` where the client stores. The server's chain is
//! `cod4_lnxded`'s own (9.2.2).

use std::sync::Arc;

use glam::Vec3;
use vcod_common::animtree::PlayerAnims;
use vcod_common::playerpose::Cod4Arith;
use vcod_common::xanim::XAnim;

use crate::skel::{AnimMat, PosedLocal, angles_to_quat_in, calc_posed};
use crate::xanimcalc::{Parts, Tree};
use crate::xanimtree::{Clock, FlatTree};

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

/// A mounted gun's skeleton as `iw3mp.exe` builds it for its `tag_weapon`
/// (cod4-gsc.md 9.2.3.3): each bone's parent (-1 for a root), its
/// translation off the parent, the local `DObjCalcAnim` gives a bone no
/// anim reaches, and the bones of the tags the turret arm controls.
#[derive(Clone, Debug)]
pub struct GunSkel {
    names: Vec<String>,
    parents: Vec<i32>,
    binds: Vec<[f32; 3]>,
    locals: Vec<AnimMat>,
    /// `tag_aim`, `tag_aim_animated` and `tag_flash`, in 0x446810's order.
    controls: [Option<usize>; 3],
    weapon: usize,
}

impl GunSkel {
    /// The model's bones in order: name, parent, translation off it and
    /// base local. `None` without `tag_weapon`.
    pub fn new<'a>(
        bones: impl IntoIterator<Item = (&'a str, i32, [f32; 3], AnimMat)>,
    ) -> Option<GunSkel> {
        let (mut names, mut parents, mut binds, mut locals) = (vec![], vec![], vec![], vec![]);
        for (name, parent, bind, local) in bones {
            names.push(name);
            parents.push(parent);
            binds.push(bind);
            locals.push(local);
        }
        let bone = |n: &str| names.iter().position(|b| b.eq_ignore_ascii_case(n));
        Some(GunSkel {
            controls: ["tag_aim", "tag_aim_animated", "tag_flash"].map(bone),
            weapon: bone("tag_weapon")?,
            names: names.into_iter().map(str::to_string).collect(),
            parents,
            binds,
            locals,
        })
    }

    /// Each of `clip`'s bones as this skeleton's bone, `None` for one it
    /// lacks.
    pub fn remap(&self, clip: &Parts) -> Vec<Option<usize>> {
        clip.bones
            .iter()
            .map(|n| self.names.iter().position(|b| b.eq_ignore_ascii_case(n)))
            .collect()
    }
}

/// The gun's idle node in its tree (0x432a40: the weapon's `idleAnim`).
const GUN_IDLE: usize = 1;
/// Its fire node (`fireAnim`).
const GUN_FIRE: usize = 2;
/// The float 0.1 (0x6b72dc): 0x432be0's blend seconds.
const GUN_BLEND: f32 = 0.1;

/// A mounted gun's anim tree on 1.7's client (0x432a40, cod4-gsc.md
/// 9.2.3.3.1): the root over node 1, the weapon's `idleAnim`, and node 2,
/// its `fireAnim`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GunTree {
    tree: FlatTree,
}

impl GunTree {
    /// One client frame of `frame_ms`: 0x451cd0 steps the tree by the
    /// frame's ms times the double 0.001 (0x70af98), stored ([`FlatTree::update`],
    /// `clocks` the idle and fire clips'), then 0x432be0 sends the fire node,
    /// while the gun fires and our view does not man it, else the idle node,
    /// toward weight 1 over 0.1 s at rate 1 ([`FlatTree::set_complete_goal_weight`]).
    /// A new tree steps nothing.
    pub fn frame(&mut self, frame_ms: i32, fire: bool, clocks: [Clock; 2]) {
        let dt = (f64::from(frame_ms) * f64::from(0.001f32)) as f32;
        self.tree.update(dt, |n| clocks[usize::from(n == GUN_FIRE)]);
        let node = if fire { GUN_FIRE } else { GUN_IDLE };
        self.tree
            .set_complete_goal_weight(node, 1.0, GUN_BLEND, 1.0);
    }

    /// `DObjCalcAnim`'s locals for gun `g`'s bones over this tree, `clips`
    /// the idle and fire clips (`xanimcalc::calc` in the client's
    /// arithmetic): `Some` for each bone a live leaf reached.
    pub fn sampled(&self, g: &GunSkel, clips: [&Parts; 2]) -> Vec<Option<AnimMat>> {
        let remaps = clips.map(|c| g.remap(c));
        let tree: Tree = self.tree.tree(|n| match n {
            GUN_IDLE => Some((clips[0], &remaps[0][..])),
            GUN_FIRE => Some((clips[1], &remaps[1][..])),
            _ => None,
        });
        let (mats, reached) = crate::xanimcalc::calc(&tree, g.parents.len(), Cod4Arith::Client);
        mats.into_iter()
            .zip(reached)
            .map(|(m, r)| r.then_some(m))
            .collect()
    }

    /// Node `n`'s state (1 idle, 2 fire), for the tests.
    pub fn state(&self, n: usize) -> Option<&crate::xanimtree::LeafState> {
        self.tree.state(n)
    }
}

/// `tag_weapon`'s world origin and axis as `CG_DObjGetWorldTagMatrix`
/// (0x434070) leaves them for a gun at `origin` and `angles` with its
/// `barrel` (pitch, yaw, roll, [`lerp_angle`]'s), the frame's view origin
/// `view` (0x797648). The skeleton is built about the view (0x4352e0): the
/// turret arm (0x446810) sets `tag_aim` and `tag_aim_animated` to the
/// barrel's pitch and yaw and `tag_flash` to its roll and yaw; each root
/// takes the gun's angles through `AnglesToAxis` and `AxisToQuat`
/// (0x562980) and `origin - view`, stored (0x4468b0); `DObjCalcSkel`
/// composes it in the client's arithmetic, a bone neither set takes
/// `sampled`'s local where it holds one ([`GunTree::sampled`]; empty for
/// no tree), else its no-tree local. The tag's translation plus `view` is
/// stored.
pub fn tag_weapon_world(
    g: &GunSkel,
    origin: Vec3,
    angles: [f32; 3],
    barrel: [f32; 3],
    view: Vec3,
    sampled: &[Option<AnimMat>],
) -> (Vec3, [[f32; 3]; 3]) {
    let (o, v) = (origin.to_array(), view.to_array());
    let root = PosedLocal {
        quat: axis_to_quat(angles_to_axis(angles)),
        trans: std::array::from_fn(|k| s(d(o[k]) - d(v[k]))),
        control: false,
    };
    let set = [
        [barrel[0], barrel[1], 0.0],
        [barrel[0], barrel[1], 0.0],
        [barrel[2], barrel[1], 0.0],
    ];
    let locals: Vec<PosedLocal> = g
        .locals
        .iter()
        .enumerate()
        .map(|(b, m)| {
            let control = g.controls.iter().position(|&c| c == Some(b));
            match (g.parents[b] < 0, control) {
                (true, _) => root,
                (false, Some(k)) => PosedLocal {
                    quat: angles_to_quat_in(set[k], Cod4Arith::Client),
                    trans: [0.0; 3],
                    control: true,
                },
                (false, None) => {
                    let m = sampled.get(b).copied().flatten().unwrap_or(*m);
                    PosedLocal {
                        quat: m.quat,
                        trans: m.trans,
                        control: false,
                    }
                }
            }
        })
        .collect();
    let m = calc_posed(&g.parents, &locals, &g.binds, Cod4Arith::Client)[g.weapon];
    let t = std::array::from_fn(|k| s(d(m.trans[k]) + d(v[k])));
    (Vec3::from_array(t), tag_axis(&m))
}

/// The barrel 0x446810 turns the gun our view mans by (cpose+0x4c set):
/// [`angle_delta`] of the drawn view's pitch and yaw (`view`, 0x79b698)
/// against the gun's `angles`, and the lerped `roll` any gun takes.
pub fn manned_barrel(view: [f32; 3], angles: [f32; 3], roll: f32) -> [f32; 3] {
    [
        angle_delta(view[0], angles[0]),
        angle_delta(view[1], angles[1]),
        roll,
    ]
}

/// `LerpAngle` as 0x432be0 steps a gun's barrel angle from the previous
/// state's `a` to the current `b` by the frame's fraction: [`angle_delta`]
/// of the two, times `frac` plus `a`, stored.
pub fn lerp_angle(a: f32, b: f32, frac: f32) -> f32 {
    s(d(angle_delta(b, a)) * d(frac) + d(a))
}

/// A bone matrix's rows as 0x434070 builds them (0x4340c5..0x4341c4): the
/// quat's words times the weight stored, each of the ten products stored,
/// the sums kept.
fn tag_axis(m: &AnimMat) -> [[f32; 3]; 3] {
    let [x, y, z, w] = m.quat.map(d);
    let t = d(m.trans_weight);
    let (xt, yt, zt) = (d(s(x * t)), d(s(y * t)), d(s(z * t)));
    let p = |a: f64, b: f64| d(s(a * b));
    let (xx, xy, xz, xw) = (p(x, xt), p(y, xt), p(xt, z), p(xt, w));
    let (yy, yz, yw) = (p(y, yt), p(yt, z), p(yt, w));
    let (zz, zw) = (p(zt, z), p(zt, w));
    [
        [s(1.0 - (zz + yy)), s(xy + zw), s(xz - yw)],
        [s(xy - zw), s(1.0 - (zz + xx)), s(yz + xw)],
        [s(xz + yw), s(yz - xw), s(1.0 - (xx + yy))],
    ]
}

/// `AxisToQuat` (0x562980): the first of four candidates, each word stored,
/// whose squared length (stored) is at least 1, else the last; scaled by
/// `1 / sqrt` of that length, the root and the quotient stored, each word
/// stored.
fn axis_to_quat(m: [[f32; 3]; 3]) -> [f32; 4] {
    let [[m00, m01, m02], [m10, m11, m12], [m20, m21, m22]] = m.map(|r| r.map(d));
    let sq = |v: f32| d(v) * d(v);
    let x0 = s(m12 - m21);
    let y0 = s(m20 - m02);
    let z0 = s(m01 - m10);
    let w0 = s(((m11 + m00) + m22) + 1.0);
    let x1 = s(m20 + m02);
    let y1 = s(m21 + m12);
    let x2 = s(((m00 - m11) - m22) + 1.0);
    let y2 = s(m10 + m01);
    let candidates = || {
        let z1 = s(((m22 - m11) - m00) + 1.0);
        let y3 = s(((m11 - m00) - m22) + 1.0);
        [
            ([x0, y0, z0, w0], ((sq(y0) + sq(x0)) + sq(z0)) + sq(w0)),
            ([x1, y1, z1, z0], ((sq(x1) + sq(y1)) + sq(z1)) + sq(z0)),
            ([x2, y2, x1, x0], ((sq(x2) + sq(y2)) + sq(x1)) + sq(x0)),
            ([y2, y3, y1, y0], ((sq(y2) + sq(y3)) + sq(y1)) + sq(y0)),
        ]
    };
    let all = candidates();
    let (q, len) = all
        .iter()
        .take(3)
        .map(|&(q, len)| (q, s(len)))
        .find(|&(_, len)| len >= 1.0)
        .unwrap_or((all[3].0, s(all[3].1)));
    let scale = s(1.0 / d(s(d(len).sqrt())));
    q.map(|c| s(d(c) * d(scale)))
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

    /// `iw3mp.exe`'s `tag_weapon` build on weapon_saw_mg_setup run in
    /// x87emu (`tools/re/cod4_gun_tag_client.py`): the barrel level, at an
    /// arc, aimed and rolled, the gun turned and tilted, the view far off and
    /// at the gun, `AxisToQuat`'s four branches; and the barrel's lerp.
    const GUN_TAG: &str = include_str!("../tests/fixtures/gunner_place/gun-tag-vectors.txt");

    #[test]
    fn a_gun_tag_is_built_to_the_bit_as_iw3mp_builds_it() {
        let mut bones: Vec<(String, i32, [f32; 3], AnimMat)> = Vec::new();
        let (mut skel, mut built, mut lerped) = (None, std::collections::HashMap::new(), 0);
        let mut lerps = std::collections::HashMap::new();
        let mut cases = 0;
        for line in GUN_TAG.lines() {
            let p: Vec<&str> = line.split_whitespace().collect();
            match p.first().copied() {
                Some("roots") => {
                    let n = p[1].parse().unwrap();
                    bones = (0..n)
                        .map(|_| ("root".into(), -1, [0.0; 3], AnimMat::IDENTITY))
                        .collect();
                }
                Some("bone") => {
                    let q: [i16; 4] = std::array::from_fn(|c| p[4 + c].parse().unwrap());
                    let local = AnimMat {
                        quat: q.map(|c| (f64::from(c) * f64::from(crate::skel::QUAT_SCALE)) as f32),
                        trans: [0.0; 3],
                        trans_weight: 0.0,
                    };
                    bones.push((
                        p[2].into(),
                        p[3].parse().unwrap(),
                        v3(&p[8..11]).to_array(),
                        local,
                    ));
                }
                Some("case") => {
                    let g = skel.get_or_insert_with(|| {
                        GunSkel::new(bones.iter().map(|(n, p, t, m)| (n.as_str(), *p, *t, *m)))
                            .unwrap()
                    });
                    let at = tag_weapon_world(
                        g,
                        v3(&p[3..6]),
                        v3(&p[7..10]).to_array(),
                        v3(&p[11..14]).to_array(),
                        v3(&p[15..18]),
                        &[],
                    );
                    built.insert(p[1].to_string(), at);
                }
                Some("lerp") => {
                    lerps.insert(p[1].to_string(), lerp_angle(f(p[2]), f(p[3]), f(p[4])));
                }
                Some("out") if lerps.contains_key(p[1]) => {
                    assert_eq!(
                        format!("barrel {:08x}", lerps[p[1]].to_bits()),
                        p[2..].join(" ")
                    );
                    lerped += 1;
                }
                Some("out") if built.contains_key(p[1]) => {
                    let (o, axis) = built[p[1]];
                    let words: Vec<String> = o
                        .to_array()
                        .iter()
                        .chain(axis.as_flattened())
                        .map(|x| format!("{:08x}", x.to_bits()))
                        .collect();
                    let ours = format!(
                        "origin {} axis {}",
                        words[..3].join(" "),
                        words[3..].join(" ")
                    );
                    assert_eq!(ours, p[2..].join(" "), "case {}", p[1]);
                    cases += 1;
                }
                _ => {}
            }
        }
        assert_eq!((cases, lerped), (12, 5));
    }

    /// A `clip` line's `XAnimParts` with its `clipbones` and `clipdata`
    /// lines.
    fn fixture_clip(lines: &[Vec<&str>], key: &str) -> Parts {
        fn line<'a>(
            lines: &'a [Vec<&'a str>],
            kind: &'a str,
            key: &'a str,
        ) -> impl Iterator<Item = &'a Vec<&'a str>> {
            lines.iter().filter(move |p| p[0] == kind && p[1] == key)
        }
        let line = |kind| line(lines, kind, key);
        let c = line("clip").next().unwrap();
        let bones: Vec<&str> = line("clipbones").next().map_or(vec![], |p| p[2..].to_vec());
        let data = |k: &str| -> Vec<u8> {
            line("clipdata").find(|p| p[2] == k).map_or(vec![], |p| {
                (0..p[3].len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&p[3][i..i + 2], 16).unwrap())
                    .collect()
            })
        };
        let x = crate::assets::model::XAnim {
            name: key.into(),
            num_frames: c[3].parse().unwrap(),
            looped: c[5] == "1",
            delta: false,
            bone_count: std::array::from_fn(|k| c[11 + k].parse().unwrap()),
            framerate: f(c[7]),
            frequency: f(c[9]),
            asset_type: 0,
            names: (0..bones.len() as u16).collect(),
            notify: Vec::new(),
            data_byte: data("byte"),
            data_short: data("short"),
            data_int: data("int"),
            random_data_short: data("rshort"),
            random_data_byte: data("rbyte"),
            random_data_int: data("rint"),
            indices: data("index"),
            root: None,
        };
        let a = crate::assets::Assets {
            script_strings: bones.iter().map(|b| Some(b.to_string())).collect(),
            ..Default::default()
        };
        Parts::of(&a, &x).unwrap()
    }

    /// The gun's tree as `iw3mp.exe` steps it (0x583bf0, 0x5847f0) and the
    /// tag over it (0x434070, DObjCalcAnim walking it), run in x87emu
    /// (`tools/re/cod4_gun_tag_client.py`) over saw_gunner_firing_mg: every
    /// node's time, goal time, goal and weight after each frame of a burst
    /// and an uneven run, and the tag while the fire blends in, plays alone
    /// and blends out, both with the clip as the zone names it and renamed
    /// so that its keyed parts move `tag_weapon` and `tag_dummy`.
    #[test]
    fn a_firing_guns_tree_and_tag_run_to_the_bit_as_iw3mp_runs_them() {
        let lines: Vec<Vec<&str>> = GUN_TAG
            .lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>())
            .filter(|p| !p.is_empty() && !p[0].starts_with('#'))
            .collect();
        let idle = fixture_clip(&lines, "idle");
        let fire = fixture_clip(&lines, "fire");
        let clocks = [Clock::of(&idle), Clock::of(&fire)];
        let mut bones: Vec<(String, i32, [f32; 3], AnimMat)> = vec![];
        for p in &lines {
            match p[0] {
                "roots" => {
                    let n = p[1].parse().unwrap();
                    bones = (0..n)
                        .map(|_| ("root".into(), -1, [0.0; 3], AnimMat::IDENTITY))
                        .collect();
                }
                "bone" => {
                    let q: [i16; 4] = std::array::from_fn(|c| p[4 + c].parse().unwrap());
                    let local = AnimMat {
                        quat: q.map(|c| (f64::from(c) * f64::from(crate::skel::QUAT_SCALE)) as f32),
                        trans: [0.0; 3],
                        trans_weight: 0.0,
                    };
                    bones.push((
                        p[2].into(),
                        p[3].parse().unwrap(),
                        v3(&p[8..11]).to_array(),
                        local,
                    ));
                }
                _ => {}
            }
        }
        let g = GunSkel::new(bones.iter().map(|(n, p, t, m)| (n.as_str(), *p, *t, *m))).unwrap();
        let mut runs: std::collections::BTreeMap<&str, Vec<GunTree>> = Default::default();
        let mut want: std::collections::HashMap<String, String> = Default::default();
        for p in &lines {
            match p[0] {
                "seq" => {
                    let mut t = GunTree::default();
                    let trees = p[2..]
                        .iter()
                        .map(|x| {
                            let ms = x.trim_end_matches('f').parse().unwrap();
                            t.frame(ms, x.ends_with('f'), clocks);
                            t.clone()
                        })
                        .collect();
                    runs.insert(p[1], trees);
                }
                "out" => {
                    want.insert(p[1].to_string(), p[2..].join(" "));
                }
                _ => {}
            }
        }
        let bits = |x: f32| format!("{:08x}", x.to_bits());
        let mut frames = 0;
        for (name, trees) in &runs {
            for (k, t) in trees.iter().enumerate() {
                let nodes: Vec<String> = [GUN_IDLE, GUN_FIRE]
                    .iter()
                    .filter_map(|&n| {
                        let s = t.state(n)?;
                        Some(format!(
                            "{n}:{}",
                            [s.time, s.goal_time, s.goal_weight, s.weight]
                                .map(bits)
                                .join(",")
                        ))
                    })
                    .collect();
                assert_eq!(
                    nodes.join(" "),
                    want[&format!("{name}.{k}")],
                    "{name} frame {k}"
                );
                frames += 1;
            }
        }
        let mut cases = 0;
        for p in lines.iter().filter(|p| p[0] == "treecase") {
            let t = &runs[p[2]][p[3].parse::<usize>().unwrap()];
            let sampled = t.sampled(&g, [&idle, &fixture_clip(&lines, p[4])]);
            assert!(
                sampled[g.weapon].is_some(),
                "{}: the fire clip reaches tag_weapon",
                p[1]
            );
            let (o, axis) = tag_weapon_world(
                &g,
                v3(&p[6..9]),
                v3(&p[10..13]).to_array(),
                v3(&p[14..17]).to_array(),
                v3(&p[18..21]),
                &sampled,
            );
            let words: Vec<String> = o
                .to_array()
                .iter()
                .chain(axis.as_flattened())
                .map(|x| bits(*x))
                .collect();
            let ours = format!(
                "origin {} axis {}",
                words[..3].join(" "),
                words[3..].join(" ")
            );
            assert_eq!(ours, want[p[1]], "case {}", p[1]);
            cases += 1;
        }
        assert_eq!((frames, cases), (37, 13));
    }
}
