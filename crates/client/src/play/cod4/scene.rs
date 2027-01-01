//! The view and the entities to draw ([`Scene`]), lerped between the two
//! newest snapshots, and what posing a body needs ([`BodyView`]).

use std::sync::Arc;
use vcod_common::fguard;

use glam::Vec3;
use vcod_cod2::player::{BodyFrame, Character, eflags as cod2_eflags};
use vcod_cod2::trajectory::{self as tr2, Trajectory2};
use vcod_cod4::net::conn::angle2short;
use vcod_cod4::net::delta::{EntityState, PlayerState, cs_word, word_at};
use vcod_cod4::net::events::event_name;
use vcod_cod4::net::fields::CLIENT_STATE;
use vcod_cod4::net::flags::{EF_NODRAW, PM_SPECTATOR, SNAPFLAG_SERVERCOUNT};
use vcod_cod4::net::parse::{Gamestate, Snapshot};
use vcod_cod4::pmove::weapon::WeaponDefs;
use vcod_cod4::pmove::{self as pm, Cmd, WeaponMove};
use vcod_cod4::{es_word, ps_word};
use vcod_common::net::Msec;

use super::events::{Fired, LastFrame, force_stance, origin_of, source_client};
use super::{
    CS_MODELS, CS_TAGS, Cod4Session, Dry, EF_FIRING, EF_TELEPORT, ET_GENERAL, ET_HELICOPTER,
    ET_ITEM, ET_MG42, ET_MISSILE, ET_PLANE, ET_PLAYER, ET_PLAYER_CORPSE, ET_SCRIPTMOVER,
    MAX_MODELS, SOLID_BMODEL, Source, client_perks, client_team, ent_f32, weapon_list,
};
use crate::play::cod4_predict::{self, MirrorDvars, Solid};
use crate::play::cod4_third_person::{self, ThirdPerson};
use crate::play::third_person;
use crate::play::{cod4_kick, cod4_physics, cod4_shock};

impl Cod4Session {
    /// The viewed player's body as his centity stands in first person: at the predicted origin on
    /// the snapshot's angles, with no anim (cod4-client-view.md 16.4).
    pub(crate) fn first_person_body(
        &self,
        view: &crate::cod4_viewmodel::ViewPs,
    ) -> Option<BodyView> {
        let (gs, snap) = (self.gamestate()?, self.level_snapshot()?);
        if view.other_flags & 6 == 0 {
            return None;
        }
        let e = vcod_cod4::pmove::wire::player_entity(view.client_num as usize, &snap.ps);
        let angles = Vec3::from(es_word!(ET_GENERAL, 3 "lerp.apos.trBase").map(|w| ent_f32(&e, w)));
        let mut body = body_view(gs, snap, &weapon_list(gs), &e, view.origin, angles)?;
        (body.frame.legs_anim, body.frame.torso_anim) = (0, 0);
        Some(body)
    }
}

/// What an entity draws as.
#[derive(Clone, Debug, PartialEq)]
pub enum Visual {
    /// An xmodel by name.
    Model(String),
    /// An item's weapon by name, in its `worldModel[]` slot.
    Item { weapon: String, slot: u32 },
    /// A missile's weapon by name.
    Missile { weapon: String },
    /// Inline brush model `*N`.
    Submodel(usize),
    /// Nothing, under `EF_NODRAW`: it still moves, blocks and sounds (cod4-client-view.md 15.1).
    Hidden,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub number: u32,
    pub etype: u32,
    pub visual: Visual,
    pub origin: Vec3,
    /// Pitch, yaw, roll in degrees.
    pub angles: Vec3,
    /// `None` for anything but a player or corpse, or for a body whose client state names no model.
    pub body: Option<BodyView>,
    /// A helicopter's; `None` for anything else.
    pub vehicle: Option<VehicleView>,
    /// A mounted gun's `lerp.u.turret.gunAngles` (pitch, yaw, the flash's pitch).
    pub turret: Option<[f32; 3]>,
    /// `lerp.eFlags` 0x40: a gun firing (`CG_mg42_PreControllers`, cod4-client-view.md 13).
    pub firing: bool,
    /// `partBits`: the bones `hidePart` hid (cod4-client-view.md 15).
    pub part_bits: [u32; 4],
}

/// A helicopter's lerped `lerp.u.vehicle` angles, degrees, and its `un1.helicopterStage`
/// (cod4-client-view.md 11).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VehicleView {
    pub body_pitch: f32,
    pub body_roll: f32,
    pub gun_pitch: f32,
    pub gun_yaw: f32,
    pub stage: u32,
}

/// What a player or corpse is posed from: its entity's anims, flags and angles in CoD2's numbering,
/// the models its client state names and the weapon it holds.
#[derive(Clone, Debug, PartialEq)]
pub struct BodyView {
    pub frame: BodyFrame,
    /// The newest state's `pos.trBase`, which the clips' rate is measured on.
    pub tr_base: Vec3,
    pub character: Character,
    /// The weapon list's name (`m16_gl_mp`), `None` empty handed.
    pub weapon: Option<String>,
    /// Its `weaponModel`, the camo: the `worldModel[]` slot the held gun
    /// draws (`iw3mp.exe` 0x407401..0x40746a, cod4-client-view.md 4.7).
    pub weapon_model: usize,
    /// `pos.trType` is one of `startRagdoll`'s (9 to 11): the client simulates its bones
    /// (cod4-combat.md 5.1).
    pub ragdoll: bool,
    /// A gunner's gun (`eFlags` 0x300): `otherEntityNum` when it names a general entity, and the
    /// gun's weapon when the snapshot carries it.
    pub gun: Option<(u32, Option<String>)>,
}

/// The frame to draw: the eye, its angles and the entities.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    /// The player `CG_ScanForCrosshairEntity`'s trace met ([`crosshair_scan`]).
    pub crosshair_hit: Option<CrosshairHit>,
    pub eye: Vec3,
    /// The view weapon's lighting origin: the feet raised by `viewHeightCurrent` and leaned 16 and
    /// 20 (`CG_AddViewWeapon`, iw3mp.exe 0x456dd7, cod4-world.md 3.3).
    pub light_eye: Vec3,
    /// `ps.viewangles`: pitch, yaw, roll.
    pub angles: Vec3,
    /// `cg.refdefViewAngles` before an earthquake: [`Self::angles`] with the sway, the bob and the
    /// damage kick.
    pub drawn_angles: Vec3,
    pub entities: Vec<Drawn>,
    /// The def's index and the pose of the map's dynamic entities that draw.
    pub dynents: Vec<(u32, Vec3, glam::Quat)>,
    /// The newer snapshot's time (`cg.nextSnap`), whose states the entities carry.
    pub server_time: i32,
    /// The time drawn: between the two newest snapshots' (`cg.time`).
    pub render_time: i32,
    /// The view is another client's (a followed player, the killcam).
    pub following: bool,
    /// The view starts over between the two snapshots (a spawn, a teleport, another client's view):
    /// drawn at the newer, unlerped.
    #[cfg_attr(not(test), allow(dead_code))]
    pub view_reset: bool,
    /// What the view weapon reads off the drawn playerstate.
    pub view: crate::cod4_viewmodel::ViewPs,
    /// `CS_MODELS + viewmodelIndex`, the hands the playerstate names.
    pub hands: Option<String>,
    /// The newer snapshot's `dof*` fields (`crate::cod4_dof`).
    pub dof: crate::cod4_dof::PsDof,
    /// `cg.renderingThirdPerson`'s camera; `None` in first person.
    pub third_person: Option<ThirdPerson>,
    /// Each `ET_PRIMARY_LIGHT`'s light and the slot it writes this frame.
    pub lights: Vec<(u8, vcod_cod4::light_entity::Slot)>,
}

/// The two snapshots a frame draws between (`CG_ProcessSnapshots`, cod4-client-view.md 2).
#[derive(Clone, Copy)]
pub(in crate::play) struct CgSnaps<'a> {
    /// `cg.snap`: the newest at or before the time, else the first.
    old: &'a Snapshot,
    /// `cg.nextSnap`: the first after it, or `cg.snap` again when none has come.
    new: &'a Snapshot,
    /// The view starts over at `new` (`CG_SetNextSnap`, 0x44dcc4): in a body on a respawn, a
    /// teleport or another client; a free spectator's never does.
    reset: bool,
}

impl<'a> CgSnaps<'a> {
    pub(in crate::play) fn at(snaps: &'a [Snapshot], time: i32) -> Option<Self> {
        let at = snaps
            .iter()
            .rposition(|s| s.server_time <= Msec::from_raw(time))
            .unwrap_or(0);
        let mut old = snaps.get(at)?;
        let new = snaps[at + 1..]
            .iter()
            .find(|s| s.server_time > old.server_time)
            .unwrap_or(old);
        // `CG_ProcessSnapshots` (0x44e489) drops `cg.snap` at a restart's flip.
        if (old.snap_flags ^ new.snap_flags) & SNAPFLAG_SERVERCOUNT != 0 {
            old = new;
        }
        let another = old.ps.view_owner() != new.ps.view_owner();
        let in_body = |s: &Snapshot| s.ps.word(ps_word!("otherFlags")) & 6 != 0;
        let e_flags = |s: &Snapshot| s.ps.word(ps_word!("eFlags"));
        let reset = if in_body(new) {
            another || !in_body(old) || (e_flags(old) ^ e_flags(new)) & EF_TELEPORT != 0
        } else {
            another && new.ps.word(ps_word!("pm_type")) != PM_SPECTATOR
        };
        Some(CgSnaps { old, new, reset })
    }

    /// `cg.snap`'s playerstate, which `CG_SetNextSnap` overwrites with the newer one on a reset.
    pub(in crate::play) fn ps(&self) -> &'a PlayerState {
        if self.reset {
            &self.new.ps
        } else {
            &self.old.ps
        }
    }
}

impl Cod4Session {
    /// `cg.snap`'s playerstate at this frame's time.
    pub(in crate::play) fn cg_snap_ps(&self) -> Option<&PlayerState> {
        let pair = CgSnaps::at(&self.client().snapshots, self.level.cg_time?)?;
        Some(pair.ps())
    }

    /// `cg.nextSnap`'s playerstate at this frame's time.
    pub(in crate::play) fn cg_next_snap_ps(&self) -> Option<&PlayerState> {
        let pair = CgSnaps::at(&self.client().snapshots, self.level.cg_time?)?;
        Some(&pair.new.ps)
    }

    /// The view and entities at this frame's `cl.serverTime`, lerped as `CG_ProcessSnapshots` and
    /// `CG_InterpolatePlayerState` do (cod4-client-view.md 2), our own view predicted over them
    /// (5). It steps the predictor: once a frame.
    pub fn scene(&mut self) -> Option<Scene> {
        // The source alone, so the predictor can be stepped beside it.
        let c = source_client(&self.source);
        let gs = c.gamestate.as_ref()?;
        let mut mirror = match self.mirror {
            Some(m) if m.version == gs.mirror_version => m,
            _ => MirrorDvars::read(gs, self.world.as_deref()),
        };
        mirror.rules.perk_weap_spread_multiplier = self.own_rules.spread;
        mirror.rules.perk_weap_rate_multiplier = self.own_rules.rate;
        let steady = mirror.rules.perk_weap_spread_multiplier;
        self.mirror = Some(mirror);
        let time = self.level.cg_time?;
        let pair = CgSnaps::at(&c.snapshots, time)?;
        let CgSnaps { old, new, reset } = pair;
        let time = time.max(old.server_time.raw());
        // `CG_SetFrameInterpolation`.
        let frac = match new.server_time - old.server_time {
            0 => 0.0,
            span => ((Msec::from_raw(time) - old.server_time) as f32 / span as f32).max(0.0),
        };
        let old_ps = pair.ps();
        // Our own view is the newest cmd's over the next snapshot's `delta_angles`
        // (`PM_UpdateViewAngles`, unlerped); one we follow lerps its own.
        let own = new.ps.word(ps_word!("clientNum")) == gs.client_num as u32;
        let mut angles = match self.level.cmd_angles.filter(|_| own) {
            Some(a) => Vec3::from(std::array::from_fn(|k| {
                let d = angle2short(new.ps.word_f32(ps_word!(3 "delta_angles")[k]));
                f32::from(a[k].wrapping_add(d) as i16) * (360.0 / 65536.0)
            })),
            None => {
                let view =
                    |ps: &PlayerState| Vec3::from(ps_word!(3 "viewangles").map(|w| ps.word_f32(w)));
                lerp_angles(view(old_ps), view(&new.ps), frac)
            }
        };
        let weapons = weapon_list(gs);
        let render_time = time;
        // World 1 steps to the drawn time before the parts are placed.
        if let Some(w) = &self.world {
            self.physics.advance(w, render_time, &mut self.crt_rand);
        }
        // The state `e` is drawn from (`cent->currentState`). One new to the snapshots, or whose
        // teleport bit toggled, starts from its new state (`CG_ResetEntity`).
        let older = |e: &EntityState| {
            old.entities
                .iter()
                .find(|p| p.number() == e.number() && p.etype() == e.etype())
                .filter(|p| {
                    (p.0[es_word!(ET_GENERAL, "lerp.eFlags")]
                        ^ e.0[es_word!(ET_GENERAL, "lerp.eFlags")])
                        & EF_TELEPORT
                        == 0
                })
        };
        let mut entities = Vec::new();
        for e in &new.entities {
            let Some(mut visual) = visual(gs, new, &weapons, e) else {
                continue;
            };
            if e.0[es_word!(ET_GENERAL, "lerp.eFlags")] & EF_NODRAW != 0 {
                visual = Visual::Hidden;
            }
            let place = |e: &EntityState| {
                (
                    origin_of(e),
                    Vec3::from(es_word!(ET_GENERAL, 3 "lerp.apos.trBase").map(|w| ent_f32(e, w))),
                )
            };
            let (o1, a1) = place(e);
            let prev = older(e);
            // A `physicsLaunch`ed part flies on this client alone, from the first frame its current
            // state reads `TR_PHYSICS` (cod4-gsc.md 3.6).
            let flown = match (&visual, &self.world) {
                (Visual::Model(m), Some(w)) if cod4_physics::launched(prev.unwrap_or(e)) => {
                    self.physics.place(prev.unwrap_or(e), m, w, render_time)
                }
                _ => None,
            };
            let (origin, angles) = if let Some(f) = flown {
                f
            } else {
                match prev {
                    Some(p) if interpolates(p, e) => {
                        let (o0, a0) = place(p);
                        (o0.lerp(o1, frac), lerp_angles(a0, a1, frac))
                    }
                    // `BG_EvaluateTrajectory` on the older state at the drawn
                    // time (`CG_CalcEntityLerpPositions`).
                    Some(p) => (
                        trajectory(p, &POS).evaluate_f32(render_time),
                        trajectory(p, &APOS).evaluate_f32(render_time),
                    ),
                    None if interpolates(e, e) => (o1, a1),
                    None => (
                        trajectory(e, &POS).evaluate_f32(render_time),
                        trajectory(e, &APOS).evaluate_f32(render_time),
                    ),
                }
            };
            let mut body = (visual != Visual::Hidden)
                .then(|| body_view(gs, new, &weapons, e, origin, angles))
                .flatten();
            // A player's lean and move direction step between the two snapshots with its angles
            // (cod4-player-anims.md 8).
            if let (Some(b), Some(p)) = (body.as_mut(), prev)
                && e.etype() == ET_PLAYER
                && interpolates(p, e)
            {
                let lean = ent_f32(p, es_word!(ET_PLAYER, "lerp.u.player.leanf"));
                b.frame.lean = lerp_wrapped(lean, b.frame.lean, frac);
                let dir = movement_dir(p);
                b.frame.movement_dir = lerp_wrapped(dir, b.frame.movement_dir, frac);
            }
            let vehicle = (e.etype() == ET_HELICOPTER).then(|| {
                let lerp = |w: usize| {
                    let to = ent_f32(e, w);
                    prev.map_or(to, |p| {
                        lerp_angles(Vec3::X * ent_f32(p, w), Vec3::X * to, frac).x
                    })
                };
                VehicleView {
                    body_pitch: lerp(es_word!(ET_HELICOPTER, "lerp.u.vehicle.bodyPitch")),
                    body_roll: lerp(es_word!(ET_HELICOPTER, "lerp.u.vehicle.bodyRoll")),
                    gun_pitch: lerp(es_word!(ET_HELICOPTER, "lerp.u.vehicle.gunPitch")),
                    gun_yaw: lerp(es_word!(ET_HELICOPTER, "lerp.u.vehicle.gunYaw")),
                    stage: e.0[es_word!(ET_HELICOPTER, "un1.helicopterStage")],
                }
            });
            // `turret_controller`'s angles as `CG_mg42` lerps them, in the
            // client's arithmetic (0x432be0, cod4-gsc.md 9.2.3.3).
            let turret = (e.etype() == ET_MG42).then(|| {
                let gun = |s: &EntityState| {
                    es_word!(ET_MG42, 3 "lerp.u.anonymous.data").map(|w| ent_f32(s, w))
                };
                let to = gun(e);
                prev.map_or(to, |p| {
                    let from = gun(p);
                    std::array::from_fn(|k| {
                        vcod_cod4::gunner_place::lerp_angle(from[k], to[k], frac)
                    })
                })
            });
            entities.push(Drawn {
                number: e.number(),
                etype: e.etype(),
                visual,
                origin,
                angles,
                body,
                vehicle,
                turret,
                firing: e.0[es_word!(ET_GENERAL, "lerp.eFlags")] & EF_FIRING != 0,
                part_bits: es_word!(ET_GENERAL, 4 "partBits").map(|w| e.0[w]),
            });
        }
        // Not one we follow (`otherFlags` 2) nor a linked body (cod4-client-view.md 5).
        if let Some(w) = &self.world {
            let kept = self.level.defs.as_ref();
            if kept.is_none_or(|(l, _)| !Arc::ptr_eq(l, &weapons)) {
                self.level.defs = Some((weapons.clone(), w.level_defs(&weapons)));
            }
        }
        // A part whose entity left the snapshot is gone with it.
        self.physics
            .retain(|n| new.entities.iter().any(|e| e.number() == n));
        // `cg.demoPlayback` predicts nothing (cod4-demos.md 5).
        let demo = matches!(self.source, Source::Demo(_));
        let predicts = predicts(self.world.is_some() && !demo, gs, &new.ps);
        // The snapshot's solid entities but our own, which the prediction
        // and the client-side rounds trace (cod4-client-view.md 5).
        let solids: Vec<Solid> = entities
            .iter()
            .filter(|d| d.etype != ET_ITEM && d.number != gs.client_num as u32)
            .filter_map(|d| {
                let e = new.entities.iter().find(|e| e.number() == d.number)?;
                let solid = e.0[es_word!(ET_GENERAL, "solid")];
                // A script mover with no `solid` meets rounds by its
                // model's collision (`CG_LocationalTraceDObj`).
                if d.etype == ET_SCRIPTMOVER && solid == 0 {
                    let name =
                        model_cs(gs, e.0[es_word!(ET_GENERAL, "index")])?.to_ascii_lowercase();
                    let surfs = self.world.as_ref()?.model_coll.get(&name)?.clone();
                    return Some(Solid {
                        number: d.number,
                        origin: d.origin,
                        angles: d.angles,
                        kind: cod4_predict::SolidKind::Model {
                            surfs,
                            hidden: es_word!(ET_GENERAL, 4 "partBits").map(|w| e.0[w]),
                        },
                    });
                }
                Solid::of(
                    d.number,
                    d.etype == ET_PLAYER,
                    solid,
                    e.0[es_word!(ET_GENERAL, "lerp.eFlags")],
                    e.0[es_word!(ET_GENERAL, "index")],
                    d.origin,
                    d.angles,
                )
            })
            .collect();
        let predicted = match &self.world {
            Some(w) if predicts => {
                let now = {
                    let t = match self.source {
                        Source::Live { .. } => self.cmd_time(),
                        _ => (self.now_ms + self.cmd_delta.unwrap_or(0.0)).floor() as i32,
                    };
                    *self
                        .level
                        .cmd_last
                        .insert(self.level.cmd_last.map_or(t, |l| l.max(t)))
                };
                // A capture's: the first cmd at or past this moment, its view eased from the cmd
                // before (cod4-client-view.md 6).
                let (cmds, next): (Vec<Cmd>, Option<Cmd>) = match &self.source {
                    Source::Capture { cmds, .. } => {
                        let k = cmds.partition_point(|c| c.server_time <= now);
                        let from = k.saturating_sub(cod4_predict::CMD_BACKUP);
                        let next = cmds.get(k).map(|n| match k.checked_sub(1) {
                            Some(i) => eased_cmd(&cmds[i], n, now),
                            None => *n,
                        });
                        (cmds[from..k].to_vec(), next)
                    }
                    Source::Live { .. } | Source::Demo(_) => {
                        (self.level.sent_cmds.iter().copied().collect(), None)
                    }
                };
                let frame = next.or(cmds.last().copied()).map(|c| Cmd {
                    server_time: now,
                    ..c
                });
                let world = cod4_predict::Solids {
                    clip: &w.clip,
                    solids: &solids,
                };
                let movers = cod4_predict::Movers {
                    paths: (new.entities.iter())
                        .filter(|e| matches!(e.etype(), ET_SCRIPTMOVER | ET_PLANE))
                        .map(|e| {
                            let cur = older(e).unwrap_or(e);
                            (e.number(), trajectory(cur, &POS), trajectory(cur, &APOS))
                        })
                        .collect(),
                    snap: new.server_time.raw(),
                    time: render_time,
                };
                let weapon = |n: u32| {
                    weapon_name(&weapons, n)
                        .and_then(|name| w.weapon_move(name))
                        .unwrap_or(WeaponMove::NONE)
                };
                let cut = (
                    new.ps.word(ps_word!("eFlags")) & EF_TELEPORT,
                    new.ps.word(ps_word!("clientNum")),
                    new.ps.stats[4],
                );
                self.level
                    .predictor
                    .note_damage(&new.ps, new.server_time.raw());
                Some(self.level.predictor.predict(
                    &new.ps,
                    cut,
                    &cmds,
                    frame.as_ref(),
                    &world,
                    &world.placed(),
                    &movers,
                    mirror.rules,
                    &weapon,
                    self.level.defs.as_ref().map(|(_, d)| d as &dyn WeaponDefs),
                    self.now_ms,
                ))
            }
            _ => {
                self.level.predictor.reset();
                None
            }
        };
        self.level.shot_solids = solids;
        // `cg.lastFrame.aimSpreadScale`: an own shot's spread reads the last frame's
        // (cod4-effects.md 12.2).
        let last_scale = (self.level.last_frame.as_ref()).map_or(0.0, |l| l.ps.aim_spread_scale);
        // `CL_SetUserCmdOrigin` off the predicted state; the due packet
        // goes out with it at the end (`iw3mp.exe` 0x447b36..0x447b47).
        let origin_row = match self.level.packet_due {
            true => self.archive_row(predicted.as_ref().map(|p| &p.ps)),
            false => None,
        };
        if let Some(p) = &predicted {
            let ring = cod4_predict::Ring::of(&p.ps, new.ps.stats[4]);
            let from = self.level.fired.len();
            if let Some(old) = &self.level.ps_ring {
                for k in cod4_predict::new_events(&ring, old) {
                    let id = p.ps.events[k];
                    let Some(name) = event_name(id).filter(|_| id != 0) else {
                        continue;
                    };
                    if name == "EV_NOAMMO" {
                        self.level.ran_dry = Some(Dry::of(&p.ps));
                    }
                    self.level.fired.push(Fired {
                        id,
                        name,
                        entity: None,
                        server_time: p.ps.command_time,
                        parm: p.ps.event_parms[k],
                        origin: p.ps.origin,
                        state: None,
                        weapon: p.ps.weapon,
                        perks: client_perks(new, p.ps.client_num),
                        aim: name
                            .starts_with("EV_FIRE_WEAPON")
                            .then(|| self.level_def(p.ps.weapon))
                            .flatten()
                            .map(|d| crate::cod4_fx::Aim {
                                from: p.event_aims[k],
                                ..crate::cod4_fx::Aim::own(
                                    &p.ps,
                                    d,
                                    last_scale,
                                    p.event_times[k],
                                    steady,
                                )
                            }),
                        ps_eflags: new.ps.word(ps_word!("eFlags")),
                    });
                }
            }
            self.level.ps_ring = Some(ring);
            let own = self.level.fired.split_off(from);
            force_stance(&mut self.input, &own);
            self.level.fired.extend(own);
        }
        let u = |w: usize| new.ps.word(w);
        // `CG_KickAngles` on this frame, then the own shots' recoil and
        // landings fired since the last (cod4-client-view.md 14).
        {
            let ps = predicted.as_ref().filter(|p| p.armed).map(|p| &p.ps);
            let frac = ps.map_or(new.ps.word_f32(ps_word!("fWeaponPosFrac")), |p| {
                p.weapon_pos_frac
            });
            let restrict = ps.map_or(u(ps_word!("weaponRestrictKickTime")) as i32, |p| {
                p.weapon_restrict_kick_time
            });
            let weapon = if ps.map_or(u(ps_word!("weapFlags")), |p| p.weap_flags) & 2 != 0 {
                u(ps_word!("offHandIndex"))
            } else {
                ps.map_or(u(ps_word!("weapon")), |p| p.weapon)
            };
            let def =
                weapon_name(&weapons, weapon).and_then(|n| self.world.as_ref()?.kick(n).cloned());
            let other = u(ps_word!("otherFlags"));
            self.level.kick.check_respawn(new.ps.view_owner());
            self.level.kick.step(render_time, def.as_ref(), frac, other);
            let heights = (
                mirror.rules.fall_damage_min_height,
                mirror.rules.fall_damage_max_height,
            );
            for fd in self.level.fired.iter().skip(self.level.kick_seen) {
                if fd.entity.is_some() {
                    continue;
                }
                if let Some(d) = def.as_ref().filter(|_| cod4_kick::is_fire(fd.name)) {
                    self.level.kick.fire(d, other, frac, restrict);
                }
                self.level.kick.land(fd.name, fd.parm, heights, render_time);
            }
            self.level.kick_seen = self.level.fired.len();
        }
        // The predicted playerstate, else `CG_InterpolatePlayerState`'s
        // (0x446fb0): the newer one with these lerped.
        let ps = match &predicted {
            Some(p) => pm::PlayerState {
                origin: p.origin,
                ..p.ps.clone()
            },
            None => {
                let [a, b] = [old_ps, &new.ps].map(pm::PlayerState::from_wire);
                let lerp = |a: f32, b: f32| a + (b - a) * frac;
                let ahead = b.bob_cycle.wrapping_sub(a.bob_cycle) & 0xff;
                pm::PlayerState {
                    bob_cycle: (a.bob_cycle & 0xff) + (ahead as f32 * frac) as i32,
                    origin: a.origin + (b.origin - a.origin) * frac,
                    velocity: a.velocity + (b.velocity - a.velocity) * frac,
                    view_angles: angles.to_array(),
                    view_height_current: lerp(a.view_height_current, b.view_height_current),
                    leanf: lerp(a.leanf, b.leanf),
                    weapon_pos_frac: lerp(a.weapon_pos_frac, b.weapon_pos_frac),
                    aim_spread_scale: lerp(a.aim_spread_scale, b.aim_spread_scale),
                    ..b
                }
            }
        };
        let feet = ps.origin;
        let view_height = ps.view_height_current;
        angles = Vec3::from_array(ps.view_angles);
        let mut eye = feet + Vec3::Z * view_height;
        let mut light_eye = eye;
        if ps.leanf != 0.0 {
            light_eye = vcod_common::pmove::aim::add_lean(
                eye,
                vcod_common::x87::radians(angles.y),
                ps.leanf,
                vcod_common::patch::Arith::Msvc,
            );
        }
        let land = self.level.kick.landing(render_time);
        // In third person `CG_CalcViewValues` skips the whole first-person offset
        // (0x451c69..0x451c77): the eye is the origin raised by the view height alone.
        let third = cod4_third_person::rendering(self.third_person, u(ps_word!("pm_type")));
        let mut drawn_angles = angles;
        let mut swayed = cod4_kick::Swayed::default();
        // `CG_OffsetFirstPersonView` (0x450050, cod4-client-view.md 17).
        if ps.pm_type == pm::pm_type::INTERMISSION {
            eye = feet;
        } else if !third && ps.e_flags & pm::ef::TURRET == 0 {
            let defs = self.level.defs.as_ref().map(|(_, d)| d as &dyn WeaponDefs);
            let aim = predicted.as_ref().map(|p| p.aim);
            let hit = self.damage_kick;
            let (shock, start, duration) = cod4_shock::of_session(self);
            let shock_left = cod4_shock::left_ms(shock.as_ref(), start, duration, render_time);
            swayed = (self.level.kick).sway(
                &ps,
                &mirror.rules.bob,
                defs,
                aim,
                hit,
                shock_left,
                render_time,
            );
            drawn_angles += Vec3::from(swayed.view);
            let raised = pm::PlayerState {
                view_height_current: view_height + cod4_kick::eye_dip(land),
                view_angles: drawn_angles.to_array(),
                ..ps.clone()
            };
            eye = pm::aim::view_origin(&raised, &mirror.rules.bob, render_time);
        }
        let held = self.level_def(ps.weapon);
        let gun = held.map_or([drawn_angles.x, drawn_angles.y], |d| {
            pm::aim::gun_angles(&ps, &d.aim, swayed.gun, drawn_angles.to_array())
        });
        self.level.last_frame = Some(LastFrame {
            ps: predicted
                .as_ref()
                .map_or_else(|| ps.clone(), |p| p.ps.clone()),
            scale: last_scale,
            gun,
        });
        let pick = |pred: fn(&pm::PlayerState) -> u32, w: usize| {
            predicted.as_ref().map_or(u(w), |p| pred(&p.ps))
        };
        // The weapon half's fields, where it ran.
        let armed = predicted.as_ref().filter(|p| p.armed);
        let pick_armed =
            |pred: fn(&pm::PlayerState) -> u32, w: usize| armed.map_or(u(w), |p| pred(&p.ps));
        let [from, to] = [old_ps, &new.ps].map(|ps| ps.word_f32(ps_word!("fWeaponPosFrac")));
        let pos_frac = from + (to - from) * frac;
        let view = crate::cod4_viewmodel::ViewPs {
            client_num: u(ps_word!("clientNum")),
            owner: new.ps.view_owner(),
            pm_type: u(ps_word!("pm_type")),
            pm_flags: pick(|p| p.pm_flags, ps_word!("pm_flags")),
            eflags: pick(|p| p.e_flags, ps_word!("eFlags")),
            weap_flags: pick_armed(|p| p.weap_flags, ps_word!("weapFlags")),
            weapon: pick_armed(|p| p.weapon, ps_word!("weapon")),
            off_hand: u(ps_word!("offHandIndex")),
            weap_anim: pick_armed(|p| p.weap_anim, ps_word!("weapAnim")),
            weaponstate: pick_armed(|p| p.weapon_state as u32, ps_word!("weaponstate")),
            weapon_time: pick_armed(|p| p.weapon_time as u32, ps_word!("weaponTime")) as i32,
            pos_frac: armed.map_or(pos_frac, |p| p.ps.weapon_pos_frac),
            xyspeed: pm::aim::get_speed(&ps, render_time),
            speed: u(ps_word!("speed")) as i32 as f32,
            view_height_target: pick(
                |p| p.view_height_target as u32,
                ps_word!("viewHeightTarget"),
            ) as i32,
            view_height_current: view_height,
            leanf: ps.leanf,
            viewmodel_index: u(ps_word!("viewmodelIndex")),
            angles,
            drawn_angles,
            ammoclip: armed.map_or(new.ps.ammoclip, |p| p.ps.ammoclip),
            weapon_models: new.ps.weapon_models,
            aim_spread_scale: ps.aim_spread_scale,
            perks: u(ps_word!("perks")),
            grenade_time_left: pick_armed(
                |p| p.grenade_time_left as u32,
                ps_word!("grenadeTimeLeft"),
            ) as i32,
            spread_override: u(ps_word!("spreadOverride")) as i32,
            spread_override_state: u(ps_word!("spreadOverrideState")) as i32,
            origin: feet,
            other_flags: u(ps_word!("otherFlags")),
            gun_angles: swayed.gun,
            gun_lag: swayed.gun_lag,
            land,
            viewlocked: u(ps_word!("viewlocked")),
            viewlocked_ent: u(ps_word!("viewlocked_entNum")),
            gun_dir: None,
            name_seen: 0,
        };
        let hands = model_cs(gs, view.viewmodel_index);
        let third_person = third.then(|| {
            let dead_yaw = (u(ps_word!("pm_type")) >= 7).then_some(new.ps.stats[1] as f32);
            let (origin, angles) =
                self.third_person_camera(eye, angles, dead_yaw, u(ps_word!("clientNum")));
            ThirdPerson {
                origin,
                angles,
                dead_yaw,
                view_height,
            }
        });
        // `CG_Player` (0x445370) draws our own body only in third person, and never with `eFlags`
        // 0x20 or 0x20000, a dead one: the corpse is the snapshot's.
        if third && u(ps_word!("otherFlags")) & 6 != 0 {
            let ps = predicted
                .as_ref()
                .map_or_else(|| new.ps.clone(), |p| p.ps.to_wire(&new.ps));
            let e = vcod_cod4::pmove::wire::player_entity(u(ps_word!("clientNum")) as usize, &ps);
            if e.0[es_word!(ET_GENERAL, "lerp.eFlags")] & 0x2_0020 == 0
                && let Some(visual) = visual(gs, new, &weapons, &e)
            {
                entities.push(Drawn {
                    number: e.number(),
                    etype: ET_PLAYER,
                    visual,
                    origin: feet,
                    angles,
                    body: body_view(gs, new, &weapons, &e, feet, angles),
                    vehicle: None,
                    turret: None,
                    firing: false,
                    part_bits: [0; 4],
                });
            }
        }
        let crosshair_hit = self.world.as_ref().and_then(|w| {
            let team = |n: u32| new.client(n).map_or(0, client_team);
            let world = cod4_predict::Solids {
                clip: &w.clip,
                solids: &self.level.shot_solids,
            };
            crosshair_scan(&world, eye, drawn_angles, view.client_num, team, |n| {
                self.level
                    .shot_solids
                    .iter()
                    .find(|s| s.number == n)
                    .map(|s| s.origin)
            })
        });
        // World 0 steps to the drawn time (`DynEntCl_ProcessEntities`).
        let mut dynents = Vec::new();
        if let (Some(d), Some(w)) = (&mut self.dynents, &self.world) {
            d.advance(render_time, &*w.clip, &mut self.crt_rand);
            dynents.extend(
                d.ents
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| e.drawn)
                    .map(|(i, e)| (i as u32, e.origin, e.rot)),
            );
        }
        let lights = self.world.as_ref().map_or_else(Vec::new, |w| {
            light_slots(&w.primary_lights, old, new, frac, render_time)
        });
        let scene = Scene {
            crosshair_hit,
            eye,
            light_eye,
            angles,
            drawn_angles,
            entities,
            dynents,
            server_time: new.server_time.raw(),
            render_time,
            following: !own,
            view_reset: reset,
            view,
            hands,
            dof: crate::cod4_dof::PsDof {
                scripted: [
                    ps_word!("dofNearStart"),
                    ps_word!("dofNearEnd"),
                    ps_word!("dofFarStart"),
                    ps_word!("dofFarEnd"),
                    ps_word!("dofNearBlur"),
                    ps_word!("dofFarBlur"),
                ]
                .map(|w| new.ps.word_f32(w)),
                viewmodel: [ps_word!("dofViewmodelStart"), ps_word!("dofViewmodelEnd")]
                    .map(|w| new.ps.word_f32(w)),
            },
            third_person,
            lights,
        };
        self.level.drawn_view = Some(scene.view);
        if self.level.packet_due
            && let Err(e) = self.send_packet(origin_row)
        {
            log::warn!("cod4: {e:#}");
        }
        Some(scene)
    }

    /// `CG_OffsetThirdPersonView`'s camera off `vieworg` (raised by the view height); its traces
    /// pass over `pass` (0x44fa00) and are unclipped before the level's clip map is in.
    pub fn third_person_camera(
        &self,
        vieworg: Vec3,
        angles: Vec3,
        dead_yaw: Option<f32>,
        pass: u32,
    ) -> (Vec3, Vec3) {
        use vcod_cod4::pmove::PmWorld;
        let world = self.world.as_ref().map(|w| cod4_predict::Solids {
            clip: &w.clip,
            solids: &self.level.shot_solids,
        });
        let (mins, maxs) = third_person::BOX;
        let trace = |a: Vec3, b: Vec3| {
            world.as_ref().map_or(1.0, |w| {
                w.trace(a, b, mins, maxs, pass, cod4_third_person::MASK)
                    .fraction
            })
        };
        let dvars = self.third_person;
        third_person::camera(vieworg, angles, dead_yaw, dvars.range, dvars.angle, &trace)
    }
}

/// The player under the crosshair, and where on him. `friendly` is `None` while we spectate (team
/// 3); the distance from the eye is squared.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrosshairHit {
    pub client: u32,
    pub friendly: Option<bool>,
    pub dist_sq: f32,
    pub at: Vec3,
}

/// `CG_ScanForCrosshairEntity`'s trace (`iw3mp.exe` 0x42dbf0, cod4-hud.md 17): 8192 along the view
/// under 0x2803001, passing our own body, to a client. Team 0 shares no team.
pub fn crosshair_scan(
    world: &impl vcod_cod4::pmove::PmWorld,
    eye: Vec3,
    angles: Vec3,
    own: u32,
    team: impl Fn(u32) -> i32,
    origin: impl Fn(u32) -> Option<Vec3>,
) -> Option<CrosshairHit> {
    let (p, y) = (angles.x.to_radians(), angles.y.to_radians());
    let forward = Vec3::new(p.cos() * y.cos(), p.cos() * y.sin(), -p.sin());
    let end = eye + forward * 8192.0;
    let t = world.trace(
        eye,
        end,
        Vec3::ZERO,
        Vec3::ZERO,
        own,
        vcod_common::contents::cod4::MASK_CROSSHAIR,
    );
    if t.entity_num >= 64 {
        return None;
    }
    let mine = team(own);
    let friendly = match mine {
        3 => None,
        _ => Some(mine != 0 && team(t.entity_num) == mine),
    };
    Some(CrosshairHit {
        client: t.entity_num,
        friendly,
        dist_sq: origin(t.entity_num).map_or(f32::MAX, |o| (o - eye).length_squared()),
        at: eye.lerp(end, t.fraction),
    })
}

/// Our own view, not one we follow (`otherFlags` 2) nor a linked body (cod4-client-view.md 5).
pub(super) fn predicts(world: bool, gs: &Gamestate, ps: &PlayerState) -> bool {
    let u = |w: usize| ps.word(w);
    let linked = matches!(
        u(ps_word!("pm_type")) as i32,
        pm::pm_type::NORMAL_LINKED | pm::pm_type::DEAD_LINKED
    );
    world
        && u(ps_word!("clientNum")) == gs.client_num as u32
        && u(ps_word!("otherFlags")) & 2 == 0
        && !linked
}

/// ms, and degrees a ms: past either the view snaps, as a scripted view does.
const EASE_MAX_MS: i32 = 250;
const EASE_MAX_TURN: f32 = 0.36;

/// `next` with its view eased from `prev`'s, each angle the short way round in `SHORT` units: a
/// capture's client sent a cmd every 16 to 100 ms. Replay only.
pub(super) fn eased_cmd(prev: &Cmd, next: &Cmd, now: i32) -> Cmd {
    let span = next.server_time - prev.server_time;
    let d: [i16; 3] = std::array::from_fn(|k| next.angles[k].wrapping_sub(prev.angles[k]) as i16);
    let fastest = d.iter().map(|d| f32::from(*d).abs()).fold(0.0, f32::max) * (360.0 / 65536.0);
    if span <= 0 || span > EASE_MAX_MS || fastest > EASE_MAX_TURN * span as f32 {
        return *next;
    }
    let f = fguard::clamp((now - prev.server_time) as f32 / span as f32, 0.0, 1.0);
    let angles = std::array::from_fn(|k| {
        prev.angles[k].wrapping_add((f32::from(d[k]) * f).round() as i16 as u16)
    });
    Cmd { angles, ..*next }
}

pub fn weapon_name(weapons: &[String], n: u32) -> Option<&str> {
    weapons
        .get((n as usize).checked_sub(1)?)
        .map(String::as_str)
}

pub(super) fn model_cs(gs: &Gamestate, index: u32) -> Option<String> {
    let i = u16::try_from(index)
        .ok()
        .filter(|&i| i > 0 && i < MAX_MODELS)?;
    let s = gs.text(CS_MODELS + i);
    (!s.is_empty()).then_some(s)
}

fn body_model(gs: &Gamestate, snap: &Snapshot, client: u32) -> Option<String> {
    let c = snap.client(client)?;
    model_cs(gs, c.0[const { cs_word("modelindex") }])
}

/// `None` for what is never drawn.
pub(super) fn visual(
    gs: &Gamestate,
    snap: &Snapshot,
    weapons: &[String],
    e: &EntityState,
) -> Option<Visual> {
    let index = e.0[es_word!(ET_GENERAL, "index")];
    let weapon = |n: u32| weapon_name(weapons, n).map(str::to_string);
    Some(match e.etype() {
        ET_PLAYER | ET_PLAYER_CORPSE => {
            let client = e.0[es_word!(ET_PLAYER, "clientNum")];
            Visual::Model(body_model(gs, snap, client)?)
        }
        ET_SCRIPTMOVER if e.0[es_word!(ET_GENERAL, "solid")] == SOLID_BMODEL => {
            (index > 0).then_some(Visual::Submodel(index as usize))?
        }
        // `CG_ScriptMover` draws a plane its `index` model
        // (`CG_ProcessEntity`).
        ET_SCRIPTMOVER | ET_GENERAL | ET_PLANE | ET_MG42 => Visual::Model(model_cs(gs, index)?),
        // A helicopter's model rides `un2`, its `index` 0
        // (`play-1.7-hardpoint.txt`, cod4-gsc.md 3.2).
        ET_HELICOPTER => Visual::Model(model_cs(gs, e.0[es_word!(ET_GENERAL, "un2")])?),
        // An item's `index` is its weapon plus 128 times its camo (cod4-netfields.md 10), whose
        // `worldModel[]` slot it draws (`iw3mp.exe` 0x4328bf..0x4328e7).
        ET_ITEM => Visual::Item {
            weapon: weapon(index & 0x7f)?,
            slot: index >> 7,
        },
        ET_MISSILE => Visual::Missile {
            weapon: weapon(e.0[es_word!(ET_GENERAL, "weapon")])?,
        },
        _ => return None,
    })
}

/// `CG_PrimaryLight` (`iw3mp.exe` 0x4346c0, cod4-world.md 3.5.2.2). A light new to the snapshots,
/// or with its teleport bit toggled, starts from its state in `new`.
pub(super) fn light_slots(
    lights: &[vcod_cod4::map::PrimaryLight],
    old: &Snapshot,
    new: &Snapshot,
    frac: f32,
    time: i32,
) -> Vec<(u8, vcod_cod4::light_entity::Slot)> {
    use vcod_cod4::light_entity::{ET_PRIMARY_LIGHT, LightState, client_slot};
    let state = |e: &EntityState| {
        LightState::from_words(
            es_word!(ET_PRIMARY_LIGHT, 5 "lerp.u.anonymous.data").map(|w| e.0[w]),
        )
    };
    new.entities
        .iter()
        .filter(|e| e.etype() == ET_PRIMARY_LIGHT)
        .filter_map(|e| {
            let index = e.0[es_word!(ET_GENERAL, "index")];
            let base = lights.get(index as usize)?;
            let to = state(e);
            let from = old
                .entities
                .iter()
                .find(|p| p.number() == e.number() && p.etype() == e.etype())
                .filter(|p| {
                    (p.0[es_word!(ET_GENERAL, "lerp.eFlags")]
                        ^ e.0[es_word!(ET_GENERAL, "lerp.eFlags")])
                        & EF_TELEPORT
                        == 0
                })
                .map_or(to, state);
            let angles = trajectory(e, &APOS).evaluate_f32(time).to_array();
            let origin = trajectory(e, &POS).evaluate_f32(time).to_array();
            let slot = client_slot(base, &from, &to, frac, angles, origin);
            Some((u8::try_from(index).ok()?, slot))
        })
        .collect()
}

/// The older state is `TR_INTERPOLATE` (the newer not `TR_PHYSICS`), or a client is on
/// `TR_LINEAR_STOP`; anything else runs its trajectory (cod4-player-anims.md 6).
fn interpolates(old: &EntityState, new: &EntityState) -> bool {
    let t = old.0[es_word!(ET_GENERAL, "lerp.pos.trType")];
    (t == TR_INTERPOLATE && new.0[es_word!(ET_GENERAL, "lerp.pos.trType")] != TR_PHYSICS)
        || (t == TR_LINEAR_STOP && old.number() < 64)
}

/// `trType_t`: CoD2's up to `TR_GRAVITY`, then `TR_ACCELERATE` 6, `TR_DECELERATE` 7, `TR_PHYSICS` 8
/// and the ragdoll types 9 to 11.
const TR_INTERPOLATE: u32 = 1;
const TR_LINEAR_STOP: u32 = 3;
const TR_PHYSICS: u32 = 8;

/// The words of a `trajectory_t`.
pub(super) struct TrWords {
    tr_type: usize,
    time: usize,
    duration: usize,
    base: [usize; 3],
    delta: [usize; 3],
}

pub(super) const POS: TrWords = TrWords {
    tr_type: es_word!(ET_GENERAL, "lerp.pos.trType"),
    time: es_word!(ET_GENERAL, "lerp.pos.trTime"),
    duration: es_word!(ET_GENERAL, "lerp.pos.trDuration"),
    base: es_word!(ET_GENERAL, 3 "lerp.pos.trBase"),
    delta: es_word!(ET_GENERAL, 3 "lerp.pos.trDelta"),
};

pub(super) const APOS: TrWords = TrWords {
    tr_type: es_word!(ET_GENERAL, "lerp.apos.trType"),
    time: es_word!(ET_GENERAL, "lerp.apos.trTime"),
    duration: es_word!(ET_GENERAL, "lerp.apos.trDuration"),
    base: es_word!(ET_GENERAL, 3 "lerp.apos.trBase"),
    delta: es_word!(ET_GENERAL, 3 "lerp.apos.trDelta"),
};

/// `tr`'s trajectory with CoD4's type renumbered onto CoD2's: `BG_EvaluateTrajectory` treats
/// `TR_PHYSICS` and `TR_RAGDOLL_INTERPOLATE` as stationary, `TR_FIRST_RAGDOLL` as linear,
/// `TR_RAGDOLL_GRAVITY` as gravity.
pub(super) fn trajectory(e: &EntityState, tr: &TrWords) -> Trajectory2 {
    let v = |words: [usize; 3]| Vec3::from(words.map(|w| ent_f32(e, w)));
    let tr_type = match e.0[tr.tr_type] {
        t @ 0..=5 => t as i32,
        6 => tr2::TR_ACCELERATE,
        7 => tr2::TR_DECELERATE,
        9 => tr2::TR_LINEAR,
        10 => tr2::TR_GRAVITY,
        _ => tr2::TR_STATIONARY,
    };
    Trajectory2 {
        tr_type,
        tr_time: e.0[tr.time] as i32,
        tr_duration: e.0[tr.duration] as i32,
        base: v(tr.base),
        delta: v(tr.delta),
    }
}

/// The same bits but the mantle, 0x8000 on CoD4 and 0x4000 on CoD2 (cod4-pmove.md 17.1,
/// cod4-player-anims.md 3).
pub fn cod2_flags(e: u32) -> i32 {
    const MANTLE: u32 = 0x8000;
    let kept = (e & !(MANTLE | 0x4000)) as i32;
    if e & MANTLE != 0 {
        kept | cod2_eflags::MANTLE
    } else {
        kept
    }
}

/// The client state's body and its six attachments on their tags; an empty tag grafts by the
/// attachment's root bone (cod4-player-anims.md 5).
fn body_view(
    gs: &Gamestate,
    snap: &Snapshot,
    weapons: &[String],
    e: &EntityState,
    origin: Vec3,
    angles: Vec3,
) -> Option<BodyView> {
    if !matches!(e.etype(), ET_PLAYER | ET_PLAYER_CORPSE) {
        return None;
    }
    let client = e.0[es_word!(ET_PLAYER, "clientNum")];
    let c = snap.client(client)?;
    let body = model_cs(gs, c.0[const { cs_word("modelindex") }])?;
    let attachments = (0..6)
        .filter_map(|i| {
            let model = model_cs(
                gs,
                c.0[const { word_at(&CLIENT_STATE, "attachModelIndex", 0) } + i],
            )?;
            let tag = c.0[const { word_at(&CLIENT_STATE, "attachTagIndex", 0) } + i];
            let tag = u16::try_from(tag)
                .ok()
                .map(|t| gs.text(CS_TAGS + t))
                .filter(|t| !t.is_empty());
            Some((model, tag))
        })
        .collect();
    let frame = BodyFrame {
        origin,
        angles: angles.to_array(),
        legs_anim: e.0[es_word!(ET_PLAYER, "legsAnim")] as i32,
        torso_anim: e.0[es_word!(ET_PLAYER, "torsoAnim")] as i32,
        eflags: cod2_flags(e.0[es_word!(ET_GENERAL, "lerp.eFlags")]),
        movement_dir: movement_dir(e),
        lean: ent_f32(e, es_word!(ET_PLAYER, "lerp.u.player.leanf")),
        torso_height: 0.0,
        torso_pitch: ent_f32(e, es_word!(ET_PLAYER, "fTorsoPitch")),
        waist_pitch: ent_f32(e, es_word!(ET_PLAYER, "fWaistPitch")),
        client_num: client as i32,
        corpse: e.etype() == ET_PLAYER_CORPSE,
    };
    Some(BodyView {
        frame,
        tr_base: origin_of(e),
        character: Character {
            body,
            attachments,
            ignore_collision: 0,
        },
        // `BG_UpdatePlayerDObj` builds a gunner's body without his own
        // weapon (cod4-player-anims.md 5).
        weapon: weapon_name(weapons, e.0[es_word!(ET_GENERAL, "weapon")])
            .filter(|_| e.0[es_word!(ET_GENERAL, "lerp.eFlags")] & 0x300 == 0)
            .map(str::to_string),
        weapon_model: e.0[es_word!(ET_PLAYER, "weaponModel")] as usize,
        ragdoll: (9..=11).contains(&e.0[es_word!(ET_GENERAL, "lerp.pos.trType")]),
        gun: Some(e.0[es_word!(ET_PLAYER, "otherEntityNum")])
            .filter(|&g| {
                e.0[es_word!(ET_GENERAL, "lerp.eFlags")] & 0x300 != 0 && (64..1023).contains(&g)
            })
            .map(|g| {
                let gun = snap.entities.iter().find(|x| x.number() == g);
                let weapon =
                    gun.and_then(|x| weapon_name(weapons, x.0[es_word!(ET_GENERAL, "weapon")]));
                (g, weapon.map(str::to_string))
            }),
    })
}

/// A signed byte of degrees (`BG_PlayerStateToEntityState`).
pub(super) fn movement_dir(e: &EntityState) -> f32 {
    f32::from(e.0[es_word!(ET_PLAYER, "lerp.u.player.movementDir")] as u8 as i8)
}

/// `a` to `b` by `t` the way the cgame steps an angle: the difference
/// wrapped into -180..180 through `floor`.
pub(super) fn lerp_wrapped(a: f32, b: f32, t: f32) -> f32 {
    let d = (b - a) * (1.0 / 360.0);
    (d - (d + 0.5).floor()) * 360.0 * t + a
}

/// Angles stepped the short way round. Unlike `vcod_cod2::net::view`'s,
/// a turn of exactly 180 keeps its sign.
pub(super) fn lerp_angles(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    let d = |x: f32, y: f32| {
        let mut d = (y - x) % 360.0;
        if d > 180.0 {
            d -= 360.0;
        } else if d < -180.0 {
            d += 360.0;
        }
        x + d * t
    };
    Vec3::new(d(a.x, b.x), d(a.y, b.y), d(a.z, b.z))
}
