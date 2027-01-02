//! An xanim's root motion between two node times, what `G_RunCorpseMove` (cod4_lnxded 0x80b97e0)
//! moves a corpse by: `XAnimCalcDelta`'s translation (0x81b7cc4), all on the x87 stack at its 64
//! bits ([`F80`]) until the one store (docs/research/cod4-collision.md 3.4.1.8.2.2). The mantle's
//! clips sample through the same tracks (cod4-pmove.md 17.6).

use glam::Vec3;
use vcod_common::x87::F80;

use crate::assets::model::XAnim;

/// One clip's root tracks and its rate, as `XAnim_CalcDeltaForTime`
/// (0x81b0930) reads them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RootClip {
    numframes: u16,
    /// Frame indices are shorts (256 frames or more): the frame position
    /// and the fraction are stored as floats, not kept.
    wide: bool,
    /// The translation keys' frames and quantized offsets, `mins` and
    /// `size`; no keys is the one offset `frame0`.
    frames: Vec<u16>,
    quant: Vec<[u16; 3]>,
    mins: [f32; 3],
    size: [f32; 3],
    frame0: Vec3,
    /// Key frames and the root's yaw as a half quaternion's (z, w) shorts;
    /// none is no turn.
    rot: Vec<(u16, [i16; 2])>,
    /// `XAnim.frequency`: node time a second at rate 1.
    pub frequency: f32,
    pub looped: bool,
}

/// A float or an int on the stack.
fn f(x: f32) -> F80 {
    F80::from_f32(x)
}

fn i(x: i32) -> F80 {
    F80::from_f64(f64::from(x))
}

impl RootClip {
    /// The clip's root tracks; `None` for a clip without a root.
    pub fn of(x: &XAnim) -> Option<RootClip> {
        let root = x.root.as_ref()?;
        let mut c = RootClip {
            numframes: x.num_frames,
            wide: x.num_frames >= 256,
            rot: root.rot.clone(),
            frequency: x.frequency,
            looped: x.looped,
            ..Default::default()
        };
        if root.trans_quant.is_empty() {
            c.frame0 = root.trans.first().map_or(Vec3::ZERO, |t| Vec3::from(t.1));
        } else {
            c.frames = root.trans.iter().map(|t| t.0).collect();
            c.quant = root.trans_quant.clone();
            c.mins = root.trans_mins;
            c.size = root.trans_size;
        }
        Some(c)
    }

    /// A translation track alone, keyed on `frames` of `numframes`, for the
    /// pak-free tests.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn keyed(
        numframes: u16,
        frames: &[u16],
        quant: &[[u16; 3]],
        mins: [f32; 3],
        size: [f32; 3],
    ) -> RootClip {
        RootClip {
            numframes,
            wide: numframes >= 256,
            frames: frames.to_vec(),
            quant: quant.to_vec(),
            mins,
            size,
            ..Default::default()
        }
    }

    /// The translation track as a trace tape's header keeps it: `<numframes> <mins> <size>`, then
    /// a `<frame>:<x>:<y>:<z>` for each key.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn taped(&self) -> String {
        use vcod_common::tracetape::push_vec3;
        let mut line = self.numframes.to_string();
        push_vec3(&mut line, self.mins.into());
        push_vec3(&mut line, self.size.into());
        for (f, [x, y, z]) in self.frames.iter().zip(&self.quant) {
            line.push_str(&format!(" {f}:{x}:{y}:{z}"));
        }
        line
    }

    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn of_tape(line: &str) -> RootClip {
        let tok: Vec<&str> = line.split(' ').collect();
        let vec = |at: usize| std::array::from_fn(|i| tok[at + i].parse().unwrap());
        let (frames, quant): (Vec<u16>, Vec<[u16; 3]>) = tok[7..]
            .iter()
            .map(|key| {
                let n: Vec<u16> = key.split(':').map(|n| n.parse().unwrap()).collect();
                (n[0], [n[1], n[2], n[3]])
            })
            .unzip();
        RootClip::keyed(tok[0].parse().unwrap(), &frames, &quant, vec(1), vec(4))
    }

    /// The node time `dtime` seconds on from `time` at rate 1: past 1 a
    /// clip that does not loop holds its end, one that loops wraps.
    pub fn step(&self, time: f32, dtime: f32) -> f32 {
        let t = (f64::from(time) + f64::from(dtime) * f64::from(self.frequency)) as f32;
        if t < 1.0 {
            t
        } else if self.looped {
            t.fract()
        } else {
            1.0
        }
    }

    /// The key at or before fraction `t` and the fraction past it: `t * numframes` is kept, or
    /// stored for a wide clip, its whole part `(int)` of the stored float (0x81b0bf3..0x81b0d33,
    /// 0x81b02b6).
    fn keys(&self, frames: &[u16], t: f32) -> (usize, F80) {
        let pos = f(t) * i(i32::from(self.numframes));
        let pos = if self.wide { f(pos.to_f32()) } else { pos };
        let whole = pos.to_f32() as i32;
        let k = frames
            .partition_point(|&k| i32::from(k) <= whole)
            .saturating_sub(1)
            .min(frames.len().saturating_sub(2));
        let (k0, k1) = (i32::from(frames[k]), i32::from(frames[k + 1]));
        // Keys are not checked ascending: two on one frame span one.
        let span = if k1 == k0 { 1 } else { k1 - k0 };
        let frac = (pos - i(k0)) / i(span);
        (k, if self.wide { f(frac.to_f32()) } else { frac })
    }

    /// `XAnim_CalcDeltaForTime`'s yaw at node time `t`, the last key at 1 or without frames
    /// (0x81b0947..0x81b0965): the shorts lerped and stored (0x81b0f28..0x81b1042); a one-key
    /// track its key; no yaw track is `(0, 32767)` (0x81b0bde).
    fn yaw(&self, t: f32) -> [f32; 2] {
        let end = t == 1.0 || self.numframes == 0;
        match self.rot.as_slice() {
            [] => [0.0, 32767.0],
            [(_, q)] => q.map(f32::from),
            keys if end => keys[keys.len() - 1].1.map(f32::from),
            keys => {
                let frames: Vec<u16> = keys.iter().map(|k| k.0).collect();
                let (k, frac) = self.keys(&frames, t);
                let (a, b) = (keys[k].1, keys[k + 1].1);
                std::array::from_fn(|c| {
                    let (a, b) = (i32::from(a[c]), i32::from(b[c]));
                    (i(a) + frac * i(b - a)).to_f32()
                })
            }
        }
    }

    /// Its offset: `b - a` stored, `a + (b - a) frac` stored, then `mins + size * q` kept until the store
    /// (0x81b0d15..0x81b0f19); the last key scaled the same (0x81b0a43..0x81b0ae2); a one-key track
    /// its `frame0` (0x81b09b1).
    fn offset(&self, t: f32) -> Vec3 {
        if self.quant.is_empty() {
            return self.frame0;
        }
        let end = t == 1.0 || self.numframes == 0;
        let q = if end {
            self.quant[self.quant.len() - 1].map(f32::from)
        } else {
            let (k, frac) = self.keys(&self.frames, t);
            let (a, b) = (self.quant[k], self.quant[k + 1]);
            std::array::from_fn(|c| {
                let (a, b) = (f32::from(a[c]), f32::from(b[c]));
                (f(a) + f(b - a) * frac).to_f32()
            })
        };
        Vec3::from_array(std::array::from_fn(|c| {
            (f(self.mins[c]) + f(self.size[c]) * f(q[c])).to_f32()
        }))
    }

    /// `XAnimGetAbsDelta`'s translation (0x81b5e50): the stored offset summed into a cleared
    /// output, which turns -0 into +0 (0x81b5ee6..0x81b5f0c).
    pub fn abs_delta(&self, t: f32) -> Vec3 {
        self.offset(t) + Vec3::ZERO
    }

    /// The root's move in the clip's frame at `new` (x forward, y left): `XAnimCalcDelta`'s leaf
    /// (0x81b58ce) at weight 1 (0x81b739f, 0x81b7676). A wrapped clip adds its last key less its
    /// first (0x81b5a29..0x81b5b38); the yaw at `new` turns it back (0x81b59b3..0x81b59fc).
    pub fn delta(&self, old: f32, new: f32) -> Vec3 {
        self.travel(old, new, self.yaw(new))
    }

    /// `getMoveDelta`'s: [`Self::delta`] in the clip's frame at `old` (`XAnimGetRelDelta`
    /// 0x81b5f84 hands the leaf a 0, `XAnimCalcDelta` a 1).
    pub fn move_delta(&self, old: f32, new: f32) -> Vec3 {
        self.travel(old, new, self.yaw(old))
    }

    fn travel(&self, old: f32, new: f32, [z, w]: [f32; 2]) -> Vec3 {
        let (a, b) = (self.offset(old), self.offset(new));
        let (mut bx, mut by, mut bz) = (f(b.x), f(b.y), f(b.z));
        if self.looped && new < old && !self.quant.is_empty() {
            let (first, last) = (self.quant[0], self.quant[self.quant.len() - 1]);
            let wrap = |c: usize| f(self.size[c]) * f(f32::from(last[c]) - f32::from(first[c]));
            bx = f((bx + wrap(0)).to_f32());
            by = by + wrap(1);
            bz = bz + wrap(2);
        }
        let (dx, dy, dz) = (bx - f(a.x), by - f(a.y), bz - f(a.z));
        let (z, w) = (f(z), f(w));
        let len2 = w * w + z * z;
        let zero = f(0.0);
        let (x, y) = if len2 > zero {
            let s = f(2.0) / len2;
            let versin = z * z * s;
            let sin = z * w * s;
            (
                (f(1.0) - versin) * dx + dy * sin,
                dy - (dx * sin + versin * dy),
            )
        } else {
            (dx, dy)
        };
        // Summed into the cleared output (0x81b7581).
        Vec3::new(
            (x + zero).to_f32(),
            (y + zero).to_f32(),
            (dz + zero).to_f32(),
        )
    }

    /// `getAngleDelta`'s degrees: `XAnimGetRelDelta`'s rotation (0x81b5944..0x81b5978) through
    /// `RotationToYaw` (0x819196a). A looping clip's wrap turns nothing.
    pub fn angle_delta(&self, old: f32, new: f32) -> f32 {
        let [[z0, w0], [z1, w1]] = [old, new].map(|t| self.yaw(t).map(f));
        // `1 / 32767^2`, stored (0x823bc48).
        let k = f(f32::from_bits(0x3080_0200));
        let z = ((z1 * w0 - w1 * z0) * k).to_f32();
        let w = ((w1 * w0 + z1 * z0) * k).to_f32();
        if z == 0.0 && w == 0.0 {
            return 0.0;
        }
        let (z, w) = (f(z), f(w));
        let scale = f(2.0) / (w * w + z * z);
        let cos = (f(1.0) - z * z * scale).to_f64();
        let sin = (z * w * scale).to_f64();
        (F80::from_f64(sin.atan2(cos)) * F80::from_f64(f64::from_bits(0x404c_a5dc_1a63_c1f8)))
            .to_f32()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::model::DeltaPart;
    use vcod_common::testing::fnv;

    fn clip(looped: bool, rot: Vec<(u16, [i16; 2])>) -> RootClip {
        let x = XAnim {
            name: "t".into(),
            num_frames: 10,
            looped,
            delta: true,
            bone_count: [0; 10],
            framerate: 30.0,
            frequency: 3.0,
            asset_type: 0,
            names: Vec::new(),
            notify: Vec::new(),
            data_byte: Vec::new(),
            data_short: Vec::new(),
            data_int: Vec::new(),
            random_data_short: Vec::new(),
            random_data_byte: Vec::new(),
            random_data_int: Vec::new(),
            indices: Vec::new(),
            root: Some(DeltaPart {
                trans: vec![(0, [0.0; 3]), (4, [0.0; 3]), (10, [0.0; 3])],
                rot,
                trans_mins: [-12.0, 3.0, -1.5],
                trans_size: [0.002, 0.0011, 0.0007],
                trans_quant: vec![[0, 0, 0], [30000, 100, 65535], [65535, 40000, 2000]],
            }),
        };
        RootClip::of(&x).unwrap()
    }

    #[test]
    fn a_root_key_of_65535_does_not_overflow() {
        let c = clip(
            true,
            vec![(65535, [0, 32767]), (65535, [5000, 32000]), (0, [0, 32767])],
        );
        assert!(c.delta(0.0, 0.5).is_finite());
    }

    #[test]
    fn pins_the_root_delta() {
        let clips = [
            clip(false, Vec::new()),
            clip(true, vec![(0, [9000, 30000])]),
            clip(
                true,
                vec![(0, [0, 32767]), (3, [5000, 32000]), (10, [23170, 23170])],
            ),
            clip(false, vec![(0, [-3000, 32600]), (10, [0, 0])]),
        ];
        let times = [0.0, 0.05, 0.3, 0.41, 0.77, 0.999, 1.0];
        let mut out = Vec::new();
        for c in &clips {
            for &a in &times {
                for &b in &times {
                    out.extend(c.delta(a, b).to_array().map(f32::to_bits));
                }
            }
        }
        assert_eq!(fnv(out), PIN_DELTA);
    }
    const PIN_DELTA: u64 = 2373766799166208175;
}
