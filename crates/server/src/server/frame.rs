//! `enter_world`, the tick, the game clock and the game frame.

use super::*;

impl Server {
    pub(super) const FALLBACK_SPAWN: ([f32; 3], f32) = ([0.0, 0.0, 64.0], 0.0);

    /// `SV_ClientEnterWorld` for a spectator. `entering` is the usercmd that
    /// brought the client in, `None` on the paths without one; the spawn's
    /// `delta_angles` subtract its angles.
    pub(super) fn enter_world(&mut self, slot: usize, entering: Option<&UserCmd>) {
        let svs_ms = self.svs_time_ms();
        // Under a game module the client stays at `ClientConnect`'s zeros until a script spawns it
        // (cod11-gametypes-re-bel.md 8.3). Without one it stands at the map's spawn.
        let (spawn, cmd_angles) = if self.game.module.script.is_some() {
            (([0.0; 3], 0.0), [0; 3])
        } else {
            (
                self.game
                    .world
                    .as_ref()
                    .map_or(Self::FALLBACK_SPAWN, |w| w.spawn),
                entering.map_or(NULL_USERCMD.angles, |c| c.angles),
            )
        };
        let Some(c) = self.core.clients[slot].as_mut() else {
            return;
        };
        c.state = ClientState::Active;
        if crate::client_log::on() && !c.is_bot() {
            let (proto, addr, name) = (
                self.game.proto.transport.version,
                c.link.addr,
                crate::client_log::escape(&c.name),
            );
            crate::client_log::write(|w| {
                format!(
                    "enter w={w:.1} svs={svs_ms} slot={slot} proto={proto} addr={addr} name={name}"
                )
            });
        }
        // The first snapshot goes this frame, not after the primed client's
        // 1 s keepalive interval (0x80877d8).
        c.link.next_message_ms = svs_ms;
        let mut sim = ClientSim::spectator(spawn.0, spawn.1, cmd_angles);
        // A 1.5 server moves every client, bots too, under 1.5's rules, as
        // its game module's one pmove does.
        sim.ps.rules = vcod_common::pmove::MoveRules::for_protocol(self.game.proto);
        c.sim = Some(sim);
        // The entering cmd is not simulated. Its clock is held as every cmd's
        // is; with none, one frame back, so that the first dt is 50 ms.
        c.level.last_processed_st = entering
            .map_or(self.core.sv_time_ms.wrapping_sub(FRAME_MS), |c| {
                crate::game::hold_cmd_time(c.server_time, self.core.sv_time_ms)
            });
        c.level.last_usercmd_st = entering.map_or(c.level.last_processed_st, |c| c.server_time);
        log::info!("client {slot} {:?} begin (spectator)", c.name);
        // `ClientBegin` releases the connect callback's `waittill("begin")`: queued, so
        // that it is drained after the `Connect` that armed the wait.
        if let Some(rt) = self.game.module.script.as_mut() {
            rt.push_client_event(ClientEvent::Begin(slot));
        }
    }

    /// One `SV_Frame` that runs a single game frame.
    pub fn tick(&mut self, now: Instant) {
        self.tick_frames(now, 1);
    }

    /// `SV_Frame`'s head: `Cbuf_Execute`, then whether the frame runs at
    /// all. Keeps the wall gap for `--trace` and starts the tick's moves.
    pub(super) fn frame_head(&mut self, now: Instant, frames: u32) -> bool {
        crate::tick_trace::step!("Cbuf_Execute");
        self.drain_console();
        // `Com_Quit_f` exits inside the command, and `SV_Frame` returns while
        // `sv_running` is 0.
        if self.core.quit || self.game.killed {
            return false;
        }
        // Wall gap between ticks: sv_time advances FRAME_MS a frame, so a gap far off it
        // means frames arrive at another rate than their stamps claim.
        let wall_ms = self
            .game
            .last_tick
            .map(|t| now.saturating_duration_since(t).as_secs_f32() * 1000.0);
        self.game.last_tick = Some(now);
        self.game.tick_wall = (wall_ms, frames);
        self.game.tick_moved = None;
        true
    }

    /// `SV_Frame`'s cvar flush ahead of its game frames (1.1d 0x808d090..0x808d0fd; map-cycle doc
    /// 4.3): configstring 0, 1 and the mirror, with what the last frame and the console wrote.
    pub(super) fn flush_cvars(&mut self) {
        self.flush_serverinfo();
        self.refresh_fall_heights();
        if let Some(rt) = self.game.module.script.as_ref()
            && let Err(e) = rt.cvars().write_mirror(&mut self.core.configstrings)
        {
            log::warn!("rebuilding the cvar mirror: {e:?}");
        }
        self.broadcast_configstring_changes();
    }

    /// The bots' cmds, once a `SV_Frame`.
    pub(super) fn bot_frame(&mut self) {
        // The bots' walks move by this server's rules, as their bodies do.
        crate::tick_trace::step!("SV_BotFrame");
        crate::nav::with_rules(self.move_rules(), || self.step_bots());
    }

    /// `SV_ArchiveSnapshot` between the frames (0x808d1bb), while script
    /// has the archive on.
    pub(super) fn archive_between(&mut self) {
        if self.game.archive.is_on() {
            crate::tick_trace::step!("SV_ArchiveSnapshot");
            let world = self.world_frame_if_read();
            self.archive_frame(world, false);
        }
    }

    /// How far this frame moves the game clock: a whole frame on 1.1; 1.5b
    /// (0x80942a1) scales it by `timescale` in `Com_ModifyMsec` (0x80716b2),
    /// truncated, at least 1 unless it is 0 (cod15-protocol-diff.md 12).
    pub(super) fn game_step_ms(&mut self) -> i32 {
        if !self.v15() {
            return FRAME_MS;
        }
        let Some(rt) = self.game.module.script.as_mut() else {
            return FRAME_MS;
        };
        let mut scale = rt.cvars().float("timescale");
        if scale < 0.0 {
            rt.host.cvars.set("timescale", "0");
            scale = 0.0;
        }
        let step = (FRAME_MS as f32 * scale) as i32;
        if step <= 0 && scale != 0.0 {
            1
        } else {
            step.clamp(0, 5000)
        }
    }

    /// The frame's clock: 1.5's game clock steps by `timescale`, `svs.time`
    /// a whole frame. Returns the game clock's step, which the engine adds.
    pub(super) fn frame_clock(&mut self) -> i32 {
        let step = self.game_step_ms();
        self.core.run.paused_ms = self.core.run.paused_ms.wrapping_add(FRAME_MS - step);
        crate::tick_trace::step!(
            "G_RunFrame time {}",
            self.core.sv_time_ms.wrapping_add(step)
        );
        if let Some(rt) = self.game.module.script.as_mut() {
            rt.host.frozen = step == 0;
        }
        step
    }

    /// One game frame past its clock and its moves (`moved`, by slot): the
    /// script frame, the entity pass, and what they queued for the wire. False
    /// when a `G_Error` dropped the level.
    pub(super) fn game_frame(&mut self, moved: &[MoveSummary]) -> bool {
        self.update_game_cvars();
        let svs_ms = self.svs_time_ms();
        // `G_RunFrame`, the script threads through every `ClientEndFrame`.
        let (game, eng) = self.split(svs_ms);
        let FrameOut {
            vote_lines,
            timeout_written,
            console_lines,
            client_commands,
            ranks_dirty,
        } = match game.run_frame_cod1(eng, moved) {
            Ok(out) => out,
            // A `G_Error` in the pass: `Com_Error`'s drop runs instead of
            // the rest of the frame (docs/research/cod11-movers.md 18).
            Err(e) => {
                self.drop_level(&e);
                return false;
            }
        };
        crate::tick_trace::step!("SV_GameFrameOut");
        self.send_vote_lines(vote_lines.into_iter().map(|l| (None, l)).collect());
        if timeout_written {
            self.copy_timeout_configstrings();
        }
        let mut _p = crate::tick_profile::phase("frame/configstrings");
        if let Some(rt) = self.game.module.script.as_mut() {
            // The game's writes since the last frame. The table's other owner is the engine: slots
            // 0 and 1 and the cvar mirror ([`Self::flush_cvars`]).
            for (i, _) in rt.host.configstrings.writes() {
                self.core.configstrings[*i].clone_from(&rt.host.configstrings[*i]);
            }
        }
        // `trap_SendConsoleCommand`'s `EXEC_APPEND`: what a builtin queued
        // this frame runs at the top of the next tick, never mid-frame.
        self.core.console.extend(console_lines);
        // In write order, as retail sends each `d` and each command: a slot is
        // named before anything points at it (gametypes doc 7.6).
        crate::tick_trace::step!("SV_SetConfigstring broadcast");
        _p = crate::tick_profile::phase("frame/commands");
        let writes = self
            .game
            .module
            .script
            .as_mut()
            .map(|rt| rt.host.configstrings.take_writes_stamped())
            .unwrap_or_default();
        self.send_frame_writes(writes, client_commands);
        // `G_RunFrame`'s inlined drain (map-cycle doc 6.3): only a frame that
        // moved a score pushes the scoreboard to the clients in intermission.
        if ranks_dirty {
            let watching: Vec<usize> = self
                .core
                .clients
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    c.as_ref()
                        .and_then(|c| c.sim.as_ref())
                        .is_some_and(|s| s.pm_type == crate::spectate::PmType::Intermission)
                })
                .map(|(slot, _)| slot)
                .collect();
            for slot in watching {
                crate::tick_trace::step!("scoreboard slot {slot}");
                let text = self.scoreboard();
                self.send_server_command(slot, &text);
            }
        }

        true
    }

    /// The game and what the engine lends it for one call, borrowed apart.
    pub(super) fn split(&mut self, svs_time_ms: i32) -> (&mut Cod1Module, Lend<'_>) {
        (
            &mut self.game.module,
            Lend {
                clients: &mut self.core.clients,
                world: &self.game.world,
                fs: &self.game.fs,
                proto: self.game.proto,
                sv_time_ms: self.core.sv_time_ms,
                svs_time_ms,
                rng: &mut self.core.rng,
                stuck_rand: &mut self.game.stuck_rand,
                configstrings: &self.core.configstrings,
                archive: &mut self.game.archive,
                test_client_counter: &mut self.game.test_client_counter,
                udp_slots: self.game.udp_slots,
            },
        )
    }

    /// `SV_Frame`'s last step (0x808d258). 1.5 and UO also push an
    /// `SVC_Status` to the master each 600 s (coduo-diff.md 25).
    pub(super) fn master_heartbeat(&mut self) {
        let now = self.svs_time_ms();
        let beats = self.core.masters.heartbeat(
            self.game.dedicated,
            now,
            crate::master::HEARTBEAT_GAME,
            self.core.resolver,
        );
        self.core.outbox.extend(beats);
        if self.v15() {
            let argv1 = self.core.argv1.clone();
            for to in self.core.masters.status(self.game.dedicated, now) {
                crate::engine::answer_status(self, to, crate::engine::StatusQuery::Status, &argv1);
            }
        }
        // The weapon changes are already drained when a script is loaded,
        // and a server without one has nothing to write them to.
        self.game.module.weapon_changes.clear();
    }

    /// `SV_ExecuteClientMessage` for every packet since the last tick
    /// ([`Cod1Module::client_think_cod1`]). Returns what each slot replayed.
    pub(super) fn replay_moves(&mut self) -> Vec<MoveSummary> {
        let svs = self.svs_time_ms();
        let (game, mut eng) = self.split(svs);
        let (moved, inactive) = game.client_think_cod1(&mut eng);
        for slot in inactive {
            self.drop_client(slot, crate::game::inactivity::DROPPED);
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::tests::*;
    use vcod_common::net::trajectory::Trajectory;

    /// cod11-gsc-language.md, "The script clock": the settle frames walk it 100 ms at a
    /// time, and a thread due at a frame's `level.time` runs the frame after.
    #[test]
    fn the_script_clock_matches_probe_startclock() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            return;
        };
        let now = Instant::now();
        let mut sv = Server::new(
            ServerConfig {
                gametype: "probe_startclock".into(),
                ..cfg()
            },
            now,
        );
        sv.overlay_script(
            "maps/mp/gametypes/probe_startclock",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../gsc/tests/fixtures/semantics/client-probes/probe_startclock.gsc"
            )),
        );
        // The first load runs the settle frames a map change does.
        sv.load_scripts(Rc::new(fs)).expect("load the scripts");
        for _ in 0..36 {
            sv.tick(now);
        }
        let mut log: Vec<String> = sv
            .script_log()
            .iter()
            .map(|l| l.trim().to_string())
            .collect();
        // The `wait 0.05` loop's 6..10 rows add nothing past its 5th.
        log.retain(|l| {
            !matches!(
                l.as_str(),
                "PROBE tick 7 450" | "PROBE tick 8 500" | "PROBE tick 9 550" | "PROBE tick 10 600"
            )
        });
        assert_eq!(
            log,
            [
                "PROBE main 0",
                "PROBE start 0",
                "PROBE wait0 100",
                "PROBE tick 0 100",
                "PROBE tick 1 200",
                "PROBE wait01 200",
                "PROBE tick 2 200",
                "PROBE tick 3 300",
                "PROBE tick 4 300",
                "PROBE tick 5 350",
                "PROBE wait02 350",
                "PROBE tick 6 400",
                "PROBE tick 11 650",
                "PROBE wait1 1050",
                "PROBE wait1b 2050",
            ]
        );
    }

    /// Off the LAN a primed client's messages come a second apart; 0x80877d8 sets
    /// `nextSnapshotTime` to `svs.time` (cod11-server-handshake.md, "Clients not in the world").
    #[test]
    fn entering_the_world_cuts_the_primed_keepalive_short() {
        let huff = Huffman::new();
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        let wan = SocketAddr::from(([203, 0, 113, 9], 27960));
        let mut nc = connected(&mut sv, wan, now);
        let pkt = nc.build_out(0, 0, 0, &ack_ops(), &huff).unwrap().concat();
        sv.handle_packet(wan, &pkt, now);
        sv.take_outgoing();
        sv.core.clients[0].as_mut().unwrap().link.unsent.clear();
        let mut bare = Vec::new();
        for i in 0..21 {
            sv.tick(now + Duration::from_millis(50 * i));
            bare.extend(sv.take_outgoing().into_iter().map(|_| i));
        }
        assert_eq!(bare, [19], "one keepalive, a second after the gamestate");
        let t = now + Duration::from_millis(1100);
        let ack = nc.incoming_sequence as i32;
        let ops = move_ops(sv.core.checksum_feed, ack, NULL_USERCMD);
        let pkt = nc
            .build_out(i32::from(sv.game.server_id), ack, 0, &ops, &huff)
            .unwrap()
            .concat();
        sv.handle_packet(wan, &pkt, t);
        assert_eq!(
            sv.core.clients[0].as_ref().unwrap().state,
            ClientState::Active
        );
        sv.tick(t);
        assert_eq!(
            sv.take_outgoing().len(),
            1,
            "the first snapshot goes at once"
        );
    }

    /// A client replays every cmd past `commandTime`: a later stamp drops that
    /// slice of its input every frame.
    #[test]
    fn command_time_never_runs_ahead_of_the_last_simulated_cmd() {
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.load_world(World::bare(test_world(&[])));
        let mut nc = begun(&mut sv, now);
        let mut ring = SnapshotRing::new();
        let p = &PROTOCOL_V1;

        // A client whose cmd clock trails the server's, as a real one's does:
        // it runs its own serverTime behind so it has frames to interpolate.
        let mut at = now;
        let mut cmd_time = 0i32;
        for _ in 0..8 {
            at += std::time::Duration::from_millis(50);
            cmd_time += 40; // 10 ms per frame behind the server's 50
            let ack = nc.incoming_sequence as i32;
            sv.handle_packet(
                addr(5),
                &nc.build_out(
                    0x10,
                    ack,
                    0,
                    &move_ops(
                        sv.core.checksum_feed,
                        ack,
                        UserCmd {
                            server_time: cmd_time,
                            forward: 127,
                            ..Default::default()
                        },
                    ),
                    &Huffman::new(),
                )
                .unwrap()
                .concat(),
                at,
            );
            let s = latest_snapshot(&mut sv, &mut nc, &mut ring, at);
            let ct = s.ps.field_i32(p, "commandTime");
            assert!(
                ct <= cmd_time,
                "commandTime {ct} is ahead of the newest cmd we simulated ({cmd_time})"
            );
        }
    }

    /// A client holding its last frag and nothing else, in a server running
    /// `script`, with the `serverTime` its next cmd builds on.
    fn last_frag_in_hand(script: &str) -> Option<(Server, i32, usize)> {
        last_frag_in_hand_under(crate::game::script::ScriptRuntime::for_test(script))
    }

    /// `last_frag_in_hand` under a runtime the caller built.
    fn last_frag_in_hand_under(
        rt: crate::game::script::ScriptRuntime,
    ) -> Option<(Server, i32, usize)> {
        let fs = vcod_common::testing::game_fs()?;
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.load_world(World::bare(test_world(&[])));
        install_script(&mut sv, rt);
        sv.game.module.weapon_table =
            Rc::new(crate::weapons::WeaponTable::load(&fs, &crate::defs::V1));
        let _nc = begun(&mut sv, now);
        sv.tick(now);
        sv.place_client(0, [0.0, 0.0, 64.0], 0.0);
        let frag = crate::defs::V1.weapon_index("fraggrenade_mp").unwrap();
        let def = sv.game.module.weapon_table.get(frag).unwrap().clone();
        let mut held = crate::weapons::PlayerWeapons::default();
        held.give(frag, sv.game.module.weapon_table.slot(frag));
        held.current = frag as u8;
        let rt = sv.game.module.script.as_mut().unwrap();
        rt.host.weapons = sv.game.module.weapon_table.clone();
        rt.host.precache_items_for_test(&["fraggrenade_mp"]);
        rt.host.clients[0].weapons = held;
        let c = sv.core.clients[0].as_mut().unwrap();
        let sim = c.sim.as_mut().unwrap();
        sim.ps.weapons_held = held.held;
        sim.ps.weapon_slots = held.slots;
        sim.ps.weapon = frag as u8;
        sim.ps.ammoclip[def.clip_index] = 1;
        sim.ps.ammo[def.ammo_index] = 0;
        let st = c.level.last_processed_st;
        Some((sv, st, frag))
    }

    /// The cmds that hold the trigger through the pullback and then let go:
    /// the release is the throw, and the throw is the last round.
    fn frag_throw_cmd(i: i32, st: i32, frag: usize) -> UserCmd {
        use vcod_common::net::msg::BUTTON_ATTACK;
        UserCmd {
            server_time: st + 50 * (i + 1),
            weapon: frag as u8,
            buttons: if i < 20 { BUTTON_ATTACK } else { 0 },
            ..NULL_USERCMD
        }
    }

    /// `PM_Weapon` runs ahead of `G_TouchTriggers` (combat doc 1.5 step 9): a grab on the
    /// same cmd must not top up a frag still held. Read straight after `replay_moves`.
    #[test]
    fn the_last_frag_is_taken_before_that_cmd_s_touch() {
        let Some((mut sv, st, frag)) = last_frag_in_hand("main() {}") else {
            return;
        };
        for i in 0..60 {
            let cmd = frag_throw_cmd(i, st, frag);
            sv.core.clients[0]
                .as_mut()
                .unwrap()
                .level
                .pending
                .push(cmd.into());
            // The frame's clock keeps up with the cmds, which `replay_moves`
            // clamps to 200 ms past `level.time`.
            sv.core.sv_time_ms = cmd.server_time;
            sv.replay_moves();
            let rt = sv.game.module.script.as_ref().unwrap();
            let thrown = rt.host.missiles.entities(sv.game.proto).next().is_some();
            if thrown {
                assert!(
                    !rt.host.clients[0].weapons.holds(frag),
                    "the spent frag was still held when its cmd's touch ran"
                );
                return;
            }
        }
        panic!("the frag was never thrown");
    }

    /// `FireWeapon` spawns the grenade inside the release cmd (combat doc
    /// 11.4), stamped with the frame before.
    #[test]
    fn a_throw_leaves_from_its_own_cmd_not_the_tick_s_last() {
        let Some((mut sv, st, frag)) = last_frag_in_hand("main() {}") else {
            return;
        };
        let now = Instant::now();
        for i in 0..20 {
            let cmd = frag_throw_cmd(i, st, frag);
            sv.core.clients[0]
                .as_mut()
                .unwrap()
                .level
                .pending
                .push(cmd.into());
            sv.tick(now);
        }
        let stood = sv.core.clients[0]
            .as_ref()
            .unwrap()
            .sim
            .as_ref()
            .unwrap()
            .origin();
        let release = frag_throw_cmd(20, st, frag);
        let run = UserCmd {
            server_time: release.server_time + 300,
            forward: 127,
            ..release
        };
        let c = sv.core.clients[0].as_mut().unwrap();
        c.level.pending.push(release.into());
        c.level.pending.push(run.into());
        sv.tick(now);
        let ran = sv.core.clients[0]
            .as_ref()
            .unwrap()
            .sim
            .as_ref()
            .unwrap()
            .origin();
        assert!(
            (glam::Vec3::from(ran) - glam::Vec3::from(stood)).length() > 30.0,
            "the run behind the release moved {stood:?} to {ran:?}"
        );
        let rt = sv.game.module.script.as_ref().unwrap();
        let (_, e) = rt
            .host
            .missiles
            .entities(sv.game.proto)
            .next()
            .expect("the release threw nothing");
        let traj = Trajectory::read(&e, sv.game.proto, Trajectory::POS);
        assert_eq!(traj.tr_time, sv.core.sv_time_ms - FRAME_MS);
        assert_eq!(
            [traj.base.x, traj.base.y],
            [stood[0].trunc(), stood[1].trunc()],
            "the grenade left from {:?}, not the release's {stood:?}",
            traj.base
        );
    }

    /// `player_die` runs inside the victim's own `G_TouchTriggers`, where
    /// `r.currentOrigin` is the snapped `s.pos.trBase` (combat doc 5.5).
    #[test]
    fn a_trigger_hurt_death_drops_and_clones_at_the_snapped_origin() {
        use vcod_common::net::msg::BUTTON_ATTACK;
        let rt = crate::game::script::ScriptRuntime::for_test_at(
            crate::game::script::CALLBACK_SETUP,
            "main() {}\n\
             CodeCallback_PlayerDamage(inflictor, attacker, damage, flags, mod, weapon, point, \
             dir, hitloc) { self finishPlayerDamage(inflictor, attacker, damage, flags, mod, \
             weapon, point, dir, hitloc); }\n\
             CodeCallback_PlayerKilled(inflictor, attacker, damage, mod, weapon, dir, hitloc) \
             { self dropItem(self getcurrentweapon()); body = self cloneplayer(); }\n",
        );
        let Some((mut sv, st, frag)) = last_frag_in_hand_under(rt) else {
            return;
        };
        sv.test_set_client_origin(0, [10.6, -20.3, 1.0]);
        let cook = |i: i32| UserCmd {
            server_time: st + 50 * (i + 1),
            weapon: frag as u8,
            buttons: BUTTON_ATTACK,
            ..NULL_USERCMD
        };
        fn sim(sv: &Server) -> &ClientSim {
            sv.core.clients[0].as_ref().unwrap().sim.as_ref().unwrap()
        }
        let mut i = 0;
        while sim(&sv).ps.grenade_time_left_ms == 0 {
            assert!(i < 60, "the pin never came out");
            sv.core.clients[0]
                .as_mut()
                .unwrap()
                .level
                .pending
                .push(cook(i).into());
            sv.replay_moves();
            i += 1;
        }
        let stood = sim(&sv).origin();
        assert!(
            stood[0].fract() != 0.0 && stood[1].fract() != 0.0,
            "the cook settled on the unit grid at {stood:?}"
        );
        let rt = sv.game.module.script.as_mut().unwrap();
        let hurt = rt.spawn_map_entity_for_test([0.0, 0.0, 0.0]);
        rt.register_hurt_for_test(
            hurt,
            crate::game::trigger::TriggerShape::boxed([-64.0, -64.0, -8.0], [64.0, 64.0, 64.0]),
            1000,
        );
        sv.core.clients[0]
            .as_mut()
            .unwrap()
            .level
            .pending
            .push(cook(i).into());
        sv.replay_moves();

        let snapped = glam::Vec3::from(stood).trunc();
        assert_eq!(snapped.truncate(), glam::Vec2::new(10.0, -20.0));
        let rt = sv.game.module.script.as_mut().unwrap();
        let (_, e) = rt
            .host
            .missiles
            .entities(sv.game.proto)
            .next()
            .expect("the death dropped no grenade");
        let traj = Trajectory::read(&e, sv.game.proto, Trajectory::POS);
        assert_eq!(
            traj.base,
            snapped + glam::Vec3::Z * 40.0,
            "the grenade left from {:?}, standing at {stood:?}",
            traj.base
        );
        let item = rt
            .host
            .ents
            .iter_inuse()
            .find(|(_, e)| e.item.is_some_and(|i| i.dropped))
            .map(|(id, _)| id)
            .expect("the killed callback dropped no weapon");
        let at = rt.entity_origin_of(item).unwrap();
        assert_eq!([at[0], at[1]], [snapped.x, snapped.y]);
        // `G_SetOrigin(body, self->r.currentOrigin)` (5.2): the corpse too.
        let (_, body) = rt.host.bodies.entities().next().expect("no corpse");
        let at = body.origin(sv.game.proto);
        assert_eq!([at[0], at[1]], [snapped.x, snapped.y]);
    }

    /// Over a wall 30 high it finds a standing player's two top probes and none
    /// of a crouched or prone one's (combat doc 14.3).
    #[test]
    fn a_script_s_blast_measures_a_player_in_his_stance() {
        use vcod_common::net::msg::{WBUTTON_CROUCH, WBUTTON_PRONE};
        let taken = |wbuttons: u8| {
            let now = Instant::now();
            let mut sv = Server::new(cfg(), now);
            let wall = [(
                glam::Vec3::new(60.0, -512.0, 0.0),
                glam::Vec3::new(70.0, 512.0, 30.0),
            )];
            sv.load_world(World {
                spawn: ([100.0, 0.0, 1.0], 0.0),
                ..World::bare(test_world(&wall))
            });
            let mut rt = crate::game::script::ScriptRuntime::for_test_at(
                crate::game::script::CALLBACK_SETUP,
                "main() {}\n\
                 boom() { self.took = 0; radiusDamage((0, 0, 8), 300, 30, 30); }\n\
                 CodeCallback_PlayerDamage(inflictor, attacker, damage, flags, mod, weapon, \
                 point, dir, hitloc) { self.took = damage; }\n",
            );
            rt.host.world = sv.game.world.clone();
            install_script(&mut sv, rt);
            let _nc = begun(&mut sv, now);
            sv.tick(now);
            sv.place_client(0, [100.0, 0.0, 1.0], 180.0);
            let rt = sv.game.module.script.as_mut().unwrap();
            rt.set_client_state_for_test(0, "playing");
            rt.host.clients[0].vitals.health = 100;
            for i in 1..=40 {
                let c = sv.core.clients[0].as_mut().unwrap();
                let cmd = UserCmd {
                    server_time: c.level.last_processed_st + 50,
                    wbuttons,
                    ..NULL_USERCMD
                };
                c.level.pending.push(cmd.into());
                if i == 40 {
                    let rt = sv.game.module.script.as_mut().unwrap();
                    let victim = rt.client_entity(0).unwrap();
                    rt.start_thread_for_test(victim, "boom");
                }
                sv.tick_frames(now, 1);
            }
            assert_eq!(sv.script_aborts(), Vec::<String>::new());
            let rt = sv.game.module.script.as_mut().unwrap();
            rt.client_field(0, "took")
        };
        assert_eq!(taken(0).as_deref(), Some("20"), "standing");
        assert_eq!(taken(WBUTTON_CROUCH).as_deref(), Some("0"), "crouched");
        assert_eq!(taken(WBUTTON_PRONE).as_deref(), Some("0"), "prone");
    }

    /// Behind the bot's back, 250 off, it is nothing to him.
    #[test]
    fn a_dropped_frag_is_known_only_once_noticed() {
        use vcod_common::net::msg::BUTTON_ATTACK;
        let rt = crate::game::script::ScriptRuntime::for_test_at(
            crate::game::script::CALLBACK_SETUP,
            "main() {}\n\
             CodeCallback_PlayerDamage(inflictor, attacker, damage, flags, mod, weapon, point, \
             dir, hitloc) { self finishPlayerDamage(inflictor, attacker, damage, flags, mod, \
             weapon, point, dir, hitloc); }\n",
        );
        let Some((mut sv, st, frag)) = last_frag_in_hand_under(rt) else {
            return;
        };
        let hold = |sv: &mut Server, i: i32| {
            let cook = UserCmd {
                server_time: st + 50 * (i + 1),
                weapon: frag as u8,
                buttons: BUTTON_ATTACK,
                ..NULL_USERCMD
            };
            let c = sv.core.clients[0].as_mut().unwrap();
            c.level.pending.push(cook.into());
            sv.replay_moves();
            let sim = sv.core.clients[0].as_ref().unwrap().sim.as_ref().unwrap();
            sim.ps.grenade_time_left_ms
        };
        let pin = (0..60).find(|&i| hold(&mut sv, i) > 0);
        let pin = pin.expect("the pin never came out");
        let rt = sv.game.module.script.as_mut().unwrap();
        let hurt = rt.spawn_map_entity_for_test([0.0, 0.0, 0.0]);
        let shape = crate::game::trigger::TriggerShape::boxed([-64.0; 3], [64.0; 3]);
        rt.register_hurt_for_test(hurt, shape, 1000);
        hold(&mut sv, pin + 1);
        let rt = sv.game.module.script.as_ref().unwrap();
        assert_eq!(rt.host.missiles.armed().count(), 1, "the death dropped it");
        // The looker is another client: the thrower's, moved to slot 1.
        sv.core.clients.swap(0, 1);
        let mut frags = |yaw: f32| {
            sv.place_client(1, [250.0, 0.0, 1.0], yaw);
            sv.bot_view(1, None).expect("a view").frags
        };
        assert_eq!(frags(0.0), [], "behind its back");
        assert!(matches!(frags(180.0)[..], [f] if !f.known), "in front");
    }

    /// The emptying of the ammo is queued with the weapon ops, in call order
    /// (cod11-gsc-object-model.md 20, "The spawn's memset and the weapon op queue").
    #[test]
    fn a_loadout_applied_before_the_spawn_pass_survives_it() {
        let rt = crate::game::script::ScriptRuntime::for_test_at(
            crate::game::script::CALLBACK_SETUP,
            "main() {}\n\
             CodeCallback_PlayerDamage(inflictor, attacker, damage, flags, mod, weapon, point, \
             dir, hitloc) { self spawn((400, 0, 64), (0, 0, 0)); \
             self setPlayerAngles((0, 90, 0)); self giveWeapon(\"fraggrenade_mp\"); }\n\
             again() { self setPlayerAngles((0, 90, 0)); self setOrigin((0, 0, 64)); \
             self linkTo(spawn(\"script_origin\", (0, 0, 64))); \
             self spawn((200, 0, 64), (0, 45, 0)); }\n",
        );
        let Some((mut sv, st, frag)) = last_frag_in_hand_under(rt) else {
            return;
        };
        let def = sv.game.module.weapon_table.get(frag).unwrap().clone();
        let rt = sv.game.module.script.as_mut().unwrap();
        let hurt = rt.spawn_map_entity_for_test([0.0, 0.0, 0.0]);
        rt.register_hurt_for_test(
            hurt,
            crate::game::trigger::TriggerShape::boxed([-64.0, -64.0, -8.0], [64.0, 64.0, 64.0]),
            10,
        );
        let cmd = UserCmd {
            server_time: st + 50,
            weapon: frag as u8,
            ..NULL_USERCMD
        };
        sv.core.clients[0]
            .as_mut()
            .unwrap()
            .level
            .pending
            .push(cmd.into());
        sv.replay_moves();
        fn sim(sv: &Server) -> &ClientSim {
            sv.core.clients[0].as_ref().unwrap().sim.as_ref().unwrap()
        }
        let full = def.clip_size as i16;
        assert_eq!(sim(&sv).ps.ammoclip[def.clip_index], full, "the give");
        assert_eq!(
            sv.game
                .module
                .script
                .as_ref()
                .unwrap()
                .host
                .client_spawns
                .len(),
            1
        );
        sv.tick(Instant::now() + Duration::from_millis(50));
        assert!(
            sv.game
                .module
                .script
                .as_ref()
                .unwrap()
                .host
                .client_spawns
                .is_empty()
        );
        let at = sim(&sv).origin();
        assert!(at[0] > 300.0, "no spawn ran: {at:?}");
        assert_eq!(sim(&sv).ps.ammoclip[def.clip_index], full, "emptied");
        let yaw = |sv: &Server| sim(sv).delta_angles()[1];
        assert_eq!(yaw(&sv), 0x4000, "the view set after the spawn");

        // What a thread queued ahead of the spawn goes with the old life, but for the bit.
        let bit = sim(&sv).teleport_bit();
        let rt = sv.game.module.script.as_mut().unwrap();
        let me = rt.client_entity(0).unwrap();
        rt.start_thread_for_test(me, "again");
        sv.tick(Instant::now() + Duration::from_millis(100));
        assert_eq!((sim(&sv).origin()[0], yaw(&sv)), (200.0, 0x2000));
        assert_eq!(sim(&sv).link_to, None);
        assert_eq!(sim(&sv).teleport_bit(), bit, "flipped twice");
    }

    /// The take happens once, at the cmd's touch.
    #[test]
    fn a_frag_given_back_in_the_frame_it_was_thrown_stays_held() {
        // The clients never spawn, so they are still G_InitGentity's "noclass".
        let script = "main() { \
               precacheitem(\"fraggrenade_mp\"); \
               while (1) { \
                 wait 0.05; \
                 g = getentarray(\"grenade\", \"classname\"); \
                 if (g.size > 0) { \
                   p = getentarray(\"noclass\", \"classname\"); \
                   p[0] giveweapon(\"fraggrenade_mp\"); \
                   logprint(\"regive\"); \
                   return; \
                 } \
               } \
             }";
        let Some((mut sv, st, frag)) = last_frag_in_hand(script) else {
            return;
        };
        let now = Instant::now();
        for i in 0..60 {
            let cmd = frag_throw_cmd(i, st, frag);
            sv.core.clients[0]
                .as_mut()
                .unwrap()
                .level
                .pending
                .push(cmd.into());
            sv.tick(now);
            if sv.script_log().iter().any(|l| l.trim() == "regive") {
                assert!(
                    sv.game.module.script.as_ref().unwrap().host.clients[0]
                        .weapons
                        .holds(frag),
                    "the frag the script gave back was taken again"
                );
                return;
            }
        }
        panic!("the script never saw the grenade");
    }

    /// The use key comes on the cmd whose move finished the switch, with both
    /// primaries full.
    #[test]
    fn a_grab_on_the_switch_cmd_swaps_out_the_new_weapon() {
        use vcod_common::net::msg::BUTTON_USE;
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.load_world(World {
            spawn: ([0.0, 0.0, 1.0], 0.0),
            ..World::bare(test_world(&[]))
        });
        install_script(
            &mut sv,
            crate::game::script::ScriptRuntime::for_test("main() {}"),
        );
        sv.game.module.weapon_table =
            Rc::new(crate::weapons::WeaponTable::load(&fs, &crate::defs::V1));
        let _nc = begun(&mut sv, now);
        sv.tick(now);
        sv.place_client(0, [0.0, 0.0, 1.0], 0.0);
        let index = |n| crate::defs::V1.weapon_index(n).unwrap();
        let (carbine, thompson, colt) = (
            index("m1carbine_mp"),
            index("thompson_mp"),
            index("colt_mp"),
        );
        let table = sv.game.module.weapon_table.clone();
        let mut held = crate::weapons::PlayerWeapons::default();
        for (w, slot) in [(carbine, 1), (thompson, 2), (colt, 3)] {
            held.give(w, slot);
        }
        held.current = colt as u8;
        let rt = sv.game.module.script.as_mut().unwrap();
        rt.host.weapons = table.clone();
        rt.host
            .precache_items_for_test(&["m1carbine_mp", "thompson_mp", "colt_mp"]);
        rt.host.clients[0].weapons = held;
        rt.host.clients[0].vitals = crate::game::host::Vitals {
            health: 100,
            max_health: 100,
            dead: false,
            takedamage: true,
        };
        let pf = rt.place_item("mpweapon_panzerfaust", [40.0, 0.0, 50.0], 0);
        let c = sv.core.clients[0].as_mut().unwrap();
        let sim = c.sim.as_mut().unwrap();
        sim.ps.weapons_held = held.held;
        sim.ps.weapon_slots = held.slots;
        sim.ps.weapon = colt as u8;
        for w in [carbine, thompson, colt] {
            let d = table.get(w).unwrap();
            sim.ps.ammoclip[d.clip_index] = d.clip_size as _;
            sim.ps.ammo[d.ammo_index] = d.max_ammo as _;
        }
        // One cmd long enough for the colt's putaway to end inside it.
        let cmd = UserCmd {
            server_time: c.level.last_processed_st + 1000,
            weapon: thompson as u8,
            buttons: BUTTON_USE,
            ..NULL_USERCMD
        };
        c.level.pending.push(cmd.into());
        sv.core.sv_time_ms = cmd.server_time;
        sv.replay_moves();
        let sim = sv.core.clients[0].as_ref().unwrap().sim.as_ref().unwrap();
        assert_eq!(sim.ps.weapon, thompson as u8, "the switch did not land");
        let rt = sv.game.module.script.as_mut().unwrap();
        assert!(rt.host.ents.get(pf).unwrap().item.unwrap().taken);
        let dropped: Vec<usize> = rt
            .host
            .ents
            .iter_inuse()
            .filter_map(|(_, e)| e.item.filter(|i| i.dropped).map(|i| i.index as usize))
            .collect();
        assert_eq!(dropped, vec![thompson]);
    }

    /// Slot 0 playing, a unit over a bare floor.
    fn playing_on_a_floor(now: Instant) -> Server {
        let mut sv = Server::new(cfg(), now);
        sv.load_world(World {
            spawn: ([0.0, 0.0, 1.0], 0.0),
            ..World::bare(test_world(&[]))
        });
        install_script(
            &mut sv,
            crate::game::script::ScriptRuntime::for_test("main() {}"),
        );
        let _nc = begun(&mut sv, now);
        sv.tick(now);
        sv.place_client(0, [0.0, 0.0, 1.0], 0.0);
        let rt = sv.game.module.script.as_mut().unwrap();
        rt.set_client_state_for_test(0, "playing");
        sv
    }

    /// `ClientEndFrame` stores `g_speed` in a 1.1 player's `ps.speed`
    /// (0x41100), and the wire carries it.
    #[test]
    fn a_player_runs_at_g_speed() {
        let now = Instant::now();
        let mut sv = playing_on_a_floor(now);
        sv.game
            .module
            .script
            .as_mut()
            .unwrap()
            .host
            .cvars
            .set("g_speed", "250.9");
        sv.tick(now + Duration::from_millis(50));
        let c = sv.core.clients[0].as_mut().unwrap();
        assert_eq!(c.sim.as_ref().unwrap().ps.speed, 250.0);
        let st = c.level.last_processed_st;
        for i in 1..=20 {
            let cmd = UserCmd {
                server_time: st + 50 * i,
                forward: 127,
                ..NULL_USERCMD
            };
            c.level.pending.push(cmd.into());
        }
        sv.replay_moves();
        let sim = sv.core.clients[0].as_ref().unwrap().sim.as_ref().unwrap();
        let h = sim.ps.velocity.truncate().length();
        assert!((h - 250.0).abs() < 1.0, "{h}");
        let w = sim.to_wire(&PROTOCOL_V1, 0, 0);
        assert_eq!(w.field_i32(&PROTOCOL_V1, "speed"), 250);
    }

    /// The trees of `_treefall_gmi.gsc`; the stop and the packed box are retail's on mp_foy
    /// (coduo-diff.md 22.4.1).
    #[test]
    fn a_model_a_script_made_solid_stops_a_man_on_foot() {
        use crate::game::script::{CALLBACK_SETUP, ScriptRuntime};
        const TREE: &str = r#"
            main() { level.tree = spawn("script_model", (100, 0, 0)); }
            stand() {
                level.tree setBounds((-6, -6, 0), (6, 6, 128));
                level.tree setContents(1);
            }
            fall() { level.tree setContents(0); }"#;
        let now = Instant::now();
        let p = &vcod_common::net::protocol::PROTOCOL_V22;
        let mut sv = Server::new(cfg(), now);
        sv.set_protocol(p);
        sv.load_world(World::bare(
            test_world(&[]).under(vcod_common::patch::Arith::Stored),
        ));
        let uo = &crate::game::profile::COD1_UO;
        install_script(
            &mut sv,
            ScriptRuntime::for_test_as(uo, CALLBACK_SETUP, TREE),
        );
        let _nc = begun(&mut sv, now);
        sv.tick(now);
        let mut ticks = 0;
        for (thread, solid, from, to) in [
            ("stand", 10486022, 10.0, Some(79.0)),
            ("stand", 10486022, 190.0, Some(121.0)),
            ("fall", 0, 10.0, None),
        ] {
            sv.place_client(
                0,
                [from, 0.0, 0.125],
                if from < 100.0 { 0.0 } else { 180.0 },
            );
            let rt = sv.game.module.script.as_mut().unwrap();
            rt.set_client_state_for_test(0, "playing");
            let me = rt.client_entity(0).unwrap();
            rt.start_thread_for_test(me, thread);
            for _ in 0..30 {
                ticks += 1;
                let c = sv.core.clients[0].as_mut().unwrap();
                let cmd = UserCmd {
                    server_time: c.level.last_processed_st + 50,
                    forward: 127,
                    ..NULL_USERCMD
                };
                c.level.pending.push(cmd.into());
                sv.tick(now + Duration::from_millis(50 * ticks));
            }
            let sim = sv.core.clients[0].as_ref().unwrap().sim.as_ref().unwrap();
            let x = sim.ps.origin.x;
            match to {
                Some(to) => assert!((x - to).abs() < 0.2, "{thread} from {from}: {x}"),
                None => assert!(x > 200.0, "{thread}: {x}"),
            }
            let f = sv.build_world_frame();
            let tree = f.culled.values().find(|e| e.wire.origin(p)[0] == 100.0);
            let sent = tree.map(|e| e.wire.field_i32(p, "solid"));
            assert_eq!(sent, Some(solid), "{thread}");
            let set: Vec<_> = f.set_bounds.into_values().collect();
            assert_eq!(set, [([-6.0, -6.0, 0.0], [6.0, 6.0, 128.0])], "{thread}");
        }
    }

    /// Past `MAX_CMDS_PER_TICK` only the newest cmd runs and covers the dropped
    /// span once.
    #[test]
    fn a_cmd_flood_runs_no_faster_than_real_time() {
        let run = |per_tick: i32| {
            let now = Instant::now();
            let mut sv = playing_on_a_floor(now);
            sv.tick(now + Duration::from_millis(50));
            let st = sv.core.clients[0].as_ref().unwrap().level.last_processed_st;
            let start = sv.core.clients[0]
                .as_ref()
                .unwrap()
                .sim
                .as_ref()
                .unwrap()
                .ps
                .origin;
            let step = FRAME_MS / per_tick;
            for tick in 1..=40 {
                let c = sv.core.clients[0].as_mut().unwrap();
                let newest = st + FRAME_MS * tick;
                for j in (0..per_tick).rev() {
                    let cmd = UserCmd {
                        server_time: newest - step * j,
                        forward: 127,
                        ..NULL_USERCMD
                    };
                    c.level.pending.push(cmd.into());
                }
                sv.tick(now + Duration::from_millis(50 + 50 * tick as u64));
                let c = sv.core.clients[0].as_ref().unwrap();
                assert_eq!(
                    c.level.last_processed_st, newest,
                    "{per_tick} a tick, tick {tick}"
                );
            }
            let sim = sv.core.clients[0].as_ref().unwrap().sim.as_ref().unwrap();
            (sim.ps.origin - start).truncate().length()
        };
        let (honest, flood) = (run(25), run(50));
        assert!(honest > 300.0, "{honest}");
        assert!(flood <= honest + 1.0, "flood {flood} against {honest}");
    }

    /// `ClientEndFrame` stores `(int)g_gravity` in `ps.gravity` (0x410aa;
    /// cod15-movement.md, "ps.gravity"): at 400 a jump stays up `sqrt 2` times as long.
    #[test]
    fn a_player_jumps_at_g_gravity() {
        let airtime = |gravity: &str| {
            let now = Instant::now();
            let mut sv = playing_on_a_floor(now);
            sv.place_client(0, [0.0, 0.0, 0.125], 0.0);
            sv.game
                .module
                .script
                .as_mut()
                .unwrap()
                .host
                .cvars
                .set("g_gravity", gravity);
            sv.tick(now + Duration::from_millis(50));
            let st = sv.core.clients[0].as_ref().unwrap().level.last_processed_st;
            let mut top = 0.0f32;
            for i in 1..=60 {
                sv.core.clients[0].as_mut().unwrap().level.pending.push(
                    UserCmd {
                        server_time: st + 50 * i,
                        up: if i == 1 { 127 } else { 0 },
                        ..NULL_USERCMD
                    }
                    .into(),
                );
                sv.tick(now + Duration::from_millis(50 + 50 * i as u64));
                let sim = sv.core.clients[0].as_ref().unwrap().sim.as_ref().unwrap();
                top = top.max(sim.ps.origin.z);
                if i > 1 && sim.ps.on_ground {
                    let w = sim.to_wire(&PROTOCOL_V1, 0, 0);
                    return (w.field_i32(&PROTOCOL_V1, "gravity"), top, 50 * i);
                }
            }
            panic!("no landing at g_gravity {gravity}");
        };
        let (stock, light) = (airtime("800"), airtime("400.7"));
        assert_eq!((stock.0, light.0), (800, 400));
        assert!((light.1 - stock.1).abs() < 1.5, "{light:?} vs {stock:?}");
        let ratio = light.2 as f32 / stock.2 as f32;
        assert!((ratio - 2f32.sqrt()).abs() < 0.1, "{light:?} vs {stock:?}");
    }

    #[test]
    fn a_walk_over_pickup_lands_before_the_next_cmd() {
        use vcod_common::net::msg::BUTTON_ATTACK;
        use vcod_common::pmove::weapon::EV_FIRE_WEAPON;
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.load_world(World {
            spawn: ([0.0, 0.0, 1.0], 0.0),
            ..World::bare(test_world(&[]))
        });
        install_script(
            &mut sv,
            crate::game::script::ScriptRuntime::for_test("main() {}"),
        );
        sv.game.module.weapon_table =
            Rc::new(crate::weapons::WeaponTable::load(&fs, &crate::defs::V1));
        let _nc = begun(&mut sv, now);
        sv.tick(now);
        sv.place_client(0, [0.0, 0.0, 1.0], 0.0);
        let carbine = crate::defs::V1.weapon_index("m1carbine_mp").unwrap();
        let def = sv.game.module.weapon_table.get(carbine).unwrap().clone();
        let mut held = crate::weapons::PlayerWeapons::default();
        held.give(carbine, sv.game.module.weapon_table.slot(carbine));
        held.current = carbine as u8;
        let rt = sv.game.module.script.as_mut().unwrap();
        rt.host.weapons = sv.game.module.weapon_table.clone();
        rt.host.precache_items_for_test(&["fraggrenade_mp"]);
        rt.host.clients[0].weapons = held;
        rt.host.clients[0].vitals = crate::game::host::Vitals {
            health: 100,
            max_health: 100,
            dead: false,
            takedamage: true,
        };
        rt.place_item("mpweapon_m1carbine", [0.0, 0.0, 1.0], 20);
        let c = sv.core.clients[0].as_mut().unwrap();
        let sim = c.sim.as_mut().unwrap();
        sim.ps.weapons_held = held.held;
        sim.ps.weapon_slots = held.slots;
        sim.ps.weapon = carbine as u8;
        sim.ps.ammoclip[def.clip_index] = def.clip_size as _;
        sim.ps.ammo[def.ammo_index] = 10;
        let st = c.level.last_processed_st;
        for (i, buttons) in [0, BUTTON_ATTACK].into_iter().enumerate() {
            let cmd = UserCmd {
                server_time: st + 50 * (i as i32 + 1),
                weapon: carbine as u8,
                buttons,
                ..NULL_USERCMD
            };
            c.level.pending.push(cmd.into());
        }
        sv.replay_moves();
        let sim = sv.core.clients[0].as_ref().unwrap().sim.as_ref().unwrap();
        assert_eq!(sim.ps.ammo[def.ammo_index], 30, "the grab's ammo");
        let ring = sim.ring;
        let drained: Vec<i32> = (0..ring.seq)
            .map(|i| ring.events[(i & 3) as usize])
            .collect();
        assert_eq!(
            drained,
            vec![crate::game::pickup::EV_AMMO_PICKUP, EV_FIRE_WEAPON],
            "the grab's event ahead of the shot behind it"
        );
    }

    /// `ClientThink_real` writes the view's yaw with pitch and roll 0 after
    /// every cmd (cod11-gsc-object-model.md 23.6); `getPlant` reads it.
    #[test]
    fn a_player_s_angles_field_carries_its_view_yaw() {
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        install_script(
            &mut sv,
            crate::game::script::ScriptRuntime::for_test("main() {}"),
        );
        let mut nc = begun(&mut sv, now);
        sv.tick(now);
        sv.place_client(0, [0.0, 0.0, 64.0], 90.0);
        // Pitch 22.5 down, yaw 45 on the wire; the placed spawn's delta
        // turns the yaw into 135.
        let ack = nc.incoming_sequence as i32;
        let cmd = UserCmd {
            server_time: 100,
            angles: [4096, 8192, 0],
            ..Default::default()
        };
        let pkt = nc
            .build_out(
                i32::from(sv.game.server_id),
                ack,
                0,
                &move_ops(sv.core.checksum_feed, ack, cmd),
                &Huffman::new(),
            )
            .unwrap()
            .concat();
        sv.handle_packet(addr(5), &pkt, now);
        sv.tick(now + Duration::from_millis(50));
        let rt = sv.game.module.script.as_mut().unwrap();
        let ent = rt.client_entity(0).expect("client 0 has an entity");
        assert_eq!(rt.field_str(ent, "angles"), "(0.00, 135.00, 0.00)");
    }

    /// Stock `_minefields.gsc` waits .5 and then `randomFloat(.5)`; a `wait`
    /// wakes on the first frame past its deadline. The draws must differ too.
    #[test]
    fn the_minefield_kill_delay_is_half_to_one_second() {
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        // The clients never spawn, so they are still G_InitGentity's "noclass".
        install_script(
            &mut sv,
            crate::game::script::ScriptRuntime::for_test(
                "main() { \
                   while (1) { \
                     wait 0.05; \
                     players = getentarray(\"noclass\", \"classname\"); \
                     if (players.size > 0) { \
                       for (i = 0; i < 6; i++) { players[0] mine(); } \
                       return; \
                     } \
                   } \
                 } \
                 mine() { \
                   self playsound(\"minefield_click\"); \
                   logprint(\"click\"); \
                   wait(.5); \
                   wait(randomFloat(.5)); \
                   logprint(\"boom\"); \
                 }",
            ),
        );
        let _nc = begun(&mut sv, now);

        let mut drained = sv.script_log().len();
        let mut click: Option<i32> = None;
        let mut gaps: Vec<i32> = Vec::new();
        for frame in 0..200 {
            sv.tick(now);
            for line in &sv.script_log()[drained..] {
                match line.trim() {
                    "click" => click = Some(frame),
                    "boom" => gaps.push((frame - click.take().expect("a click first")) * FRAME_MS),
                    _ => {}
                }
            }
            drained = sv.script_log().len();
        }

        assert_eq!(gaps.len(), 6, "six kills ran to the blast");
        for gap in &gaps {
            assert!(
                (500..=1000 + FRAME_MS).contains(gap),
                "a kill waited {gap} ms; the stock script waits 500 to 1000, \
                 plus at most one frame of wake quantization. All: {gaps:?}"
            );
        }
        assert!(
            gaps.iter().any(|g| *g != gaps[0]),
            "every draw was {} ms, so randomFloat is not drawing",
            gaps[0]
        );
    }

    /// `ClientSpawn` reads `lastUsercmd` back ahead of `SetClientViewAngle`: a
    /// client that looked somewhere when it entered keeps that view.
    #[test]
    fn entry_takes_delta_angles_from_the_entering_cmd() {
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.load_world(World {
            spawn: ([0.0, 0.0, 64.0], 90.0),
            ..World::bare(test_world(&[]))
        });
        let mut nc = active(&mut sv, now);

        // Pitch 22.5 degrees, yaw 45: a client that looked around on the
        // loading screen before its first cmd went out.
        let entering = UserCmd {
            server_time: 50,
            angles: [4096, 8192, 0],
            ..Default::default()
        };
        let ack = nc.incoming_sequence as i32;
        sv.handle_packet(
            addr(5),
            &nc.build_out(
                0x10,
                ack,
                0,
                &move_ops(sv.core.checksum_feed, ack, entering),
                &Huffman::new(),
            )
            .unwrap()
            .concat(),
            now,
        );

        let mut ring = SnapshotRing::new();
        let s = latest_snapshot(&mut sv, &mut nc, &mut ring, now);
        let p = &PROTOCOL_V1;
        // `ANGLE2SHORT(90) - cmd.angles[1]` on the yaw, `-cmd.angles[i]` on
        // the other two, all as the 16-bit wire words the field carries.
        assert_eq!(s.ps.field_i32(p, "delta_angles[0]"), -4096 & 0xffff);
        assert_eq!(s.ps.field_i32(p, "delta_angles[1]"), 16_384 - 8192);
        assert_eq!(s.ps.field_i32(p, "delta_angles[2]"), 0);
    }

    /// A UO server heartbeats UO's master unless `sv_master1` says otherwise.
    #[test]
    fn sv_master1_defaults_to_the_protocols_master() {
        let t = Instant::now();
        let mut sv = Server::new(cfg(), t);
        sv.set_protocol(&PROTOCOL_V22);
        assert_eq!(sv.core.masters.name(0), "master.cod.pm");
        sv.set_cvar("sv_master1", "127.0.0.1");
        sv.set_protocol(&PROTOCOL_V22);
        assert_eq!(sv.core.masters.name(0), "127.0.0.1");
    }

    #[test]
    fn dedicated_2_heartbeats_and_flatlines() {
        let t = Instant::now();
        let mut sv = Server::new(cfg(), t);
        sv.set_master_resolver(local_master);
        let beats = |sv: &mut Server| -> Vec<String> {
            sv.take_outgoing()
                .into_iter()
                .filter(|(to, _)| *to == addr(crate::master::DEFAULT_MASTER.port))
                .map(|(_, p)| vcod_common::text::latin1(&p[4..]))
                .collect()
        };
        sv.tick(t);
        assert!(beats(&mut sv).is_empty(), "dedicated 1 stays quiet");
        sv.set_cvar("dedicated", "2");
        sv.tick(t);
        sv.core.masters.settle();
        sv.tick(t);
        assert_eq!(beats(&mut sv), ["heartbeat COD-1\n"]);
        sv.tick(t);
        assert!(beats(&mut sv).is_empty());
        // One packet a second to a master: the beat a new client forces
        // waits that out.
        let _ = connected(&mut sv, addr(5), t);
        sv.tick(t);
        assert!(beats(&mut sv).is_empty());
        sv.push_console("heartbeat");
        sv.tick_frames(t, 20);
        assert_eq!(beats(&mut sv), ["heartbeat COD-1\n"]);
        sv.tick_frames(t, 20);
        sv.push_console("quit");
        sv.tick(t);
        assert_eq!(beats(&mut sv), ["heartbeat flatline\n"]);
        assert!(sv.quit_requested());
    }

    /// A `statusResponse` with the last tokenized line's argument as `challenge`
    /// (coduo-diff.md 25); 1.1 never sends one. The first waits out the heartbeat's second.
    #[test]
    fn uo_pushes_a_status_to_the_master_every_ten_minutes() {
        // The svs times of the statuses `master` got over `frames` frames.
        fn statuses(sv: &mut Server, master: SocketAddr, frames: u32) -> Vec<(i32, String)> {
            let mut got = Vec::new();
            for _ in 0..frames {
                sv.tick_frames(Instant::now(), 1);
                for (to, p) in sv.take_outgoing() {
                    if to == master && p[4..].starts_with(b"statusResponse") {
                        let text = vcod_common::text::latin1(&p[4..]);
                        got.push((sv.svs_time_ms(), text));
                    }
                }
            }
            got
        }
        let t = Instant::now();
        let mut sv = Server::new(cfg(), t);
        sv.set_protocol(&PROTOCOL_V22);
        sv.set_cvar("sv_master1", "127.0.0.1");
        sv.set_cvar("dedicated", "2");
        let master = addr(vcod_common::net::master::UO_MASTER.port);
        assert!(
            statuses(&mut sv, master, 1).is_empty(),
            "held behind the heartbeat"
        );
        sv.handle_packet(master, &oob("getinfo 4711"), t);
        let mut got = statuses(&mut sv, master, 20);
        for eve in 1..=2 {
            // Two seconds early, so the overdue heartbeat's packet is out of the status's way.
            sv.core.sv_time_ms = eve * crate::master::STATUS_MS - 2000;
            got.extend(statuses(&mut sv, master, 50));
        }
        let at: Vec<i32> = got.iter().map(|(ms, _)| *ms).collect();
        assert_eq!(at, [1050, 600_050, 1_200_050]);
        let info = got[0].1.lines().nth(1).unwrap();
        assert_eq!(
            vcod_common::net::info_value_for_key(info, "challenge"),
            Some("4711")
        );

        let mut v1 = Server::new(cfg(), t);
        v1.set_cvar("sv_master1", "127.0.0.1");
        v1.set_cvar("dedicated", "2");
        let master = addr(crate::master::DEFAULT_MASTER.port);
        assert!(
            statuses(&mut v1, master, 40).is_empty(),
            "1.1 has no status timer"
        );
    }
}
