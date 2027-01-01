//! The events a snapshot brings ([`Fired`]): the playerstate's ring, the
//! entities' rings and the temp entities as they enter, and the other
//! players' aim.

use std::collections::{HashMap, HashSet};

use glam::Vec3;
use vcod_cod4::net::delta::EntityState;
use vcod_cod4::net::events::event_name;
use vcod_cod4::net::flags::EF_EXPLOSION_RUNS;
use vcod_cod4::net::parse::{Client, Snapshot};
use vcod_cod4::pmove as pm;
use vcod_cod4::{es_word, ps_word};

use super::scene::{self, APOS, POS, predicts, trajectory, weapon_name};
use super::{
    Cod4Session, ET_EVENTS, ET_GENERAL, ET_MG42, ET_MISSILE, ET_PLAYER, EV_OBITUARY, Source,
    client_name, client_perks, weapon_list,
};
use crate::cod4_fx::Aim;
use crate::play::cod4_input::Cod4Input;
use crate::play::cod4_predict::{Ring, ShotAim, new_events};

/// One event fired this step.
#[derive(Clone, Debug, PartialEq)]
pub struct Fired {
    pub id: u32,
    pub name: &'static str,
    /// The entity it rode, `None` for the playerstate's ring.
    pub entity: Option<u32>,
    pub server_time: i32,
    /// The ring entry's `eventParms[k]`, or an event entity's `eventParm`.
    pub parm: u32,
    /// The entity's `lerp.pos.trBase`, or the playerstate's origin.
    pub origin: Vec3,
    /// `None` for the playerstate's ring.
    pub state: Option<EntityState>,
    /// The entity's weapon, or the playerstate's.
    pub weapon: u32,
    /// The perks of the client the entity names, or of the playerstate's client.
    pub perks: u32,
    /// A bullet shot's seed and spread, set where the session knows them.
    pub aim: Option<Aim>,
    /// The `eFlags` of `cg.snap`'s playerstate, not the predicted one, as `CG_EntityEvent` reads
    /// them.
    pub ps_eflags: u32,
}

/// `EV_STANCE_FORCE_*` off our playerstate's ring (`iw3mp.exe` 0x436155, 0x436195, 0x4361d5):
/// `CL_SetStance` (0x462870) makes the stance keys' state the forced one, so a sprint out of a
/// crouch stays standing (cod4-pmove.md 8).
pub(super) fn force_stance(input: &mut Cod4Input, fired: &[Fired]) {
    use crate::play::cod4_input::Stance;
    for f in fired.iter().filter(|f| f.entity.is_none()) {
        input.set_stance(match f.name {
            "EV_STANCE_FORCE_STAND" => Stance::Stand,
            "EV_STANCE_FORCE_CROUCH" => Stance::Crouch,
            "EV_STANCE_FORCE_PRONE" => Stance::Prone,
            _ => continue,
        });
    }
}

/// What the last frame drew from, which a snapshot's events read: they fire before the frame's own
/// playerstate is worked out (cod4-effects.md 12.2.1).
pub(super) struct LastFrame {
    /// `cg.predictedPlayerState`, the interpolated one in a view we do not predict.
    pub ps: pm::PlayerState,
    /// The `aimSpreadScale` of the frame before it (0x84caa0, copied at 0x447980).
    pub scale: f32,
    /// `cg.gunPitch` and `gunYaw`.
    pub gun: [f32; 2],
}

impl Cod4Session {
    pub(super) fn walk(&mut self) {
        let n = self.client().snapshots.len();
        while self.walked < n {
            let i = self.walked;
            self.walked += 1;
            let world = self.world.is_some() && !self.is_demo();
            let (fired, lines, ps_ring, rings, temps) = {
                let c = self.client();
                let s = &c.snapshots[i];
                let predicted = c
                    .gamestate
                    .as_ref()
                    .is_some_and(|g| predicts(world, g, &s.ps));
                walk_snapshot(
                    c,
                    s,
                    self.level.ps_ring,
                    predicted,
                    &self.level.rings,
                    &self.level.temps,
                )
            };
            let fired = self.aim_shots(i, fired);
            force_stance(&mut self.input, &fired);
            let t = self.client().snapshots[i].server_time.raw();
            let left = self.level.rings.keys().filter(|n| !rings.contains_key(n));
            self.level.gone.extend(left.map(|&n| (n, t)));
            self.level.fired.extend(fired);
            self.lines.extend(lines);
            self.level.ps_ring = ps_ring;
            self.level.rings = rings;
            self.level.temps = temps;
        }
    }

    /// 0 is the empty hand.
    pub(super) fn level_def(&self, n: u32) -> Option<&vcod_cod4::pmove::weapon::WeaponDef> {
        self.level
            .defs
            .as_ref()?
            .1
            .get(n as usize)
            .filter(|_| n != 0)
    }

    /// The fire events in snapshot `i` take their spread: the view's own, unpredicted
    /// ([`Self::aim_unpredicted`]), another player's ([`Aim::other`]), a gun's (`ET_MG42`,
    /// [`Aim::turret`]). The seed is the last frame's `commandTime`.
    fn aim_shots(&self, i: usize, mut fired: Vec<Fired>) -> Vec<Fired> {
        use vcod_cod4::pmove::anim::LegsPose;
        let c = self.client();
        let (Some(now), Some(prev)) = (
            c.snapshots.get(i),
            i.checked_sub(1).and_then(|k| c.snapshots.get(k)),
        ) else {
            return fired;
        };
        let seed = self
            .level
            .last_frame
            .as_ref()
            .map_or(now.ps.word(ps_word!("commandTime")) as i32, |l| {
                l.ps.command_time
            });
        let dt = now.server_time - prev.server_time;
        for f in fired
            .iter_mut()
            .filter(|f| f.name.starts_with("EV_FIRE_WEAPON"))
        {
            let Some(d) = self.level_def(f.weapon) else {
                continue;
            };
            let (Some(n), Some(e)) = (f.entity, f.state.as_ref()) else {
                f.aim = self.aim_unpredicted(d);
                continue;
            };
            if e.etype() == ET_MG42 {
                f.aim = Some(Aim::turret(d, seed));
                continue;
            }
            if e.etype() != ET_PLAYER {
                continue;
            }
            let mut v = prev
                .entities
                .iter()
                .find(|p| p.number() == n)
                .map_or(Vec3::ZERO, |p| origin_of(e) - origin_of(p));
            if dt > 0 {
                v *= 1000.0 / dt as f32;
            }
            let legs = match &self.legs_movetypes {
                Some(t) => {
                    let wire = e.0[es_word!(ET_PLAYER, "legsAnim")]
                        & !vcod_cod4::pmove::anim::ANIM_TOGGLEBIT;
                    LegsPose::of(t.get(wire as usize).copied().unwrap_or(0))
                }
                None => {
                    let flags = e.0[es_word!(ET_GENERAL, "lerp.eFlags")];
                    LegsPose {
                        prone: flags & 8 != 0,
                        crouched: flags & 4 != 0,
                        sighted: false,
                    }
                }
            };
            let body = self.level.cg_time.zip(scene::older(prev, e));
            f.aim = Some(Aim {
                body: body.map(|(time, p)| {
                    let frac = scene::frame_fraction(prev, now, time);
                    scene::lerp_position(p, e, frac, time)
                }),
                ..Aim::other(d, legs, v.length(), seed)
            });
        }
        fired
    }

    /// A shot of the view's own client that no prediction fired: a demo's recorder, a player we
    /// follow.
    fn aim_unpredicted(&self, d: &vcod_cod4::pmove::weapon::WeaponDef) -> Option<Aim> {
        let (last, time) = (self.level.last_frame.as_ref()?, self.level.cg_time?);
        let rules = &self.mirror.as_ref()?.rules;
        Some(Aim {
            from: Some(ShotAim {
                eye: pm::aim::view_origin(&last.ps, &rules.bob, time),
                gun: last.gun,
            }),
            ..Aim::own(
                &last.ps,
                d,
                last.scale,
                last.ps.command_time,
                rules.perk_weap_spread_multiplier,
            )
        })
    }
}

type Walked = (
    Vec<Fired>,
    Vec<String>,
    Option<Ring>,
    HashMap<u32, u32>,
    HashSet<u32>,
);

/// Borrowed apart from the session's other fields.
pub(super) fn source_client(source: &Source) -> &Client {
    match source {
        Source::Capture { session, .. } => &session.client,
        Source::Live { conn, .. } => &conn.client,
        Source::Demo(d) => &d.client,
    }
}

/// One snapshot's events against the state the last one left. The playerstate's ring fires nothing
/// when the frame predicts it (`predicted`) or the view went to another client or spawn
/// ([`new_events`]); an entity entering starts its count.
fn walk_snapshot(
    c: &Client,
    s: &Snapshot,
    ps_ring: Option<Ring>,
    predicted: bool,
    rings: &HashMap<u32, u32>,
    temps: &HashSet<u32>,
) -> Walked {
    let mut fired = Vec::new();
    let mut lines = Vec::new();
    let t = s.server_time.raw();
    // One ring slot's event and parm, of `ent`'s ring or the playerstate's.
    let slot = |(id, parm): (u32, u32), ent: Option<&EntityState>| {
        let name = event_name(id).filter(|_| id != 0)?;
        Some(Fired {
            id,
            name,
            entity: ent.map(EntityState::number),
            server_time: t,
            parm,
            origin: ent.map_or_else(
                || Vec3::from(ps_word!(3 "origin").map(|w| s.ps.word_f32(w))),
                origin_of,
            ),
            state: ent.copied(),
            weapon: ent.map_or(s.ps.word(ps_word!("weapon")), |e| {
                e.0[es_word!(ET_GENERAL, "weapon")]
            }),
            perks: client_perks(
                s,
                ent.map_or(s.ps.word(ps_word!("clientNum")), |e| {
                    e.0[es_word!(ET_GENERAL, "clientNum")]
                }),
            ),
            aim: None,
            ps_eflags: s.ps.word(ps_word!("eFlags")),
        })
    };
    let ring = Ring::of_wire(&s.ps);
    let mut own_ring = ps_ring;
    // A predicted view with no ring of this life yet starts from the snapshot's, so the first
    // predicted frame fires what its cmds raised past it.
    if !predicted || ps_ring.is_none_or(|old| old.owner != ring.owner) {
        let parms = ps_word!(4 "eventParms");
        let new = ps_ring.map_or_else(Vec::new, |old| new_events(&ring, &old));
        fired.extend(
            new.into_iter()
                .filter_map(|k| slot((ring.events[k], s.ps.word(parms[k])), None)),
        );
        own_ring = Some(ring);
    }
    let mut new_rings = HashMap::new();
    let mut new_temps = HashSet::new();
    for e in &s.entities {
        let n = e.number();
        if e.etype() >= ET_EVENTS {
            new_temps.insert(n);
            if temps.contains(&n) {
                continue;
            }
            let id = e.etype() - ET_EVENTS;
            if let Some(name) = event_name(id) {
                fired.push(Fired {
                    id,
                    name,
                    entity: Some(n),
                    server_time: t,
                    parm: e.0[es_word!(ET_EVENTS, "eventParm")],
                    origin: origin_of(e),
                    state: Some(*e),
                    weapon: e.0[es_word!(ET_GENERAL, "weapon")],
                    perks: client_perks(s, e.0[es_word!(ET_EVENTS, "clientNum")]),
                    aim: None,
                    ps_eflags: s.ps.word(ps_word!("eFlags")),
                });
            }
            if id == EV_OBITUARY {
                let who = |k: u32| {
                    s.client(k)
                        .map_or_else(|| format!("entity {k}"), client_name)
                };
                let weapons = c.gamestate.as_ref().map(weapon_list).unwrap_or_default();
                let victim = e.0[es_word!(ET_EVENTS, "otherEntityNum")];
                let attacker = e.0[es_word!(ET_EVENTS, "attackerEntityNum")];
                let weapon = weapon_name(&weapons, e.0[es_word!(ET_EVENTS, "eventParm")])
                    .unwrap_or_default();
                lines.push(if attacker == victim || attacker >= 64 {
                    format!("{} died ({weapon})", who(victim))
                } else {
                    format!("{} killed {} ({weapon})", who(attacker), who(victim))
                });
            }
            continue;
        }
        let seq = e.0[es_word!(ET_GENERAL, "eventSequence")] & 0xff;
        new_rings.insert(n, seq);
        // These replay their ring from 0, unless a smoke grenade went off over 200 ms ago; the
        // frag's explode rides such an entity (cod4-effects.md 8, not measured).
        let entering = match e.etype() {
            ET_GENERAL | ET_MISSILE => {
                let launched = e.0[es_word!(ET_GENERAL, "lerp.u.anonymous.data[0]")] as i32;
                let runs = e.0[es_word!(ET_GENERAL, "lerp.eFlags")] & EF_EXPLOSION_RUNS != 0;
                let old = runs && t.wrapping_sub(launched) > 200;
                (!old).then_some(0)
            }
            _ => None,
        };
        if let Some(prev) = rings.get(&n).copied().or(entering) {
            let to = if seq < prev { seq + 256 } else { seq };
            // At most the ring's four.
            for k in (prev.max(to.saturating_sub(4))..to).map(|q| q & 3) {
                let ev = (
                    e.0[es_word!(ET_GENERAL, 4 "events")[k as usize]],
                    e.0[es_word!(ET_GENERAL, 4 "eventParms")[k as usize]],
                );
                fired.extend(slot(ev, Some(e)));
            }
        }
    }
    (fired, lines, own_ring, new_rings, new_temps)
}

/// An entity's `lerp.pos.trBase`.
pub fn origin_of(e: &EntityState) -> Vec3 {
    Vec3::from(e.origin())
}

/// Where `e`'s trajectory puts it at `time` (`BG_EvaluateTrajectory`).
pub fn position_at(e: &EntityState, time: i32) -> Vec3 {
    trajectory(e, &POS).evaluate_f32(time)
}

pub fn yaw_at(e: &EntityState, time: i32) -> f32 {
    angles_at(e, time).y
}

pub fn angles_at(e: &EntityState, time: i32) -> Vec3 {
    trajectory(e, &APOS).evaluate_f32(time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::Msec;

    #[test]
    fn a_new_view_starts_from_the_ring_it_finds() {
        let fire = (1..)
            .find(|&id| event_name(id) == Some("EV_FIRE_WEAPON"))
            .unwrap();
        let snap = |client: u32, spawn: i32, seq: u32| {
            let mut ps = vcod_cod4::net::delta::PlayerState::default();
            ps.words[ps_word!("clientNum")] = client;
            ps.words[ps_word!("eventSequence")] = seq;
            for w in ps_word!(4 "events") {
                ps.words[w] = fire;
            }
            ps.stats[4] = spawn;
            Snapshot {
                message_num: 0,
                server_time: Msec::from_raw(0),
                delta_num: 0,
                base: None,
                snap_flags: 0,
                ps,
                entities: Vec::new(),
                clients: Vec::new(),
                wire: Default::default(),
            }
        };
        let c = Client::new();
        let mut ring = None;
        let mut walk = |s: Snapshot, predicted| {
            let (fired, _, r, ..) =
                walk_snapshot(&c, &s, ring, predicted, &HashMap::new(), &HashSet::new());
            ring = r;
            (fired.len(), r.unwrap().sequence)
        };
        assert_eq!(walk(snap(0, 1, 57), false), (0, 57));
        assert_eq!(walk(snap(1, 3, 120), false), (0, 120));
        assert_eq!(walk(snap(1, 3, 121), false), (1, 121));
        assert_eq!(walk(snap(1, 4, 124), false), (0, 124));
        // Back to our own predicted life: only the prediction moves its ring from here.
        assert_eq!(walk(snap(0, 1, 59), true), (0, 59));
        assert_eq!(walk(snap(0, 1, 60), true), (0, 59));
        // Any launch time a server sends.
        let mut s = snap(0, 1, 60);
        s.server_time = Msec::from_raw(1000);
        s.entities = vec![crate::cod4_fx::tests::smoke(Vec3::ZERO, i32::MIN)];
        assert_eq!(walk(s, true), (0, 59));
    }
}
