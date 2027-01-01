//! What a mod's script calls and no stock script does: one handler where the games agree. An address
//! pair is `cod2_lnxded` 1.3's, then `cod4_lnxded` 1.7's; the rules are in cod2-gsc-diff.md 5.2.3,
//! cod4-gsc.md 9.5.3 and, for CoD1 and UO, cod11-gsc-object-model.md 23.10.

use std::sync::Arc;

use glam::Vec3;
use vcod_common::rootdelta::{self, Build, Frame, RelDelta};
use vcod_common::xanim::XAnim;
use vcod_gsc::{Cx, EntId, ErrorKind, Value, format_g};

use super::args::{float, int, string};
use super::client::client_receiver;
use super::entity::entity_receiver;
use super::{Builtin, Recv, Ret};
use crate::game::entity::GEntity;
use crate::game::host::GameHost;
use crate::game::slot::ClientSlot;

/// Every game's, bound by name through `set::implementations`.
pub const SHARED: &[(&str, Builtin)] = &[
    ("setwinningplayer", set_winning_player),
    ("setwinningteam", set_winning_team),
    ("getmovedelta", get_move_delta),
    ("getangledelta", get_angle_delta),
    ("getbrushmodelcenter", get_brush_model_center),
    ("getnormalhealth", get_normal_health),
    ("getfractionstartammo", |h, cx, r, a| {
        fraction_ammo(h, cx, r, a, |w| w.start)
    }),
    ("getfractionmaxammo", |h, cx, r, a| {
        fraction_ammo(h, cx, r, a, |w| w.max)
    }),
    ("setrightarc", |h, cx, r, a| {
        arc(h, cx, r, a, |g, d| g.yaw_range[0] = -d)
    }),
    ("setleftarc", |h, cx, r, a| {
        arc(h, cx, r, a, |g, d| g.yaw_range[1] = d)
    }),
    ("settoparc", |h, cx, r, a| {
        arc(h, cx, r, a, |g, d| g.pitch_range[0] = -d)
    }),
    ("setbottomarc", |h, cx, r, a| {
        arc(h, cx, r, a, |g, d| g.pitch_range[1] = d)
    }),
    ("setentertime", set_enter_time),
    ("getanimlength", get_anim_length),
    ("animhasnotetrack", anim_has_notetrack),
    ("getnumparts", get_num_parts),
    ("getpartname", get_part_name),
];

/// CoD2's and CoD4's.
pub const NAMES: &[(&str, Builtin)] = &[
    ("setvotestring", set_vote_string),
    ("setvotetime", |h, cx, _, a| {
        vote_number(h, cx, a, GameHost::script_vote_time)
    }),
    ("setvoteyescount", |h, cx, _, a| {
        vote_number(h, cx, a, GameHost::script_vote_yes)
    }),
    ("setvotenocount", |h, cx, _, a| {
        vote_number(h, cx, a, GameHost::script_vote_no)
    }),
    // Constants of the binaries (0x81105c0, 0x81105d4; 0x80bb2a4, 0x80bb294).
    ("getclanid", |_, cx, _, _| {
        Ok(Value::String(cx.intern_exact("0")))
    }),
    ("getclanname", empty_string),
    ("getnorthyaw", get_north_yaw),
    ("isvalidgametype", is_valid_game_type),
    ("enableaimassist", |h, _, r, _| aim_assist(h, r, true)),
    ("disableaimassist", |h, _, r, _| aim_assist(h, r, false)),
    ("setreverb", set_reverb),
    ("deactivatereverb", |h, cx, r, a| {
        deactivate(h, cx, r, a, &REVERB, DEACTIVATE_REVERB_USAGE)
    }),
    ("setchannelvolumes", set_channel_volumes),
    ("deactivatechannelvolumes", |h, cx, r, a| {
        deactivate(h, cx, r, a, &CHANNELS, DEACTIVATE_CHANNELS_USAGE)
    }),
];

pub(super) fn empty_string(_: &mut GameHost, cx: &mut Cx, _: Recv, _: &[Value]) -> Ret {
    Ok(Value::String(cx.intern_exact("")))
}

/// `setVoteString(text)` (0x8116e3a, 0x80bb7e0).
fn set_vote_string(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    if !a.is_empty() {
        let text = string(cx, a.first(), "setVoteString takes a string")?;
        host.script_vote_string(text.into_owned());
    }
    Ok(Value::Undefined)
}

/// `setVoteTime(ms)` (0x8116ee2, 0x80bb73e), `setVoteYesCount(n)` (0x8116f72, 0x80bb360) and
/// `setVoteNoCount(n)` (0x8116fdc, 0x80bb320).
fn vote_number(host: &mut GameHost, cx: &Cx, a: &[Value], set: fn(&mut GameHost, i32)) -> Ret {
    if !a.is_empty() {
        set(host, int(cx, a.first(), "the vote takes a number")?);
    }
    Ok(Value::Undefined)
}

/// An argument that is no `want`, in the game's words.
fn wrong_type(host: &GameHost, v: Option<&Value>, want: &str) -> ErrorKind {
    let Some(v) = v else {
        return ErrorKind::Custom(format!("that builtin takes an {want}"));
    };
    let v = v.object_name();
    ErrorKind::Custom(if host.profile.cast_errors {
        format!("cannot cast {v} to {want}")
    } else {
        format!("type {v} is not an {want}")
    })
}

/// The live entity an argument names.
fn entity_arg(host: &GameHost, v: Option<&Value>) -> Result<EntId, ErrorKind> {
    match v {
        Some(&Value::Entity(id)) if host.ents.get(id).is_some_and(|e| e.hud.is_none()) => Ok(id),
        Some(Value::Entity(_)) => Err(ErrorKind::BadType("not an entity")),
        v => Err(wrong_type(host, v, "entity")),
    }
}

/// `setWinningPlayer(player)` (0x8115a82, 0x80bd504): one past his number.
fn set_winning_player(host: &mut GameHost, _: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let id = entity_arg(host, a.first())?;
    set_winner(host, id.0 as i32 + 1)
}

/// `setWinningTeam(team)` (0x8115b40, 0x80bd412), in the team's own case.
fn set_winning_team(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let team = string(cx, a.first(), "setWinningTeam takes a team")?;
    let winner = match &*team {
        "allies" => -2,
        "axis" => -1,
        "none" => 0,
        _ => {
            return Err(ErrorKind::Custom(format!(
                "Illegal team string '{team}'. Must be allies, axis, or none."
            )));
        }
    };
    set_winner(host, winner)
}

/// `winner` is the one key of its configstring.
fn set_winner(host: &mut GameHost, winner: i32) -> Ret {
    let slot = host.allocators.layout().winner;
    host.configstrings.set(slot, format!("\\winner\\{winner}"));
    Ok(Value::Undefined)
}

/// An anim argument's name.
fn anim_name(host: &GameHost, cx: &Cx, v: Option<&Value>) -> Result<String, ErrorKind> {
    match v {
        Some(&Value::Anim(a)) => Ok(cx.resolve(a).to_ascii_lowercase()),
        v => Err(wrong_type(host, v, "anim")),
    }
}

/// A leaf of the anim tree as its file holds it; `None` for a branch, which has none.
fn clip(host: &mut GameHost, name: &str) -> Option<Arc<XAnim>> {
    let fs = host.fs.clone()?;
    host.hit_rigs.clip(&*fs, name)
}

/// The anim and the two node times of `getMoveDelta` and `getAngleDelta`, 0 and 1 unless given. The
/// end is checked ahead of the start.
fn delta_args(host: &GameHost, cx: &Cx, a: &[Value]) -> Result<(String, f32, f32), ErrorKind> {
    let time = |i: usize, unset: f32, usage| match a.get(i) {
        None => Ok(unset),
        v => match float(cx, v, usage)? {
            t if (0.0..=1.0).contains(&t) => Ok(t),
            _ => Err(ErrorKind::BadType(usage)),
        },
    };
    let end = time(2, 1.0, "end time must be between 0 and 1")?;
    let start = time(1, 0.0, "start time must be between 0 and 1")?;
    Ok((anim_name(host, cx, a.first())?, start, end))
}

/// A clip file's motion, nothing for a branch of the tree. CoD2 turns the travel back by the yaw at
/// the start (0x80c1664), CoD1 by the yaw at the end.
fn file_delta(host: &mut GameHost, name: &str, start: f32, end: f32) -> (RelDelta, Build) {
    let (build, frame) = match host.as_cod2() {
        Some(_) => (Build::Cod2, Frame::Old),
        None => (Build::of(host.defs.proto), Frame::New),
    };
    let delta = clip(host, name).map_or(RelDelta::NONE, |c| {
        rootdelta::rel_delta(&c, start, end, frame, build)
    });
    (delta, build)
}

/// `getMoveDelta(anim[, start, end])` (0x8114d74, 0x80bec78): zero for a branch of the tree and for
/// a clip without a root track.
fn get_move_delta(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let (name, start, end) = delta_args(host, cx, a)?;
    let travel = match host.as_cod4() {
        Some(c4) => {
            let root = c4.anim_clips.get(&name).and_then(|c| c.root.as_ref());
            root.map_or(Vec3::ZERO, |r| r.move_delta(start, end))
        }
        None => file_delta(host, &name, start, end).0.travel,
    };
    Ok(Value::Vector(travel.to_array()))
}

/// `getAngleDelta(anim[, start, end])` (0x8114e8c, 0x80bed82): the root's turn in degrees.
fn get_angle_delta(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let (name, start, end) = delta_args(host, cx, a)?;
    let yaw = match host.as_cod4() {
        Some(c4) => {
            let root = c4.anim_clips.get(&name).and_then(|c| c.root.as_ref());
            root.map_or(0.0, |r| r.angle_delta(start, end))
        }
        None => {
            let (delta, build) = file_delta(host, &name, start, end);
            delta.yaw(build)
        }
    };
    Ok(Value::Float(yaw))
}

/// `getAnimLength(anim)` (0x811116c): frames over the rate.
fn get_anim_length(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let name = anim_name(host, cx, args.first())?;
    let clip = clip(host, &name);
    clip.map(|c| Value::Float(c.duration()))
        .ok_or(ErrorKind::BadType(
            "non-primitive animation has no concept of length",
        ))
}

/// `animHasNotetrack(anim, note)` (0x81111ee), in the note's own case. The loader ends every clip's
/// list with an `end` (0x80c3e62).
fn anim_has_notetrack(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let note = string(cx, args.get(1), "animHasNotetrack takes a notetrack")?;
    let name = anim_name(host, cx, args.first())?;
    let clip = clip(host, &name);
    let has = clip.is_some_and(|c| note == "end" || c.notes.iter().any(|(n, _)| *n == note));
    Ok(Value::Int(i32::from(has)))
}

/// The part names of an `xmodel/<name>` argument, in the file's order; a model with no file is one
/// nameless part, as retail's default. Retail ends the server on a name without the `xmodel/`.
fn part_names(
    host: &GameHost,
    cx: &Cx,
    v: Option<&Value>,
) -> Result<Vec<Option<String>>, ErrorKind> {
    let name = string(cx, v, "that builtin takes a model name")?;
    let dir = |d: &&str| {
        ["xmodel/", "xmodel\\"]
            .iter()
            .any(|x| d.eq_ignore_ascii_case(x))
    };
    let file = (name.get(..7).filter(dir))
        .map(|_| &name[7..])
        .ok_or_else(|| ErrorKind::Custom(format!("bad model name '{name}'")))?;
    let bones = (host.fs.as_deref()).and_then(|fs| vcod_common::model::load_bones(fs, file).ok());
    Ok(bones.map_or(vec![None], |b| {
        b.into_iter().map(|b| Some(b.name)).collect()
    }))
}

/// `getNumParts(model)` (0x81160e0).
fn get_num_parts(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    Ok(Value::Int(part_names(host, cx, args.first())?.len() as i32))
}

/// `getPartName(model, index)` (0x8116112).
fn get_part_name(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let parts = part_names(host, cx, args.first())?;
    let index = int(cx, args.get(1), "getPartName takes an index")?;
    match usize::try_from(index).ok().and_then(|i| parts.get(i)) {
        Some(Some(name)) => Ok(Value::String(cx.intern_exact(name))),
        Some(None) => Err(ErrorKind::BadType("bad model")),
        None => Err(ErrorKind::Custom(format!(
            "index out of range (0 - {})",
            parts.len() as i32 - 1
        ))),
    }
}

/// `getBrushModelCenter(ent)` (0x811125c, 0x80c199a): the middle of `r.absmin` and `r.absmax`, for
/// any entity.
fn get_brush_model_center(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let id = entity_arg(host, a.first())?;
    let boxed = |e: &GEntity| e.link.is_some() || e.client.is_some();
    if host.ents.get(id).is_some_and(boxed) {
        let (lo, hi) = host.area.abs_box(id.0);
        return Ok(Value::Vector(std::array::from_fn(|k| {
            (lo[k] + hi[k]) * 0.5
        })));
    }
    // vcod files no box for the rest, which are points.
    Ok(Value::Vector(host.vec_field(cx, id, "origin").to_array()))
}

/// `getNorthYaw()` (0x8114fac, 0x80c1f0e): the worldspawn's `northyaw` off its configstring.
fn get_north_yaw(host: &mut GameHost, _: &mut Cx, _: Recv, _: &[Value]) -> Ret {
    let text = host.configstrings[host.profile.spawn.northyaw_slot].as_str();
    Ok(Value::Float(super::cvar::atof(text)))
}

/// `isValidGameType(name)` (0x8116dee, 0x80c25f8): undefined without a name.
fn is_valid_game_type(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    if a.is_empty() {
        return Ok(Value::Undefined);
    }
    let name = string(cx, a.first(), "isValidGameType takes a name")?;
    let known = host.gametype_name(&name).is_some();
    Ok(Value::Int(i32::from(known)))
}

/// `ent getNormalHealth()` (0x8111f60, 0x80c3bea): a player's health over his maximum, anything
/// else's health as it is.
fn get_normal_health(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let health = host.float_field(cx, id, "health");
    let max = ClientSlot::of_entity(&host.ents, id)
        .map(|s| host.clients[s.index()].vitals.max_health as f32)
        .filter(|_| health != 0.0);
    Ok(Value::Float(max.map_or(health, |max| health / max)))
}

/// A held weapon's reserve, no clip, and the two amounts a script measures it by.
struct Reserve {
    held: i32,
    start: i32,
    max: i32,
}

/// `self getFractionStartAmmo(name)` (0x80fa5a4, 0x80ac09c) and `getFractionMaxAmmo(name)`
/// (0x80fa6de, 0x80abf94): 1 for a weapon he does not hold and for an amount of 0 or less.
fn fraction_ammo(
    host: &mut GameHost,
    cx: &Cx,
    recv: Recv,
    a: &[Value],
    of: fn(&Reserve) -> i32,
) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let reserve = if let Some(c4) = host.as_cod4() {
        let w = super::cod4_client::weapon_arg(host, cx, a.first())?;
        let l = &c4.clients[slot].loadout;
        w.filter(|&w| l.has(w)).map(|w| {
            let d = &c4.table.defs[w];
            Reserve {
                held: l.ammo[d.ammo_slot],
                start: d.start_ammo,
                max: d.max_ammo,
            }
        })
    } else {
        let name = string(cx, a.first(), "that builtin takes a weapon name")?;
        let index = host.weapon_index(&name);
        let held = index.filter(|&i| host.clients[slot].weapons.holds(i));
        held.and_then(|i| host.weapons.get(i)).map(|d| Reserve {
            held: i32::from(host.clients[slot].ammo.ammo[d.ammo_index]),
            start: d.start_ammo as i32,
            max: d.max_ammo as i32,
        })
    };
    let full = reserve.map(|r| (r.held.max(0), of(&r)));
    Ok(Value::Float(match full.filter(|&(_, all)| all > 0) {
        Some((held, all)) => (f64::from(held) / f64::from(all)) as f32,
        None => 1.0,
    }))
}

/// A mounted gun's arcs (0x81165f6..0x8116746, 0x80c58c8..0x80c5a32), 0 for a negative one: the
/// right and the top one are kept negated.
fn arc(
    host: &mut GameHost,
    cx: &Cx,
    recv: Recv,
    a: &[Value],
    set: fn(&mut crate::game::turret::TurretRecord, f32),
) -> Ret {
    let id = entity_receiver(recv)?;
    let gun = (host.turrets.get_mut(&id))
        .ok_or_else(|| ErrorKind::Custom("entity is not a turret".into()))?;
    set(gun, float(cx, a.first(), "the arc is a number")?.max(0.0));
    Ok(Value::Undefined)
}

/// `ent enableAimAssist()` (0x8112716, 0x80c5ed6) and `disableAimAssist()` (0x8112756, 0x80c5e78):
/// `s.eFlags` 0x800 of a brush model.
fn aim_assist(host: &mut GameHost, recv: Recv, on: bool) -> Ret {
    use crate::game::entity::LinkKind;
    // `r.bmodel`.
    let brush =
        |k: LinkKind| !matches!(k, LinkKind::Item | LinkKind::Turret | LinkKind::ScriptModel);
    let e = host.ents.get_mut(entity_receiver(recv)?);
    let e = e
        .filter(|e| e.link.is_some_and(|l| brush(l.kind)))
        .ok_or(ErrorKind::BadType(
            "Currently only supported on entities with brush models",
        ))?;
    e.aim_assist = on;
    Ok(Value::Undefined)
}

/// The priorities of a sound state, 1 first, and the error for any other name.
struct Priorities(&'static [&'static str], &'static str);

const REVERB: Priorities = Priorities(
    &["snd_enveffectsprio_level", "snd_enveffectsprio_shellshock"],
    "priority must be 'snd_enveffectsprio_level' or 'snd_enveffectsprio_shellshock'\n",
);
const CHANNELS: Priorities = Priorities(
    &[
        "snd_channelvolprio_holdbreath",
        "snd_channelvolprio_pain",
        "snd_channelvolprio_shellshock",
    ],
    "priority must be 'snd_channelvolprio_holdbreath', 'snd_channelvolprio_pain', or \
     'snd_channelvolprio_shellshock'\n",
);

impl Priorities {
    fn number(&self, cx: &Cx, v: Option<&Value>) -> Result<usize, ErrorKind> {
        let name = string(cx, v, self.1)?;
        let at = self.0.iter().position(|p| *p == name);
        at.map(|i| i + 1).ok_or(ErrorKind::BadType(self.1))
    }
}

const REVERB_USAGE: &str = "USAGE: player setReverb(\"priority\", \"roomtype\", drylevel = 1.0, \
    wetlevel = 0.5, fadetime = 0);\nValid priorities are \"snd_enveffectsprio_level\" or \
    \"snd_enveffectsprio_shellshock\", dry level is a float from 0 (no source sound) to 1 (full \
    source sound), wetlevel is a float from 0 (no effect) to 1 (full effect), fadetime is in sec \
    and modifies drylevel and wetlevel\n";
const DEACTIVATE_REVERB_USAGE: &str = "USAGE: player deactivateReverb(\"priority\", fadetime = \
    0);\nValid priorities are \"snd_enveffectsprio_level\" or \"snd_enveffectsprio_shellshock\", \
    fadetime is the time spent fading to the next lowest active reverb priority level in \
    seconds\n";
const CHANNELS_USAGE: &str = "USAGE: player setchannelvolumes(\"priority\", \"shock name\", \
    fadetime = 0);\nValid priorities are \"snd_channelvolprio_holdbreath\", \
    \"snd_channelvolprio_pain\", or \"snd_channelvolprio_shellshock\", fadetime is in sec\n";
const DEACTIVATE_CHANNELS_USAGE: &str = "USAGE: player deactivatechannelvolumes(\"priority\", \
    fadetime = 0);\nValid priorities are \"snd_channelvolprio_holdbreath\", \
    \"snd_channelvolprio_pain\", or \"snd_channelvolprio_shellshock\", fadetime is the time spent \
    fading to the next lowest active reverb priority level in seconds\n";

/// `self setReverb(priority, room[, dry[, wet[, fade]]])` (0x80fd386, 0x80aa95e): `r <1, 2>
/// "<room>" <dry> <wet> <fade>`.
fn set_reverb(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let to = client_receiver(host, recv)?;
    if !(2..=5).contains(&a.len()) {
        return Err(ErrorKind::BadType(REVERB_USAGE));
    }
    let level = |i: usize, unset: f32| match a.get(i) {
        None => Ok(unset),
        v => float(cx, v, REVERB_USAGE),
    };
    let (dry, wet, fade) = (level(2, 1.0)?, level(3, 0.5)?, level(4, 0.0)?);
    let room = string(cx, a.get(1), REVERB_USAGE)?.replace('"', "'");
    let priority = REVERB.number(cx, a.first())?;
    let [dry, wet, fade] = [dry, wet, fade].map(format_g);
    host.client_commands
        .push(to, format!("r {priority} \"{room}\" {dry} {wet} {fade}"));
    Ok(Value::Undefined)
}

/// `self setChannelVolumes(priority, shock[, fade])` (0x80fd642, 0x80aaafe): `E <1..3> <index>
/// <fade>`, the index of the precached shellshock from 1, 0 for one that is not.
fn set_channel_volumes(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let to = client_receiver(host, recv)?;
    let fade = match a.len() {
        2 => 0.0,
        3 => float(cx, a.get(2), CHANNELS_USAGE)?,
        _ => return Err(ErrorKind::BadType(CHANNELS_USAGE)),
    };
    let shock = string(cx, a.get(1), CHANNELS_USAGE)?;
    let index = super::client::shock_slot(host, &shock).unwrap_or(0);
    let priority = CHANNELS.number(cx, a.first())?;
    host.client_commands
        .push(to, format!("E {priority} {index} {}", format_g(fade)));
    Ok(Value::Undefined)
}

/// `self deactivateReverb(priority[, fade])` (0x80fd518, 0x80aa848) and
/// `deactivateChannelVolumes` (0x80fd7c0, 0x80aa726): the checks alone. Retail formats six words
/// off the stack, which its client refuses.
fn deactivate(
    host: &mut GameHost,
    cx: &Cx,
    recv: Recv,
    a: &[Value],
    priorities: &Priorities,
    usage: &'static str,
) -> Ret {
    client_receiver(host, recv)?;
    match a.len() {
        1 => {}
        2 => _ = float(cx, a.get(1), usage)?,
        _ => return Err(ErrorKind::BadType(usage)),
    }
    priorities.number(cx, a.first())?;
    Ok(Value::Undefined)
}

/// `self setEnterTime(ms)` (0x80fcbc6, 0x80a8a46): a client field nothing reads.
fn set_enter_time(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    client_receiver(host, recv)?;
    int(cx, a.first(), "setEnterTime takes a time")?;
    Ok(Value::Undefined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::script::ScriptRuntime;
    use vcod_gsc::Vm;

    /// `captured`'s `PROBE` lines against the ones a level's script logged.
    fn assert_answers(rt: &ScriptRuntime, ours: &[&str], captured: &str) {
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        let retail: Vec<&str> = captured
            .lines()
            .map(str::trim_end)
            .filter(|l| l.starts_with("PROBE"))
            .collect();
        assert!(retail.len() > 50, "{} captured lines", retail.len());
        assert_eq!(ours.len(), retail.len());
        let differs = ours.iter().zip(&retail).filter(|(o, r)| o != r);
        let differs: Vec<_> = differs
            .map(|(o, r)| format!("retail {r}\n  ours {o}"))
            .collect();
        assert!(differs.is_empty(), "{}", differs.join("\n"));
    }

    #[test]
    fn a_cod2_mods_script_reads_retails_answers() {
        const GSC: &str =
            include_str!("../../../../cod2/tests/fixtures/builtins/probe_builtins.gsc");
        const RETAIL: &str = include_str!("../../../../cod2/tests/fixtures/builtins/toujane.txt");
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        vcod_cod2::model::register();
        let name = "maps/mp/gametypes/probe_builtins".to_string();
        let mut level = crate::game::cod2::Cod2Level::load_with_script(
            std::rc::Rc::new(fs),
            "mp_toujane",
            "probe_builtins",
            (name, GSC.to_string()),
            crate::cvars::Cvars::new(),
            0,
        )
        .expect("load probe_builtins");
        level.run_frame(50);
        let log = level.rt.script_log().iter().map(|l| l.trim_end());
        let ours: Vec<&str> = log.filter(|l| l.starts_with("PROBE")).collect();
        assert_answers(&level.rt, &ours, RETAIL);
    }

    static COD4_PROBE: vcod_common::manifest::ManifestPath =
        vcod_common::manifest_const!("/../cod4/tests/fixtures/gsc/mod_calls");

    #[test]
    fn a_cod4_mods_script_reads_retails_answers() {
        const RETAIL: &str =
            include_str!("../../../../cod4/tests/fixtures/gsc/mod_calls/retail-1.7.txt");
        let probe = std::path::Path::new(&*COD4_PROBE);
        let Some(mut level) = crate::game::cod4::level::probe_level("mp_crash", probe) else {
            return;
        };
        let log = level.rt.host.game_log.iter().map(|(_, l)| l.trim_end());
        let ours: Vec<&str> = log.filter(|l| l.starts_with("PROBE")).collect();
        assert_answers(&level.rt, &ours, RETAIL);

        // No stock gametype keeps a brush entity on this map, so its flag is asked here.
        use crate::game::entity::LinkKind::ScriptBrush;
        let ents = &level.rt.host.ents;
        let brush = |id: &EntId| {
            let link = ents.get(*id).and_then(|e| e.link);
            link.is_some_and(|l| l.kind == ScriptBrush)
        };
        let mut ids = (0..1024).filter_map(|n| ents.handle(n));
        let id = ids.find(brush).expect("a brush entity");
        for (name, on) in [("enableaimassist", true), ("disableaimassist", false)] {
            let set = crate::game::builtins::set::BuiltinSet::cod4();
            let (call, me) = (set.get(name).unwrap(), Some(vcod_gsc::Target::Entity(id)));
            (level.rt).with_host(|h, cx| call(h, cx, me, &[]).unwrap());
            let e = level.entities().remove(&id.0).expect("on the wire");
            let table = vcod_cod4::net::delta::EntityState::table(e.etype());
            let flags = table.iter().find(|f| f.name == "lerp.eFlags").unwrap();
            assert_eq!(e.0[flags.word()] & 0x800 != 0, on, "{name}");
        }
    }

    /// A call that is wrong and what its thread dies of, on both games but for the last rows. `self`
    /// is a player.
    #[test]
    fn a_wrong_call_ends_its_thread_with_retails_error() {
        use crate::game::profile::{COD2, COD4};
        const TEAM: &str = "Illegal team string 'Allies'. Must be allies, axis, or none.";
        const BRUSH: &str = "Currently only supported on entities with brush models";
        const BOTH: &[(&str, &str)] = &[
            ("setWinningTeam(\"Allies\");", TEAM),
            ("setWinningPlayer(3);", "type int is not an entity"),
            ("getBrushModelCenter(newHudElem());", "not an entity"),
            (
                "getBrushModelCenter(level);",
                "type struct is not an entity",
            ),
            ("getMoveDelta(\"walk\");", "type string is not an anim"),
            ("getAngleDelta(\"walk\", -0.1);", "start time must be"),
            ("getAngleDelta(\"walk\", 2, 1.5);", "end time must be"),
            ("setVoteTime(\"soon\");", "the vote takes a number"),
            ("self setTopArc(5);", "entity is not a turret"),
            ("self setLeftArc(5);", "entity is not a turret"),
            ("self enableAimAssist();", BRUSH),
            ("level disableAimAssist();", "entity"),
            ("self setReverb(\"loud\", \"cave\");", REVERB.1),
            ("self setReverb(\"loud\");", REVERB_USAGE),
            ("self deactivateReverb(\"loud\");", REVERB.1),
            ("self deactivateReverb();", DEACTIVATE_REVERB_USAGE),
            ("self setChannelVolumes(\"loud\", \"x\");", CHANNELS.1),
            ("self setChannelVolumes(\"loud\");", CHANNELS_USAGE),
            ("self deactivateChannelVolumes(\"loud\", 1);", CHANNELS.1),
            (
                "self deactivateChannelVolumes();",
                DEACTIVATE_CHANNELS_USAGE,
            ),
            ("spawnStruct() setEnterTime(1);", "entity"),
            ("self setEnterTime(\"x\");", "setEnterTime takes a time"),
            ("self getFractionStartAmmo();", "takes a weapon name"),
        ];
        const COD2_ONLY: &[(&str, &str)] = &[
            (
                "getAnimLength(%torso);",
                "non-primitive animation has no concept of length",
            ),
            (
                "getNumParts(\"weapon_mp40\");",
                "bad model name 'weapon_mp40'",
            ),
            ("getPartName(\"xmodel/nosuch\", 0);", "bad model"),
            (
                "getPartName(\"xmodel/nosuch\", 1);",
                "index out of range (0 - 0)",
            ),
        ];
        const COD4_ONLY: &[(&str, &str)] = &[
            ("self setSpreadOverride(0);", "spread must be > 0"),
            ("self setSpreadOverride(64);", "spread must be < 64"),
            ("self setSpreadOverride();", "USAGE: <player> setspread"),
            (
                "self resetSpreadOverride(1);",
                "USAGE: <player> resetspread",
            ),
            (
                "self setViewModelDepthOfField(-1, 2);",
                "start must be >= 0",
            ),
            ("self setViewModelDepthOfField(1, -2);", "end must be >= 0"),
            ("self setVehicleTeam(\"axis\");", "is not a vehicle"),
        ];
        for (profile, own) in [(&COD2, COD2_ONLY), (&COD4, COD4_ONLY)] {
            for (call, error) in BOTH.iter().chain(own) {
                let mut vm = Vm::new();
                vm.apply_profile(&profile.vm);
                let src = format!("#using_animtree(\"multiplayer\");\ncall() {{ {call} }}");
                let ast = vcod_gsc::parse::parse_file(&src).unwrap();
                let fns = vcod_gsc::compile::compile_file(&ast, "mod", vm.interner_mut()).unwrap();
                vm.install(fns).unwrap();
                let mut host = GameHost::new(profile, vec![String::new(); 4096]);
                let me = vm.with_cx(|cx| host.connect_client(cx, 0, "p0"));
                let call_fn = vm.func_ref("mod", "call");
                let me = me.map(vcod_gsc::Target::Entity);
                let got = vm.call_now(&mut host, call_fn, me, Vec::new());
                let got = format!("{:?}", got.expect_err(call));
                // `Debug` escapes the quotes and line ends of the texts.
                let want = format!("{error:?}");
                assert!(
                    got.contains(want.trim_matches('"')),
                    "{:?} {call}: {got}",
                    profile.game
                );
            }
        }
    }
}
