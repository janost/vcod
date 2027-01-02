//! The object table as packet entities: what retail links and does not mark `NOCLIENT`, before any
//! cull (protocol doc, "Which entities a client is sent").
//!
//! Bodies (`64..71`), temp entities and missiles are added by the server, not here: the A/B gates
//! read `packet_entities` for the map's own static set.

use super::host::GameHost;
use crate::game::entity::{GEntity, HudState};
use crate::game::profile::{TriggerWire, WeaponNumbering};
use std::collections::BTreeMap;
use vcod_common::game::Game;
use vcod_common::movetrace::{Body, CONTENTS_BODY};
use vcod_common::net::flags::{
    EF_FIRING, EF_NODRAW, EF_TELEPORT_BIT, ET_CORPSE, ET_FX, ET_ITEM, ET_MOVER, ET_PLAYER,
    ET_SCRIPTMOVER, ET_SOUND_BLEND_V22, ET_TURRET, SOLID_BMODEL,
};
use vcod_common::net::msg::{EntityState, EsField, HudElem, MAX_HUD_ELEMS, PsField};
use vcod_common::net::protocol::{Cod1Wire, ENTITYNUM_NONE};
use vcod_common::net::trajectory::{TR_INTERPOLATE, Trajectory};
use vcod_gsc::EntId;
use vcod_gsc::{Cx, Host, Value};

/// `eFlags` 2, which every trigger's spawn but `trigger_use`'s ORs in
/// (`InitTrigger` 0x65784). Unnamed in the 1.1 headers we have.
const EF_TRIGGER: i32 = 2;
/// CoD2's: `InitTrigger` (0x811c504) ORs in 1.
const COD2_EF_TRIGGER: i32 = 1;
/// CoD4's: 1 and the nodraw 0x20 of a trigger with no model.
const COD4_EF_TRIGGER: i32 = 0x21;
/// `eFlags` as the traces carry it on every item, and `clientNum` on one no
/// dropper's lockout holds: 0x3fe through the 8-bit netfield
/// (docs/research/cod11-items.md section 9).
const ITEM_EFLAGS: i32 = 16;
const ITEM_CLIENTNUM: i32 = 254;
/// CoD2's and CoD4's `enableAimAssist`.
const EF_AIM_ASSIST: i32 = 0x800;
/// A turret's `apos.trType` in both maps' traces.
const TURRET_APOS_TRTYPE: i32 = 3;

/// The numbers [`build`] writes an entity in. vcod's shared code keeps 1.1's; a game that numbers
/// them otherwise maps them here, as each entity is built (`HostProfile::entities`; CoD2's are
/// `cod2_wire::COD2_ENTITY_NUMBERS`, cod2-protocol.md 14.1).
pub struct EntityNumbers {
    pub et_item: i32,
    /// A `func_bobbing`, `func_pendulum` or `func_static`.
    pub et_mover: i32,
    pub et_scriptmover: i32,
    pub et_fx: i32,
    pub et_turret: i32,
    pub ef_teleport: i32,
    pub ef_nodraw: i32,
    /// What `notSolid()` sets on a brush model; CoD1's sets nothing (movers doc 9).
    pub ef_nonsolid: i32,
    pub ef_firing: i32,
    /// What every item carries in `eFlags` beside `ef_nodraw`.
    pub item_eflags: i32,
    /// A ring event raised in 1.1's numbering, `None` for one the game has
    /// no event for: it goes out as none, its parm 0.
    pub event: fn(i32) -> Option<i32>,
    /// A `trType` in 1.1's numbering.
    pub tr_type: fn(i32) -> i32,
}

/// 1.1's numbers, which 1.5 and United Offensive build in too
/// ([`entity_to_protocol`] maps what UO renumbered once a snapshot).
pub const COD1_ENTITY_NUMBERS: EntityNumbers = EntityNumbers {
    et_item: ET_ITEM,
    et_mover: ET_MOVER,
    et_scriptmover: ET_SCRIPTMOVER,
    et_fx: ET_FX,
    et_turret: ET_TURRET,
    ef_teleport: EF_TELEPORT_BIT,
    ef_nodraw: EF_NODRAW,
    ef_nonsolid: 0,
    ef_firing: EF_FIRING,
    item_eflags: ITEM_EFLAGS,
    event: Some,
    tr_type: |t| t,
};

/// Marks an `eType` that is United Offensive's own (a vehicle, 12): 1.1's
/// numbering puts its events there, so the type rides above the 8-bit
/// field until [`entity_to_protocol`] takes the marker off.
pub const ET_RAW: i32 = 0x100;

/// The vehicle a UO sound blend belongs to: the snapshot builder (coduo_lnxded 0x8096c6a;
/// coduo-vehicles.md 10.2) tests the blend by that entity's flags, broadcast time and clusters,
/// never its own.
pub fn sound_blend_vehicle(p: &Cod1Wire, es: &EntityState) -> Option<u32> {
    let other = es.get(p, EsField::OtherEntityNum);
    (es.get(p, EsField::EType) == (ET_RAW | ET_SOUND_BLEND_V22) && other != ENTITYNUM_NONE as i32)
        .then_some(other as u32)
}

/// An entity in vcod's (1.1's) numbering, put into the protocol's: the `eFlags` layout, the event
/// ids and an event entity's `eType`. Identity on 1.1 and 1.5. The obituary's means of death is
/// already the protocol's.
pub fn entity_to_protocol(p: &Cod1Wire, es: &mut EntityState) {
    if p.et_events == vcod_common::net::events::ET_EVENTS {
        return;
    }
    // A UO-only type rides above 1.1's event range ([`ET_RAW`]).
    let etype = es.get(p, EsField::EType);
    es.set(
        p,
        EsField::EFlags,
        (p.eflags_from_v1)(es.get(p, EsField::EFlags)),
    );
    for f in EsField::EVENTS {
        es.set(p, f, (p.event_from_v1)(es.get(p, f)));
    }
    if etype & ET_RAW != 0 {
        es.set(p, EsField::EType, etype & !ET_RAW);
        return;
    }
    // UO's `G_DObjUpdate` (0x77df9) puts a model entity's model in `s.xmodel`, 1.1's (0x66054) in
    // `s.index`; a brush model keeps its number in `index` (coduo-diff.md 22).
    if EsField::Xmodel.slot(p).is_some()
        && matches!(
            etype,
            vcod_common::net::flags::ET_SCRIPTMOVER | vcod_common::net::flags::ET_TURRET
        )
        && es.get(p, EsField::Solid) != vcod_common::net::flags::SOLID_BMODEL
    {
        es.set(p, EsField::Xmodel, es.get(p, EsField::Index));
        es.set(p, EsField::Index, 0);
    }
    if etype >= vcod_common::net::events::ET_EVENTS {
        let event = (p.event_from_v1)(etype - vcod_common::net::events::ET_EVENTS);
        es.set(p, EsField::EType, p.et_events + event);
    }
}

/// [`entity_to_protocol`] for a playerstate: its `eFlags` and its event
/// ring.
pub fn ps_to_protocol(p: &Cod1Wire, ps: &mut vcod_common::net::msg::PlayerState) {
    if p.et_events == vcod_common::net::events::ET_EVENTS {
        return;
    }
    ps.set(
        p,
        PsField::EFlags,
        (p.eflags_from_v1)(ps.get(p, PsField::EFlags)),
    );
    for f in PsField::EVENTS {
        ps.set(p, f, (p.event_from_v1)(ps.get(p, f)));
    }
}

/// The `r.mins`/`r.maxs` an entity's spawn function leaves on it, before the engine's link epsilon:
/// `G_SpawnItem` (0x4e6ed) a unit each way for a weapon row (items doc 14), `G_SpawnTurret`
/// (0x52f75) (-32, -32, 0) to (32, 32, 56).
pub fn link_box(etype: i32) -> ([f32; 3], [f32; 3]) {
    link_box_of(match etype {
        ET_TURRET => LinkBox::Turret,
        ET_SCRIPTMOVER => LinkBox::ScriptMover,
        ET_PLAYER | ET_CORPSE => LinkBox::Body,
        _ => LinkBox::Point,
    })
}

/// Which spawn's box an entity links with, whatever its game numbers its
/// `eType` ([`link_box_of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkBox {
    Turret,
    ScriptMover,
    Body,
    Point,
}

pub fn link_box_of(class: LinkBox) -> ([f32; 3], [f32; 3]) {
    match class {
        LinkBox::Turret => crate::game::turret::TURRET_BOX,
        // `SP_script_model` never writes one. A `script_brushmodel` links with its inline model's
        // bounds instead (`crate::world`).
        LinkBox::ScriptMover => ([0.0; 3], [0.0; 3]),
        // A corpse is 30 high (combat doc 5.2); the taller player's box only widens the cull.
        LinkBox::Body => (
            [
                -vcod_common::pmove::HALF_WIDTH,
                -vcod_common::pmove::HALF_WIDTH,
                0.0,
            ],
            [
                vcod_common::pmove::HALF_WIDTH,
                vcod_common::pmove::HALF_WIDTH,
                vcod_common::pmove::HEIGHT_STAND,
            ],
        ),
        LinkBox::Point => ([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]),
    }
}

/// `HudElem_UpdateClient` (0x4be8c): what one client is sent of the pool, the archived array and
/// the current one, 31 each, in block 5's order (protocol doc, "Block 5").
pub fn hud_elems(host: &GameHost, slot: usize, team: i32) -> (Vec<HudElem>, Vec<HudElem>) {
    let mut archived = Vec::new();
    let mut current = Vec::new();
    for (id, _, state) in hud_visible(host, slot, team, false) {
        let out = match hud_field_i32(host, id, "archived") {
            0 => &mut current,
            _ => &mut archived,
        };
        if out.len() < MAX_HUD_ELEMS {
            out.push(build_hud_elem(host, id, &state));
        }
    }
    (archived, current)
}

/// `HudElem_UpdateClient`'s walk and filter in all three games (1.1 0x4be8c, CoD2 0x8104882,
/// cod4-hud.md 5), from slot 0. CoD2 and CoD4 also pass over a free element (`skip_free`).
pub(crate) fn hud_visible(
    host: &GameHost,
    slot: usize,
    team: i32,
    skip_free: bool,
) -> impl Iterator<Item = (EntId, &GEntity, HudState)> {
    host.ents.iter_hud_elems().filter_map(move |(id, e)| {
        let state = e.hud?;
        let shown = !(skip_free && state.elem_type == 0) && state.shown_to(slot, team);
        shown.then_some((id, e, state))
    })
}

/// One record as block 5 carries it: the script-visible fields out of the
/// element's engine slots, the rest out of its [`HudState`].
fn build_hud_elem(host: &GameHost, id: EntId, state: &HudState) -> HudElem {
    use vcod_common::net::msg::hud_field as f;
    let mut e = HudElem::default();
    e.set(f::TYPE, state.elem_type);
    e.set(f::TEXT, state.text);
    e.set(f::TIME, state.time);
    e.set(f::DURATION, state.duration);
    // UO's two texture coordinates; a protocol without them must see 0 there,
    // or the delta's last-changed index points past its fields.
    if host.defs.proto.hud.fields > f::TCOORD {
        e.set_f32(f::SCOORD, state.scoord);
        e.set_f32(f::TCOORD, state.tcoord);
    }
    e.set(f::SHADER, state.shader);
    e.set(f::WIDTH, state.width);
    e.set(f::HEIGHT, state.height);
    e.set_f32(f::VALUE, state.value);
    for (field, name) in [
        (f::X, "x"),
        (f::Y, "y"),
        (f::FONT, "font"),
        (f::ALIGN_X, "alignx"),
        (f::ALIGN_Y, "aligny"),
        (f::COLOR, "color"),
        (f::LABEL, "label"),
    ] {
        e.set(field, hud_field_i32(host, id, name));
    }
    for (field, name) in [(f::FONT_SCALE, "fontscale"), (f::SORT, "sort")] {
        e.set_f32(field, hud_field_f32(host, id, name));
    }
    e.set(f::FROM_COLOR, state.from_color);
    e.set(f::FADE_START_TIME, state.fade_start);
    e.set(f::FADE_TIME, state.fade_ms);
    e.set(f::SCALE_START_TIME, state.scale_start);
    e.set(f::SCALE_TIME, state.scale_ms);
    e.set(f::FROM_WIDTH, state.from_width);
    e.set(f::FROM_HEIGHT, state.from_height);
    e.set(f::MOVE_START_TIME, state.move_start);
    e.set(f::MOVE_TIME, state.move_ms);
    e.set(f::FROM_X, state.from_x);
    e.set(f::FROM_Y, state.from_y);
    e
}

/// One HUD engine slot as the integer the wire wants. The enum fields are stored as retail's index
/// but read back as a name, so this takes the slot rather than going through `get_field`.
pub(crate) fn hud_field_i32(host: &GameHost, id: EntId, name: &str) -> i32 {
    hud_slot_value(host, id, name)
        .and_then(Value::as_i32)
        .unwrap_or(0)
}

fn hud_field_f32(host: &GameHost, id: EntId, name: &str) -> f32 {
    hud_slot_value(host, id, name)
        .and_then(Value::as_f32)
        .unwrap_or(0.0)
}

/// A slot through the game's own hudelem table (CoD4's packs `color` at
/// a slot of its own).
fn hud_slot_value(host: &GameHost, id: EntId, name: &str) -> Option<Value> {
    let crate::game::fields::Route::Engine { slot, .. } = (host.profile.route_hud)(name) else {
        return None;
    };
    host.ents.get(id).map(|e| e.engine[slot])
}

/// Builds one `EntityState` per linked object, keyed by entity number.
pub fn packet_entities(
    host: &mut GameHost,
    cx: &mut Cx,
    p: &Cod1Wire,
) -> BTreeMap<u32, EntityState> {
    linked_entities(host, cx, p, false, |_| true)
}

/// The [`packet_entities`] with an inline model of their own.
pub fn brush_packet_entities(
    host: &mut GameHost,
    cx: &mut Cx,
    p: &Cod1Wire,
) -> BTreeMap<u32, EntityState> {
    linked_entities(host, cx, p, false, |e| e.brush_model.is_some())
}

/// What `SV_CreateBaseline` writes: [`packet_entities`] plus the linked `SVF_NOCLIENT` entities no
/// snapshot carries. The pass tests `r.linked` alone (map-cycle doc 3 step 21).
pub fn baseline_entities(
    host: &mut GameHost,
    cx: &mut Cx,
    p: &Cod1Wire,
) -> BTreeMap<u32, EntityState> {
    linked_entities(host, cx, p, true, |_| true)
}

fn linked_entities(
    host: &mut GameHost,
    cx: &mut Cx,
    p: &Cod1Wire,
    noclient: bool,
    keep: impl Fn(&GEntity) -> bool,
) -> BTreeMap<u32, EntityState> {
    let ids: Vec<EntId> = (host.ents.iter_inuse())
        .filter(|(_, e)| keep(e))
        .map(|(id, _)| id)
        .collect();
    let mut out = BTreeMap::new();
    for id in ids {
        if let Some(e) = build(host, cx, p, id, noclient) {
            out.insert(id.0, e);
        }
    }
    out
}

/// The one entity, or `None` when nothing links it, or when it is
/// `SVF_NOCLIENT` and `noclient` is off.
fn build(
    host: &mut GameHost,
    cx: &mut Cx,
    p: &Cod1Wire,
    id: EntId,
    noclient: bool,
) -> Option<EntityState> {
    if host.ents.get(id).is_some_and(|e| e.unlinked) {
        return None;
    }
    // A vehicle's sound blends carry no classname (`G_SpawnSoundBlend`'s
    // scr_const is never set).
    let classname = match field_string(host, cx, id, "classname") {
        Some(c) => c,
        None if crate::game::vehicle::sound_blend(host, id).is_some() => String::new(),
        None => return None,
    };
    let kind = kind_of(host, cx, id, &classname)?;
    // `playSound` clears `SVF_NOCLIENT` (0x5d95d). CoD2's builder takes a set `r.broadcastTime`
    // ahead of that test, so a looping `script_origin` goes out (0x8098b98; cod2-protocol.md 15.7).
    let sends = host.profile.broadcast_time_sends;
    let broadcast = host
        .ents
        .get(id)
        .is_some_and(|e| e.broadcast || sends && e.broadcast_time != 0);
    if !noclient && !broadcast && matches!(kind, Kind::Trigger(_) | Kind::ScriptOrigin) {
        return None;
    }

    let n = host.profile.entities;
    let mut e = EntityState::null(p);
    e.number = id.0;
    let seti = |e: &mut EntityState, f: EsField, v: i32| e.set(p, f, v);
    let setf = |e: &mut EntityState, f: EsField, v: f32| e.set_f32(p, f, v);

    // The client extrapolates off these between the two updates a move produces (movers doc 9).
    match host.movers.wire(id, host.level_time_ms) {
        Some((mut pos, mut apos)) => {
            // A verb writes its own group, the other stays as script set it (movers doc 9.1).
            let (at, turned) = host
                .movers
                .pose_at(id, host.level_time_ms)
                .unwrap_or_default();
            if at.is_none() {
                pos.base = field_vec(host, cx, id, "origin").unwrap_or([0.0; 3]).into();
            }
            if turned.is_none() {
                let angles = host
                    .ents
                    .get(id)
                    .and_then(|e| e.apos_base)
                    .or_else(|| field_vec(host, cx, id, "angles"))
                    .unwrap_or([0.0; 3]);
                apos.base = glam::Vec3::from_array(angles);
            }
            for (words, tr) in [(Trajectory::POS, pos), (Trajectory::APOS, apos)] {
                let tr_type = (n.tr_type)(tr.tr_type);
                Trajectory { tr_type, ..tr }.write(&mut e, p, words);
            }
        }
        None => {
            let origin = field_vec(host, cx, id, "origin").unwrap_or([0.0; 3]);
            let angles = host
                .ents
                .get(id)
                .and_then(|e| e.apos_base)
                .or_else(|| field_vec(host, cx, id, "angles"))
                .unwrap_or([0.0; 3]);
            // `G_GeneralLink` (0x68568; movers doc 15) sends both groups at the pose of each frame.
            if host.links.contains(id) {
                seti(&mut e, EsField::PosTrType, (n.tr_type)(TR_INTERPOLATE));
                seti(&mut e, EsField::AposTrType, (n.tr_type)(TR_INTERPOLATE));
            }
            for (axis, v) in origin.iter().enumerate() {
                setf(&mut e, EsField::POS_TR_BASE[axis], *v);
            }
            for (axis, v) in angles.iter().enumerate() {
                setf(&mut e, EsField::APOS_TR_BASE[axis], *v);
            }
        }
    }

    // The entity's own event ring, which `playSound` writes on a receiver
    // that is not a client (sound doc, section 9).
    if let Some(mut ring) = host.ents.get(id).map(|e| e.events) {
        for k in 0..4 {
            if ring.events[k] != 0 {
                match (n.event)(ring.events[k]) {
                    Some(ev) => ring.events[k] = ev,
                    None => (ring.events[k], ring.parms[k]) = (0, 0),
                }
            }
        }
        ring.write_entity(p, &mut e);
    }

    // State, not an event: it rides every snapshot until `stopLoopSound` clears it (sound doc 9).
    if let Some(idx) = host.ents.get(id).map(|e| e.loop_sound) {
        seti(&mut e, EsField::LoopSound, idx);
    }
    if let Some(light) = host.ents.get(id).map(|e| e.constant_light) {
        seti(&mut e, EsField::ConstantLight, light);
    }

    // An item overwrites it with its own below.
    if let Some(g) = host.ents.get(id).map(|e| e.ground) {
        seti(&mut e, EsField::GroundEntityNum, g);
    }
    let passable = host.ents.get(id).is_some_and(|e| !e.solid);
    let nonsolid = if passable { n.ef_nonsolid } else { 0 };
    match kind {
        Kind::Item(item) => {
            seti(&mut e, EsField::EType, n.et_item);
            seti(&mut e, EsField::Index, i32::from(item.index));
            let nodraw = if item.nodraw { n.ef_nodraw } else { 0 };
            seti(&mut e, EsField::EFlags, n.item_eflags | nodraw);
            seti(&mut e, EsField::GroundEntityNum, item.ground);
            seti(
                &mut e,
                EsField::ClientNum,
                item.owner.map_or(ITEM_CLIENTNUM, i32::from),
            );
            // In the air the item's own trajectories, which `G_RunItem` and
            // the spin run (docs/research/cod11-items.md 8, 14).
            for (words, tr) in [(Trajectory::POS, item.pos), (Trajectory::APOS, item.apos)] {
                if let Some(tr) = tr {
                    let tr_type = (n.tr_type)(tr.tr_type);
                    Trajectory { tr_type, ..tr }.write(&mut e, p, words);
                }
            }
        }
        Kind::ScriptMover(model) => {
            seti(&mut e, EsField::EType, n.et_scriptmover);
            seti(&mut e, EsField::Index, model);
            seti(&mut e, EsField::EFlags, eflags_script(host, id));
            // `SV_LinkEntity` packs the box of whatever holds SOLID or BODY (UO 0x8099dee).
            let link = host.ents.get(id).and_then(|e| e.link);
            if host.profile.game == Game::Cod1
                && let Some(l) = link.filter(|l| l.contents as u32 & (CONTENTS_BODY | 1) != 0)
            {
                let solid = Body::pack_solid(l.mins.into(), l.maxs.into());
                seti(&mut e, EsField::Solid, solid);
            }
        }
        Kind::Mover(model) => {
            seti(&mut e, EsField::EType, n.et_mover);
            seti(&mut e, EsField::Index, model);
            seti(&mut e, EsField::Solid, SOLID_BMODEL);
            seti(&mut e, EsField::EFlags, eflags_script(host, id) | nonsolid);
        }
        Kind::BrushModel(model) => {
            seti(&mut e, EsField::EType, n.et_scriptmover);
            seti(&mut e, EsField::Index, model);
            seti(&mut e, EsField::Solid, SOLID_BMODEL);
            seti(&mut e, EsField::EFlags, eflags_script(host, id) | nonsolid);
        }
        // `SP_script_origin` (0x61055) links with contents 0, so it has no clusters and rides no
        // snapshot until a `playSound` makes it broadcast.
        Kind::ScriptOrigin => seti(&mut e, EsField::EType, n.et_scriptmover),
        // `SP_light` sets no `eFlags` (0x80b88da); the level writes its
        // type, light and seed.
        Kind::PrimaryLight => seti(&mut e, EsField::EFlags, eflags_script(host, id)),
        // `InitTrigger` (0x65784) sets `eFlags` 2, but not on a `trigger_use` (0x5742c; map-cycle
        // doc 3.3).
        Kind::Trigger(t) => {
            if let Some(model) = t.shape.model {
                seti(&mut e, EsField::Index, model as i32);
                seti(&mut e, EsField::Solid, SOLID_BMODEL);
            }
            if host.profile.trigger_wire != TriggerWire::Cod1 {
                // CoD2's `InitTrigger` (0x811c504) ORs in `eFlags` 1; `trigger_radius` and
                // `SP_trigger_use` (0x810fe50) never call it (cod2-protocol.md 15.6).
                if t.kind == crate::game::trigger::TriggerKind::Use {
                    seti(&mut e, EsField::Scale, t.hint_string & 0xff);
                } else if t.round.is_none() && t.kind != crate::game::trigger::TriggerKind::LookAt {
                    let flags = if host.profile.trigger_wire == TriggerWire::Cod4 {
                        COD4_EF_TRIGGER
                    } else {
                        COD2_EF_TRIGGER
                    };
                    seti(&mut e, EsField::EFlags, flags);
                }
            } else if t.kind == crate::game::trigger::TriggerKind::Use {
                // `ent+0xd8` sits inside the entity state.
                seti(&mut e, EsField::Scale, t.hint_string & 0xff);
            } else {
                seti(&mut e, EsField::EFlags, EF_TRIGGER);
            }
        }
        // `playLoopedFx` (game.mp 0x5b536..0x5b585).
        Kind::Fx(fx) => {
            seti(&mut e, EsField::EType, n.et_fx);
            seti(&mut e, EsField::Scale, fx.id);
            for (axis, v) in fx.forward.iter().enumerate() {
                setf(&mut e, EsField::ORIGIN2[axis], *v);
            }
            setf(&mut e, EsField::Angles2_0, fx.cull);
            setf(&mut e, EsField::Angles2_1, fx.period_ms as f32);
            seti(&mut e, EsField::EventParm, fx.up);
        }
        Kind::SoundBlend(vehicle, (a, b, blend)) => {
            seti(&mut e, EsField::EType, ET_RAW | ET_SOUND_BLEND_V22);
            seti(&mut e, EsField::EventParm, a);
            seti(&mut e, EsField::Scale, b);
            setf(&mut e, EsField::Angles2_1, blend);
            seti(&mut e, EsField::OtherEntityNum, vehicle as i32);
        }
        Kind::Vehicle(model) => {
            crate::game::vehicle::write_wire(host, id, model, &mut |name, v| seti(&mut e, name, v))
        }
        Kind::Turret(model, weapon) => {
            seti(&mut e, EsField::EType, n.et_turret);
            seti(&mut e, EsField::Index, model);
            // The turret's own weapon, from its `weaponinfo` key: both gate
            // maps place `mg42_bipod_stand_mp`, configstring 7's 16.
            seti(&mut e, EsField::Weapon, weapon);
            // Read off the captures, no reason known; a link writes 1, and its `G_EntUnlink` 0 for
            // good (movers doc 16).
            let angle_set = host.turrets.get(&id).is_some_and(|r| r.angle_set);
            if !host.links.contains(id) && !angle_set {
                seti(&mut e, EsField::AposTrType, (n.tr_type)(TURRET_APOS_TRTYPE));
            }
            // A host with no collision world built no record: the barrel then goes out at its
            // zeroed default.
            if let Some(rec) = host.turrets.get(&id) {
                seti(&mut e, EsField::OtherEntityNum, rec.named);
                setf(&mut e, EsField::Angles2_0, rec.angles2[0]);
                setf(&mut e, EsField::Angles2_1, rec.angles2[1]);
                if let Some(arcs) = rec.wire_arcs(host.defs.proto) {
                    let [x, y, z] = EsField::ORIGIN2;
                    for (f, v) in [EsField::Leanf, x, y, z].into_iter().zip(arcs) {
                        setf(&mut e, f, v);
                    }
                }
                let mut eflags = 0;
                if rec.teleport_bit {
                    eflags |= n.ef_teleport;
                }
                if rec.firing {
                    eflags |= n.ef_firing;
                }
                seti(&mut e, EsField::EFlags, eflags);
                if rec.overheat_mark {
                    seti(&mut e, EsField::AnimMovetype, 1);
                }
            }
        }
    }
    let hint = host.ents.get(id).map_or(0, |g| g.cursor_hint);
    if hint != 0 {
        seti(&mut e, EsField::DmgFlags, hint);
    }
    Some(e)
}

/// What one classname puts on the wire, if anything.
enum Kind {
    Item(crate::game::item::ItemState),
    ScriptMover(i32),
    BrushModel(i32),
    /// A `func_bobbing`, `func_pendulum` or `func_static`, by its inline
    /// model number, 0 for a script-spawned one (docs/research/cod11-movers.md
    /// 18 and 20).
    Mover(i32),
    /// A United Offensive vehicle or a `freeVehicle` corpse, by its model
    /// configstring index.
    Vehicle(i32),
    /// One of its sound-blend entities (`SP_sound_blend` 0x5a5e7,
    /// `G_SetSoundBlend` 0x5a6a9): the vehicle and the two aliases with
    /// their crossfade.
    SoundBlend(u32, (i32, i32, f32)),
    /// A mounted MG: its model configstring index and its weapon index.
    Turret(i32, i32),
    /// A `script_origin`, linked but sent only once it is broadcast.
    ScriptOrigin,
    /// A CoD4 `light` with a `pl#` key, an `ET_PRIMARY_LIGHT`.
    PrimaryLight,
    /// A map trigger, linked `SVF_NOCLIENT`.
    Trigger(crate::game::trigger::Trigger),
    /// A `playLoopedFx` effect.
    Fx(crate::game::builtins::fx::LoopedFx),
}

fn kind_of(host: &mut GameHost, cx: &mut Cx, id: EntId, classname: &str) -> Option<Kind> {
    if let Some(fx) = host.looped_fx.get(&id) {
        return Some(Kind::Fx(*fx));
    }
    if let Some(item) = host.ents.get(id).and_then(|e| e.item) {
        if item.taken {
            return None;
        }
        return Some(Kind::Item(item));
    }
    if host.vehicles.live.contains_key(&id) || host.vehicles.corpses.contains_key(&id) {
        return Some(Kind::Vehicle(model_index(host, cx, id).unwrap_or(0)));
    }
    if let Some((veh, state)) = crate::game::vehicle::sound_blend(host, id) {
        return Some(Kind::SoundBlend(veh.0, state));
    }
    if classname == "misc_mg42" || classname == "misc_turret" {
        // A `spawnTurret` gun has no key; its record names the weapon.
        let weapon = field_string(host, cx, id, "weaponinfo")
            .or_else(|| host.turrets.get(&id).map(|r| r.weapon.clone()))
            .and_then(|w| match host.profile.weapons {
                // The index `G_SpawnTurret` registered.
                WeaponNumbering::Registered => host
                    .as_cod2()?
                    .weapons
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(&w))
                    .map(|i| i + 1),
                WeaponNumbering::Fixed => host.defs.weapon_index(&w),
            })
            .unwrap_or(0) as i32;
        return Some(Kind::Turret(model_index(host, cx, id)?, weapon));
    }
    // One with no model goes out too, `index` 0 (sound doc, section 9).
    if classname == "script_model" {
        return Some(Kind::ScriptMover(model_index(host, cx, id).unwrap_or(0)));
    }
    if classname == "script_brushmodel" {
        return brush_model(host, id).map(Kind::BrushModel);
    }
    if crate::game::mover::is_init_mover(host, id) {
        let e = host.ents.get(id)?;
        if e.think == Some(crate::game::entity::ThinkFn::Free) {
            return None;
        }
        // A `func_rotating` slave's own `G_RunMover` turn unlinked it after its master's push
        // linked it (movers doc 26.4).
        if crate::game::mover::door::is_door(host, id) && host.area.last_link(id.0).is_none() {
            return None;
        }
        return Some(Kind::Mover(e.brush_model.unwrap_or(0) as i32));
    }
    if classname == "script_origin" {
        return Some(Kind::ScriptOrigin);
    }
    // CoD4's kept `light` (`game::cod4::light`), which the level types.
    if host
        .as_cod4()
        .is_some_and(|c| c.light_ents.contains_key(&id))
    {
        return Some(Kind::PrimaryLight);
    }
    if let Some(t) = host.triggers.get(id).copied() {
        let freeing = host
            .ents
            .get(id)
            .is_some_and(|e| e.think == Some(crate::game::entity::ThinkFn::Free));
        return (!freeing).then_some(Kind::Trigger(t));
    }
    None
}

/// The `eFlags` a script's methods set.
fn eflags_script(host: &GameHost, id: EntId) -> i32 {
    let e = host.ents.get(id);
    let hidden = e.is_some_and(|e| e.hidden());
    let aim_assist = e.is_some_and(|e| e.aim_assist);
    (if hidden {
        host.profile.entities.ef_nodraw
    } else {
        0
    }) | (if aim_assist { EF_AIM_ASSIST } else { 0 })
}

/// The `N` of a brush model's `*N`, sent as its `index` (movers doc 14); 0 for a script-spawned one
/// (movers doc 20). `None` once `delete()` has unlinked it, a tenth of a second before the free.
fn brush_model(host: &GameHost, id: EntId) -> Option<i32> {
    let e = host.ents.get(id)?;
    if e.think == Some(crate::game::entity::ThinkFn::Free) {
        return None;
    }
    match e.brush_model {
        Some(n) if n > 0 => Some(n as i32),
        _ => e.link.is_some().then_some(0),
    }
}

/// The entity's `.model` as a model configstring index, 1-based the way the
/// range's own indexer numbers it.
fn model_index(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Option<i32> {
    let name = field_string(host, cx, id, "model")?;
    match crate::configstrings::model_index(&host.configstrings, host.allocators.layout(), &name) {
        0 => None,
        i => Some(i),
    }
}

fn field_string(host: &mut GameHost, cx: &mut Cx, id: EntId, name: &str) -> Option<String> {
    let atom = cx.intern_folded(name);
    match host.get_field(cx, id, atom) {
        Value::String(s) => Some(cx.resolve(s).to_string()),
        _ => None,
    }
}

fn field_vec(host: &mut GameHost, cx: &mut Cx, id: EntId, name: &str) -> Option<[f32; 3]> {
    let atom = cx.intern_folded(name);
    match host.get_field(cx, id, atom) {
        Value::Vector(v) => Some(v),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::testing::fixture;

    /// Eleven distinct values catch a copy-pasted index (object model doc 23.4).
    #[test]
    fn build_hud_elem_writes_every_tween_field_at_its_own_index() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            use crate::game::builtins::hud::new_hud_elem;
            let Value::Entity(id) = new_hud_elem(&mut host, cx, None, &[]).unwrap() else {
                panic!("newHudElem returns an object");
            };
            let state = HudState {
                from_color: 1,
                fade_start: 2,
                fade_ms: 3,
                scale_start: 4,
                scale_ms: 5,
                from_width: 6,
                from_height: 7,
                move_start: 8,
                move_ms: 9,
                from_x: 10,
                from_y: 11,
                ..host.ents.get(id).unwrap().hud.unwrap()
            };
            let e = build_hud_elem(&host, id, &state);
            use vcod_common::net::msg::hud_field as f;
            assert_eq!(e.get(f::FROM_COLOR), 1);
            assert_eq!(e.get(f::FADE_START_TIME), 2);
            assert_eq!(e.get(f::FADE_TIME), 3);
            assert_eq!(e.get(f::SCALE_START_TIME), 4);
            assert_eq!(e.get(f::SCALE_TIME), 5);
            assert_eq!(e.get(f::FROM_WIDTH), 6);
            assert_eq!(e.get(f::FROM_HEIGHT), 7);
            assert_eq!(e.get(f::MOVE_START_TIME), 8);
            assert_eq!(e.get(f::MOVE_TIME), 9);
            assert_eq!(e.get(f::FROM_X), 10);
            assert_eq!(e.get(f::FROM_Y), 11);
        });
    }

    /// The `eFlags` bits from 0x100 one place down, the events renumbered, an
    /// event entity's `eType` from `ET_EVENTS` 16 (coduo-diff.md 8, 11).
    #[test]
    fn protocol_22_writes_uos_event_and_flag_numbers() {
        use vcod_common::net::event_ids::{EV_FIRE_WEAPON, EV_OBITUARY};
        use vcod_common::net::flags::EF_FIRING;
        use vcod_common::net::msg;
        use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V22};
        let p = &PROTOCOL_V22;
        let mut es = msg::EntityState::null(p);
        let set = |es: &mut msg::EntityState, name: &str, v: i32| {
            let i = msg::EntityState::field_index(p, name).unwrap();
            es.fields[i] = v;
        };
        set(&mut es, "eFlags", EF_FIRING | 0x20);
        set(&mut es, "events[1]", EV_FIRE_WEAPON);
        set(
            &mut es,
            "eType",
            vcod_common::net::events::ET_EVENTS + EV_OBITUARY,
        );
        entity_to_protocol(p, &mut es);
        assert_eq!(es.field_i32(p, "eFlags"), 0x200 | 0x20);
        assert_eq!(es.field_i32(p, "events[1]"), 163);
        assert_eq!(es.field_i32(p, "eType"), 16 + 209);
        // 1.1 is left alone.
        let mut es = msg::EntityState::null(&PROTOCOL_V1);
        let i = msg::EntityState::field_index(&PROTOCOL_V1, "eFlags").unwrap();
        es.fields[i] = EF_FIRING;
        entity_to_protocol(&PROTOCOL_V1, &mut es);
        assert_eq!(es.fields[i], EF_FIRING);
    }
}
