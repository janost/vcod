//! CoD1's `G_RunFrame` and each slot's `ClientEndFrame`, run by
//! `Server::game_frame` in retail's order (docs/dev/server-tick.md, "CoD1's
//! frame").

use super::cod1_game::{Cod1Module, FrameOut, Lend};
use super::*;
use crate::game::combat::Attacker;

impl Cod1Module {
    pub(super) fn run_frame_cod1(
        &mut self,
        eng: Lend<'_>,
        moved: &[MoveSummary],
    ) -> Result<FrameOut, String> {
        let Lend {
            clients,
            world,
            fs,
            proto,
            sv_time_ms,
            svs_time_ms: svs_ms,
            rng,
            stuck_rand,
            archive,
            test_client_counter,
            udp_slots,
            ..
        } = eng;
        let mut timeout_written = false;
        let mut vote_lines: Vec<String> = Vec::new();
        let weapons = self.weapon_table.clone();

        let mut client_commands = Vec::new();
        let mut console_lines: Vec<String> = Vec::new();
        let mut ranks_dirty = false;
        let svs_now = svs_ms;
        if let Some(rt) = self.script.as_mut() {
            for (slot, c) in clients.iter().enumerate() {
                if let Some(c) = c {
                    let mirror = &mut rt.host.clients[slot];
                    mirror.buttons = moved[slot]
                        .last_buttons
                        .unwrap_or(c.gamestate.last_cmd.buttons);
                    mirror.last_cmd = c.gamestate.last_cmd;
                }
            }
            // `addTestClient` can run on any script entry (a load's settle
            // frames too), so the counter is read back before it goes in.
            let counter = (*test_client_counter).max(rt.host.test_clients.counter);
            rt.host.test_clients.counter = counter;
            rt.host.test_clients.svs_time_ms = svs_now;
            rt.host.test_clients.udp_slots = udp_slots;
            for (slot, port, name) in std::mem::take(&mut rt.host.test_clients.added) {
                Server::install_test_client(clients, slot, port, name, proto, sv_time_ms);
            }
            mirror_roster(clients, rt);
            crate::tick_trace::step!("Scr_RunThreads");
            let mut _p = crate::tick_profile::phase("frame/scripts");
            rt.run_threads(sv_time_ms);
            *test_client_counter = rt.host.test_clients.counter;
            // 1.1's `G_DObjUpdateServerTime` lands each gunner's last
            // placement before the entity pass (turrets doc 13.10).
            for (slot, c) in clients.iter_mut().enumerate() {
                let Some(sim) = c.as_mut().and_then(|c| c.sim.as_mut()) else {
                    continue;
                };
                if let Some(legs) = sim.land_gunner_goals() {
                    rt.land_gunner_goals(slot, &legs);
                }
            }
            for (slot, port, name) in std::mem::take(&mut rt.host.test_clients.added) {
                Server::install_test_client(clients, slot, port, name, proto, sv_time_ms);
            }
            // The vehicle guns the threads fired (`fireTurret` and kin run
            // their rounds inside the call).
            vehicle_fire(
                clients,
                rt,
                GunCtx {
                    world: world.as_deref(),
                    hitlocs: &self.hitlocs,
                    fs: fs.as_deref(),
                    anims: self.anims.as_deref(),
                    rigs: &mut self.hit_rigs,
                    weapons: &weapons,
                    rng,
                    now_ms: sv_time_ms,
                },
            );
            // `self spawn` lands here, ahead of the weapon ops: a spawn resets
            // the playerstate, and the ammo is the ops' alone.
            _p = crate::tick_profile::phase("frame/spawns and ops");
            for s in std::mem::take(&mut rt.host.client_spawns) {
                crate::tick_trace::step!("ClientSpawn slot {}", s.slot);
                let Some(c) = clients.get_mut(s.slot).and_then(Option::as_mut) else {
                    continue;
                };
                // The client's own angles: `spawn_delta_angles` subtracts them,
                // so a spectator who looked around is not turned.
                let cmd_angles = c.gamestate.last_cmd.angles;
                let last_cmd = c.gamestate.last_cmd;
                let Some(sim) = c.sim.as_mut() else {
                    continue;
                };
                // `ClientSpawn` lets go of a gun first (turrets doc 8); the teleport's events go
                // out only for a spawn into play. A deleted gun queued its release for here.
                rt.apply_turret_releases(s.slot, sim);
                // A 1.1 reconnect's zeroed playerstate leaves the gun owned (0x426c4..0x426e2;
                // cod11-server-handshake.md, "A reconnect into a held slot").
                let temps = match sim.mounted_on {
                    Some(_) => rt.release_turret(s.slot, sim).unwrap_or_default(),
                    None => Vec::new(),
                };
                // And a vehicle seat (`ClientSpawn` 0x44df4).
                if sim.seat.is_some() {
                    rt.with_host(|host, cx| {
                        crate::game::vehicle::seat::unlink_player(
                            host,
                            cx,
                            s.slot,
                            false,
                            [0.0; 3],
                            ([0.0; 3], [0.0; 3]),
                        )
                    });
                    rt.host.vehicles.drop_seat_ops(s.slot);
                    sim.leave_seat(None, None);
                }
                if s.mode == SpawnMode::Player {
                    for te in temps {
                        rt.push_temp_entity(te);
                    }
                }
                // The ammo is the weapon op queue's, which has the memset's
                // emptying ahead of the loadout.
                let ammo = (sim.ps.ammo, sim.ps.ammoclip);
                match s.mode {
                    SpawnMode::Player => {
                        sim.become_player(s.origin, s.yaw_deg, cmd_angles);
                        sim.set_spawn_view(s.angles, cmd_angles);
                        // UO's `G_DObjUpdate` (0x77df9) rebuilds a client's
                        // DObj when the spawning thread sets his model.
                        sim.dobj_ahead = sim.ps.rules == vcod_common::pmove::MoveRules::Uo;
                        // The builtin's think on its fresh sim already ran
                        // this one's `ClientImpacts`.
                        let bodies = rt.with_host(|host, cx| host.move_bodies(cx, s.slot));
                        let (think, _) = sim.spawn_think_on(
                            &last_cmd,
                            sv_time_ms,
                            world.as_ref().map(|w| {
                                vcod_common::movetrace::MoveWorld::new(
                                    &w.collision,
                                    &bodies,
                                    s.slot as u32,
                                )
                            }),
                        );
                        // `ClientSpawn` runs ahead of the loadout the script
                        // gives after it: the think animates empty hands.
                        if let Some(anims) = self.anims.as_deref() {
                            let index = sim.ps.weapon as usize;
                            sim.update_anims(
                                &crate::spectate::AnimInputs {
                                    anims,
                                    weapon: crate::items::item_name(
                                        self.weapon_table.list(),
                                        index,
                                    )
                                    .unwrap_or_default(),
                                    weapon_class: self.weapon_table.class(index),
                                    selects_by: None,
                                },
                                &think,
                                (sv_time_ms, sv_time_ms),
                                &[],
                                rng,
                            );
                        }
                    }
                    SpawnMode::Spectator => {
                        let refused = rt.host.clients[s.slot].no_spectate;
                        sim.become_spectator(s.origin, s.yaw_deg, cmd_angles, refused);
                        sim.set_spawn_view(s.angles, cmd_angles);
                        sim.spawn_think_on(
                            &last_cmd,
                            sv_time_ms,
                            world
                                .as_ref()
                                .map(|w| vcod_common::movetrace::MoveWorld::bare(&w.collision)),
                        );
                    }
                    SpawnMode::Intermission => {
                        sim.become_intermission(s.origin, s.yaw_deg, cmd_angles, sv_time_ms);
                        sim.set_spawn_view(s.angles, cmd_angles);
                    }
                }
                (sim.ps.ammo, sim.ps.ammoclip) = ammo;
                // The spawn's own think runs a player or a spectator up to
                // the frame's clock; the intermission arm runs no pmove.
                if s.mode != SpawnMode::Intermission {
                    c.level.last_processed_st = sv_time_ms;
                }
            }
            // The machine's own switches first, or the mirror below starts the
            // same putaway again.
            for (slot, weapon) in self.weapon_changes.drain(..) {
                rt.host.clients[slot].weapons.current = weapon;
            }
            // Read again each frame, since any thread can have changed them; the held bits too,
            // since `PM_Weapon` disarms a player who no longer owns `ps.weapon` (combat doc 1.8).
            mirror_weapons(clients, rt);
            // Edges, not state: a clip set every frame would never run dry.
            apply_weapon_ops(clients, rt);
            // Before the entity pass anchors, so that a link made this frame is
            // on this frame's wire (object-model doc 23.2).
            for (slot, op) in std::mem::take(&mut rt.host.client_link_ops) {
                let Some(sim) = clients
                    .get_mut(slot)
                    .and_then(Option::as_mut)
                    .and_then(|c| c.sim.as_mut())
                else {
                    continue;
                };
                sim.link_to = match op {
                    crate::game::host::LinkOp::Link(to) => Some(crate::spectate::Link {
                        to,
                        velocity: sim.ps.velocity.into(),
                    }),
                    crate::game::host::LinkOp::Unlink => None,
                };
            }
            // A seat the frame's threads left (`Scr_Vehicle_Die`) ahead of any later hit's
            // knockback: the exit's pop sets the velocity, the hit adds to it.
            apply_seat_ops(clients, rt);
            // In this order: `P_DamageFeedback` reads the health the hit left.
            let anims = self.anims.as_deref();
            apply_sim_ops(clients, rt, anims, &weapons, rng, sv_time_ms);
            // `G_RunFrame`'s entity loop by number, after the threads and their moves:
            // blasts, pushes and linked clients on their turn (combat doc 14.5, 14.7).
            self.pending_explosions.clear();
            let collision = world.as_ref().map(|w| &w.collision);
            let (fs, anims, now_ms) = (fs.as_deref(), self.anims.as_deref(), sv_time_ms);
            let arith = vcod_common::patch::Arith::for_protocol(proto);
            // Where an earlier callback of the walk set a client down: `setOrigin` relinks at once
            // (combat doc 14.7), and a vehicle's death lifts a rider (coduo-vehicles.md 11.2).
            let set_down =
                |rt: &script::ScriptRuntime, slot: usize, s: &crate::spectate::ClientSim| {
                    if let Some(&at) = rt.host.vehicles.lifted.get(&slot) {
                        let lift = glam::Vec3::Z * crate::game::vehicle::die::LIFT;
                        return Some(glam::Vec3::from(at) + lift);
                    }
                    let link = glam::Vec3::from(rt.host.clients[slot].link_origin);
                    (link != s.link_origin()).then_some(link)
                };
            let victim =
                |rt: &script::ScriptRuntime, slot: usize, s: &crate::spectate::ClientSim| {
                    let v = s.blast_victim(slot);
                    match set_down(rt, slot, s) {
                        Some(at) => v.stood_at(at),
                        None => v,
                    }
                };
            // A rider is linked to his vehicle (`G_EntLinkToWithOffset`,
            // coduo-vehicles.md 13) as a `linkTo` client is to its parent.
            let client_links: Vec<(usize, vcod_gsc::EntId)> = clients
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    let sim = c.as_ref()?.sim.as_ref()?;
                    let parent = match (&sim.link_to, sim.seat) {
                        (Some(l), _) => l.to.parent,
                        (None, Some(seat)) => rt.host.ents.handle(seat.vehicle)?,
                        (None, None) => return None,
                    };
                    Some((i, parent))
                })
                .collect();
            crate::tick_trace::step!("G_RunFrame entities");
            _p = crate::tick_profile::phase("frame/entities");
            let mut pass = rt.begin_entity_pass(client_links);
            loop {
                let sims: Vec<(usize, &crate::spectate::ClientSim)> = clients
                    .iter()
                    .enumerate()
                    .filter_map(|(i, c)| Some((i, c.as_ref()?.sim.as_ref()?)))
                    .collect();
                let Some(stop) = rt.run_entity_pass(&mut pass, collision, &sims, sv_time_ms) else {
                    break;
                };
                let x = match stop {
                    script::PassStop::Blast(x) => {
                        crate::tick_trace::step!("G_ExplodeMissile weapon {}", x.weapon);
                        x
                    }
                    script::PassStop::Push(step) => {
                        drop(sims);
                        crate::tick_trace::step!("G_RunMover push");
                        if let Some(world) = world.as_ref() {
                            push_mover(clients, rt, &step, &world.collision);
                        }
                        continue;
                    }
                    script::PassStop::Team(master, step) => {
                        drop(sims);
                        crate::tick_trace::step!("G_MoverTeam team");
                        if let Some(world) = world.as_ref() {
                            push_team(clients, rt, master, step, &world.collision);
                        }
                        continue;
                    }
                    script::PassStop::Client(slot) => {
                        drop(sims);
                        crate::tick_trace::step!("G_RunClient link slot {slot}");
                        if let Some(sim) = clients
                            .get_mut(slot)
                            .and_then(Option::as_mut)
                            .and_then(|c| c.sim.as_mut())
                        {
                            run_client_link(rt, slot, sim);
                        }
                        continue;
                    }
                };
                self.driver.noises.push(crate::bots::Noise {
                    at: (x.at + glam::Vec3::Z * 40.0).into(),
                    source: x.owner.and_then(Attacker::client).unwrap_or(usize::MAX),
                    radius: crate::bots::HEAR_BLAST,
                    line: None,
                    kind: crate::bots::NoiseKind::Blast,
                });
                let Some(def) = weapons.get(x.weapon as usize) else {
                    if x.concussive {
                        rt.spawn_concussive();
                    }
                    self.pending_explosions.push(x);
                    continue;
                };
                // A thrower who left is NULL to `G_Damage`. A UO vehicle shell keeps its driver's
                // slot (`+0x330`), whose freed entity reads number 0 (combat doc 13.7).
                let owner = rt.charged_owner(x.owner);
                // Ahead of the splash, which skips the client it struck (coduo-diff.md 21). UO
                // drops the inflictor with the owner (0x5dc8e): weapon 0 (combat doc 13.7).
                let uo = proto.is_uo();
                let (inflictor, weapon) = if x.owner.is_none() && uo {
                    (None, "none")
                } else {
                    (
                        Some(x.inflictor),
                        crate::items::item_name(&rt.host.defs, x.weapon as usize)
                            .unwrap_or_default(),
                    )
                };
                // UO runs `Damage_Falloff` over the distance flown and skips a 0 (0x5ddb3);
                // the trigger walk still takes the whole (coduo-diff.md 21.1.1).
                let struck_damage = |damage: i32| {
                    if uo {
                        crate::game::combat::Falloff::of(def).damage(x.flown, damage)
                    } else {
                        damage
                    }
                };
                if let Some((victim, damage)) = x.direct
                    && rt.client_vitals(victim).takedamage
                    && sims.iter().any(|(slot, _)| *slot == victim)
                    && (!uo || struck_damage(damage) > 0)
                {
                    let hit = crate::game::combat::Hit {
                        victim,
                        attacker: owner,
                        inflictor,
                        damage: struck_damage(damage),
                        dflags: 0,
                        mod_: x.direct_mod,
                        weapon: weapon.to_string(),
                        // `r.currentOrigin`, the contact: UO lifts only the
                        // blast off the face (game.mp.uo 0x5deb2).
                        point: x.contact.into(),
                        // `BG_EvaluateTrajectoryDelta` at the contact: an
                        // artillery shell's is straight down.
                        dir: x.flight.normalize_or(-glam::Vec3::Z).into(),
                        hitloc: "none",
                    };
                    rt.deliver_hits(vec![hit]);
                }
                // `G_MissileImpact`'s `G_Damage` on any other entity (1.1 0x53ab4, UO 0x6db67,
                // combat doc 13.1): the flight as the direction, the contact as the point.
                if let Some(v) = x
                    .struck
                    .and_then(|n| rt.host.ents.handle(n))
                    .filter(|&v| rt.host.entity_takes_damage(v))
                    && struck_damage(x.shell_damage) > 0
                {
                    rt.deliver_entity_hit(&crate::game::combat::EntityHit {
                        target: v,
                        attacker: owner,
                        inflictor: Some(x.inflictor),
                        damage: struck_damage(x.shell_damage),
                        dflags: 0,
                        mod_: x.direct_mod,
                        point: x.contact.into(),
                        dir: x.flight.normalize_or_zero().into(),
                    });
                }
                // UO walks the trigger_damages at the contact alone: start and
                // end are the trace's end (0x5df1a, combat doc 14.8).
                if proto.is_uo() && x.struck.is_some() && x.shell_damage != 0 {
                    rt.trigger_sweep(&crate::game::combat::TriggerSweep {
                        attacker: owner,
                        start: x.contact,
                        end: x.contact,
                        damage: x.shell_damage,
                        mod_: x.direct_mod,
                    });
                }
                // `G_RadiusDamage` returns before its walk when `parent`, its
                // attacker, is NULL: the thrower left (combat doc 13.7).
                let Some(owner) = owner else {
                    if x.concussive {
                        rt.spawn_concussive();
                    }
                    self.pending_explosions.push(x);
                    continue;
                };
                let blast = crate::game::combat::Blast::new(
                    x.at,
                    def.explosion_radius,
                    def.explosion_inner_damage as f32,
                    def.explosion_outer_damage as f32,
                    Some(owner),
                    Some(x.inflictor),
                    crate::items::item_name(&rt.host.defs, x.weapon as usize).unwrap_or_default(),
                    x.mod_,
                )
                .rounded(rt.host.profile.combat.blast_rounding)
                .at_entity_mid_clears(rt.host.profile.combat.blast_at_entity_mid_clears);
                // `trap_EntitiesInBox`' order, taken once (combat doc 14.7); each is
                // measured on its turn, after every earlier victim's callback (14.5).
                let (mins, maxs) = blast.search_box();
                let candidates: Vec<BlastCandidate> = rt
                    .host
                    .area
                    .entities_in_box(mins, maxs, -1)
                    .into_iter()
                    .filter_map(|n| {
                        if let Some(&(slot, s)) = sims.iter().find(|(slot, _)| *slot == n as usize)
                        {
                            return Some(BlastCandidate::Client(slot, s));
                        }
                        let id = rt.host.ents.handle(n)?;
                        Some(BlastCandidate::Entity(id))
                    })
                    .collect();
                // A client a callback of this walk killed is a corpse and
                // stops nothing.
                let live_bodies =
                    |rt: &script::ScriptRuntime| -> Vec<crate::game::combat::HitBody> {
                        if !rt.host.profile.combat.bodies_shield_blasts {
                            return Vec::new();
                        }
                        sims.iter()
                            .filter(|(other, _)| !rt.client_vitals(*other).dead)
                            .filter_map(|&(other, s)| {
                                let mut body = s.hit_body(other)?;
                                if let Some(at) = set_down(rt, other, s) {
                                    body.origin = at;
                                }
                                Some(body)
                            })
                            .collect()
                    };
                let mut bodies = None;
                // Good past a callback too: each `BodyPose` is out of `sims`, borrowed to the walk's end.
                let mut poses = Vec::new();
                for candidate in candidates {
                    match candidate {
                        BlastCandidate::Client(slot, s) => {
                            if !rt.client_vitals(slot).takedamage
                                || x.direct.is_some_and(|(v, _)| v == slot)
                            {
                                continue;
                            }
                            let v = victim(rt, slot, s);
                            if !blast.reaches(&v) {
                                continue;
                            }
                            let bodies = bodies.get_or_insert_with(|| live_bodies(rt));
                            let models = match rt.client_entity(slot) {
                                Some(e) => rt.blast_models(e),
                                None => rt.placed_script_models(),
                            };
                            let mut bones = crate::game::combat::BoneTraceCtx::of(
                                fs,
                                anims,
                                &mut self.hit_rigs,
                                now_ms,
                                &mut rt.host.dobj_posed,
                                arith,
                            )
                            .map(|b| b.keeping(std::mem::take(&mut poses)));
                            let hit = blast.hit(&v, collision, &models, bodies, bones.as_mut());
                            poses = bones.map_or_else(Vec::new, |b| b.poses);
                            let Some(hit) = hit else {
                                continue;
                            };
                            rt.deliver_hits(vec![hit]);
                        }
                        BlastCandidate::Entity(id) => {
                            // `G_RadiusDamage`'s ignore: what the shell struck.
                            if x.struck == Some(id.0) {
                                continue;
                            }
                            let Some(v) = rt.blast_entity(id) else {
                                continue;
                            };
                            if !blast.reaches_entity(&v) {
                                continue;
                            }
                            let bodies = bodies.get_or_insert_with(|| live_bodies(rt));
                            let models = rt.blast_models(id);
                            let mut bones = crate::game::combat::BoneTraceCtx::of(
                                fs,
                                anims,
                                &mut self.hit_rigs,
                                now_ms,
                                &mut rt.host.dobj_posed,
                                arith,
                            )
                            .map(|b| b.keeping(std::mem::take(&mut poses)));
                            let damage =
                                blast.entity_damage(&v, collision, &models, bodies, bones.as_mut());
                            poses = bones.map_or_else(Vec::new, |b| b.poses);
                            let Some(damage) = damage else {
                                continue;
                            };
                            if rt.host.vehicles.live.contains_key(&v.id) {
                                rt.damage_vehicle(
                                    v.id,
                                    damage,
                                    owner,
                                    x.inflictor,
                                    x.at.into(),
                                    x.mod_,
                                );
                            } else {
                                rt.damage_entity(&v, &blast, damage, owner);
                            }
                        }
                    }
                    // The damage's callbacks can have killed or moved a body.
                    bodies = None;
                }
                if x.concussive {
                    rt.spawn_concussive();
                }
                self.pending_explosions.push(x);
            }
            // A `G_Error` in the pass ends the frame here, and the engine
            // drops the level (docs/research/cod11-movers.md 18).
            if let Some(e) = rt.host.game_error.take() {
                return Err(e);
            }
            // What the blasts' callbacks did to the sims, as above.
            mirror_weapons(clients, rt);
            apply_weapon_ops(clients, rt);
            apply_sim_ops(
                clients,
                rt,
                self.anims.as_deref(),
                &weapons,
                rng,
                sv_time_ms,
            );
            mirror_vitals(clients, rt);
            // `G_RunClient`'s `pm_type` step down for a rider who left a seat ahead of the
            // entity pass; one the vehicle think puts out gets `ClientEndFrame`'s.
            for sim in clients.iter_mut().flatten().filter_map(|c| c.sim.as_mut()) {
                sim.run_client();
            }
            // `G_VehicleClientThink` (game.mp.uo 0x8b0ce): after the entity
            // loop, before every `ClientEndFrame`.
            crate::tick_trace::step!("G_VehicleClientThink");
            vehicle_frame(clients, rt);
            archive.set_on(rt.host.archive_on);
            // `G_RunFrame`'s slot order (0x50ab0-0x50ad7; cod11-player-clip.md 4.2, 6), the follow
            // half first: a spectator reads a higher slot's own-view bit from the last frame.
            let collision = world.as_ref().map(|w| &w.collision);
            _p = crate::tick_profile::phase("frame/end frames");
            let mut views: Vec<Option<StuckView>> =
                clients.iter().map(Server::stuck_view).collect();
            for slot in 0..clients.len() {
                crate::tick_trace::step!("ClientEndFrame slot {slot}");
                follow_end_frame(clients, proto, slot, rt, archive, collision, sv_time_ms);
                // `takedamage` off the session state (0x40ed9, 0x40f93,
                // 0x4107c, and `SpectatorClientEndFrame` 0x40788).
                let session = rt.client_session(slot);
                if let Some(session) = session {
                    let playing = session.state == follow::SessionState::Playing;
                    rt.host.clients[slot].vitals.takedamage = playing;
                }
                let Some(sim) = clients[slot].as_mut().and_then(|c| c.sim.as_mut()) else {
                    continue;
                };
                sim.session = session.map(|s| s.state);
                sim.update_contents();
                let live = sim.pm_type == PmType::Normal && !sim.dead && sim.health > 0;
                if live {
                    views[slot] = Server::stuck_view(&clients[slot]);
                    let rules = if proto.is_v1() {
                        StuckRules::V1_1
                    } else {
                        StuckRules::V1_5
                    };
                    let (rng, glibc) = (&mut *rng, &mut *stuck_rand);
                    let rand = || match glibc {
                        Some(g) => g.next_u31(),
                        None => rng.rand() as u32,
                    };
                    if let Some(push) = stuck_in_client(slot, &views, rules, rand) {
                        let me = clients[slot].as_mut().and_then(|c| c.sim.as_mut()).unwrap();
                        me.ps.velocity.x = push.self_vel.x;
                        me.ps.velocity.y = push.self_vel.y;
                        me.ps.knockback_ms = 300.0;
                        me.ps.knockback_flags |= vcod_common::pmove::PMF_TIME_KNOCKBACK;
                        // The caller marks only self a corpse (0x411b8); the
                        // partner marks itself on its own turn through the scan.
                        me.contents = CONTENTS_CORPSE;
                        let other = clients[push.other]
                            .as_mut()
                            .and_then(|c| c.sim.as_mut())
                            .unwrap();
                        other.ps.velocity.x = push.other_vel.x;
                        other.ps.velocity.y = push.other_vel.y;
                        other.ps.knockback_ms = 300.0;
                        other.ps.knockback_flags |= vcod_common::pmove::PMF_TIME_KNOCKBACK;
                        views[push.other] = Server::stuck_view(&clients[push.other]);
                    }
                }
                let sim = clients[slot].as_mut().and_then(|c| c.sim.as_mut()).unwrap();
                sim.end_frame(sv_time_ms);
                place_rider(rt, slot, sim);
                views[slot] = Server::stuck_view(&clients[slot]);
            }
            // `ClientEndFrame`'s `pingPlayer` clear (0x41024) and compass teammate (0x411fc), in
            // slot order: a lower slot reads a higher one's ping bit from the last frame.
            let sessions: Vec<Option<follow::SessionState>> = (0..clients.len())
                .map(|slot| rt.client_session(slot).map(|s| s.state))
                .collect();
            let teams: Vec<i32> = (0..clients.len())
                .map(|slot| rt.client_team(slot).wire())
                .collect();
            let fog = fog_cull_of(proto, rt.configstrings());
            let broadcast: Vec<bool> = (0..clients.len())
                .map(|slot| rt.in_snapshot_broadcast(slot as u32))
                .collect();
            let mut friend_links = vec![None; clients.len()];
            for slot in 0..clients.len() {
                let Some(sim) = clients[slot].as_mut().and_then(|c| c.sim.as_mut()) else {
                    continue;
                };
                crate::tick_trace::step!("ClientEndFrame compass slot {slot}");
                sim.ping = rt.host.clients[slot].life.ping_until > rt.host.level_time_ms;
                sim.voted = rt.host.clients[slot].voted;
                let found = compass_friend(
                    clients,
                    slot,
                    &sessions,
                    &teams,
                    &broadcast,
                    world.as_ref().map(|w| (&w.vis, fog)),
                    sv_time_ms,
                    proto,
                    &mut friend_links,
                );
                let sim = clients[slot].as_mut().unwrap().sim.as_mut().unwrap();
                sim.compass_candidate = sessions[slot] == Some(follow::SessionState::Playing)
                    && sim.pm_type == PmType::Normal;
                if let Some(found) = found {
                    sim.compass_friend = found.map_or(0, |(info, _, _)| info);
                    match found {
                        Some((_, n, ping)) => {
                            sim.last_friend = n;
                            sim.friend_ping = ping;
                        }
                        None => sim.last_friend = compass::NO_FRIEND,
                    }
                }
            }
            // `ClientEndFrame` indexes the attachments' tags (1.1 0x413f6, UO 0x52c81), so
            // the `d` leads the first snapshot naming one (object-model doc 24).
            for (slot, _) in clients.iter().enumerate().filter(|(_, c)| c.is_some()) {
                rt.client_attachments(slot);
            }
            // The aim trace and cursor hint; the fire wakes its waiters next frame (object-model
            // doc 23.1). Every body first: any can stand in another client's aim.
            for (slot, c) in clients.iter().enumerate() {
                let sim = c.as_ref().and_then(|c| c.sim.as_ref());
                rt.host.clients[slot].body = sim.and_then(|s| s.hit_body(slot));
                rt.host.clients[slot].dobj = sim.and_then(|s| s.dobj(slot));
            }
            // `G_CheckFlameDamage` (UO 0x3f4d4; coduo-diff.md 21): `wbuttons` 1 on the last
            // cmd and an `fdc` inside 3 s take the flamethrower's damage four times over.
            if proto.is_uo() {
                let damage = (rt.host.defs)
                    .weapon_index("flamethrower_mp")
                    .and_then(|i| weapons.get(i))
                    .map_or(0, |d| d.damage);
                let mut burns = Vec::new();
                for (slot, c) in clients.iter().enumerate() {
                    let Some(c) = c.as_ref() else { continue };
                    let Some((from, at)) = c.sim.as_ref().and_then(|s| s.flame) else {
                        continue;
                    };
                    let from = from as usize;
                    if c.gamestate.last_cmd.wbuttons & vcod_common::net::msg::WBUTTON_IN_FLAME_V22
                        == 0
                        || sv_time_ms - FLAME_REPORT_MS >= at
                        || clients.get(from).and_then(Option::as_ref).is_none()
                    {
                        continue;
                    }
                    let origin = |n: usize| {
                        clients[n]
                            .as_ref()
                            .and_then(|c| c.sim.as_ref())
                            .map_or(glam::Vec3::ZERO, |s| s.ps.origin)
                    };
                    let (me, them) = (origin(slot), origin(from));
                    burns.push(Effect::Hit(crate::game::combat::Hit {
                        victim: slot,
                        attacker: Some(crate::game::combat::Attacker::Client(from)),
                        inflictor: None,
                        damage: if from == slot { damage } else { damage * 4 },
                        dflags: 0,
                        mod_: "MOD_FLAME",
                        weapon: "flamethrower_mp".into(),
                        point: them.into(),
                        dir: (me - them).normalize_or_zero().into(),
                        hitloc: "none",
                    }));
                }
                for burn in burns {
                    let Effect::Hit(h) = &burn else { continue };
                    let victim = h.victim;
                    if !rt.client_vitals(victim).takedamage {
                        continue;
                    }
                    deliver_in_end_frame(
                        clients,
                        rt,
                        vec![burn],
                        self.anims.as_deref(),
                        &weapons,
                        rng,
                        sv_time_ms,
                    );
                    // Retail's `P_DamageFeedback` follows the burn inside the
                    // same `ClientEndFrame`.
                    if let Some(sim) = clients[victim].as_mut().and_then(|c| c.sim.as_mut()) {
                        sim.end_frame(sv_time_ms);
                    }
                }
            }
            // `ClientEndFrame`'s tail per slot (turrets doc 6.1): a gunner's rounds meet a
            // lower slot's new pose and a higher slot's old one (combat doc 16).
            let swing_speed = rt.cvars().float("bg_swingSpeed");
            let mount_boxes = rt.mount_boxes();
            for slot in 0..clients.len() {
                let Some(c) = clients[slot].as_mut() else {
                    continue;
                };
                let buttons = moved
                    .get(slot)
                    .and_then(|m| m.last_buttons)
                    .unwrap_or(c.gamestate.last_cmd.buttons);
                let Some(sim) = c.sim.as_mut() else {
                    continue;
                };
                crate::tick_trace::step!("ClientEndFrame aim slot {slot}");
                let mirror = &mut rt.host.clients[slot];
                mirror.pm_type = sim.wire_pm_type();
                // Read again: the link the script frame made is on the sim only
                // from here.
                mirror.on_ground = sim.on_ground();
                mirror.stance = sim.ps.stance;
                (mirror.fatigue, mirror.ads) = (sim.ps.fatigue, sim.ps.ads_active);
                mirror.prone_cone = vcod_common::pmove::ProneCone::of(&sim.ps);
                let rifle = self
                    .weapon_table
                    .get(sim.ps.weapon as usize)
                    .is_some_and(|d| d.sounds.rifle_bullet);
                mirror.aim = (sim.ps.view().eye.into(), sim.aim_angles(), rifle);
                rt.aim_lookat(slot, sv_time_ms);
                let lmg = self
                    .weapon_table
                    .get(sim.ps.weapon as usize)
                    .filter(|d| sim.ps.rules == vcod_common::pmove::MoveRules::Uo && d.is_lmg())
                    .map(|d| crate::game::script::LmgHint {
                        origin: sim.ps.origin.into(),
                        yaw_deg: sim.view_angles()[1],
                        sighted: sim.ps.ads_active,
                        hint_string: Some(d.use_hint_string.as_str()).filter(|s| !s.is_empty()),
                        boxes: &mount_boxes,
                    });
                let h = rt.cursor_hints(slot, sim.ps.view().eye.into(), sim.view_angles(), lmg);
                sim.set_cursor_hint(h.hint, h.val);
                if let Some(string) = h.string {
                    sim.cursor_hint_string = string;
                }
                (sim.head_icon, sim.head_icon_team) = rt.host.head_icon(slot);
                // `BG_PlayerAnimation` (0x41486) runs after this slot's aim trace: a higher slot's
                // trace meets this frame's pose, a lower one's the last (combat doc 16.1).
                if let Some(c) = rt.dobj_record(slot) {
                    sim.keep_eased(c);
                }
                sim.commit_pose(
                    crate::spectate::EndFrame {
                        frametime_ms: FRAME_MS,
                        command_time: c.level.last_processed_st,
                        now_ms: sv_time_ms,
                        client_num: slot as i32,
                    },
                    swing_speed,
                    self.anims.as_deref(),
                );
                rt.host.clients[slot].body = sim.hit_body(slot);
                rt.host.clients[slot].dobj = sim.dobj(slot);
                // A gun freed this frame linked its gunner in the freeing
                // thread (`GameHost::free_entity`); only the sim half is left.
                rt.apply_turret_releases(slot, sim);
                let shot = rt.turret_think_client(
                    slot,
                    sim,
                    buttons & vcod_common::net::msg::BUTTON_ATTACK != 0,
                    self.anims.as_deref().map(|a| (a, &mut self.hit_rigs)),
                );
                // A script trace in a later slot's callback meets the body
                // the placement just moved (turrets doc 13.10).
                if sim.gunner_leaves.is_some() {
                    rt.host.clients[slot].body = sim.hit_body(slot);
                    rt.host.clients[slot].dobj = sim.dobj(slot);
                }
                sim.end_frame_entity = sim.linked().then(|| {
                    let e = sim.to_entity(proto, slot, c.level.last_processed_st);
                    (sv_time_ms, e)
                });
                let Some(shot) = shot else {
                    continue;
                };
                self.driver.noises.push(crate::bots::Noise {
                    at: shot.muzzle.into(),
                    source: shot.slot,
                    radius: crate::bots::HEAR_GUNFIRE,
                    line: None,
                    kind: crate::bots::NoiseKind::Gunfire,
                });
                // 1.1 and 1.5 hand `G_Damage` the gunner as the inflictor (turrets doc
                // 12.6), UO the gun (11): the callback is told that one's weapon.
                let uo = proto.is_uo();
                let gun = rt.host.turrets.iter().find(|(id, _)| id.0 == shot.gun);
                let carried = clients[shot.slot]
                    .as_ref()
                    .and_then(|c| c.sim.as_ref())
                    .map_or(0, |sim| sim.ps.weapon as usize);
                let weapon_name = match gun {
                    Some((_, rec)) if uo => rec.weapon.clone(),
                    _ => crate::items::item_name(&rt.host.defs, carried)
                        .unwrap_or_default()
                        .to_string(),
                };
                let gun_id = gun.map(|(id, _)| *id).filter(|_| uo);
                // UO's `Bullet_Fire_Extended` takes `Damage_Falloff` off the
                // turret's own weapon file (0x7b0f9; coduo-diff.md 21).
                let falloff = gun.filter(|_| uo).map(|(_, rec)| rec.def.falloff);
                let bullet = crate::game::combat::bullet_fire_from(
                    shot.slot,
                    shot.pass(),
                    shot.muzzle,
                    shot.dir,
                    rt.host.profile.combat.bullet_range,
                    shot.damage,
                    shot.rifle_bullet,
                    falloff,
                    &weapon_name,
                );
                let mut ctx = GunCtx {
                    world: world.as_deref(),
                    hitlocs: &self.hitlocs,
                    fs,
                    anims: self.anims.as_deref(),
                    rigs: &mut self.hit_rigs,
                    weapons: &weapons,
                    rng,
                    now_ms: sv_time_ms,
                };
                let struck = fly_gun_round(clients, rt, &mut ctx, bullet, slot, |rt, effects| {
                    // UO's turret round passes the gun as its own entity: a world impact
                    // raises nothing (`Bullet_Fire_Extended` 0x7a920; coduo-diff.md 21).
                    effects.retain(|e| !uo || !matches!(e, Effect::Impact(_)));
                    for e in effects {
                        match e {
                            // A world impact names the gun, `Bullet_Fire_Extended`'s
                            // inflictor (1.1d 0x68b05), so the tracer leaves its tag.
                            Effect::Impact(t) => t.other = shot.gun,
                            Effect::Hit(h) => {
                                h.inflictor = gun_id;
                                if uo {
                                    rt.uo_turret_tracer(shot.slot, shot.muzzle.into(), h.point);
                                }
                            }
                            Effect::EntityHit(h) => h.inflictor = gun_id,
                            Effect::TriggerSweep(_) => {}
                        }
                    }
                });
                if let Some(gun) = gun_id.filter(|_| !struck) {
                    rt.uo_turret_untraced(gun);
                }
            }
            rt.drop_turret_releases();
            crate::tick_trace::step!("CheckTeamStatus");
            _p = crate::tick_profile::phase("frame/identify");
            let collision = world.as_ref().map(|w| &w.collision);
            crate::game::identify::identify_clients(clients, rt, collision, &sessions, &teams);
            // `CheckMatchTimeout`, past `CheckTeamStatus` and `CheckVote` at
            // the end of 1.5's `G_RunFrame`, on `trap_Milliseconds`.
            mirror_roster(clients, rt);
            crate::tick_trace::step!("CheckVote");
            _p = crate::tick_profile::phase("frame/vote");
            vote_lines = rt.check_vote(svs_ms).0;
            timeout_written = rt.host.profile.match_timeout && rt.host.check_match_timeout(svs_ms);
            console_lines = std::mem::take(&mut rt.host.console);
            client_commands = rt.host.client_commands.take_stamped();
            ranks_dirty = std::mem::take(&mut rt.host.ranks_dirty);
        }
        Ok(FrameOut {
            vote_lines,
            timeout_written,
            console_lines,
            client_commands,
            ranks_dirty,
        })
    }
}
