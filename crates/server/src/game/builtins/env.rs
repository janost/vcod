//! Builtins that write map-wide engine state: fog and the ambient track.

use super::args::double;
use super::{Builtin, Recv, Ret};
use crate::game::host::GameHost;
use vcod_gsc::{Cx, ErrorKind, Value};

pub const NAMES: &[(&str, Builtin)] = &[
    ("setcullfog", set_cull_fog),
    ("setexpfog", set_exp_fog),
    ("ambientplay", ambient_play),
];

/// `setCullFog(near, far, r, g, b, transitionTime)`. The density behind the far distance selects
/// linear fog when it is 1 or more, and retail writes `1` there (protocol-1.1.md, "Constants worth
/// having").
fn set_cull_fog(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    if args.len() != 6 {
        return Err(ErrorKind::BadType("setCullFog takes six arguments"));
    }
    let a = floats(cx, args, "setCullFog needs numbers")?;
    write_fog(host, cx, [a[0], a[1], 1.0, a[2], a[3], a[4]], a[5])
}

/// `setExpFog(density, r, g, b, transitionTime)` (0x5b774; cod11-gametypes-re-bel.md 2): near 0 and
/// far 1 are constants, and a density below 1 selects exponential fog.
fn set_exp_fog(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    if args.len() != 5 {
        return Err(ErrorKind::BadType("setExpFog takes five arguments"));
    }
    let a = floats(cx, args, "setExpFog needs numbers")?;
    if !(a[0] > 0.0 && a[0] < 1.0) {
        return Err(ErrorKind::BadType(
            "setExpFog: distance must be greater than 0 and less than 1",
        ));
    }
    write_fog(host, cx, [0.0, 1.0, a[0], a[1], a[2], a[3]], a[4])
}

fn floats(cx: &Cx, args: &[Value], err: &'static str) -> Result<Vec<f32>, ErrorKind> {
    args.iter()
        .map(|a| super::args::float(cx, Some(a), err))
        .collect()
}

/// `G_setfog` (0x48fa4): `"%g %g %g %g %g %g %.0f"`, the transition in ms.
fn write_fog(host: &mut GameHost, cx: &Cx, head: [f32; 6], seconds: f32) -> Ret {
    if head[3..].iter().any(|c| !(0.0..=1.0).contains(c)) {
        return Err(ErrorKind::BadType(
            "red/green/blue color components must be in the range [0, 1]",
        ));
    }
    if seconds < 0.0 {
        return Err(ErrorKind::BadType("transition time must be >= 0 seconds"));
    }
    let mut parts: Vec<String> = head
        .iter()
        .map(|f| cx.format_number(Value::Float(*f)).expect("a float formats"))
        .collect();
    parts.push(format!("{:.0}", seconds * 1000.0));
    let slot = host.allocators.layout().fog;
    host.configstrings.set(slot, parts.join(" "));
    Ok(Value::Undefined)
}

/// `ambientPlay(alias [, fade])` (`GScr_AmbientPlay` 0x5adc4; cod11-sound-system.md, "Per gsc
/// call"). A restart re-sends slot 3 because `t` moves with the level clock (map-cycle doc 4.5).
fn ambient_play(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let slot = host.profile.spawn.ambient_slot;
    debug_assert!(
        host.configstrings.len() > slot,
        "configstring table shorter than the ambient slot"
    );
    if args.len() > 2 {
        return Err(ErrorKind::BadType(
            "USAGE: ambientPlay(alias_name, <fadetime>);",
        ));
    }
    let fade_ms = fade_ms(cx, args.get(1), "ambientPlay: fade time is a number")?;
    let Some(Value::String(a)) = args.first() else {
        return Err(ErrorKind::BadType("ambientPlay needs an alias"));
    };
    let alias = cx.resolve(*a);
    if alias.is_empty() {
        return Err(ErrorKind::BadType(
            "ambientPlay: alias name cannot be the empty string... use stop or fade version",
        ));
    }
    if fade_ms < 0 {
        return Err(ErrorKind::BadType("ambientPlay: fade time must be >= 0"));
    }
    let t = host.level_time_ms.wrapping_add(fade_ms);
    host.configstrings.set(slot, format!("n\\{alias}\\t\\{t}"));
    Ok(Value::Undefined)
}

/// `ambientStop([fade])` (CoD2 0x8114b14, CoD4 0x80c146c): the ambient configstring, its time alone.
pub(super) fn ambient_stop(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    if args.len() > 1 {
        return Err(ErrorKind::BadType("USAGE: ambientStop(<fadetime>);"));
    }
    let fade_ms = fade_ms(cx, args.first(), "ambientStop: fade time is a number")?;
    if fade_ms < 0 {
        return Err(ErrorKind::BadType("ambientStop: fade time must be >= 0"));
    }
    let slot = host.profile.spawn.ambient_slot;
    let t = host.level_time_ms.wrapping_add(fade_ms);
    host.configstrings.set(slot, format!("t\\{t}"));
    Ok(Value::Undefined)
}

/// A fade's seconds in ms, 0 without one.
fn fade_ms(cx: &Cx, v: Option<&Value>, usage: &'static str) -> Result<i32, ErrorKind> {
    match v {
        None => Ok(0),
        v => Ok((double(cx, v, usage)? * 1000.0 + 0.5) as i32),
    }
}
