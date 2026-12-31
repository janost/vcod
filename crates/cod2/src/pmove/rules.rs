//! The dvars pmove reads, by name: a server and its clients step a move with
//! the same values (docs/research/cod2-movement.md 13).

use super::{VIEW_CROUCH, VIEW_PRONE, mantle};
use vcod_common::fguard;

/// The `bg_`, `jump_`, `player_`, `inertia` and `mantle_` dvars pmove reads, at their
/// `*_RegisterDvars` defaults. A server mirrors its own to every client (flag 0x100), whose
/// prediction runs with them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    pub friction: f32,
    pub stopspeed: f32,
    pub inertia_max: f32,
    pub inertia_angle: f32,
    pub jump_height: f32,
    pub jump_step_size: f32,
    pub jump_slowdown_enable: bool,
    pub jump_ladder_push_vel: f32,
    pub jump_spread_add: f32,
    /// `bg_ladder_yawcap`: how far a climber off the ground may look away
    /// from the ladder.
    pub ladder_yawcap: f32,
    pub back_speed_scale: f32,
    pub strafe_speed_scale: f32,
    pub spectate_speed_scale: f32,
    pub view_pitch_up: f32,
    pub view_pitch_down: f32,
    pub prone_yawcap: f32,
    pub fall_damage_min_height: f32,
    pub fall_damage_max_height: f32,
    /// `player_moveThreshhold`: under it `PM_Footsteps` idles.
    pub move_threshold: f32,
    /// `player_footstepsThreshhold`: the slowest run that makes a footstep.
    pub footsteps_threshold: f32,
    /// `player_dmgtimer_stumbleTime` (500): how long past a hit the
    /// stumbles and flinches play.
    pub stumble_time: i32,
    pub mantle_enable: bool,
    /// `mantle_check_range`: how far past the body a wall is looked for.
    pub mantle_check_range: f32,
    /// `mantle_check_radius`: the wall probe's half width.
    pub mantle_check_radius: f32,
    /// `mantle_check_angle`: how far off the wall the view may face.
    pub mantle_check_angle: f32,
    /// `mantle_view_yawcap`: how far off the mantle's yaw the view may turn.
    pub mantle_view_yawcap: f32,
    pub foliage: Foliage,
    pub bob: Bob,
    /// `bg_aimSpreadMoveSpeedThreshold`: the speed a move opens the aim
    /// spread past.
    pub aim_spread_move_threshold: f32,
    pub breath: Breath,
    /// `player_adsExitDelay`: the ms a full sight stays up past its key.
    pub ads_exit_delay: i32,
    /// `player_scopeExitOnDamage`: a hit takes a scope down.
    pub scope_exit_on_damage: bool,
    /// The `PLAYER_MANTLE` anims ([`mantle::anims`]); no mantle without.
    pub mantle_anims: Option<&'static mantle::MantleAnims>,
}

/// `bg_foliagesnd_*`: the speeds the rustle's interval scales between, the
/// intervals at either end and the stop that clears its timer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Foliage {
    pub min_speed: f32,
    pub max_speed: f32,
    pub slow_ms: i32,
    pub fast_ms: i32,
    pub reset_ms: i32,
}

impl Default for Foliage {
    fn default() -> Self {
        Foliage {
            min_speed: 40.0,
            max_speed: 180.0,
            slow_ms: 1500,
            fast_ms: 500,
            reset_ms: 500,
        }
    }
}

/// `bg_bobAmplitude*` and `bg_bobMax`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bob {
    pub standing: f32,
    pub ducked: f32,
    pub prone: f32,
    pub max: f32,
}

impl Default for Bob {
    fn default() -> Self {
        Bob {
            standing: 0.007,
            ducked: 0.0075,
            prone: 0.03,
            max: 8.0,
        }
    }
}

impl Bob {
    /// The amplitude of a body whose `viewHeightTarget` is `target`.
    pub fn amplitude(&self, target: i32) -> f32 {
        match target {
            VIEW_PRONE => self.prone,
            VIEW_CROUCH => self.ducked,
            _ => self.standing,
        }
    }
}

/// `player_breath_*`: seconds and rates per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Breath {
    pub hold_time: f32,
    pub gasp_time: f32,
    pub fire_delay: f32,
    pub gasp_scale: f32,
    pub hold_lerp: f32,
    pub gasp_lerp: f32,
}

impl Default for Breath {
    fn default() -> Self {
        Breath {
            hold_time: 4.5,
            gasp_time: 1.0,
            fire_delay: 0.0,
            gasp_scale: 4.5,
            hold_lerp: 4.0,
            gasp_lerp: 6.0,
        }
    }
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            friction: 5.5,
            stopspeed: 100.0,
            inertia_max: 50.0,
            inertia_angle: 0.0,
            jump_height: 39.0,
            jump_step_size: 18.0,
            jump_slowdown_enable: true,
            jump_ladder_push_vel: 128.0,
            jump_spread_add: 64.0,
            ladder_yawcap: 100.0,
            back_speed_scale: 0.7,
            strafe_speed_scale: 0.8,
            spectate_speed_scale: 2.0,
            view_pitch_up: 85.0,
            view_pitch_down: 85.0,
            prone_yawcap: 85.0,
            fall_damage_min_height: 256.0,
            fall_damage_max_height: 480.0,
            move_threshold: 10.0,
            footsteps_threshold: 0.0,
            stumble_time: 500,
            mantle_enable: true,
            mantle_check_range: 20.0,
            mantle_check_radius: f32::from_bits(0x3dcc_cccd),
            mantle_check_angle: 60.0,
            mantle_view_yawcap: 60.0,
            foliage: Foliage::default(),
            bob: Bob::default(),
            aim_spread_move_threshold: 11.0,
            breath: Breath::default(),
            ads_exit_delay: 0,
            scope_exit_on_damage: false,
            mantle_anims: None,
        }
    }
}

type Setter = fn(&mut Rules, f32);

/// Each dvar's field, held to the domain retail registers it with.
const DVARS: [(&str, Setter); 44] = [
    ("friction", |r, v| r.friction = fguard::clamp(v, 0.0, 100.0)),
    ("stopspeed", |r, v| {
        r.stopspeed = fguard::clamp(v, 0.0, 1000.0)
    }),
    ("inertiaMax", |r, v| {
        r.inertia_max = fguard::clamp(v, 0.0, 1000.0)
    }),
    ("inertiaAngle", |r, v| {
        r.inertia_angle = fguard::clamp(v, -1.0, 1.0)
    }),
    ("jump_height", |r, v| {
        r.jump_height = fguard::clamp(v, 0.0, 128.0)
    }),
    ("jump_stepSize", |r, v| {
        r.jump_step_size = fguard::clamp(v, 0.0, 64.0)
    }),
    ("jump_slowdownEnable", |r, v| {
        r.jump_slowdown_enable = v != 0.0
    }),
    ("jump_ladderPushVel", |r, v| {
        r.jump_ladder_push_vel = fguard::clamp(v, 0.0, 1024.0)
    }),
    ("jump_spreadAdd", |r, v| {
        r.jump_spread_add = fguard::clamp(v, 0.0, 512.0)
    }),
    ("bg_ladder_yawcap", |r, v| {
        r.ladder_yawcap = fguard::clamp(v, 0.0, 360.0)
    }),
    ("bg_prone_yawcap", |r, v| {
        r.prone_yawcap = fguard::clamp(v, 0.0, 360.0)
    }),
    ("bg_fallDamageMinHeight", |r, v| {
        r.fall_damage_min_height = v.max(1.0)
    }),
    ("bg_fallDamageMaxHeight", |r, v| {
        r.fall_damage_max_height = v.max(1.0)
    }),
    ("bg_foliagesnd_minspeed", |r, v| {
        r.foliage.min_speed = v.max(0.0)
    }),
    ("bg_foliagesnd_maxspeed", |r, v| {
        r.foliage.max_speed = v.max(0.0)
    }),
    ("bg_foliagesnd_slowinterval", |r, v| {
        r.foliage.slow_ms = (v as i32).max(0)
    }),
    ("bg_foliagesnd_fastinterval", |r, v| {
        r.foliage.fast_ms = (v as i32).max(0)
    }),
    ("bg_foliagesnd_resetinterval", |r, v| {
        r.foliage.reset_ms = (v as i32).max(0)
    }),
    ("bg_bobAmplitudeStanding", |r, v| {
        r.bob.standing = fguard::clamp(v, 0.0, 1.0)
    }),
    ("bg_bobAmplitudeDucked", |r, v| {
        r.bob.ducked = fguard::clamp(v, 0.0, 1.0)
    }),
    ("bg_bobAmplitudeProne", |r, v| {
        r.bob.prone = fguard::clamp(v, 0.0, 1.0)
    }),
    ("bg_bobMax", |r, v| r.bob.max = fguard::clamp(v, 0.0, 36.0)),
    ("bg_aimSpreadMoveSpeedThreshold", |r, v| {
        r.aim_spread_move_threshold = fguard::clamp(v, 0.0, 300.0)
    }),
    ("mantle_enable", |r, v| r.mantle_enable = v != 0.0),
    ("mantle_check_range", |r, v| {
        r.mantle_check_range = fguard::clamp(v, 0.0, 128.0)
    }),
    ("mantle_check_radius", |r, v| {
        r.mantle_check_radius = fguard::clamp(v, 0.0, 15.0)
    }),
    ("mantle_check_angle", |r, v| {
        r.mantle_check_angle = fguard::clamp(v, 0.0, 180.0)
    }),
    ("mantle_view_yawcap", |r, v| {
        r.mantle_view_yawcap = fguard::clamp(v, 0.0, 180.0)
    }),
    ("player_view_pitch_up", |r, v| {
        r.view_pitch_up = fguard::clamp(v, 0.0, 90.0)
    }),
    ("player_view_pitch_down", |r, v| {
        r.view_pitch_down = fguard::clamp(v, 0.0, 90.0)
    }),
    ("player_moveThreshhold", |r, v| {
        r.move_threshold = fguard::clamp(v, 1e-8, 20.0)
    }),
    ("player_footstepsThreshhold", |r, v| {
        r.footsteps_threshold = fguard::clamp(v, 0.0, 50000.0)
    }),
    ("player_strafeSpeedScale", |r, v| {
        r.strafe_speed_scale = fguard::clamp(v, 0.0, 20.0)
    }),
    ("player_backSpeedScale", |r, v| {
        r.back_speed_scale = fguard::clamp(v, 0.0, 20.0)
    }),
    ("player_spectateSpeedScale", |r, v| {
        r.spectate_speed_scale = fguard::clamp(v, 0.0, 20.0)
    }),
    ("player_dmgtimer_stumbleTime", |r, v| {
        r.stumble_time = (v as i32).clamp(0, 2000)
    }),
    ("player_breath_hold_time", |r, v| {
        r.breath.hold_time = fguard::clamp(v, 0.0, 30.0)
    }),
    ("player_breath_gasp_time", |r, v| {
        r.breath.gasp_time = fguard::clamp(v, 0.0, 30.0)
    }),
    ("player_breath_fire_delay", |r, v| {
        r.breath.fire_delay = fguard::clamp(v, 0.0, 30.0)
    }),
    ("player_breath_gasp_scale", |r, v| {
        r.breath.gasp_scale = fguard::clamp(v, 0.0, 50.0)
    }),
    ("player_breath_hold_lerp", |r, v| {
        r.breath.hold_lerp = fguard::clamp(v, 0.0, 50.0)
    }),
    ("player_breath_gasp_lerp", |r, v| {
        r.breath.gasp_lerp = fguard::clamp(v, 0.0, 50.0)
    }),
    ("player_adsExitDelay", |r, v| {
        r.ads_exit_delay = (v as i32).clamp(0, 1000)
    }),
    ("player_scopeExitOnDamage", |r, v| {
        r.scope_exit_on_damage = v != 0.0
    }),
];

impl Rules {
    /// The dvars [`Rules::set`] takes.
    pub fn names() -> impl Iterator<Item = &'static str> {
        DVARS.iter().map(|&(n, _)| n)
    }

    /// Sets the field dvar `name` (any case) stands for, held to the dvar's
    /// domain; a value that is not finite changes nothing. `false` for a
    /// name pmove does not read.
    pub fn set(&mut self, name: &str, value: f32) -> bool {
        let Some((_, set)) = DVARS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) else {
            return false;
        };
        if value.is_finite() {
            set(self, value);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_dvar_sets_its_own_field_within_its_domain() {
        let base = Rules::default();
        let mut seen: Vec<(String, &str)> = Vec::new();
        for name in Rules::names() {
            // In every domain and no default, a flag's default flipped.
            let v = match name {
                "mantle_enable" | "jump_slowdownEnable" => 0.0,
                n if n.contains("Time") && !n.contains("breath") => 7.0,
                n if n.ends_with("interval") || n == "player_adsExitDelay" => 7.0,
                n if n.starts_with("bg_fallDamage") => 7.0,
                _ => 0.4375,
            };
            let mut r = base;
            assert!(r.set(&name.to_lowercase(), v), "{name}");
            assert_ne!(r, base, "{name} sets nothing");
            let text = format!("{r:?}");
            assert!(
                !seen.iter().any(|(t, _)| *t == text),
                "{name} shares a field: {seen:?}"
            );
            seen.push((text, name));
            let mut r = base;
            for junk in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                assert!(r.set(name, junk));
            }
            assert_eq!(r, base, "{name}");
        }
        let mut r = base;
        assert!(!r.set("g_speed", 1.0));
        r.set("jump_height", 1000.0);
        r.set("mantle_view_yawcap", -5.0);
        assert_eq!((r.jump_height, r.mantle_view_yawcap), (128.0, 0.0));
    }
}
