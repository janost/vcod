//! CoD4 1.7 builtins the stock scripts call (`game::cod4::census`; cod4-gsc.md 3.1): the console
//! stubs, the vector math, effects, hud element targets, the button reads and the location
//! selector.

use super::args::{float, string, vector};
use glam::{Mat3, Vec3};
use vcod_common::fguard;
use vcod_common::net::flags::Team;
use vcod_gsc::{ArrayKey, Cx, EntId, ErrorKind, Host, Value};

use super::client::client_receiver;
use super::entity::entity_receiver;
use super::sound::sound_temp;
use super::{Builtin, Recv, Ret};
use crate::game::cod4::Fx4;
use crate::game::cod4::entity_damage::{BlastBox, blast_box};
use crate::game::cod4::radius::{self, Blast4};
use crate::game::host::GameHost;
use crate::game::slot::ClientSlot;
use crate::game::temp_entity::{Scope, TempEntity};

pub const NAMES: &[(&str, Builtin)] = &[
    ("sendranks", empty),
    ("endparty", empty),
    ("endlobby", empty),
    ("openfile", empty),
    ("closefile", empty),
    ("fprintln", empty),
    ("fprintfields", empty),
    ("freadln", empty),
    ("fgetarg", empty),
    ("devaddpitch", empty),
    ("devaddyaw", empty),
    ("devaddroll", empty),
    ("setprintchannel", empty),
    ("createprintchannel", empty),
    ("matchend", empty),
    ("sendleaderboards", empty),
    ("searchforonlinegames", empty),
    ("quitlobby", empty),
    ("quitparty", empty),
    ("startparty", empty),
    ("startprivatematch", empty),
    ("stopallrumbles", empty),
    ("playrumblelooponposition", empty),
    ("playrumblelooponentity", empty),
    ("mapexists", map_exists),
    ("getassignedteam", zero),
    ("buttonpressed", zero),
    ("sqrt", sqrt),
    ("lengthsquared", length_squared),
    ("distance2d", super::math::distance_2d),
    ("ambientstop", super::env::ambient_stop),
    ("getnumparts", get_num_parts),
    ("getpartname", get_part_name),
    ("soundexists", sound_exists),
    ("vectorlerp", vector_lerp),
    ("vectorfromlinetopoint", vector_from_line_to_point),
    ("combineangles", combine_angles),
    ("pointonsegmentnearesttopoint", point_on_segment),
    ("getweaponmodel", get_weapon_model),
    ("weaponfiretime", weapon_fire_time),
    ("getanimlength", get_anim_length),
    ("animhasnotetrack", anim_has_notetrack),
    ("getnotetracktimes", get_notetrack_times),
    ("getcorpseanim", get_corpse_anim),
    ("getvelocity", get_velocity),
    ("getammocount", get_ammo_count),
    ("kick", super::cod2::kick),
    ("ban", super::cod2::ban),
    ("map", super::cod2::load_map),
    ("allclientsprint", super::cod2::all_clients_print),
    ("clientprint", super::cod2::client_print),
    ("setteamradar", set_team_radar),
    ("getteamradar", get_team_radar),
    ("physicstrace", physics_trace),
    ("playerphysicstrace", player_physics_trace),
    ("damageconetrace", damage_cone_trace),
    ("sightconetrace", sight_cone_trace),
    ("detonate", detonate),
    ("vectortoangles", super::math::vector_to_angles_1_7),
    ("playsound", play_sound),
    ("playfx", play_fx),
    ("playsoundtoteam", play_sound_to_team),
    ("playsoundtoplayer", play_sound_to_player),
    ("playsoundasmaster", play_sound_as_master),
    ("spawnfx", spawn_fx),
    ("triggerfx", trigger_fx),
    ("playloopedfx", play_looped_fx),
    ("gettagorigin", get_tag_origin),
    ("playfxontag", play_fx_on_tag),
    ("gettagangles", get_tag_angles),
    ("setdepthoffield", set_depth_of_field),
    ("setviewmodeldepthoffield", set_view_model_depth_of_field),
    ("usebuttonpressed", use_button_pressed),
    ("attackbuttonpressed", attack_button_pressed),
    ("adsbuttonpressed", ads_button_pressed),
    ("fragbuttonpressed", frag_button_pressed),
    ("meleebuttonpressed", melee_button_pressed),
    (
        "secondaryoffhandbuttonpressed",
        secondary_offhand_button_pressed,
    ),
    ("beginlocationselection", begin_location_selection),
    ("endlocationselection", end_location_selection),
    ("updatedmscores", update_dm_scores),
    ("setwaypoint", set_waypoint),
    ("settargetent", set_target_ent),
    ("cleartargetent", clear_target_ent),
    ("setplayernamestring", super::hud::set_player_name_string),
    ("setmapnamestring", super::hud::set_map_name_string),
    ("setgametypestring", super::hud::set_game_type_string),
    ("clearalltextafterhudelem", clear_all_text_after),
    (
        "clientclaimtrigger",
        super::cod2_trigger::client_claim_trigger,
    ),
    (
        "clientreleasetrigger",
        super::cod2_trigger::client_release_trigger,
    ),
    (
        "releaseclaimedtrigger",
        super::cod2_trigger::release_claimed_trigger,
    ),
    (
        "setteamfortrigger",
        super::cod2_trigger::set_team_for_trigger,
    ),
    ("usetriggerrequirelookat", use_trigger_require_look_at),
    ("vibrate", super::mover::vibrate),
    // `s.eFlags` 0x4000, which 1.7's client reads nowhere (cod4-gsc.md 9.5.2).
    ("laseron", empty),
    ("laseroff", empty),
];

const HE_TYPE_WAYPOINT: i32 = 13;
/// 1.7's `EV_SOUND_ALIAS` and `EV_SOUND_ALIAS_AS_MASTER`
/// (`vcod_cod4::net::events`).
const EV_SOUND_ALIAS: i32 = 3;
const EV_SOUND_ALIAS_AS_MASTER: i32 = 4;
const EV_PLAY_FX: i32 = 55;
/// `physicsTrace`'s and `playerPhysicsTrace`'s mask (`cod4_lnxded`
/// 0x80be7e0, 0x80c1e98).
const MASK_PHYSICS: u32 = 0x82_0011;
/// `damageConeTrace`'s and `sightConeTrace`'s masks (0x80c5d3a, 0x80c5d28).
const MASK_DAMAGE_CONE: u32 = 0x80_2011;
const MASK_SIGHT_CONE: u32 = 0x801;
use vcod_cod4::pmove::{PLAYER_MAXS, PLAYER_MINS};

/// Empty in 1.7: the console's and the files' (0x80bb016..0x80bb088, 0x80bac18, 0x80c1c16) and
/// `devAddPitch` and kin (0x8099f60..0x8099f6c). `setPrintChannel` and `createPrintChannel` do
/// nothing at `developer 0`.
fn empty(_: &mut GameHost, _: &mut Cx, _: Recv, _: &[Value]) -> Ret {
    Ok(Value::Undefined)
}

/// `getAssignedTeam` (0x80bb48e) and `buttonPressed` (0x80a9838).
fn zero(_: &mut GameHost, _: &mut Cx, _: Recv, _: &[Value]) -> Ret {
    Ok(Value::Int(0))
}

fn sqrt(_: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    Ok(Value::Float(
        float(cx, a.first(), "sqrt takes a number")?.sqrt(),
    ))
}

fn length_squared(_: &mut GameHost, _: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    Ok(Value::Float(
        vector(a.first(), "lengthSquared takes a vector")?.length_squared(),
    ))
}

/// `AnglesToAxis`: forward, left, up as rows.
fn axis(angles: Vec3) -> [Vec3; 3] {
    let [f, r, u] = vcod_common::x87::angle_vectors(angles);
    [f, -r, u]
}

/// An `AxisToAngles` in plain f32. 1.7's own (0x81951fe) is
/// [`crate::game::cod4::item::axis_to_angles`]; no gate pins these builtins' last bits.
fn axis_to_angles(a: [Vec3; 3]) -> Vec3 {
    let f = a[0];
    let mut yaw = f.y.atan2(f.x).to_degrees();
    if yaw < 0.0 {
        yaw += 360.0;
    }
    let mut pitch = (-f.z).atan2(f.x.hypot(f.y)).to_degrees();
    if pitch < 0.0 {
        pitch += 360.0;
    }
    let roll = a[1].z.atan2(a[2].z).to_degrees();
    Vec3::new(pitch, yaw, roll)
}

/// `MatrixMultiply(a, b)`: each row of `a` through `b`'s rows.
fn mul(a: [Vec3; 3], b: [Vec3; 3]) -> [Vec3; 3] {
    a.map(|r| b[0] * r.x + b[1] * r.y + b[2] * r.z)
}

/// `combineAngles(a, b)`: `AxisToAngles(axis(b) * axis(a))`.
fn combine_angles(_: &mut GameHost, _: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    const USAGE: &str = "combineAngles takes two vectors";
    let (x, y) = (vector(a.first(), USAGE)?, vector(a.get(1), USAGE)?);
    Ok(Value::Vector(
        axis_to_angles(mul(axis(y), axis(x))).to_array(),
    ))
}

/// `pointOnSegmentNearestToPoint(a, b, p)`: the nearest point, clamped to
/// the ends; a zero-length segment is an error.
fn point_on_segment(_: &mut GameHost, _: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    const USAGE: &str = "pointOnSegmentNearestToPoint takes three vectors";
    let (s, e, p) = (
        vector(a.first(), USAGE)?,
        vector(a.get(1), USAGE)?,
        vector(a.get(2), USAGE)?,
    );
    let ba = e - s;
    let len = ba.length_squared();
    if len == 0.0 {
        return Err(ErrorKind::Custom(
            "Line segment must not have zero length".into(),
        ));
    }
    let f = ba.dot(p - s) / len;
    let out = if f < 0.0 {
        s
    } else if f > 1.0 {
        e
    } else {
        s + ba * f
    };
    Ok(Value::Vector(out.to_array()))
}

/// `vectorLerp(a, b, t)` (0x80be6da), `t` unclamped.
fn vector_lerp(_: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    if a.len() != 3 {
        return Err(ErrorKind::BadType(
            "wrong number of arguments to vectorlerp",
        ));
    }
    let from = vector(a.first(), "vectorLerp takes two vectors")?.as_dvec3();
    let to = vector(a.get(1), "vectorLerp takes two vectors")?.as_dvec3();
    let t = float(cx, a.get(2), "vectorLerp takes a fraction")?;
    let v = (to - from) * f64::from(t) + from;
    Ok(Value::Vector(v.as_vec3().to_array()))
}

/// `vectorFromLineToPoint(a, b, p)` (0x80c19fc): from the nearest point of the endless line through
/// `a` and `b` to `p`. The line's squared length is stored a component at a time.
fn vector_from_line_to_point(_: &mut GameHost, _: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    const USAGE: &str = "vectorFromLineToPoint takes three vectors";
    let (s, e, p) = (
        vector(a.first(), USAGE)?.as_dvec3(),
        vector(a.get(1), USAGE)?.as_dvec3(),
        vector(a.get(2), USAGE)?.as_dvec3(),
    );
    let (line, off) = (e - s, p - s);
    let sq = line * line;
    let len = [sq.y, sq.z]
        .iter()
        .fold(sq.x as f32, |l, &c| (f64::from(l) + c) as f32);
    if len == 0.0 {
        return Err(ErrorKind::Custom(
            "The two points on the line must be different from each other".into(),
        ));
    }
    let v = line * -(line.dot(off) / f64::from(len)) + off;
    Ok(Value::Vector(v.as_vec3().to_array()))
}

/// `soundExists(alias)` (0x80bb52a): whether a loaded zone defines it, in any case.
fn sound_exists(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let name = string(cx, a.first(), "soundExists takes an alias")?.to_ascii_lowercase();
    let known = host.cod4().sound_aliases.contains(&name);
    Ok(Value::Int(i32::from(known)))
}

/// `mapExists(name)` (0x80bb556): whether `maps/mp/<name>.d3dbsp` is a file, which no map in a
/// fastfile is. Undefined without a name.
fn map_exists(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    if a.is_empty() {
        return Ok(Value::Undefined);
    }
    let name = string(cx, a.first(), "mapExists takes a map name")?;
    let path = format!("maps/mp/{name}.d3dbsp");
    let known = host.assets.as_ref().is_some_and(|s| s.exists(&path));
    Ok(Value::Int(i32::from(known)))
}

/// `trigger useTriggerRequireLookAt()` (0x80c613a): the use list then takes it only from a player
/// who looks at it (0x80d3635).
fn use_trigger_require_look_at(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let class = crate::game::link::classname(host, cx, id);
    match host.triggers.get_mut(id).filter(|_| class == "trigger_use") {
        Some(t) => t.require_look_at = true,
        None => {
            return Err(ErrorKind::Custom(
                "The UseTriggerRequireLookAt command only works on trigger_use entities.".into(),
            ));
        }
    }
    Ok(Value::Undefined)
}

/// The registered weapon a name argument names, with its file.
fn weapon_file(
    host: &GameHost,
    cx: &Cx,
    v: Option<&Value>,
) -> Result<Option<std::rc::Rc<crate::game::cod4::WeaponFile>>, ErrorKind> {
    let name = string(cx, v, "takes a weapon name")?.to_ascii_lowercase();
    if host.cod4().table.index(&name).is_none() {
        return Ok(None);
    }
    Ok(host.cod4().weapon_files.get(&name).cloned())
}

/// `getWeaponModel(weapon[, index])`: `worldModel[index]` (index 0 when
/// that one is empty or out of range), `""` for an unknown weapon.
fn get_weapon_model(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let Some(file) = weapon_file(host, cx, a.first())? else {
        return Ok(Value::String(cx.intern_exact("")));
    };
    let k = match a.get(1) {
        Some(&Value::Int(i)) => usize::try_from(i).ok().filter(|&i| i < 256).unwrap_or(0),
        _ => 0,
    };
    let pick = |k: usize| file.world_models.get(k).cloned().flatten();
    let name = pick(k).or_else(|| pick(0)).unwrap_or_default();
    Ok(Value::String(cx.intern_exact(&name)))
}

/// `weaponFireTime(weapon)`: `fireTime` in seconds, 0 for an unknown
/// weapon.
fn weapon_fire_time(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let t = weapon_file(host, cx, a.first())?
        .and_then(|f| f.pm.as_ref().map(|d| d.fire_time))
        .unwrap_or(0);
    Ok(Value::Float(t as f32 * 0.001))
}

/// The bones of a model argument, in the xmodel's own order. Retail reads its default model for a
/// name it does not find.
fn model_parts(
    host: &GameHost,
    cx: &Cx,
    v: Option<&Value>,
) -> Result<std::rc::Rc<crate::game::cod4::ModelTags>, ErrorKind> {
    let name = string(cx, v, "takes a model name")?.to_ascii_lowercase();
    let tags = &host.cod4().model_tags;
    (tags.get(&name).or_else(|| tags.get("void")).cloned())
        .ok_or_else(|| ErrorKind::Custom(format!("unknown model '{name}'")))
}

/// `getNumParts(model)` (0x80c00d8): `XModel::numBones`.
fn get_num_parts(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    Ok(Value::Int(model_parts(host, cx, a.first())?.len() as i32))
}

/// `getPartName(model, index)` (0x80c0104): that bone's name.
fn get_part_name(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let parts = model_parts(host, cx, a.first())?;
    let index = super::args::int(cx, a.get(1), "getPartName takes an index")?;
    let part = usize::try_from(index).ok().and_then(|i| parts.get(i));
    let Some((name, ..)) = part else {
        return Err(ErrorKind::Custom(format!(
            "index out of range (0 - {})",
            parts.len() as i32 - 1
        )));
    };
    Ok(Value::String(cx.intern_exact(name)))
}

/// An anim argument's clip, by its name.
fn clip_of(
    host: &GameHost,
    cx: &Cx,
    v: Option<&Value>,
) -> Result<std::rc::Rc<crate::game::cod4::AnimClip>, ErrorKind> {
    let name = match v {
        Some(&Value::Anim(a)) | Some(&Value::String(a)) => cx.resolve(a).to_ascii_lowercase(),
        _ => return Err(ErrorKind::BadType("takes an anim")),
    };
    host.cod4()
        .anim_clips
        .get(&name)
        .cloned()
        .ok_or_else(|| ErrorKind::Custom(format!("unknown anim '{name}'")))
}

/// `getAnimLength(anim)`: `XAnimGetLength`, `1 / frequency` seconds.
fn get_anim_length(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    Ok(Value::Float(clip_of(host, cx, a.first())?.length))
}

fn anim_has_notetrack(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let clip = clip_of(host, cx, a.first())?;
    let note = string(cx, a.get(1), "animHasNotetrack takes a notetrack")?.into_owned();
    Ok(Value::Int(i32::from(
        clip.notes
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case(&note)),
    )))
}

/// `getNotetrackTimes(anim, name)`: each of the note's times as a fraction
/// of the clip, in the clip's order.
fn get_notetrack_times(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let clip = clip_of(host, cx, a.first())?;
    let note = string(cx, a.get(1), "getNotetrackTimes takes a notetrack")?.into_owned();
    let arr = cx.new_array();
    for (i, (_, t)) in clip
        .notes
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case(&note))
        .enumerate()
    {
        cx.set_index(arr, ArrayKey::Int(i as i32), Value::Float(*t));
    }
    Ok(Value::Array(arr))
}

/// `corpse getCorpseAnim()`: the body's `legsAnim` (toggle bit off) as the
/// player animtree names it; anything but a player corpse is an error.
fn get_corpse_anim(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let Some(&legs) = host.cod4().corpse_anims.get(&id.0) else {
        return Err(ErrorKind::Custom("Only valid on player corpses".into()));
    };
    let anims = host.cod4().anims.as_ref();
    let name = anims.and_then(|a| a.name((legs & 0x1ff) as i32));
    Ok(Value::Anim(cx.intern_exact(name.unwrap_or_default())))
}

/// An entity's origin and angles as the script reads them.
fn place(host: &mut GameHost, cx: &mut Cx, id: vcod_gsc::EntId) -> (Vec3, Vec3) {
    let mut read = |n: &str| host.vec_field(cx, id, n);
    (read("origin"), read("angles"))
}

/// `player getVelocity()`: `ps.velocity` after its last cmd.
fn get_velocity(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    Ok(Value::Vector(host.cod4().clients[slot].velocity))
}

/// `player getAmmoCount(weapon)`: `BG_WeaponAmmo`, the clip and the
/// reserve (a clip-only weapon its clip); 0 for a weapon it does not have.
fn get_ammo_count(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(w) = super::cod4_client::weapon_arg(host, cx, a.first())? else {
        return Ok(Value::Int(0));
    };
    let c4 = host.cod4();
    let l = &c4.clients[slot].loadout;
    if !l.has(w) {
        return Ok(Value::Int(0));
    }
    let d = &c4.table.defs[w];
    let clip = l.ammoclip[d.clip_slot];
    Ok(Value::Int(if d.clip_only {
        clip
    } else {
        clip + l.ammo[d.ammo_slot]
    }))
}

/// `teamHasRadar`'s index for `allies` (2), `axis` (1) or `none` (0).
fn radar_team(cx: &Cx, v: Option<&Value>) -> Result<usize, ErrorKind> {
    let t = string(cx, v, "takes a team")?;
    match Team::from_script(&t) {
        Some(team) if team != Team::Spectator => Ok(team.wire() as usize),
        _ => Err(ErrorKind::Custom(format!(
            "Illegal team string '{t}'. Must be allies, axis, or none."
        ))),
    }
}

/// `setTeamRadar(team, on)`: `level.teamHasRadar`, which each end frame
/// writes to the team's `ps.radarEnabled`.
fn set_team_radar(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let t = radar_team(cx, a.first())?;
    let on = a.get(1).map(|v| v.as_bool()).transpose()?.unwrap_or(false);
    host.cod4_mut().team_radar[t] = on;
    Ok(Value::Undefined)
}

fn get_team_radar(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let t = radar_team(cx, a.first())?;
    Ok(Value::Int(i32::from(host.cod4().team_radar[t])))
}

/// A trace from `a[0]` to `a[1]` through the level's world
/// (`cod4_trace::trace4`), the end itself without a clip map.
fn traced(host: &GameHost, a: &[Value], mins: Vec3, maxs: Vec3) -> Ret {
    const USAGE: &str = "takes a start and an end";
    let (s, e) = (vector(a.first(), USAGE)?, vector(a.get(1), USAGE)?);
    let f = super::cod4_trace::trace4(host, s, e, mins, maxs, 1023, MASK_PHYSICS)
        .map_or(1.0, |t| t.fraction);
    // `start + (end - start) f`, rounded once (0x80be813.., 0x80c1ecb..).
    Ok(Value::Vector(
        vcod_common::x87::lerp_stored(s, e, f).to_array(),
    ))
}

/// `physicsTrace(start, end)`: a point trace under 0x820011, the point it
/// stops at.
fn physics_trace(host: &mut GameHost, _: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    traced(host, a, Vec3::ZERO, Vec3::ZERO)
}

/// `playerPhysicsTrace(start, end)`: the same with the player's box.
fn player_physics_trace(host: &mut GameHost, _: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    traced(host, a, PLAYER_MINS, PLAYER_MAXS)
}

/// `damageConeTrace` and `sightConeTrace` (0x80c5c80): `CanDamage`'s share
/// of the receiver in clear sight of `origin`, the entity given after it
/// passed.
fn cone_trace(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value], mask: u32) -> Ret {
    let id = entity_receiver(recv)?;
    let origin = vector(a.first(), "takes an origin")?;
    let Some(&Value::Entity(inflictor)) = a.get(1) else {
        return Err(ErrorKind::BadType("takes an entity to pass"));
    };
    let blast = Blast4 {
        origin,
        inflictor: Some(inflictor),
        inner: 0.0,
        outer: 0.0,
        radius: 0.0,
        cone: radius::NO_CONE,
        cone_dir: Vec3::ZERO,
    };
    let pass = [Some(id.0), Some(inflictor.0)];
    let brushes = host.cod4().trace_brushes.clone();
    let ps = ClientSlot::of_entity(&host.ents, id)
        .and_then(|slot| radius::script_state(host, slot.index()));
    let share = if let Some(ps) = ps {
        let now = host.level_time_ms;
        radius::body_share(host, cx, &brushes, &ps, now, &blast, mask, pass)
    } else {
        let target = blast_box(host, cx, id).unwrap_or_else(|| {
            let (at, _) = place(host, cx, id);
            BlastBox::linked(at, Vec3::ZERO, Vec3::ZERO)
        });
        radius::entity_share(host, cx, &brushes, &target, &blast, mask, pass)
    };
    Ok(Value::Float(share))
}

fn damage_cone_trace(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    cone_trace(host, cx, recv, a, MASK_DAMAGE_CONE)
}

fn sight_cone_trace(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    cone_trace(host, cx, recv, a, MASK_SIGHT_CONE)
}

/// `grenade detonate([attacker])`: the missile explodes on the level's
/// next missile pass (`G_ExplodeMissile`), its parent the attacker when
/// one is given (the world for `undefined`).
fn detonate(host: &mut GameHost, _: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    if !host.cod4().missiles.iter().any(|m| m.id == id) {
        return Err(ErrorKind::Custom("entity is not a grenade".into()));
    }
    let parent = match a.first() {
        None => None,
        Some(Value::Entity(p)) => match ClientSlot::of_entity(&host.ents, *p) {
            Some(slot) => Some(Some(slot.index())),
            None => return Err(ErrorKind::Custom("Entity is not a player".into())),
        },
        Some(_) => Some(None),
    };
    host.cod4_mut().detonations.push((id, parent));
    Ok(Value::Undefined)
}

fn alias_parm(host: &mut GameHost, cx: &mut Cx, a: &[Value]) -> Result<i32, ErrorKind> {
    Ok((super::sound::alloc_alias(host, cx, a)? - super::sound::sounds_base(host)) as i32)
}

/// `ent playSoundToTeam(alias, team[, ignore])`: an `EV_SOUND_ALIAS` temp
/// entity at the entity, broadcast, its `r.clientMask` open to the team's
/// clients but `ignore`.
fn play_sound_to_team(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let team = match &*string(cx, a.get(1), "playSoundToTeam takes a team")? {
        t @ ("allies" | "axis") => t.to_string(),
        t => {
            return Err(ErrorKind::Custom(format!(
                "Illegal team string '{t}'. Must be allies, or axis."
            )));
        }
    };
    let ignore = match a.get(2) {
        Some(Value::Entity(p)) => match ClientSlot::of_entity(&host.ents, *p) {
            Some(slot) => Some(slot.index()),
            None => {
                return Err(ErrorKind::Custom(format!("entity {} is not a player", p.0)));
            }
        },
        _ => None,
    };
    let parm = alias_parm(host, cx, a)?;
    let (origin, _) = place(host, cx, id);
    let mut mask = 0u64;
    let sessionteam = cx.intern_folded("sessionteam");
    for slot in host.client_slots().into_iter().map(ClientSlot::index) {
        let Some(e) = host.ents.handle(slot as u32) else {
            continue;
        };
        let on = match host.get_field(cx, e, sessionteam) {
            Value::String(t) => cx.resolve(t) == team,
            _ => false,
        };
        if Some(slot) != ignore && on {
            mask |= 1 << slot;
        }
    }
    host.add_temp_entity(
        cx,
        sound_temp(origin, EV_SOUND_ALIAS, parm, Scope::Clients(mask)),
    );
    Ok(Value::Undefined)
}

/// `ent playSoundToPlayer(alias, player)` (0x80c26ea): [`play_sound_to_team`]'s temp entity, open
/// to the one client.
fn play_sound_to_player(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let parm = alias_parm(host, cx, a)?;
    let Some(&Value::Entity(p)) = a.get(1) else {
        return Err(ErrorKind::BadType("not an entity"));
    };
    let Some(slot) = ClientSlot::of_entity(&host.ents, p) else {
        return Err(ErrorKind::Custom(format!("entity {} is not a player", p.0)));
    };
    let (origin, _) = place(host, cx, id);
    host.add_temp_entity(
        cx,
        sound_temp(
            origin,
            EV_SOUND_ALIAS,
            parm,
            Scope::Clients(1 << slot.index()),
        ),
    );
    Ok(Value::Undefined)
}

/// `ent playSound(alias)`: a broadcast temp entity. The shared handler raises CoD1's event number
/// in the entity's ring, which no CoD4 client names.
fn play_sound(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    super::sound::play_sound_temp(host, cx, recv, a, EV_SOUND_ALIAS)
}

fn play_sound_as_master(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let parm = alias_parm(host, cx, a)?;
    let (origin, _) = place(host, cx, id);
    host.add_temp_entity(
        cx,
        sound_temp(origin, EV_SOUND_ALIAS_AS_MASTER, parm, Scope::Broadcast),
    );
    Ok(Value::Undefined)
}

/// `Scr_SetFxAngles` (0x80c6852): without a direction (270, 0, 0), straight up.
fn fx_angles(forward: Option<Vec3>, up: Option<Vec3>, fx: i32) -> Result<[f32; 3], ErrorKind> {
    let nonzero = |v: Vec3, what: &str| {
        let n = v.normalize_or_zero();
        if n == Vec3::ZERO {
            Err(ErrorKind::Custom(format!(
                "{what} called with (0 0 0) direction (effect {fx})"
            )))
        } else {
            Ok(n)
        }
    };
    let Some(f) = forward else {
        return Ok([270.0, 0.0, 0.0]);
    };
    let f = nonzero(f, "forward")?;
    let Some(u) = up else {
        return Ok(axis_to_angles([f, Vec3::ZERO, Vec3::Z]).to_array());
    };
    let u = nonzero(u, "up")?;
    let u = (u - f * f.dot(u)).normalize_or_zero();
    if u == Vec3::ZERO {
        return Err(ErrorKind::Custom(
            "forward and up vectors are the same direction or exact opposite directions".into(),
        ));
    }
    Ok(axis_to_angles([f, u.cross(f), u]).to_array())
}

fn spawn_fx_entity(host: &mut GameHost, cx: &mut Cx, origin: Vec3, fx: Fx4) -> Ret {
    let id = host.ents.spawn(cx)?;
    let classname = cx.intern_folded("classname");
    let noclass = Value::String(cx.intern_exact("noclass"));
    host.set_field(cx, id, classname, noclass)?;
    let og = cx.intern_folded("origin");
    host.set_field(cx, id, og, Value::Vector(origin.to_array()))?;
    host.cod4_mut().fx.insert(id, fx);
    Ok(Value::Entity(id))
}

/// `playFx(fx, origin[, forward[, up]])` (`Scr_PlayFX`): the id's low byte is the parm. The angles
/// go into `origin2` here, which `temp_entities4` moves to `apos.trBase`.
fn play_fx(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    if !(2..=4).contains(&a.len()) {
        return Err(ErrorKind::Custom("Incorrect number of parameters".into()));
    }
    let fx = float(cx, a.first(), "playFx takes an effect id")? as i32;
    let origin = vector(a.get(1), "playFx takes an origin")?;
    let forward = a
        .get(2)
        .map(|v| vector(Some(v), "playFx takes a forward"))
        .transpose()?;
    let up = a
        .get(3)
        .map(|v| vector(Some(v), "playFx takes an up"))
        .transpose()?;
    let angles = fx_angles(forward, up, fx)?;
    host.add_temp_entity(
        cx,
        TempEntity {
            origin2: Some(angles),
            ..sound_temp(origin, EV_PLAY_FX, fx & 0xff, Scope::Pvs)
        },
    );
    Ok(Value::Undefined)
}

/// `spawnFx(fx, origin[, forward[, up]])`: an `ET_FX` entity whose effect
/// waits for `triggerFx`.
fn spawn_fx(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    if !(2..=4).contains(&a.len()) {
        return Err(ErrorKind::Custom("Incorrect number of parameters".into()));
    }
    let fx = float(cx, a.first(), "spawnFx takes an effect id")? as i32;
    let origin = vector(a.get(1), "spawnFx takes an origin")?;
    let forward = a
        .get(2)
        .map(|v| vector(Some(v), "spawnFx takes a forward"))
        .transpose()?;
    let up = a
        .get(3)
        .map(|v| vector(Some(v), "spawnFx takes an up"))
        .transpose()?;
    let angles = fx_angles(forward, up, fx)?;
    let rec = Fx4 {
        etype: crate::game::cod4::ET_FX,
        fx: fx & 0xff,
        origin: origin.to_array(),
        angles,
        time2: 0,
        cull: 0.0,
        period_ms: 0,
    };
    spawn_fx_entity(host, cx, origin, rec)
}

/// `triggerFx(fx[, time])`: the effect starts at `time` seconds of level
/// time (`time2`), now without one.
fn trigger_fx(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let Some(&Value::Entity(id)) = a.first() else {
        return Err(ErrorKind::BadType("triggerFx takes an entity"));
    };
    let at = match a.get(1) {
        Some(v) => (float(cx, Some(v), "triggerFx takes a time")? * 1000.0).round() as i32,
        None => host.level_time_ms,
    };
    match host.cod4_mut().fx.get_mut(&id) {
        Some(f) if f.etype == crate::game::cod4::ET_FX => f.time2 = at,
        _ => {
            return Err(ErrorKind::Custom(
                "entity wasn't created with 'newFx'".into(),
            ));
        }
    }
    Ok(Value::Undefined)
}

/// `playLoopedFx(fx, repeat, origin[, cull[, forward[, up]]])`: an
/// `ET_LOOP_FX` entity, its period in ms and cull distance in
/// `lerp.u.loopFx`.
fn play_looped_fx(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    if !(3..=6).contains(&a.len()) {
        return Err(ErrorKind::Custom("Incorrect number of parameters".into()));
    }
    let fx = float(cx, a.first(), "playLoopedFx takes an effect id")? as i32;
    let period_ms = (float(cx, a.get(1), "playLoopedFx takes a repeat")? * 1000.0).round() as i32;
    let origin = vector(a.get(2), "playLoopedFx takes an origin")?;
    let cull = a
        .get(3)
        .map(|v| float(cx, Some(v), "playLoopedFx takes a cull distance"))
        .transpose()?;
    let forward = a
        .get(4)
        .map(|v| vector(Some(v), "playLoopedFx takes a forward"))
        .transpose()?;
    let up = a
        .get(5)
        .map(|v| vector(Some(v), "playLoopedFx takes an up"))
        .transpose()?;
    if period_ms <= 0 {
        return Err(ErrorKind::Custom(format!(
            "playLoopedFx called with repeat < 0.001 seconds (effect {fx})"
        )));
    }
    let rec = Fx4 {
        etype: crate::game::cod4::ET_LOOP_FX,
        fx: fx & 0xff,
        origin: origin.to_array(),
        angles: fx_angles(forward, up, fx)?,
        time2: 0,
        cull: cull.unwrap_or(0.0),
        period_ms,
    };
    spawn_fx_entity(host, cx, origin, rec)
}

/// The tag `name` of a playing body as the last frame posed it, its attachments' bones included, or
/// of a helicopter: (origin, axis rows). `None` for an entity no frame posed or a bone it lacks.
pub(crate) fn posed_tag(host: &mut GameHost, id: EntId, name: &str) -> Option<(Vec3, [Vec3; 3])> {
    if let Some(h) = host.cod4().helis.iter().find(|h| h.id == id) {
        let (at, turn) = crate::game::cod4::vehicle::heli_tag(host.cod4(), h, name)?;
        let m = Mat3::from_quat(turn);
        return Some((at, [m.x_axis, m.y_axis, m.z_axis]));
    }
    posed_body_tag(host, id.0, name)
}

/// [`posed_tag`] placed where the body stands at the call: `G_DObjGetWorldTagMatrix` (0x80cc7ba)
/// reads `r.currentOrigin` and `r.currentAngles` then (cod4-combat.md 3.3, 6.1). The read eases the
/// frame's controls unless a trace did already.
pub(crate) fn posed_body_tag(
    host: &mut GameHost,
    entity: u32,
    name: &str,
) -> Option<(Vec3, [Vec3; 3])> {
    let slot = entity as usize;
    let now = host.level_time_ms;
    let c4 = host.cod4_mut();
    let p = c4.posed_bodies.iter_mut().find(|p| p.entity == entity)?;
    let i = p
        .rig
        .skeleton
        .bones()
        .iter()
        .position(|b| b.name.eq_ignore_ascii_case(name))?;
    if p.built_at != Some(now) {
        p.built_at = Some(now);
        p.controls = p.eased_controls;
        c4.script_poses.push((slot, now, p.controls));
    }
    let mat = crate::game::cod4::combat::skel_mats(&p.rig.skeleton, p.pose(), Some(&p.controls))[i];
    let (body_origin, body_yaw) = (p.origin, p.yaw);
    let (origin, yaw) = match host.cod4().clients[slot].corpse_source {
        Some(c) => super::cod4_combat::current_place(host, slot, &c),
        None => (body_origin, body_yaw),
    };
    Some(world_tag(&mat, origin, yaw))
}

/// `G_DObjGetWorldTagMatrix` (0x80cc7ba) of a body at `origin` turned `yaw`: each sum on the x87
/// stack and stored once. Returns (origin, axis rows).
fn world_tag(mat: &vcod_cod4::skel::AnimMat, origin: Vec3, yaw: f32) -> (Vec3, [Vec3; 3]) {
    use vcod_common::x87::F80;
    let r = vcod_common::x87::radians(yaw);
    let (sy, cy) = (vcod_common::libm::sinf(r), vcod_common::libm::cosf(r));
    // Pitch and roll 0: every product but the yaw's sine and cosine is
    // by 0 or 1, so the rows are exact.
    let axis = [[cy, sy, 0.0], [-sy, cy, 0.0], [0.0, 0.0, 1.0]];
    let f = F80::from_f32;
    let turned = |v: [f32; 3], k: usize| {
        (f(v[0]) * f(axis[0][k]) + f(v[1]) * f(axis[1][k])) + f(v[2]) * f(axis[2][k])
    };
    let rows = mat
        .axis()
        .map(|m| Vec3::from_array([0, 1, 2].map(|k| turned(m, k).to_f32())));
    let at = Vec3::from_array([0, 1, 2].map(|k| (turned(mat.trans, k) + f(origin[k])).to_f32()));
    (at, rows)
}

/// The receiver's tag `name`: a playing body's or a helicopter's posed
/// ([`posed_tag`]), anything else's in its model's bind pose placed by the
/// entity's origin and angles: (origin, axis rows).
fn tag(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Recv,
    a: &[Value],
) -> Result<(Vec3, [Vec3; 3]), ErrorKind> {
    let id = entity_receiver(recv)?;
    let name = string(cx, a.first(), "takes a tag name")?.into_owned();
    let model_atom = cx.intern_folded("model");
    let mut model = match host.get_field(cx, id, model_atom) {
        Value::String(s) => cx.resolve(s).to_string(),
        _ => String::new(),
    };
    if let Some(t) = posed_tag(host, id, &name) {
        return Ok(t);
    }
    let (mut origin, mut angles) = place(host, cx, id);
    if let Some(m) = host.cod4().missiles.iter().find(|m| m.id == id) {
        origin = m.origin;
        angles = m.angles;
        if model.is_empty() {
            let w = host
                .cod4()
                .weapons
                .get((m.weapon as usize).wrapping_sub(1))
                .cloned();
            model = w
                .and_then(|w| {
                    host.cod4()
                        .weapon_files
                        .get(&w.to_ascii_lowercase())
                        .cloned()
                })
                .and_then(|f| f.models.last().cloned())
                .unwrap_or_default();
        }
    }
    let tags = host
        .cod4()
        .model_tags
        .get(&model.to_ascii_lowercase())
        .cloned();
    let Some(&(_, pos, rot)) = tags
        .as_ref()
        .and_then(|t| t.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(&name)))
    else {
        return Err(ErrorKind::Custom(format!(
            "tag '{name}' does not exist in model '{model}' (or any attached submodels)"
        )));
    };
    let e = axis(angles);
    let m = Mat3::from_quat(rot);
    let bone = [m.x_axis, m.y_axis, m.z_axis];
    Ok((
        origin + e[0] * pos.x + e[1] * pos.y + e[2] * pos.z,
        mul(bone, e),
    ))
}

/// `ent getTagOrigin(tag)`.
fn get_tag_origin(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    Ok(Value::Vector(tag(host, cx, recv, a)?.0.to_array()))
}

/// `ent getTagAngles(tag)`.
fn get_tag_angles(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    Ok(Value::Vector(
        axis_to_angles(tag(host, cx, recv, a)?.1).to_array(),
    ))
}

/// 1.7's `EV_PLAY_FX_ON_TAG` (`vcod_cod4::net::events`, 56).
const EV_PLAY_FX_ON_TAG: i32 = 56;

/// `playFxOnTag(fx, entity, tag)` (`Scr_PlayFXOnTag` 0x80bdec6): the id is 1..99, and `"%02d%s"`
/// of it and the tag is indexed from 1698.
fn play_fx_on_tag(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let usage = "USAGE: playFxOnTag <effect id from loadFx> <entity> <tag name>";
    let [Value::Int(fx), Value::Entity(ent), tag] = a else {
        return Err(ErrorKind::BadType(usage));
    };
    let (fx, ent) = (*fx, *ent);
    if !(1..100).contains(&fx) {
        return Err(ErrorKind::Custom(format!("effect id {fx} is invalid")));
    }
    let tag = string(cx, Some(tag), usage)?.into_owned();
    if tag.contains('"') {
        return Err(ErrorKind::Custom(
            "cannot use \" characters in tag names".into(),
        ));
    }
    let model_atom = cx.intern_folded("model");
    let model = match host.get_field(cx, ent, model_atom) {
        Value::String(s) => cx.resolve(s).to_ascii_lowercase(),
        _ => String::new(),
    };
    if model.is_empty() {
        return Err(ErrorKind::Custom(
            "cannot play fx on entity with no model".into(),
        ));
    }
    if crate::game::link::tag_check(host, cx, ent, &tag).is_err() {
        return Err(ErrorKind::Custom(format!(
            "tag '{tag}' does not exist on entity with model '{model}'"
        )));
    }
    let parm =
        host.allocators
            .fx_tag_index(&mut host.configstrings, fx, &tag.to_ascii_lowercase())?;
    if let Some(slot) = ClientSlot::of_entity(&host.ents, ent) {
        let c = &mut host.cod4_mut().clients[slot.index()];
        c.events.push((EV_PLAY_FX_ON_TAG as u32, parm as u32));
    } else if let Some(e) = host.ents.get_mut(ent) {
        e.events.add(EV_PLAY_FX_ON_TAG, parm);
    }
    Ok(Value::Undefined)
}

/// `player setDepthOfField(nearStart, nearEnd, farStart, farEnd,
/// nearBlur, farBlur)`: the playerstate's six `dof*` fields at the end
/// frame.
fn set_depth_of_field(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let mut v = [0.0f32; 6];
    for (i, x) in v.iter_mut().enumerate() {
        *x = float(cx, a.get(i), "setDepthOfField takes six numbers")?;
    }
    host.cod4_mut().clients[slot].dof = Some(v);
    Ok(Value::Undefined)
}

/// `player setViewModelDepthOfField(start, end)` (0x80c4636): both 0 unless the start is under the
/// end.
fn set_view_model_depth_of_field(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let mut range = [0.0f32; 2];
    for (i, x) in range.iter_mut().enumerate() {
        *x = float(cx, a.get(i), "setViewModelDepthOfField takes two numbers")?;
    }
    if range[0] < 0.0 {
        return Err(ErrorKind::BadType("start must be >= 0"));
    }
    if range[1] < 0.0 {
        return Err(ErrorKind::BadType("end must be >= 0"));
    }
    if range[0] >= range[1] {
        range = [0.0; 2];
    }
    host.cod4_mut().clients[slot].viewmodel_dof = Some(range);
    Ok(Value::Undefined)
}

/// `(buttons | buttonsSinceLastFrame) & bit` of the client's cmds.
fn button(host: &GameHost, recv: Recv, bit: u32) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let c = &host.cod4().clients[slot];
    Ok(Value::Int(i32::from(
        (c.buttons | c.buttons_since) & bit != 0,
    )))
}

/// `useButtonPressed` (0x80a9b46) tests 0x28, `attackButtonPressed` (0x80a9aae) 0x1,
/// `adsButtonPressed` (0x80a9a14) 0x800. A killcam follower's cmds count too: the stock skip polls
/// the use key (cod4-combat.md 7).
fn use_button_pressed(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    button(host, recv, 0x28)
}

fn attack_button_pressed(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    button(host, recv, 0x1)
}

fn ads_button_pressed(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    button(host, recv, 0x800)
}

fn frag_button_pressed(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    button(host, recv, 0x4000)
}

fn melee_button_pressed(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    button(host, recv, 0x4)
}

fn secondary_offhand_button_pressed(
    host: &mut GameHost,
    _: &mut Cx,
    recv: Recv,
    _: &[Value],
) -> Ret {
    button(host, recv, 0x8000)
}

/// `player beginLocationSelection(material[, radius])`: `ps.locationSelectionInfo` is the selector
/// slot, 1-based, and the radius over the minimap's height in six bits, 0.15 without one.
fn begin_location_selection(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let name = string(cx, a.first(), "beginLocationSelection takes a material")?.into_owned();
    let base = crate::game::cod4::CS_LOC_SEL_MTLS;
    let index = (base..base + 3)
        .position(|i| host.configstrings[i].eq_ignore_ascii_case(&name))
        .ok_or_else(|| ErrorKind::Custom(format!("location selector '{name}' not precached")))?
        + 1;
    let radius = match a.get(1) {
        None => 0.15,
        Some(v) => {
            let r = float(cx, Some(v), "beginLocationSelection takes a radius")?;
            if r <= 0.0 {
                return Err(ErrorKind::Custom(
                    "Radius of location selector must be greater than zero".into(),
                ));
            }
            let h = crate::game::cod4::compass(host).map_or(0.0, |c| c.world_size[1]);
            fguard::clamp(if h <= 0.0 { r / 1000.0 } else { r / h }, 0.0, 1.0)
        }
    };
    let bits = (radius * 63.0).round() as u32;
    host.cod4_mut().clients[slot].location_selection = Some(index as u32 | bits << 2);
    Ok(Value::Undefined)
}

fn end_location_selection(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    host.cod4_mut().clients[slot].location_selection = Some(0);
    Ok(Value::Undefined)
}

/// `player updateDMScores()`: `I <client> <score>` for the player, then
/// for the best other client by the scoreboard's order, ignorable.
fn update_dm_scores(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let to = client_receiver(host, recv)?;
    let slot = to.index();
    let score_of = |host: &mut GameHost, cx: &mut Cx, s: usize| {
        let f = cx.intern_folded("score");
        match host
            .ents
            .handle(s as u32)
            .map(|id| host.get_field(cx, id, f))
        {
            Some(Value::Int(i)) => i,
            _ => 0,
        }
    };
    let mine = score_of(host, cx, slot);
    host.client_commands.push(to, format!("I {slot} {mine}"));
    let best = host
        .client_slots()
        .into_iter()
        .map(ClientSlot::index)
        .filter(|&s| s != slot)
        .map(|s| (score_of(host, cx, s), s))
        .collect::<Vec<_>>();
    if let Some(&(score, s)) = best
        .iter()
        .max_by_key(|&&(sc, s)| (sc, std::cmp::Reverse(s)))
    {
        host.client_commands.push(to, format!("I {s} {score}"));
    }
    Ok(Value::Undefined)
}

/// `hud setWaypoint(constantSize[, offscreenMaterial])`: type 13, the flag
/// in `value`, the material's index in `offscreenMaterialIdx` (0 without).
fn set_waypoint(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let id = super::hud::hud_receiver(host, recv)?;
    let on = float(cx, a.first(), "setWaypoint takes a boolean")? as i32;
    let material = match a.get(1) {
        Some(v) => {
            let name = string(cx, Some(v), "setWaypoint takes a material")?.into_owned();
            let name = host.shader_name(&name);
            host.allocators
                .shader_index(&mut host.configstrings, &name, host.initializing)?
        }
        None => 0,
    };
    super::hud::with_hud(host, id, |h| {
        h.elem_type = HE_TYPE_WAYPOINT;
        h.value = on as f32;
        h.offscreen_material = material;
    })?;
    Ok(Value::Undefined)
}

fn set_target_ent(host: &mut GameHost, _: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let id = super::hud::hud_receiver(host, recv)?;
    let Some(&Value::Entity(t)) = a.first() else {
        return Err(ErrorKind::BadType("setTargetEnt takes an entity"));
    };
    super::hud::with_hud(host, id, |h| h.target_ent = t.0)?;
    Ok(Value::Undefined)
}

fn clear_target_ent(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let id = super::hud::hud_receiver(host, recv)?;
    super::hud::with_hud(host, id, |h| {
        h.target_ent = crate::game::entity::HUD_OWNER_ALL;
    })?;
    Ok(Value::Undefined)
}

/// `hud clearAllTextAfterHudElem()`: every localized string past the
/// element's text emptied.
fn clear_all_text_after(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let id = super::hud::hud_receiver(host, recv)?;
    let text = host.ents.get(id).and_then(|e| e.hud).map_or(0, |h| h.text);
    if text == 0 {
        return Err(ErrorKind::Custom(
            "Hud elem doesn't reference any text.  Make sure to call setText before using clearAllTextAfterHudElem.".into(),
        ));
    }
    let (first, last) = host
        .allocators
        .layout()
        .bounds(crate::configstrings::CsRange::Localized);
    let base = first - 1;
    for slot in base + text as usize + 1..=last {
        host.configstrings.set(slot, String::new());
    }
    Ok(Value::Undefined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_gsc::Target;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).abs().max_element() < 1e-3
    }

    #[test]
    fn play_sound_notes_a_players_plant() {
        let (mut vm, mut host) = crate::game::testing::fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 3, None).unwrap();
            let plain = host.ents.spawn(cx).unwrap();
            let [plant, tick] =
                ["mp_bomb_plant", "mp_bomb_tick"].map(|a| Value::String(cx.intern_exact(a)));
            let mut play =
                |id, a| play_sound(&mut host, cx, Some(Target::Entity(id)), &[a]).unwrap();
            play(e, tick);
            play(plain, plant);
            play(e, plant);
            let noted: Vec<usize> = host.objective_noises.iter().map(|n| n.1).collect();
            assert_eq!(noted, [3]);
        });
    }

    #[test]
    fn axis_to_angles_undoes_angles_to_axis() {
        for a in [
            Vec3::new(10.0, 30.0, 0.0),
            Vec3::new(-20.0, 200.0, 15.0),
            Vec3::new(45.0, 90.0, -30.0),
        ] {
            let back = axis_to_angles(axis(a));
            let want = Vec3::new(a.x.rem_euclid(360.0), a.y.rem_euclid(360.0), a.z);
            assert!(close(back, want), "{a} -> {back}");
        }
    }

    #[test]
    fn combined_yaws_add() {
        let c = axis_to_angles(mul(
            axis(Vec3::new(0.0, 30.0, 0.0)),
            axis(Vec3::new(0.0, 45.0, 0.0)),
        ));
        assert!(close(c, Vec3::new(0.0, 75.0, 0.0)), "{c}");
    }

    #[test]
    fn fx_angles_point_along_the_forward() {
        let a = fx_angles(Some(Vec3::new(0.0, 1.0, 0.0)), None, 1).unwrap();
        assert!(close(Vec3::from(a), Vec3::new(0.0, 90.0, 0.0)), "{a:?}");
        let a = fx_angles(Some(Vec3::X), Some(Vec3::new(0.0, 1.0, 1.0)), 1).unwrap();
        assert!(close(Vec3::from(a), Vec3::new(0.0, 0.0, -45.0)), "{a:?}");
        assert!(fx_angles(Some(Vec3::X), Some(Vec3::X), 1).is_err());
        assert_eq!(fx_angles(None, None, 1).unwrap(), [270.0, 0.0, 0.0]);
    }
}
