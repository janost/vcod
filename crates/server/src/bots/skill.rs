//! `vc_bot_skill`'s dial, 0 to 3: the four presets of [`Skill`] are its
//! integer points and a decimal sits between its two neighbours. Level 1 is
//! `Skill::default()`, the values every seeded bot gate was measured at.

use super::Skill;
use vcod_common::fguard;

/// The level a bot plays at unless `vc_bot_skill` or `addbot ... skill`
/// says otherwise.
pub const DEFAULT_LEVEL: u8 = 1;
/// The highest level; a cvar or argument past it clamps here.
pub const MAX_LEVEL: u8 = 3;

/// A value a table or preset holds per level, blended between two levels.
pub trait Lerp: Copy {
    /// `a` at `t` 0, `b` at `t` 1.
    fn lerp(a: Self, b: Self, t: f32) -> Self;
}

impl Lerp for f32 {
    fn lerp(a: f32, b: f32, t: f32) -> f32 {
        a + (b - a) * t
    }
}

/// Rounds to nearest: a table has no bot to dither for.
impl Lerp for u32 {
    fn lerp(a: u32, b: u32, t: f32) -> u32 {
        (a as f32 + (b as f32 - a as f32) * t).round() as u32
    }
}

impl Lerp for (u32, u32) {
    fn lerp(a: Self, b: Self, t: f32) -> Self {
        (u32::lerp(a.0, b.0, t), u32::lerp(a.1, b.1, t))
    }
}

/// The two presets `level` lies between (the same one at an integer) and
/// how far it is from the first, with `level` clamped to the dial.
fn bracket(level: f32) -> (f32, usize, usize, f32) {
    let level = if level.is_nan() {
        0.0
    } else {
        fguard::clamp(level, 0.0, f32::from(MAX_LEVEL))
    };
    let lo = level.floor() as usize;
    (
        level,
        lo,
        (lo + 1).min(usize::from(MAX_LEVEL)),
        level - lo as f32,
    )
}

/// A per-level table read at `level`, blended between its two neighbours.
pub fn by_level<T: Lerp>(table: &[T; 4], level: f32) -> T {
    let (_, lo, hi, t) = bracket(level);
    T::lerp(table[lo], table[hi], t)
}

/// The dither seed of one bot: a hash of its slot and name.
pub fn dither_seed(slot: usize, name: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325 ^ slot as u64;
    for b in name.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// A draw in [0, 1) from `who` and a field's index.
fn draw(who: u64, field: u64) -> f32 {
    let mut z = who ^ field.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

/// Parses a `vc_bot_skill` or `addbot ... skill` value: a number, clamped
/// to the dial.
pub fn parse_level(text: &str) -> Option<f32> {
    let n: f32 = text.trim().parse().ok()?;
    n.is_finite()
        .then(|| fguard::clamp(n, 0.0, f32::from(MAX_LEVEL)))
}

/// A level as text: up to two decimals, a whole number as one.
pub fn format_level(level: f32) -> String {
    let text = format!("{level:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Skill {
    /// The preset for `level`: 0 easy, 1 normal, 2 hard, 3 expert. Past
    /// [`MAX_LEVEL`] reads as it.
    pub fn level(level: u8) -> Skill {
        Skill::at(f32::from(level), 0)
    }

    /// The skill at `level` on the dial, clamped to 0 to 3. Floats blend
    /// linearly between the two presets around it; whole-number fields
    /// blend, then round down or up by a draw from `who` and the field's
    /// place, up with the chance of the fraction. `who` is per bot
    /// ([`dither_seed`]) and the draw is made once, here, so bots of one
    /// level differ slightly and an integer level ignores it.
    pub fn at(level: f32, who: u64) -> Skill {
        let (level, lo, hi, t) = bracket(level);
        let (a, b) = (Skill::preset(lo as u8), Skill::preset(hi as u8));
        let f = |x: f32, y: f32| f32::lerp(x, y, t);
        let mut field = 0;
        let mut n = |x: u32, y: u32| {
            field += 1;
            let v = x as f32 + (y as f32 - x as f32) * t;
            v.floor() as u32 + u32::from(draw(who, field) < v - v.floor())
        };
        Skill {
            level,
            reaction_min: n(a.reaction_min, b.reaction_min),
            reaction_spread: n(a.reaction_spread, b.reaction_spread),
            forget_ticks: n(a.forget_ticks, b.forget_ticks),
            turn_deg: f(a.turn_deg, b.turn_deg),
            error_start: f(a.error_start, b.error_start),
            error_floor: f(a.error_floor, b.error_floor),
            error_decay: f(a.error_decay, b.error_decay),
            error_range: f(a.error_range, b.error_range),
            error_moving: f(a.error_moving, b.error_moving),
            track_lag: f(a.track_lag, b.track_lag),
            flick_spread: f(a.flick_spread, b.flick_spread),
            recoil_share: f(a.recoil_share, b.recoil_share),
            recoil_ticks: n(a.recoil_ticks, b.recoil_ticks),
            footwork: f(a.footwork, b.footwork),
            ads_range: f(a.ads_range, b.ads_range),
            memory_ticks: n(a.memory_ticks, b.memory_ticks),
            noise_ticks: n(a.noise_ticks, b.noise_ticks),
            hearing: f(a.hearing, b.hearing),
            fov_deg: f(a.fov_deg, b.fov_deg),
            walk_turn_deg: f(a.walk_turn_deg, b.walk_turn_deg),
            fire_pause: (
                n(a.fire_pause.0, b.fire_pause.0),
                n(a.fire_pause.1, b.fire_pause.1),
            ),
            peek_repeat: f(a.peek_repeat, b.peek_repeat),
            open_reload: f(a.open_reload, b.open_reload),
            // Last of the integer fields: the draws before it keep their place.
            noise_turn_ticks: n(a.noise_turn_ticks, b.noise_turn_ticks),
            // Rounded, not dithered: no draw moves.
            spot_base: f(f32::from(a.spot_base), f32::from(b.spot_base)).round() as u16,
            // A float, added last: no integer field's draw moves.
            quiet_in: f(a.quiet_in, b.quiet_in),
        }
    }

    /// The integer points of the dial. `level` stays the default's:
    /// [`Skill::at`] sets it.
    fn preset(level: u8) -> Skill {
        match level {
            0 => Skill {
                reaction_min: 8,
                reaction_spread: 6,
                forget_ticks: 16,
                turn_deg: 10.0,
                error_start: 64.0,
                // Under `HIT_RADIUS` standing: a floor at or past it holds
                // the trigger off for good.
                error_floor: 5.0,
                error_decay: 0.91,
                error_range: 900.0,
                error_moving: 1.9,
                track_lag: 0.09,
                flick_spread: 0.15,
                recoil_share: 0.5,
                recoil_ticks: 4,
                footwork: 0.25,
                memory_ticks: 70,
                noise_ticks: 140,
                hearing: 0.75,
                fov_deg: 100.0,
                walk_turn_deg: 18.0,
                fire_pause: (4, 8),
                peek_repeat: 0.6,
                open_reload: 0.5,
                noise_turn_ticks: 8,
                spot_base: 100,
                quiet_in: super::QUIET_IN[0],
                ..Skill::default()
            },
            1 => Skill::default(),
            2 => Skill {
                reaction_min: 3,
                reaction_spread: 4,
                forget_ticks: 30,
                turn_deg: 22.0,
                error_start: 32.0,
                error_floor: 2.5,
                error_decay: 0.84,
                error_range: 1300.0,
                error_moving: 1.5,
                track_lag: 0.045,
                flick_spread: 0.075,
                recoil_share: 0.8,
                recoil_ticks: 2,
                footwork: 0.6,
                memory_ticks: 140,
                noise_ticks: 260,
                hearing: 1.25,
                fov_deg: 140.0,
                walk_turn_deg: 30.0,
                spot_base: 200,
                quiet_in: super::QUIET_IN[2],
                ..Skill::default()
            },
            _ => Skill {
                reaction_min: 2,
                reaction_spread: 2,
                forget_ticks: 40,
                turn_deg: 30.0,
                error_start: 24.0,
                error_floor: 1.5,
                error_decay: 0.8,
                error_range: 1600.0,
                error_moving: 1.3,
                track_lag: 0.03,
                flick_spread: 0.05,
                recoil_share: 0.9,
                recoil_ticks: 2,
                footwork: 0.75,
                memory_ticks: 180,
                noise_ticks: 300,
                hearing: 1.5,
                fov_deg: 160.0,
                walk_turn_deg: 36.0,
                spot_base: 250,
                quiet_in: super::QUIET_IN[3],
                ..Skill::default()
            },
        }
    }

    /// The level these values are the preset of, if any: `None` for a
    /// decimal level or hand-set values.
    pub fn level_of(&self) -> Option<u8> {
        (0..=MAX_LEVEL).find(|&l| Skill::level(l) == *self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_integer_dial_is_its_preset() {
        for l in 0..=MAX_LEVEL {
            for who in [0, 1, 0xdead_beef] {
                assert_eq!(Skill::at(f32::from(l), who), Skill::level(l));
            }
        }
    }

    /// The presets by value, so a change to one shows here.
    #[test]
    fn the_presets_hold_their_values() {
        let (l0, l3) = (Skill::level(0), Skill::level(3));
        assert_eq!(
            (l0.reaction_min, l0.fov_deg, l0.noise_ticks),
            (8, 100.0, 140)
        );
        assert_eq!(
            (l0.peek_repeat, l0.open_reload, l0.noise_turn_ticks),
            (0.6, 0.5, 8)
        );
        assert_eq!(
            (l3.reaction_min, l3.fov_deg, l3.noise_ticks),
            (2, 160.0, 300)
        );
        for l in 1..=MAX_LEVEL {
            let s = Skill::level(l);
            assert_eq!(
                (s.peek_repeat, s.open_reload, s.noise_turn_ticks),
                (0.0, 0.0, 0)
            );
        }
        assert_eq!(Skill::level(1).reaction_min, 4);
    }

    #[test]
    fn a_half_dial_sits_between_its_presets() {
        let (lo, hi, mid) = (Skill::level(1), Skill::level(2), Skill::at(1.5, 7));
        assert_eq!(mid.level, 1.5);
        assert!(mid.turn_deg > lo.turn_deg && mid.turn_deg < hi.turn_deg);
        assert!(mid.error_start < lo.error_start && mid.error_start > hi.error_start);
        assert!(mid.reaction_min >= hi.reaction_min && mid.reaction_min <= lo.reaction_min);
        assert!(mid.memory_ticks >= lo.memory_ticks && mid.memory_ticks <= hi.memory_ticks);
    }

    #[test]
    fn integer_fields_average_between_presets_over_bots() {
        let (lo, hi) = (Skill::level(1), Skill::level(2));
        let mean = |f: fn(&Skill) -> u32| {
            (0..1000)
                .map(|who| f(&Skill::at(1.5, dither_seed(who, "bot"))) as f32)
                .sum::<f32>()
                / 1000.0
        };
        let m = mean(|s| s.memory_ticks);
        assert!(
            m > lo.memory_ticks as f32 && m < hi.memory_ticks as f32,
            "{m}"
        );
        let expect = (lo.memory_ticks + hi.memory_ticks) as f32 / 2.0;
        assert!((m - expect).abs() < 3.0, "{m} vs {expect}");
        let r = mean(|s| s.reaction_min);
        assert!(
            r < lo.reaction_min as f32 && r > hi.reaction_min as f32,
            "{r}"
        );
    }

    #[test]
    fn one_bot_keeps_its_draw_and_bots_differ() {
        let who = dither_seed(3, "Lucky Shot");
        assert_eq!(Skill::at(1.3, who), Skill::at(1.3, who));
        let seen: std::collections::BTreeSet<u32> = (0..64)
            .map(|s| Skill::at(1.5, dither_seed(s, "bot")).reaction_min)
            .collect();
        assert!(seen.len() > 1);
    }

    /// `quiet_in` came last and as a float: the first three dithered
    /// fields draw as they did before it, pinned at master's values.
    #[test]
    fn quiet_in_is_added_last() {
        let got: Vec<(u32, u32, u32)> = [0, 7, 0xdead_beef]
            .into_iter()
            .map(|who| {
                let s = Skill::at(1.5, who);
                (s.reaction_min, s.reaction_spread, s.forget_ticks)
            })
            .collect();
        assert_eq!(got, [(3, 4, 25), (3, 4, 25), (4, 4, 25)]);
    }

    #[test]
    fn the_dial_clamps() {
        assert_eq!(Skill::at(-1.0, 0), Skill::level(0));
        assert_eq!(Skill::at(4.5, 0), Skill::level(3));
        assert_eq!(Skill::at(f32::NAN, 0), Skill::level(0));
    }

    #[test]
    fn a_table_reads_at_its_integers_and_between() {
        let t = [70u32, 70, 60, 50];
        for l in 0..4 {
            assert_eq!(by_level(&t, l as f32), t[l]);
        }
        assert_eq!(by_level(&t, 2.5), 55);
        assert_eq!(by_level(&t, 9.0), 50);
    }

    #[test]
    fn levels_parse_and_clamp() {
        assert_eq!(parse_level("1.5"), Some(1.5));
        assert_eq!(parse_level(" 9 "), Some(3.0));
        assert_eq!(parse_level("-2"), Some(0.0));
        for bad in ["abc", "", "nan", "inf"] {
            assert_eq!(parse_level(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_default_level_is_the_default_skill() {
        assert_eq!(Skill::level(DEFAULT_LEVEL), Skill::default());
        assert_eq!(Skill::default().level_of(), Some(DEFAULT_LEVEL));
    }

    #[test]
    fn each_level_is_no_worse_than_the_one_below() {
        for l in 1..=MAX_LEVEL {
            let (lo, hi) = (Skill::level(l - 1), Skill::level(l));
            assert!(hi.reaction_min + hi.reaction_spread < lo.reaction_min + lo.reaction_spread);
            assert!(hi.turn_deg > lo.turn_deg);
            assert!(hi.error_start < lo.error_start && hi.error_floor < lo.error_floor);
            assert!(hi.error_decay < lo.error_decay && hi.error_range > lo.error_range);
            assert!(hi.error_moving < lo.error_moving && hi.track_lag < lo.track_lag);
            assert!(hi.flick_spread < lo.flick_spread && hi.recoil_share > lo.recoil_share);
            assert!(hi.recoil_ticks <= lo.recoil_ticks);
            assert!(hi.footwork > lo.footwork);
            assert!(hi.forget_ticks > lo.forget_ticks && hi.memory_ticks > lo.memory_ticks);
            assert!(hi.noise_ticks > lo.noise_ticks && hi.hearing > lo.hearing);
            assert!(hi.fov_deg > lo.fov_deg);
            assert!(hi.walk_turn_deg > lo.walk_turn_deg);
            assert!(hi.fire_pause <= lo.fire_pause);
        }
        assert_eq!(Skill::level(MAX_LEVEL + 5), Skill::level(MAX_LEVEL));
    }
}
