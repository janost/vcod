//! Cvar and level-state builtins: reads and writes `GameHost::cvars`, plus
//! the handful of level-clock and no-op builtins `dm.gsc`'s bootstrap calls
//! alongside them. Coercion answers (`atoi`/`atof`, case folding) come from
//! `probe_cvar`'s retail capture.

use crate::cvars::Domain;
use crate::game::host::{GameHost, LevelLatch};
use vcod_gsc::{Cx, ErrorKind, Target, Value};

use super::Builtin;

pub const NAMES: &[(&str, Builtin)] = &[
    ("getcvar", get_cvar),
    ("getcvarint", get_cvar_int),
    ("getcvarfloat", get_cvar_float),
    ("setcvar", set_cvar),
    ("makecvarserverinfo", make_cvar_server_info),
    ("gettime", get_time),
    ("resettimeout", reset_timeout),
    ("setarchive", set_archive),
    ("exitlevel", exit_level),
    ("map_restart", map_restart),
    ("setclientnamemode", set_client_name_mode),
];

/// C `atoi` as the Linux servers read it (`strtol`).
pub(crate) use vcod_common::text::atoi;

/// C `atof` ([`vcod_common::text::atof`]) stored as a float.
pub fn atof(s: &str) -> f32 {
    vcod_common::text::atof(s) as f32
}

/// `getCvar(name)`: an empty string for a name that is not set, which is
/// what retail's `Cvar_VariableString` returns for an unregistered cvar.
pub fn get_cvar(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let Some(Value::String(name)) = args.first() else {
        return Err(ErrorKind::BadType("getCvar takes a cvar name"));
    };
    let name = *name;
    let text = cx.resolve(name).to_string();
    let value = host.cvars.get(&text).to_string();
    Ok(Value::String(cx.intern_exact(&value)))
}

/// `getCvarInt(name)`: `atoi` on the cvar's string value, 0 for an unset
/// name (`probe_cvar`'s `cvar_int_of_empty`).
pub fn get_cvar_int(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let Some(Value::String(name)) = args.first() else {
        return Err(ErrorKind::BadType("getCvarInt takes a cvar name"));
    };
    let text = cx.resolve(*name).to_string();
    Ok(Value::Int(atoi(host.cvars.get(&text))))
}

/// `getCvarFloat(name)`: `atof` on the cvar's string value.
pub fn get_cvar_float(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let Some(Value::String(name)) = args.first() else {
        return Err(ErrorKind::BadType("getCvarFloat takes a cvar name"));
    };
    let text = cx.resolve(*name).to_string();
    Ok(Value::Float(atof(host.cvars.get(&text))))
}

/// `setCvar(name, value)`: renders the value through `Cx::format_number`,
/// not Rust's own formatter, so a float renders the way `%g` does.
/// `dm.gsc` calls `setCvar("scr_allow_vote", level.allowvote)` with an int
/// and `updateScriptCvars` writes floats; both go through the same
/// renderer `println` and `setCullFog` use. A localized key renders the way
/// `setClientCvar`'s does, `KEY\x15`: `_teams::scoreboard`'s
/// `setcvar("g_TeamName_Allies", &"MPSCRIPT_AMERICAN")` reaches the
/// gamestate as `MPSCRIPT_AMERICAN\x15`
/// (`tests/fixtures/configstrings/mp_carentan-sd.txt`, slots 223 and 224).
/// On 1.5, UO, CoD2 and CoD4 a true third argument also marks the cvar
/// serverinfo, after the set, until the next level load
/// ([`crate::cvars::flag::SCRIPT_SERVERINFO`]; CoD2's load clears only
/// some, cod2-protocol.md 15.4.1.5; CoD4's `setDvar`, cod4-handshake.md
/// 2.1).
pub fn set_cvar(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let (Some(Value::String(name)), Some(&value)) = (args.first(), args.get(1)) else {
        return Err(ErrorKind::BadType("setCvar takes a name and a value"));
    };
    let name = cx.resolve(*name).to_string();
    // A script cannot move the file roots `writeconfig`, `exec` and
    // `games_mp.log` resolve under.
    if crate::cvars::is_file_root(&name) {
        log::warn!("setCvar: {name} is write protected");
        return Ok(Value::Undefined);
    }
    let rendered = match value {
        Value::Localized(_) => super::message::construct(host, cx, &[value]),
        _ => cx
            .format_number(value)
            .ok_or(ErrorKind::BadType("setCvar takes a renderable value"))?,
    };
    let color = host
        .profile
        .color_dvars
        .iter()
        .any(|c| c.eq_ignore_ascii_case(&name));
    let rendered = if color {
        cod2_color(cx, &rendered)
    } else {
        rendered
    };
    let info = match args.get(2) {
        Some(v) if host.profile.setcvar_serverinfo => v.as_bool()?,
        _ => false,
    };
    host.cvars.set(&name, &rendered);
    if info {
        host.cvars
            .add_flags(&name, crate::cvars::flag::SCRIPT_SERVERINFO);
    }
    Ok(Value::Undefined)
}

/// The colour dvars the CoD2 game registers (`g_TeamColor_*`, 0x81084a4
/// through 0x80b4300, the colour register).
pub(crate) const COD2_COLOR_DVARS: &[&str] = &["g_TeamColor_Allies", "g_TeamColor_Axis"];

/// The int, float and bool dvars the CoD2 game registers, in its call
/// order: `G_InitGame`'s (0x81084c1..0x8108ddc) and then
/// `BG_RegisterDvars`' (0x80de830, called at 0x8108de6). Name, default,
/// domain, flags (`tools/re/cod2_dvars.py`, cod2-protocol.md 15.4.1). The
/// engine's own (`sv_cheats`, `sv_maxclients`, `dedicated`) are left to
/// `cod2::oob`.
pub(crate) const COD2_DVARS: &[(&str, &str, Domain, u16)] = &[
    ("g_synchronousClients", "0", Domain::Bool, 0x1008),
    ("g_logSync", "0", Domain::Bool, 0x1001),
    ("g_speed", "190", Domain::Int(i32::MIN, i32::MAX), 0x1000),
    ("g_gravity", "800", Domain::Float(1.0, f32::MAX), 0x1000),
    (
        "g_knockback",
        "1000",
        Domain::Float(-f32::MAX, f32::MAX),
        0x1000,
    ),
    ("g_weaponAmmoPools", "0", Domain::Bool, 0x1000),
    ("g_maxDroppedWeapons", "16", Domain::Int(1, 32), 0x1000),
    ("g_inactivity", "0", Domain::Int(0, i32::MAX), 0x1000),
    ("g_debugDamage", "0", Domain::Bool, 0x1080),
    ("g_debugBullets", "0", Domain::Int(-3, 6), 0x1080),
    (
        "g_playerCollisionEjectSpeed",
        "25",
        Domain::Int(0, 32000),
        0x1001,
    ),
    (
        "g_dropForwardSpeed",
        "10",
        Domain::Float(0.0, 1000.0),
        0x1001,
    ),
    (
        "g_dropUpSpeedBase",
        "10",
        Domain::Float(0.0, 1000.0),
        0x1001,
    ),
    ("g_dropUpSpeedRand", "5", Domain::Float(0.0, 1000.0), 0x1001),
    (
        "g_clonePlayerMaxVelocity",
        "80",
        Domain::Float(0.0, f32::MAX),
        0x1001,
    ),
    ("voice_global", "0", Domain::Bool, 0x1001),
    ("voice_localEcho", "0", Domain::Bool, 0x1001),
    ("voice_deadChat", "0", Domain::Bool, 0x1001),
    ("g_allowVote", "1", Domain::Bool, 0x1000),
    ("g_listEntity", "0", Domain::Bool, 0x1000),
    ("g_deadChat", "0", Domain::Bool, 0x1001),
    (
        "g_voiceChatTalkingDuration",
        "500",
        Domain::Int(0, 10000),
        0x1001,
    ),
    ("g_smoothClients", "1", Domain::Bool, 0x1000),
    ("g_antilag", "1", Domain::Bool, 0x1005),
    ("g_oldVoting", "1", Domain::Bool, 0x1001),
    (
        "g_voteAbstainWeight",
        "0.5",
        Domain::Float(0.0, 1.0),
        0x1001,
    ),
    ("g_no_script_spam", "0", Domain::Bool, 0x1000),
    ("g_debugLocDamage", "0", Domain::Bool, 0x1080),
    (
        "g_friendlyfireDist",
        "256",
        Domain::Float(0.0, 15000.0),
        0x1080,
    ),
    (
        "g_friendlyNameDist",
        "15000",
        Domain::Float(0.0, 15000.0),
        0x1080,
    ),
    (
        "player_meleeRange",
        "64",
        Domain::Float(0.0, 1000.0),
        0x1080,
    ),
    (
        "player_meleeWidth",
        "10",
        Domain::Float(0.0, 1000.0),
        0x1080,
    ),
    (
        "player_meleeHeight",
        "10",
        Domain::Float(0.0, 1000.0),
        0x1080,
    ),
    ("g_dumpAnims", "-1", Domain::Int(-1, 1023), 0x1080),
    ("g_useholdtime", "0", Domain::Int(0, i32::MAX), 0x1000),
    ("g_useholdspawndelay", "1", Domain::Int(0, 10), 0x1081),
    (
        "g_mantleBlockTimeBuffer",
        "500",
        Domain::Int(0, 60000),
        0x1080,
    ),
    ("jump_height", "39", Domain::Float(0.0, 128.0), 0x1180),
    ("jump_stepSize", "18", Domain::Float(0.0, 64.0), 0x1180),
    ("jump_slowdownEnable", "1", Domain::Bool, 0x1180),
    (
        "jump_ladderPushVel",
        "128",
        Domain::Float(0.0, 1024.0),
        0x1180,
    ),
    ("jump_spreadAdd", "64", Domain::Float(0.0, 512.0), 0x1180),
    ("mantle_enable", "1", Domain::Bool, 0x1180),
    ("mantle_debug", "0", Domain::Bool, 0x1180),
    (
        "mantle_check_range",
        "20",
        Domain::Float(0.0, 128.0),
        0x1180,
    ),
    (
        "mantle_check_radius",
        "0.1",
        Domain::Float(0.0, 15.0),
        0x1180,
    ),
    (
        "mantle_check_angle",
        "60",
        Domain::Float(0.0, 180.0),
        0x1180,
    ),
    (
        "mantle_view_yawcap",
        "60",
        Domain::Float(0.0, 180.0),
        0x1180,
    ),
    (
        "player_view_pitch_up",
        "85",
        Domain::Float(0.0, 90.0),
        0x1180,
    ),
    (
        "player_view_pitch_down",
        "85",
        Domain::Float(0.0, 90.0),
        0x1180,
    ),
    ("bg_ladder_yawcap", "100", Domain::Float(0.0, 360.0), 0x1180),
    ("bg_prone_yawcap", "85", Domain::Float(0.0, 360.0), 0x1180),
    (
        "bg_foliagesnd_minspeed",
        "40",
        Domain::Float(0.0, f32::MAX),
        0x1180,
    ),
    (
        "bg_foliagesnd_maxspeed",
        "180",
        Domain::Float(0.0, f32::MAX),
        0x1180,
    ),
    (
        "bg_foliagesnd_slowinterval",
        "1500",
        Domain::Int(0, i32::MAX),
        0x1180,
    ),
    (
        "bg_foliagesnd_fastinterval",
        "500",
        Domain::Int(0, i32::MAX),
        0x1180,
    ),
    (
        "bg_foliagesnd_resetinterval",
        "500",
        Domain::Int(0, i32::MAX),
        0x1180,
    ),
    (
        "bg_fallDamageMinHeight",
        "256",
        Domain::Float(1.0, f32::MAX),
        0x1188,
    ),
    (
        "bg_fallDamageMaxHeight",
        "480",
        Domain::Float(1.0, f32::MAX),
        0x1188,
    ),
    ("inertiaMax", "50", Domain::Float(0.0, 1000.0), 0x1180),
    ("inertiaDebug", "0", Domain::Bool, 0x1180),
    ("inertiaAngle", "0", Domain::Float(-1.0, 1.0), 0x1180),
    ("friction", "5.5", Domain::Float(0.0, 100.0), 0x1180),
    ("stopspeed", "100", Domain::Float(0.0, 1000.0), 0x1180),
    ("bg_swingSpeed", "0.2", Domain::Float(0.0, 1.0), 0x1080),
    (
        "bg_bobAmplitudeStanding",
        "0.007",
        Domain::Float(0.0, 1.0),
        0x1180,
    ),
    (
        "bg_bobAmplitudeDucked",
        "0.0075",
        Domain::Float(0.0, 1.0),
        0x1180,
    ),
    (
        "bg_bobAmplitudeProne",
        "0.03",
        Domain::Float(0.0, 1.0),
        0x1180,
    ),
    ("bg_bobMax", "8", Domain::Float(0.0, 36.0), 0x1180),
    (
        "bg_aimSpreadMoveSpeedThreshold",
        "11",
        Domain::Float(0.0, 300.0),
        0x1180,
    ),
    (
        "player_breath_hold_time",
        "4.5",
        Domain::Float(0.0, 30.0),
        0x1180,
    ),
    (
        "player_breath_gasp_time",
        "1",
        Domain::Float(0.0, 30.0),
        0x1180,
    ),
    (
        "player_breath_fire_delay",
        "0",
        Domain::Float(0.0, 30.0),
        0x1180,
    ),
    (
        "player_breath_gasp_scale",
        "4.5",
        Domain::Float(0.0, 50.0),
        0x1180,
    ),
    (
        "player_breath_hold_lerp",
        "4",
        Domain::Float(0.0, 50.0),
        0x1180,
    ),
    (
        "player_breath_gasp_lerp",
        "6",
        Domain::Float(0.0, 50.0),
        0x1180,
    ),
    (
        "player_breath_snd_lerp",
        "2",
        Domain::Float(0.0, 100.0),
        0x1180,
    ),
    (
        "player_breath_snd_delay",
        "1",
        Domain::Float(0.0, 2.0),
        0x1180,
    ),
    ("player_toggleBinoculars", "1", Domain::Bool, 0x1100),
    ("player_scopeExitOnDamage", "0", Domain::Bool, 0x1180),
    ("player_adsExitDelay", "0", Domain::Int(0, 1000), 0x1180),
    (
        "player_moveThreshhold",
        "10",
        Domain::Float(1e-08, 20.0),
        0x11c0,
    ),
    (
        "player_footstepsThreshhold",
        "0",
        Domain::Float(0.0, 50000.0),
        0x11c0,
    ),
    (
        "player_strafeSpeedScale",
        "0.8",
        Domain::Float(0.0, 20.0),
        0x1180,
    ),
    (
        "player_backSpeedScale",
        "0.7",
        Domain::Float(0.0, 20.0),
        0x1180,
    ),
    (
        "player_spectateSpeedScale",
        "2",
        Domain::Float(0.0, 20.0),
        0x1180,
    ),
    ("player_turnAnims", "0", Domain::Bool, 0x1180),
    (
        "player_dmgtimer_timePerPoint",
        "100",
        Domain::Float(0.0, f32::MAX),
        0x1180,
    ),
    (
        "player_dmgtimer_maxTime",
        "750",
        Domain::Float(0.0, f32::MAX),
        0x1180,
    ),
    (
        "player_dmgtimer_minScale",
        "0",
        Domain::Float(0.0, 1.0),
        0x1180,
    ),
    (
        "player_dmgtimer_stumbleTime",
        "500",
        Domain::Int(0, 2000),
        0x1180,
    ),
    (
        "player_dmgtimer_flinchTime",
        "500",
        Domain::Int(0, 2000),
        0x1180,
    ),
];

/// CoD4 1.7's colour dvars: every `g_ScoresColor_*` and `g_TeamColor_*`
/// the mirror carries. `_scoreboard.gsc`'s `setdvar("g_TeamColor_Allies",
/// "0.6 0.64 0.69")` reads `0.6 0.639216 0.690196 0` in `handshake-1.7.txt`,
/// CoD2's byte rule. VERIFIED live.
pub(crate) const COD4_COLOR_DVARS: &[&str] = &[
    "g_ScoresColor_Allies",
    "g_ScoresColor_Axis",
    "g_ScoresColor_EnemyTeam",
    "g_ScoresColor_Free",
    "g_ScoresColor_MyTeam",
    "g_ScoresColor_Spectator",
    "g_TeamColor_Allies",
    "g_TeamColor_Axis",
    "g_TeamColor_EnemyTeam",
    "g_TeamColor_Free",
    "g_TeamColor_MyTeam",
    "g_TeamColor_Spectator",
];

/// A colour dvar's value as CoD2 keeps it: four components, a missing one
/// 0, each stored as a byte and printed back `%g` of the byte over 255.
/// `setCvar("g_TeamColor_Allies", ".25 .25 .75")` reads back
/// `0.25098 0.25098 0.74902 0` on the wire, VERIFIED live; the rounding to
/// nearest is INFERRED from that (cod2-protocol.md 15.4).
fn cod2_color(cx: &Cx, value: &str) -> String {
    let mut parts = value
        .split_whitespace()
        .map(|w| w.parse::<f32>().unwrap_or(0.0));
    (0..4)
        .map(|_| {
            let byte = (parts.next().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).round();
            cx.format_number(Value::Float(byte / 255.0))
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `makeCvarServerInfo(name, default)`: flags the cvar into the 140/204
/// mirror, registering it with `default` only when it does not already
/// exist, which is what lets a command-line override survive
/// `_teams::initGlobalCvars`.
pub fn make_cvar_server_info(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let (Some(Value::String(name)), Some(&default)) = (args.first(), args.get(1)) else {
        return Err(ErrorKind::BadType(
            "makeCvarServerInfo takes a name and a default value",
        ));
    };
    let name = cx.resolve(*name).to_string();
    let default = cx.format_number(default).ok_or(ErrorKind::BadType(
        "makeCvarServerInfo takes a renderable default",
    ))?;
    host.cvars.make_server_info(&name, &default);
    Ok(Value::Undefined)
}

/// `getTime()`: `level.time` in milliseconds (0x5d088), not the script
/// clock a `wait` counts from (docs/research/cod11-gsc-language.md, "The
/// script clock").
pub fn get_time(
    host: &mut GameHost,
    _cx: &mut Cx,
    _recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    Ok(Value::Int(host.level_time_ms))
}

/// `resetTimeout()`: unmeasured no-op. No probe exercises it and nothing in
/// the corpus depends on a timeout it would reset.
pub fn reset_timeout(
    _host: &mut GameHost,
    _cx: &mut Cx,
    _recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    Ok(Value::Undefined)
}

/// `setarchive(on)` (`game.mp.i386.so` 0x5f704): the flag goes to the
/// engine (syscall 0x45), which keeps a frame archive for the killcam while
/// it is set (docs/research/cod11-spectator-follow.md, section 12).
pub fn set_archive(
    host: &mut GameHost,
    _cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    host.archive_on = match args.first() {
        Some(Value::Int(n)) => *n != 0,
        Some(Value::Float(f)) => *f != 0.0,
        _ => return Err(ErrorKind::BadType("setarchive takes a bool")),
    };
    Ok(Value::Undefined)
}

/// Who owns a client's name: `level+0x210` on retail, written only by
/// `setClientNameMode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ClientNameMode {
    /// `"auto_change"`, level+0x210 = 0: `ClientUserinfoChanged` (0x421eb)
    /// takes the name straight from the userinfo. The engine default.
    #[default]
    Auto,
    /// `"manual_change"`, level+0x210 = 1: the same branch is skipped and
    /// the name stays whatever script last set.
    Manual,
}

/// `setClientNameMode(mode)` (`game.mp.i386.so` 0x5f208). Retail resolves
/// the argument as a const string, matches it against `auto_change` and
/// `manual_change` (`scr_const+0xfc` and `+0xfe`, named by `GScr_LoadConsts`
/// 0x58550), stores 0 or 1 in `level+0x210`, and raises `Scr_Error("Unknown
/// mode")` on anything else.
///
/// `GameHost::client_name_mode` holds it. Retail's readers are
/// `ClientUserinfoChanged` (0x421eb) and the name-change path at 0x5ba99;
/// vcod's one reader is CoD4's userinfo change (cod4-gsc.md 12), so on
/// CoD1 and CoD2 the mode is stored and not read.
pub fn set_client_name_mode(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let Some(Value::String(mode)) = args.first() else {
        return Err(ErrorKind::BadType("setClientNameMode takes a mode string"));
    };
    // String values intern exactly, so this compares the spelling the script
    // wrote against retail's two const strings, which is the comparison
    // retail makes.
    host.client_name_mode = match cx.resolve(*mode) {
        "auto_change" => ClientNameMode::Auto,
        "manual_change" => ClientNameMode::Manual,
        _ => return Err(ErrorKind::BadType("setClientNameMode: unknown mode")),
    };
    Ok(Value::Undefined)
}

/// `exitLevel([savePersist])` (map-cycle doc, sections 1 and 2): the shared
/// one-shot latch, then `ExitLevel` itself: the queued `map_rotate`, both
/// team scores and every connected client's score back to 0, and the log
/// line. Nothing else: no intermission state, no camera and no timer.
pub fn exit_level(
    host: &mut GameHost,
    _cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    latch(host, LevelLatch::ExitLevel, args)?;
    host.console.push("map_rotate".to_string());
    host.team_scores = [0, 0];
    host.zero_client_scores();
    host.keep_script_line("ExitLevel: executed".to_string());
    // CoD4's `ExitLevel` (0x80b4585) writes the same line to games_mp.log.
    crate::game::cod4::log_printf(host, "ExitLevel: executed\n".to_string());
    Ok(Value::Undefined)
}

/// `map_restart([savePersist])` (map-cycle doc, section 1): the same latch
/// and the same optional argument, queueing the other console command.
pub fn map_restart(
    host: &mut GameHost,
    _cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    latch(host, LevelLatch::MapRestart, args)?;
    // CoD2's `GScr_MapRestart` (0x8116a3c) runs `fast_restart`, its
    // in-place restart; `map_restart` there is a full load
    // (cod2-map-cycle.md 1).
    host.console.push(host.profile.restart_command.to_string());
    Ok(Value::Undefined)
}

/// What the two share: the one-shot latch, whose error names whichever call
/// got there first, and `savePersist` off the optional first argument.
/// Retail reads it with `Scr_GetInt`, so a non-number is a script error.
fn latch(host: &mut GameHost, which: LevelLatch, args: &[Value]) -> Result<(), ErrorKind> {
    match host.level_latch {
        LevelLatch::None => {}
        LevelLatch::MapRestart => return Err(ErrorKind::BadType("map_restart already called")),
        LevelLatch::ExitLevel => return Err(ErrorKind::BadType("exitlevel already called")),
    }
    // The argument is read before the latch takes, so a call that raises
    // leaves the level able to end later; `Scr_GetInt` truncates a float
    // rather than testing it against zero.
    let save_persist = match args.first() {
        None => false,
        Some(Value::Int(i)) => *i != 0,
        Some(Value::Float(f)) => (*f as i32) != 0,
        Some(_) => return Err(ErrorKind::BadType("map_restart/exitLevel wants a number")),
    };
    host.level_latch = which;
    host.save_persist = save_persist;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::testing::fixture;
    use vcod_gsc::Host;

    /// `setClientNameMode` records retail's two modes and raises on anything
    /// else, the way `Scr_Error("Unknown mode")` does.
    #[test]
    fn setclientnamemode_records_the_mode_and_refuses_any_other() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let manual = Value::String(cx.intern_exact("manual_change"));
            set_client_name_mode(&mut host, cx, None, &[manual]).unwrap();
            assert_eq!(host.client_name_mode, ClientNameMode::Manual);
            let auto = Value::String(cx.intern_exact("auto_change"));
            set_client_name_mode(&mut host, cx, None, &[auto]).unwrap();
            assert_eq!(host.client_name_mode, ClientNameMode::Auto);
            let other = Value::String(cx.intern_exact("whenever"));
            assert!(set_client_name_mode(&mut host, cx, None, &[other]).is_err());
            assert_eq!(host.client_name_mode, ClientNameMode::Auto);
        });
    }

    /// The two level-ending builtins share one latch, take the same
    /// optional `savePersist` and queue different console lines
    /// (docs/research/cod11-map-cycle.md sections 1 and 2). The second call
    /// names whichever got there first, not the one being refused.
    #[test]
    fn map_restart_and_exitlevel_latch_once_and_stash_save_persist() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            map_restart(&mut host, cx, None, &[Value::Int(1)]).unwrap();
            assert_eq!(host.level_latch, LevelLatch::MapRestart);
            assert!(host.save_persist);
            assert_eq!(host.console, vec!["map_restart".to_string()]);
            // Both are refused now, and the message names the first call.
            let e = exit_level(&mut host, cx, None, &[]).unwrap_err();
            assert_eq!(e, ErrorKind::BadType("map_restart already called"));
            assert!(map_restart(&mut host, cx, None, &[]).is_err());
            // A refused call changes neither the flag nor the queue.
            assert!(host.save_persist);
            assert_eq!(host.console.len(), 1);
        });

        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            exit_level(&mut host, cx, None, &[Value::Int(0)]).unwrap();
            assert_eq!(host.level_latch, LevelLatch::ExitLevel);
            assert!(!host.save_persist);
            // `ExitLevel` queues the rotation, not a restart (section 2).
            assert_eq!(host.console, vec!["map_rotate".to_string()]);
            let e = map_restart(&mut host, cx, None, &[]).unwrap_err();
            assert_eq!(e, ErrorKind::BadType("exitlevel already called"));
        });
    }

    /// `ExitLevel`'s two passes and its log line (map-cycle doc, section 2):
    /// both team scores and every connected client's score back to 0, and
    /// no scoreboard pushed for it: the passes write the field rather
    /// than calling the setter, so the ranks stay clean.
    #[test]
    fn exitlevel_zeroes_the_team_scores_and_every_client_score() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 1, None).unwrap();
            let score = cx.intern_folded("score");
            host.set_field(cx, e, score, Value::Int(12)).unwrap();
            host.team_scores = [4, 7];
            host.ranks_dirty = false;

            exit_level(&mut host, cx, None, &[]).unwrap();

            assert_eq!(host.team_scores, [0, 0]);
            assert_eq!(host.get_field(cx, e, score), Value::Int(0));
            assert!(!host.ranks_dirty, "the outgoing level pushed a scoreboard");
            assert_eq!(
                host.script_log.last().map(String::as_str),
                Some("ExitLevel: executed")
            );
        });
    }

    /// No argument is `savePersist` 0, the same as an explicit zero, and a
    /// non-number is a script error where retail's `Scr_GetInt` raises one.
    #[test]
    fn save_persist_defaults_off_and_refuses_a_non_number() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            map_restart(&mut host, cx, None, &[]).unwrap();
            assert!(!host.save_persist);
        });
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let s = Value::String(cx.intern_exact("1"));
            assert!(exit_level(&mut host, cx, None, &[s]).is_err());
            assert_eq!(host.console.len(), 0);
            // The latch did not take, so the level can still end.
            assert_eq!(host.level_latch, LevelLatch::None);
            exit_level(&mut host, cx, None, &[Value::Int(1)]).unwrap();
            assert_eq!(host.level_latch, LevelLatch::ExitLevel);
            assert!(host.save_persist);
        });
        // `Scr_GetInt` truncates: 0.5 is 0, not "non-zero".
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            map_restart(&mut host, cx, None, &[Value::Float(0.5)]).unwrap();
            assert!(!host.save_persist);
        });
    }

    /// `getCvar` answers from the server's cvar table and returns an empty
    /// string for one that is not set, which is what retail does.
    #[test]
    fn getcvar_answers_from_the_server_and_empty_for_unknown() {
        let (mut vm, mut host) = fixture();
        host.cvars.set("scr_dm_scorelimit", "50");
        vm.with_cx(|cx| {
            let k = Value::String(cx.intern_exact("scr_dm_scorelimit"));
            match get_cvar(&mut host, cx, None, &[k]).unwrap() {
                Value::String(a) => assert_eq!(cx.resolve(a), "50"),
                v => panic!("{v:?}"),
            }
            let miss = Value::String(cx.intern_exact("no_such_cvar"));
            match get_cvar(&mut host, cx, None, &[miss]).unwrap() {
                Value::String(a) => assert_eq!(cx.resolve(a), ""),
                v => panic!("{v:?}"),
            }
        });
    }

    /// `getCvarInt`/`getCvarFloat` are `atoi`/`atof`: a non-numeric string is
    /// 0 and a numeric prefix parses, both measured by probe_cvar.
    #[test]
    fn getcvarint_and_getcvarfloat_are_atoi_and_atof() {
        let (mut vm, mut host) = fixture();
        host.cvars.set("probe_text", "abc");
        host.cvars.set("probe_trailing", "12abc");
        host.cvars.set("probe_third", "0.3333333333");
        vm.with_cx(|cx| {
            let k = |cx: &mut vcod_gsc::Cx, s: &str| Value::String(cx.intern_exact(s));
            let a = k(cx, "probe_text");
            assert_eq!(
                get_cvar_int(&mut host, cx, None, &[a]).unwrap(),
                Value::Int(0)
            );
            let b = k(cx, "probe_trailing");
            assert_eq!(
                get_cvar_int(&mut host, cx, None, &[b]).unwrap(),
                Value::Int(12)
            );
            let c = k(cx, "no_such_cvar");
            assert_eq!(
                get_cvar_int(&mut host, cx, None, &[c]).unwrap(),
                Value::Int(0)
            );
            let d = k(cx, "probe_third");
            assert_eq!(
                get_cvar_float(&mut host, cx, None, &[d]).unwrap(),
                // The probe set "0.3333333333"; this is that rounded to f32.
                Value::Float(0.333_333_34_f32)
            );
        });
    }

    /// `setCvar` renders a number through `Cx::format_number`, not Rust's
    /// formatter: `dm.gsc` calls `setCvar("scr_allow_vote", level.allowvote)`
    /// with an int, and `updateScriptCvars` writes floats.
    #[test]
    fn setcvar_renders_numbers_the_way_retail_does() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let name = Value::String(cx.intern_exact("scr_allow_vote"));
            set_cvar(&mut host, cx, None, &[name, Value::Int(1)]).unwrap();
            assert_eq!(host.cvars.get("scr_allow_vote"), "1");
            let third = Value::String(cx.intern_exact("probe_third"));
            set_cvar(&mut host, cx, None, &[third, Value::Float(1.0 / 3.0)]).unwrap();
            assert_eq!(host.cvars.get("probe_third"), "0.333333");
        });
    }

    /// A script's `setCvar` leaves the file roots alone, so a map cannot
    /// point `games_mp.log` outside the home path through `fs_homepath`.
    #[test]
    fn setcvar_leaves_the_file_roots_alone() {
        let (mut vm, mut host) = fixture();
        host.cvars.set("fs_homepath", "/srv/cod");
        vm.with_cx(|cx| {
            for root in ["fs_homepath", "FS_BASEPATH", "fs_game"] {
                let name = Value::String(cx.intern_exact(root));
                let to = Value::String(cx.intern_exact("/"));
                set_cvar(&mut host, cx, None, &[name, to]).unwrap();
            }
        });
        assert_eq!(host.cvars.get("fs_homepath"), "/srv/cod");
        assert_eq!(host.cvars.get("fs_basepath"), "");
        assert_eq!(host.cvars.get("fs_game"), "");
    }

    /// `makeCvarServerInfo` puts the cvar in the 140/204 mirror and leaves an
    /// existing value alone, which is what lets a command-line override
    /// survive `_teams::initGlobalCvars`.
    #[test]
    fn makecvarserverinfo_flags_without_overwriting() {
        let (mut vm, mut host) = fixture();
        host.cvars.set("scr_allow_fg42", "0");
        vm.with_cx(|cx| {
            let name = Value::String(cx.intern_exact("scr_allow_fg42"));
            let default = Value::String(cx.intern_exact("1"));
            make_cvar_server_info(&mut host, cx, None, &[name, default]).unwrap();
        });
        let mut cs = vec![String::new(); 2048];
        host.cvars.write_mirror(&mut cs).unwrap();
        assert_eq!(host.cvars.get("scr_allow_fg42"), "0");
        assert!(cs[140..=203].contains(&"scr_allow_fg42".to_string()));
    }
}
