//! Sound builtins. The three that take an alias allocate a sound-alias
//! configstring, mirroring `G_SoundAliasIndex`
//! (docs/research/cod11-sound-system.md: they share the 525-779 range).
//! CoD1's `playSound` raises `EV_SOUND_ALIAS` on the receiver's own event
//! ring, CoD2's and CoD4's puts it on a temp entity ([`play_sound_temp`]),
//! `playLocalSound` reaches one client as the reliable command `s <idx>`, and
//! `playLoopSound` writes the `es.loopSound` netfield that `stopLoopSound`
//! clears. `musicPlay`, `musicStop` and `soundFade` are reliable commands
//! to every client.

use super::args::double;
use crate::configstrings::CsRange;
use crate::game::builtins::client::client_receiver;
use crate::game::builtins::entity::entity_receiver;
use crate::game::host::{GameHost, SimOp};
use crate::game::slot::ClientSlot;
use crate::game::temp_entity::{Scope, TempEntity};
use vcod_common::game::Game;
use vcod_gsc::{Cx, ErrorKind, Value};

use super::{Builtin, Recv, Ret};

pub const NAMES: &[(&str, Builtin)] = &[
    ("playsound", play_sound),
    ("playloopsound", play_loop_sound),
    ("playlocalsound", play_local_sound),
    ("stoploopsound", stop_loop_sound),
    ("musicplay", music_play),
    ("musicstop", music_stop),
    ("soundfade", sound_fade),
];

/// The alias's configstring slot, allocated on first use the way retail's
/// `G_SoundAliasIndex` allocates it.
pub(super) fn alloc_alias(
    host: &mut GameHost,
    cx: &mut Cx,
    args: &[Value],
) -> Result<usize, ErrorKind> {
    let text = super::args::string(cx, args.first(), "takes a sound alias")?;
    host.allocators
        .index(&mut host.configstrings, CsRange::SoundAlias, &text)
}

/// `CS_SOUNDS`, what an `s <idx>` index counts from: the alias range starts
/// one slot above it, so the first alias travels as 1
/// (docs/protocol-1.1.md, `s <idx>`).
pub(super) fn sounds_base(host: &GameHost) -> usize {
    host.allocators.layout().sounds()
}

use vcod_common::net::event_ids::EV_SOUND_ALIAS;

/// `<ent> playSound(alias)`: `G_SoundAliasIndex`, then `G_PlaySoundAlias` (sound doc 9). A client's
/// event ring is the sim's playerstate, so his travels as a `SimOp`. Either way the entity turns
/// `SVF_BROADCAST`.
pub fn play_sound(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let parm = (alloc_alias(host, cx, args)? - sounds_base(host)) as i32;
    note_objective(host, cx, id, args);
    let (v1, now) = (is_v1(host), host.level_time_ms);
    let Some(ent) = host.ents.get_mut_quiet(id) else {
        return Ok(Value::Undefined);
    };
    // 1.1 clears `SVF_NOCLIENT` and sets `SVF_BROADCAST` for good; 1.5
    // (game.mp 0x5d836) and UO (0x68abb) only stamp `r.broadcastTime`.
    if v1 {
        ent.broadcast = true;
    } else {
        ent.broadcast_time = now.wrapping_add(BROADCAST_MS);
    }
    if let Some(slot) = ClientSlot::of_entity(&host.ents, id) {
        host.client_sim_ops.push((
            slot.index(),
            SimOp::Event {
                event: EV_SOUND_ALIAS,
                parm,
            },
        ));
    } else if let Some(ent) = host.ents.get_mut_quiet(id) {
        ent.events.add(EV_SOUND_ALIAS, parm);
    }
    Ok(Value::Undefined)
}

/// `playSound` from CoD2 on (CoD2 0x8111d2c): a broadcast temp entity of
/// `event`, the game's `EV_SOUND_ALIAS`, where the entity stands, a player
/// as anything else (cod2-protocol.md 15.2).
pub(super) fn play_sound_temp(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Recv,
    args: &[Value],
    event: i32,
) -> Ret {
    let id = entity_receiver(recv)?;
    let parm = (alloc_alias(host, cx, args)? - sounds_base(host)) as i32;
    note_objective(host, cx, id, args);
    let origin = host.vec_field(cx, id, "origin");
    let te = sound_temp(origin, event, parm, Scope::Broadcast);
    host.add_temp_entity(cx, te);
    Ok(Value::Undefined)
}

pub(super) fn sound_temp(origin: glam::Vec3, event: i32, parm: i32, scope: Scope) -> TempEntity {
    TempEntity {
        event,
        parm,
        surf_type: 0,
        other: 0,
        attacker: 0,
        weapon: 0,
        client_num: 0,
        scale: 0,
        origin: origin.to_array(),
        scope,
        quake: None,
        origin2: None,
    }
}

/// The stock scripts' bomb plant and defuse sounds, folded, played on the player; CoD4 plays the
/// plant's as it ends, the others as the use starts. The bots hear them
/// ([`crate::bots::objective_sound`]).
pub(crate) const OBJECTIVE_ALIASES: &[&str] = &["mp_bomb_plant", "mp_bomb_defuse"];

/// A stock quick message the bots answer or read ([`QUICK_ALIASES`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickCall {
    /// `quickcommands` row 1, "Follow me".
    FollowMe,
    /// `quickstatements` row 1, "Enemy spotted".
    EnemySpotted,
}

/// The alias suffixes of the quick messages the bots read, folded: the nationality's prefix varies.
/// CoD1's and UO's `_teams.gsc` spells `_follow_me`, CoD2's and CoD4's `_quickmessages.gsc`
/// `_cmd_followme`.
pub(crate) const QUICK_ALIASES: &[(&str, QuickCall)] = &[
    ("_follow_me", QuickCall::FollowMe),
    ("_mp_cmd_followme", QuickCall::FollowMe),
    ("_enemy_spotted", QuickCall::EnemySpotted),
    ("_mp_stm_enemyspotted", QuickCall::EnemySpotted),
];

fn quick_call(alias: &str) -> Option<QuickCall> {
    let a = alias.as_bytes();
    (QUICK_ALIASES.iter())
        .find(|(s, _)| {
            a.len() >= s.len() && a[a.len() - s.len()..].eq_ignore_ascii_case(s.as_bytes())
        })
        .map(|(_, q)| *q)
}

/// How long a noted objective sound or quick message waits for the bots'
/// driver, ms.
const OBJECTIVE_KEEP_MS: i32 = 1000;

/// Notes `args`' alias played on `id` for the bots: an [`OBJECTIVE_ALIASES`] with the client's
/// place, a [`QUICK_ALIASES`] with his slot.
pub(crate) fn note_objective(
    host: &mut GameHost,
    cx: &mut Cx,
    id: vcod_gsc::EntId,
    args: &[Value],
) {
    let Some(Value::String(alias)) = args.first() else {
        return;
    };
    let alias = cx.resolve(*alias);
    let quick = quick_call(alias);
    let objective = OBJECTIVE_ALIASES
        .iter()
        .any(|a| a.eq_ignore_ascii_case(alias));
    if quick.is_none() && !objective {
        return;
    }
    let Some(slot) = ClientSlot::of_entity(&host.ents, id) else {
        return;
    };
    let now = host.level_time_ms;
    if let Some(q) = quick {
        let calls = &mut host.quick_calls;
        calls.retain(|c| now.wrapping_sub(c.2) < OBJECTIVE_KEEP_MS);
        calls.push((slot.index(), q, now));
    }
    if !objective {
        return;
    }
    let at = host.vec_field(cx, id, "origin").to_array();
    let kept = &mut host.objective_noises;
    kept.retain(|n| now.wrapping_sub(n.2) < OBJECTIVE_KEEP_MS);
    kept.push((at, slot.index(), now));
}

/// How long 1.5's and UO's `playSound` keeps its entity unculled.
const BROADCAST_MS: i32 = 300;

/// `<ent> playLoopSound(alias)` (0x5d980; sound doc 9): `es.loopSound`, counted from `CS_SOUNDS`.
/// State, not an event: the client plays it every frame the entity is on the wire.
pub fn play_loop_sound(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let idx = (alloc_alias(host, cx, args)? - sounds_base(host)) as i32;
    let v1 = loops_v1(host);
    if let Some(ent) = host.ents.get_mut_quiet(id) {
        ent.loop_sound = idx;
        // 1.5 (game.mp 0x5d8a9), UO (0x68b2e) and CoD2 (lnxded 0x8111e0c)
        // broadcast a looping entity for as long as it loops.
        if !v1 {
            ent.broadcast_time = -1;
        }
    }
    Ok(Value::Undefined)
}

/// `<ent> stopLoopSound()` (`0x5d9d8`): `es.loopSound = 0`. It takes no alias
/// and allocates no configstring; index 0 is the range's "none" slot.
pub fn stop_loop_sound(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let (v1, now) = (loops_v1(host), host.level_time_ms);
    if let Some(ent) = host.ents.get_mut_quiet(id) {
        ent.loop_sound = 0;
        // 1.5 (0x5d908), UO (0x68b8d) and CoD2 (lnxded 0x8111e5a): 300 ms
        // more, as `playSound`.
        if !v1 {
            ent.broadcast_time = now.wrapping_add(BROADCAST_MS);
        }
    }
    Ok(Value::Undefined)
}

/// Whether the server speaks 1.1, whose sound builtins write `svFlags`
/// rather than `r.broadcastTime`.
fn is_v1(host: &GameHost) -> bool {
    host.defs.proto.is_v1()
}

/// [`is_v1`] for the loop sounds, which CoD2 broadcasts through
/// `r.broadcastTime` as 1.5 does (cod2-protocol.md 15.7).
fn loops_v1(host: &GameHost) -> bool {
    is_v1(host) && !host.profile.loop_sounds_broadcast_time
}

/// `<player> playLocalSound(alias)` (sound doc, section 9): the reliable
/// command `s <idx>` to that client and nobody else, non-positional. The
/// receiver must be a player, as retail's own check is.
pub fn play_local_sound(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    local_sound(host, cx, recv, args, 's')
}

/// CoD4's `<player> stopLocalSound(alias)` (0x80a9bde): `k <idx>`, any other argument unread.
pub(super) fn stop_local_sound(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Recv,
    args: &[Value],
) -> Ret {
    local_sound(host, cx, recv, args, 'k')
}

fn local_sound(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value], cmd: char) -> Ret {
    let slot = client_receiver(host, recv)?;
    let idx = alloc_alias(host, cx, args)? - sounds_base(host);
    host.client_commands.push(slot, format!("{cmd} {idx}"));
    Ok(Value::Undefined)
}

/// `trap_SendServerCommand(-1, 1, cmd)`: every client.
fn broadcast(host: &mut GameHost, cmd: String) {
    for slot in host.client_slots() {
        host.client_commands.push(slot, cmd.clone());
    }
}

/// `musicPlay(alias)` (`0x5eb5c`): `o <alias>` (docs/research/cod11-sound-system.md, "Per gsc
/// call"). CoD4's ends in a 1 (lnxded 0x80bbe0c): the track follows the time scale
/// (cod4-sound.md 3.2).
pub fn music_play(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let alias = super::args::string(cx, args.first(), "musicPlay needs an alias")?;
    let scaled = if host.profile.game == Game::Cod4 {
        " 1"
    } else {
        ""
    };
    let cmd = format!("o {alias}{scaled}");
    broadcast(host, cmd);
    Ok(Value::Undefined)
}

/// `musicStop([fadetime])` (`0x5eb8c`): `p <ms>`, the seconds times 1000
/// plus 0.5, truncated; 0 without an argument.
pub fn music_stop(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let ms = match args {
        [] => 0,
        [t] => (double(cx, Some(t), "expected a number")? * 1000.0 + 0.5) as i32,
        _ => return Err(ErrorKind::BadType("USAGE: musicStop([fadetime]);")),
    };
    if ms < 0 {
        return Err(ErrorKind::BadType("musicStop: fade time must be >= 0"));
    }
    broadcast(host, format!("p {ms}"));
    Ok(Value::Undefined)
}

/// `soundFade(volume [, time])` (`0x5ec40`): `q %f %i\n`, the time in
/// seconds times 1000, truncated, 0 without one. Extra arguments and a
/// negative time pass unchecked.
pub fn sound_fade(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let volume = double(
        cx,
        Some(
            args.first()
                .ok_or(ErrorKind::BadType("soundFade needs a volume"))?,
        ),
        "expected a number",
    )?;
    let ms = match args.get(1) {
        Some(t) => (double(cx, Some(t), "expected a number")? * 1000.0) as i32,
        None => 0,
    };
    broadcast(host, format!("q {volume:.6} {ms}\n"));
    Ok(Value::Undefined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::commands::one;
    use crate::game::testing::fixture;
    use vcod_common::net::protocol::CS_LAYOUT_V1;
    use vcod_gsc::{Host, Target};

    #[test]
    fn playsound_on_a_player_queues_the_event_for_its_sim() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 3, None).unwrap();
            let a = Value::String(cx.intern_exact("MP_bomb_plant"));
            play_sound(&mut host, cx, Some(Target::Entity(e)), &[a]).unwrap();
            assert_eq!(host.configstrings[525], "MP_bomb_plant");
            assert_eq!(
                host.client_sim_ops,
                vec![(
                    3,
                    crate::game::host::SimOp::Event {
                        event: EV_SOUND_ALIAS,
                        parm: 1,
                    }
                )]
            );
        });
    }

    /// The slot is written first and the sequence after it, so the first event sits below sequence
    /// 1.
    #[test]
    fn playsound_on_an_entity_rides_its_own_event_ring() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            for (name, value) in [("classname", "script_model"), ("model", "xmodel/barrels")] {
                let atom = cx.intern_folded(name);
                let v = Value::String(cx.intern_exact(value));
                host.set_field(cx, e, atom, v).unwrap();
            }
            host.allocators
                .index(&mut host.configstrings, CsRange::Model, "xmodel/barrels")
                .unwrap();

            let a = Value::String(cx.intern_exact("Explo_plant_no_tick"));
            play_sound(&mut host, cx, Some(Target::Entity(e)), &[a]).unwrap();
            assert!(host.client_sim_ops.is_empty(), "not a client's playerstate");

            let p = &vcod_common::net::protocol::PROTOCOL_V1;
            let ents = crate::game::wire::packet_entities(&mut host, cx, p);
            let es = &ents[&e.0];
            assert_eq!(es.field_i32(p, "eventSequence"), 1);
            assert_eq!(es.field_i32(p, "events[0]"), EV_SOUND_ALIAS);
            let alias = host
                .configstrings
                .iter()
                .position(|s| s == "Explo_plant_no_tick")
                .unwrap();
            assert_eq!(
                es.field_i32(p, "eventParms[0]"),
                (alias - CS_LAYOUT_V1.sounds()) as i32
            );
        });
    }

    /// `client-probes/probe_originsound` on retail (sound doc 9).
    #[test]
    fn playsound_puts_a_script_origin_on_the_wire() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let atom = cx.intern_folded("classname");
            let v = Value::String(cx.intern_exact("script_origin"));
            host.set_field(cx, e, atom, v).unwrap();
            let p = &vcod_common::net::protocol::PROTOCOL_V1;
            assert!(!crate::game::wire::packet_entities(&mut host, cx, p).contains_key(&e.0));

            let a = Value::String(cx.intern_exact("MP_bomb_plant"));
            play_sound(&mut host, cx, Some(Target::Entity(e)), &[a]).unwrap();
            let ents = crate::game::wire::packet_entities(&mut host, cx, p);
            let es = &ents[&e.0];
            assert_eq!(es.field_i32(p, "eType"), 8);
            assert_eq!(es.field_i32(p, "events[0]"), EV_SOUND_ALIAS);
            assert!(host.ents.get(e).unwrap().broadcast);
        });
    }

    /// game.mp.uo 0x68abb, 0x68b2e, 0x68b8d.
    #[test]
    fn uo_sounds_broadcast_for_a_while_not_for_good() {
        let (mut vm, mut host) = fixture();
        host.set_profile(&crate::game::profile::COD1_UO);
        host.level_time_ms = 5000;
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let atom = cx.intern_folded("classname");
            let v = Value::String(cx.intern_exact("script_origin"));
            host.set_field(cx, e, atom, v).unwrap();
            let a = Value::String(cx.intern_exact("MP_bomb_plant"));
            play_sound(&mut host, cx, Some(Target::Entity(e)), &[a]).unwrap();
            let ent = host.ents.get(e).unwrap();
            assert!(!ent.broadcast);
            assert_eq!(ent.broadcast_time, 5300);
            let p = &vcod_common::net::protocol::PROTOCOL_V22;
            assert!(!crate::game::wire::packet_entities(&mut host, cx, p).contains_key(&e.0));

            play_loop_sound(&mut host, cx, Some(Target::Entity(e)), &[a]).unwrap();
            assert_eq!(host.ents.get(e).unwrap().broadcast_time, -1);
            host.level_time_ms = 6000;
            stop_loop_sound(&mut host, cx, Some(Target::Entity(e)), &[]).unwrap();
            assert_eq!(host.ents.get(e).unwrap().broadcast_time, 6300);
        });
    }

    /// 1.5's and UO's minefields play their explosion on one (`client-probes/probe_minefield`,
    /// sound doc 9).
    #[test]
    fn a_modelless_script_model_is_on_the_wire_and_sounds() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let atom = cx.intern_folded("classname");
            let v = Value::String(cx.intern_exact("script_model"));
            host.set_field(cx, e, atom, v).unwrap();
            let p = &vcod_common::net::protocol::PROTOCOL_V1;
            let ents = crate::game::wire::packet_entities(&mut host, cx, p);
            let es = &ents[&e.0];
            assert_eq!(es.field_i32(p, "eType"), 8);
            assert_eq!(es.field_i32(p, "index"), 0);

            let a = Value::String(cx.intern_exact("explo_mine"));
            play_sound(&mut host, cx, Some(Target::Entity(e)), &[a]).unwrap();
            let ents = crate::game::wire::packet_entities(&mut host, cx, p);
            assert_eq!(ents[&e.0].field_i32(p, "events[0]"), EV_SOUND_ALIAS);
        });
    }

    #[test]
    fn playloopsound_writes_the_loopsound_netfield() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            for (name, value) in [("classname", "script_model"), ("model", "xmodel/barrels")] {
                let atom = cx.intern_folded(name);
                let v = Value::String(cx.intern_exact(value));
                host.set_field(cx, e, atom, v).unwrap();
            }
            host.allocators
                .index(&mut host.configstrings, CsRange::Model, "xmodel/barrels")
                .unwrap();

            let a = Value::String(cx.intern_exact("bomb_tick"));
            play_loop_sound(&mut host, cx, Some(Target::Entity(e)), &[a]).unwrap();
            assert_eq!(host.configstrings[525], "bomb_tick");

            let p = &vcod_common::net::protocol::PROTOCOL_V1;
            let ents = crate::game::wire::packet_entities(&mut host, cx, p);
            assert_eq!(ents[&e.0].field_i32(p, "loopSound"), 1);

            stop_loop_sound(&mut host, cx, Some(Target::Entity(e)), &[]).unwrap();
            let ents = crate::game::wire::packet_entities(&mut host, cx, p);
            assert_eq!(ents[&e.0].field_i32(p, "loopSound"), 0);
            assert_eq!(host.configstrings[525], "bomb_tick");
        });
    }

    /// `.rodata` 0x77510, 0x77563, 0x77568.
    #[test]
    fn music_and_fade_builtins_broadcast_retail_text() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            host.ents.spawn_client(cx, 0, None).unwrap();
            host.ents.spawn_client(cx, 2, None).unwrap();
            let a = Value::String(cx.intern_exact("music_victory"));
            music_play(&mut host, cx, None, &[a]).unwrap();
            music_stop(&mut host, cx, None, &[]).unwrap();
            music_stop(&mut host, cx, None, &[Value::Float(1.2345)]).unwrap();
            sound_fade(&mut host, cx, None, &[Value::Float(0.3), Value::Float(2.5)]).unwrap();
            sound_fade(&mut host, cx, None, &[Value::Int(1)]).unwrap();
            let to_two: Vec<&str> = host
                .client_commands
                .iter()
                .filter(|(slot, _)| *slot == one(2))
                .map(|(_, c)| c.as_str())
                .collect();
            assert_eq!(
                to_two,
                [
                    "o music_victory",
                    "p 0",
                    "p 1235",
                    "q 0.300000 2500\n",
                    "q 1.000000 0\n"
                ]
            );
            assert_eq!(host.client_commands.len(), 10);
            assert!(music_stop(&mut host, cx, None, &[Value::Float(-1.0)]).is_err());
            assert!(music_stop(&mut host, cx, None, &[Value::Int(1), Value::Int(2)]).is_err());
            host.set_profile(&crate::game::profile::COD4);
            music_play(&mut host, cx, None, &[a]).unwrap();
            let last = host.client_commands.iter().last().map(|(_, c)| c.as_str());
            assert_eq!(last, Some("o music_victory 1"), "CoD4");
        });
    }

    #[test]
    fn follow_aliases_of_both_families_are_noted() {
        let (mut vm, mut host) = fixture();
        host.level_time_ms = 7000;
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 3, None).unwrap();
            let plain = host.ents.spawn(cx).unwrap();
            for (id, a) in [
                (e, "american_follow_me"),
                (e, "US_mp_cmd_followme"),
                (e, "GERMAN_ENEMY_SPOTTED"),
                (e, "RU_mp_stm_enemyspotted"),
                (e, "american_move_in"),
                (plain, "british_follow_me"),
            ] {
                let a = Value::String(cx.intern_exact(a));
                play_sound(&mut host, cx, Some(Target::Entity(id)), &[a]).unwrap();
            }
        });
        use QuickCall::*;
        assert_eq!(
            host.quick_calls,
            [
                (3, FollowMe, 7000),
                (3, FollowMe, 7000),
                (3, EnemySpotted, 7000),
                (3, EnemySpotted, 7000)
            ]
        );
        assert!(host.objective_noises.is_empty());
    }

    #[test]
    fn playlocalsound_sends_s_idx_to_that_client_only() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 3, None).unwrap();
            let a = Value::String(cx.intern_exact("MP_announcer_allies_win"));
            play_local_sound(&mut host, cx, Some(Target::Entity(e)), &[a]).unwrap();
            assert_eq!(host.configstrings[525], "MP_announcer_allies_win");
            assert_eq!(host.client_commands, vec![(one(3), "s 1".to_string())]);
            // A second call on the same alias reuses the slot.
            play_local_sound(&mut host, cx, Some(Target::Entity(e)), &[a]).unwrap();
            assert_eq!(host.client_commands.len(), 2);
            assert_eq!(host.client_commands[1], (one(3), "s 1".to_string()));
            // Not a player: retail's own `ent->client` check.
            let plain = host.ents.spawn(cx).unwrap();
            assert!(play_local_sound(&mut host, cx, Some(Target::Entity(plain)), &[a]).is_err());
        });
    }
}
