//! A leaf's node time, whose steps' root motion moves a corpse (cod2-combat.md 6.2).

use vcod_common::xanim::XAnim;

/// The parts' `+0x8`: frames a second over the clip's frame span, stored
/// (`XAnimLoadFile` 0x80c3f8a); 0 for a single frame.
pub fn frequency(anim: &XAnim) -> f32 {
    match anim.frame_count - 1 {
        0 => 0.0,
        n => anim.framerate / n as f32,
    }
}

/// One server frame of a leaf's node time (0x80beb06): the increment is stored, then the sum. A
/// looping clip wraps by 1, any other stops at 1, and a step that leaves it at or under 0 is
/// dropped. `dtime` is `0.001 * level.frametime`, stored.
pub fn step_time(t: f32, dtime: f32, rate: f32, frequency: f32, looping: bool) -> f32 {
    let inc = (f64::from(dtime) * f64::from(rate) * f64::from(frequency)) as f32;
    if inc == 0.0 {
        return t;
    }
    let mut next = t + inc;
    if next >= 1.0 {
        if looping {
            next = vcod_common::fguard::wrap_unit(f64::from(next)) as f32;
            while next >= 1.0 {
                next -= 1.0;
            }
        } else {
            next = 1.0;
        }
    }
    if t - next > 0.0 && !looping {
        return t;
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_stops_a_clip_at_its_end() {
        assert_eq!(step_time(0.95, 0.05, 1.0, 3.0, false), 1.0);
        assert_eq!(step_time(1.0, 0.05, 1.0, 3.0, false), 1.0);
    }
}
