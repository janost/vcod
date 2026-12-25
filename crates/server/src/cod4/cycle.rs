//! The map cycle of a running CoD4 1.7 server (cod4-map-cycle.md): `map` and
//! `devmap` (`SV_Map_f`), `map_restart` and `fast_restart` (`SV_MapRestart`
//! 0x816c306), `map_rotate` (`SV_MapRotate_f` 0x816dae2) and the spawn they end
//! in (`SV_SpawnServer` 0x81748da).

use super::{Cod4Server, LoadedMap, SNAPFLAG_SERVERCOUNT, SPAWN_FRAME_MS, SPAWN_FRAMES, State};
use crate::rcon::Redirect;
use anyhow::Context;
use vcod_cod4::install::Install;
use vcod_cod4::net::stats::Stats;

/// `SV_SpawnServer`'s `NET_Sleep(0xfa)` after `loadingnewmap`
/// (0x8175253). VERIFIED.
const SPAWN_SLEEP_MS: u64 = 250;

impl Cod4Server {
    /// `SV_SpawnServer` over the running server (cod4-map-cycle.md 1): `loadingnewmap` to
    /// every client past `CS_CONNECTED` (0x81751f0), the load, every client back to it
    /// (0x8174ee7). The zone is read first, so a bad one leaves the level up.
    pub(super) fn spawn_server(&mut self, map: &str, out: &mut Redirect) -> anyhow::Result<()> {
        let zone = (self.game.install.as_ref())
            .map(|install| self.read_map(install, map))
            .transpose()
            .with_context(|| format!("map {map} failed to load"))?;
        self.spawn_map(map, zone, out)
    }

    /// `map`'s zone, which must hold a map and come with the map's script:
    /// once the running level is gone there is no way back from either
    /// missing.
    pub(super) fn read_map(&self, install: &Install, map: &str) -> anyhow::Result<LoadedMap> {
        let loaded = vcod_cod4::map::Map::load(install, "english", map)?;
        let script = format!("maps/mp/{map}.gsc");
        let zones = std::iter::once(&*loaded.1.assets).chain(self.game.common.iter().map(|z| &**z));
        let zoned = |a: &vcod_cod4::assets::Assets| {
            a.raw_files
                .iter()
                .any(|f| f.name.eq_ignore_ascii_case(&script))
        };
        let loose = || {
            let own = self.game.script_overrides.as_ref();
            own.is_some_and(|d| d.join(&script).is_file())
        };
        // A mod's or a usermap's iwds may carry it.
        let in_iwds = || {
            let install = install.clone().with_map(Some(map));
            let dirs = install.iwd_dirs();
            vcod_common::pk3::Pk3Fs::open_iwd_layers(&dirs[0], &dirs[1..])
                .is_ok_and(|fs| fs.contains(&script))
        };
        anyhow::ensure!(
            zones.into_iter().any(zoned) || loose() || in_iwds(),
            "{map} has no {script}"
        );
        Ok(loaded)
    }

    /// [`Self::spawn_server`] with the map's zone read.
    fn spawn_map(
        &mut self,
        map: &str,
        zone: Option<LoadedMap>,
        out: &mut Redirect,
    ) -> anyhow::Result<()> {
        let carry = self
            .game
            .level
            .as_ref()
            .map(|l| l.take_carry(false))
            .unwrap_or_default();
        self.set_gametype();
        let gametype = self.game.cvars().get("g_gametype").to_string();
        let line = format!("loadingnewmap\n{map}\n{gametype}");
        let to: Vec<_> = self
            .core
            .clients
            .iter()
            .flatten()
            .filter(|c| c.state >= State::Primed)
            .map(|c| c.link.addr)
            .collect();
        for addr in to {
            self.send_oob(addr, &line);
        }
        // `NET_Sleep(250)` past the loop, with or without a client to tell
        // (0x817525a). The lines go out first (0x813d066).
        if let Some(net) = self.game.net_now.as_mut() {
            for (to, pkt) in self.core.outbox.drain(..) {
                (net.send)(to, &pkt);
            }
            (net.sleep)(std::time::Duration::from_millis(SPAWN_SLEEP_MS));
        }
        log::info!("cod4: spawning {map} {gametype}");
        self.game.cfg.map = map.to_string();
        self.game.cvars_mut().set("mapname", map);
        self.core.configstrings = vec![String::new(); self.core.configstrings.len()];
        self.game.baselines.clear();
        self.core.checksum_feed = self.rand();
        let carry = crate::game::script::Carry {
            seed: Some(self.rand() as u32 as u64),
            rand: None,
            ..carry
        };
        self.load_level(carry, zone, out)
            .with_context(|| format!("map {map} failed to load"))?;
        for slot in 0..self.core.clients.len() {
            // A zombie is no client to carry over (`state < CS_CONNECTED`).
            let Some(c) = self.core.clients[slot]
                .as_mut()
                .filter(|c| c.state != State::Zombie)
            else {
                continue;
            };
            c.state = State::Connected;
            c.extra.stat_packets = 0;
            c.pure = None;
            let (addr, name, guid, bot) = (
                c.link.addr,
                c.link.raw_name().to_string(),
                c.extra.guid.clone(),
                c.bot,
            );
            let spot = self.game.spot;
            if let Some(level) = self.game.level.as_mut() {
                level.connect(slot, &name, spot);
                level.set_guid(slot, &guid);
                if bot {
                    level.mark_bot(slot);
                }
            }
            self.send_oob(addr, "requeststats\n");
        }
        Ok(())
    }

    /// `SV_SetGametype` (0x817bffc): the latched `g_gametype` goes live,
    /// lowered; a running level with `savePersist` keeps its own, and the
    /// waiting one is lost. `load_level` answers a name with no script.
    pub(super) fn set_gametype(&mut self) {
        let running = (self.game.level.as_ref())
            .is_some_and(|l| l.rt.host.save_persist)
            .then(|| self.game.cfg.gametype.clone());
        let cvars = self.game.cvars_mut();
        cvars.apply_latched_of(&["g_gametype"]);
        let gametype = running
            .unwrap_or_else(|| cvars.get("g_gametype").to_string())
            .to_ascii_lowercase();
        cvars.set("g_gametype", &gametype);
    }

    /// `SV_MapRestart(1)` (cod4-map-cycle.md 2): in place once a frame (0x816c3cf, 0x816c3dc), no
    /// gamestate; the writes as `d`, then `B` or `n`, then the new id as `d 1`. A changed gametype
    /// or `sv_maxclients`, or `fast` false, spawns the map again with `savePersist` dropped.
    pub(super) fn map_restart(&mut self, fast: bool, out: &mut Redirect) -> anyhow::Result<()> {
        self.set_gametype();
        let cvars = self.game.cvars();
        // A round restart (`savePersist`) registers no dvar, so a latched
        // `sv_maxclients` waits through it.
        let persist = (self.game.level.as_ref()).is_some_and(|l| l.rt.host.save_persist);
        let changed = !(cvars.get("g_gametype")).eq_ignore_ascii_case(&self.game.cfg.gametype)
            || cvars.modified("sv_maxclients")
            || !persist
                && (cvars.latched("sv_maxclients"))
                    .is_some_and(|v| v != cvars.get("sv_maxclients"));
        let (Some(zones), Some(install)) = (self.game.zones4.clone(), self.game.install.clone())
        else {
            let map = self.game.cfg.map.clone();
            return self.spawn_server(&map, out);
        };
        if !fast || changed || self.game.level.is_none() {
            if let Some(level) = self.game.level.as_mut() {
                level.rt.host.save_persist = false;
            }
            let map = self.game.cfg.map.clone();
            return self.spawn_server(&map, out);
        }
        if self.game.start_frame == Some(self.core.sv_time_ms) {
            return Ok(());
        }
        let to: Vec<_> = self
            .core
            .clients
            .iter()
            .flatten()
            .filter(|c| c.state > State::Zombie)
            .map(|c| c.link.addr)
            .collect();
        for addr in to {
            self.send_oob(addr, "fastrestart");
        }
        // `G_ShutdownGame` and `G_InitGame` both run, so the log reads the
        // pair as at a map change.
        self.shutdown_game_log();
        let mut old = self.game.level.take().unwrap();
        let persist = old.rt.host.save_persist;
        let carry = crate::game::script::Carry {
            seed: Some(self.rand() as u32 as u64),
            rand: None,
            ..old.take_carry(true)
        };
        let configstrings = old.rt.configstrings().to_vec();
        let cvars = std::mem::take(&mut old.rt.host.cvars);
        // Each slot's block as the scripts' `setStat`s left it: retail's
        // live in the client (`SV_SetClientStat`), which the restart keeps.
        let kept: Vec<Option<Stats>> = (0..self.core.clients.len())
            .map(|s| old.stats(s).cloned())
            .collect();
        drop(old);
        self.game.snap_flags ^= SNAPFLAG_SERVERCOUNT;
        self.game.server_id = crate::engine::conn::restart_server_id(self.game.server_id);
        self.game.start_frame = Some(self.core.sv_time_ms);
        let (map, gametype) = (self.game.cfg.map.clone(), self.game.cfg.gametype.clone());
        let seed = self.game_seed();
        self.game.cvars = cvars;
        // The in-place arm clears every script serverinfo mark (0x816c450).
        self.game
            .cvars
            .clear_flags(crate::cvars::flag::SCRIPT_SERVERINFO);
        let info = self.serverinfo();
        self.init_game_log(&info, self.core.sv_time_ms);
        // A copy, so that a load that fails leaves the table.
        let cvars = self.game.cvars.clone();
        let mut level = crate::game::cod4::level::Cod4Level::load_with(
            &zones,
            &install,
            &map,
            &gametype,
            cvars,
            false,
            self.game.script_overrides.clone(),
            self.core.sv_time_ms,
            carry,
            Some(configstrings),
            seed,
        )
        .with_context(|| format!("map {map} failed to restart"))?;
        self.game.cvars = Default::default();
        level
            .rt
            .host
            .cvars
            .set("sv_serverid", &self.game.server_id.to_string());
        let frames = crate::tick_profile::phase("console/restart frames");
        for _ in 0..SPAWN_FRAMES {
            self.core.sv_time_ms += SPAWN_FRAME_MS;
            level.rt.host.test_clients.svs_time_ms = self.core.sv_time_ms;
            level.run_frame(self.core.sv_time_ms);
        }
        level.restart_archive();
        for e in level.rt.aborts() {
            log::warn!("cod4 script: {e}");
        }
        drop(frames);
        self.game.level = Some(level);
        self.core.loads.up(&map, &gametype);
        // What the restart's `G_InitGame` and frames wrote and sent goes
        // out ahead of the `B`.
        self.flush_game_commands();
        let cmd = if persist { "n" } else { "B" };
        let spot = self.game.spot;
        for (slot, kept) in kept.into_iter().enumerate() {
            let Some(c) = self.core.clients[slot]
                .as_ref()
                .filter(|c| c.state > State::Zombie)
            else {
                continue;
            };
            let (active, name, stats, guid, bot) = (
                c.state == State::Active,
                c.link.raw_name().to_string(),
                (c.extra.stat_packets == 0x7f)
                    .then(|| kept.unwrap_or_else(|| c.extra.stats.clone())),
                c.extra.guid.clone(),
                c.bot,
            );
            self.send_server_command(slot, cmd);
            if let Some(level) = self.game.level.as_mut() {
                level.connect(slot, &name, spot);
                level.set_guid(slot, &guid);
                if bot {
                    level.mark_bot(slot);
                }
                if let Some(stats) = &stats {
                    level.set_stats(slot, stats);
                }
                if active {
                    level.begin(slot);
                }
            }
        }
        // The new `sv_serverid` (flag 8) reaches configstring 1 at the next
        // frame's head (cod4-handshake.md 2.1).
        log::info!("cod4: {map} {gametype} restarted");
        Ok(())
    }

    /// `map_rotate` (`SV_MapRotate_f` 0x816dae2): the rotation's gametype (dropping
    /// `savePersist` when it changes), then its map spawned and `sv_cheats` 0, else a
    /// `fast_restart`. The walk is `crate::engine::rotation`'s.
    pub(super) fn map_rotate(&mut self, out: &mut Redirect) -> anyhow::Result<()> {
        use crate::engine::rotation::{End, Keywords, Words, next_map};
        let rotation = self.game.cvars().get("sv_mapRotation").to_string();
        let mut current = self.game.cvars().get("sv_mapRotationCurrent").to_string();
        out.print("map_rotate...\n\n");
        out.print(&format!("\"sv_mapRotation\" is:\"{rotation}\"\n\n"));
        out.print(&format!("\"sv_mapRotationCurrent\" is:\"{current}\"\n\n"));
        let exists = |m: &str| self.map_exists(m);
        let walk = next_map(&rotation, &mut current, Words::Cod2, Keywords::Base, exists);
        self.set_cvar("sv_mapRotationCurrent", &current);
        for w in walk.skipped() {
            out.print(&format!("{w}\n"));
        }
        if let Some(g) = &walk.gametype {
            out.print(&format!("Setting g_gametype: {g}.\n"));
            if !g.eq_ignore_ascii_case(self.game.cvars().get("g_gametype"))
                && let Some(level) = self.game.level.as_mut()
            {
                level.rt.host.save_persist = false;
            }
            self.set_cvar("g_gametype", g);
        }
        match walk.end {
            End::Map(map) => {
                out.print(&format!("Setting map: {map}.\n"));
                self.core.loads.rotating = true;
                self.spawn_server(&map.to_ascii_lowercase(), out)?;
                self.set_cvar("sv_cheats", "0");
                Ok(())
            }
            end => {
                out.print(&format!("{}\n", end.warning().unwrap_or_default()));
                self.map_restart(true, out)
            }
        }
    }

    /// `SV_Map_f`'s test: a zone of the lowered name.
    pub(super) fn map_exists(&self, name: &str) -> bool {
        (self.game.install.as_ref())
            .is_some_and(|i| i.zone_file("english", &name.to_ascii_lowercase()).is_some())
    }

    /// `map` / `devmap` (`SV_Map_f`): the lowered name's zone must load as a
    /// multiplayer map (retail asks only that the file exists), then
    /// `SV_SpawnServer`, then `sv_cheats` 1 for `devmap` and 0 for `map`.
    pub(super) fn map_command(
        &mut self,
        name: &str,
        devmap: bool,
        out: &mut Redirect,
    ) -> anyhow::Result<()> {
        let map = name.to_ascii_lowercase();
        let zone = match &self.game.install {
            Some(i) if i.zone_file("english", &map).is_some() => self.read_map(i, &map),
            _ => Err(anyhow::anyhow!("no such zone")),
        };
        let zone = match zone {
            Ok(zone) => zone,
            Err(e) => {
                out.print(&format!("Can't find map \"{map}\".\n"));
                log::info!("cod4: map {map}: {e:#}");
                return Ok(());
            }
        };
        self.spawn_map(&map, Some(zone), out)?;
        self.set_cvar("sv_cheats", if devmap { "1" } else { "0" });
        Ok(())
    }
}
