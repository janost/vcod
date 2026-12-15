//! Where a walking bot's eyes may turn off its path.

/// How far a walker's view turns off its path's heading at most, degrees,
/// for a sight cone of `fov_deg`: 35, 45, 55 and 65 at skill levels 0 to 3.
/// A heard step past it is not looked at ([`super::Bot::step_look`]).
pub(crate) fn glance_cap(fov_deg: f32) -> f32 {
    fov_deg / 2.0 - 15.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::Skill;

    #[test]
    fn the_glance_cap_grows_with_the_sight_cone() {
        let caps: Vec<f32> = (0..=3)
            .map(|l| glance_cap(Skill::level(l).fov_deg))
            .collect();
        assert_eq!(caps, [35.0, 45.0, 55.0, 65.0]);
    }
}
