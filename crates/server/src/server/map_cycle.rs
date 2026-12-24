//! `spawn_server`, `map_restart`, the settle frames and the baselines.

use super::*;

/// What `G_ShutdownGame(1)` and `G_InitGame` print on a restart ahead of
/// the spawn (handshake doc, "Console commands over rcon"); the rest is
/// [`game_init_tail`].
fn restart_game_banner(p: &Cod1Wire) -> String {
    format!("==== RestartGame ====\n{}", game_init_head(p))
}

/// `G_InitGame`'s lines ahead of the spawn, the game module's name and
/// date being 1.1's, 1.5b's or UO's (their startup logs).
fn game_init_head(p: &Cod1Wire) -> String {
    let (name, date) = match p.transport.version {
        6 => ("Call of Duty", "Nov 15 2004"),
        22 => ("CoD:United Offensive", "Feb 10 2005"),
        _ => ("main", "Nov 13 2003"),
    };
    format!(
        "------- Game Initialization -------\n\
         gamename: {name}\n\
         gamedate: {date}\n"
    )
}

/// `G_FindTeams`' line after the spawn (0x4faff), then `G_InitGame`'s
/// closing dashes ahead of the scripts (0x4fe40).
fn game_init_tail((teams, members): (u32, u32)) -> String {
    format!(
        "{teams} teams with {members} entities\n\
         -----------------------------------\n"
    )
}

/// What a `map` load prints after the outgoing game's `==== ShutdownGame
/// ====`: `SV_SpawnServer`'s two lines and `FS_Startup`'s search path, each
/// directory after its paks, highest first, the `localized_*` paks last
/// (handshake doc, "Console commands over rcon"). vcod has no hunk and
/// loads no module, so retail's `Hunk_Clear` and `Sys_LoadDll` lines have
/// no counterpart.
fn spawn_server_banner(map: &str, fs: &vcod_common::pk3::Pk3Fs) -> String {
    let paks: Vec<_> = fs.paks().collect();
    let mut total = 0;
    let mut line = |pak: &vcod_common::pk3::PakInfo| {
        let n = vcod_common::pak_checksum::entry_count(&pak.path).unwrap_or(0);
        total += n;
        format!("{} ({n} files)\n", pak.path.display())
    };
    let mut out = format!(
        "------ Server Initialization ------\nServer: {map}\n\
         ----- FS_Startup -----\nCurrent search path:\n"
    );
    let in_dir = |pak: &&&vcod_common::pk3::PakInfo, dir: &std::path::Path, loc: bool| {
        pak.localized == loc && pak.path.parent() == Some(dir)
    };
    for dir in fs.dirs().iter().rev() {
        for pak in paks.iter().filter(|p| in_dir(p, dir, false)) {
            out.push_str(&line(pak));
        }
        out.push_str(&format!("{}\n", dir.display()));
    }
    for dir in fs.dirs().iter().rev() {
        for pak in paks.iter().filter(|p| in_dir(p, dir, true)) {
            out.push_str(&line(pak));
        }
    }
    out.push_str(&format!(
        "\nFile Handles:\n----------------------\n{total} files in pk3 files\n"
    ));
    out
}

impl Server {
    /// `G_FindTeams`' counts for the level loaded last, `(0, 0)` with none.
    pub(super) fn team_counts(&self) -> (u32, u32) {
        self.game
            .module
            .script
            .as_ref()
            .map_or((0, 0), |rt| rt.host.team_counts)
    }

    /// `SV_SpawnServer` (docs/research/cod11-map-cycle.md, section 3), in the
    /// order that list numbers. No gamestate is pushed: every client is
    /// demoted to `CS_CONNECTED` and pulls one off the high-nibble branch of
    /// `handle_client_packet` on its next message (section 3.1).
    ///
    /// The bsp is parsed and the map's script looked for before anything is
    /// torn down, so a `map` naming a map the paks do not have, or a
    /// single-player one, leaves the level that is serving alone
    /// ([`LoadFailure::KeptLevel`]); the script load past the teardown has no
    /// such way back and is [`LoadFailure::Gone`]. A static model with no name
    /// or at scale 0, on which retail drops the level at step 15 and idles, is
    /// refused ahead of the teardown too.
    /// Retail's 250 ms sleep of step 4 has no counterpart here: this runs
    /// inside a tick that owns the whole server, and sleeping would only
    /// delay the same work.
    pub fn spawn_server(&mut self, map: &str) -> Result<(), LoadFailure> {
        let kept = |e: anyhow::Error| LoadFailure::KeptLevel(e);
        let fs = self
            .game
            .fs
            .clone()
            .ok_or_else(|| kept(anyhow::anyhow!("no paks are mounted")))?;
        // Step 15's `CM_LoadMap`, pulled ahead of the teardown, and with it
        // step 9's `FS_ClearPakReferences`.
        fs.clear_references();
        let bsp = vcod_common::mapworld::find(&*fs, map).map_err(kept)?;
        let script = format!("maps/mp/{}", map.to_ascii_lowercase());
        let overlaid = (self.game.module.script_overlay.as_ref())
            .is_some_and(|(p, _)| p.eq_ignore_ascii_case(&script));
        if !overlaid && !fs.contains(&format!("{script}.gsc")) {
            return Err(kept(anyhow::anyhow!("{script}.gsc is not in the paks")));
        }
        // `CM_LoadMap`'s last pass drops the load on a static model with no
        // name or a scale axis at 0 (xmodel-v14-format.md 5.3.2.1, 5.3.2.3).
        if let Some(e) =
            vcod_common::props::static_model_error(&bsp.entities, self.game.proto.is_uo())
        {
            return Err(kept(anyhow::Error::msg(e)));
        }
        let mut world = World::try_from_bsp(&bsp, Some(&*fs)).map_err(kept)?;

        self.adopt_script_gametype();
        // Step 2: the flag is read off the outgoing level and handed to the
        // incoming one's `G_InitGame`, along with the two tables it decides
        // the fate of.
        let (save_persist, carry) = self.lift_persistence();
        if save_persist && self.v15() {
            self.drop_pending_gametype();
        }
        // Step 3: every client whose state is `CS_PRIMED` or above, which is
        // every one that has a gamestate to be told is stale.
        let text = format!("loadingnewmap\n{map}\n{}", self.game.cfg.gametype);
        let told: Vec<SocketAddr> = self
            .core
            .clients
            .iter()
            .flatten()
            .filter(|c| c.state != ClientState::Connected)
            .map(|c| c.link.addr)
            .collect();
        for addr in told {
            self.send_oob(addr, &text);
        }
        // Step 5: the game module is unloaded, its object table with it, and
        // step 8's `memset(&sv, 0, ...)` takes everything the level queued.
        self.shutdown_game_log();
        if self.game.module.script.is_some() {
            self.print("==== ShutdownGame ====\n");
        }
        self.game.module.script = None;
        self.game.module.pending_explosions.clear();
        self.game.module.weapon_changes.clear();
        // Step 9.
        self.core.checksum_feed = (self.rand() << 16) ^ self.rand() ^ self.core.sv_time_ms;
        // Step 11.
        self.change_max_clients();
        // Step 13.
        self.game.snap_flag_server_bit ^= console::SNAPFLAG_SERVERCOUNT;
        // Step 15's `Cvar_Set("mapname", ...)` and the collision with it.
        self.game.cfg.map = map.to_string();
        world
            .collision
            .set_source(fs.map_checksum(map).unwrap_or(0));
        self.load_world(world);
        // Step 16, then steps 7 and 10 with step 24 folded in: the table is
        // rebuilt empty around the serverinfo and systeminfo the new id
        // belongs in, which is where the client reads the id back from.
        self.game.server_id = console::next_map_id(self.game.server_id);
        self.core.configstrings = configstrings::static_configstrings(
            &self.game.cfg,
            self.game.server_id,
            self.game.module.fall_heights,
            self.game.cheats,
            &self.game.paks,
            self.systeminfo_v6().as_deref(),
            self.game.proto,
        );
        self.core.configstrings[CS_SERVERINFO] = self.serverinfo().to_string();
        self.print(&spawn_server_banner(map, &fs));
        self.print(&game_init_head(self.game.proto));
        // Step 19. Past the teardown: a failure here leaves no level.
        self.load_scripts_with(fs, None, carry, save_persist)
            .map_err(LoadFailure::Gone)?;
        self.print(&game_init_tail(self.team_counts()));
        // Step 20. Every client here is `CS_CONNECTED` and pulls the whole
        // table in the gamestate it asks for, so the diff has nothing to say
        // about a level boundary (the restart path re-syncs the same way).
        self.settle_frames();
        // Step 21.
        self.rebuild_baselines();
        // Step 22, after the settle frames and the baselines: `ClientConnect`
        // again for everyone still on a netchan, then back to `CS_CONNECTED`.
        // A denial drops the client (0x808a76f).
        for slot in 0..self.core.clients.len() {
            let Some(c) = self.core.clients[slot].as_ref() else {
                continue;
            };
            if self.password_denied(&c.link.userinfo, c.is_bot) {
                self.drop_client(slot, "GAME_INVALIDPASSWORD");
                continue;
            }
            let Some(c) = self.core.clients[slot].as_mut() else {
                continue;
            };
            let name = c.name.clone();
            c.reset_for_level();
            if let Some(rt) = self.game.module.script.as_mut() {
                rt.reconnect_client(slot, name);
            }
        }
        // Step 24 proper: configstring 0 again from the table the scripts
        // and settle frames left, so a `setCvar` of a serverinfo cvar in the
        // level's init is in the gamestate.
        self.flush_serverinfo();
        self.game.last_spawn_tick = Some(self.svs_time_ms());
        log::info!(
            "map {map} ({}), serverId {:#04x}, {} clients kept",
            self.game.cfg.gametype,
            self.game.server_id,
            self.client_count()
        );
        // The masters hear of the new map on the next frame (0x808a915).
        self.core.masters.force();
        Ok(())
    }

    /// `SV_ChangeMaxClients` (1.1d 0x8089f04, map-cycle doc 3 step 11): the
    /// slots `sv_maxclients` waits with, 64 at most and never under the
    /// highest slot in use, which the cvar is then raised to. So no client
    /// is cut. A zombie holds its slot too, which retail frees with the
    /// drop's reason still unsent.
    pub(super) fn change_max_clients(&mut self) {
        let held = |slots: &[Option<Client>]| slots.iter().rposition(Option::is_some);
        let count = held(&self.core.clients)
            .max(held(&self.game.zombies))
            .map_or(1, |i| i + 1);
        let waiting = self.pending_cvar("sv_maxclients", &self.game.cfg.max_clients.to_string());
        let waiting = vcod_common::text::atoi(&waiting);
        let n = waiting.clamp(count as i32, MAX_CLIENTS as i32);
        self.core.clients.resize_with(n as usize, || None);
        self.game.zombies.resize_with(n as usize, || None);
        self.game.cfg.max_clients = n as usize;
        if n != waiting {
            self.set_cvar("sv_maxclients", &n.to_string());
        }
    }

    /// What the outgoing level asked to keep and the two tables it names
    /// (map-cycle doc, section 1). Also stashes its cvar table, which is
    /// process-global on retail and outlives both boundaries whatever
    /// `savePersist` says. `false` and an empty carry when no level is
    /// running.
    pub(super) fn lift_persistence(&mut self) -> (bool, crate::game::script::Carry) {
        let Some(rt) = self.game.module.script.as_ref() else {
            return (false, crate::game::script::Carry::default());
        };
        self.game.carried_cvars = Some(rt.cvars().clone());
        (rt.host.save_persist, rt.take_carry())
    }

    /// 1.5's and UO's `Cvar_Set("g_gametype", sv.gametype)` when the outgoing
    /// level keeps its persistence, in `SV_MapRestart_f` and `SV_SpawnServer`
    /// alike (map-cycle doc 5.5.1): a `g_gametype` set since the level loaded
    /// is dropped. 1.1 has no such write and keeps it for the next load.
    fn drop_pending_gametype(&mut self) {
        let Some(loaded) = self.game.level_cvars.as_ref().map(|(g, _)| g.clone()) else {
            return;
        };
        if self.pending_cvar("g_gametype", &self.game.cfg.gametype) != loaded {
            self.force_gametype(&loaded);
        }
    }

    /// `SV_MapRestart_f` (map-cycle doc, section 4), in the order that
    /// numbered list. The level is re-inited in place: no gamestate, the
    /// netchan and both reliable rings kept, and only a client that was
    /// already `CS_ACTIVE` re-entered (step 11); a `CS_PRIMED` one is
    /// promoted later by its own next message (4.4).
    pub fn map_restart(&mut self) -> Result<(), LoadFailure> {
        self.adopt_script_gametype();
        // Step 1: a second restart in one frame, or one straight after a
        // spawn, is a no-op. 1.5 and UO test it after step 3 (doc 5.5.1).
        let same_frame = self.game.last_spawn_tick == Some(self.svs_time_ms());
        if same_frame && !self.v15() {
            return Ok(());
        }
        // Step 2.
        if self.game.module.script.is_none() {
            log::info!("Server is not running.");
            return Ok(());
        }
        let Some(fs) = self.game.fs.clone() else {
            return Err(LoadFailure::KeptLevel(anyhow::anyhow!(
                "no paks are mounted"
            )));
        };
        self.reset_timescale();
        let live = self.live_gametype();
        let pending = self.pending_cvar("g_gametype", &self.game.cfg.gametype);
        // 1.5's and UO's `Cvar_Get` takes a console `set` out of the latch
        // (doc 5.5.1 step 3).
        if self.v15() && pending != live {
            self.force_gametype(&pending);
        }
        // Step 3: the escalation. A level that asked to keep its
        // persistence gets the in-place restart even across one of these.
        let save_persist = self
            .game
            .module
            .script
            .as_ref()
            .is_some_and(|rt| rt.host.save_persist);
        if save_persist {
            if self.v15() {
                self.drop_pending_gametype();
            }
        } else {
            // `strcasecmp` on every build: 1.1d of the latch against the live
            // value (0x8083e50), 1.5b and UO of the loaded gametype against
            // the live one after step 3 (0x80877e9, 0x80883d4).
            let gametype_changed = if self.v15() {
                self.game
                    .level_cvars
                    .as_ref()
                    .is_some_and(|(loaded, _)| !loaded.eq_ignore_ascii_case(&pending))
            } else {
                !pending.eq_ignore_ascii_case(&live)
            };
            let changed = if gametype_changed {
                Some("g_gametype")
            } else {
                self.game
                    .level_cvars
                    .as_ref()
                    .filter(|(_, max_clients)| {
                        *max_clients
                            != self.pending_cvar(
                                "sv_maxclients",
                                &self.game.cfg.max_clients.to_string(),
                            )
                    })
                    .map(|_| "sv_maxclients")
            };
            if let Some(name) = changed {
                log::info!("{name} variable change -- restarting.");
                let map = self.game.cfg.map.clone();
                return self.spawn_server(&map);
            }
        }
        if same_frame {
            return Ok(());
        }
        // The `g_gametype` the incoming level's table starts with. 1.5 and
        // UO store it lower case and write it back (doc 5.5.1 step 8). 1.1
        // has no such store, and a restart that re-registers the cvars takes
        // the latch; a persisting one leaves it waiting.
        let cvar = if self.v15() {
            let pending = self.pending_cvar("g_gametype", &self.game.cfg.gametype);
            let lower = pending.to_ascii_lowercase();
            if lower != pending {
                self.force_gametype(&lower);
            }
            lower
        } else if save_persist {
            live.clone()
        } else {
            pending
        };
        // `G_InitGame` skips `G_RegisterCvars` under a persisting restart
        // and loads by the game's copy, which a `setCvar` since the last game
        // frame has not reached. Only 1.1 models that: 1.5 and UO usually
        // have a frame in between and load the live value, taken before the
        // write-back above (doc 5.5.2).
        let script = match (save_persist, self.v15()) {
            (false, _) => cvar.clone(),
            (true, true) => live,
            (true, false) => self.game.gametype_copy.clone().unwrap_or(live),
        };
        let (_, carry) = self.lift_persistence();
        // What every client holds of the table, which the incoming level's
        // writes are measured against below.
        let held = self.core.sent_configstrings.clone();
        // Step 4's six counters: what this level queued and nothing else,
        // since a restart keeps the map and its collision.
        self.game.module.pending_explosions.clear();
        self.game.module.weapon_changes.clear();
        self.game.snap_flag_server_bit ^= console::SNAPFLAG_SERVERCOUNT;
        // Step 5: only the low nibble moves.
        self.game.server_id = console::next_restart_id(self.game.server_id);
        // `sv.core.configstrings` survives a restart: only a spawn clears it, so
        // every slot the outgoing level allocated keeps its index and its
        // text, and the incoming level's `G_ModelIndex` finds the same slot
        // (map-cycle doc, 4.6). The static slots are rebuilt around the new
        // id on top; 4.3 is what carries slot 1 to a client that already
        // has a gamestate.
        for (i, s) in configstrings::static_configstrings(
            &self.game.cfg,
            self.game.server_id,
            self.game.module.fall_heights,
            self.game.cheats,
            &self.game.paks,
            self.systeminfo_v6().as_deref(),
            self.game.proto,
        )
        .into_iter()
        .enumerate()
        {
            if !s.is_empty() {
                self.core.configstrings[i] = s;
            }
        }
        self.core.configstrings[CS_SERVERINFO] = self.serverinfo().to_string();
        // Step 7: `SV_RestartGameProgs(savePersist)`. Past the teardown: the
        // outgoing level's script is gone and a failure here leaves none.
        self.print(&restart_game_banner(self.game.proto));
        let p = crate::tick_profile::phase("console/map_restart/load");
        self.load_scripts_with(
            fs,
            Some(super::level::RestartGametype { cvar, script }),
            carry,
            save_persist,
        )
        .map_err(|e| {
            self.game.module.script = None;
            LoadFailure::Gone(e)
        })?;
        drop(p);
        // The bots' read of the old level's vehicles and their lob
        // flights go with it.
        self.game.module.bot_parked = Default::default();
        self.game.module.bot_drives.restart();
        self.game.module.bot_lobs = Default::default();
        let now = self.core.sv_time_ms;
        self.game.module.driver.yells.restarted(now);
        self.print(&game_init_tail(self.team_counts()));
        // Step 8. The incoming level's whole table goes into the diff's copy
        // in one go: what a client learns of it is the burst below, measured
        // against `held` (doc 4.5).
        let p = crate::tick_profile::phase("console/map_restart/settle");
        self.settle_frames();
        drop(p);
        let reenter = crate::tick_profile::phase("console/map_restart/reenter");
        // The incoming level's writes, ahead of the `n`: `sv.restarting`
        // lets `SV_SetConfigstring` broadcast every write that changes its
        // slot, and retail's settle frames flush them before step 9 does
        // (`tests/fixtures/netchan/mp_carentan-dm-mapchange.txt`, seq 40-42;
        // a team score the outgoing level's `ExitLevel` zeroed, coduo-diff.md
        // 22). The game's writes go in their order (`ConfigStrings::set`,
        // from the load through the settle frames), then what the engine
        // itself left different: the cvar mirror, in slot order. The
        // queue's squash keeps each slot's last `d` at its last position, so
        // the fog `G_setfog("0")` cleared and the map set again still goes
        // out. Slots 0 and 1 are the frame's cvar flush (4.3).
        let game_writes = self
            .game
            .module
            .script
            .as_mut()
            .map(|rt| rt.host.configstrings.take_writes())
            .unwrap_or_default();
        let mut table = held;
        let mut writes: Vec<(usize, String)> = Vec::new();
        for (i, v) in game_writes {
            if i >= 2 && table.get(i) != Some(&v) {
                table[i].clone_from(&v);
                writes.push((i, v));
            }
        }
        for i in 2..self.core.configstrings.len() {
            if table.get(i) != self.core.configstrings.get(i) {
                writes.push((i, self.core.configstrings[i].clone()));
            }
        }
        for slot in 0..self.core.clients.len() {
            if self.core.clients[slot].is_some() {
                for (i, v) in &writes {
                    for cmd in vcod_common::net::configstring_commands(*i, v) {
                        self.send_server_command(slot, &cmd);
                    }
                }
            }
        }
        // Steps 9 to 11: `n`, `ClientConnect` again, and back into the world
        // for a client that was already in it.
        for slot in 0..self.core.clients.len() {
            let Some(c) = self.core.clients[slot].as_mut() else {
                continue;
            };
            let was_active = c.state == ClientState::Active;
            let name = c.name.clone();
            let entering = c.last_cmd;
            c.reset_for_restart();
            // Through the guarded path, like every other reliable: a client
            // whose acks have fallen a ring behind is dropped rather than
            // handed an overwritten slot.
            // 1.5's and UO's `SV_MapRestart_f` send `n` for a restart that
            // keeps `pers[]` and `B` for one that does not (coduo_lnxded
            // 0x8088325, the letters at 0x80e35b1/0x80e35b3; CoDMP15.exe's
            // at 0x59df40/0x59df44); 1.1 sends `n` either way.
            let restart = if save_persist {
                "n"
            } else {
                self.game.proto.map_restart_command
            };
            self.send_server_command(slot, restart);
            // That guard can drop the slot; a client that is gone has no
            // `ClientConnect` to run and no world to enter.
            let Some(c) = self.core.clients[slot].as_ref() else {
                continue;
            };
            // A denial drops the client (0x8083f99).
            if self.password_denied(&c.link.userinfo, c.is_bot) {
                self.drop_client(slot, "GAME_INVALIDPASSWORD");
                self.print(&format!(
                    "SV_MapRestart_f: dropped client {slot} - denied!\n"
                ));
                continue;
            }
            if let Some(rt) = self.game.module.script.as_mut() {
                rt.reconnect_client(slot, name);
            }
            if was_active {
                // The sim `enter_world` builds carries a clear
                // `EF_TELEPORT_BIT`, which is what retail's re-run
                // `ClientConnect` leaves: the incoming level's first spawn is
                // the flip that puts the client at 24 (map-cycle doc, 8.2).
                self.enter_world(slot, Some(&entering));
            }
        }
        // 4.3: `SV_Frame`'s cvar flush carrying the bumped `sv_serverid`,
        // which is what puts the client on the new id.
        for slot in 0..self.core.clients.len() {
            if self.core.clients[slot].is_some() {
                self.send_configstring_update(slot, 1);
            }
        }
        drop(reenter);
        self.game.last_spawn_tick = Some(self.svs_time_ms());
        log::info!(
            "map_restart {} ({}), serverId {:#04x}, {} clients kept",
            self.game.cfg.map,
            self.game.cfg.gametype,
            self.game.server_id,
            self.client_count()
        );
        Ok(())
    }

    /// The three settle frames a load or a restart runs, 100 ms of
    /// `svs.time` each (map-cycle doc, section 3 step 20, section 4 step 8),
    /// then what they allocated read back into the configstring table and
    /// the diff's copy of it.
    pub(super) fn settle_frames(&mut self) {
        for _ in 0..3 {
            self.core.sv_time_ms = self.core.sv_time_ms.wrapping_add(100);
            self.update_game_cvars();
            if let Some(rt) = self.game.module.script.as_mut() {
                rt.run_frame(self.core.sv_time_ms);
                // The vehicles' first think (`Scr_Vehicle_Init`, spawn + 50)
                // settles them before the baselines.
                vehicle_frame(&mut self.core.clients, rt);
            }
        }
        if let Some(rt) = self.game.module.script.as_ref() {
            self.core.configstrings = rt.configstrings().to_vec();
            if let Err(e) = rt.cvars().write_mirror(&mut self.core.configstrings) {
                log::warn!("rebuilding the cvar mirror: {e:?}");
            }
        }
        self.refresh_fall_heights();
        self.sync_sent_configstrings();
    }

    /// `SV_CreateBaseline` (map-cycle doc, section 3 step 21): every entity
    /// linked after the load, the `SVF_NOCLIENT` ones included (3.3).
    pub(super) fn rebuild_baselines(&mut self) {
        let proto = self.game.proto;
        let mut baselines: HashMap<u32, msg::EntityState> = self
            .game
            .module
            .script
            .as_mut()
            .map_or_else(HashMap::new, |rt| {
                rt.baseline_entities(proto).into_iter().collect()
            });
        if let Some(te) = self.game.module.test_entities.as_ref() {
            baselines.extend(te.baselines(proto));
        }
        for es in baselines.values_mut() {
            crate::game::wire::entity_to_protocol(proto, es);
        }
        self.game.baselines = baselines;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::tests::*;

    #[test]
    fn a_restart_reuses_the_compiled_scripts_and_a_map_load_does_not() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.load_scripts(Rc::new(fs)).expect("load the scripts");
        let compiled = |sv: &Server| {
            sv.game
                .module
                .script
                .as_ref()
                .and_then(|rt| rt.compiled().cloned())
                .expect("a loaded level keeps its compile")
        };
        let first = compiled(&sv);
        sv.tick(now);
        sv.map_restart().expect("the restart failed");
        assert!(
            Rc::ptr_eq(&first, &compiled(&sv)),
            "the restart compiled again"
        );
        sv.tick(now);
        sv.spawn_server("mp_carentan").expect("the map load failed");
        let spawned = compiled(&sv);
        assert!(
            !Rc::ptr_eq(&first, &spawned),
            "the map load kept the old compile"
        );
        sv.tick(now);
        sv.overlay_script(
            "maps/mp/gametypes/dm",
            "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); }",
        );
        sv.map_restart().expect("the restart failed");
        assert!(
            !Rc::ptr_eq(&spawned, &compiled(&sv)),
            "the restart ran the old text after a new overlay"
        );
    }

    /// A `misc_model` with a scale axis at 0, on which retail's `CM_LoadMap`
    /// drops the level (xmodel-v14-format.md 5.3.2.1), refuses the map and
    /// leaves the running one up.
    #[test]
    fn a_zero_scale_static_model_refuses_the_map() {
        let Some(mut fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let path = fs.resolve_map("mp_brecourt").expect("map in the paks");
        let mut bytes = fs.read(&path).expect("read the bsp");
        // the entity lump's (length, offset), lump 29 of the directory at 8
        let dir = 8 + 29 * 8;
        let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let (len, off) = (word(&bytes, dir) as usize, word(&bytes, dir + 4) as usize);
        let mut ents = bytes[off..off + len].to_vec();
        while ents.last() == Some(&0) {
            ents.pop();
        }
        ents.extend_from_slice(
            b"{\n\"classname\" \"misc_model\"\n\"model\" \"xmodel/crate_misc1a\"\n\"modelscale_vec\" \"1 1 0\"\n}\n\0",
        );
        let at = bytes.len() as u32;
        bytes[dir..dir + 4].copy_from_slice(&(ents.len() as u32).to_le_bytes());
        bytes[dir + 4..dir + 8].copy_from_slice(&at.to_le_bytes());
        bytes.extend(ents);
        fs.overlay(&path, bytes);

        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.load_scripts(Rc::new(fs)).expect("load the scripts");
        sv.tick(now);
        assert!(matches!(
            sv.spawn_server("mp_brecourt"),
            Err(LoadFailure::KeptLevel(_))
        ));
        assert!(!sv.is_killed());
        assert!(sv.game.module.script.is_some());
    }

    /// The first map's baselines against the retail gamestate fixture
    /// (`mp_carentan` dm): every entity a snapshot can carry is baselined
    /// after the settle frames, as it stood then, so the first snapshot
    /// writes each as a delta against itself. The turrets' barrels are two
    /// slew steps down from 0. The trigger brush and the script origins are
    /// linked `SVF_NOCLIENT` and baselined all the same (map-cycle doc 3.3).
    #[test]
    fn the_first_maps_baselines_match_retail() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let p = &PROTOCOL_V1;
        let huff = Huffman::new();
        let gs_bytes = vcod_common::testing::fixture("net/gamestate.bin");
        let mut r = MsgReader::new(&gs_bytes[4..], &huff);
        let retail = vcod_common::net::gamestate::parse(&mut r, p)
            .unwrap()
            .baselines;

        let fs = Rc::new(fs);
        let mut sv = Server::new(cfg(), Instant::now());
        let path = fs.resolve_map("mp_carentan").expect("map in the paks");
        let bsp =
            vcod_common::bsp::parse(&fs.read(&path).expect("read the bsp")).expect("parse the bsp");
        sv.load_world(World::from_bsp(&bsp, Some(&*fs)));
        sv.load_scripts(fs).expect("load the scripts");

        let mut ours: Vec<u32> = sv.game.baselines.keys().copied().collect();
        ours.sort_unstable();
        let mut want: Vec<u32> = retail.keys().copied().collect();
        want.sort_unstable();
        assert_eq!(ours, want);
        for n in ours {
            let (a, b) = (&sv.game.baselines[&n], &retail[&n]);
            for (f, (x, y)) in p.entity_fields.iter().zip(a.fields.iter().zip(&b.fields)) {
                assert_eq!(x, y, "entity {n} {}", f.name);
            }
        }
    }

    /// mp_cassino's `script_origin` "auto9" (entity 414) lists `origin`
    /// before `angles` "0 2.50448e-006 0": applied in lump order the yaw
    /// stays unsnapped and goes out as a sent 0, as the retail UO
    /// gamestate's baseline carries it; `angles` first, the `origin` link
    /// snapped it and the baseline left it out (object-model doc 7).
    #[test]
    fn uo_cassinos_auto9_baseline_matches_retail() {
        let Some(fs) = vcod_common::testing::uo_fs() else {
            eprintln!("COD_DIR is not a UO install: skipping");
            return;
        };
        let p = &PROTOCOL_V22;
        let huff = Huffman::new();
        let gs_bytes = vcod_common::testing::fixture("net/gamestate-uo.bin");
        let mut r = MsgReader::new(&gs_bytes[4..], &huff);
        let retail = vcod_common::net::gamestate::parse(&mut r, p)
            .unwrap()
            .baselines;
        let fs = Rc::new(fs);
        let mut sv = Server::new(
            ServerConfig {
                map: "mp_cassino".into(),
                max_clients: 8,
                ..cfg()
            },
            Instant::now(),
        );
        sv.set_protocol(p);
        let path = fs.resolve_map("mp_cassino").expect("map in the paks");
        let bsp = vcod_common::bsp::parse(&fs.read(&path).unwrap()).unwrap();
        sv.load_world(World::from_bsp(&bsp, Some(&*fs)));
        sv.load_scripts(fs).expect("load the scripts");
        let null = msg::EntityState::null(p);
        let wire = |e: &msg::EntityState| {
            let mut w = MsgWriter::new(&huff);
            msg::write_delta_entity(&mut w, p, &null, Some(e));
            w.finish()
        };
        assert_eq!(wire(&sv.game.baselines[&414]), wire(&retail[&414]));
    }

    /// Map-cycle doc 4.8.1: the engine's `rand()` and the level's are one
    /// glibc stream, which the load `srand`s with the level seed.
    #[test]
    fn the_engine_and_the_level_draw_one_glibc_stream() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR not at 1.1 install: skipping");
            return;
        };
        let fs = Rc::new(fs);
        let mut sv = Server::new(cfg(), Instant::now());
        sv.set_cvar("g_gametype", "dm");
        let path = fs.resolve_map("mp_carentan").expect("map in paks");
        let bsp = vcod_common::bsp::parse(&fs.read(&path).expect("read bsp")).expect("parse bsp");
        sv.load_world(World::from_bsp(&bsp, Some(&*fs)));
        sv.load_scripts(fs).expect("load scripts");
        let mut next = sv.game.module.script.as_ref().unwrap().host.rng.fork();
        let mut seeded =
            crate::engine::core::LibcRand::glibc(crate::game::host::RNG_SEED as u32 | 1);
        let drawn = (0..1000).position(|_| {
            let at = seeded == next;
            seeded.rand();
            at
        });
        assert!(
            drawn.is_some(),
            "the level's stream is not srand(level seed)'s"
        );
        assert_eq!(sv.rand(), next.rand(), "the engine draws apart");
        let host = &mut sv.game.module.script.as_mut().unwrap().host;
        assert_eq!(host.rand_int(), next.rand(), "the level draws apart");
    }

    /// Map-cycle doc 4.8: `G_InitGame` reseeds the script's generator at
    /// every load, a restart too, so a restarted level does not replay the
    /// last one's draws (UO hq's radio pick, coduo-diff.md 22).
    #[test]
    fn a_restart_reseeds_the_script_draws() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR not at 1.1 install: skipping");
            return;
        };
        let fs = Rc::new(fs);
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.set_cvar("g_gametype", "dm");
        let path = fs.resolve_map("mp_carentan").expect("map in paks");
        let bsp = vcod_common::bsp::parse(&fs.read(&path).expect("read bsp")).expect("parse bsp");
        sv.load_world(World::from_bsp(&bsp, Some(&*fs)));
        sv.load_scripts(fs).expect("load scripts");
        let draws = |sv: &mut Server| -> Vec<i32> {
            let host = &mut sv.game.module.script.as_mut().unwrap().host;
            (0..4).map(|_| host.rand_int()).collect()
        };
        let first = draws(&mut sv);
        let id = sv.game.server_id;
        sv.push_console("map_restart");
        sv.tick(now);
        assert_ne!(sv.game.server_id, id, "the restart did not run");
        assert_ne!(draws(&mut sv), first, "the restart replayed the draws");
    }

    /// Doc section 4 step 3: a `g_gametype` that moved since the level
    /// loaded turns a restart into a full spawn of the same map, so the
    /// serverId's high nibble climbs where a restart would have moved the
    /// low one. A level that asked to keep its persistence is exempt.
    #[test]
    fn a_gametype_change_escalates_a_restart_to_a_spawn() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let fs = Rc::new(fs);
        let mut now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.load_scripts(fs).expect("load the scripts");
        let before = sv.game.server_id;

        // No change yet: the plain restart path.
        sv.push_console("map_restart");
        sv.tick(now);
        assert_eq!(sv.game.server_id, console::next_restart_id(before));

        // The rotation's `gametype` token, then a restart: the level is
        // still running dm, so this escalates.
        let id = sv.game.server_id;
        sv.set_cvar("g_gametype", "tdm");
        now += Duration::from_millis(50);
        sv.push_console("map_restart");
        sv.tick(now);
        assert_eq!(
            sv.game.server_id,
            console::next_map_id(id),
            "a gametype change did not escalate to a spawn"
        );
        assert_eq!(
            sv.game.cfg.map, "mp_carentan",
            "the escalation moved off the map"
        );
        assert_eq!(sv.script_cvar("g_gametype").as_deref(), Some("tdm"));
    }

    /// Doc 5.5.1: on 1.5 and UO a restart that keeps the level's
    /// persistence writes the loaded gametype back over a console `set`, so
    /// the next plain restart stays in place; 1.1 keeps the `set` latched and
    /// that restart escalates. A map change under `exitLevel(true)` drops it
    /// the same way on 1.5 and UO. `client-probes/probe_restartgt` live.
    #[test]
    fn a_persisting_restart_drops_a_pending_gametype_on_15_and_uo() {
        let builds = [
            (
                vcod_common::testing::game_fs_11(),
                &PROTOCOL_V1,
                "mp_carentan",
                false,
            ),
            (
                vcod_common::testing::game_fs_15(),
                &PROTOCOL_V6,
                "mp_carentan",
                true,
            ),
            (
                vcod_common::testing::uo_fs(),
                &PROTOCOL_V22,
                "mp_cassino",
                true,
            ),
        ];
        for (fs, proto, map, drops) in builds {
            let Some(fs) = fs else { continue };
            let build = proto.transport.version;
            let mut now = Instant::now();
            let mut sv = Server::new(
                ServerConfig {
                    map: map.into(),
                    ..cfg()
                },
                now,
            );
            sv.set_protocol(proto);
            sv.load_scripts(Rc::new(fs)).expect("load the scripts");
            let keep = |sv: &mut Server| {
                sv.game.module.script.as_mut().unwrap().host.save_persist = true;
            };

            keep(&mut sv);
            let id = sv.game.server_id;
            sv.push_console("g_gametype tdm");
            sv.push_console("map_restart");
            sv.tick(now);
            assert_eq!(sv.game.server_id, console::next_restart_id(id), "{build}");
            let pending = if drops { "dm" } else { "tdm" };
            assert_eq!(sv.game.cfg.gametype, pending, "{build}");

            let id = sv.game.server_id;
            now += Duration::from_millis(50);
            sv.push_console("map_restart");
            sv.tick(now);
            let want = if drops {
                console::next_restart_id(id)
            } else {
                console::next_map_id(id)
            };
            assert_eq!(sv.game.server_id, want, "{build}: the plain restart");
            assert_eq!(
                sv.script_cvar("g_gametype").as_deref(),
                Some(pending),
                "{build}"
            );

            let running = pending;
            let other = if running == "dm" { "tdm" } else { "dm" };
            keep(&mut sv);
            now += Duration::from_millis(50);
            sv.push_console(&format!("g_gametype {other}"));
            sv.push_console("map mp_harbor");
            sv.tick(now);
            assert_eq!(sv.game.cfg.map, "mp_harbor", "{build}");
            let want = if drops { running } else { other };
            assert_eq!(
                sv.script_cvar("g_gametype").as_deref(),
                Some(want),
                "{build}: the map change"
            );
        }
    }

    /// One unloaded server per installed CoD1 build, with its paks.
    fn each_install() -> Vec<(Server, Rc<vcod_common::pk3::Pk3Fs>)> {
        [
            (
                vcod_common::testing::game_fs_11(),
                &PROTOCOL_V1,
                "mp_carentan",
            ),
            (
                vcod_common::testing::game_fs_15(),
                &PROTOCOL_V6,
                "mp_carentan",
            ),
            (vcod_common::testing::uo_fs(), &PROTOCOL_V22, "mp_cassino"),
        ]
        .into_iter()
        .filter_map(|(fs, proto, map)| {
            let mut sv = Server::new(
                ServerConfig {
                    map: map.into(),
                    ..cfg()
                },
                Instant::now(),
            );
            sv.set_protocol(proto);
            Some((sv, Rc::new(fs?)))
        })
        .collect()
    }

    /// [`each_install`] loaded, with `script` as its dm, and whether the
    /// build is 1.5 or UO.
    fn each_build(script: Option<&str>) -> Vec<(Server, bool)> {
        each_install()
            .into_iter()
            .map(|(mut sv, fs)| {
                if let Some(text) = script {
                    sv.overlay_script("maps/mp/gametypes/dm", text);
                }
                sv.load_scripts(fs).expect("load the scripts");
                let v15 = sv.v15();
                (sv, v15)
            })
            .collect()
    }

    /// Doc 5.5.2, `client-probes/probe_scriptgt` live: the level's own
    /// `setCvar("g_gametype", "tdm")` is a forced set. A plain restart
    /// reloads tdm in place on 1.1 and escalates to a spawn of it on 1.5
    /// and UO. A persisting one loads tdm's scripts on every build, while
    /// 1.5 and UO write dm back to the cvar.
    #[test]
    fn a_script_set_gametype_reaches_the_restart() {
        const DM: &str = "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
             logPrint(\"dm main\\n\"); \
             if (getCvar(\"probe_sgt\") == \"\") { setCvar(\"probe_sgt\", \"1\"); \
             setCvar(\"g_gametype\", \"tdm\"); } }";
        let ran_dm = |sv: &Server| sv.script_log().iter().any(|l| l.contains("dm main"));
        for persist in [false, true] {
            for (mut sv, v15) in each_build(Some(DM)) {
                let build = sv.protocol().transport.version;
                assert!(ran_dm(&sv), "{build}");
                assert_eq!(sv.script_cvar("g_gametype").as_deref(), Some("tdm"));
                sv.game.module.script.as_mut().unwrap().host.save_persist = persist;
                let id = sv.game.server_id;
                sv.push_console("map_restart");
                sv.tick(Instant::now());
                let want = if v15 && !persist {
                    console::next_map_id(id)
                } else {
                    console::next_restart_id(id)
                };
                assert_eq!(sv.game.server_id, want, "{build} persist {persist}");
                assert!(!ran_dm(&sv), "{build} persist {persist}: dm ran again");
                let cvar = if v15 && persist { "dm" } else { "tdm" };
                assert_eq!(
                    sv.script_cvar("g_gametype").as_deref(),
                    Some(cvar),
                    "{build} persist {persist}"
                );
            }
        }
    }

    /// Doc 5.5.2, `probe_scriptgt` mode `samestep` under gdb: a persisting
    /// restart loads by the game's copy of `g_gametype`, which `G_UpdateCvars`
    /// refreshes at the top of each game frame. A `setCvar` and a
    /// `map_restart(true)` in one step with no game frame before the command
    /// runs reload the old gametype; a frame between them loads the new one.
    /// 1.5 and UO load the new one either way, as retail usually does.
    #[test]
    fn a_persisting_restart_loads_the_games_copy_of_the_gametype() {
        let script = |between: &str| {
            format!(
                "main() {{ maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
                 logPrint(\"dm main\\n\"); \
                 if (getCvar(\"probe_sgt\") == \"\") {{ setCvar(\"probe_sgt\", \"1\"); \
                 thread go(); }} }} \
                 go() {{ wait 1; setCvar(\"g_gametype\", \"tdm\"); {between} map_restart(true); }}"
            )
        };
        for (between, late_copy) in [("", true), ("wait 0.05;", false)] {
            for (mut sv, v15) in each_build(Some(&script(between))) {
                let reloads_dm = late_copy && !v15;
                let build = sv.protocol().transport.version;
                let id = sv.game.server_id;
                let mut now = Instant::now();
                for _ in 0..40 {
                    if sv.game.server_id != id {
                        break;
                    }
                    now += Duration::from_millis(50);
                    sv.tick(now);
                }
                assert_eq!(
                    sv.game.server_id,
                    console::next_restart_id(id),
                    "{build} {between:?}"
                );
                let ran_dm = sv.script_log().iter().any(|l| l.contains("dm main"));
                assert_eq!(ran_dm, reloads_dm, "{build} {between:?}");
            }
        }
    }

    /// Doc 5.5.2, "The 0x2000 flag", `probe_infocvar` live: on 1.5 and UO
    /// `setCvar(name, value, true)` puts the cvar in the serverinfo until the
    /// next load, a restart too; 1.1 ignores the argument.
    #[test]
    fn a_script_serverinfo_cvar_lasts_until_the_next_load() {
        const DM: &str = "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
             if (getCvar(\"probe_si_flag\") == \"\") { setCvar(\"probe_si_flag\", \"on\", true); \
             setCvar(\"probe_si_plain\", \"on\"); setCvar(\"probe_si_false\", \"on\", false); } }";
        for (mut sv, v15) in each_build(Some(DM)) {
            let build = sv.protocol().transport.version;
            let info = sv.serverinfo().to_string();
            assert_eq!(info.contains("\\probe_si_flag\\on"), v15, "{build}: {info}");
            assert!(!info.contains("probe_si_plain"), "{build}");
            assert!(!info.contains("probe_si_false"), "{build}");
            let list = sv
                .game
                .module
                .script
                .as_ref()
                .unwrap()
                .cvars()
                .list(Some("probe_si_flag"));
            assert_eq!(list.starts_with('S'), v15, "{build}: {list}");
            sv.game.module.script.as_mut().unwrap().host.save_persist = true;
            sv.map_restart().expect("the restart failed");
            let info = sv.serverinfo().to_string();
            assert!(!info.contains("probe_si_flag"), "{build}: {info}");
            assert_eq!(sv.script_cvar("probe_si_flag").as_deref(), Some("on"));
        }
    }

    /// Every build compares gametypes with `strcasecmp`, so a console `set`
    /// that changes only the case is no gametype change. 1.5 and UO store
    /// the gametype lower case at every load (`SV_SpawnServer`'s and the
    /// restart's 0x8090c9a); 1.1 keeps what was set (doc 5.5.1, 5.5.2).
    #[test]
    fn a_gametype_set_in_another_case_restarts_in_place() {
        for (mut sv, v15) in each_build(None) {
            let build = sv.protocol().transport.version;
            let id = sv.game.server_id;
            sv.push_console("g_gametype DM");
            sv.push_console("map_restart");
            sv.tick(Instant::now());
            assert_eq!(sv.game.server_id, console::next_restart_id(id), "{build}");
            let want = if v15 { "dm" } else { "DM" };
            assert_eq!(
                sv.script_cvar("g_gametype").as_deref(),
                Some(want),
                "{build}"
            );
            assert_eq!(sv.game.cfg.gametype, want, "{build}");

            sv.push_console("g_gametype TDM");
            sv.push_console("map mp_harbor");
            sv.tick(Instant::now() + Duration::from_millis(50));
            let want = if v15 { "tdm" } else { "TDM" };
            assert_eq!(
                sv.script_cvar("g_gametype").as_deref(),
                Some(want),
                "{build}"
            );
        }
    }

    /// cod15-protocol-diff.md 12.2: 1.5's and UO's `map_restart` put a
    /// `timescale` at or under 0 back to 1; the first load keeps one the
    /// command line set, and 1.1 has no such write.
    #[test]
    fn a_15_restart_resets_a_stopped_timescale() {
        for (mut sv, fs) in each_install() {
            let build = sv.protocol().transport.version;
            sv.set_cvar("timescale", "0");
            sv.load_scripts(fs).expect("load the scripts");
            assert_eq!(sv.script_cvar("timescale").as_deref(), Some("0"), "{build}");
            sv.map_restart().expect("the restart failed");
            let want = if sv.v15() { "1" } else { "0" };
            assert_eq!(
                sv.script_cvar("timescale").as_deref(),
                Some(want),
                "{build}"
            );
        }
    }

    /// The rotation's `gametype` token compares against the live
    /// `g_gametype`, not a console `set` waiting in the latch, and folds
    /// case (1.1d 0x80841c9, 1.5b 0x8087c1b): only a different gametype
    /// discards what `exitLevel(true)` kept.
    #[test]
    fn a_rotation_gametype_token_clears_persistence_against_the_live_value() {
        for (mut sv, _) in each_build(None) {
            let build = sv.protocol().transport.version;
            let now = Instant::now();
            let keeps = |sv: &Server| sv.game.module.script.as_ref().unwrap().host.save_persist;
            // `map_rotate` alone; the `map` it queues is dropped.
            let rotate_once = |sv: &mut Server, rotation: &str, now: Instant| {
                sv.set_cvar("sv_mapRotation", rotation);
                sv.game.rotation.current.clear();
                if let Some(rt) = sv.game.module.script.as_mut() {
                    rt.host.cvars.set("sv_mapRotationCurrent", "");
                }
                sv.exec_console_line("map_rotate", now);
                sv.core.console.clear();
            };
            sv.game.module.script.as_mut().unwrap().host.save_persist = true;
            rotate_once(&mut sv, "gametype DM map mp_harbor", now);
            assert!(keeps(&sv), "{build}: the same gametype in capitals");

            sv.push_console("g_gametype tdm");
            sv.drain_console(now);
            rotate_once(&mut sv, "gametype tdm map mp_harbor", now);
            assert!(!keeps(&sv), "{build}: tdm against a level running dm");
        }
    }

    /// A rotation goes past a map that is missing, one that does not parse
    /// and a gametype that does not compile, its client kept; one of only bad
    /// entries ends on the map that ran, and a `map` the paks do not have
    /// changes nothing. With no map left the client is told and the loop gets
    /// its failure, once. vcod's (docs/usage.md, "A map that does not load").
    #[test]
    fn a_rotation_goes_past_bad_entries() {
        const BROKEN: &str = "main() { level.x = ; }";
        for (mut sv, mut fs) in each_install() {
            let build = sv.protocol().transport.version;
            let home = sv.game.cfg.map.clone();
            let paks = Rc::get_mut(&mut fs).expect("the one handle");
            let mut bad = (paks.resolve_map(&home).and_then(|p| paks.read(&p))).unwrap();
            bad.truncate(100);
            paks.overlay("maps/mp/mp_bad.bsp", bad);
            paks.overlay("maps/mp/mp_bad.gsc", b"main() {}".to_vec());
            sv.overlay_script("maps/mp/gametypes/broken", BROKEN);
            sv.load_scripts(fs).expect("load the scripts");
            let mut now = Instant::now();
            connected(&mut sv, addr(5), now);
            let good = format!("gametype broken map mp_harbor gametype tdm map {home}");
            for (rotation, map, gametype) in [
                ("map nosuch map mp_bad map mp_harbor", "mp_harbor", "dm"),
                ("map nosuch", "mp_harbor", "dm"),
                ("map mp_bad", "mp_harbor", "dm"),
                (&good, &home, "tdm"),
                ("gametype broken map mp_harbor", &home, "tdm"),
            ] {
                let id = sv.game.server_id;
                sv.console_set("sv_mapRotation", rotation);
                sv.console_set("sv_mapRotationCurrent", "");
                sv.push_console("map_rotate");
                now += Duration::from_millis(50);
                sv.tick(now);
                assert!(sv.fatal().is_none(), "{build} {rotation}");
                assert!(sv.game.module.script.is_some(), "{build} {rotation}");
                assert_ne!(sv.game.server_id, id, "{build} {rotation}: it sits on");
                assert_eq!(sv.game.cfg.map, map, "{build} {rotation}");
                assert_eq!(sv.live_gametype(), gametype, "{build} {rotation}");
                assert_eq!(sv.client_count(), 1, "{build} {rotation}");
            }
            let id = sv.game.server_id;
            sv.push_console("map mp_nosuchmap");
            sv.tick(now);
            assert_eq!(sv.game.server_id, id, "{build}");

            sv.overlay_script("maps/mp/gametypes/tdm", BROKEN);
            now += Duration::from_millis(50);
            sv.push_console("map_restart");
            sv.tick(now);
            sv.take_outgoing();
            let e = sv.fatal().expect("no map is left");
            assert!(format!("{e:#}").contains("tdm"), "{build} {e:#}");
            assert!(sv.quit_requested(), "{build}");
            assert!(!sv.take_outgoing().is_empty(), "{build}: nobody told");
            assert!(sv.fatal().is_none(), "{build}: reported twice");
        }
    }

    /// A `g_password` set while a client is on is checked again by the
    /// `ClientConnect` both level boundaries re-run; retail drops the client
    /// with `w "GAME_INVALIDPASSWORD"` (handshake doc, "g_password").
    #[test]
    fn a_new_g_password_drops_clients_at_the_next_restart_or_map() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let fs = Rc::new(fs);
        for spawn in [false, true] {
            let now = Instant::now();
            let mut sv = Server::new(cfg(), now);
            sv.load_scripts(fs.clone()).expect("load the scripts");
            active(&mut sv, now);
            sv.console_set("g_password", "secret");
            sv.take_outgoing();
            sv.handle_packet(addr(7), &oob("getinfo x"), now);
            let (_, _, rest) = reply(&mut sv);
            assert_eq!(
                info_value_for_key(&String::from_utf8_lossy(&rest), "pswrd"),
                Some("1"),
                "g_password is live, not latched"
            );
            if spawn {
                sv.spawn_server("mp_carentan").expect("the map load failed");
            } else {
                sv.map_restart().expect("the restart failed");
            }
            assert!(
                sv.core.clients[0].is_none(),
                "spawn {spawn}: the client stayed"
            );
            let z = sv.game.zombies[0].as_ref().expect("a zombie");
            let at = z.link.netchan.reliable_sequence as usize & (MAX_RELIABLE_COMMANDS - 1);
            assert_eq!(z.link.netchan.reliable[at], "w \"GAME_INVALIDPASSWORD\"");
        }
    }

    /// Doc section 4 step 11: `SV_ClientEnterWorld` runs only for a client
    /// that reads `CS_ACTIVE`. A `CS_PRIMED` one keeps its state through
    /// the restart and is promoted by its own next message instead (4.4),
    /// which is the branch the second half exercises.
    #[test]
    fn a_primed_client_is_not_re_entered_by_a_restart() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.load_scripts(Rc::new(fs)).expect("load the scripts");
        let mut nc = active(&mut sv, now);
        assert_eq!(
            sv.core.clients[0].as_ref().unwrap().state,
            ClientState::Primed
        );

        sv.map_restart().expect("the restart failed");
        let c = sv.core.clients[0].as_ref().unwrap();
        assert_eq!(
            c.state,
            ClientState::Primed,
            "the restart entered a primed client"
        );
        assert!(
            c.sim.is_none(),
            "a primed client came out of the restart with a sim"
        );

        // Its next message still carries the old serverId: same high nibble,
        // differing low one, which is the promotion branch.
        let huff = Huffman::new();
        let ack = nc.incoming_sequence as i32;
        let pkt = nc.build_out(0x10, ack, 0, &ack_ops(), &huff).unwrap();
        sv.handle_packet(addr(5), &pkt, now);
        let c = sv.core.clients[0].as_ref().unwrap();
        assert_eq!(c.state, ClientState::Active);
        assert!(c.sim.is_some());
    }

    /// The burst ahead of the restart's `n` carries every slot the incoming
    /// level wrote to a new value: the outgoing level's team score, which
    /// `ExitLevel` zeroes in the game only, goes out as `d 6 0` when the next
    /// level sets it (coduo-diff.md 22.2, "Round and map ends").
    #[test]
    fn a_restart_sends_the_slots_the_incoming_level_changed() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let huff = Huffman::new();
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.overlay_script(
            "maps/mp/gametypes/dm",
            "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
             if (getcvar(\"probe_restarted\") == \"\") { setcvar(\"probe_restarted\", \"1\"); \
             setTeamScore(\"allies\", 1); } else setTeamScore(\"allies\", 0); }",
        );
        sv.load_scripts(Rc::new(fs)).expect("load the scripts");
        let mut nc = begun(&mut sv, now);
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..4 {
            sv.tick(now);
            for (_, pkt) in sv.take_outgoing() {
                server_commands(&mut nc, &pkt, &huff);
            }
        }
        assert_eq!(sv.configstring(6), "1");

        sv.map_restart().expect("the restart failed");
        for _ in 0..4 {
            sv.tick(now);
            for (_, pkt) in sv.take_outgoing() {
                seen.extend(server_commands(&mut nc, &pkt, &huff));
            }
        }
        let d = seen.iter().position(|c| c == "d 6 0");
        let n = seen.iter().position(|c| c == "n");
        assert!(
            matches!((d, n), (Some(d), Some(n)) if d < n),
            "no `d 6 0` ahead of the `n` in {seen:?}"
        );
    }

    /// The burst goes in the incoming level's write order, not slot order:
    /// `SV_SetConfigstring` queues each `d` as the game writes it (map-cycle
    /// doc 4.5). The allies' 6 is written ahead of the axis' 5 here.
    #[test]
    fn a_restart_s_burst_keeps_the_write_order() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let huff = Huffman::new();
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.overlay_script(
            "maps/mp/gametypes/dm",
            "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
             if (getcvar(\"probe_restarted\") == \"\") setcvar(\"probe_restarted\", \"1\"); \
             else { setTeamScore(\"allies\", 3); setTeamScore(\"axis\", 2); } }",
        );
        sv.load_scripts(Rc::new(fs)).expect("load the scripts");
        let mut nc = begun(&mut sv, now);
        for _ in 0..4 {
            sv.tick(now);
            for (_, pkt) in sv.take_outgoing() {
                server_commands(&mut nc, &pkt, &huff);
            }
        }
        sv.map_restart().expect("the restart failed");
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..4 {
            sv.tick(now);
            for (_, pkt) in sv.take_outgoing() {
                seen.extend(server_commands(&mut nc, &pkt, &huff));
            }
        }
        let at = |s: &str| seen.iter().position(|c| c == s);
        assert!(
            matches!((at("d 6 3"), at("d 5 2")), (Some(a), Some(b)) if a < b),
            "the allies' `d 6` not ahead of the axis' `d 5` in {seen:?}"
        );
    }

    /// The other half of step 3: a `+set` that names one of the two cvars is
    /// not a change. `cvars` replays the override list after stamping the
    /// config's own value, so `--max-clients 4 --set sv_maxclients=8` loads
    /// the level with 8; comparing that against the config's 4 would escalate
    /// every restart for the whole run.
    #[test]
    fn a_set_override_of_sv_maxclients_is_not_a_gametype_change() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        assert_eq!(sv.game.cfg.max_clients, 4);
        sv.set_cvar("sv_maxclients", "8");
        sv.load_scripts(Rc::new(fs)).expect("load the scripts");
        assert_eq!(sv.script_cvar("sv_maxclients").as_deref(), Some("8"));
        assert_eq!(sv.core.clients.len(), 8);

        let before = sv.game.server_id;
        sv.push_console("map_restart");
        sv.tick(now);
        assert_eq!(
            sv.game.server_id,
            console::next_restart_id(before),
            "the override escalated a restart to a spawn"
        );
    }

    /// `Scr_IsValidGameType` at a load: a `g_gametype` with no script, or
    /// one of the `_` helpers, runs `dm`, whatever loads the level.
    #[test]
    fn a_gametype_with_no_script_loads_dm() {
        for (mut sv, _) in each_build(None) {
            let build = sv.protocol().transport.version;
            let mut now = Instant::now();
            for lines in [
                &["g_gametype bogus", "map_restart"][..],
                &["g_gametype _teams", "map mp_carentan"],
                &["g_gametype _teams", "map mp_harbor"],
                &[
                    "set sv_mapRotation \"gametype bogus map mp_carentan\"",
                    "map_rotate",
                ],
            ] {
                sv.force_gametype("tdm");
                now += Duration::from_millis(50);
                sv.tick(now);
                for line in lines {
                    sv.push_console(line);
                }
                now += Duration::from_millis(50);
                sv.tick(now);
                let fatal = sv.fatal();
                assert!(fatal.is_none(), "{build} {lines:?}: {fatal:?}");
                assert!(sv.game.module.script.is_some(), "{build} {lines:?}");
                assert_eq!(
                    (sv.live_gametype(), sv.game.cfg.gametype.as_str()),
                    ("dm".into(), "dm"),
                    "{build} {lines:?}"
                );
            }
            // A 1.1 persisting restart loads by the game's copy.
            sv.game.gametype_copy = Some("bogus".into());
            sv.force_gametype("bogus");
            let rt = sv.game.module.script.as_mut().unwrap();
            rt.host.save_persist = true;
            sv.game.last_spawn_tick = None;
            sv.map_restart().expect("the restart failed");
            assert_eq!(sv.live_gametype(), "dm", "{build}");
        }
    }

    /// `SV_ChangeMaxClients` (map-cycle doc 3 step 11): the spawn after a
    /// `set sv_maxclients` has that many slots, with everyone still in his
    /// own; one under the highest slot in use keeps the slots up to it, a
    /// leaver's too until his drop is out.
    #[test]
    fn a_set_sv_maxclients_resizes_the_slots_at_the_restart() {
        for (mut sv, _) in each_build(None) {
            let build = sv.protocol().transport.version;
            let mut now = Instant::now();
            let restart = |sv: &mut Server, n: &str, now: &mut Instant| {
                *now += Duration::from_millis(50);
                sv.push_console(&format!("set sv_maxclients {n}"));
                sv.push_console("map_restart");
                sv.tick(*now);
                sv.take_outgoing();
            };
            let shown = |sv: &mut Server| {
                let info = sv.svc_info("x").unwrap().replace("infoResponse\n", "");
                let of = |s: &str| info_value_for_key(s, "sv_maxclients").unwrap().to_string();
                (of(&info), of(&sv.core.configstrings[0]))
            };
            let join = |sv: &mut Server, i: u16, now: Instant| {
                let c = challenge_for(sv, addr(100 + i), now);
                let version = sv.game.proto.transport.version;
                sv.handle_packet(addr(100 + i), &connect_pkt(c, QPORT + i, version), now);
                reply_text(sv)
            };
            assert_eq!(join(&mut sv, 0, now).0, "connectResponse", "{build}");
            sv.push_console("addbot allies");
            sv.tick(now);
            restart(&mut sv, "8", &mut now);
            assert_eq!(sv.core.clients.len(), 8, "{build}");
            assert_eq!(shown(&mut sv), ("8".into(), "8".into()), "{build}");
            assert!(sv.core.clients[1].as_ref().unwrap().is_bot, "{build}");
            for i in 1..7 {
                assert_eq!(join(&mut sv, i, now).0, "connectResponse", "{build} {i}");
            }
            let (_, refused) = join(&mut sv, 7, now);
            assert_eq!(refused, "EXE_SERVERISFULL", "{build}");

            for slot in [2, 4, 5, 6, 7] {
                sv.drop_client(slot, "EXE_PLAYERKICKED");
            }
            restart(&mut sv, "2", &mut now);
            assert_eq!(sv.core.clients.len(), 8, "{build}: a zombie cut");
            sv.game.zombies.iter_mut().for_each(|z| *z = None);
            restart(&mut sv, "2", &mut now);
            assert_eq!(sv.core.clients.len(), 4, "{build}");
            assert_eq!(shown(&mut sv), ("4".into(), "4".into()), "{build}");
            assert_eq!(sv.client_count(), 3, "{build}");
            restart(&mut sv, "99", &mut now);
            assert_eq!(sv.core.clients.len(), 64, "{build}");
            assert_eq!(shown(&mut sv), ("64".into(), "64".into()), "{build}");
        }
    }

    /// Doc section 4 step 1: a second restart inside one frame is a no-op,
    /// and so is one straight after a spawn.
    #[test]
    fn a_second_restart_in_one_frame_is_a_no_op() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        sv.load_scripts(Rc::new(fs)).expect("load the scripts");
        let before = sv.game.server_id;
        sv.push_console("map_restart");
        sv.push_console("map_restart");
        sv.tick(now);
        assert_eq!(
            sv.game.server_id,
            console::next_restart_id(before),
            "the second restart in the frame was not a no-op"
        );
    }
}
