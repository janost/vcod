//! A `light` entity with a `pl#` key (`docs/research/cod4-world.md`
//! 3.5.2.1, 3.5.2.2): the server seeds an `ET_PRIMARY_LIGHT` from its
//! comworld light, and the client rewrites that light's scene slot from
//! the entity's two states each frame.

use crate::map::PrimaryLight;
use vcod_common::fguard;
use vcod_common::x87::F80;

/// `ET_PRIMARY_LIGHT`, on the general field table.
pub const ET_PRIMARY_LIGHT: u32 = 10;

/// The spawn key naming the comworld light (`cod4_lnxded` 0x821b07b).
pub const KEY: &str = "pl#";

/// What an `ET_PRIMARY_LIGHT` carries in `lerp.u.anonymous.data[0..5]`;
/// its `index` names the light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightState {
    /// The colour over its largest channel, as bytes.
    pub colour: [u8; 3],
    /// The spot's exponent, the word's fourth byte.
    pub exponent: u8,
    /// The colour's largest channel.
    pub intensity: f32,
    pub radius: f32,
    pub cos_half_fov_outer: f32,
    pub cos_half_fov_inner: f32,
}

impl LightState {
    /// `SP_light`'s seed (`cod4_lnxded` 0x80b88da): the colour normalized
    /// by 0x8193bcc in the server's 64-bit x87, each channel
    /// `floor(c * 255 + 0.5)` clamped to a byte, the exponent, radius and
    /// cosines copied.
    pub fn spawn(l: &PrimaryLight) -> LightState {
        let (norm, intensity) = normalize(l.color);
        LightState {
            colour: norm
                .map(|c| fguard::clamp64((f64::from(c) * 255.0 + 0.5).floor(), 0.0, 255.0) as u8),
            exponent: l.exponent,
            intensity,
            radius: l.radius,
            cos_half_fov_outer: l.cos_half_fov_outer,
            cos_half_fov_inner: l.cos_half_fov_inner,
        }
    }

    /// The five `lerp.u.anonymous.data` words.
    pub fn words(&self) -> [u32; 5] {
        let [r, g, b] = self.colour;
        [
            u32::from_le_bytes([r, g, b, self.exponent]),
            self.intensity.to_bits(),
            self.radius.to_bits(),
            self.cos_half_fov_outer.to_bits(),
            self.cos_half_fov_inner.to_bits(),
        ]
    }

    pub fn from_words(w: [u32; 5]) -> LightState {
        let [r, g, b, exponent] = w[0].to_le_bytes();
        LightState {
            colour: [r, g, b],
            exponent,
            intensity: f32::from_bits(w[1]),
            radius: f32::from_bits(w[2]),
            cos_half_fov_outer: f32::from_bits(w[3]),
            cos_half_fov_inner: f32::from_bits(w[4]),
        }
    }
}

/// 0x8193bcc: `c` over its largest channel (one over it kept unrounded,
/// each product stored) and that channel; white and 0 when it is 0.
fn normalize(c: [f32; 3]) -> ([f32; 3], f32) {
    let m = if c[1] > c[0] { c[1] } else { c[0] };
    let m = if c[2] > m { c[2] } else { m };
    if m == 0.0 {
        return ([1.0; 3], 0.0);
    }
    let inv = F80::from_f32(1.0) / F80::from_f32(m);
    (c.map(|v| (F80::from_f32(v) * inv).to_f32()), m)
}

/// `iw3mp.exe` 0x70aea0: the float 1/255 as a double.
const ONE_255: f64 = 0.003921568859368563;
/// 0x70b2d0: the float pi/180 as a double.
const DEG_TO_RAD: f64 = 0.01745329238474369;

/// The scene slot's fields 0x4346c0 writes; the type, the shadow byte and
/// the def stay the comworld's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub colour: [f32; 3],
    /// Against the beam, as the comworld's `dir`.
    pub dir: [f32; 3],
    pub origin: [f32; 3],
    pub radius: f32,
    pub cos_half_fov_outer: f32,
    pub cos_half_fov_inner: f32,
    pub exponent: u32,
}

/// `iw3mp.exe` 0x4346c0 in the client's 53-bit x87: light `base`'s slot
/// between the entity's states `from` and `to` at `frac`
/// (`cg.frameInterpolation`). `angles` and `origin` are `to`'s
/// trajectories at `cg.time`: below a rotation limit of 1 the angles turn
/// the light (0x4345e0 holds it within the limit), above a translation
/// limit of 0 the origin moves it (0x434530); else the comworld's stand.
pub fn client_slot(
    base: &PrimaryLight,
    from: &LightState,
    to: &LightState,
    frac: f32,
    angles: [f32; 3],
    origin: [f32; 3],
) -> Slot {
    let f = f64::from(frac);
    // each channel's byte times the float 1/255 (the double 0x70aea0)
    // and the intensity, stored
    let colour = |s: &LightState| {
        s.colour.map(|c| {
            let c = (f64::from(c) * ONE_255) as f32;
            (f64::from(c) * f64::from(s.intensity)) as f32
        })
    };
    let lerp = |a: f32, b: f32| (f64::from(a) + (f64::from(b) - f64::from(a)) * f) as f32;
    let (c0, c1) = (colour(from), colour(to));
    let mut dir = base.dir;
    if base.rotation_limit < 1.0 {
        dir = back_of(angles);
        if base.rotation_limit > -1.0 {
            dir = hold_dir(dir, base.dir, base.rotation_limit);
        }
    }
    let mut at = base.origin;
    if base.translation_limit > 0.0 {
        at = hold_origin(origin, base.origin, base.translation_limit);
    }
    let step = i32::from(to.exponent) - i32::from(from.exponent);
    Slot {
        colour: [0, 1, 2].map(|k| lerp(c0[k], c1[k])),
        dir,
        origin: at,
        radius: lerp(from.radius, to.radius),
        cos_half_fov_outer: lerp(from.cos_half_fov_outer, to.cos_half_fov_outer),
        cos_half_fov_inner: lerp(from.cos_half_fov_inner, to.cos_half_fov_inner),
        // `_ftol2` truncates
        exponent: (i32::from(from.exponent) + (f64::from(step) * f) as i32) as u32,
    }
}

/// The negated forward of `angles` (pitch, yaw; roll unread): each angle
/// times the float pi/180 stored, its sine and cosine stored.
fn back_of(angles: [f32; 3]) -> [f32; 3] {
    let rad = |a: f32| (f64::from(a) * DEG_TO_RAD) as f32;
    let (sy, cy) = f64::from(rad(angles[1])).sin_cos();
    let (sp, cp) = f64::from(rad(angles[0])).sin_cos();
    let (sy, cy, sp, cp) = (sy as f32, cy as f32, sp as f32, cp as f32);
    let fwd = [
        (f64::from(cp) * f64::from(cy)) as f32,
        (f64::from(cp) * f64::from(sy)) as f32,
        -sp,
    ];
    fwd.map(|v| -v)
}

/// 0x4345e0: a direction more than `limit` (a cosine) off `base` turns
/// back onto the cone, `base limit + perp sqrt((1 - limit^2) / (1 -
/// dot^2))`, `perp` the part of `dir` off `base`.
fn hold_dir(dir: [f32; 3], base: [f32; 3], limit: f32) -> [f32; 3] {
    let d = |k: usize| f64::from(dir[k]) * f64::from(base[k]);
    let dot = ((d(1) + d(0)) + d(2)) as f32;
    // unordered turns it too
    if limit <= dot {
        return dir;
    }
    let t = f64::from(-dot);
    let perp = [0, 1, 2].map(|k| (f64::from(base[k]) * t + f64::from(dir[k])) as f32);
    let (l, dt) = (f64::from(limit), f64::from(dot));
    let q = ((1.0 - l * l) / (1.0 - dt * dt)) as f32;
    // 0x401050: the root of a float, stored
    let s = f64::from(f64::from(q).sqrt() as f32);
    [0, 1, 2].map(|k| (f64::from(base[k]) * l + f64::from(perp[k]) * s) as f32)
}

/// 0x434530: an origin `limit` or more from `base` moves back onto the
/// sphere of that radius about it.
fn hold_origin(origin: [f32; 3], base: [f32; 3], limit: f32) -> [f32; 3] {
    let d = [0, 1, 2].map(|k| (f64::from(origin[k]) - f64::from(base[k])) as f32);
    let sq = |v: f32| f64::from(v) * f64::from(v);
    let dist2 = ((sq(d[1]) + sq(d[0])) + sq(d[2])) as f32;
    let l = f64::from(limit);
    if (l * l) as f32 > dist2 {
        return origin;
    }
    let s = f64::from((l / f64::from(f64::from(dist2).sqrt() as f32)) as f32);
    [0, 1, 2].map(|k| (s * f64::from(d[k]) + f64::from(base[k])) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light(color: [f32; 3]) -> PrimaryLight {
        PrimaryLight {
            kind: crate::primarylight::SPOT,
            can_shadow: true,
            exponent: 2,
            color,
            dir: [0.0, 0.0, 1.0],
            origin: [10.0, 20.0, 30.0],
            radius: 300.0,
            cos_half_fov_outer: 0.5,
            cos_half_fov_inner: 0.9,
            cos_half_fov_expanded: 0.45,
            rotation_limit: 1.0,
            translation_limit: 0.0,
            def: None,
        }
    }

    /// The seed's words: the colour over its largest channel in bytes,
    /// the exponent in the fourth, then the intensity, radius and cosines.
    #[test]
    fn the_spawn_normalizes_and_quantizes_the_colour() {
        let s = LightState::spawn(&light([2.0, 1.0, 0.5]));
        assert_eq!(s.colour, [255, 128, 64]);
        assert_eq!(s.intensity, 2.0);
        assert_eq!(
            s.words(),
            [
                u32::from_le_bytes([255, 128, 64, 2]),
                2.0f32.to_bits(),
                300.0f32.to_bits(),
                0.5f32.to_bits(),
                0.9f32.to_bits()
            ]
        );
        assert_eq!(LightState::from_words(s.words()), s);
        // black: white at intensity 0
        let s = LightState::spawn(&light([0.0; 3]));
        assert_eq!((s.colour, s.intensity), ([255; 3], 0.0));
    }

    /// Between two states the colour, radius and cosines lerp; the
    /// exponent steps by the truncated lerp; at the limits 1 and 0 the
    /// comworld's direction and origin stand.
    #[test]
    fn the_slot_lerps_between_the_two_states() {
        let base = light([1.0, 1.0, 1.0]);
        let from = LightState::spawn(&base);
        let to = LightState {
            colour: [0, 255, 255],
            exponent: 6,
            intensity: 3.0,
            radius: 500.0,
            ..from
        };
        let s = client_slot(&base, &from, &to, 0.25, [10.0, 20.0, 0.0], [0.0; 3]);
        assert_eq!(s.colour, [0.75, 1.5, 1.5]);
        assert_eq!(s.radius, 350.0);
        // 2 + trunc(4 * 0.25)
        assert_eq!(s.exponent, 3);
        assert_eq!((s.dir, s.origin), (base.dir, base.origin));
        let s = client_slot(&base, &from, &to, 0.0, [0.0; 3], [0.0; 3]);
        assert_eq!(s.colour, [1.0; 3]);
        assert_eq!(s.exponent, 2);
        let s = client_slot(&base, &from, &to, 1.0, [0.0; 3], [0.0; 3]);
        assert_eq!((s.colour, s.exponent), ([0.0, 3.0, 3.0], 6));
    }

    /// Below the limits the entity's angles turn the light, held within
    /// the rotation limit of its comworld direction, and its origin moves
    /// it, held within the translation limit.
    #[test]
    fn the_entity_turns_and_moves_the_light_within_its_limits() {
        let mut base = light([1.0; 3]);
        base.rotation_limit = -1.0;
        base.translation_limit = 100.0;
        let st = LightState::spawn(&base);
        // pitch 90 looks down: the light's `dir` is +z
        let s = client_slot(&base, &st, &st, 0.0, [90.0, 0.0, 0.0], [10.0, 20.0, 80.0]);
        assert!(
            (s.dir[2] - 1.0).abs() < 1e-6 && s.dir[0].abs() < 1e-6,
            "{:?}",
            s.dir
        );
        assert_eq!(s.origin, [10.0, 20.0, 80.0]);
        // yaw 0, level: the beam along +x, `dir` -x
        let s = client_slot(&base, &st, &st, 0.0, [0.0; 3], [10.0, 20.0, 230.0]);
        assert!((s.dir[0] + 1.0).abs() < 1e-6, "{:?}", s.dir);
        // 200 up, held to 100 from the comworld origin
        assert_eq!(s.origin, [10.0, 20.0, 130.0]);
        // held within 60 degrees (cos 0.5) of +z
        base.rotation_limit = 0.5;
        let s = client_slot(&base, &st, &st, 0.0, [0.0; 3], [0.0; 3]);
        assert!((s.dir[2] - 0.5).abs() < 1e-6, "{:?}", s.dir);
        assert!((s.dir[0] + 0.75f32.sqrt()).abs() < 1e-6, "{:?}", s.dir);
    }
}
