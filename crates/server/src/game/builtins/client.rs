//! The per-player builtins (`NAMES`). A builtin cannot reach the netchan and must not reenter the
//! VM, so a command queues on `GameHost::client_commands`, which `Server` drains after `run_frame`.
//! Formats: cod11-hud-protocol.md 0.1.

use crate::configstrings::{CsRange, script_menu_index};
use crate::game::builtins::entity::entity_receiver;
use crate::game::host::{GameHost, HostExt, SimOp, WeaponOp};
use crate::game::say::SayMode;
use crate::game::slot::ClientSlot;
use crate::game::vote::ComplaintParties;
use vcod_common::net::msg::EsField;
use vcod_common::pmove;
use vcod_gsc::{Cx, ErrorKind, Host, Target, Value};

use super::{Builtin, Recv, Ret};

pub const NAMES: &[(&str, Builtin)] = &[
    ("setclientcvar", set_client_cvar),
    ("openmenu", open_menu),
    ("openmenunomouse", open_menu_no_mouse),
    ("giveweapon", give_weapon),
    ("givemaxammo", give_max_ammo),
    ("givestartammo", give_start_ammo),
    ("hasweapon", has_weapon),
    ("meleebuttonpressed", melee_button_pressed),
    ("showscoreboard", show_scoreboard),
    ("setspawnweapon", set_spawn_weapon),
    ("switchtoweapon", switch_to_weapon),
    ("takeallweapons", take_all_weapons),
    ("takeweapon", take_weapon),
    ("getweaponslotweapon", get_weapon_slot_weapon),
    ("setweaponslotweapon", set_weapon_slot_weapon),
    ("setweaponslotammo", set_weapon_slot_ammo),
    ("setweaponslotclipammo", set_weapon_slot_clip_ammo),
    ("positionwouldtelefrag", position_would_telefrag),
    ("setviewmodel", set_view_model),
    ("getviewmodel", get_view_model),
    ("shellshock", shell_shock),
    ("stopshellshock", stop_shell_shock),
    ("usebuttonpressed", use_button_pressed),
    ("isonground", is_on_ground),
    ("islookingat", is_looking_at),
    ("getcurrentweapon", get_current_weapon),
    ("cloneplayer", clone_player),
    ("dropitem", drop_item),
    ("closemenu", close_menu),
    ("freezecontrols", freeze_controls),
    ("setorigin", set_player_origin),
    ("setplayerangles", set_player_angles),
    ("sayall", say_all),
    ("sayteam", say_team),
    ("pingplayer", ping_player),
    ("allowcomplaint", allow_complaint),
    ("getguid", get_guid),
    ("disableweapon", disable_weapon),
    ("enableweapon", enable_weapon),
    ("allowspectateteam", allow_spectate_team),
    ("autodemostart", auto_demo_start),
    ("autodemostop", auto_demo_stop),
    ("autoscreenshot", auto_screenshot),
    ("addtestclient", add_test_client),
];

/// `addTestClient()` (game.mp 0x5f6e8, cod_lnxded `SV_AddTestClient` 0x808753c; object model doc,
/// "addTestClient"). `undefined` with no free slot, and for the first bot inside
/// `sv_reconnectlimit` of the start: its zero address matches a never-used slot.
pub fn add_test_client(host: &mut GameHost, cx: &mut Cx, _recv: Recv, _args: &[Value]) -> Ret {
    // The fresh `gclient_t` below is CoD2's client state.
    let enters_world = host.profile.test_client_enters_world;
    if enters_world && host.as_cod2().is_none() {
        return Err(crate::game::host::wrong_game("addtestclient"));
    }
    let taken = |host: &GameHost, slot: usize| {
        host.clients
            .get(slot)
            .map(|c| &c.roster)
            .is_some_and(Option::is_some)
            || host.test_clients.added.iter().any(|(s, _, _)| *s == slot)
            || host
                .ents
                .handle(slot as u32)
                .and_then(|id| host.ents.get(id))
                .is_some_and(|e| e.client.is_some())
    };
    // `SV_AddTestClient` searches `sv_maxclients` slots, capped at the
    // engine's (`GameHost::engine_slots`).
    let slots = match host.cvars.get("sv_maxclients").parse::<usize>() {
        Ok(n) if n > 0 => n.min(host.engine_slots),
        _ => host.engine_slots,
    };
    let Some(slot) = (0..slots).find(|&s| !taken(host, s)) else {
        return Ok(Value::Undefined);
    };
    let port = host.test_clients.counter;
    host.test_clients.counter += 1;
    // Against `lastConnectTime` 0.
    let limit_ms = super::cvar::atoi(host.cvars.get("sv_reconnectlimit")).wrapping_mul(1000);
    let udp = host.test_clients.udp_slots;
    let never_used = (0..slots).any(|s| udp & (1 << s) == 0);
    if port == 0 && host.test_clients.svs_time_ms < limit_ms && never_used {
        return Ok(Value::Undefined);
    }
    let name = format!("bot{port}");
    if let Some(c2) = host.as_cod2_mut().filter(|_| enters_world) {
        // `ClientConnect`'s fresh `gclient_t` and `pers.connected` 1, as
        // `Cod2Level::connect_at` gives a real client.
        c2.clients[slot] = Default::default();
        host.clients[slot].roster = Some(crate::game::scoreboard::RosterSlot {
            connecting: true,
            ..Default::default()
        });
    }
    let Some(id) = host.connect_client(cx, slot, &name) else {
        return Ok(Value::Undefined);
    };
    host.test_clients.added.push((slot, port as u16, name));
    let me = Target::Entity(id);
    let connect = cx.func_ref(
        crate::game::script::CALLBACK_SETUP,
        "CodeCallback_PlayerConnect",
    );
    cx.spawn(connect, Some(me), Vec::new());
    if enters_world {
        // CoD2's `SV_AddTestClient` (lnxded 0x80913da) ends in
        // `SV_ClientEnterWorld`: `ClientBegin`'s `pers.connected` 2.
        if let Some(r) = host.clients[slot].roster.as_mut() {
            r.connecting = false;
            r.active = true;
        }
        host.ranks_dirty = true;
    }
    let begin = cx.intern_folded(crate::game::script::BEGIN_NOTIFY);
    cx.notify(me, begin, Vec::new());
    Ok(Value::Entity(id))
}

/// 1.5's `self getGuid()` (game.mp 0x4110b, cod_lnxded 1.5b 0x808a1d0). Only the CD key authorize
/// server fills the guid, which vcod never asks, so it is 0.
pub fn get_guid(host: &mut GameHost, _cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    client_receiver(host, recv)?;
    if !args.is_empty() {
        return Err(ErrorKind::BadType("USAGE: self getGuid()"));
    }
    Ok(Value::Int(0))
}

/// 1.5's `self disableWeapon()` (game.mp 0x408e0): `pm_flags` 0x100000,
/// which 1.5's pmove holsters on as it does on a ladder.
pub fn disable_weapon(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    host.client_sim_ops
        .push((slot, SimOp::WeaponDisabled(true)));
    Ok(Value::Undefined)
}

/// 1.5's `self enableWeapon()` (game.mp 0x40983): the bit off again.
pub fn enable_weapon(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    host.client_sim_ops
        .push((slot, SimOp::WeaponDisabled(false)));
    Ok(Value::Undefined)
}

/// 1.5's `self allowSpectateTeam(team, allowed)` (game.mp 0x40f93): a set bit refuses the team.
/// `none` 1, `axis` 2, `allies` 4, `freelook` 0x10, as `G_ClientCanSpectateTeam` (0x3a36d) tests
/// them.
pub fn allow_spectate_team(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let bit = match args.first() {
        Some(Value::String(s)) => match cx.resolve(*s) {
            "none" => 1,
            "axis" => 2,
            "allies" => 4,
            "freelook" => 0x10,
            _ => 0,
        },
        _ => 0,
    };
    if bit == 0 {
        return Err(ErrorKind::BadType(
            "team must be \"axis\", \"allies\", \"none\", or \"freelook\"",
        ));
    }
    let allowed = args
        .get(1)
        .ok_or(ErrorKind::BadType(
            "allowSpectateTeam takes a team and a bool",
        ))?
        .as_bool()?;
    let mask = &mut host.clients[slot].no_spectate;
    if allowed {
        *mask &= !bit;
    } else {
        *mask |= bit;
    }
    Ok(Value::Undefined)
}

/// 1.5's `autoDemoStart`, `autoDemoStop` and `autoScreenshot` (game.mp 0x411bb, 0x41295, 0x4136f):
/// the reliable `C`, `D` or `E` and a 1 back, or nothing with the cvar at zero.
fn auto_capture(host: &mut GameHost, recv: Recv, args: &[Value], cvar: &str, command: &str) -> Ret {
    let slot = client_receiver(host, recv)?;
    if !args.is_empty() {
        return Err(ErrorKind::BadType("takes no arguments"));
    }
    if !host.cvars.on(cvar) {
        return Ok(Value::Undefined);
    }
    host.client_commands.push(slot, command.to_string());
    Ok(Value::Int(1))
}

pub fn auto_demo_start(host: &mut GameHost, _cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    auto_capture(host, recv, args, "g_autodemo", "C")
}

pub fn auto_demo_stop(host: &mut GameHost, _cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    auto_capture(host, recv, args, "g_autodemo", "D")
}

pub fn auto_screenshot(host: &mut GameHost, _cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    auto_capture(host, recv, args, "g_autoscreenshot", "E")
}

/// `self useButtonPressed()` (0x44ed2): the last cmd's use bit, not an OR over the frame (object
/// model doc 23.5).
pub fn use_button_pressed(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let held = host.clients[slot].buttons & vcod_common::net::msg::BUTTON_USE != 0;
    Ok(Value::Int(i32::from(held)))
}

/// `self meleeButtonPressed()` (0x44f84, CoD2 0x80faba8).
fn melee_button_pressed(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let held = host.clients[slot].buttons & vcod_common::net::msg::BUTTON_MELEE != 0;
    Ok(Value::Int(i32::from(held)))
}

/// `self showScoreboard()` (0x45238, CoD2 0x80faf2c): `Cmd_Score_f`, as if the client had asked.
fn show_scoreboard(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?;
    let text = host.scoreboard(cx);
    host.client_commands.push(slot, text);
    Ok(Value::Undefined)
}

/// `self setOrigin(origin)`, a player method (0x43480; object model doc 23.2). The script's copy
/// moves now so a read later this frame sees it; the sim's is queued.
pub fn set_player_origin(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(&Value::Vector([x, y, z])) = args.first() else {
        return Err(ErrorKind::BadType("setOrigin takes a vector"));
    };
    let origin = [x, y, z + 1.0];
    let field = cx.intern_folded("origin");
    host.set_field(cx, entity_receiver(recv)?, field, Value::Vector(origin))?;
    // The unlink puts the player at the head of its node's list even when it lands in the node it
    // left (combat doc 14.7).
    let contents = host.area.contents(slot as u32);
    host.area.unlink(slot as u32);
    let playing = !host.clients[slot].vitals.dead;
    host.link_client(slot, origin, host.client_box(slot), contents, playing);
    host.clients[slot].link_origin = origin;
    host.move_client_body(slot, Some(origin));
    // CoD2's `r.currentOrigin` moves now: a `dropItem` in the same statement
    // launches from the new spot (cod2-combat.md 6.3.1.2).
    if let Some(body) = host
        .as_cod2_mut()
        .and_then(|c| c.clients.get_mut(slot))
        .and_then(|c| c.body.as_mut())
    {
        let delta = glam::Vec3::from(origin) - body.origin;
        body.origin += delta;
        body.ps_origin += delta;
        body.eye += delta;
    }
    host.client_sim_ops
        .push((slot, SimOp::SetOrigin { origin }));
    Ok(Value::Undefined)
}

/// `self setPlayerAngles(angles)`, a player method (0x44df0) over `SetClientViewAngle`. The
/// script's `angles` moves now to what the prone arm leaves (0x4209f); the sim's view is queued.
pub fn set_player_angles(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(&Value::Vector(angles)) = args.first() else {
        return Err(ErrorKind::BadType("setPlayerAngles takes a vector"));
    };
    let held = match host.as_cod4().and_then(|c| c.clients[slot].state.as_ref()) {
        Some(ps) => {
            let yaw_cap = host.cvars.float("bg_prone_yawcap");
            vcod_cod4::pmove::prone_view_angle(ps, yaw_cap, angles)
        }
        None => host.clients[slot]
            .prone_cone
            .map_or(angles, |cone| cone.hold(angles)),
    };
    let field = cx.intern_folded("angles");
    host.set_field(cx, entity_receiver(recv)?, field, Value::Vector(held))?;
    match &mut host.ext {
        HostExt::Cod1 => {}
        HostExt::Cod2(c) => c.clients[slot].view_angles = held,
        HostExt::Cod4(c) => c.clients[slot].view_angles = held,
    }
    host.client_sim_ops
        .push((slot, SimOp::SetViewAngles { angles }));
    Ok(Value::Undefined)
}

/// `self isOnGround()` (`PlayerCmd_isOnGround`, 0x45014): `ps.groundEntityNum
/// != 0x3ff` (docs/research/cod11-gsc-object-model.md, 23.5). `Server`
/// mirrors `ps.on_ground` onto the host alongside `HostClient::pm_type`.
pub fn is_on_ground(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    Ok(Value::Int(host.clients[slot].on_ground as i32))
}

/// `self isLookingAt(ent)` (0x4576c): whether `ent` is what the last aim
/// trace entered. No trace or cone of its own
/// (docs/research/cod11-gsc-object-model.md, 23.1).
pub fn is_looking_at(host: &mut GameHost, _cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let looking = match args.first() {
        Some(Value::Entity(id)) => host.clients[slot].life.lookat == Some(*id),
        _ => false,
    };
    Ok(Value::Int(i32::from(looking)))
}

/// `self getCurrentWeapon()` (`PlayerCmd_getCurrentWeapon`). `"none"` on a ladder too: the holster
/// writes 0 into `ps.weapon`.
pub fn get_current_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let index = host.clients[slot].weapons.current as usize;
    let name = crate::items::item_name(host.defs, index).unwrap_or("none");
    Ok(Value::String(cx.intern_exact(name)))
}

/// `self cloneplayer()` (0x4450c; combat doc 5.2): the corpse into the next body-queue slot, at the
/// player's `origin` field. The queue re-reads the state from the sim at the snapshot build, so a
/// death animation raised after this call still reaches the wire.
pub fn clone_player(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(mut state) = host.clients[slot].entity_state.clone() else {
        // A client with no sim: connected, never entered the world.
        return Ok(Value::Undefined);
    };
    let p = host.defs.proto;
    let field = cx.intern_folded("origin");
    if let Value::Vector(at) = host.get_field(cx, entity_receiver(recv)?, field) {
        for (axis, v) in at.into_iter().enumerate() {
            state.set_f32(p, EsField::POS_TR_BASE[axis], v);
        }
        // UO's stands a unit up (0x48ca8).
        if p.is_uo() {
            state.set_f32(p, EsField::PosTrBase2, at[2] + 1.0);
        }
    }
    let now = host.level_time_ms;
    let c = &host.clients[slot];
    let height = match c.vitals.dead {
        true => crate::game::bodies::DEAD_HEIGHT,
        false => c.height,
    };
    let number = host.bodies.push(state, Some(slot), now, height, p);
    crate::game::bodies::link(host, number);
    host.client_sim_ops.push((slot, SimOp::Cloned { number }));
    Ok(Value::Entity(host.ents.spawn_body(cx, number)))
}

/// `self dropItem(name [, tag])` (0x43684; items doc 8): `Drop_Weapon`, or `Drop_Item` for a name
/// that is no weapon. Undefined when nothing dropped; `"none"`, a holstered player's weapon, drops
/// nothing.
pub fn drop_item(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(Value::String(name)) = args.first() else {
        return Err(ErrorKind::BadType("dropItem takes an item name"));
    };
    let name = cx.resolve(*name).to_string();
    let Some(index) = host.weapon_index(&name).filter(|&i| i != 0) else {
        return match crate::items::classname_index(host.defs, &name) {
            Some(row) => Ok(Value::Entity(crate::game::item::drop_item(
                host, cx, slot, row,
            )?)),
            None => Ok(Value::Undefined),
        };
    };
    let tag = match args.get(1) {
        Some(Value::String(t)) => cx.resolve(*t).to_string(),
        _ => "tag_weapon_right".to_string(),
    };
    let before = crate::game::item::inventory(host, slot);
    let mut inv = before;
    let weapons = host.weapons.clone();
    let dropped = crate::game::pickup::drop_weapon(&mut inv, &weapons, index as u8);
    crate::game::item::write_back(host, slot, &before, &inv);
    let Some(d) = dropped else {
        return Ok(Value::Undefined);
    };
    let at = crate::game::item::DropAt::Thrown { tag };
    let id = crate::game::item::launch_weapon(host, cx, slot, d, at)?;
    Ok(Value::Entity(id))
}

/// `self sayAll(message [, args...])` (0x45884; cod11-chat.md): the leading `\x14` makes the client
/// localize the message.
pub fn say_all(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    script_say(host, cx, recv, args, SayMode::All)
}

/// `self sayTeam(message [, args...])` (0x45920): [`say_all`] as a
/// `say_team`.
pub fn say_team(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    script_say(host, cx, recv, args, SayMode::Team)
}

fn script_say(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value], mode: SayMode) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let mut text = format!("\u{14}{}", super::message::construct(host, cx, args));
    // The 0x3ff-byte buffer behind the leading byte.
    vcod_common::text::truncate_bytes(&mut text, 0x3ff);
    host.say(cx, slot, None, mode, &text);
    Ok(Value::Undefined)
}

/// `self pingPlayer()` (`PlayerCmd_pingPlayer` 0x450a4, CoD2 0x80fad52, CoD4 0x80a8810): the flash
/// on a teammate's compass, 3 s. Each level's end frame writes its own `eFlags` bit.
pub fn ping_player(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let until = host.level_time_ms + 3000;
    if let Some(c) = host.clients.get_mut(slot) {
        c.life.ping_until = until;
    }
    Ok(Value::Undefined)
}

/// `self allowComplaint(attacker)` (0x43578): opens the receiver's
/// teamkill complaint about `attacker` ([`GameHost::allow_complaint`]).
pub fn allow_complaint(host: &mut GameHost, _cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let victim = client_receiver(host, recv)?;
    let attacker = client_receiver(
        host,
        args.first().and_then(|a| match a {
            Value::Entity(id) => Some(Target::Entity(*id)),
            _ => None,
        }),
    )?;
    host.allow_complaint(ComplaintParties { victim, attacker });
    Ok(Value::Undefined)
}

/// `self closeMenu()` (0x45574): the reliable command `u`, no argument (cod11-hud-protocol.md 0).
pub fn close_menu(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?;
    host.client_commands.push(slot, "u".to_string());
    Ok(Value::Undefined)
}

/// `self freezeControls(bool)` (0x456ec): retail stores the bool where nothing reads it, so in 1.1
/// MP it freezes nothing (cod11-mantle.md, "`pm_flags` 0x4000").
pub fn freeze_controls(host: &mut GameHost, _cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    client_receiver(host, recv)?;
    let Some(v) = args.first() else {
        return Err(ErrorKind::BadType("freezeControls takes a boolean"));
    };
    v.as_bool()?;
    Ok(Value::Undefined)
}

/// The model configstring slot `ps.viewmodelIndex` counts from. `G_ModelIndex`
/// (0x66ed8) hands out 1-based offsets from it, so index 1 is the first slot
/// of `CsRange::Model`.
fn model_index_base(host: &GameHost) -> usize {
    host.allocators.layout().models()
}

/// The receiver of a player method, by retail's `entity %i is not a player` check. The slot is the
/// entity number.
pub(crate) fn client_receiver(host: &GameHost, recv: Recv) -> Result<ClientSlot, ErrorKind> {
    ClientSlot::of_entity(&host.ents, entity_receiver(recv)?)
        .ok_or(ErrorKind::BadType("that entity is not a player"))
}

/// `self setClientCvar(name, value [, args...])` (0x446e0): the reliable command `v <name>
/// "<value>"`. A `"` inside the value goes out as `'` (0x447b2), or it would close the argument.
pub fn set_client_cvar(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?;
    let (Some(Value::String(name)), Some(&value)) = (args.first(), args.get(1)) else {
        return Err(ErrorKind::BadType(
            "setClientCvar takes a cvar name and a value",
        ));
    };
    let name = cx.resolve(*name).to_string();
    let value = match value {
        Value::Localized(_) => super::message::construct(host, cx, &args[1..]),
        _ => cx
            .format_number(value)
            .ok_or(ErrorKind::BadType("setClientCvar takes a renderable value"))?,
    }
    .replace('"', "'");
    host.client_commands
        .push(slot, format!("v {name} \"{value}\""));
    Ok(Value::Undefined)
}

/// `self openMenu(menu)` (0x453f4): the reliable command `t <index>`, the menu's slot within
/// `CsRange::Menu`. Returns 1, as retail does for a connected client.
pub fn open_menu(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    send_menu(host, cx, recv, args, "")
}

/// `self openMenuNoMouse(menu)` (0x454b4): `openMenu` with `t %i 1`, which
/// the cgame opens as `UIMENU_SCRIPT_POPUP_NO_MOUSE` (front-end doc 13).
pub fn open_menu_no_mouse(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    send_menu(host, cx, recv, args, " 1")
}

fn send_menu(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value], tail: &str) -> Ret {
    let slot = client_receiver(host, recv)?;
    let Some(Value::String(menu)) = args.first() else {
        return Err(ErrorKind::BadType("openMenu takes a menu name"));
    };
    let menu = cx.resolve(*menu).to_string();
    let index = script_menu_index(&host.configstrings, host.allocators.layout(), &menu)
        .ok_or(ErrorKind::BadType("that menu was not precached"))?;
    host.client_commands.push(slot, format!("t {index}{tail}"));
    Ok(Value::Int(1))
}

/// The weapon name argument as its 1-based configstring 7 index, `None` for `none` or a name no
/// weapon has (object model doc 20.1).
fn weapon_argument(
    host: &mut GameHost,
    cx: &Cx,
    args: &[Value],
) -> Result<Option<usize>, ErrorKind> {
    let Some(Value::String(name)) = args.first() else {
        return Err(ErrorKind::BadType("that builtin takes a weapon name"));
    };
    Ok(host.weapon_index(cx.resolve(*name)))
}

/// [`weapon_argument`] where retail raises for a name it does not know.
fn known_weapon(
    host: &mut GameHost,
    cx: &Cx,
    args: &[Value],
) -> Result<(String, usize), ErrorKind> {
    let index = weapon_argument(host, cx, args)?.ok_or(ErrorKind::BadType("no such weapon"))?;
    Ok((host.weapon_name(index).unwrap_or_default(), index))
}

/// `BG_GivePlayerWeapon`'s `RegisterItem(weapon, 1)` (0x36a38): past `level.initializing` a weapon
/// the player does not hold yet is a script error unless it was precached.
fn register_given(
    host: &mut GameHost,
    slot: usize,
    name: &str,
    index: usize,
) -> Result<(), ErrorKind> {
    if host.clients[slot].weapons.holds(index) || never_given(host, index) {
        return Ok(());
    }
    host.register_item(name)
}

/// CoD1's `BG_GivePlayerWeapon` gives and registers nothing for a `weaponClass turret` or
/// `non-player` weapon (1.1d 0x36a69, 1.5b 0x2c250, UO 0x31d7a; items doc 5).
fn never_given(host: &GameHost, index: usize) -> bool {
    host.profile.weapons == crate::game::profile::WeaponNumbering::Fixed
        && host
            .weapons
            .get(index)
            .is_some_and(|d| matches!(d.weapon_class.as_str(), "turret" | "non-player"))
}

/// `self giveWeapon(name)` (`PlayerCmd_giveWeapon` 0x43020; object model doc 20): a full clip and
/// `startAmmo` in reserve. Retail's `without having an empty weapon slot` error is left out:
/// whether a held weapon counts as an occupied slot is not measured.
pub fn give_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let (name, index) = known_weapon(host, cx, args)?;
    register_given(host, slot, &name, index)?;
    let weapons = host.weapons.clone();
    if !never_given(host, index) {
        host.clients[slot]
            .weapons
            .give_chain(&weapons, index, weapons.slot(index));
    }
    if let Some(def) = weapons.get(index) {
        host.weapon_op(
            slot,
            WeaponOp::SetClip(def.clip_index, def.clip_size as i16),
        );
        if !def.clip_only {
            host.weapon_op(
                slot,
                WeaponOp::SetAmmo(def.ammo_index, def.start_ammo as i16),
            );
        }
    }
    Ok(Value::Undefined)
}

/// `self giveMaxAmmo(name)` (`PlayerCmd_giveMaxAmmo` 0x43134; object model doc 20): `maxAmmo` in
/// reserve and a full clip.
pub fn give_max_ammo(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(index) = weapon_argument(host, cx, args)? else {
        return Ok(Value::Undefined);
    };
    let weapons = host.weapons.clone();
    if host.profile.game == vcod_common::game::Game::Cod2 {
        // CoD2's `PlayerCmd_giveMaxAmmo` (Mac 0x1c2a02): a held weapon's
        // reserve topped up to `maxAmmo` through `Add_Ammo`, the clip left.
        if let Some(def) = weapons.get(index)
            && host.clients[slot].weapons.holds(index)
        {
            let held = host
                .clients
                .get(slot)
                .map(|c| &c.ammo)
                .and_then(|a| a.ammo.get(def.ammo_index))
                .copied()
                .map_or(0, i32::from);
            let add = def.max_ammo as i32 - held;
            if add > 0 {
                add_ammo(host, slot, def, add, false);
            }
        }
        return Ok(Value::Undefined);
    }
    if let Some(def) = weapons.get(index) {
        // A `clipOnly` weapon has no reserve (combat doc 9.2).
        if !def.clip_only {
            host.weapon_op(slot, WeaponOp::SetAmmo(def.ammo_index, def.max_ammo as i16));
        }
        host.weapon_op(
            slot,
            WeaponOp::SetClip(def.clip_index, def.clip_size as i16),
        );
    }
    Ok(Value::Undefined)
}

/// `self giveStartAmmo(name)` (0x44d14, CoD2 0x80fa3a2): a held weapon's reserve raised to
/// `startAmmo`.
fn give_start_ammo(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(index) = weapon_argument(host, cx, args)? else {
        return Ok(Value::Undefined);
    };
    let weapons = host.weapons.clone();
    if let Some(def) = weapons.get(index)
        && host.clients[slot].weapons.holds(index)
    {
        top_up_start_ammo(host, slot, def, false);
    }
    Ok(Value::Undefined)
}

/// `self hasWeapon(name)` (0x44b84, CoD2 0x80fa0f6): 0 for a name that is no weapon, which CoD2
/// does not register.
fn has_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let name = super::args::string(cx, args.first(), "hasWeapon takes a weapon name")?;
    let held = host.clients[slot].weapons;
    let has = (1..u64::BITS as usize).filter(|&i| held.holds(i)).any(|i| {
        host.weapon_name(i)
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
    });
    Ok(Value::Int(i32::from(has)))
}

/// `self setSpawnWeapon(name)` (0x452a4): `ps.weapon = index`, for a weapon
/// the player already holds, with `ps.weaponstate` (retail's other store)
/// back to ready. Object model doc, section 20.
pub fn set_spawn_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(index) = weapon_argument(host, cx, args)? else {
        return Ok(Value::Undefined);
    };
    let w = &mut host.clients[slot].weapons;
    if w.holds(index) {
        w.current = index as u8;
        host.weapon_op(slot, WeaponOp::SetCurrent(index as u8));
    }
    Ok(Value::Undefined)
}

/// `self switchToWeapon(name)` (`PlayerCmd_switchToWeapon` 0x44c34; combat doc 9.8): `a <index>` to
/// the client, whose cmds then ask for the weapon. 1 for a carried weapon, else 0.
pub fn switch_to_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let to = client_receiver(host, recv)?;
    let slot = to.index();
    let index = if host.profile.game == vcod_common::game::Game::Cod2 {
        Some(known_weapon(host, cx, args)?.1)
    } else {
        weapon_argument(host, cx, args)?
    };
    let Some(index) = index.filter(|&i| host.clients[slot].weapons.holds(i)) else {
        return Ok(Value::Int(0));
    };
    host.client_commands.push(to, format!("a {index}"));
    Ok(Value::Int(1))
}

/// `self takeWeapon(name)` (`PlayerCmd_takeWeapon`, 1.1 game.mp 0x4493c, 1.5 0x3d749): the ammo
/// goes whether or not the weapon was held; `ps.weapon` is left for the weapon machine to put away.
pub fn take_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(index) = weapon_argument(host, cx, args)? else {
        return Ok(Value::Undefined);
    };
    let weapons = host.weapons.clone();
    if let Some(def) = weapons.get(index) {
        let (clip_index, ammo_index) = (def.clip_index, def.ammo_index);
        host.weapon_op(slot, WeaponOp::SetAmmo(ammo_index, 0));
        host.weapon_op(slot, WeaponOp::SetClip(clip_index, 0));
    }
    host.clients[slot].weapons.take_chain(&weapons, index);
    Ok(Value::Undefined)
}

/// `self takeAllWeapons()` (`PlayerCmd_takeAllWeapons`, player method 2):
/// the held bits and every slot cleared here, and the ammo and clip arrays
/// cleared in the sim by the op, since those are the playerstate's alone.
pub fn take_all_weapons(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    host.clients[slot].weapons = crate::weapons::PlayerWeapons::default();
    host.weapon_op(slot, WeaponOp::TakeAll);
    Ok(Value::Undefined)
}

/// `self getWeaponSlotWeapon(slot)` (0x43cf4; object model doc 20): the weapon's name, `"none"` for
/// an empty slot.
pub fn get_weapon_slot_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let client = client_receiver(host, recv)?.index();
    let slot = slot_argument(cx, args)?;
    let index = host.clients[client].weapons.slots[slot] as usize;
    let name = host.weapon_name(index).unwrap_or_else(|| "none".into());
    Ok(Value::String(cx.intern_exact(&name)))
}

/// `self setWeaponSlotWeapon(slot, name)` (0x43df4): the weapon into the named slot, without rounds
/// on CoD1 (coduo-diff.md 22.3), with `startAmmo` on CoD2. `"none"` empties the slot; stock script
/// passes `getWeaponSlotWeapon`'s own answer back in.
pub fn set_weapon_slot_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let client = client_receiver(host, recv)?.index();
    let slot = slot_argument(cx, args)?;
    let rest = args.get(1..).unwrap_or_default();
    let index = match rest.first() {
        Some(Value::String(a)) if cx.resolve(*a).eq_ignore_ascii_case("none") => 0,
        _ => known_weapon(host, cx, rest)?.1,
    };
    let weapons = host.weapons.clone();
    let standing = host.clients[client].weapons.slots[slot] as usize;
    host.clients[client].weapons.take_chain(&weapons, standing);
    if index == 0 {
        return Ok(Value::Undefined);
    }
    let name = host.weapon_name(index).unwrap_or_default();
    let held_before = host.clients[client].weapons.holds(index);
    register_given(host, client, &name, index)?;
    if !never_given(host, index) {
        host.clients[client]
            .weapons
            .give_chain(&weapons, index, slot);
    }
    if host.profile.game == vcod_common::game::Game::Cod2
        && let Some(def) = weapons.get(index)
    {
        top_up_start_ammo(host, client, def, !held_before);
    }
    Ok(Value::Undefined)
}

/// `giveStartAmmo`, and CoD2's `PlayerCmd_SetWeaponSlotWeapon` (Mac 0x1c0a08) past the give:
/// `startAmmo` less the reserve already held. A launcher with `startAmmo` 0 comes out empty and
/// reloads (cod2-combat.md 9.7).
fn top_up_start_ammo(
    host: &mut GameHost,
    client: usize,
    def: &vcod_common::weapon::WeaponDef,
    new: bool,
) {
    let held = host
        .clients
        .get(client)
        .map(|c| &c.ammo)
        .and_then(|a| a.ammo.get(def.ammo_index))
        .copied()
        .map_or(0, i32::from);
    let add = def.start_ammo as i32 - held;
    if add > 0 {
        add_ammo(host, client, def, add, new);
    }
}

/// `Add_Ammo` (1.1 0x4ca10, CoD2 Mac 0x1b0e30): `add` rounds into the reserve; with `fill`, or for
/// a `clipOnly` weapon, what the clip lacks moves out of the reserve. The reserve is capped at
/// `maxAmmo`.
fn add_ammo(
    host: &mut GameHost,
    client: usize,
    def: &vcod_common::weapon::WeaponDef,
    add: i32,
    fill: bool,
) {
    let a = host.clients.get(client).map(|c| c.ammo).unwrap_or_default();
    let (ai, ci) = (def.ammo_index, def.clip_index);
    let mut ammo = a.ammo.get(ai).copied().map_or(0, i32::from) + add;
    let mut clip = a.clip.get(ci).copied().map_or(0, i32::from);
    if fill || def.clip_only {
        let take = (def.clip_size as i32 - clip).min(ammo);
        ammo -= take;
        clip += take;
    }
    if def.clip_only {
        ammo = 0;
        clip = clip.min(def.clip_size as i32);
    }
    ammo = ammo.min(def.max_ammo as i32);
    let r = |n: i32| n.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
    host.weapon_op(client, WeaponOp::SetClip(ci, r(clip)));
    host.weapon_op(client, WeaponOp::SetAmmo(ai, r(ammo)));
}

/// `self setWeaponSlotAmmo(slot, rounds)` (0x44130; object model doc, "The six slot accessors"):
/// the reserve, or the clip of a clip-only weapon, clamped to its maximum. Weapons that share an
/// ammo name share the reserve.
pub fn set_weapon_slot_ammo(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let (client, slot, rounds) = slot_and_rounds(host, cx, recv, args)?;
    let index = host.clients[client].weapons.slots[slot] as usize;
    if let Some(def) = host.weapons.get(index) {
        let op = if def.clip_only {
            WeaponOp::SetClip(def.clip_index, clamp_rounds(rounds, def.clip_size))
        } else {
            WeaponOp::SetAmmo(def.ammo_index, clamp_rounds(rounds, def.max_ammo))
        };
        host.weapon_op(client, op);
    }
    Ok(Value::Undefined)
}

/// `self setWeaponSlotClipAmmo(slot, rounds)` (0x443e4): the clip, clamped to `BG_GetAmmoClipSize`.
/// Stock script writes 999, and a clip past its size would refuse every reload.
pub fn set_weapon_slot_clip_ammo(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Recv,
    args: &[Value],
) -> Ret {
    let (client, slot, rounds) = slot_and_rounds(host, cx, recv, args)?;
    let index = host.clients[client].weapons.slots[slot] as usize;
    if let Some(def) = host.weapons.get(index) {
        let op = WeaponOp::SetClip(def.clip_index, clamp_rounds(rounds, def.clip_size));
        host.weapon_op(client, op);
    }
    Ok(Value::Undefined)
}

/// The two setters' shared clamp: never below 0, never above `cap`.
fn clamp_rounds(rounds: i32, cap: u32) -> i16 {
    rounds.max(0).min(cap.min(i16::MAX as u32) as i32) as i16
}

/// The receiver, slot and round count the two setters share.
fn slot_and_rounds(
    host: &GameHost,
    cx: &Cx,
    recv: Recv,
    args: &[Value],
) -> Result<(usize, usize, i32), ErrorKind> {
    let client = client_receiver(host, recv)?.index();
    let slot = slot_argument(cx, args)?;
    // Clamped as the int it is (0x444d7, 0x444ed), not cut to 16 bits first.
    let rounds = match args.get(1) {
        Some(Value::Int(n)) => *n,
        Some(Value::Float(f)) => *f as i32,
        _ => return Err(ErrorKind::BadType("that builtin takes a round count")),
    };
    Ok((client, slot, rounds))
}

/// The slot-name argument as its index in [`crate::weapons::SLOT_NAMES`]. `"none"`, index 0, is
/// refused like an unknown name (object model doc 20).
fn slot_argument(cx: &Cx, args: &[Value]) -> Result<usize, ErrorKind> {
    let Some(Value::String(name)) = args.first() else {
        return Err(ErrorKind::BadType("that builtin takes a weapon slot name"));
    };
    let name = cx.resolve(*name);
    crate::weapons::SLOT_NAMES
        .iter()
        .position(|s| *s == name)
        .filter(|i| *i > 0)
        .ok_or(ErrorKind::BadType("no such weapon slot"))
}

/// `positionWouldTelefrag(origin)` (0x5a834; object model doc 20): the player box at `origin`
/// against the area tree's client links, not the `origin` fields. A spectator and a dead player are
/// not in it (combat doc 14.7).
pub fn position_would_telefrag(
    host: &mut GameHost,
    _cx: &mut Cx,
    _recv: Recv,
    args: &[Value],
) -> Ret {
    let Some(Value::Vector(at)) = args.first() else {
        return Err(ErrorKind::BadType("positionWouldTelefrag takes an origin"));
    };
    let at = *at;
    // `PM_DEAD`: 6 on CoD1, 7 on 1.7, whose 6 is the living `PM_LASTSTAND`
    // (`GScr_positionWouldTelefrag`).
    let dead = if host.profile.game == vcod_common::game::Game::Cod4 {
        7
    } else {
        6
    };
    // `playerMins`/`playerMaxs`, the standing box the playerstate carries.
    let box_of = pmove::PlayerState::spawn(glam::Vec3::ZERO, 0.0);
    let (mins, maxs) = (box_of.mins(), box_of.maxs());
    let lo = std::array::from_fn(|i| at[i] + mins[i]);
    let hi = std::array::from_fn(|i| at[i] + maxs[i]);
    let hit = host
        .area
        .entities_in_box(lo, hi, vcod_common::movetrace::CONTENTS_BODY as i32)
        .into_iter()
        .any(|n| {
            (n as usize) < crate::server::MAX_CLIENTS
                && host
                    .ents
                    .handle(n)
                    .is_some_and(|id| host.ents.get(id).is_some_and(|e| e.client.is_some()))
                && host.clients.get(n as usize).map(|c| c.pm_type).unwrap_or(0) < dead
        });
    Ok(Value::Int(hit.into()))
}

/// `self setViewmodel(name)` (0x4512c; object model doc 20): kept as a model configstring index,
/// from where `ClientEndFrame` copies it into `ps.viewmodelIndex`.
pub fn set_view_model(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(Value::String(name)) = args.first() else {
        return Err(ErrorKind::BadType("setViewmodel takes a model name"));
    };
    let name = cx.resolve(*name).to_string();
    // `G_ModelIndex("")` is 0 (0x66ee8).
    host.clients[slot].viewmodel = if name.is_empty() {
        0
    } else {
        let cs = host.allocators.index_precached(
            &mut host.configstrings,
            CsRange::Model,
            &name,
            host.initializing,
        )?;
        (cs - model_index_base(host)) as i32
    };
    Ok(Value::Undefined)
}

/// `self shellShock(name, duration)` (0x5bb44; language doc 9): the 1-based slot of `name` among
/// the shellshock configstrings. An unknown name is an error at any time: the scan has no
/// `level.initializing` gate.
pub fn shell_shock(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let [Value::String(a), duration] = args else {
        return Err(ErrorKind::Custom(
            "USAGE: <player> shellshock(<shellshockname>, <duration>)\n".into(),
        ));
    };
    let name = cx.resolve(*a).to_string();
    let (first, last) = host.allocators.layout().bounds(CsRange::ShellShock);
    let Some(index) =
        (first..=last).position(|i| host.configstrings[i].eq_ignore_ascii_case(&name))
    else {
        return Err(ErrorKind::Custom(format!(
            "shellshock '{name}' was not precached\n"
        )));
    };
    let secs = match duration {
        Value::Int(i) => *i as f64,
        Value::Float(f) => f64::from(*f),
        _ => return Err(ErrorKind::BadType("shellshock takes a numeric duration")),
    };
    // `duration * 1000 + 0.5`, truncated, then an unsigned test against
    // 60000, so a negative duration fails it too (0x5bc7a..0x5bcbf).
    let ms = (secs * 1000.0 + 0.5) as i32;
    if ms as u32 > 60_000 {
        let shown = cx
            .format_number(Value::Float(ms as f32 * 0.001))
            .unwrap_or_default();
        return Err(ErrorKind::Custom(format!(
            "duration {shown} should be >= 0 and <= 60"
        )));
    }
    host.clients[slot].life.shellshock = [index as i32 + 1, host.level_time_ms, ms];
    Ok(Value::Undefined)
}

/// `self stopShellShock()` (entity method 29, 0x5f468): the three
/// shellshock fields back to 0.
pub fn stop_shell_shock(host: &mut GameHost, _cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    if !args.is_empty() {
        return Err(ErrorKind::Custom(
            "USAGE: <player> stopshellshock()\n".into(),
        ));
    }
    host.clients[slot].life.shellshock = [0; 3];
    Ok(Value::Undefined)
}

/// `self getViewmodel()` (0x451b4): the configstring's text. Without a viewmodel it is empty;
/// retail's `G_ModelName(0)` is not measured.
pub fn get_view_model(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let name = match host.clients[slot].viewmodel {
        0 => "",
        i => host.configstrings[model_index_base(host) + i as usize].as_str(),
    };
    let atom = cx.intern_exact(name);
    Ok(Value::String(atom))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::commands::one;

    /// 40000 clamps as an int; as 16 bits it would be -25536 and floor to 0.
    #[test]
    fn a_round_count_past_i16_clamps_to_the_cap() {
        assert_eq!(clamp_rounds(40000, 999), 999);
        assert_eq!(clamp_rounds(66535, 999), 999);
        assert_eq!(clamp_rounds(-5, 999), 0);
        assert_eq!(clamp_rounds(50, 999), 50);
        assert_eq!(clamp_rounds(i32::MAX, u32::MAX), i16::MAX);
    }
    use crate::configstrings::CsRange;
    use crate::defs::V1;
    use crate::game::entity::ThinkFn;
    use crate::game::testing::fixture;
    use vcod_gsc::EntId;

    #[test]
    fn a_weapon_op_updates_the_ammo_mirror_in_the_same_frame() {
        use crate::game::host::AmmoArrays;
        let (_vm, mut host) = fixture();
        host.weapon_op(0, WeaponOp::SetAmmo(10, 400));
        host.weapon_op(0, WeaponOp::SetClip(10, 15));
        assert_eq!(host.clients[0].ammo.ammo[10], 400);
        assert_eq!(host.clients[0].ammo.clip[10], 15);
        assert_eq!(host.client_weapon_ops.len(), 2);
        host.weapon_op(0, WeaponOp::TakeAll);
        assert_eq!(host.clients[0].ammo, AmmoArrays::default());
    }

    fn set_origin(host: &mut GameHost, cx: &mut Cx, id: EntId, at: [f32; 3]) {
        let field = cx.intern_folded("origin");
        host.set_field(cx, id, field, Value::Vector(at)).unwrap();
    }

    /// Retail: `Scr_SetAngles` (0x5c660) into `G_SetAngle` (combat doc 3.7).
    #[test]
    fn a_players_angles_are_the_turn_his_body_is_posed_in() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let field = cx.intern_folded("angles");
            host.set_field(cx, c, field, Value::Vector([10.0, 20.0, 30.0]))
                .unwrap();
            assert_eq!(host.dobj_posed[0].angles(), [10.0, 20.0, 30.0]);
            let args = [Value::Vector([-5.0, 90.0, 0.0])];
            set_player_angles(&mut host, cx, Some(Target::Entity(c)), &args).unwrap();
            assert_eq!(host.dobj_posed[0].angles(), [-5.0, 90.0, 0.0]);
            assert_eq!(
                host.get_field(cx, c, field),
                Value::Vector([-5.0, 90.0, 0.0])
            );
        });
    }

    #[test]
    fn set_viewmodel_stores_a_model_index_and_reads_the_name_back() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let recv = Some(Target::Entity(c));
            let name = Value::String(cx.intern_exact("xmodel/viewmodel_hands_us"));
            set_view_model(&mut host, cx, recv, &[name]).unwrap();

            assert_eq!(host.clients[0].viewmodel, 1);
            let (first, _) = CsRange::Model.bounds();
            assert_eq!(host.configstrings[first], "xmodel/viewmodel_hands_us");
            match get_view_model(&mut host, cx, recv, &[]).unwrap() {
                Value::String(a) => assert_eq!(cx.resolve(a), "xmodel/viewmodel_hands_us"),
                v => panic!("{v:?}"),
            }
        });
    }

    /// Language doc 9.
    #[test]
    fn shellshock_writes_the_three_fields_and_refuses_as_retail() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let recv = Some(Target::Entity(c));
            let (first, _) = CsRange::ShellShock.bounds();
            host.configstrings.set(first, "default");
            host.configstrings.set(first + 1, "groggy");
            host.level_time_ms = 1250;
            let s = |cx: &mut Cx, t: &str| Value::String(cx.intern_exact(t));
            let args = [s(cx, "GROGGY"), Value::Float(1.5)];
            shell_shock(&mut host, cx, recv, &args).unwrap();
            assert_eq!(host.clients[0].life.shellshock, [2, 1250, 1500]);
            let args = [s(cx, ""), Value::Int(0)];
            shell_shock(&mut host, cx, recv, &args).unwrap();
            assert_eq!(host.clients[0].life.shellshock, [3, 1250, 0]);

            let args = [s(cx, "default"), Value::Int(61)];
            assert_eq!(
                shell_shock(&mut host, cx, recv, &args),
                Err(ErrorKind::Custom(
                    "duration 61 should be >= 0 and <= 60".into()
                ))
            );
            let args = [s(cx, "default"), Value::Float(-0.25)];
            assert!(shell_shock(&mut host, cx, recv, &args).is_err());
            host.initializing = true;
            let args = [s(cx, "pain"), Value::Int(1)];
            assert_eq!(
                shell_shock(&mut host, cx, recv, &args),
                Err(ErrorKind::Custom(
                    "shellshock 'pain' was not precached\n".into()
                ))
            );

            stop_shell_shock(&mut host, cx, recv, &[]).unwrap();
            assert_eq!(host.clients[0].life.shellshock, [0; 3]);
        });
    }

    #[test]
    fn set_viewmodel_refuses_a_non_client() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let recv = Some(Target::Entity(e));
            let name = Value::String(cx.intern_exact("xmodel/viewmodel_hands_us"));
            assert!(set_view_model(&mut host, cx, recv, &[name]).is_err());
            assert!(get_view_model(&mut host, cx, recv, &[]).is_err());
        });
    }

    #[test]
    fn is_on_ground_reads_the_host_mirror_and_refuses_a_non_client() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let recv = Some(Target::Entity(c));
            host.clients[0].on_ground = true;
            assert_eq!(
                is_on_ground(&mut host, cx, recv, &[]).unwrap(),
                Value::Int(1)
            );
            host.clients[0].on_ground = false;
            assert_eq!(
                is_on_ground(&mut host, cx, recv, &[]).unwrap(),
                Value::Int(0)
            );

            let prop = host.ents.spawn(cx).unwrap();
            let non_client = Some(Target::Entity(prop));
            assert!(is_on_ground(&mut host, cx, non_client, &[]).is_err());
        });
    }

    #[test]
    fn is_looking_at_reads_the_host_mirror_of_the_aim_trace() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let recv = Some(Target::Entity(c));
            let zone = host.ents.spawn(cx).unwrap();
            let other = host.ents.spawn(cx).unwrap();
            host.clients[0].life.lookat = Some(zone);
            let ask = |host: &mut GameHost, cx: &mut Cx, args: &[Value]| {
                is_looking_at(host, cx, recv, args).unwrap()
            };
            assert_eq!(ask(&mut host, cx, &[Value::Entity(zone)]), Value::Int(1));
            assert_eq!(ask(&mut host, cx, &[Value::Entity(other)]), Value::Int(0));
            assert_eq!(ask(&mut host, cx, &[Value::Int(3)]), Value::Int(0));
            host.clients[0].life.lookat = None;
            assert_eq!(ask(&mut host, cx, &[Value::Entity(zone)]), Value::Int(0));

            let non_client = Some(Target::Entity(other));
            assert!(is_looking_at(&mut host, cx, non_client, &[Value::Entity(zone)]).is_err());
        });
    }

    /// The link decides, not the `origin` field; boxes 31 apart touch, 40 apart do not.
    #[test]
    fn a_spawn_point_inside_another_player_would_telefrag() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let body = vcod_common::movetrace::CONTENTS_BODY as i32;
            let a = host.ents.spawn_client(cx, 0, None).unwrap();
            set_origin(&mut host, cx, a, [0.0, 0.0, 0.0]);
            host.link_client(0, [0.0; 3], host.client_box(0), body, true);
            let b = host.ents.spawn_client(cx, 1, None).unwrap();
            set_origin(&mut host, cx, b, [512.0, 0.0, 0.0]);
            host.link_client(1, [512.0, 0.0, 0.0], host.client_box(1), body, true);
            let c = host.ents.spawn_client(cx, 2, None).unwrap();
            set_origin(&mut host, cx, c, [0.0, 512.0, 0.0]);
            let recv = Some(Target::Entity(b));
            let ask = |host: &mut GameHost, cx: &mut Cx, at: [f32; 3]| {
                position_would_telefrag(host, cx, recv, &[Value::Vector(at)]).unwrap()
            };

            assert_eq!(ask(&mut host, cx, [0.0, 0.0, 0.0]), Value::Int(1));
            assert_eq!(ask(&mut host, cx, [24.0, 0.0, 0.0]), Value::Int(1));
            assert_eq!(ask(&mut host, cx, [31.0, 0.0, 0.0]), Value::Int(1));
            assert_eq!(ask(&mut host, cx, [40.0, 0.0, 0.0]), Value::Int(0));
            assert_eq!(ask(&mut host, cx, [512.0, 512.0, 0.0]), Value::Int(0));
            // `c`'s origin says it stands here, but it never linked.
            assert_eq!(ask(&mut host, cx, [0.0, 512.0, 0.0]), Value::Int(0));
            host.clients[0].pm_type = 6;
            assert_eq!(ask(&mut host, cx, [0.0, 0.0, 0.0]), Value::Int(0));
        });
    }

    /// Retail tests `ent->client`.
    #[test]
    fn a_map_entity_on_the_spot_does_not_telefrag() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let prop = host.ents.spawn(cx).unwrap();
            set_origin(&mut host, cx, prop, [0.0, 0.0, 0.0]);
            let here = Value::Vector([0.0, 0.0, 0.0]);
            assert_eq!(
                position_would_telefrag(&mut host, cx, None, &[here]).unwrap(),
                Value::Int(0)
            );
        });
    }

    /// `setSpawnWeapon` takes only a held weapon, retail's `COM_BitCheck` guard.
    #[test]
    fn the_spawn_loadout_builds_the_captured_weapon_words() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 0, None).unwrap();
            let t = Some(Target::Entity(e));
            let named = |cx: &mut Cx, n: &str| Value::String(cx.intern_exact(n));
            for w in ["colt_mp", "fraggrenade_mp", "m1carbine_mp"] {
                let arg = named(cx, w);
                give_weapon(&mut host, cx, t, &[arg]).unwrap();
                give_max_ammo(&mut host, cx, t, &[arg]).unwrap();
            }
            let carbine = named(cx, "m1carbine_mp");
            set_spawn_weapon(&mut host, cx, t, &[carbine]).unwrap();
            assert_eq!(host.clients[0].weapons.held as u32 as i32, 4368);
            assert_eq!(host.clients[0].weapons.current, 12);

            // Never given, so never selected.
            let sten = named(cx, "sten_mp");
            set_spawn_weapon(&mut host, cx, t, &[sten]).unwrap();
            assert_eq!(host.clients[0].weapons.current, 12);

            for bogus in ["none", "not_a_weapon_mp"] {
                let arg = [named(cx, bogus)];
                let mut ask = |f: Builtin| f(&mut host, cx, t, &arg);
                assert!(ask(give_weapon).is_err(), "giveWeapon {bogus}");
                assert_eq!(ask(switch_to_weapon), Ok(Value::Int(0)), "{bogus}");
                for (name, silent) in [
                    ("setSpawnWeapon", set_spawn_weapon as Builtin),
                    ("giveMaxAmmo", give_max_ammo),
                    ("giveStartAmmo", give_start_ammo),
                    ("takeWeapon", take_weapon),
                ] {
                    assert_eq!(ask(silent), Ok(Value::Undefined), "{name} {bogus}");
                }
            }
            host.profile = &crate::game::profile::COD2;
            let none = named(cx, "none");
            assert!(switch_to_weapon(&mut host, cx, t, &[none]).is_err());
            assert_eq!(host.clients[0].weapons.held as u32 as i32, 4368);
            assert_eq!(host.clients[0].weapons.current, 12);
        });
    }

    /// The lines captured in cod11-hud-protocol.md 0.1.
    #[test]
    fn the_join_commands_render_the_way_retail_sent_them() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 3, None).unwrap();
            let t = Some(Target::Entity(e));
            host.allocators
                .index(&mut host.configstrings, CsRange::Menu, "team_russiangerman")
                .unwrap();
            host.allocators
                .index(&mut host.configstrings, CsRange::Menu, "weapon_russian")
                .unwrap();

            let name = Value::String(cx.intern_exact("g_scriptMainMenu"));
            let value = Value::String(cx.intern_exact("team_russiangerman"));
            set_client_cvar(&mut host, cx, t, &[name, value]).unwrap();
            let tab = Value::String(cx.intern_exact("scr_showweapontab"));
            set_client_cvar(&mut host, cx, t, &[tab, Value::Int(0)]).unwrap();
            let objective = Value::String(cx.intern_exact("cg_objectiveText"));
            let text = Value::Localized(cx.intern_exact("DM_KILL_OTHER_PLAYERS"));
            set_client_cvar(&mut host, cx, t, &[objective, text]).unwrap();
            let menu = Value::String(cx.intern_exact("weapon_russian"));
            open_menu(&mut host, cx, t, &[menu]).unwrap();

            assert_eq!(
                host.client_commands,
                vec![
                    (
                        one(3),
                        "v g_scriptMainMenu \"team_russiangerman\"".to_string()
                    ),
                    (one(3), "v scr_showweapontab \"0\"".to_string()),
                    (
                        one(3),
                        "v cg_objectiveText \"DM_KILL_OTHER_PLAYERS\u{15}\"".to_string()
                    ),
                    (one(3), "t 1".to_string()),
                ]
            );
        });
    }

    /// `t %i 1` (0x454b4).
    #[test]
    fn open_menu_no_mouse_sends_the_slot_and_a_one() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 2, None).unwrap();
            host.allocators
                .index(&mut host.configstrings, CsRange::Menu, "weapon_russian")
                .unwrap();
            let menu = Value::String(cx.intern_exact("weapon_russian"));
            let r = open_menu_no_mouse(&mut host, cx, Some(Target::Entity(e)), &[menu]);
            assert!(matches!(r, Ok(Value::Int(1))));
            assert_eq!(host.client_commands, vec![(one(2), "t 0 1".to_string())]);
        });
    }

    /// From `tests/fixtures/netchan/mp_carentan-dm-mapchange.txt`.
    #[test]
    fn a_localized_value_carries_its_substitution_arguments() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.connect_client(cx, 0, "vcod").unwrap();
            let cvar = Value::String(cx.intern_exact("cg_objectiveText"));
            let text = Value::Localized(cx.intern_exact("MPSCRIPT_WINS"));
            set_client_cvar(
                &mut host,
                cx,
                Some(Target::Entity(e)),
                &[cvar, text, Value::Entity(e)],
            )
            .unwrap();
            assert_eq!(
                host.client_commands,
                vec![(
                    one(0),
                    "v cg_objectiveText \"MPSCRIPT_WINS\u{15}vcod^7\"".to_string()
                )]
            );
        });
    }

    /// 0x447b2; no capture shows it, since no stock call passes a quote.
    #[test]
    fn a_quote_in_a_cvar_value_cannot_close_its_own_argument() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 0, None).unwrap();
            let name = Value::String(cx.intern_exact("cg_objectiveText"));
            let value = Value::String(cx.intern_exact("say \"hi\" now"));
            set_client_cvar(&mut host, cx, Some(Target::Entity(e)), &[name, value]).unwrap();
            assert_eq!(
                host.client_commands,
                vec![(one(0), "v cg_objectiveText \"say 'hi' now\"".to_string())]
            );
        });
    }

    /// Retail's `Menu '%s' was not precached`.
    #[test]
    fn an_unprecached_menu_and_a_non_client_receiver_are_errors() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let client = host.ents.spawn_client(cx, 0, None).unwrap();
            let menu = Value::String(cx.intern_exact("team_russiangerman"));
            assert!(open_menu(&mut host, cx, Some(Target::Entity(client)), &[menu]).is_err());

            let prop = host.ents.spawn(cx).unwrap();
            host.allocators
                .index(&mut host.configstrings, CsRange::Menu, "team_russiangerman")
                .unwrap();
            assert!(open_menu(&mut host, cx, Some(Target::Entity(prop)), &[menu]).is_err());
            assert!(host.client_commands.is_empty());
        });
    }

    #[test]
    fn getcurrentweapon_names_what_the_client_holds() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let recv = Some(Target::Entity(c));
            let name =
                |host: &mut GameHost, cx: &mut Cx| match get_current_weapon(host, cx, recv, &[])
                    .unwrap()
                {
                    Value::String(a) => cx.resolve(a).to_string(),
                    v => panic!("{v:?}"),
                };
            assert_eq!(name(&mut host, cx), "none");
            host.clients[0].weapons.current = V1.weapon_index("m1carbine_mp").unwrap() as u8;
            assert_eq!(name(&mut host, cx), "m1carbine_mp");
        });
    }

    /// Format string 0x73204.
    #[test]
    fn closemenu_queues_the_bare_u_command() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 3, None).unwrap();
            close_menu(&mut host, cx, Some(Target::Entity(c)), &[]).unwrap();
            assert_eq!(host.client_commands, vec![(one(3), "u".to_string())]);
            let prop = host.ents.spawn(cx).unwrap();
            assert!(close_menu(&mut host, cx, Some(Target::Entity(prop)), &[]).is_err());
        });
    }

    #[test]
    fn dropitem_drops_the_weapon_with_its_rounds_and_the_owner_lockout() {
        let (mut vm, mut host) = fixture();
        host.weapons = std::rc::Rc::new(crate::game::pickup::tests_table());
        host.level_time_ms = 5_000;
        let carbine = V1.weapon_index("m1carbine_mp").unwrap();
        let (clip_index, ammo_index) = {
            let d = host.weapons.get(carbine).unwrap();
            (d.clip_index, d.ammo_index)
        };
        host.clients[0].weapons.give(carbine, 1);
        host.clients[0].ammo.ammo[ammo_index] = 400;
        host.clients[0].ammo.clip[clip_index] = 12;
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            set_origin(&mut host, cx, c, [16.0, -32.0, 8.0]);
            let name = Value::String(cx.intern_exact("m1carbine_mp"));
            let Value::Entity(id) =
                drop_item(&mut host, cx, Some(Target::Entity(c)), &[name]).unwrap()
            else {
                panic!("dropItem returns the item");
            };
            let item = host.ents.get(id).unwrap().item.unwrap();
            assert_eq!(item.index as usize, carbine);
            assert_eq!(item.clip, 12);
            assert_eq!(item.owner, Some(0));
            assert!(item.dropped);
            assert_eq!(item.ground, 0, "a dropItem drop is in the air");
            assert!(item.pos.is_some());
            let count = cx.intern_folded("count");
            assert_eq!(host.get_field(cx, id, count), Value::Int(400));
            let e = host.ents.get(id).unwrap();
            assert_eq!(e.think, Some(ThinkFn::ClearOwner));
            assert_eq!(e.nextthink, 6_000);
        });
        assert!(!host.clients[0].weapons.holds(carbine));
        assert_eq!(host.clients[0].ammo.ammo[ammo_index], 0);
        assert_eq!(host.clients[0].ammo.clip[clip_index], 0);
        assert!(host.ents.run_thinks(6_000).is_empty());
        let (id, _) = host
            .ents
            .iter_inuse()
            .find(|(_, e)| e.item.is_some())
            .unwrap();
        assert_eq!(host.ents.get(id).unwrap().item.unwrap().owner, None);
    }

    #[test]
    fn dropitem_of_a_weapon_not_held_drops_nothing() {
        let (mut vm, mut host) = fixture();
        host.weapons = std::rc::Rc::new(crate::game::pickup::tests_table());
        let carbine = V1.weapon_index("m1carbine_mp").unwrap();
        host.clients[0].weapons.give(carbine, 1);
        let held = host.clients[0].weapons;
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let name = Value::String(cx.intern_exact("fg42_mp"));
            assert_eq!(
                drop_item(&mut host, cx, Some(Target::Entity(c)), &[name]).unwrap(),
                Value::Undefined
            );
        });
        assert_eq!(host.ents.iter_inuse().count(), 1);
        assert!(host.client_weapon_ops.is_empty());
        assert_eq!(host.clients[0].weapons, held);
    }

    #[test]
    fn dropitem_of_health_launches_it_without_a_spin() {
        let (mut vm, mut host) = fixture();
        let held = host.clients[0].weapons;
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let name = Value::String(cx.intern_exact("item_health"));
            let Value::Entity(id) =
                drop_item(&mut host, cx, Some(Target::Entity(c)), &[name]).unwrap()
            else {
                panic!("dropItem returns the item");
            };
            let item = host.ents.get(id).unwrap().item.unwrap();
            assert_eq!(item.index, 68);
            assert!(item.pos.is_some() && item.apos.is_none());
            let cn = cx.intern_folded("classname");
            let Value::String(s) = host.get_field(cx, id, cn) else {
                panic!("a classname");
            };
            assert_eq!(cx.resolve(s), "item_health");
        });
        assert_eq!(host.clients[0].weapons, held);
    }

    #[test]
    fn dropitem_none_drops_nothing_and_does_not_raise() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let name = Value::String(cx.intern_exact("none"));
            assert_eq!(
                drop_item(&mut host, cx, Some(Target::Entity(c)), &[name]).unwrap(),
                Value::Undefined
            );
            assert_eq!(host.ents.iter_inuse().count(), 1, "no item was spawned");
            assert!(host.client_weapon_ops.is_empty(), "no ammo was cleared");
        });
    }

    /// Stock `dm.gsc` runs `self dropItem(self getcurrentweapon());` with no guard; an error there
    /// kills the thread before its `respawn()`.
    #[test]
    fn a_killed_callback_that_drops_none_runs_past_it() {
        use crate::game::combat::Hit;
        use crate::game::host::{ClientEvent, Vitals};
        use crate::game::script::{CALLBACK_SETUP, ScriptRuntime};

        const CALLBACKS: &str = r#"
            main() {}
            CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {
                self finishPlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc);
            }
            CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {
                self dropItem("none");
                self.buried = "yes";
            }
        "#;

        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, CALLBACKS);
        for (slot, name) in [(0, "victim"), (1, "killer")] {
            rt.push_client_event(ClientEvent::Connect {
                slot,
                name: name.into(),
            });
        }
        rt.run_frame(0);
        rt.host.clients[0].vitals = Vitals {
            health: 10,
            max_health: 100,
            dead: false,
            takedamage: true,
        };
        rt.deliver_hits(vec![Hit {
            victim: 0,
            attacker: Some(crate::game::combat::Attacker::Client(1)),
            inflictor: None,
            damage: 45,
            dflags: 0,
            mod_: "MOD_RIFLE_BULLET",
            weapon: "m1carbine_mp".into(),
            point: [0.0; 3],
            dir: [1.0, 0.0, 0.0],
            hitloc: "torso_upper",
        }]);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(rt.client_field(0, "buried").as_deref(), Some("yes"));
    }

    #[test]
    fn cloneplayer_pushes_the_mirrored_state_into_the_body_queue() {
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 2, None).unwrap();
            let recv = Some(Target::Entity(c));
            assert_eq!(
                clone_player(&mut host, cx, recv, &[]).unwrap(),
                Value::Undefined
            );
            assert_eq!(host.bodies.entities().count(), 0, "no mirror, no corpse");

            let mut state = vcod_common::net::msg::EntityState::null(p);
            state.number = 2;
            let set = |s: &mut vcod_common::net::msg::EntityState, n: &str, v: i32| {
                s.fields[vcod_common::net::msg::EntityState::field_index(p, n).unwrap()] = v;
            };
            set(&mut state, "clientNum", 2);
            set(&mut state, "legsAnim", 700);
            host.clients[2].entity_state = Some(state);
            let Value::Entity(id) = clone_player(&mut host, cx, recv, &[]).unwrap() else {
                panic!("the corpse comes back as an entity");
            };

            let (number, body) = host.bodies.entities().next().unwrap();
            assert_eq!(number, crate::game::bodies::BODY_FIRST);
            assert_eq!(id.0, number);
            assert_eq!(body.field_i32(p, "eType"), crate::game::bodies::ET_CORPSE);
            assert_eq!(body.field_i32(p, "clientNum"), 2);
            assert_eq!(body.field_i32(p, "legsAnim"), 700);

            // `delete`'s free takes it off the wire.
            host.free_entity(id);
            assert_eq!(host.bodies.entities().count(), 0);
        });
    }

    /// 60 entity fields on UO, 59 before it.
    #[test]
    fn cloneplayer_builds_the_corpse_in_the_host_s_field_table() {
        use crate::game::profile;
        use vcod_common::net::msg::EntityState;
        for game in [&profile::COD1_11, &profile::COD1_15, &profile::COD1_UO] {
            let mut vm = vcod_gsc::Vm::new();
            let mut host = GameHost::new(game, vec![String::new(); 2048]);
            let p = host.defs.proto;
            vm.with_cx(|cx| {
                let c = host.ents.spawn_client(cx, 2, None).unwrap();
                let mut state = EntityState::null(p);
                state.fields[EntityState::field_index(p, "legsAnim").unwrap()] = 700;
                host.clients[2].entity_state = Some(state);
                clone_player(&mut host, cx, Some(Target::Entity(c)), &[]).unwrap();
                let (_, body) = host.bodies.entities().next().unwrap();
                assert_eq!(body.fields.len(), p.entity_fields.len());
                assert_eq!(body.field_i32(p, "legsAnim"), 700);
            });
        }
    }

    /// A host with the shipped weapon files mounted, `None` without the paks.
    fn armed_fixture() -> Option<(vcod_gsc::Vm, GameHost)> {
        let fs = std::rc::Rc::new(vcod_common::testing::game_fs()?);
        let (vm, mut host) = fixture();
        host.weapons = std::rc::Rc::new(crate::weapons::WeaponTable::load(&*fs, &crate::defs::V1));
        host.fs = Some(fs);
        Some((vm, host))
    }

    #[test]
    fn giving_an_unregistered_weapon_past_initialization_is_an_error() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 0, None).unwrap();
            let t = Some(Target::Entity(e));
            let colt = Value::String(cx.intern_exact("colt_mp"));
            give_weapon(&mut host, cx, t, &[colt]).unwrap();
            host.initializing = false;
            host.clients[0].weapons = Default::default();
            give_weapon(&mut host, cx, t, &[colt]).unwrap();
            let mp40 = Value::String(cx.intern_exact("mp40_mp"));
            assert_eq!(
                give_weapon(&mut host, cx, t, &[mp40]).err(),
                Some(ErrorKind::Custom(
                    "game tried to register the item 'mp40_mp' after initialization finished"
                        .into()
                ))
            );
            assert!(
                !host.clients[0]
                    .weapons
                    .holds(V1.weapon_index("mp40_mp").unwrap())
            );
        });
    }

    #[test]
    fn a_turret_class_weapon_is_never_given() {
        let Some((mut vm, mut host)) = armed_fixture() else {
            return;
        };
        let mg = V1.weapon_index("mg42_bipod_stand_mp").unwrap();
        assert_eq!(host.weapons.get(mg).unwrap().weapon_class, "turret");
        host.initializing = false;
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 0, None).unwrap();
            let t = Some(Target::Entity(e));
            let arg = Value::String(cx.intern_exact("mg42_bipod_stand_mp"));
            give_weapon(&mut host, cx, t, &[arg]).unwrap();
            let slot = Value::String(cx.intern_exact("primary"));
            set_weapon_slot_weapon(&mut host, cx, t, &[slot, arg]).unwrap();
        });
        assert!(!host.clients[0].weapons.holds(mg));
        assert_eq!(host.clients[0].weapons.slots[1], 0);
    }

    /// The stock allies loadout on client 0, with the ops it pushed dropped:
    /// what the three tests below start from.
    fn loadout(host: &mut GameHost, cx: &mut Cx) -> EntId {
        let e = host.ents.spawn_client(cx, 0, None).unwrap();
        let t = Some(Target::Entity(e));
        for w in ["colt_mp", "fraggrenade_mp", "m1carbine_mp"] {
            let arg = Value::String(cx.intern_exact(w));
            give_weapon(host, cx, t, &[arg]).unwrap();
        }
        let carbine = Value::String(cx.intern_exact("m1carbine_mp"));
        set_spawn_weapon(host, cx, t, &[carbine]).unwrap();
        host.client_weapon_ops.clear();
        e
    }

    /// A player standing on the test floor, for the tests that run the
    /// weapon machine: only `(Normal, Some(world))` steps it.
    fn player_sim() -> crate::spectate::ClientSim {
        let angles = vcod_common::net::msg::NULL_USERCMD.angles;
        let mut sim = crate::spectate::ClientSim::spectator([0.0, 0.0, 8.0], 0.0, angles);
        sim.become_player([0.0, 0.0, 8.0], 0.0, angles);
        sim
    }

    #[test]
    fn the_slot_builtins_read_and_load_the_weapon_in_a_slot() {
        let Some((mut vm, mut host)) = armed_fixture() else {
            return;
        };
        let carbine = V1.weapon_index("m1carbine_mp").unwrap();
        let (ammo_index, clip_index) = {
            let def = host.weapons.get(carbine).expect("the carbine");
            (def.ammo_index, def.clip_index)
        };
        vm.with_cx(|cx| {
            let e = loadout(&mut host, cx);
            let t = Some(Target::Entity(e));
            let name = |host: &mut GameHost, cx: &mut Cx, slot: &str| {
                let arg = Value::String(cx.intern_exact(slot));
                match get_weapon_slot_weapon(host, cx, t, &[arg]).unwrap() {
                    Value::String(a) => cx.resolve(a).to_string(),
                    v => panic!("{v:?}"),
                }
            };
            assert_eq!(name(&mut host, cx, "primary"), "m1carbine_mp");
            assert_eq!(name(&mut host, cx, "pistol"), "colt_mp");
            assert_eq!(name(&mut host, cx, "grenade"), "fraggrenade_mp");
            assert_eq!(name(&mut host, cx, "primaryb"), "none");

            // `sd.gsc`'s 999 lands as the carbine file's `maxAmmo` 400 and
            // `clipSize` 15: both setters clamp (retail 0x442a4, 0x444ed).
            let primary = Value::String(cx.intern_exact("primary"));
            let args = [primary, Value::Int(999)];
            set_weapon_slot_ammo(&mut host, cx, t, &args).unwrap();
            set_weapon_slot_clip_ammo(&mut host, cx, t, &args).unwrap();
            assert_eq!(
                host.client_weapon_ops,
                vec![
                    (0, WeaponOp::SetAmmo(ammo_index, 400)),
                    (0, WeaponOp::SetClip(clip_index, 15)),
                ]
            );

            let bogus = Value::String(cx.intern_exact("holster"));
            assert!(get_weapon_slot_weapon(&mut host, cx, t, &[bogus]).is_err());
            let args = [bogus, Value::Int(1)];
            assert!(set_weapon_slot_ammo(&mut host, cx, t, &args).is_err());
            assert!(set_weapon_slot_clip_ammo(&mut host, cx, t, &args).is_err());
        });
    }

    #[test]
    fn setweaponslotweapon_gives_the_weapon_without_rounds() {
        let Some((mut vm, mut host)) = armed_fixture() else {
            return;
        };
        let thompson = V1.weapon_index("thompson_mp").unwrap();
        vm.with_cx(|cx| {
            let e = loadout(&mut host, cx);
            let t = Some(Target::Entity(e));
            // Never given, so there is nothing to switch to yet.
            let name = Value::String(cx.intern_exact("thompson_mp"));
            assert!(matches!(
                switch_to_weapon(&mut host, cx, t, &[name]),
                Ok(Value::Int(0))
            ));

            let primary = Value::String(cx.intern_exact("primary"));
            set_weapon_slot_weapon(&mut host, cx, t, &[primary, name]).unwrap();
            match get_weapon_slot_weapon(&mut host, cx, t, &[primary]).unwrap() {
                Value::String(a) => assert_eq!(cx.resolve(a), "thompson_mp"),
                v => panic!("{v:?}"),
            }
            assert!(host.clients[0].weapons.holds(thompson));
            // `BG_GivePlayerWeapon` holds the select-fire mode beside it.
            let semi = V1.weapon_index("thompson_semi_mp").unwrap();
            assert!(host.clients[0].weapons.holds(semi));
            assert!(!host.clients[0].weapons.slots.contains(&(semi as u8)));
            switch_to_weapon(&mut host, cx, t, &[name]).unwrap();

            // A bad slot name and a weapon no file backs are both errors.
            let bogus = Value::String(cx.intern_exact("holster"));
            assert!(set_weapon_slot_weapon(&mut host, cx, t, &[bogus, name]).is_err());
            let nothing = Value::String(cx.intern_exact("not_a_weapon_mp"));
            assert!(set_weapon_slot_weapon(&mut host, cx, t, &[primary, nothing]).is_err());
        });
        assert_eq!(host.client_weapon_ops, vec![]);
    }

    /// `sd.gsc`'s `spawnPlayer` passes a stashed `"none"` for a player with one primary.
    #[test]
    fn setweaponslotweapon_takes_the_slot_and_none_leaves_it_empty() {
        let Some((mut vm, mut host)) = armed_fixture() else {
            return;
        };
        let thompson = V1.weapon_index("thompson_mp").unwrap();
        vm.with_cx(|cx| {
            let e = loadout(&mut host, cx);
            let t = Some(Target::Entity(e));
            let primary = Value::String(cx.intern_exact("primary"));
            let name = Value::String(cx.intern_exact("thompson_mp"));
            set_weapon_slot_weapon(&mut host, cx, t, &[primary, name]).unwrap();
            assert!(host.clients[0].weapons.holds(thompson));

            let none = Value::String(cx.intern_exact("none"));
            set_weapon_slot_weapon(&mut host, cx, t, &[primary, none]).unwrap();
            assert!(!host.clients[0].weapons.holds(thompson));
            match get_weapon_slot_weapon(&mut host, cx, t, &[primary]).unwrap() {
                Value::String(a) => assert_eq!(cx.resolve(a), "none"),
                v => panic!("{v:?}"),
            }
            // An already empty slot emptied again is a no-op, not an error.
            set_weapon_slot_weapon(&mut host, cx, t, &[primary, none]).unwrap();
        });
    }

    #[test]
    fn takeallweapons_empties_the_host_copy_and_the_sims_arrays() {
        let Some((mut vm, mut host)) = armed_fixture() else {
            return;
        };
        vm.with_cx(|cx| {
            let e = loadout(&mut host, cx);
            take_all_weapons(&mut host, cx, Some(Target::Entity(e)), &[]).unwrap();
        });
        assert_eq!(
            host.clients[0].weapons,
            crate::weapons::PlayerWeapons::default()
        );
        assert_eq!(host.client_weapon_ops, vec![(0, WeaponOp::TakeAll)]);

        let mut sim = player_sim();
        sim.ps.ammo[3] = 56;
        sim.ps.ammoclip[10] = 15;
        // The mirror `Server` runs before the ops, then the op itself.
        sim.ps.weapons_held = host.clients[0].weapons.held;
        sim.ps.weapon_slots = host.clients[0].weapons.slots;
        crate::server::apply_weapon_op(&mut sim, host.client_weapon_ops[0].1);
        assert_eq!(sim.ps.weapons_held, 0);
        assert_eq!(sim.ps.weapon_slots, [0; crate::weapons::NUM_SLOTS]);
        assert_eq!(sim.ps.ammo, [0; vcod_common::pmove::weapon::NUM_AMMO]);
        assert_eq!(sim.ps.ammoclip, [0; vcod_common::pmove::weapon::NUM_AMMO]);
    }

    /// The host's own copy stays: the mirror would force the target weapon in ahead of the putaway.
    #[test]
    fn switchtoweapon_goes_through_the_putaway_and_the_raise() {
        use vcod_common::pmove::weapon::{EV_PUTAWAY_WEAPON, EV_RAISE_WEAPON};
        let Some((mut vm, mut host)) = armed_fixture() else {
            return;
        };
        let (carbine, colt) = (
            V1.weapon_index("m1carbine_mp").unwrap(),
            V1.weapon_index("colt_mp").unwrap(),
        );
        vm.with_cx(|cx| {
            let e = loadout(&mut host, cx);
            let t = Some(Target::Entity(e));
            let arg = Value::String(cx.intern_exact("colt_mp"));
            assert!(matches!(
                switch_to_weapon(&mut host, cx, t, &[arg]),
                Ok(Value::Int(1))
            ));
            // Never given: 0, and nothing sent (0x44cc4).
            let sten = Value::String(cx.intern_exact("sten_mp"));
            assert!(matches!(
                switch_to_weapon(&mut host, cx, t, &[sten]),
                Ok(Value::Int(0))
            ));
        });
        assert_eq!(host.client_commands, vec![(one(0), format!("a {colt}"))]);
        assert!(host.client_weapon_ops.is_empty());
        assert_eq!(
            host.clients[0].weapons.current, carbine as u8,
            "the machine picks the weapon up, not the builtin"
        );

        let world = vcod_common::collision::test_world(&[]);
        let world = vcod_common::movetrace::MoveWorld::bare(&world);
        // The cgame selects what `a` names and asks for it in every cmd.
        let cmd = vcod_common::net::msg::UserCmd {
            weapon: colt as u8,
            ..vcod_common::net::msg::NULL_USERCMD
        };
        let mut sim = player_sim();
        sim.ps.weapons_held = host.clients[0].weapons.held;
        sim.ps.weapon_slots = host.clients[0].weapons.slots;
        sim.ps.weapon = host.clients[0].weapons.current;
        let events = sim.step(&cmd, 0.05, Some(world), host.weapons.defs());
        assert_eq!(events[0].event, EV_PUTAWAY_WEAPON);
        assert_eq!(sim.ps.weapon, carbine as u8, "still the carbine, mid-drop");

        let mut raised = Vec::new();
        for _ in 0..40 {
            let events = sim.step(&cmd, 0.05, Some(world), host.weapons.defs());
            raised.extend(events.into_iter().map(|e| e.event));
        }
        assert!(raised.contains(&EV_RAISE_WEAPON), "raised: {raised:?}");
        assert!(!raised.contains(&EV_PUTAWAY_WEAPON), "one putaway, not two");
        assert_eq!(sim.ps.weapon, colt as u8);
    }

    /// `SetClientViewAngle` writes `r.currentAngles` (0x4209f).
    #[test]
    fn setplayerangles_queues_the_view_for_the_sim() {
        use crate::game::host::ClientEvent;
        use crate::game::script::ScriptRuntime;
        let mut rt = ScriptRuntime::for_test(
            r#"
            main() {}
            look() {
                self setPlayerAngles((10, 90, 0));
                self.seen = self.angles[1];
            }
        "#,
        );
        rt.push_client_event(ClientEvent::Connect {
            slot: 0,
            name: "p".into(),
        });
        rt.run_frame(0);
        let e = rt.client_entity(0).unwrap();
        rt.start_thread_for_test(e, "look");
        rt.run_frame(50);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(rt.client_field(0, "seen").as_deref(), Some("90"));
        let ops = std::mem::take(&mut rt.host.client_sim_ops);
        assert_eq!(
            ops,
            vec![(
                0,
                SimOp::SetViewAngles {
                    angles: [10.0, 90.0, 0.0]
                }
            )]
        );
        let mut sim = crate::spectate::ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        let SimOp::SetViewAngles { angles } = ops[0].1 else {
            unreachable!()
        };
        sim.set_view_angle(angles);
        assert_eq!(sim.view_angles(), [10.0, 90.0, 0.0]);
    }

    /// 1.1 0x4209f.
    #[test]
    fn setplayerangles_on_a_prone_player_reads_back_held() {
        use crate::game::host::ClientEvent;
        use crate::game::script::ScriptRuntime;
        use vcod_common::pmove::{MoveRules, ProneCone};
        let mut rt = ScriptRuntime::for_test(
            r#"
            main() {}
            look() {
                self setPlayerAngles((60, 100, 0));
                self.pitch = self.angles[0];
                self.yaw = self.angles[1];
            }
        "#,
        );
        rt.push_client_event(ClientEvent::Connect {
            slot: 0,
            name: "p".into(),
        });
        rt.run_frame(0);
        let cone = ProneCone {
            direction: 10.0,
            torso_pitch: 0.0,
            rules: MoveRules::default(),
        };
        rt.host.clients[0].prone_cone = Some(cone);
        let e = rt.client_entity(0).unwrap();
        rt.start_thread_for_test(e, "look");
        rt.run_frame(50);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        let held = cone.hold([60.0, 100.0, 0.0]);
        // 55 and 15 degrees, each a whole number of shorts.
        assert!((held[1] - 55.0).abs() < 0.01 && (held[0] - 15.0).abs() < 0.01);
        let mut read = |f: &str| rt.client_field(0, f).unwrap().parse::<f32>().unwrap();
        // The field prints `%g`, six digits.
        let (pitch, yaw) = (read("pitch"), read("yaw"));
        assert!((pitch - held[0]).abs() < 1e-3, "{pitch}");
        assert!((yaw - held[1]).abs() < 1e-3, "{yaw}");
        let mut sim = crate::spectate::ClientSim::spectator([0.0; 3], 0.0, [0; 3]);
        sim.become_player([0.0; 3], 0.0, [0; 3]);
        sim.ps.stance = vcod_common::pmove::Stance::Prone;
        sim.ps.prone_direction = 10.0;
        assert_eq!(ProneCone::of(&sim.ps), Some(cone));
        sim.set_view_angle([60.0, 100.0, 0.0]);
        assert_eq!(sim.view_angles(), held);
    }

    /// `SetClientViewAngle` reads the live prone flag and cone (1.1 0x41e30).
    #[test]
    fn setplayerangles_after_a_spawn_in_the_same_thread_reads_the_new_stance() {
        use crate::game::host::ClientEvent;
        use crate::game::script::ScriptRuntime;
        use vcod_common::pmove::{MoveRules, ProneCone};
        let mut rt = ScriptRuntime::for_test(
            r#"
            main() {}
            look() {
                self spawn((0, 0, 0), (0, 0, 0));
                self setPlayerAngles((60, 100, 0));
                self.pitch = self.angles[0];
                self.yaw = self.angles[1];
            }
        "#,
        );
        rt.push_client_event(ClientEvent::Connect {
            slot: 0,
            name: "p".into(),
        });
        rt.run_frame(0);
        rt.host.clients[0].prone_cone = Some(ProneCone {
            direction: 10.0,
            torso_pitch: 0.0,
            rules: MoveRules::default(),
        });
        let e = rt.client_entity(0).unwrap();
        rt.start_thread_for_test(e, "look");
        rt.run_frame(50);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        let mut read = |f: &str| rt.client_field(0, f).unwrap().parse::<f32>().unwrap();
        assert!((read("yaw") - 100.0).abs() < 1e-3);
        assert!((read("pitch") - 60.0).abs() < 1e-3);
    }

    #[test]
    fn freezecontrols_takes_a_bool_and_freezes_nothing() {
        use crate::game::host::ClientEvent;
        use crate::game::script::ScriptRuntime;
        let mut rt = ScriptRuntime::for_test(
            r#"
            main() {}
            freeze() {
                self freezeControls(true);
                self.frozen = 1;
            }
        "#,
        );
        rt.push_client_event(ClientEvent::Connect {
            slot: 0,
            name: "p".into(),
        });
        rt.run_frame(0);
        let e = rt.client_entity(0).unwrap();
        rt.start_thread_for_test(e, "freeze");
        rt.run_frame(50);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(rt.client_field(0, "frozen").as_deref(), Some("1"));
        assert!(rt.host.client_sim_ops.is_empty());
    }

    #[test]
    fn allow_spectate_team_keeps_the_refused_bits() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let recv = Some(Target::Entity(c));
            let mut call = |host: &mut GameHost, team: &str, allowed: bool| {
                let team = Value::String(cx.intern_exact(team));
                allow_spectate_team(host, cx, recv, &[team, Value::Int(i32::from(allowed))])
            };
            for team in ["allies", "axis", "freelook", "none"] {
                call(&mut host, team, false).unwrap();
            }
            assert_eq!(host.clients[0].no_spectate, 0x17);
            call(&mut host, "allies", true).unwrap();
            assert_eq!(host.clients[0].no_spectate, 0x13);
            assert!(call(&mut host, "spectator", true).is_err());
        });
    }

    #[test]
    fn the_15_client_builtins() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 2, None).unwrap();
            let recv = Some(Target::Entity(c));
            assert_eq!(get_guid(&mut host, cx, recv, &[]).unwrap(), Value::Int(0));
            assert_eq!(
                auto_demo_start(&mut host, cx, recv, &[]).unwrap(),
                Value::Undefined
            );
            assert!(host.client_commands.is_empty());
            host.cvars.set("g_autodemo", "1");
            assert_eq!(
                auto_demo_start(&mut host, cx, recv, &[]).unwrap(),
                Value::Int(1)
            );
            auto_demo_stop(&mut host, cx, recv, &[]).unwrap();
            auto_screenshot(&mut host, cx, recv, &[]).unwrap();
            assert_eq!(
                host.client_commands,
                [(one(2), "C".into()), (one(2), "D".into())]
            );
            disable_weapon(&mut host, cx, recv, &[]).unwrap();
            enable_weapon(&mut host, cx, recv, &[]).unwrap();
            assert!(matches!(
                host.client_sim_ops.as_slice(),
                [
                    (2, SimOp::WeaponDisabled(true)),
                    (2, SimOp::WeaponDisabled(false))
                ]
            ));
        });
    }
}
