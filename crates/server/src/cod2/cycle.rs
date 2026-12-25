//! The map cycle of a running CoD2 server (cod2-map-cycle.md): `map` and
//! `devmap`, `map_restart`, `fast_restart` (the script's
//! `map_restart(persist)`), `map_rotate` over `sv_mapRotation` (the
//! script's `exitLevel`). Addresses are cod2_lnxded's.

use std::rc::Rc;
use vcod_common::asset_source::{AssetSource, RawFile};

use vcod_common::pk3::Pk3Fs;

use super::{Cod2Server, State};
use crate::game::cod2::{Cod2Init, Cod2Level};
use crate::rcon::Redirect;

/// `SV_SpawnServer`'s `NET_Sleep(0xfa)` after `loadingnewmap`. VERIFIED.
pub const SPAWN_SLEEP_MS: u64 = 250;

impl Cod2Server {
    /// `default_mp.cfg`'s `set` lines into the dvars, ahead of the command
    /// line's: the stock `scr_*` values (cod2-map-cycle.md 2). Its `g_gametype
    /// random` gives way to the config's gametype.
    pub fn exec_default_cfg(&mut self, fs: &dyn AssetSource) {
        let Ok(raw) = fs.load::<RawFile>("default_mp.cfg") else {
            log::warn!("default_mp.cfg not in the iwds; stock scr_* defaults lost");
            return;
        };
        let n = self
            .game
            .cvars_mut()
            .exec_cfg(vcod_common::game::Game::Cod2, &raw.text());
        log::debug!("default_mp.cfg: {n} dvars set");
        let gametype = self.game.cfg.gametype.clone();
        self.set_cvar("g_gametype", &gametype);
    }

    /// `SV_SpawnServer` over the running server (0x8093520): `loadingnewmap` to every
    /// client with a gamestate, the load, and every client back to `CS_CONNECTED`. The map
    /// is read with the running level still up: one that does not load leaves it serving.
    pub(super) fn spawn_server(&mut self, map: &str, out: &mut Redirect) -> anyhow::Result<()> {
        use anyhow::Context;
        self.spawn_map(map, out)
            .with_context(|| format!("map {map} failed to load"))
    }

    fn spawn_map(&mut self, map: &str, out: &mut Redirect) -> anyhow::Result<()> {
        let carried = self.game.level.as_ref().map(|l| l.carried_parts());
        let read = (self.game.fs.as_ref())
            .map(|fs| Cod2Level::map_parts(fs, map, carried))
            .transpose()?;
        self.set_gametype(out);
        let p = crate::tick_profile::phase("load/carry");
        let (carry, rigs) = match self.game.level.as_ref() {
            Some(level) => (
                level.take_carry(false),
                level.carried_rigs(self.game.fs.as_ref()),
            ),
            None => Default::default(),
        };
        drop(p);
        let gametype = self.game.cvars().get("g_gametype").to_string();
        let line = format!("loadingnewmap\n{map}\n{gametype}");
        let to: Vec<_> = self
            .core
            .clients
            .iter()
            .flatten()
            // A bot has no address to tell (`NA_BOT`).
            .filter(|c| c.state > State::Connected && !c.bot)
            .map(|c| c.link.addr)
            .collect();
        for addr in to {
            self.send_oob(addr, &line);
        }
        // `NET_Sleep(250)` past the loop, with or without a client to tell
        // (0x8093520). The lines go out first.
        if let Some(net) = self.game.net_now.as_mut() {
            for (to, pkt) in self.core.outbox.drain(..) {
                (net.send)(to, &pkt);
            }
            (net.sleep)(std::time::Duration::from_millis(SPAWN_SLEEP_MS));
        }
        let new_map = self.game.cfg.map != map;
        self.game.cfg.map = map.to_string();
        self.game.cvars_mut().set("mapname", map);
        self.shutdown_game_log();
        let p = crate::tick_profile::phase("load/drop level");
        self.game.retire_level();
        drop(p);
        self.core.configstrings = vec![String::new(); vcod_cod2::net::ops::MAX_CONFIGSTRINGS];
        self.game.baselines.clear();
        self.core.checksum_feed = self.rand();
        let fs = self.game.fs.clone();
        self.load_with(
            fs,
            Cod2Init {
                carry,
                rigs,
                read,
                ..Default::default()
            },
        )?;
        let _p = crate::tick_profile::phase("load/connect");
        for slot in 0..self.core.clients.len() {
            // A zombie is no client to carry over (`state < CS_CONNECTED`).
            if self.core.clients[slot]
                .as_ref()
                .is_none_or(|c| c.state == State::Zombie)
            {
                continue;
            }
            self.core.clients[slot].as_mut().unwrap().state = State::Connected;
            self.connect_level(slot);
        }
        if let Some(b) = self.game.bots.as_mut() {
            b.new_level(!new_map);
        }
        Ok(())
    }

    /// `SV_MapRestart(1)` (0x808be3e; cod2-map-cycle.md 1.2): in place, no gamestate; the
    /// writes as `d`, then `B` (no `savePersist`) or `n`, then the new id as `d 1`. A
    /// changed `sv_maxclients` spawns instead (cod2-protocol.md 15.4.1.3).
    pub(super) fn fast_restart(&mut self, out: &mut Redirect) -> anyhow::Result<()> {
        if self.game.level.is_none() {
            let map = self.game.cfg.map.clone();
            return self.spawn_server(&map, out);
        }
        self.set_gametype(out);
        let resized = self.game.cvars().modified("sv_maxclients");
        let level = self.game.level.as_mut().expect("a level");
        if resized {
            level.rt.host.save_persist = false;
            let map = self.game.cfg.map.clone();
            return self.spawn_server(&map, out);
        }
        let persist = level.save_persist();
        let carry = level.take_carry(true);
        let rigs = level.carried_rigs(self.game.fs.as_ref());
        let parts = Some(level.carried_parts());
        let configstrings = level.rt.configstrings().to_vec();
        self.set_server_id(crate::engine::conn::restart_server_id(self.game.server_id));
        self.game.snap_flags ^= 4;
        self.shutdown_game_log();
        self.game.retire_level();
        let fs = self.game.fs.clone();
        self.load_level(
            fs,
            Cod2Init {
                carry,
                configstrings: Some(configstrings),
                rigs,
                parts,
                keep_gametype_dvar: true,
                ..Default::default()
            },
        )?;
        // `G_InitGame` took a latched `sv_maxclients`, and the engine's
        // loops stop there from now on.
        self.follow_maxclients();
        // What the restart's `G_InitGame` and frames wrote goes out ahead of
        // the `n`.
        self.flush_game_commands();
        if let Some(b) = self.game.bots.as_mut() {
            b.new_level(true);
        }
        let cmd = if persist { "n" } else { "B" };
        for slot in 0..self.core.clients.len() {
            // A zombie gets no `ClientConnect`, or the new level's `connecting`
            // waiters wake for it first (cod2-protocol.md 15.7).
            let Some(c) = self.core.clients[slot]
                .as_ref()
                .filter(|c| c.state != State::Zombie)
            else {
                continue;
            };
            let active = c.state == State::Active;
            self.send_server_command(slot, cmd);
            self.connect_level(slot);
            if active && let Some(level) = self.game.level.as_mut() {
                level.begin(slot);
            }
        }
        // No rewrite of configstrings 0 and 1: the new `sv_serverid` (flag
        // 8) reaches 1 at the next frame's head (cod2-protocol.md 15.4.1.5).
        Ok(())
    }

    /// `SV_SetGametype` (0x80924fa): `g_gametype` takes a latched value; a
    /// running level with `savePersist` keeps its own; one with no script
    /// prints retail's line and `dm` goes (cod2-protocol.md 15.4.1.3).
    pub(super) fn set_gametype(&mut self, out: &mut Redirect) {
        self.game.cvars_mut().apply_latched_of(&["g_gametype"]);
        let persist = self.game.level.as_ref().is_some_and(|l| l.save_persist());
        let mut gametype = if persist {
            self.game.cfg.gametype.clone()
        } else {
            self.game.cvars().get("g_gametype").to_string()
        }
        .to_ascii_lowercase();
        if !self.gametype_valid(&gametype) {
            use crate::engine::gametype::{DIR, FALLBACK, fall_back, names};
            let files = self.game.fs.as_ref().map(|fs| fs.file_list(DIR, ".gsc"));
            out.print(&fall_back(&gametype, &names(&files.unwrap_or_default())));
            gametype = FALLBACK.into();
        }
        self.set_cvar("g_gametype", &gametype);
    }

    /// [`Self::change_max_clients`] keeping the slots past `CS_ZOMBIE`. Retail
    /// also keeps those past an unchanged value, and segfaults when a script
    /// raises it over them (cod2-protocol.md 15.4.1.4).
    pub(super) fn resize_slots(&mut self) {
        self.game.cfg.max_clients = self.change_max_clients(|c| c.state != State::Zombie);
        self.game.past_maxclients.clear();
    }

    /// The engine's loops read the live `sv_maxclients`: slots past it wait, unvisited, in
    /// `past_maxclients` and come back when it rises before the next spawn. Retail reads
    /// past its array for a value over it; vcod stops there (cod2-protocol.md 15.4.1.4).
    pub(super) fn follow_maxclients(&mut self) {
        let len = self.core.clients.len();
        let array = len + self.game.past_maxclients.len();
        let n = self.game.cvars().int("sv_maxclients");
        let n = (n.max(1) as usize).min(array);
        if n < len {
            self.forget_brains_from(n);
            let past = self.core.clients.split_off(n);
            self.game.past_maxclients.splice(0..0, past);
        } else if n > len {
            let back = self.game.past_maxclients.drain(..n - len);
            self.core.clients.extend(back);
        }
    }

    /// Forgets the bot brains in the slots from `n` on, which the engine
    /// stops visiting; their clients go without a word.
    fn forget_brains_from(&mut self, n: usize) {
        for slot in n..self.core.clients.len() {
            let Some(c) = self.core.clients[slot].as_ref() else {
                continue;
            };
            log::info!("cod2: client {slot} past sv_maxclients {n}");
            if c.bot
                && let Some(b) = self.game.bots.as_mut()
            {
                b.remove(slot);
            }
        }
    }

    /// Whether `gametype`'s script is in the search path or the configured
    /// overlay. True on a bare server.
    pub(super) fn gametype_valid(&self, gametype: &str) -> bool {
        let Some(fs) = self.game.fs.as_ref() else {
            return true;
        };
        crate::engine::gametype::is_valid(gametype, |path| {
            (self.game.cfg.gametype_script.as_ref())
                .is_some_and(|(s, _)| s.eq_ignore_ascii_case(path))
                || fs.contains(&format!("{path}.gsc"))
        })
    }

    /// `map_rotate` (`SV_MapRotate_f` 0x808c132): the rotation's gametype (dropping
    /// `savePersist` when it changes), then its map spawned and `sv_cheats` 0, else a
    /// `fast_restart`. Going past a map this server lacks is vcod's.
    pub(super) fn map_rotate(&mut self, out: &mut Redirect) -> anyhow::Result<()> {
        use crate::engine::rotation::{End, Keywords, Words, next_map};
        let rotation = self.game.cvars().get("sv_mapRotation");
        let mut current = self.game.cvars().get("sv_mapRotationCurrent").to_string();
        let exists = |m: &str| self.map_exists(m);
        let walk = next_map(rotation, &mut current, Words::Cod2, Keywords::Base, exists);
        self.set_cvar("sv_mapRotationCurrent", &current);
        for w in walk.skipped() {
            out.print(&format!("{w}\n"));
        }
        if let Some(g) = &walk.gametype {
            if !g.eq_ignore_ascii_case(self.game.cvars().get("g_gametype"))
                && let Some(level) = self.game.level.as_mut()
            {
                level.rt.host.save_persist = false;
            }
            self.set_cvar("g_gametype", g);
        }
        match walk.end {
            End::Map(map) => {
                self.core.loads.rotating = true;
                self.spawn_server(&map.to_ascii_lowercase(), out)?;
                self.set_cvar("sv_cheats", "0");
                Ok(())
            }
            end => {
                out.print(&format!("{}\n", end.warning().unwrap_or_default()));
                self.fast_restart(out)
            }
        }
    }

    /// [`Self::map_command`]'s test: the map and its script.
    pub(super) fn map_exists(&self, name: &str) -> bool {
        let map = name.to_ascii_lowercase();
        (self.game.fs.as_ref()).is_some_and(|fs| {
            ["d3dbsp", "gsc"]
                .iter()
                .all(|ext| fs.contains(&format!("maps/mp/{map}.{ext}")))
        })
    }

    /// `map` / `devmap` (`SV_Map_f` 0x808bd46, Mac 0x172038): the lowered name's `.d3dbsp`
    /// must be there, then `SV_SpawnServer`, then `sv_cheats` 1 for `devmap`, 0
    /// for `map`. vcod asks for the map's script too.
    pub(super) fn map_command(
        &mut self,
        name: &str,
        devmap: bool,
        out: &mut Redirect,
    ) -> anyhow::Result<()> {
        let map = name.to_ascii_lowercase();
        if !self.map_exists(&map) {
            out.print(&format!("Can't find map maps/mp/{map}.d3dbsp\n"));
            return Ok(());
        }
        self.spawn_server(&map, out)?;
        self.set_cvar("sv_cheats", if devmap { "1" } else { "0" });
        Ok(())
    }

    /// `map_restart` (`SV_MapRestart(0)`): `savePersist` dropped and the
    /// current map spawned again, a full load with a new gamestate.
    pub(super) fn map_restart(&mut self, out: &mut Redirect) -> anyhow::Result<()> {
        // `SV_MapRestart`'s own `SV_SetGametype` runs before the drop.
        self.set_gametype(out);
        if let Some(level) = self.game.level.as_mut() {
            level.rt.host.save_persist = false;
        }
        let map = self.game.cfg.map.clone();
        self.spawn_server(&map, out)
    }

    /// `ClientConnect` for `slot` on the loaded level: the spectator at the
    /// intermission spot.
    pub(super) fn connect_level(&mut self, slot: usize) {
        let (origin, angles) = self.game.spot;
        let Some(c) = self.core.clients[slot].as_ref() else {
            return;
        };
        if let Some(level) = self.game.level.as_mut() {
            level.connect_at(slot, c.link.raw_name(), origin, angles);
            if c.bot {
                level.mark_bot(slot);
            }
        }
    }

    /// The level under `self.game.cfg` with `init`, its spawn frames run, the
    /// aborts logged; what [`Cod2Server::load`] and a `fast_restart` share.
    pub(super) fn load_level(
        &mut self,
        fs: Option<Rc<Pk3Fs>>,
        init: Cod2Init,
    ) -> anyhow::Result<()> {
        use anyhow::Context;
        let Some(fs) = fs else {
            return Ok(());
        };
        let mut laps = vcod_common::laps::Laps::new(format!("cod2 level {}", self.game.cfg.map));
        let mut init = init;
        let parts = match init.read.take() {
            Some(read) => {
                read.touch(&fs);
                read
            }
            None => Cod2Level::map_parts(&fs, &self.game.cfg.map, init.parts.take())
                .with_context(|| format!("map {} not loaded", self.game.cfg.map))?,
        };
        laps.lap("map");
        self.game.spot = parts.spots().intermission;
        let overlay =
            self.game.cfg.gametype_script.clone().filter(|(stem, _)| {
                format!("maps/mp/gametypes/{}", self.game.cfg.gametype) == *stem
            });
        // `G_InitGame`'s open, at the new `level.time` (cod11-map-cycle.md 9).
        let game = match self.game.boot_cvars.get("fs_game") {
            "" => fs
                .dirs()
                .last()
                .and_then(|d| d.file_name())
                .map_or("main".to_string(), |n| n.to_string_lossy().into_owned()),
            g => g.to_string(),
        };
        // A script's serverinfo mark is cleared from the first dvar registered,
        // `sv_cheats`, on (0x8093740, 0x808bf16; cod2-protocol.md 15.4.1.5).
        self.game
            .boot_cvars
            .clear_flags_from("sv_cheats", crate::cvars::flag::SCRIPT_SERVERINFO);
        let info = self.serverinfo();
        self.game
            .game_log
            .init(&self.game.boot_cvars, &game, &info, self.core.sv_time_ms);
        // `G_InitGame`'s `srand` and the script's generator share one seed:
        // retail's wall clock in ms, here a draw (cod2-combat.md 9.6).
        init.carry.seed = Some(u64::from(self.game_seed()));
        let mut level = Cod2Level::load_level(
            fs,
            parts,
            &self.game.cfg.map,
            &self.game.cfg.gametype,
            // A copy, so that a load that fails leaves the table.
            self.game.boot_cvars.clone(),
            self.core.sv_time_ms,
            Cod2Init { overlay, ..init },
        )
        .context("loading the level")?;
        laps.lap("level");
        let p = crate::tick_profile::phase("load/spawn frames");
        for _ in 0..super::SPAWN_FRAMES {
            self.core.sv_time_ms += super::SPAWN_FRAME_MS;
            level.rt.script_lag_ms += super::SPAWN_FRAME_MS - super::FRAME_MS;
            level.run_frame(self.core.sv_time_ms);
        }
        drop(p);
        laps.lap("spawn frames");
        laps.finish();
        for e in level.rt.aborts() {
            log::warn!("cod2 script: {e}");
        }
        self.game.boot_cvars = Default::default();
        self.game.level = Some(level);
        (self.core.loads).up(&self.game.cfg.map, &self.game.cfg.gametype);
        Ok(())
    }
}
