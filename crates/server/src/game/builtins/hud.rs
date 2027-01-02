//! HUD element builtins: the allocators and the methods that write what no script field of a
//! `g_hudelems` record reaches (`crate::game::entity::HudState`). The wire side is
//! cod11-hud-protocol.md 5, the field table object model doc 3 and 9.

use super::args::{float, string_or_localized};
use crate::game::builtins::entity::entity_receiver;
use crate::game::entity::{FIRST_HUD_ELEM, HudState};
use crate::game::host::GameHost;
use crate::game::slot::ClientSlot;
use vcod_common::game::Game;
use vcod_common::net::flags::Team;
use vcod_gsc::{Cx, EntId, ErrorKind, Target, Value};

use super::{Builtin, Recv, Ret};

pub const NAMES: &[(&str, Builtin)] = &[
    ("newhudelem", new_hud_elem),
    ("newclienthudelem", new_client_hud_elem),
    ("newteamhudelem", new_team_hud_elem),
    ("settimer", set_timer),
    ("settimerup", set_timer_up),
    ("settenthstimer", set_tenths_timer),
    ("settenthstimerup", set_tenths_timer_up),
    ("setclock", set_clock),
    ("setclockup", set_clock_up),
    ("settext", set_text),
    ("setvalue", set_value),
    ("setshader", set_shader),
    ("reset", reset),
    ("destroy", destroy),
    ("scaleovertime", scale_over_time),
    ("fadeovertime", fade_over_time),
    ("moveovertime", move_over_time),
];

/// The `hudelem_t` type codes: the tag on the union its payload fields make
/// up, each the immediate its method stores at `+0x0`. 0 is a free record,
/// which is why a fresh element is `TEXT` and not 0.
mod elem_type {
    pub const TEXT: i32 = 1;
    pub const VALUE: i32 = 2;
    pub const SHADER: i32 = 3;
    pub const TIMER_DOWN: i32 = 4;
    pub const TIMER_UP: i32 = 5;
    pub const TENTHS_DOWN: i32 = 6;
    pub const TENTHS_UP: i32 = 7;
    pub const CLOCK_DOWN: i32 = 8;
    pub const CLOCK_UP: i32 = 9;
    /// CoD2's and CoD4's 3 to 5, which 1.1's shader and timers hold here (`cod2_elem_type`).
    pub const PLAYER_NAME: i32 = 14;
    pub const MAP_NAME: i32 = 15;
    pub const GAME_TYPE: i32 = 16;
}

/// The receiver a hudelem method carries. `HudElem_GetMethod` (0x4be38) is
/// only consulted for a HUD element, so a gentity receiver here is the type
/// error retail's own dispatch would raise by never finding the name.
pub(crate) fn hud_receiver(host: &GameHost, recv: Recv) -> Result<EntId, ErrorKind> {
    let id = entity_receiver(recv)?;
    if id.0 < FIRST_HUD_ELEM || host.ents.get(id).is_none() {
        return Err(ErrorKind::BadType("needs a HUD element receiver"));
    }
    Ok(id)
}

/// `newHudElem()` (0x4b184): the first free record, owned by `ENTITYNUM_NONE`, so every client is
/// sent it. An error with the pool full, as on retail.
pub fn new_hud_elem(host: &mut GameHost, cx: &mut Cx, _recv: Recv, _args: &[Value]) -> Ret {
    Ok(Value::Entity(
        host.ents.spawn_hud_elem(cx, host.profile.game)?,
    ))
}

/// `newClientHudElem(player)` (`GScr_NewClientHudElem` 0x4b298): the owner is the player's entity
/// number, so he alone is sent it.
pub fn new_client_hud_elem(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let Some(Value::Entity(id)) = args.first() else {
        return Err(ErrorKind::BadType("newClientHudElem takes a player"));
    };
    let Some(slot) = ClientSlot::of_entity(&host.ents, *id) else {
        return Err(ErrorKind::BadType("not a client"));
    };
    let owner = slot.index() as u32;
    let elem = host.ents.spawn_hud_elem(cx, host.profile.game)?;
    with_hud(host, elem, |h| h.owner = owner)?;
    Ok(Value::Entity(elem))
}

/// `newTeamHudElem(team)` (`GScr_NewTeamHudElem` 0x4b3d0): for the clients whose `clientState.team`
/// matches (clientstate-wire-format.md, "`team`"). A `none` client, every player under `dm`,
/// matches no team.
pub fn new_team_hud_elem(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let team = super::args::string(cx, args.first(), "newTeamHudElem takes a team name")?;
    let team = Team::from_script(&team)
        .filter(|t| *t != Team::None)
        .ok_or(ErrorKind::BadType("not a team name"))?;
    let elem = host.ents.spawn_hud_elem(cx, host.profile.game)?;
    with_hud(host, elem, |h| h.team = team.wire())?;
    Ok(Value::Entity(elem))
}

/// `<hudelem> setText(text)` (0x4c590, CoD4 0x808f7f6): element type 1 with the
/// `G_LocalizedStringIndex`. Like every payload method it clears what the other types use. CoD4
/// packs its argument (0x80c02aa), the others cast no number (`Scr_GetIString`).
pub fn set_text(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = hud_receiver(host, recv)?;
    let name = match args {
        [v, ..] if host.as_cod4().is_some() && *v != Value::Undefined => {
            super::message::construct(host, cx, &args[..1])?
        }
        [Value::String(a) | Value::Localized(a)] => cx.resolve(*a).to_string(),
        _ => return Err(ErrorKind::BadType("setText takes one string")),
    };
    let index =
        host.allocators
            .localized_index(&mut host.configstrings, &name, host.initializing)?;
    with_hud(host, id, |h| {
        h.clear_payload();
        h.elem_type = elem_type::TEXT;
        h.text = index;
    })?;
    Ok(Value::Undefined)
}

/// `<hudelem> setValue(number)` (0x4c684, method 8): type 2 with the float
/// at +0x64.
pub fn set_value(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = hud_receiver(host, recv)?;
    let [v] = args else {
        return Err(ErrorKind::BadType("setValue takes one number"));
    };
    let v = float(cx, Some(v), "setValue takes one number")?;
    with_hud(host, id, |h| {
        h.clear_payload();
        h.elem_type = elem_type::VALUE;
        h.value = v;
    })?;
    Ok(Value::Undefined)
}

/// `<hudelem> setPlayerNameString(player)` (CoD2 0x8103ea2, CoD4 0x808ea9e): the client's number in
/// `value`. An entity that is no client changes nothing.
pub fn set_player_name_string(host: &mut GameHost, _: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let id = hud_receiver(host, recv)?;
    let Some(&Value::Entity(p)) = a.first() else {
        return Ok(Value::Undefined);
    };
    if host.ents.get(p).is_none_or(|e| e.client.is_none()) {
        return Ok(Value::Undefined);
    }
    with_hud(host, id, |h| {
        h.clear_payload();
        h.elem_type = elem_type::PLAYER_NAME;
        h.value = p.0 as f32;
    })?;
    Ok(Value::Undefined)
}

/// The configstrings the map's and the game type's elements draw.
fn name_slots(host: &GameHost) -> (usize, usize) {
    match host.profile.game {
        vcod_common::game::Game::Cod4 => (
            vcod_cod4::hud::CS_MAP_NAME.into(),
            vcod_cod4::hud::CS_GAME_TYPE.into(),
        ),
        _ => (
            vcod_cod2::net::protocol::CS_MAP_NAME,
            vcod_cod2::net::protocol::CS_GAME_TYPE,
        ),
    }
}

/// `<hudelem> setMapNameString(map)` (CoD2 0x8103fa4, CoD4 0x808e85a). A map the server lacks
/// changes nothing.
pub fn set_map_name_string(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let id = hud_receiver(host, recv)?;
    let map = super::args::string(cx, a.first(), "setMapNameString takes a map name")?;
    if !host.map_exists(&map) {
        return Ok(Value::Undefined);
    }
    host.configstrings.set(name_slots(host).0, &*map);
    with_hud(host, id, |h| {
        h.clear_payload();
        h.elem_type = elem_type::MAP_NAME;
    })?;
    Ok(Value::Undefined)
}

/// `<hudelem> setGameTypeString(gametype)` (CoD2 0x8103f14, CoD4 0x808e976): `value` is the
/// configstring's number. A gametype the server lacks changes nothing.
pub fn set_game_type_string(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let id = hud_receiver(host, recv)?;
    let name = super::args::string(cx, a.first(), "setGameTypeString takes a gametype")?;
    if host.gametype_name(&name).is_none() {
        return Ok(Value::Undefined);
    }
    let slot = name_slots(host).1;
    host.configstrings.set(slot, &*name);
    with_hud(host, id, |h| {
        h.clear_payload();
        h.elem_type = elem_type::GAME_TYPE;
        h.value = slot as f32;
    })?;
    Ok(Value::Undefined)
}

/// `<hudelem> setShader(name[, width, height])` (0x4b5b0): element type 3 with the `G_ShaderIndex`.
/// One parameter or three; with one the size is 0 (0x4b609).
pub fn set_shader(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = hud_receiver(host, recv)?;
    // UO's (0x52779) takes the texture coordinates too, 1.0 when absent.
    let uo = host.defs.proto.hud.fields > vcod_common::net::msg::hud_field::SCOORD;
    let (name, w, h, st) = match args {
        [name] => (name, 0, 0, (1.0, 1.0)),
        [name, w, h, rest @ ..] if rest.is_empty() || (uo && rest.len() == 2) => {
            let (Some(w), Some(h)) = (cx.as_int(*w), cx.as_int(*h)) else {
                return Err(ErrorKind::BadType("setShader takes a numeric size"));
            };
            let st = match rest {
                [s, t] => match (cx.as_float(*s), cx.as_float(*t)) {
                    (Some(s), Some(t)) => (s, t),
                    _ => return Err(ErrorKind::BadType("setShader takes numeric texcoords")),
                },
                _ => (1.0, 1.0),
            };
            (name, w, h, st)
        }
        _ => return Err(ErrorKind::BadType("setShader takes a name and a size")),
    };
    let name = string_or_localized(cx, Some(name), "setShader takes a shader name")?;
    let name = host.shader_name(&name);
    let index = host
        .allocators
        .shader_index(&mut host.configstrings, &name, host.initializing)?;
    with_hud(host, id, |s| {
        s.clear_payload();
        s.elem_type = elem_type::SHADER;
        s.shader = index;
        s.width = w;
        s.height = h;
        (s.scoord, s.tcoord) = st;
    })?;
    Ok(Value::Undefined)
}

/// `<hudelem> destroy()` (0x4c9d0): `ObjectTable::free` takes a number in the HUD range down
/// retail's `HudElem_Free` path, not `G_FreeEntity`'s.
pub fn destroy(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let id = hud_receiver(host, recv)?;
    if host.profile.hud_free_notifies_death {
        let death = cx.intern_exact("death");
        cx.notify(Target::Entity(id), death, Vec::new());
    }
    host.free_entity(id);
    Ok(Value::Undefined)
}

/// `<hudelem> reset()` (0x4c8c0): a new element's defaults over all but the client and the team it
/// is drawn for.
pub fn reset(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let id = hud_receiver(host, recv)?;
    let game = host.profile.game;
    with_hud(host, id, |h| {
        *h = HudState {
            owner: h.owner,
            team: h.team,
            ..h.renewed(game)
        }
    })?;
    if let Some(e) = host.ents.get_mut(id) {
        e.engine = crate::game::entity::hud_defaults(host.profile.game);
    }
    Ok(Value::Undefined)
}

/// Edits one record's [`HudState`]. The receiver check has already run, so
/// a record missing here is a bug rather than a script error.
pub(crate) fn with_hud(
    host: &mut GameHost,
    id: EntId,
    f: impl FnOnce(&mut HudState),
) -> Result<(), ErrorKind> {
    let Some(state) = host.ents.get_mut(id).and_then(|e| e.hud.as_mut()) else {
        return Err(ErrorKind::BadType("needs a HUD element receiver"));
    };
    f(state);
    Ok(())
}

/// `<hudelem> setTimer(seconds)` (0x4b8e4): a countdown to an absolute time. The ms round up
/// (0x4b942, so 0.0005 s is 1 ms), and a time not above zero is an error.
pub fn set_timer(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    set_any_timer(host, cx, recv, args, elem_type::TIMER_DOWN, true)
}

/// `setTimerUp` (0x4ba04): the one timer with no `> 0` check, so `bel.gsc`'s `setTimerUp(0)` starts
/// a clock at zero (cod11-gametypes-re-bel.md 5).
pub fn set_timer_up(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    set_any_timer(host, cx, recv, args, elem_type::TIMER_UP, false)
}

/// `setTenthsTimer` (0x4baf4, method 4): tenths of a second, counting down.
/// `dm.gsc`'s killcam clock is one.
pub fn set_tenths_timer(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    set_any_timer(host, cx, recv, args, elem_type::TENTHS_DOWN, true)
}

/// `setTenthsTimerUp` (0x4bc14, method 5).
pub fn set_tenths_timer_up(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    set_any_timer(host, cx, recv, args, elem_type::TENTHS_UP, true)
}

/// What the four timer methods share; the type code differs, which the
/// client reads as seconds or tenths, up or down, and so does whether a time
/// not above zero is refused.
fn set_any_timer(
    host: &mut GameHost,
    cx: &Cx,
    recv: Recv,
    args: &[Value],
    ty: i32,
    positive: bool,
) -> Ret {
    let id = hud_receiver(host, recv)?;
    let [seconds] = args else {
        return Err(ErrorKind::BadType("a timer takes a time in seconds"));
    };
    let seconds = float(cx, Some(seconds), "a timer takes a time in seconds")?;
    let ms = (seconds * 1000.0).ceil() as i32;
    if positive && ms <= 0 {
        return Err(ErrorKind::BadType("a timer's time must be above zero"));
    }
    let end = host.level_time_ms.wrapping_add(ms);
    with_hud(host, id, |h| {
        h.clear_payload();
        h.elem_type = ty;
        h.time = end;
    })?;
    Ok(Value::Undefined)
}

/// `<hudelem> setClock(time, duration, shader[, width, height])` (1.1 0x4c644, UO 0x52c95, shared
/// body 0x529c5): a stopwatch face, element type 8. Both times round up to ms.
pub fn set_clock(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    set_any_clock(host, cx, recv, args, elem_type::CLOCK_DOWN)
}

/// `setClockUp` (1.1 0x4c664, UO 0x52cca, method 7): the same face counting
/// up, type 9, which alone may start at zero.
pub fn set_clock_up(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    set_any_clock(host, cx, recv, args, elem_type::CLOCK_UP)
}

fn set_any_clock(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value], ty: i32) -> Ret {
    let id = hud_receiver(host, recv)?;
    if args.len() != 3 && args.len() != 5 {
        return Err(ErrorKind::BadType(
            "USAGE: <hudelem> setClock(time_in_seconds, total_clock_time_in_seconds, shadername[, width, height])",
        ));
    }
    let ms = |cx: &Cx, v: &Value| {
        let seconds = float(cx, Some(v), "a clock takes times in seconds")?;
        Ok((seconds * 1000.0).ceil() as i32)
    };
    let time = ms(cx, &args[0])?;
    if time < 1 && ty != elem_type::CLOCK_UP {
        return Err(ErrorKind::BadType("a clock's time must be above zero"));
    }
    let duration = ms(cx, &args[1])?;
    if duration < 1 {
        return Err(ErrorKind::BadType("a clock's duration must be above zero"));
    }
    let name = string_or_localized(cx, args.get(2), "setClock takes a shader name")?;
    let name = host.shader_name(&name);
    let shader = host
        .allocators
        .shader_index(&mut host.configstrings, &name, host.initializing)?;
    let (w, h) = match args.get(3..5) {
        Some([w, h]) => match (cx.as_int(*w), cx.as_int(*h)) {
            (Some(w), Some(h)) if w >= 0 && h >= 0 => (w, h),
            _ => return Err(ErrorKind::BadType("a clock's size must be at least 0")),
        },
        _ => (0, 0),
    };
    let end = host.level_time_ms.wrapping_add(time);
    with_hud(host, id, |s| {
        s.clear_payload();
        s.elem_type = ty;
        s.time = end;
        s.duration = duration;
        s.shader = shader;
        s.width = w;
        s.height = h;
    })?;
    Ok(Value::Undefined)
}

/// Seconds to the nearest ms, not the timers' round-up; outside `0 < seconds <= 60` is an error
/// (object model doc 23.4).
fn tween_ms(cx: &Cx, v: Option<&Value>) -> Result<i32, ErrorKind> {
    let seconds = float(cx, v, "a tween takes a time in seconds")?;
    if !(seconds > 0.0 && seconds <= 60.0) {
        return Err(ErrorKind::BadType(
            "a tween's time must be above zero and at most 60 seconds",
        ));
    }
    Ok((seconds * 1000.0 + 0.5) as i32)
}

/// `<hudelem> scaleOverTime(time, width, height)` (0x4bd34; object model doc 23.4): the live size
/// becomes the `from` size, then the new one is written.
pub fn scale_over_time(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = hud_receiver(host, recv)?;
    let [t, w, h] = args else {
        return Err(ErrorKind::BadType(
            "scaleOverTime takes time, width, height",
        ));
    };
    let ms = tween_ms(cx, Some(t))?;
    let (w, h) = match (cx.as_int(*w), cx.as_int(*h)) {
        (Some(w), Some(h)) => (w, h),
        _ => return Err(ErrorKind::BadType("a size must be a number")),
    };
    let now = host.level_time_ms;
    with_hud(host, id, |s| {
        s.scale_start = now;
        s.scale_ms = ms;
        s.from_width = s.width;
        s.from_height = s.height;
        s.width = w;
        s.height = h;
    })?;
    Ok(Value::Undefined)
}

/// `<hudelem> fadeOverTime(time)` (0x4c720): takes no target. The live `color` becomes `fromColor`,
/// and the script writes the new one afterwards. CoD4's (0x808efe6) keeps what a running fade shows.
pub fn fade_over_time(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = hud_receiver(host, recv)?;
    let [t] = args else {
        return Err(ErrorKind::BadType("fadeOverTime takes a time"));
    };
    let ms = tween_ms(cx, Some(t))?;
    let color = crate::game::wire::hud_field_i32(host, id, "color");
    let now = host.level_time_ms;
    let cod4 = host.profile.game == Game::Cod4;
    with_hud(host, id, |s| {
        let from_color = if cod4 { faded(s, color, now) } else { color };
        s.fade_start = now;
        s.fade_ms = ms;
        s.from_color = from_color;
    })?;
    Ok(Value::Undefined)
}

/// The colour the fade of `s` to `color` has reached (`cod4_lnxded` 0x80525a4), each byte cut off.
fn faded(s: &HudState, color: i32, now: i32) -> i32 {
    let at = now.wrapping_sub(s.fade_start);
    if at >= s.fade_ms {
        return color;
    }
    let t = f64::from(at.max(0)) / f64::from(s.fade_ms);
    let (from, to) = (s.from_color.to_le_bytes(), color.to_le_bytes());
    i32::from_le_bytes(std::array::from_fn(|i| {
        let (from, to) = (f64::from(from[i]), f64::from(to[i]));
        ((to - from) * t + from) as f32 as u8
    }))
}

/// `<hudelem> moveOverTime(time)` (0x4c7ec, method 11): the same shape as
/// `fadeOverTime` over `x`/`y` instead of `color`.
pub fn move_over_time(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = hud_receiver(host, recv)?;
    let [t] = args else {
        return Err(ErrorKind::BadType("moveOverTime takes a time"));
    };
    let ms = tween_ms(cx, Some(t))?;
    let from_x = crate::game::wire::hud_field_i32(host, id, "x");
    let from_y = crate::game::wire::hud_field_i32(host, id, "y");
    let now = host.level_time_ms;
    with_hud(host, id, |s| {
        s.move_start = now;
        s.move_ms = ms;
        s.from_x = from_x;
        s.from_y = from_y;
    })?;
    Ok(Value::Undefined)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::game::entity::HUD_OWNER_ALL;
    use crate::game::testing::fixture;
    use vcod_gsc::Host;

    /// `names()` on a player: sorts 901 to 904 are his name, `map`'s, `sd`'s and a value that no
    /// unknown name replaces.
    pub(crate) fn name_strings(map: &str) -> String {
        format!(
            "next() {{ level.sort++; e = newHudElem(); e.sort = level.sort; return e; }}\n\
             names() {{\n\
                 level.sort = 900;\n\
                 e = next(); e setPlayerNameString(self);\n\
                 e = next(); e setMapNameString(\"{map}\");\n\
                 e = next(); e setGameTypeString(\"sd\");\n\
                 e = next(); e setValue(3);\n\
                 e setMapNameString(\"mp_none\"); e setGameTypeString(\"none\");\n\
             }}\n"
        )
    }

    #[test]
    fn a_new_hud_elem_is_numbered_above_the_gentities() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let a = new_hud_elem(&mut host, cx, None, &[]).unwrap();
            let b = new_hud_elem(&mut host, cx, None, &[]).unwrap();
            assert_eq!(a, Value::Entity(EntId(FIRST_HUD_ELEM, 0)));
            assert_eq!(b, Value::Entity(EntId(FIRST_HUD_ELEM + 1, 0)));
            assert_eq!(host.ents.iter_inuse().count(), 0);
        });
    }

    #[test]
    fn a_hud_elems_fields_route_to_the_hud_table() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let Value::Entity(id) = new_hud_elem(&mut host, cx, None, &[]).unwrap() else {
                panic!("newHudElem returns an object");
            };
            let x = cx.intern_folded("x");
            let scale = cx.intern_folded("fontscale");
            vcod_gsc::Host::set_field(&mut host, cx, id, x, Value::Int(320)).unwrap();
            assert_eq!(
                vcod_gsc::Host::get_field(&mut host, cx, id, x),
                Value::Int(320)
            );
            assert_eq!(
                vcod_gsc::Host::get_field(&mut host, cx, id, scale),
                Value::Float(1.0)
            );
        });
    }

    #[test]
    fn setclock_stores_the_end_the_face_and_the_shader() {
        let (mut vm, mut host) = fixture();
        host.level_time_ms = 1000;
        vm.with_cx(|cx| {
            let hud = match new_hud_elem(&mut host, cx, None, &[]).unwrap() {
                Value::Entity(id) => id,
                _ => panic!("newHudElem returns an object"),
            };
            let t = Some(Target::Entity(hud));
            let shader = Value::String(cx.intern_exact("hudStopwatch"));
            let args = [
                Value::Float(5.0),
                Value::Int(60),
                shader,
                Value::Int(64),
                Value::Int(64),
            ];
            set_clock(&mut host, cx, t, &args).unwrap();
            let h = host.ents.get(hud).unwrap().hud.unwrap();
            assert_eq!(
                (h.elem_type, h.time, h.duration, h.width, h.height),
                (elem_type::CLOCK_DOWN, 6000, 60000, 64, 64)
            );
            assert_ne!(h.shader, 0);
            // Four arguments, a zero start (only setClockUp takes one).
            assert!(set_clock(&mut host, cx, t, &args[..4]).is_err());
            let zero = [Value::Int(0), Value::Int(60), shader];
            assert!(set_clock(&mut host, cx, t, &zero).is_err());
            set_clock_up(&mut host, cx, t, &zero).unwrap();
            let h = host.ents.get(hud).unwrap().hud.unwrap();
            assert_eq!(
                (h.elem_type, h.time, h.width),
                (elem_type::CLOCK_UP, 1000, 0)
            );
        });
    }

    #[test]
    fn settimer_needs_a_hud_receiver_and_a_positive_time() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let hud = match new_hud_elem(&mut host, cx, None, &[]).unwrap() {
                Value::Entity(id) => id,
                _ => panic!("newHudElem returns an object"),
            };
            let arg = [Value::Int(60)];
            assert!(set_timer(&mut host, cx, Some(Target::Entity(e)), &arg).is_err());
            assert!(set_timer(&mut host, cx, Some(Target::Entity(hud)), &arg).is_ok());
            assert!(set_timer(&mut host, cx, Some(Target::Entity(hud)), &[Value::Int(0)]).is_err());
        });
    }

    /// `bel.gsc`'s alive clock starts with `setTimerUp(0)`.
    #[test]
    fn settimerup_takes_a_zero_and_the_tenths_timers_do_not() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let hud = match new_hud_elem(&mut host, cx, None, &[]).unwrap() {
                Value::Entity(id) => Some(Target::Entity(id)),
                _ => panic!("newHudElem returns an object"),
            };
            let zero = [Value::Int(0)];
            assert!(set_timer_up(&mut host, cx, hud, &zero).is_ok());
            assert_eq!(host.ents.get(hud_id(hud)).unwrap().hud.unwrap().time, 0);
            assert!(set_tenths_timer(&mut host, cx, hud, &zero).is_err());
            assert!(set_tenths_timer_up(&mut host, cx, hud, &zero).is_err());
        });
    }

    fn hud_id(t: Recv) -> vcod_gsc::EntId {
        match t {
            Some(Target::Entity(id)) => id,
            _ => unreachable!(),
        }
    }

    #[test]
    fn the_three_allocators_differ_in_owner_and_team() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 3, None).unwrap();
            let all = ent(new_hud_elem(&mut host, cx, None, &[]).unwrap());
            let mine = ent(new_client_hud_elem(&mut host, cx, None, &[Value::Entity(c)]).unwrap());
            let axis = Value::String(cx.intern_exact("axis"));
            let team = ent(new_team_hud_elem(&mut host, cx, None, &[axis]).unwrap());
            let state = |host: &GameHost, id| host.ents.get(id).unwrap().hud.unwrap();
            assert_eq!(state(&host, all).owner, HUD_OWNER_ALL);
            assert_eq!(state(&host, all).team, 0);
            assert_eq!(state(&host, mine).owner, 3);
            assert_eq!(state(&host, team).owner, HUD_OWNER_ALL);
            assert_eq!(state(&host, team).team, Team::Axis.wire());

            let bad = Value::String(cx.intern_exact("none"));
            assert!(new_team_hud_elem(&mut host, cx, None, &[bad]).is_err());
        });
    }

    #[test]
    fn a_payload_method_tags_the_record_and_clears_the_last_one() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            host.level_time_ms = 5_000;
            let id = ent(new_hud_elem(&mut host, cx, None, &[]).unwrap());
            let recv = Some(Target::Entity(id));
            set_timer(&mut host, cx, recv, &[Value::Int(30)]).unwrap();
            let state = host.ents.get(id).unwrap().hud.unwrap();
            assert_eq!(state.elem_type, elem_type::TIMER_DOWN);
            assert_eq!(state.time, 35_000, "level.time + the rounded-up ms");

            let text = Value::Localized(cx.intern_exact("MPSCRIPT_KILLCAM"));
            set_text(&mut host, cx, recv, &[text]).unwrap();
            let state = host.ents.get(id).unwrap().hud.unwrap();
            assert_eq!(state.elem_type, elem_type::TEXT);
            assert_eq!(state.time, 0, "the deadline is cleared");
            // The first index the localized range hands out is 1, and the
            // configstring behind it is 1244 + n.
            assert_eq!(state.text, 1);
            assert_eq!(host.configstrings[1245], "MPSCRIPT_KILLCAM");

            let black = Value::String(cx.intern_exact("black"));
            let args = [black, Value::Int(640), Value::Int(112)];
            set_shader(&mut host, cx, recv, &args).unwrap();
            let state = host.ents.get(id).unwrap().hud.unwrap();
            assert_eq!(state.elem_type, elem_type::SHADER);
            assert_eq!((state.shader, state.width, state.height), (1, 640, 112));
            assert_eq!(state.text, 0, "the string is cleared");
            assert_eq!(host.configstrings[1501], "black");
        });
    }

    /// Object model doc 23.4.
    #[test]
    fn tween_ms_refuses_past_60_seconds_and_rounds_to_nearest() {
        let (mut vm, _) = fixture();
        vm.with_cx(|cx| {
            assert!(tween_ms(cx, Some(&Value::Float(61.0))).is_err());
            assert_eq!(tween_ms(cx, Some(&Value::Float(0.0001))), Ok(0));
        });
    }

    fn ent(v: Value) -> EntId {
        match v {
            Value::Entity(id) => id,
            other => panic!("expected a HUD element, got {other:?}"),
        }
    }

    /// The mp_carentan-sd-plant-attacker fixture (object model doc 23.4).
    #[test]
    fn scale_over_time_snapshots_the_size_and_stamps_the_clock() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            host.level_time_ms = 7_000;
            let id = ent(new_hud_elem(&mut host, cx, None, &[]).unwrap());
            let recv = Some(Target::Entity(id));
            let white = Value::String(cx.intern_exact("white"));
            set_shader(&mut host, cx, recv, &[white, Value::Int(0), Value::Int(8)]).unwrap();
            scale_over_time(
                &mut host,
                cx,
                recv,
                &[Value::Int(5), Value::Int(288), Value::Int(8)],
            )
            .unwrap();
            let s = host.ents.get(id).unwrap().hud.unwrap();
            assert_eq!((s.width, s.height), (288, 8));
            assert_eq!((s.from_width, s.from_height), (0, 8));
            assert_eq!((s.scale_start, s.scale_ms), (7_000, 5_000));
            assert!(
                scale_over_time(
                    &mut host,
                    cx,
                    recv,
                    &[Value::Int(0), Value::Int(1), Value::Int(1)]
                )
                .is_err()
            );
        });
    }

    /// Object model doc 23.4.
    #[test]
    fn fade_and_move_over_time_snapshot_colour_and_position() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            host.level_time_ms = 1_000;
            let id = ent(new_hud_elem(&mut host, cx, None, &[]).unwrap());
            let recv = Some(Target::Entity(id));
            // x, y and color are script fields: write them the way a script does.
            for (name, v) in [("x", Value::Int(320)), ("y", Value::Int(385))] {
                let f = cx.intern_folded(name);
                host.set_field(cx, id, f, v).unwrap();
            }
            fade_over_time(&mut host, cx, recv, &[Value::Float(1.0)]).unwrap();
            move_over_time(&mut host, cx, recv, &[Value::Float(0.25)]).unwrap();
            let s = host.ents.get(id).unwrap().hud.unwrap();
            assert_eq!((s.fade_start, s.fade_ms), (1_000, 1_000));
            assert_eq!(
                (s.move_start, s.move_ms, s.from_x, s.from_y),
                (1_000, 250, 320, 385)
            );
            assert_eq!(
                s.from_color,
                crate::game::wire::hud_field_i32(&host, id, "color")
            );

            let white = Value::String(cx.intern_exact("white"));
            set_shader(&mut host, cx, recv, &[white]).unwrap();
            reset(&mut host, cx, recv, &[]).unwrap();
            let after_reset = host.ents.get(id).unwrap().hud.unwrap();
            destroy(&mut host, cx, recv, &[]).unwrap();
            let next = ent(new_hud_elem(&mut host, cx, None, &[]).unwrap());
            assert_eq!(next.0, id.0, "the same record");
            for s in [after_reset, host.ents.get(next).unwrap().hud.unwrap()] {
                assert_eq!((s.fade_start, s.shader), (0, 0), "cleared");
                assert_eq!(
                    (s.move_start, s.move_ms, s.from_x, s.from_y),
                    (1_000, 250, 320, 385),
                    "the move stays in the record"
                );
                assert_eq!((s.scoord, s.tcoord), (1.0, 1.0), "and the coordinates");
            }
        });
    }

    /// `cod4_lnxded` 0x808efe6 into 0x80525a4, `cod2_lnxded` 0x81044f8.
    #[test]
    fn a_fade_set_over_a_running_one_starts_where_that_stands_on_cod4_alone() {
        use crate::game::profile::{COD2, COD4};
        for (profile, want) in [(&COD4, [0, 127, 255]), (&COD2, [255, 255, 255])] {
            let mut vm = vcod_gsc::Vm::new();
            let mut host = GameHost::new(profile, vec![String::new(); 2048]);
            vm.with_cx(|cx| {
                // Clear to solid in a second, then the next fade `after` ms on.
                let from = [0, 500, 1000].map(|after| {
                    let id = ent(new_hud_elem(&mut host, cx, None, &[]).unwrap());
                    let recv = Some(Target::Entity(id));
                    let alpha = cx.intern_folded("alpha");
                    for (now, a) in [(1000, 0.0), (1000, 1.0), (1000 + after, 0.5)] {
                        host.level_time_ms = now;
                        if a != 0.0 {
                            fade_over_time(&mut host, cx, recv, &[Value::Float(1.0)]).unwrap();
                        }
                        host.set_field(cx, id, alpha, Value::Float(a)).unwrap();
                    }
                    let from = host.ents.get(id).unwrap().hud.unwrap().from_color;
                    i32::from(from.to_le_bytes()[3])
                });
                assert_eq!(from, want, "{:?}", profile.game);
            });
        }
    }

    #[test]
    fn a_client_hud_elem_needs_a_player_and_destroy_frees_it() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let prop = host.ents.spawn(cx).unwrap();
            assert!(new_client_hud_elem(&mut host, cx, None, &[Value::Entity(prop)]).is_err());
            assert!(new_client_hud_elem(&mut host, cx, None, &[]).is_err());

            let Value::Entity(id) =
                new_client_hud_elem(&mut host, cx, None, &[Value::Entity(c)]).unwrap()
            else {
                panic!("newClientHudElem returns an object");
            };
            assert_eq!(id, EntId(FIRST_HUD_ELEM, 0));
            let text = Value::Localized(cx.intern_exact("MPSCRIPT_PRESS_ACTIVATE_TO_RESPAWN"));
            let recv = Some(Target::Entity(id));
            set_text(&mut host, cx, recv, &[text]).unwrap();
            assert!(set_text(&mut host, cx, recv, &[Value::Int(1)]).is_err());
            assert!(set_text(&mut host, cx, Some(Target::Entity(prop)), &[text]).is_err());

            destroy(&mut host, cx, recv, &[]).unwrap();
            assert!(host.ents.get(id).is_none());
            // The freed record is the next one handed out.
            assert_eq!(
                new_client_hud_elem(&mut host, cx, None, &[Value::Entity(c)]).unwrap(),
                Value::Entity(EntId(FIRST_HUD_ELEM, 1))
            );
        });
    }
}
