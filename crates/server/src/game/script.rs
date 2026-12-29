//! The server's script runtime: owns the VM, resolves scripts out of the
//! paks, and steps threads once per server frame.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use vcod_common::asset_source::{AssetSource, RawFile};

use crate::game::builtins::set::BuiltinSet;
use crate::game::hitrig::{Assembly, model_name};
use crate::game::host::{ClientEvent, GameHost};
use crate::game::item::Activate;
use crate::game::profile::{HostProfile, WeaponNumbering};
use crate::game::spawn::spawn_entities_from_string;
use crate::game::turret::{TurretOp, TurretShot};
use vcod_common::mapworld::MapWorld;
use vcod_common::pk3::Pk3Fs;
use vcod_gsc::{EntId, Loader, ScriptSource, Target, Value, Vm};

mod clients;
mod damage;
pub(crate) use damage::PlayerDamage;
mod frame;
mod load;
mod movers;
mod objectives;
mod testing;
mod touch;
mod turret;
pub use frame::{EntityPass, PassStop};
pub(crate) use load::PakScripts;
pub use load::{Carry, CompiledScripts, GametypeScripts, LevelMap};
pub use objectives::{
    BasBase, Bounds, CtfFlag, DomFlag, HqRadio, ReObjective, ReObjectives, SdObjectives, Sides,
    UoObjectives,
};
pub(crate) use objectives::{live, team_of, truthy};

/// Every gametype script includes this file, and it is where the engine's
/// entry points into script live, `CodeCallback_StartGameType` among them.
pub(crate) const CALLBACK_SETUP: &str = "maps/mp/gametypes/_callbacksetup";

/// Notified as the client enters the world; the connect callback waits on it. A misspelt notify
/// hangs the thread silently, so a test holds the literal.
pub(crate) const BEGIN_NOTIFY: &str = "begin";

/// Notified with the menu and the answer. Same silent failure, same test.
const MENURESPONSE_NOTIFY: &str = "menuresponse";

/// The menu a `menuresponse` names: a slot of `CsRange::Menu`, read back at
/// the notify, or text `Cmd_MenuResponse_f` passes as it is.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuRef {
    Index(usize),
    Name(String),
}

/// A script value as text, through the `%g` rendering string concatenation uses; one with no
/// rendering (`undefined`, an array, an entity) comes back debug-rendered.
fn render(cx: &vcod_gsc::Cx, v: Value) -> String {
    cx.format_number(v).unwrap_or_else(|| format!("{v:?}"))
}

/// What a client entity wears, by name: `.model` and the attachments with
/// their ignoreCollision bits. `None` without a model.
pub(crate) fn wear(host: &mut GameHost, cx: &mut vcod_gsc::Cx, ent: EntId) -> Option<Assembly> {
    use vcod_gsc::Host;
    let atom = cx.intern_folded("model");
    let v = host.get_field(cx, ent, atom);
    let body = model_name(&render(cx, v)).to_string();
    if body.is_empty() {
        return None;
    }
    let e = host.ents.get(ent)?;
    let attachments = e
        .attachments
        .iter()
        .map(|(m, t)| {
            let tag = cx.resolve(*t).to_string();
            (
                model_name(cx.resolve(*m)).to_string(),
                (!tag.is_empty()).then_some(tag),
            )
        })
        .collect();
    Some(Assembly {
        body,
        attachments,
        ignore_collision: e.attach_ignore_collision,
    })
}

/// Whether `ent` wears `a` ([`wear`]), read in place.
fn wears(host: &mut GameHost, cx: &mut vcod_gsc::Cx, ent: EntId, a: &Assembly) -> bool {
    use vcod_gsc::Host;
    let atom = cx.intern_folded("model");
    let Value::String(body) = host.get_field(cx, ent, atom) else {
        return false;
    };
    let same = |(m, t): &(vcod_gsc::Atom, vcod_gsc::Atom),
                (model, tag): &(String, Option<String>)| {
        model_name(cx.resolve(*m)) == model && cx.resolve(*t) == tag.as_deref().unwrap_or("")
    };
    host.ents.get(ent).is_some_and(|e| {
        e.attach_ignore_collision == a.ignore_collision
            && model_name(cx.resolve(body)) == a.body
            && e.attachments.len() == a.attachments.len()
            && e.attachments
                .iter()
                .zip(&a.attachments)
                .all(|(e, a)| same(e, a))
    })
}

/// `clientState.team`'s four values (`net::flags`).
pub use vcod_common::net::flags::{TEAM_ALLIES, TEAM_AXIS, TEAM_NONE, TEAM_SPECTATOR, Team};

/// The highest `ps.pm_type` `G_TouchTriggers` runs its pass for
/// (docs/research/cod11-gsc-object-model.md 8.2).
const TOUCH_MAX_PM_TYPE: i32 = 1;
/// What `G_MoverPush`'s crush arm hands `G_Damage` (game.mp 0x55617).
const CRUSH_DAMAGE: i32 = 99999;

/// `serverCursorHint` for a usable turret, slot 6 of `hintStrings`
/// (`docs/research/cod11-turrets.md` 4.3).
const HINT_MG42: i32 = 6;
/// `hintActivate`, the cursor hint a usable vehicle shows (coduo-vehicles.md 1).
const HINT_ACTIVATE: i32 = 2;
/// United Offensive's `HINT_LMG`, a mount ahead of a held LMG
/// (coduo-movement.md 11).
pub const HINT_LMG: i32 = 7;
/// How far ahead of the feet the LMG arm probes (game.mp.uo 0xa1098).
const LMG_PROBE_AHEAD: f32 = 15.0;

/// What [`ScriptRuntime::cursor_hints`] wrote: `serverCursorHint`,
/// `serverCursorHintVal` and `serverCursorHintString` (`None` leaves the
/// string as it was, `Some(-1)` is none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorHint {
    pub hint: i32,
    pub val: i32,
    pub string: Option<i32>,
}

/// The held weapon when it is a United Offensive LMG, for the hint pass's
/// mount probe.
#[derive(Clone, Copy)]
pub struct LmgHint<'a> {
    /// `r.currentOrigin`, the feet.
    pub origin: [f32; 3],
    pub yaw_deg: f32,
    /// `pm_flags` 0x20: the bipod is down.
    pub sighted: bool,
    /// The weapon file's `useHintString`, empty on every stock LMG.
    pub hint_string: Option<&'a str>,
    /// [`crate::game::trigger::mount_boxes`].
    pub boxes: &'a [vcod_common::movetrace::ContentsBox],
}
use vcod_common::net::event_ids::EV_FIRE_WEAPON_MG42;
/// UO's fire-event bit for a turret round the server traced into no player.
const TURRET_ROUND_UNTRACED: i32 = 0x80;
pub(crate) use vcod_common::net::event_ids::EV_SOUND_ALIAS;

/// One map's scripts, the `Vm` they run in and the host they act on, which outlives the load: a
/// thread can spawn an entity in one frame and read it in the next. A map change builds a new one:
/// `Vm::install` refuses a file a second time.
pub struct ScriptRuntime {
    vm: Vm,
    pub(crate) host: GameHost,
    entry: String,
    gametype_entry: String,
    /// `None` in a test runtime that mounts no map.
    map: Option<Arc<LevelMap>>,
    scripts: Option<Rc<CompiledScripts>>,
    /// How far the script clock runs behind `level.time`: CoD2's VM steps one 50 ms tick a frame
    /// whatever its length (`Scr_IncTime` 0x80855e2; cod2-protocol.md 15.8). 0 on CoD1.
    pub(crate) script_lag_ms: i32,
    /// `developer` at the load, as `Scr_Init` took it: whether
    /// `scriptUsage` prints source lines or offsets.
    developer: bool,
    /// Per client address (`Err`: the slot of a client with none), the bytes of new script strings
    /// he added this level, and whether his refusal was logged ([`Self::charge_client_strings`]).
    client_strings: HashMap<Result<std::net::IpAddr, usize>, (usize, bool)>,
}

/// Bytes of new script strings one address's answers and votes may add in a level (vcod's own
/// limit). By address, so a reconnect does not bring them back. Stock menus answer with names the
/// scripts already hold, which cost nothing.
pub const CLIENT_STRING_BUDGET: usize = 64 * 1024;

impl ScriptRuntime {
    /// `G_ExplodeMissile`'s tail, after its blast walk
    /// (`GameHost::spawn_concussive`).
    pub fn spawn_concussive(&mut self) {
        let host = &mut self.host;
        self.vm.with_cx(|cx| host.spawn_concussive(cx));
    }

    /// Any live entity's `.origin`, `None` once it has been freed. A freed parent is what releases
    /// a successful planter: `sd.gsc` never unlinks him, the bombzone's `delete()` does (object
    /// model doc 23.2).
    pub fn entity_origin_of(&mut self, id: EntId) -> Option<[f32; 3]> {
        use vcod_gsc::Host;
        self.host.ents.get(id)?;
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            let field = cx.intern_folded("origin");
            match host.get_field(cx, id, field) {
                Value::Vector(v) => Some(v),
                // A live parent whose `origin` reads undefined anchors at the world origin, as
                // `link_to` computed its offset.
                _ => Some([0.0; 3]),
            }
        })
    }

    /// The frame a frame-counted `wait` counts (`Vm::set_frame_ms`).
    pub fn set_frame_ms(&mut self, ms: i32) {
        self.vm.set_frame_ms(ms);
    }

    /// The object table as packet entities: what a snapshot carries before
    /// any per-client culling (`crates/server/src/game/wire.rs`).
    pub fn packet_entities(
        &mut self,
        p: &vcod_common::net::protocol::Cod1Wire,
    ) -> std::collections::BTreeMap<u32, vcod_common::net::msg::EntityState> {
        let host = &mut self.host;
        self.vm
            .with_cx(|cx| crate::game::wire::packet_entities(host, cx, p))
    }

    /// `crate::game::wire::brush_packet_entities`.
    pub fn brush_packet_entities(
        &mut self,
        p: &vcod_common::net::protocol::Cod1Wire,
    ) -> std::collections::BTreeMap<u32, vcod_common::net::msg::EntityState> {
        let host = &mut self.host;
        self.vm
            .with_cx(|cx| crate::game::wire::brush_packet_entities(host, cx, p))
    }

    /// The entities every snapshot carries past the cull: `SVF_BROADCAST`, and on 1.5 and UO those
    /// whose `r.broadcastTime` the clock `now` has not passed (cod15-protocol-diff.md 15).
    pub fn broadcast_entities(&self, now: i32) -> impl Iterator<Item = u32> + '_ {
        self.host
            .ents
            .iter_inuse()
            .filter(move |(_, e)| {
                let t = e.broadcast_time;
                e.broadcast || t < 0 || (t != 0 && t.wrapping_sub(now) >= 0)
            })
            .map(|(id, _)| id.0)
    }

    /// The snapshot builder's clear of a passed `r.broadcastTime`
    /// (coduo_lnxded 0x8096d53, 1.5b 0x8095dc6), which is what
    /// `SV_inSnapshot` reads until then ([`Self::in_snapshot_broadcast`]).
    pub fn expire_broadcast_times(&mut self, now: i32) {
        for e in self.host.ents.iter_inuse_quiet() {
            if e.broadcast_time > 0 && e.broadcast_time.wrapping_sub(now) < 0 {
                e.broadcast_time = 0;
            }
        }
    }

    /// What `SV_inSnapshot` reads as sent past the cull: `SVF_BROADCAST`, or
    /// any `r.broadcastTime` the builder has not cleared.
    pub fn in_snapshot_broadcast(&self, n: u32) -> bool {
        let e = self
            .host
            .ents
            .handle(n)
            .and_then(|id| self.host.ents.get(id));
        e.is_some_and(|e| e.broadcast || e.broadcast_time != 0)
    }

    /// What the baseline pass writes (`crate::game::wire::baseline_entities`).
    pub fn baseline_entities(
        &mut self,
        p: &vcod_common::net::protocol::Cod1Wire,
    ) -> std::collections::BTreeMap<u32, vcod_common::net::msg::EntityState> {
        let host = &mut self.host;
        self.vm
            .with_cx(|cx| crate::game::wire::baseline_entities(host, cx, p))
    }

    /// The HUD elements one client is sent, archived array first
    /// (`crate::game::wire::hud_elems`). `team` is that client's
    /// `clientState.team`, which is what a team element is filtered on.
    pub fn hud_elems(
        &self,
        slot: usize,
        team: i32,
    ) -> (
        Vec<vcod_common::net::msg::HudElem>,
        Vec<vcod_common::net::msg::HudElem>,
    ) {
        crate::game::wire::hud_elems(&self.host, slot, team)
    }

    /// The configstrings the script wrote by the end of `load`. `Server::load_scripts` copies them
    /// into its own table before the first gamestate goes out.
    pub fn configstrings(&self) -> &[String] {
        &self.host.configstrings
    }

    /// `G_TempEntity`: raises one event on a temp entity of its own
    /// (`GameHost::add_temp_entity`).
    pub fn push_temp_entity(&mut self, te: crate::game::temp_entity::TempEntity) {
        let host = &mut self.host;
        self.vm.with_cx(|cx| host.add_temp_entity(cx, te));
    }

    pub fn blast_models(&mut self, victim: EntId) -> Vec<crate::game::combat::PlacedModel> {
        let host = &mut self.host;
        self.vm.with_cx(|cx| host.blast_models(cx, victim))
    }

    pub fn shot_models(&mut self) -> Vec<crate::game::combat::PlacedModel> {
        let host = &mut self.host;
        self.vm.with_cx(|cx| host.shot_models(cx))
    }

    pub fn muzzle_boxes(&mut self, mask: i32) -> Vec<vcod_common::movetrace::ClipBox> {
        let host = &mut self.host;
        self.vm.with_cx(|cx| host.muzzle_boxes(cx, mask))
    }

    pub fn placed_script_models(&mut self) -> Vec<crate::game::combat::PlacedModel> {
        let host = &mut self.host;
        self.vm.with_cx(|cx| host.placed_script_models(cx))
    }

    /// [`GameHost::load_script_models`].
    pub fn load_script_models(&mut self) {
        let host = &mut self.host;
        self.vm.with_cx(|cx| host.load_script_models(cx));
    }

    pub fn blast_entity(&mut self, id: EntId) -> Option<crate::game::combat::EntityVictim> {
        let host = &mut self.host;
        self.vm.with_cx(|cx| host.blast_entity(cx, id))
    }

    /// Every live temp entity and its number, for the snapshot build.
    pub fn temp_entities(
        &self,
    ) -> impl Iterator<Item = (u32, &crate::game::temp_entity::TempEntity)> {
        self.host.temp_entities.iter().map(|t| (t.id.0, &t.te))
    }

    /// Who this frame's entities are kept from: each temp entity's scope and the `r.clientMask`
    /// that `hide` and `showToPlayer` write. A `live` snapshot reads a set `r.broadcastTime` ahead
    /// of the mask, an archived one does not (cod4-gsc.md 9.5).
    pub fn snapshot_scopes(&self, live: bool) -> Vec<(u32, crate::game::temp_entity::Scope)> {
        use crate::game::temp_entity::Scope;
        let ents = self.host.ents.iter_inuse();
        let masked = ents.filter(|(_, e)| e.hidden_from != 0 && !(live && e.broadcast_time != 0));
        (self.temp_entities().map(|(n, te)| (n, te.scope)))
            .chain(masked.map(|(id, e)| (id.0, Scope::Clients(!e.hidden_from))))
            .collect()
    }

    /// `Attack::Throw`: the grenade a release put in the air. `now_ms` is the `level.time` the
    /// throw ran at, a frame behind the one this is called on.
    pub fn fire_grenade(
        &mut self,
        owner: usize,
        weapon: u8,
        model: i32,
        origin: glam::Vec3,
        velocity: glam::Vec3,
        carried: glam::Vec3,
        fuse_left_ms: i32,
        now_ms: i32,
    ) {
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            host.fire_grenade(
                cx,
                model,
                owner,
                weapon,
                origin,
                velocity,
                carried,
                fuse_left_ms,
                now_ms,
            )
        });
    }

    /// `fire_artillery_barrage` (game.mp.uo 0x601fb) for a strike `owner`
    /// called on `at`, at the `level.time` its cmd ran under: the unsent
    /// barrage entity, then the owner's `artillery` notify with the point.
    pub fn fire_artillery_barrage(
        &mut self,
        owner: usize,
        weapon: u8,
        at: glam::Vec3,
        now_ms: i32,
    ) {
        let Some(def) = self.host.weapons.get(weapon as usize).cloned() else {
            return;
        };
        let host = &mut self.host;
        let spawned = self.vm.with_cx(|cx| {
            let id = host.ents.spawn(cx)?;
            if let crate::game::fields::Route::Engine { slot, .. } =
                crate::game::fields::route_entity("classname")
                && let Some(e) = host.ents.get_mut(id)
            {
                e.engine[slot] = Value::String(cx.intern_exact("rocket"));
            }
            if let crate::game::fields::Route::Engine { slot, .. } =
                crate::game::fields::route_entity("origin")
                && let Some(e) = host.ents.get_mut(id)
            {
                e.engine[slot] = Value::Vector(at.to_array());
            }
            Ok::<_, vcod_gsc::ErrorKind>(id)
        });
        let id = match spawned {
            Ok(id) => id,
            Err(e) => {
                log::warn!("the barrage client {owner} called was not spawned: {e:?}");
                return;
            }
        };
        self.host
            .barrages
            .push(crate::game::artillery::Barrage::new(
                id, owner, weapon, at, &def, now_ms,
            ));
        if let Some(player) = self.client_entity(owner) {
            let event = self.vm.with_cx(|cx| cx.intern_exact("artillery"));
            self.vm.notify(
                Target::Entity(player),
                event,
                &[Value::Vector(at.to_array())],
            );
        }
    }

    /// The queue's corpses as the snapshot sends them, each with the event ring of the entity
    /// `cloneplayer` handed to script, which `playSound` appends to (0x67b30). One script
    /// deleted is unlinked at once, 100 ms ahead of its free.
    pub fn body_entities<'a>(
        &'a self,
        p: &'a vcod_common::net::protocol::Cod1Wire,
    ) -> impl Iterator<Item = (u32, vcod_common::net::msg::EntityState)> + 'a {
        self.host.bodies.entities().filter_map(move |(n, mut e)| {
            let ents = &self.host.ents;
            if let Some(g) = ents.handle(n).and_then(|id| ents.get(id)) {
                if g.unlinked {
                    return None;
                }
                g.events.write_entity(p, &mut e);
            }
            Some((n, e))
        })
    }

    /// The cvar table as the script left it, read back every frame: a thread past a `wait` can
    /// still call `setCvar`.
    pub fn cvars(&self) -> &crate::cvars::Cvars {
        &self.host.cvars
    }

    /// The `scriptUsage` console command's report (`crate::game::usage`):
    /// the live threads, then the entities and HUD elements with what
    /// script holds on each (`Vm::objects_usage`).
    pub fn script_usage(&mut self) -> String {
        let threads = self.vm.thread_usage();
        let ents = &self.host.ents;
        // A radiant key is a variable only when the scripts name it
        // (`Scr_FindField`); every name a script sets or reads they do.
        let named = self
            .scripts
            .as_ref()
            .map_or(u32::MAX, |s| s.program.atom_count());
        let named = |a: vcod_gsc::Atom| a.0 < named;
        let objects = |it: &mut dyn Iterator<Item = (vcod_gsc::EntId, vcod_gsc::StructId)>| {
            let all: Vec<_> = it
                .map(|(id, s)| (s, vcod_gsc::Target::Entity(id)))
                .collect();
            (
                all.len(),
                self.vm.objects_usage(all.into_iter(), named) as usize,
            )
        };
        // An entity has an object once script was handed it or a named
        // radiant key was stored on it at the spawn (`Heap::reach`).
        let heap = self.vm.heap();
        let has_object = |id: vcod_gsc::EntId, s: vcod_gsc::StructId| {
            heap.reached(id) || heap.struct_fields(s).iter().any(|(k, _)| named(*k))
        };
        let entity = objects(
            &mut ents
                .iter_inuse()
                .filter(|(id, e)| has_object(*id, e.script))
                .map(|(id, e)| (id, e.script)),
        );
        let hudelem = objects(
            &mut ents
                .iter_hud_elems()
                .filter(|(id, e)| has_object(*id, e.script))
                .map(|(id, e)| (id, e.script)),
        );
        let sources = self.scripts.as_ref().map(|s| &s.sources);
        let source = |file: &str| sources.and_then(|s| s.text(file));
        let positions = match self.developer {
            true => crate::game::usage::Positions::Lines(&source),
            false => crate::game::usage::Positions::Offsets,
        };
        crate::game::usage::script_usage(
            &threads,
            &[
                ("entity", entity.0, entity.1),
                ("hudelem", hudelem.0, hudelem.1),
            ],
            &positions,
        )
    }

    /// Whether a loaded script holds `name` as a string, in any case.
    pub fn names(&self, name: &str) -> bool {
        self.vm.interner().get_folded(name).is_some()
    }

    /// The `stringUsage` console command's report (`crate::game::usage`).
    pub fn string_usage(&self) -> String {
        crate::game::usage::string_usage(&self.vm.string_lengths())
    }

    /// Every builtin the loaded closure calls that its game's tables list and vcod does not answer,
    /// sorted.
    pub fn unimplemented_builtins(&self) -> Vec<String> {
        let calls = self.host.builtins().unimplemented_calls(&self.vm);
        let mut names: Vec<String> = calls.into_iter().map(|c| c.name).collect();
        names.dedup();
        names
    }

    /// Every thread that died since the load, rendered `file::func:line: text`; the last line
    /// counts those past the VM's cap. `Vm::start_thread` has no error channel, so only this shows
    /// an aborted bootstrap thread.
    pub fn aborts(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .vm
            .aborts()
            .iter()
            .map(|e| self.vm.describe(e))
            .collect();
        let dropped = self.vm.abort_count() as usize - out.len();
        if dropped > 0 {
            out.push(format!("... and {dropped} more, past the record cap"));
        }
        out
    }

    /// Every line the script has passed to `logPrint`, in order.
    pub fn script_log(&self) -> &[String] {
        &self.host.script_log
    }
}

#[cfg(test)]
mod tests;
