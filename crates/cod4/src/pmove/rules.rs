//! The dvars pmove reads, by name: a server and its clients step a move with
//! the same values (docs/research/cod4-pmove.md 12).

use super::mantle;
use vcod_common::fguard;

/// The movement dvars pmove reads, at 1.7's registered defaults
/// (cod4-pmove.md 12). A server mirrors them to every client, whose
/// prediction runs with them: [`Rules::set`] takes one by name.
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
    pub ladder_yawcap: f32,
    pub back_speed_scale: f32,
    pub strafe_speed_scale: f32,
    pub spectate_speed_scale: f32,
    pub view_pitch_up: f32,
    pub view_pitch_down: f32,
    pub prone_yawcap: f32,
    pub fall_damage_min_height: f32,
    pub fall_damage_max_height: f32,
    pub move_threshold: f32,
    pub footsteps_threshold: f32,
    pub sprint_time: f32,
    pub sprint_min_time: f32,
    pub sprint_recharge_pause: f32,
    pub sprint_speed_scale: f32,
    pub sprint_strafe_speed_scale: f32,
    pub sprint_forward_minimum: i32,
    pub sprint_camera_bob: f32,
    pub dmgtimer_max_time: f32,
    pub dmgtimer_min_scale: f32,
    /// `perk_sprintMultiplier`, under `specialty_longersprint` (perk 0x400).
    pub perk_sprint_multiplier: f32,
    /// `player_breath_hold_time`, `_gasp_time` (seconds), `_gasp_scale`
    /// and `_gasp_lerp`.
    pub breath_hold_time: f32,
    pub breath_gasp_time: f32,
    pub breath_gasp_scale: f32,
    pub breath_gasp_lerp: f32,
    /// `player_breath_hold_lerp`.
    pub breath_hold_lerp: f32,
    /// `mantle_enable`, `mantle_check_range`, `mantle_check_radius`,
    /// `mantle_check_angle` and `mantle_view_yawcap`.
    pub mantle_enable: bool,
    pub mantle_check_range: f32,
    pub mantle_check_radius: f32,
    pub mantle_check_angle: f32,
    pub mantle_view_yawcap: f32,
    /// The mantle clips; without them no mantle starts. The default takes
    /// what [`mantle::install`] kept.
    pub mantle_anims: Option<&'static mantle::MantleAnims>,
    /// The shellshock slots (`ps.shellshockIndex`, bit `index`) whose
    /// record sets `bg_shock_movement` (`crate::shock::movement_bits`):
    /// under `PMF_SHELLSHOCKED` they walk at 0.4 of the speed.
    pub shock_slows: u16,
    /// `player_meleeChargeFriction` (1200): the lunge's friction, which
    /// also sets its speed and length (cod4-pmove.md 17).
    pub melee_charge_friction: f32,
    /// `player_burstFireCooldown` (seconds): a burst's wait.
    pub burst_fire_cooldown: f32,
    /// `bg_aimSpreadMoveSpeedThreshold`: the flat speed past which a move
    /// grows the hip spread.
    pub aim_spread_move_speed_threshold: f32,
    /// `perk_weapReloadMultiplier` and `perk_weapRateMultiplier`: Sleight
    /// of Hand's and Double Tap's clock divisors (cod4-combat.md 2.1).
    pub perk_weap_reload_multiplier: f32,
    pub perk_weap_rate_multiplier: f32,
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
            spectate_speed_scale: 1.0,
            view_pitch_up: 85.0,
            view_pitch_down: 85.0,
            prone_yawcap: 85.0,
            fall_damage_min_height: 128.0,
            fall_damage_max_height: 300.0,
            move_threshold: 10.0,
            footsteps_threshold: 0.0,
            sprint_time: 4.0,
            sprint_min_time: 1.0,
            sprint_recharge_pause: 0.0,
            sprint_speed_scale: 1.5,
            sprint_strafe_speed_scale: f32::from_bits(0x3f2a_c083),
            sprint_forward_minimum: 105,
            sprint_camera_bob: 0.5,
            dmgtimer_max_time: 750.0,
            dmgtimer_min_scale: 0.0,
            perk_sprint_multiplier: 2.0,
            breath_hold_time: 4.5,
            breath_gasp_time: 1.0,
            breath_gasp_scale: 4.5,
            breath_gasp_lerp: 6.0,
            breath_hold_lerp: 1.0,
            mantle_enable: true,
            mantle_check_range: 20.0,
            mantle_check_radius: f32::from_bits(0x3dcc_cccd),
            mantle_check_angle: 60.0,
            mantle_view_yawcap: 60.0,
            mantle_anims: mantle::installed(),
            shock_slows: 0,
            melee_charge_friction: 1200.0,
            burst_fire_cooldown: 0.2,
            aim_spread_move_speed_threshold: 11.0,
            perk_weap_reload_multiplier: 0.5,
            perk_weap_rate_multiplier: 0.75,
        }
    }
}

type Setter = fn(&mut Rules, f32);

/// Each dvar's field, held to the domain 1.7 registers it with.
const DVARS: [(&str, Setter); 45] = [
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
        r.jump_height = fguard::clamp(v, 0.0, 1000.0)
    }),
    ("jump_stepSize", |r, v| {
        r.jump_step_size = fguard::clamp(v, 0.0, 64.0)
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
    ("player_view_pitch_up", |r, v| {
        r.view_pitch_up = fguard::clamp(v, 0.0, 90.0)
    }),
    ("player_view_pitch_down", |r, v| {
        r.view_pitch_down = fguard::clamp(v, 0.0, 90.0)
    }),
    ("bg_fallDamageMinHeight", |r, v| {
        r.fall_damage_min_height = fguard::clamp(v, 1.0, f32::MAX)
    }),
    ("bg_fallDamageMaxHeight", |r, v| {
        r.fall_damage_max_height = fguard::clamp(v, 1.0, f32::MAX)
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
    ("player_sprintSpeedScale", |r, v| {
        r.sprint_speed_scale = fguard::clamp(v, 0.0, 5.0)
    }),
    ("player_sprintTime", |r, v| {
        r.sprint_time = fguard::clamp(v, 0.0, 12.8)
    }),
    ("player_sprintMinTime", |r, v| {
        r.sprint_min_time = fguard::clamp(v, 0.0, 12.8)
    }),
    ("player_sprintRechargePause", |r, v| {
        r.sprint_recharge_pause = fguard::clamp(v, 0.0, 9000.0)
    }),
    ("player_sprintStrafeSpeedScale", |r, v| {
        r.sprint_strafe_speed_scale = fguard::clamp(v, 0.0, 5000.0)
    }),
    ("player_sprintCameraBob", |r, v| {
        r.sprint_camera_bob = fguard::clamp(v, 0.0, 2.0)
    }),
    ("player_dmgtimer_maxTime", |r, v| {
        r.dmgtimer_max_time = fguard::clamp(v, 0.0, f32::MAX)
    }),
    ("player_meleeChargeFriction", |r, v| {
        r.melee_charge_friction = fguard::clamp(v, 1.0, 5000.0)
    }),
    ("player_dmgtimer_minScale", |r, v| {
        r.dmgtimer_min_scale = fguard::clamp(v, 0.0, 1.0)
    }),
    ("perk_sprintMultiplier", |r, v| {
        r.perk_sprint_multiplier = fguard::clamp(v, 0.0, f32::MAX)
    }),
    ("perk_weapReloadMultiplier", |r, v| {
        r.perk_weap_reload_multiplier = fguard::clamp(v, 0.0, 1.0)
    }),
    ("perk_weapRateMultiplier", |r, v| {
        r.perk_weap_rate_multiplier = fguard::clamp(v, 0.0, 1.0)
    }),
    ("player_burstFireCooldown", |r, v| {
        r.burst_fire_cooldown = fguard::clamp(v, 0.0, 60.0)
    }),
    ("bg_aimSpreadMoveSpeedThreshold", |r, v| {
        r.aim_spread_move_speed_threshold = fguard::clamp(v, 0.0, 300.0)
    }),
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
    ("player_breath_hold_time", |r, v| {
        r.breath_hold_time = fguard::clamp(v, 0.0, 30.0)
    }),
    ("player_breath_gasp_time", |r, v| {
        r.breath_gasp_time = fguard::clamp(v, 0.0, 30.0)
    }),
    ("player_breath_gasp_scale", |r, v| {
        r.breath_gasp_scale = fguard::clamp(v, 0.0, 50.0)
    }),
    ("player_breath_gasp_lerp", |r, v| {
        r.breath_gasp_lerp = fguard::clamp(v, 0.0, 50.0)
    }),
    ("player_breath_hold_lerp", |r, v| {
        r.breath_hold_lerp = fguard::clamp(v, 0.0, 50.0)
    }),
    ("jump_slowdownEnable", |r, v| {
        r.jump_slowdown_enable = v != 0.0
    }),
    ("mantle_enable", |r, v| r.mantle_enable = v != 0.0),
    ("player_sprintForwardMinimum", |r, v| {
        r.sprint_forward_minimum = (v as i32).clamp(0, 255)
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

    /// Every name moves one field and no two the same one; a value past the
    /// domain is held to it, junk changes nothing.
    #[test]
    fn each_dvar_sets_its_own_field_within_its_domain() {
        let base = Rules::default();
        let mut seen: Vec<(String, &str)> = Vec::new();
        for name in Rules::names() {
            // In every domain and no default, a flag's default flipped.
            let v = match name {
                "mantle_enable" | "jump_slowdownEnable" => 0.0,
                "player_sprintForwardMinimum"
                | "player_meleeChargeFriction"
                | "bg_fallDamageMinHeight"
                | "bg_fallDamageMaxHeight" => 7.0,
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
        r.set("jump_height", 5000.0);
        r.set("mantle_view_yawcap", -5.0);
        assert_eq!((r.jump_height, r.mantle_view_yawcap), (1000.0, 0.0));
    }
}
