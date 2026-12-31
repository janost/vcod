//! The game's int, float, two-float and bool dvars vcod reads or mirrors, as 1.7's
//! `G_InitGame` registers them (`tools/re/cod4_dvars.py` on `cod4_lnxded`,
//! cod4-pmove.md 12): name, default, domain, flags. 0x80 is cheat
//! protected, 0x100 mirrored to the clients (`cod4::oob::MIRRORED` holds
//! that set).

use crate::cvars::{Cvars, Domain, atof2, dvar_flag};
use vcod_cod4::pmove::Rules;

pub(crate) const DVARS: &[(&str, &str, Domain, u16)] = &[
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
    (
        "bg_bobAmplitudeSprinting",
        "0.02 0.014",
        Domain::Vec2(0.0, 1.0),
        0x180,
    ),
    (
        "bg_bobAmplitudeStanding",
        "0.007 0.007",
        Domain::Vec2(0.0, 1.0),
        0x1180,
    ),
    (
        "bg_bobAmplitudeDucked",
        "0.0075 0.0075",
        Domain::Vec2(0.0, 1.0),
        0x180,
    ),
    (
        "bg_bobAmplitudeProne",
        "0.02 0.005",
        Domain::Vec2(0.0, 1.0),
        0x180,
    ),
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
    ("player_sustainAmmo", "0", Domain::Bool, 0x80),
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
    ("bg_viewKickScale", "0.2", Domain::Float(0.0, 1.0), 0x80),
    ("bg_viewKickMin", "5", Domain::Float(0.0, 90.0), 0x80),
    ("bg_viewKickMax", "90", Domain::Float(0.0, 90.0), 0x80),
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
        "perk_weapSpreadMultiplier",
        "0.65",
        Domain::Float(0.0, 1.0),
        0x80,
    ),
    ("perk_extraBreath", "5", Domain::Float(0.0, f32::MAX), 0x80),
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
    ("g_synchronousClients", "0", Domain::Bool, 0x8),
    ("g_logSync", "0", Domain::Bool, 0x1),
    ("g_speed", "190", Domain::Int(i32::MIN, i32::MAX), 0),
    ("g_gravity", "800", Domain::Float(1.0, f32::MAX), 0),
    ("g_knockback", "1000", Domain::Float(-f32::MAX, f32::MAX), 0),
    ("g_maxDroppedWeapons", "16", Domain::Int(2, 32), 0),
    ("g_inactivity", "0", Domain::Int(0, i32::MAX), 0),
    ("bullet_penetrationEnabled", "1", Domain::Bool, 0x80),
    ("g_dropForwardSpeed", "10", Domain::Float(0.0, 1000.0), 0x1),
    ("g_dropUpSpeedBase", "10", Domain::Float(0.0, 1000.0), 0x1),
    ("g_dropUpSpeedRand", "5", Domain::Float(0.0, 1000.0), 0x1),
    (
        "g_dropHorzSpeedRand",
        "100",
        Domain::Float(0.0, 1000.0),
        0x1,
    ),
    (
        "g_clonePlayerMaxVelocity",
        "80",
        Domain::Float(0.0, f32::MAX),
        0x1,
    ),
    ("voice_global", "0", Domain::Bool, 0x1),
    ("voice_localEcho", "0", Domain::Bool, 0x1),
    ("voice_deadChat", "0", Domain::Bool, 0x1),
    ("g_allowVote", "1", Domain::Bool, 0),
    ("g_deadChat", "0", Domain::Bool, 0x1),
    (
        "g_voiceChatTalkingDuration",
        "500",
        Domain::Int(0, 10000),
        0x1,
    ),
    ("g_antilag", "1", Domain::Bool, 0x40),
    ("g_oldVoting", "1", Domain::Bool, 0x1),
    ("g_voteAbstainWeight", "0.5", Domain::Float(0.0, 1.0), 0x1),
    ("g_useholdtime", "0", Domain::Int(0, i32::MAX), 0),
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

/// `G_InitGame`'s registrations over `cvars`. Each one, so each level, puts
/// a cheat protected dvar back to its default while `sv_cheats` is 0
/// (0x81a129b..0x81a12ae, 0x81a14a3; cod4-handshake.md 14.5).
pub fn register(cvars: &mut Cvars) {
    let cheats = cvars.on("sv_cheats");
    for &(name, default, domain, flags) in DVARS {
        cvars.register_domain(name, default, domain, flags);
        if flags & dvar_flag::CHEAT != 0 && !cheats && cvars.get(name) != default {
            cvars.set(name, default);
        }
    }
}

/// What pmove reads off `cvars`.
pub(crate) fn rules(cvars: &Cvars) -> Rules {
    let mut rules = Rules::default();
    for name in Rules::names() {
        let v = cvars.get(name);
        if !v.is_empty() {
            rules.set(name, atof2(v));
        }
    }
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registered_defaults_are_the_rules() {
        let mut cv = Cvars::new();
        register(&mut cv);
        for name in Rules::names() {
            let (_, default, domain, _) = DVARS.iter().find(|d| d.0 == name).expect(name);
            let mut r = Rules::default();
            r.set(name, atof2(default));
            assert_eq!(r, Rules::default(), "{name}");
            let (lo, hi) = match *domain {
                Domain::Float(lo, hi) | Domain::Vec2(lo, hi) => (lo, hi),
                Domain::Int(lo, hi) => (lo as f32, hi as f32),
                Domain::Bool | Domain::Color => continue,
            };
            let of = |v: f32| {
                let mut r = Rules::default();
                r.set(name, [v; 2]);
                r
            };
            let held = [lo, hi].map(of);
            let past = [f32::MIN, f32::MAX].map(of);
            assert_eq!(past, held, "{name}");
        }
    }

    /// The registration puts it back while `sv_cheats` is 0.
    #[test]
    fn a_level_puts_the_cheat_dvars_back() {
        for (cheats, kept, bob) in [("0", "39", "0.007 0.007"), ("1", "64", "0.05 0.05")] {
            let mut cv = Cvars::new();
            cv.set("sv_cheats", cheats);
            register(&mut cv);
            cv.set("jump_height", "64");
            cv.set("bg_bobAmplitudeStanding", "0.05 0.05");
            cv.set("player_sprintForwardMinimum", "50");
            register(&mut cv);
            assert_eq!(cv.get("jump_height"), kept);
            assert_eq!(cv.get("bg_bobAmplitudeStanding"), bob);
            assert_eq!(cv.get("player_sprintForwardMinimum"), "50");
        }
    }
}
