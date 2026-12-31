//! The front end's way into and out of a CoD2 game: the connect runs on a thread of its own, its
//! map loads, and a `disconnect`, a drop or a failed load end the game for the main menu.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use glam::Vec3;
use vcod_common::mapworld::MapWorld;
use vcod_common::net::JoinError;
use vcod_common::{bsp, mesh};

use crate::camera::FlyCamera;
use crate::cod2_client::PendingLevel;
use crate::play::cod2::{Cod2Session, ConnectOpts, Fetched, Join};
use crate::renderer::OutdoorSource;
use crate::{App, Mode, World, version_tag};

/// How long a front-end connect waits for the gamestate, as `--connect`.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

impl App {
    /// A game is up: a CoD1 connection or a CoD2 session.
    pub(crate) fn in_game(&self) -> bool {
        matches!(self.mode, Mode::Online { .. }) || self.session.live()
    }

    /// Any game up ends first; the handshake runs off the main thread until
    /// [`Self::poll_cod2_connect`] sees it through.
    pub(crate) fn connect_cod2(&mut self, addr: String) {
        self.connect_cod2_with(addr, Default::default());
    }

    /// [`Self::connect_cod2`] with what a rejoin takes over.
    fn connect_cod2_with(&mut self, addr: String, got: Fetched) {
        if self.in_game() || self.session.busy() {
            self.leave_cod2();
            self.connection_ended();
            self.unload_world();
            self.mode = Mode::Idle;
        }
        vcod_common::laps::begin_load(format!("cod2 connect {addr}"));
        self.start_cod2_connect_with(addr, got);
    }

    /// With no game up; a start-up `--connect` keeps the load profile the process start began.
    pub(crate) fn start_cod2_connect(&mut self, addr: String) {
        self.start_cod2_connect_with(addr, Default::default());
    }

    fn start_cod2_connect_with(&mut self, addr: String, got: Fetched) {
        log::info!("connecting to {addr}");
        if let Some(c) = self.session.cod2_mut() {
            c.connecting = Some(Cod2Session::connect_in_background(
                &addr,
                connect_opts(&self.shell, &self.home),
                CONNECT_TIMEOUT,
                got,
            ));
        }
        self.ui.close_all();
        self.connect_addr = Some(addr);
        self.set_title(format!("{} — connecting", version_tag()));
        if self.console.open {
            self.toggle_console();
        }
    }

    /// Once a loop: a finished connect goes into its map ([`Self::enter_cod2`]), a failed one shows
    /// why over the main menu.
    pub(crate) fn poll_cod2_connect(&mut self) {
        let Some(result) = self
            .session
            .cod2()
            .and_then(|c| c.connecting.as_ref())
            .and_then(|c| c.poll())
        else {
            return;
        };
        let addr = self
            .session
            .cod2_mut()
            .and_then(|c| c.connecting.take())
            .map(|c| c.addr.clone())
            .unwrap_or_default();
        vcod_common::laps::mark(|| "cod2 gamestate".into());
        let entered = result.and_then(|s| self.enter_cod2(s));
        if let Err(e) = entered {
            // Its sentence goes to the popup bare, to localize.
            let why = match e.downcast_ref::<JoinError>() {
                Some(why) => why.to_string(),
                None => format!("cannot connect to {addr}: {e:#}"),
            };
            self.disconnect(Some(why));
        }
    }

    /// `FS_ConditionalRestart` / `FS_Restart`: the search path over the gamestate's `fs_game` (also
    /// set as the cvar, as `CL_SystemInfoChanged` sets it), its iwd lists and whatever its
    /// downloads landed, before the map loads.
    pub(crate) fn reopen_cod2_fs(&mut self) -> Result<()> {
        let Some(s) = self
            .session
            .cod2_mut()
            .and_then(|c| c.session.as_deref_mut())
        else {
            return Ok(());
        };
        if !s.take_reopen(&self.fs, self.fs_game.as_deref()) {
            return Ok(());
        }
        let (game, lists) = (s.fs_game().map(str::to_string), s.server_paks());
        log::info!(
            "cod2: search path opened again, fs_game {:?}",
            game.as_deref().unwrap_or("")
        );
        self.shell.force("fs_game", game.as_deref().unwrap_or(""));
        self.reopen_search_path(game, lists)?;
        // For the server's list menus; its script menus load again after it.
        self.restart_ui().map_err(anyhow::Error::msg)?;
        if let Some(c) = self.session.cod2_mut() {
            c.search_path_reopened();
        }
        Ok(())
    }

    /// `s` is a join's or a demo's session. `--team` / `--weapon` answer the menus; without them
    /// the player picks.
    pub(crate) fn enter_cod2(&mut self, mut s: Box<Cod2Session>) -> Result<()> {
        if !s.is_demo() {
            s.join = self.team.clone().map(|team| Join {
                team,
                weapon: self.weapon.clone(),
            });
        }
        let Some(map) = s.map_name().map(str::to_string) else {
            s.disconnect();
            bail!("cod2: no mapname in serverinfo");
        };
        self.queue_cod2_level(map, Some(s));
        Ok(())
    }

    /// The next frame announces `map`, the one after loads it: the old map and the menus over it go
    /// now.
    fn queue_cod2_level(&mut self, map: String, joined: Option<Box<Cod2Session>>) {
        self.ui.close_all();
        self.world = None;
        if let Some(r) = &mut self.renderer {
            r.unload_world();
        }
        if let Some(c) = self.session.cod2_mut() {
            c.pending_level = Some(PendingLevel {
                map,
                joined,
                drawn: false,
            });
        }
    }

    /// Before the frame: a server drop ends the game with its reason, and a gamestate for another
    /// map queues it. A queued map loads once a frame has said so.
    pub(crate) fn cod2_level(&mut self) -> Result<()> {
        let rejoin = self
            .session
            .cod2_mut()
            .and_then(|c| c.session.as_deref_mut()?.take_rejoin());
        if let (Some(got), Some(addr)) = (rejoin, self.connect_addr.clone()) {
            self.connect_cod2_with(addr, got);
        }
        if let Some(map) = self.session.take_level_change()? {
            vcod_common::laps::begin_load(format!("cod2 map change {map}"));
            self.queue_cod2_level(map, None);
        }
        let Some(PendingLevel { map, joined, .. }) = self
            .session
            .cod2_mut()
            .and_then(|c| c.pending_level.take_if(|p| p.drawn))
        else {
            return Ok(());
        };
        let entering = joined.is_some();
        let demo = joined.as_ref().is_some_and(|s| s.is_demo());
        if let Some(c) = self.session.cod2_mut().filter(|_| entering) {
            c.session = joined;
        }
        self.reopen_cod2_fs()?;
        let (bsp, outdoor) = self.load_cod2_map(&map)?;
        if entering {
            self.mode = Mode::Cod2(spawn_camera(&bsp));
            self.set_grab(true);
        }
        if let Some(r) = &mut self.renderer {
            r.set_outdoor_source(outdoor.clone());
        }
        self.world = Some(World {
            outdoor,
            ..World::new(
                crate::map_base_name(&map),
                bsp,
                self.renderer.is_none(),
                crate::MapSource::Cod2(map.clone()),
            )
        });
        self.fx.clear();
        self.session.reset_view_fx();
        self.audio.on_gamestate(&map);
        self.audio.prewarm(&self.fs);
        // A demo keeps the title that names it.
        if !demo {
            self.set_title(format!("{} — {map}", version_tag()));
        }
        Ok(())
    }

    /// The session (when there is one) stays alive on its pump meanwhile. The draw's model handles
    /// die with the old map; what it parsed stays.
    fn load_cod2_map(&mut self, map: &str) -> Result<(MapWorld, Option<OutdoorSource>)> {
        let pump = self
            .session
            .cod2_mut()
            .and_then(|c| c.session.take())
            .map(|s| s.pump());
        let mut predict_world = None;
        // A panic in it ends the game, not the client, and the pump below
        // still hands the session back to say `disconnect`.
        let loaded = crate::fatal::contained(map, || {
            let mut laps = vcod_common::laps::Laps::new(format!("cod2 map {map}"));
            let path = format!("maps/mp/{map}.d3dbsp");
            // `Com_LoadBsp`'s error (Mac 0x11154e), which the popup localizes.
            let data = self
                .fs
                .read(&path)
                .ok_or_else(|| anyhow!("EXE_ERR_COULDNT_LOAD\u{15}{path}"))?;
            laps.lap("read");
            let (file, bsp) = parse_map(&data, &path)?;
            laps.lap("parse");
            // The session's prediction collision builds beside the upload.
            let session = pump.as_ref().and(bsp.clip.clone());
            let world = &bsp;
            std::thread::scope(|sc| {
                let collision = session.map(|clip| {
                    sc.spawn(move || {
                        crate::fatal::contained("the collision", || {
                            Ok(crate::play::cod2::prediction_world(world, clip))
                        })
                    })
                });
                let up = match &mut self.renderer {
                    Some(r) => {
                        let fs = &self.fs;
                        r.load_world(world, fs)
                    }
                    None => Ok(()),
                };
                predict_world = collision.map(vcod_common::laps::joined);
                up
            })?;
            let outdoor = outdoor_source(map, &file, &bsp);
            laps.lap("renderer and collision");
            laps.finish();
            Ok((bsp, outdoor))
        });
        if let Some(p) = pump {
            let mut s = p.finish();
            if let Some(built) = predict_world {
                s.install_world(&self.fs, map, built);
            }
            if let Some(c) = self.session.cod2_mut() {
                c.session = Some(s);
            }
        }
        if let Some(c) = self.session.cod2_mut() {
            c.draw.next_map();
        }
        loaded
    }

    pub(crate) fn leave_cod2(&mut self) {
        if let Some(c) = self.session.cod2_mut() {
            c.leave();
        }
    }
}

/// The camera a game starts with: over a spawn, else in the map's middle.
fn spawn_camera(bsp: &MapWorld) -> FlyCamera {
    match bsp::find_spawn(&bsp.entities) {
        Some((origin, yaw)) => FlyCamera::new(Vec3::from(origin) + Vec3::Z * 60.0, yaw),
        None => {
            let (min, max) = mesh::map_bounds(bsp);
            FlyCamera::new((Vec3::from(min) + Vec3::from(max)) * 0.5, 0.0)
        }
    }
}

/// The address, how to call the connect off, then the file downloading (`UI_DisplayDownloadInfo`).
/// A session in the game downloading for its next map shows that line alone.
pub(crate) fn connect_lines(
    connecting: &Option<crate::play::cod2::Connecting>,
    session: Option<&Cod2Session>,
    localized: &vcod_common::localize::Localized,
) -> Vec<String> {
    let line = |p: &vcod_cod2::net::download::Progress| download_line(p, |k| localized.message(k));
    match (connecting, session) {
        (Some(c), _) => [
            format!("Connecting to {}...", c.addr),
            "Press Esc to cancel".to_string(),
        ]
        .into_iter()
        .chain(c.progress().as_ref().map(line))
        .collect(),
        (None, Some(s)) => s
            .download_progress()
            .as_ref()
            .map(line)
            .into_iter()
            .collect(),
        (None, None) => Vec::new(),
    }
}

/// The userinfo dvars (`cl_voice` among them), `cl_allowDownload`, and `home`.
pub(crate) fn connect_opts(
    shell: &crate::console::shell::Shell,
    home: &vcod_common::game_dir::Home,
) -> ConnectOpts {
    ConnectOpts {
        allow_download: shell.cvar_bool("cl_allowDownload"),
        voice: shell.cvar_bool("cl_voice"),
        ..ConnectOpts::new("", home)
    }
    .with_userinfo(&shell.userinfo())
}

/// The sizes as `UI_ReadableSize` (Mac 0x151506) writes them; `loc` localizes `EXE_*`.
fn download_line(p: &vcod_cod2::net::download::Progress, loc: impl Fn(&str) -> String) -> String {
    let size = |n: u64| match n {
        0..=1024 => format!("{n} {}", loc("EXE_BYTES")),
        1025..=0x10_0000 => format!("{} {}", n >> 10, loc("EXE_KILOBYTE")),
        _ => format!(
            "{}.{:02} {}",
            n >> 20,
            ((n & 0xf_ffff) * 100) >> 20,
            loc("EXE_MEGABYTE")
        ),
    };
    let mut name = p.file.clone();
    if let Some(pct) = (p.bytes * 100).checked_div(p.total) {
        name = format!("{name} ({pct}%)");
    }
    let copied = match p.total {
        0 => format!("({} {})", size(p.bytes), loc("EXE_COPIED")),
        n => format!(
            "({} {} {} {})",
            size(p.bytes),
            loc("EXE_OF"),
            size(n),
            loc("EXE_COPIED")
        ),
    };
    format!("{} {name}  {copied}", loc("EXE_DOWNLOADING"))
}

/// What the renderer builds `map`'s `$outdoor` image from, `None` when the load kept no collision.
pub(crate) fn outdoor_source(
    map: &str,
    file: &vcod_cod2::map::MapFile,
    bsp: &MapWorld,
) -> Option<OutdoorSource> {
    let (mins, maxs) = file.outdoor_bounds();
    Some(OutdoorSource {
        map: map.to_string(),
        clip: bsp.clip.clone()?,
        mins,
        maxs,
    })
}

/// A downloaded map is anyone's bytes: a parse that panics is `path`'s error, not the client's end.
pub(crate) fn parse_map(data: &[u8], path: &str) -> Result<(vcod_cod2::map::MapFile, MapWorld)> {
    crate::fatal::contained("the map", || {
        let file = vcod_cod2::map::MapFile::parse(data)?;
        let mut bsp = file.world(data)?;
        bsp.name = path.to_string();
        Ok((file, bsp))
    })
    .with_context(|| format!("cannot parse {path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hostile_map_fails_its_parse_not_the_client() {
        let mut seed = 0x5eed_u64;
        let junk: Vec<u8> = (0..4096)
            .map(|_| vcod_common::rng::xorshift(&mut seed) as u8)
            .collect();
        let mut head = b"IBSP\x04\0\0\0".to_vec();
        head.extend_from_slice(&junk);
        for bytes in [&[][..], &junk, &head] {
            let e = parse_map(bytes, "maps/mp/x.d3dbsp").err().expect("no map");
            assert!(format!("{e:#}").contains("maps/mp/x.d3dbsp"), "{e:#}");
        }
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let stock = fs.read("maps/mp/mp_toujane.d3dbsp").expect("mp_toujane");
        assert!(parse_map(&stock, "toujane").is_ok());
        for cut in [16, stock.len() / 3, stock.len() - 1] {
            assert!(parse_map(&stock[..cut], "toujane").is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn the_download_line_reads_as_retails() {
        let p = vcod_cod2::net::download::Progress {
            file: "main/z_dltest.iwd".into(),
            bytes: 3 << 20,
            total: 12 << 20,
        };
        let en = |k: &str| {
            match k {
                "EXE_DOWNLOADING" => "Downloading:",
                "EXE_OF" => "of",
                "EXE_COPIED" => "copied",
                "EXE_MEGABYTE" => "MB",
                "EXE_KILOBYTE" => "KB",
                _ => "bytes",
            }
            .to_string()
        };
        assert_eq!(
            download_line(&p, en),
            "Downloading: main/z_dltest.iwd (25%)  (3.00 MB of 12.00 MB copied)"
        );
        let early = vcod_cod2::net::download::Progress {
            file: "main/z.iwd".into(),
            bytes: 512,
            total: 0,
        };
        assert_eq!(
            download_line(&early, en),
            "Downloading: main/z.iwd  (512 bytes copied)"
        );
    }
}
