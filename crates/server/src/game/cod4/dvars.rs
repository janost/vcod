//! The game's int, float and bool dvars vcod reads or mirrors, as 1.7's
//! `G_InitGame` registers them (`tools/re/cod4_dvars.py` on `cod4_lnxded`,
//! cod4-pmove.md 12): name, default, domain, flags. 0x80 is cheat
//! protected, 0x100 mirrored to the clients (`cod4::oob::MIRRORED` holds
//! that set).

use crate::cvars::{Cvars, Domain, dvar_flag};

const DVARS: &[(&str, &str, Domain, u16)] = &[
    ("jump_height", "39", Domain::Float(0.0, 1000.0), 0x180),
    ("jump_stepSize", "18", Domain::Float(0.0, 64.0), 0x180),
    ("jump_slowdownEnable", "1", Domain::Bool, 0x180),
    (
        "jump_ladderPushVel",
        "128",
        Domain::Float(0.0, 1024.0),
        0x180,
    ),
    ("jump_spreadAdd", "64", Domain::Float(0.0, 512.0), 0x180),
    ("mantle_enable", "1", Domain::Bool, 0x180),
    ("mantle_debug", "0", Domain::Bool, 0x180),
    ("mantle_check_range", "20", Domain::Float(0.0, 128.0), 0x180),
    (
        "mantle_check_radius",
        "0.1",
        Domain::Float(0.0, 15.0),
        0x180,
    ),
    ("mantle_check_angle", "60", Domain::Float(0.0, 180.0), 0x180),
    ("mantle_view_yawcap", "60", Domain::Float(0.0, 180.0), 0x180),
    (
        "player_view_pitch_up",
        "85",
        Domain::Float(0.0, 90.0),
        0x180,
    ),
    (
        "player_view_pitch_down",
        "85",
        Domain::Float(0.0, 90.0),
        0x180,
    ),
    (
        "player_lean_shift_left",
        "5",
        Domain::Float(0.0, 20.0),
        0x180,
    ),
    (
        "player_lean_shift_right",
        "9",
        Domain::Float(0.0, 20.0),
        0x180,
    ),
    (
        "player_lean_shift_crouch_left",
        "4",
        Domain::Float(0.0, 20.0),
        0x180,
    ),
    (
        "player_lean_shift_crouch_right",
        "15",
        Domain::Float(0.0, 20.0),
        0x180,
    ),
    (
        "player_lean_rotate_left",
        "0.8",
        Domain::Float(0.0, 3.0),
        0x180,
    ),
    (
        "player_lean_rotate_right",
        "0.4",
        Domain::Float(0.0, 3.0),
        0x180,
    ),
    (
        "player_lean_rotate_crouch_left",
        "0.8",
        Domain::Float(0.0, 3.0),
        0x180,
    ),
    (
        "player_lean_rotate_crouch_right",
        "0.3",
        Domain::Float(0.0, 3.0),
        0x180,
    ),
    ("bg_ladder_yawcap", "100", Domain::Float(0.0, 360.0), 0x180),
    ("bg_prone_yawcap", "85", Domain::Float(0.0, 360.0), 0x180),
    (
        "bg_foliagesnd_minspeed",
        "40",
        Domain::Float(0.0, f32::MAX),
        0x180,
    ),
    (
        "bg_foliagesnd_maxspeed",
        "180",
        Domain::Float(0.0, f32::MAX),
        0x180,
    ),
    (
        "bg_foliagesnd_slowinterval",
        "1500",
        Domain::Int(0, i32::MAX),
        0x180,
    ),
    (
        "bg_foliagesnd_fastinterval",
        "500",
        Domain::Int(0, i32::MAX),
        0x180,
    ),
    (
        "bg_foliagesnd_resetinterval",
        "500",
        Domain::Int(0, i32::MAX),
        0x180,
    ),
    (
        "bg_fallDamageMinHeight",
        "128",
        Domain::Float(1.0, f32::MAX),
        0x188,
    ),
    (
        "bg_fallDamageMaxHeight",
        "300",
        Domain::Float(1.0, f32::MAX),
        0x188,
    ),
    ("inertiaMax", "50", Domain::Float(0.0, 1000.0), 0x180),
    ("inertiaDebug", "0", Domain::Bool, 0x180),
    ("inertiaAngle", "0", Domain::Float(-1.0, 1.0), 0x180),
    ("friction", "5.5", Domain::Float(0.0, 100.0), 0x180),
    ("stopspeed", "100", Domain::Float(0.0, 1000.0), 0x180),
    ("bg_bobMax", "8", Domain::Float(0.0, 36.0), 0x180),
    (
        "bg_aimSpreadMoveSpeedThreshold",
        "11",
        Domain::Float(0.0, 300.0),
        0x180,
    ),
    (
        "bg_maxGrenadeIndicatorSpeed",
        "20",
        Domain::Float(0.0, 1000.0),
        0x180,
    ),
    (
        "player_breath_hold_time",
        "4.5",
        Domain::Float(0.0, 30.0),
        0x180,
    ),
    (
        "player_breath_gasp_time",
        "1",
        Domain::Float(0.0, 30.0),
        0x180,
    ),
    (
        "player_breath_fire_delay",
        "0",
        Domain::Float(0.0, 30.0),
        0x180,
    ),
    (
        "player_breath_gasp_scale",
        "4.5",
        Domain::Float(0.0, 50.0),
        0x180,
    ),
    (
        "player_breath_hold_lerp",
        "1",
        Domain::Float(0.0, 50.0),
        0x180,
    ),
    (
        "player_breath_gasp_lerp",
        "6",
        Domain::Float(0.0, 50.0),
        0x180,
    ),
    (
        "player_breath_snd_lerp",
        "2",
        Domain::Float(0.0, 100.0),
        0x180,
    ),
    (
        "player_breath_snd_delay",
        "1",
        Domain::Float(0.0, 2.0),
        0x180,
    ),
    ("player_scopeExitOnDamage", "0", Domain::Bool, 0x180),
    ("player_adsExitDelay", "0", Domain::Int(0, 1000), 0x180),
    ("player_debugHealth", "0", Domain::Bool, 0x180),
    (
        "player_moveThreshhold",
        "10",
        Domain::Float(1e-8, 20.0),
        0x1c0,
    ),
    (
        "player_footstepsThreshhold",
        "0",
        Domain::Float(0.0, 50000.0),
        0x1c0,
    ),
    (
        "player_strafeSpeedScale",
        "0.8",
        Domain::Float(0.0, 20.0),
        0x180,
    ),
    (
        "player_backSpeedScale",
        "0.7",
        Domain::Float(0.0, 20.0),
        0x180,
    ),
    (
        "player_strafeAnimCosAngle",
        "0.5",
        Domain::Float(0.0, 1.0),
        0x180,
    ),
    (
        "player_spectateSpeedScale",
        "1",
        Domain::Float(0.0, 20.0),
        0x180,
    ),
    (
        "player_sprintForwardMinimum",
        "105",
        Domain::Int(0, 255),
        0x100,
    ),
    (
        "player_sprintSpeedScale",
        "1.5",
        Domain::Float(0.0, 5.0),
        0x180,
    ),
    ("player_sprintTime", "4", Domain::Float(0.0, 12.8), 0x180),
    ("player_sprintMinTime", "1", Domain::Float(0.0, 12.8), 0x180),
    (
        "player_sprintRechargePause",
        "0",
        Domain::Float(0.0, 9000.0),
        0x180,
    ),
    (
        "player_sprintStrafeSpeedScale",
        "0.667",
        Domain::Float(0.0, 5000.0),
        0x180,
    ),
    (
        "player_sprintCameraBob",
        "0.5",
        Domain::Float(0.0, 2.0),
        0x180,
    ),
    ("player_turnAnims", "0", Domain::Bool, 0x180),
    (
        "player_dmgtimer_timePerPoint",
        "100",
        Domain::Float(0.0, f32::MAX),
        0x180,
    ),
    (
        "player_dmgtimer_maxTime",
        "750",
        Domain::Float(0.0, f32::MAX),
        0x180,
    ),
    (
        "player_dmgtimer_minScale",
        "0",
        Domain::Float(0.0, 1.0),
        0x180,
    ),
    (
        "player_dmgtimer_stumbleTime",
        "500",
        Domain::Int(0, 2000),
        0x180,
    ),
    (
        "player_dmgtimer_flinchTime",
        "500",
        Domain::Int(0, 2000),
        0x180,
    ),
    ("player_meleeRange", "64", Domain::Float(0.0, 1000.0), 0x80),
    ("player_meleeWidth", "10", Domain::Float(0.0, 1000.0), 0x80),
    ("player_meleeHeight", "10", Domain::Float(0.0, 1000.0), 0x80),
    (
        "player_meleeChargeFriction",
        "1200",
        Domain::Float(1.0, 5000.0),
        0x80,
    ),
    (
        "player_burstFireCooldown",
        "0.2",
        Domain::Float(0.0, 60.0),
        0x80,
    ),
    (
        "perk_weapReloadMultiplier",
        "0.5",
        Domain::Float(0.0, 1.0),
        0x80,
    ),
    (
        "perk_weapRateMultiplier",
        "0.75",
        Domain::Float(0.0, 1.0),
        0x80,
    ),
    (
        "perk_bulletPenetrationMultiplier",
        "2",
        Domain::Float(0.0, 30.0),
        0x80,
    ),
    (
        "perk_parabolicRadius",
        "400",
        Domain::Float(0.0, f32::MAX),
        0x80,
    ),
    (
        "perk_parabolicAngle",
        "180",
        Domain::Float(0.0, 180.0),
        0x80,
    ),
    (
        "perk_sprintMultiplier",
        "2",
        Domain::Float(0.0, f32::MAX),
        0x80,
    ),
    (
        "g_minGrenadeDamageSpeed",
        "400",
        Domain::Float(0.0, f32::MAX),
        0x80,
    ),
    (
        "player_throwbackInnerRadius",
        "90",
        Domain::Float(0.0, f32::MAX),
        0x80,
    ),
    (
        "player_throwbackOuterRadius",
        "160",
        Domain::Float(0.0, f32::MAX),
        0x80,
    ),
    (
        "player_MGUseRadius",
        "128",
        Domain::Float(0.0, f32::MAX),
        0x80,
    ),
    ("bullet_penetrationEnabled", "1", Domain::Bool, 0x80),
    (
        "bullet_penetrationMinFxDist",
        "30",
        Domain::Float(0.0, 1024.0),
        0x80,
    ),
    (
        "g_mantleBlockTimeBuffer",
        "500",
        Domain::Int(0, 60000),
        0x80,
    ),
    ("g_useholdspawndelay", "500", Domain::Int(0, 1000), 0x81),
    ("g_compassShowEnemies", "0", Domain::Bool, 0x84),
];

/// `G_InitGame`'s registrations over `cvars`. The first clamps a value the
/// command line set into the domain ([`Cvars::constrain`]); each one, so
/// each level, puts a cheat protected dvar back to its default while
/// `sv_cheats` is 0 (0x81a129b..0x81a12ae, 0x81a14a3), where CoD2's later
/// ones keep it.
pub fn register(cvars: &mut Cvars) {
    let cheats = vcod_common::text::atoi(cvars.get("sv_cheats")) != 0;
    for &(name, default, domain, flags) in DVARS {
        cvars.register_domain(name, default, domain, flags);
        if flags & dvar_flag::CHEAT != 0 && !cheats && cvars.get(name) != default {
            cvars.set(name, default);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every dvar pmove reads is registered, at the value and in the domain
    /// `Rules` has.
    #[test]
    fn the_registered_defaults_are_the_rules() {
        use vcod_cod4::pmove::Rules;
        let mut cv = Cvars::new();
        register(&mut cv);
        for name in Rules::names() {
            let (_, default, domain, _) = DVARS.iter().find(|d| d.0 == name).expect(name);
            let mut r = Rules::default();
            r.set(name, vcod_common::text::atof(default) as f32);
            assert_eq!(r, Rules::default(), "{name}");
            if let Domain::Float(lo, hi) = *domain {
                let held = [lo, hi].map(|v| {
                    let mut r = Rules::default();
                    r.set(name, v);
                    r
                });
                let past = [f32::MIN, f32::MAX].map(|v| {
                    let mut r = Rules::default();
                    r.set(name, v);
                    r
                });
                assert_eq!(past, held, "{name}");
            }
        }
    }

    /// A script's write holds until the next level's registration, which
    /// puts a cheat protected dvar back while `sv_cheats` is 0.
    #[test]
    fn a_level_puts_the_cheat_dvars_back() {
        for (cheats, kept) in [("0", "39"), ("1", "64")] {
            let mut cv = Cvars::new();
            cv.set("sv_cheats", cheats);
            register(&mut cv);
            cv.set("jump_height", "64");
            cv.set("player_sprintForwardMinimum", "50");
            register(&mut cv);
            assert_eq!(cv.get("jump_height"), kept);
            assert_eq!(cv.get("player_sprintForwardMinimum"), "50");
        }
    }
}
