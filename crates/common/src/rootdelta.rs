//! `XAnimGetRelDelta`: a clip's root motion between two node times. A sum of products that stays on
//! the x87 stack is an `f64` here.

use crate::net::protocol::Cod1Wire;
use crate::xanim::{Track, XAnim};
use glam::Vec3;

/// Whose `XAnimCalcRelDeltaParts` runs: 1.1d 0x80b96b0 keeps a sample's place and the last turn on
/// the x87 stack, 1.5b 0x80c6076, UO and CoD2 (lnxded 0x80bde02) store them as floats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Build {
    V11,
    V15,
    Cod2,
}

impl Build {
    pub fn of(p: &Cod1Wire) -> Build {
        if p.is_v1() { Build::V11 } else { Build::V15 }
    }

    fn held(self, x: f64) -> f64 {
        match self {
            Build::V11 => x,
            Build::V15 | Build::Cod2 => f64::from(x as f32),
        }
    }
}

/// Whose yaw turns the move back: the root's at the old time or at the new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    Old,
    New,
}

pub struct RelDelta {
    /// The move in the clip's frame at the time a [`Frame`] names.
    pub travel: Vec3,
    /// The turn's half quaternion, `z` and `w`.
    pub turn: [f32; 2],
}

impl RelDelta {
    /// A blend node's, or a clip's without a root track.
    pub const NONE: RelDelta = RelDelta {
        travel: Vec3::ZERO,
        turn: [0.0, 1.0],
    };

    /// `RotationToYaw` (1.1d 0x3e644, 1.5b 0x36500), in degrees.
    pub fn yaw(&self, build: Build) -> f32 {
        let [z, w] = self.turn.map(f64::from);
        let zz = build.held(z * z);
        let scale = build.held(2.0 / build.held(w * w + zz));
        let radians = (z * w * scale).atan2(1.0 - zz * scale);
        (radians * (180.0 / std::f64::consts::PI)) as f32
    }
}

/// The key a frame falls on or before and how far toward the next: with every frame keyed the frame
/// itself, else a search of the frame list.
fn key_at(build: Build, frames: &[u16], numframes: u32, t: f32) -> (usize, f64) {
    let pos = build.held(f64::from(t) * f64::from(numframes));
    let frame = pos as i32;
    if frames.len() as u32 > numframes {
        return (frame as usize, build.held(pos - f64::from(frame)));
    }
    let i = frames
        .partition_point(|&f| i32::from(f) <= frame)
        .saturating_sub(1)
        .min(frames.len() - 2);
    let (a, b) = (frames[i], frames[i + 1]);
    let frac = (pos - f64::from(a)) / f64::from(i32::from(b) - i32::from(a));
    (i, build.held(frac))
}

/// The yaw (`z`, `w` in short units) and translation at node time `t`: the last key at 1 or on a
/// single-frame clip; no keys read (0, 32767) and zero.
fn sample(build: Build, root: &Track, numframes: u32, t: f32) -> ([f32; 2], Vec3) {
    let rot = |i: usize| {
        let k = root.rot_raw[i];
        [f32::from(k[2]), f32::from(k[3])]
    };
    let last = t == 1.0 || numframes == 0;
    let q = match root.rot_raw.len() {
        0 => [0.0, 32767.0],
        1 => rot(0),
        n if last => rot(n - 1),
        _ => {
            let frames: Vec<u16> = root.rot_keys.iter().map(|k| k.0).collect();
            let (i, f) = key_at(build, &frames, numframes, t);
            let (a, b) = (rot(i), rot(i + 1));
            let lerp = |a: f32, b: f32| (f64::from(b - a) * f + f64::from(a)) as f32;
            [lerp(a[0], b[0]), lerp(a[1], b[1])]
        }
    };
    let trans = match root.trans_keys.len() {
        0 => Vec3::ZERO,
        1 => root.trans_keys[0].1,
        n if last => root.trans_keys[n - 1].1,
        _ => {
            let frames: Vec<u16> = root.trans_keys.iter().map(|k| k.0).collect();
            let (i, f) = key_at(build, &frames, numframes, t);
            let (a, b) = (root.trans_keys[i].1, root.trans_keys[i + 1].1);
            (a.as_dvec3() + (b.as_dvec3() - a.as_dvec3()) * f).as_vec3()
        }
    };
    (q, trans)
}

/// A move turned back by the yaw of a half quaternion's unnormalized `(z, w)`; a zero one leaves it
/// (1.5b 0x80c5fc8, CoD2 0x80bdd54).
fn unturn(build: Build, v: [f64; 3], [z, w]: [f32; 2]) -> Vec3 {
    let [x, y, up] = v;
    let (z, w) = (f64::from(z), f64::from(w));
    let zz = build.held(z * z);
    let len2 = build.held(w * w + zz);
    if len2 == 0.0 {
        return Vec3::new(x as f32, y as f32, up as f32);
    }
    let scale = build.held(2.0 / len2);
    // The turn's 1 - cosine and sine.
    let versin = build.held(zz * scale);
    let sin = build.held(z * w * scale);
    Vec3::new(
        ((1.0 - versin) * x + sin * y) as f32,
        (y - (sin * x + versin * y)) as f32,
        up as f32,
    )
}

/// The root's move and turn from node time `old` to `new`, in the clip's frame at `frame`. A looping
/// clip that wrapped adds its last key, from which only CoD2 takes the first. Nothing without a root
/// track.
pub fn rel_delta(anim: &XAnim, old: f32, new: f32, frame: Frame, build: Build) -> RelDelta {
    let Some(root) = &anim.root else {
        return RelDelta::NONE;
    };
    let numframes = anim.frame_count - 1;
    let (q0, t0) = sample(build, root, numframes, old);
    let (q1, mut t1) = sample(build, root, numframes, new);
    if anim.looping
        && new < old
        && let (Some(first), Some(last)) = (root.trans_keys.first(), root.trans_keys.last())
    {
        t1 += last.1;
        if build == Build::Cod2 {
            t1 -= first.1;
        }
    }
    let [z0, w0] = q0.map(f64::from);
    let [z1, w1] = q1.map(f64::from);
    // 1 / 32767^2 as the binaries' float.
    let unit = f64::from(9.313_794e-10_f32);
    let turn = [
        ((z1 * w0 - w1 * z0) * unit) as f32,
        ((z1 * z0 + w1 * w0) * unit) as f32,
    ];
    let moved = [0, 1, 2].map(|i| build.held(f64::from(t1[i]) - f64::from(t0[i])));
    RelDelta {
        travel: unturn(build, moved, if frame == Frame::Old { q0 } else { q1 }),
        turn: if turn == [0.0; 2] { [0.0, 1.0] } else { turn },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    fn clip(trans: Vec<(u16, Vec3)>, yaw_z: Vec<(u16, i16)>, frames: u32) -> XAnim {
        XAnim {
            name: "t".into(),
            frame_count: frames,
            framerate: 30.0,
            looping: false,
            tracks: Vec::new(),
            root: Some(Track {
                bone: String::new(),
                rot_keys: yaw_z.iter().map(|&(f, _)| (f, Quat::IDENTITY)).collect(),
                rot_raw: yaw_z
                    .iter()
                    .map(|&(_, z)| crate::xanim::raw_key(0, 0, z))
                    .collect(),
                trans_keys: trans,
            }),
            notes: Vec::new(),
        }
    }

    #[test]
    fn the_delta_is_the_travel_between_the_two_times() {
        let a = clip(
            vec![(0, Vec3::ZERO), (10, Vec3::new(10.0, 0.0, 0.0))],
            vec![],
            11,
        );
        let d = rel_delta(&a, 0.0, 0.5, Frame::New, Build::Cod2).travel;
        assert!((d - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-5, "{d}");
    }

    #[test]
    fn the_delta_turns_back_by_the_roots_yaw() {
        // A root turned 90 degrees (z = sin 45) reads a move along +y as +x.
        let a = clip(
            vec![(0, Vec3::ZERO), (10, Vec3::new(0.0, 10.0, 0.0))],
            vec![(0, 23170)],
            11,
        );
        let d = rel_delta(&a, 0.0, 1.0, Frame::New, Build::Cod2).travel;
        assert!((d - Vec3::new(10.0, 0.0, 0.0)).length() < 1e-3, "{d}");
    }

    #[test]
    fn pins_the_rel_delta() {
        let mut a = clip(
            vec![
                (0, Vec3::new(1.0, -2.0, 0.5)),
                (4, Vec3::new(7.25, 3.5, -1.0)),
                (10, Vec3::new(-4.0, 12.0, 2.0)),
            ],
            vec![(0, 0), (3, 5000), (10, 23170)],
            11,
        );
        let times = [0.0, 0.05, 0.3, 0.41, 0.77, 0.999, 1.0];
        let mut out = Vec::new();
        for looping in [false, true] {
            a.looping = looping;
            for &t0 in &times {
                for &t1 in &times {
                    out.extend(
                        rel_delta(&a, t0, t1, Frame::New, Build::Cod2)
                            .travel
                            .to_array()
                            .map(f32::to_bits),
                    );
                }
            }
        }
        assert_eq!(crate::testing::fnv(out), 17277575254281193041);
    }
}
