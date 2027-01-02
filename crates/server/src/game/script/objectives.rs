//! What the bots read of the level's objectives and pickups.

use super::*;
use crate::bots::ObjRole;
use crate::game::builtins::entity::get_ent;
use crate::game::trigger::{aim_trace, entity_abs_bounds, look_dir};
use glam::Vec3;
use vcod_gsc::{ArrayKey, Cx, Host, StructId};

/// `b` unless the script sent the trigger 10000 units down (`triggerOff`, `pickupFlag`), where
/// nobody can touch it.
pub(crate) fn live(b: Bounds) -> Option<Bounds> {
    (b.1[2] > -5000.0).then_some(b)
}

pub(crate) fn truthy(v: Value) -> bool {
    match v {
        Value::Int(i) => i != 0,
        Value::Float(f) => f != 0.0,
        _ => false,
    }
}

fn number(v: Value) -> f32 {
    v.as_f32().unwrap_or(0.0)
}

fn entity(v: Value) -> Option<EntId> {
    match v {
        Value::Entity(e) => Some(e),
        _ => None,
    }
}

/// The side a script value names; the maps' and UO's scripts spell the allies "allied" too.
pub(crate) fn team_of(cx: &Cx, v: Value) -> Option<Team> {
    let Value::String(a) = v else {
        return None;
    };
    match cx.resolve(a) {
        "allied" => Some(Team::Allies),
        s => Team::from_script(s),
    }
}

/// The team that attacks this round and the one that defends, `None` before the script has set
/// `game[..]`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sides {
    pub attackers: Option<Team>,
    pub defenders: Option<Team>,
}

impl Sides {
    /// Off the `game[..]` keys that name them.
    pub(crate) fn read(cx: &mut Cx, attackers: &str, defenders: &str) -> Sides {
        let game = cx.game();
        let mut side = |key: &str| {
            let k = ArrayKey::Str(cx.intern_exact(key));
            team_of(cx, cx.get_index(game, k))
        };
        Sides {
            attackers: side(attackers),
            defenders: side(defenders),
        }
    }

    /// What a player of `clientState.team` `team` does; `None` on neither side.
    pub(crate) fn role(self, team: i32) -> Option<ObjRole> {
        let is = |side: Option<Team>| side.is_some_and(|s| s.wire() == team);
        if is(self.attackers) {
            Some(ObjRole::Attack)
        } else {
            is(self.defenders).then_some(ObjRole::Defend)
        }
    }
}

impl ScriptRuntime {
    /// A number of seconds on `level` (`level.bombtimer`), as ms; `None`
    /// while unset. A read only: `name` is looked up, never interned.
    pub fn level_ms(&self, name: &str) -> Option<i32> {
        let f = self.vm.interner().get_folded(name)?;
        match self.vm.heap().get_field(self.vm.level_id(), f) {
            Value::Int(s) => Some(s.saturating_mul(1000)),
            Value::Float(s) => Some((s * 1000.0).round() as i32),
            _ => None,
        }
    }

    /// Every weapon item that can be picked up, as `(weapon index, origin, empty)`. A drop writes
    /// -1 into each count it found empty (items doc 8); 0 is unset, which the pickup fills. One in
    /// a hazard is left out ([`Self::in_hazard`]).
    pub fn weapon_items(&mut self) -> Vec<(u8, [f32; 3], bool)> {
        let defs = self.host.defs.clone();
        let items: Vec<(EntId, u8, i32)> = self
            .host
            .ents
            .iter_inuse()
            .filter_map(|(id, e)| {
                let item = e.item?;
                let weapon = !item.taken && defs.weapon_name(item.index as usize).is_some();
                weapon.then_some((id, item.index, item.clip))
            })
            .collect();
        let host = &mut self.host;
        let counts: Vec<i32> = self.vm.with_cx(|cx| {
            let count = cx.intern_folded("count");
            items
                .iter()
                .map(|&(id, ..)| match host.get_field(cx, id, count) {
                    Value::Int(n) => n,
                    _ => 0,
                })
                .collect()
        });
        let mut lying: Vec<_> = (items.into_iter())
            .zip(counts)
            .filter_map(|((id, w, clip), count)| {
                Some((w, self.entity_origin_of(id)?, clip < 0 && count < 0))
            })
            .collect();
        lying.retain(|i: &(u8, [f32; 3], bool)| !self.in_hazard(i.1));
        lying
    }

    /// Every health item lying in the world to be picked up (`item_health*`,
    /// a death's `dropHealth`), not taken: where a hurt bot heals
    /// (`bots/retreat.rs`). None in a hazard ([`Self::in_hazard`]).
    pub fn health_items(&mut self) -> Vec<[f32; 3]> {
        let defs = self.host.defs.clone();
        let health: Vec<usize> = defs
            .static_items()
            .filter(|(_, n, _)| n.starts_with("item_health"))
            .map(|(i, ..)| i)
            .collect();
        let ids: Vec<EntId> = self
            .host
            .ents
            .iter_inuse()
            .filter_map(|(id, e)| {
                let item = e.item?;
                (!item.taken && health.contains(&(item.index as usize))).then_some(id)
            })
            .collect();
        let mut at: Vec<[f32; 3]> = (ids.into_iter())
            .filter_map(|id| self.entity_origin_of(id))
            .collect();
        at.retain(|&p| !self.in_hazard(p));
        at
    }

    /// Whether a body at `p` stands in a brush that kills: no bot goes for
    /// what lies there. Hurt bots went after the packs the drowned left on
    /// mp_sicily's sea bed.
    fn in_hazard(&self, p: [f32; 3]) -> bool {
        (self.host.world.as_ref()).is_some_and(|w| crate::nav::hazard(&w.hazards, p.into()))
    }

    /// The stock `re.gsc` objectives as they stand this frame, off each entity of
    /// `level.retrieval_objective` and the compass record its `objnum` names. `clients` bounds the
    /// carrier search.
    pub fn re_objectives(&mut self, clients: usize) -> ReObjectives {
        let level = self.vm.level_id();
        let client_ents = self.client_entities(clients);
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            let sides = Sides::read(cx, "re_attackers", "re_defenders");
            let [list, trigger, goal, objnum, origin, startorigin] = [
                "retrieval_objective",
                "trigger",
                "goal",
                "objnum",
                "origin",
                "startorigin",
            ]
            .map(|f| cx.intern_folded(f));
            let Value::Array(list) = cx.get_field(level, list) else {
                return ReObjectives {
                    sides,
                    objectives: Vec::new(),
                };
            };
            let mut objectives = Vec::new();
            for i in 0..cx.array_len(list) {
                let Value::Entity(obj) = cx.get_index(list, ArrayKey::Int(i as i32)) else {
                    continue;
                };
                if host.ents.get(obj).is_none() {
                    continue;
                }
                let (Value::Entity(t), Value::Entity(g)) = (
                    host.get_field(cx, obj, trigger),
                    host.get_field(cx, obj, goal),
                ) else {
                    continue;
                };
                let pickup = live(entity_abs_bounds(host, cx, t));
                // Lying away from where the round put it: dropped, and
                // `objective_timeout` sends it back (`re.gsc` 2422-2432).
                let start = match host.get_field(cx, t, startorigin) {
                    Value::Vector(v) => Some(v),
                    _ => None,
                };
                let at = match host.get_field(cx, t, origin) {
                    Value::Vector(v) => Some(v),
                    _ => None,
                };
                let dropped = match (pickup, start, at) {
                    (Some(_), Some(s), Some(a)) => {
                        (0..3).any(|i| (s[i] - a[i]).abs() > 1.0).then_some((s, a))
                    }
                    _ => None,
                };
                let goal = entity_abs_bounds(host, cx, g);
                // The compass record follows its carrier until a drop pins it again. `hasobj` is no
                // guide: a death drop never clears it.
                let record = match host.get_field(cx, obj, objnum) {
                    Value::Int(n) => host.objectives.get(n as usize).filter(|o| o.state != 0),
                    _ => None,
                };
                let carrier = record.and_then(|o| {
                    client_ents
                        .iter()
                        .find(|(_, ent)| ent.0 as i32 == o.ent_num)
                        .map(|(slot, _)| *slot)
                });
                objectives.push(ReObjective {
                    pickup,
                    goal,
                    carrier,
                    shown_to: record.map_or(0, |o| o.team_num),
                    laid: record.map(|o| o.origin_f32()),
                    dropped,
                });
            }
            ReObjectives { sides, objectives }
        })
    }

    /// What the bots read off stock `sd.gsc` this frame: the sides, the `bombzone_A` / `bombzone_B`
    /// bounds in that order and, once planted, the defuse trigger. Entity handles do not survive a
    /// `map_restart`, so it is read every frame.
    pub fn sd_objectives(&mut self) -> SdObjectives {
        let level = self.vm.level_id();
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            let sides = Sides::read(cx, "attackers", "defenders");
            let mut find = |cx: &mut Cx, name: &str| {
                let args = [
                    Value::String(cx.intern_exact(name)),
                    Value::String(cx.intern_exact("targetname")),
                ];
                match get_ent(host, cx, None, &args) {
                    Ok(Value::Entity(id)) => Some(id),
                    _ => None,
                }
            };
            let zones: Vec<EntId> = ["bombzone_A", "bombzone_B"]
                .iter()
                .filter_map(|n| find(cx, n))
                .collect();
            let trigger = find(cx, "bombtrigger");
            let planted = cx.intern_folded("bombplanted");
            let planted = !matches!(
                cx.get_field(level, planted),
                Value::Undefined | Value::Int(0)
            );
            let sites = zones
                .into_iter()
                .map(|id| entity_abs_bounds(host, cx, id))
                .collect();
            let bomb = trigger
                .filter(|_| planted)
                .map(|id| Charge::on_trigger(host, cx, id));
            SdObjectives { sides, sites, bomb }
        })
    }

    /// Where the client in `slot` looks to meet `charge`'s trigger when that
    /// [is a copy of the world](crate::game::trigger::Trigger::is_world_lookat): of a fan of views
    /// the nearest to the charge that does, else `None`.
    pub fn charge_look(&mut self, slot: usize, charge: &Charge, now_ms: i32) -> Option<[f32; 3]> {
        let id = charge.trigger;
        (self.host.triggers.get(id)).filter(|t| t.is_world_lookat())?;
        let (eye, _, rifle) = self.host.clients.get(slot)?.aim;
        let to = Vec3::from(charge.aim) - Vec3::from(eye);
        let straight = [
            -to.z.atan2(to.truncate().length()).to_degrees(),
            to.y.atan2(to.x).to_degrees(),
        ];
        let mut fan: Vec<[f32; 2]> = (-2..=2)
            .flat_map(|p| (0..12).map(move |y| [p as f32 * 30.0, y as f32 * 30.0]))
            .collect();
        fan.sort_by(|a, b| look_dir(*b).dot(to).total_cmp(&look_dir(*a).dot(to)));
        let host = &mut self.host;
        let view = self.vm.with_cx(|cx| {
            (std::iter::once(straight).chain(fan))
                .find(|v| aim_trace(host, cx, slot, eye, *v, rifle, now_ms) == Some(id))
        })?;
        Some((Vec3::from(eye) + look_dir(view) * 64.0).into())
    }
}

impl ScriptRuntime {
    /// What the bots read off United Offensive's `ctf`, `dom`, `hq` and `bas` this frame; `None`
    /// elsewhere or before the script has set its objectives up. The scripts move their triggers
    /// about, so it is read every frame.
    pub fn uo_objectives(&mut self, gametype: &str, clients: usize) -> Option<UoObjectives> {
        let level = self.vm.level_id();
        match gametype {
            "ctf" => {
                let clients = self.client_entities(clients);
                self.with_host(|h, cx| ctf_flags(h, cx, level, &clients))
                    .map(UoObjectives::Ctf)
            }
            "dom" => self.with_host(dom_flags).map(UoObjectives::Dom),
            "hq" => self.with_host(|h, cx| hq_radios(h, cx, level)),
            "bas" => {
                let mut bases = self.bas_bases()?;
                bases.retain(|b| b.alive == Some(true));
                Some(UoObjectives::Bas(bases))
            }
            _ => None,
        }
    }

    /// Every `level.bases` entry in order, the killed ones too; `None` before the script has set
    /// them up.
    pub(crate) fn bas_bases(&mut self) -> Option<Vec<BasBase>> {
        let level = self.vm.level_id();
        self.with_host(|h, cx| bas_bases(h, cx, level))
    }

    /// Each of the first `clients` slots that holds a client, with its entity.
    pub(crate) fn client_entities(&self, clients: usize) -> Vec<(usize, EntId)> {
        (0..clients)
            .filter_map(|slot| Some((slot, self.client_entity(slot)?)))
            .collect()
    }
}

/// `ctf.gsc`'s allied flag, then the axis one.
fn ctf_flags(
    host: &mut GameHost,
    cx: &mut Cx,
    level: StructId,
    clients: &[(usize, EntId)],
) -> Option<Vec<CtfFlag>> {
    let [team, trigger, goal, mobile, moved, carried, hasflag] = [
        "team",
        "trigger",
        "goal",
        "mobile_trigger",
        "moved",
        "carried_by",
        "hasflag",
    ]
    .map(|n| cx.intern_folded(n));
    let mut flags = Vec::new();
    for name in ["allies_flag", "axis_flag"] {
        let at = cx.intern_folded(name);
        let flag = entity(cx.get_field(level, at))?;
        host.ents.get(flag)?;
        let (Some(t), Some(g), Some(m)) = (
            entity(host.get_field(cx, flag, trigger)),
            entity(host.get_field(cx, flag, goal)),
            entity(host.get_field(cx, flag, mobile)),
        ) else {
            return None;
        };
        // `drop_flag` leaves `carried_by` naming the fallen
        // carrier until `reset_flag`; his `hasflag` it clears.
        let carrier = entity(host.get_field(cx, flag, carried))
            .filter(|&c| entity(host.get_field(cx, c, hasflag)) == Some(flag))
            .and_then(|c| clients.iter().find(|(_, e)| *e == c).map(|(s, _)| *s));
        let moved = truthy(host.get_field(cx, flag, moved));
        let team = host.get_field(cx, flag, team);
        flags.push(CtfFlag {
            team: team_of(cx, team).map_or(TEAM_NONE, Team::wire),
            home: (!moved)
                .then(|| live(entity_abs_bounds(host, cx, t)))
                .flatten(),
            dropped: (moved && carrier.is_none())
                .then(|| live(entity_abs_bounds(host, cx, m)))
                .flatten(),
            goal: entity_abs_bounds(host, cx, g),
            carrier,
        });
    }
    Some(flags)
}

/// Each `flagN` trigger, in number order.
fn dom_flags(host: &mut GameHost, cx: &mut Cx) -> Option<Vec<DomFlag>> {
    let [team, capped] = ["team", "beingcapped"].map(|n| cx.intern_folded(n));
    let mut flags = Vec::new();
    // `Flag_InitTriggers` looks for `flag1` .. `flag14`.
    for q in 1..15 {
        let args = [
            Value::String(cx.intern_exact(&format!("flag{q}"))),
            Value::String(cx.intern_exact("targetname")),
        ];
        let Ok(Value::Entity(id)) = get_ent(host, cx, None, &args) else {
            continue;
        };
        let t = host.get_field(cx, id, team);
        flags.push(DomFlag {
            team: team_of(cx, t).map_or(TEAM_NONE, Team::wire),
            bounds: entity_abs_bounds(host, cx, id),
            taken: truthy(host.get_field(cx, id, capped)),
        });
    }
    (!flags.is_empty()).then_some(flags)
}

fn hq_radios(host: &mut GameHost, cx: &mut Cx, level: StructId) -> Option<UoObjectives> {
    let origin = cx.intern_folded("origin");
    let [list, hidden, team, radius, allies, axis] =
        ["radio", "hidden", "team", "radius", "allies", "axis"].map(|n| cx.intern_folded(n));
    let Value::Array(list) = cx.get_field(level, list) else {
        return None;
    };
    let mut radios = Vec::new();
    for i in 0..cx.array_len(list) {
        let Some(r) = entity(cx.get_index(list, ArrayKey::Int(i as i32))) else {
            continue;
        };
        if host.ents.get(r).is_none() || truthy(host.get_field(cx, r, hidden)) {
            continue;
        }
        let at = match host.get_field(cx, r, origin) {
            Value::Vector(v) => v,
            _ => continue,
        };
        let t = host.get_field(cx, r, team);
        let t = team_of(cx, t).map_or(TEAM_NONE, Team::wire);
        // `hq_radio_think` counts the other side's bodies in
        // reach, never the holders'.
        let enemies = match t {
            TEAM_ALLIES => Some(axis),
            TEAM_AXIS => Some(allies),
            _ => None,
        };
        let entered = enemies.is_some_and(|e| number(host.get_field(cx, r, e)) > 0.0);
        radios.push(HqRadio {
            at,
            team: t,
            radius: number(host.get_field(cx, r, radius)),
            entered,
        });
    }
    // The next radio's prespawn marker (`hq_obj_think`, 1792).
    let next = host
        .objectives
        .first()
        .filter(|o| o.state != 0 && radios.is_empty())
        .map(|o| o.origin_f32());
    Some(UoObjectives::Hq { radios, next })
}

fn bas_bases(host: &mut GameHost, cx: &mut Cx, level: StructId) -> Option<Vec<BasBase>> {
    let [
        list,
        origin,
        team,
        health,
        alive,
        status,
        objective,
        model,
        countdown,
    ] = [
        "bases",
        "origin",
        "script_team",
        "health",
        "alive",
        "status",
        "objective",
        "objectivemodel",
        "countdowntime",
    ]
    .map(|n| cx.intern_folded(n));
    let Value::Array(list) = cx.get_field(level, list) else {
        return None;
    };
    let mut bases = Vec::new();
    for i in 0..cx.array_len(list) {
        let Some(b) = entity(cx.get_index(list, ArrayKey::Int(i as i32))) else {
            continue;
        };
        if host.ents.get(b).is_none() {
            continue;
        }
        let Value::Vector(at) = host.get_field(cx, b, origin) else {
            continue;
        };
        let (planted, exploding) = match host.get_field(cx, b, status) {
            Value::String(a) => {
                let s = cx.resolve(a);
                (
                    matches!(s, "bomb_planted" | "bomb_defusing"),
                    s == "bomb_exploded",
                )
            }
            _ => (false, false),
        };
        let trigger =
            entity(host.get_field(cx, b, objective)).filter(|t| host.ents.get(*t).is_some());
        let model = entity(host.get_field(cx, b, model))
            .filter(|m| host.ents.get(*m).is_some())
            .and_then(|m| match host.get_field(cx, m, origin) {
                Value::Vector(v) => Some(v),
                _ => None,
            });
        let alive = match host.get_field(cx, b, alive) {
            Value::Undefined => None,
            v => Some(truthy(v)),
        };
        let t = host.get_field(cx, b, team);
        let health = number(host.get_field(cx, b, health));
        bases.push(BasBase {
            team: team_of(cx, t).map_or(TEAM_NONE, Team::wire),
            at,
            health,
            breached: health <= 0.0,
            alive,
            planted,
            exploding,
            blows_in: planted.then(|| number(host.get_field(cx, b, countdown))),
            room: model.unwrap_or(at),
            charge: trigger
                .filter(|&t| live(entity_abs_bounds(host, cx, t)).is_some())
                .zip(model)
                .map(|(t, origin)| Charge {
                    origin,
                    ..Charge::on_trigger(host, cx, t)
                }),
        });
    }
    Some(bases)
}

/// [`ScriptRuntime::uo_objectives`]: one United Offensive gametype's state.
pub enum UoObjectives {
    /// The allied flag, then the axis one.
    Ctf(Vec<CtfFlag>),
    /// Each `flagN` trigger, in number order.
    Dom(Vec<DomFlag>),
    /// The radios up now, and the marker of the next one while none is.
    Hq {
        radios: Vec<HqRadio>,
        next: Option<[f32; 3]>,
    },
    /// Each `gmi_base` still alive.
    Bas(Vec<BasBase>),
}

/// One `ctf.gsc` flag (`ctf_spawn_flag`, `hold_flag`, `drop_flag`).
pub struct CtfFlag {
    /// Its owners; the other side takes it.
    pub team: i32,
    /// Its trigger while it stands at home.
    pub home: Option<Bounds>,
    /// The mobile trigger while it lies where its carrier fell.
    pub dropped: Option<Bounds>,
    /// The trigger a carrier of this flag delivers it to.
    pub goal: Bounds,
    pub carrier: Option<usize>,
}

/// One `dom.gsc` flag zone (`Flag_ZoneThink`).
pub struct DomFlag {
    /// Its owners, `TEAM_NONE` while neutral.
    pub team: i32,
    pub bounds: Bounds,
    /// `beingcapped`: one side alone stands in it and it is not that side's, so its capture runs
    /// (UO `dom.gsc` `drawFlagsOnCompass`).
    pub taken: bool,
}

/// One `hq.gsc` radio on show (`hq_radio_think`).
pub struct HqRadio {
    pub at: [f32; 3],
    /// Its holders, `TEAM_NONE` while neutral.
    pub team: i32,
    /// The capture's reach across; `level.zradioradius` (50) is the height.
    pub radius: f32,
    /// Held, with an enemy in reach: `radio.allies` or `radio.axis`, which `hq_radio_think` counts
    /// each frame.
    pub entered: bool,
}

/// One `bas.gsc` base (`BaseAssault_base_think`).
pub struct BasBase {
    pub team: i32,
    pub at: [f32; 3],
    /// What is left of `scr_bas_basehealth`.
    pub health: f32,
    /// Its health is gone: a charge can be planted on it.
    pub breached: bool,
    /// Undefined until the base's think sets it.
    pub alive: Option<bool>,
    pub planted: bool,
    /// Its charge blew: the script says so half a second before `alive` drops, so a charge that
    /// ends with the base alive was defused.
    pub exploding: bool,
    /// Where its charge goes: the objective model, else the base.
    pub room: [f32; 3],
    /// While planted, `countdowntime`: whole seconds before the charge
    /// blows (`BaseAssault_bomb_countdown` counts it down once a second).
    pub blows_in: Option<f32>,
    /// The plant trigger, a `trigger_lookat` or `trigger_use`.
    pub charge: Option<Charge>,
}

/// [`ScriptRuntime::re_objectives`]: the retrieval state a bot plays to.
pub struct ReObjectives {
    pub sides: Sides,
    pub objectives: Vec<ReObjective>,
}

/// One of `level.retrieval_objective` still standing.
pub struct ReObjective {
    /// Its pickup `trigger_use`'s bounds, while it lies there to be taken;
    /// `None` once carried (`triggerOff` sends it 10000 units down).
    pub pickup: Option<Bounds>,
    /// The `trigger_multiple` a carrier delivers it to.
    pub goal: Bounds,
    /// The client its compass record follows.
    pub carrier: Option<usize>,
    /// The record's `teamNum`: 0 shows it to everyone, else to that team
    /// only. A carried one shows to the attackers alone unless
    /// `scr_re_showcarrier` is set (`re.gsc` `objective_think`, 1896-1911).
    pub shown_to: i32,
    /// The record's origin: where it last lay, which a carry leaves in
    /// place.
    pub laid: Option<[f32; 3]>,
    /// Lying dropped away from its start: the trigger's `startorigin`,
    /// where the 60 s timeout puts it back, and its `origin`.
    pub dropped: Option<([f32; 3], [f32; 3])>,
}

/// [`ScriptRuntime::sd_objectives`]: the S&D state a bot plays to.
pub struct SdObjectives {
    pub sides: Sides,
    /// `(mins, maxs)` of each bombzone still standing.
    pub sites: Vec<Bounds>,
    /// The planted bomb's defuse trigger.
    pub bomb: Option<Charge>,
}

/// A charge's trigger, which a plant or a defuse looks at.
#[derive(Clone, Copy)]
pub struct Charge {
    pub trigger: EntId,
    /// What the script's `distance` reads: the trigger's origin in `sd`, the objective model's in
    /// `bas`.
    pub origin: [f32; 3],
    /// The middle of the trigger's box. One that is a copy of the world has it where a stock charge
    /// trigger does, 8 over its origin.
    pub aim: [f32; 3],
}

impl Charge {
    pub(crate) fn on_trigger(host: &mut GameHost, cx: &mut Cx, trigger: EntId) -> Charge {
        let atom = cx.intern_folded("origin");
        let origin = host.vec_field_at(cx, trigger, atom).to_array();
        let world = (host.triggers.get(trigger)).is_some_and(|t| t.is_world_lookat());
        let aim = if world {
            (Vec3::from(origin) + Vec3::Z * 8.0).into()
        } else {
            let (lo, hi) = entity_abs_bounds(host, cx, trigger);
            std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5)
        };
        Charge {
            trigger,
            origin,
            aim,
        }
    }
}

/// Absolute `(mins, maxs)`.
pub type Bounds = ([f32; 3], [f32; 3]);
