//! `Mode::Online`'s frame: the net, the cmds and the phase's draw.

use super::*;
use crate::frontend::connect::{load_bar, map_picture};
use crate::frontend::paint::fill;
use crate::redraw::{Tick, empty_frame};
use vcod_common::net::Transport;
use vcod_common::net::cod1::CS_WIND_V22;
use vcod_common::net::msg::{CsField, PsField};

/// The loading screen drawn again between the steps of a load, which holds the frame until the map
/// is in.
pub(crate) struct LoadSteps {
    /// Without the bar; `None` while something else covers it.
    screen: Option<Vec<hud::HudQuad>>,
    tick: Tick,
}

impl LoadSteps {
    /// `done` is the share of a stock map's load time that lies behind this step.
    pub(crate) fn draw(&self, r: &mut Renderer, fs: &Pk3Fs, done: f32) {
        let Some(screen) = &self.screen else {
            return;
        };
        let bar = load_bar(r.screen_size(), done);
        let quads = screen.iter().cloned().chain(bar).collect();
        r.set_hud_quads(fs, quads, self.tick.time);
        r.render(empty_frame(&self.tick), None);
    }
}

impl App {
    pub(crate) fn online_frame(
        &mut self,
        tick: &Tick,
        hud_quads: &mut Vec<hud::HudQuad>,
        fatal: &mut Option<anyhow::Error>,
        demo_over: &mut bool,
    ) -> (renderer::Frame, Option<renderer::VmDraw>) {
        let Tick { now, local_ms, .. } = *tick;
        let Mode::Online(online) = &mut self.mode else {
            unreachable!()
        };
        let OnlineGame { net, phase, player } = &mut **online;
        player.input.update_select();
        // The player bodies inside `build_instances` are the stage `bodies`.
        let mut prof = frame_prof::span(frame_prof::Stage::Net);
        let mut vm = None;
        // A demo is read up to the clock (`CL_SetCGameTime`,
        // CoDMP.exe 0x404d60), nothing while a map loads.
        let mut demo_clock = play::clock::DemoClock::default();
        let events = if net.is_demo() {
            let knobs = play::demos::DemoKnobs {
                freeze: self.shell.cvar_bool("cl_freezeDemo"),
                timedemo: self.shell.cvar_bool("timedemo"),
                nudge: self.shell.cvar_i32("cl_timeNudge"),
            };
            match &mut *phase {
                Phase::Live(live) => {
                    let (events, how) = play::demos::read_frame(
                        net,
                        &mut live.clock,
                        &mut self.timedemo,
                        now,
                        local_ms as i32,
                        knobs,
                    );
                    demo_clock = how;
                    events
                }
                _ => net.pump_demo(now, None),
            }
        } else {
            net.pump()
        };
        let gamestate_ready = self.online_events(tick, &events, fatal, demo_over);

        if gamestate_ready && let Err(e) = self.gamestate_search_path() {
            *fatal = Some(e);
        }
        self.online_cmds(tick, gamestate_ready, demo_clock);
        if gamestate_ready && self.starts_load() {
            if let Err(e) = self.begin_load() {
                *fatal = Some(e);
            }
            return (self.loading_frame(tick, hud_quads), None);
        }
        let Mode::Online(online) = &mut self.mode else {
            unreachable!()
        };
        let OnlineGame { net, phase, .. } = &mut **online;
        match phase {
            // The net client gives up on a slow server, not the frame: a mod's
            // connect notice can hold the `connectResponse` back for seconds.
            Phase::Connecting => {}
            Phase::Loading {
                loader, download, ..
            } => {
                let map = loader.map().to_string();
                let map_resolves = self.fs.resolve_map(&map).is_some();
                // A Ready or Failed loader is never stepped again: Ready
                // swaps the phase, Failed exits.
                let action = loader.step(&events, net.download_progress(), map_resolves, now);
                if let (loading::Action::Wait(Some(p)), Some(pak)) = (&action, download) {
                    (pak.0.got, pak.0.size) = (p.received, p.size.into());
                }
                if let Err(e) = self.load_step(tick, &map, action) {
                    *fatal = Some(e);
                }
            }
            Phase::Live(_) => {
                // `CG_DrawActiveFrame` (cgame 0x30033980) keeps the loading screen until then
                let snapshot = net.snapshots().newest().is_some();
                let frame = self.live_frame(tick, &mut prof, &mut vm, hud_quads);
                if snapshot {
                    return (frame, vm);
                }
            }
        }
        (self.loading_frame(tick, hud_quads), None)
    }

    /// Always, but while a map loads only a gamestate for another level (a rotation during the
    /// download), which starts the load over.
    fn starts_load(&self) -> bool {
        let Mode::Online(online) = &self.mode else {
            return false;
        };
        let net = &online.net;
        match &online.phase {
            Phase::Connecting | Phase::Live(_) => true,
            Phase::Loading { loader, .. } => loader.other_level(
                net::info_value_for_key(net.configstring(0), "mapname").unwrap_or(""),
                net.configstring(1),
            ),
        }
    }

    /// Leaves the live map. The load's first step waits for the next frame, so this one can say what
    /// loads.
    fn begin_load(&mut self) -> Result<()> {
        let Mode::Online(online) = &mut self.mode else {
            unreachable!()
        };
        let OnlineGame { net, phase, .. } = &mut **online;
        let map = net::info_value_for_key(net.configstring(0), "mapname")
            .map(str::to_string)
            .context("the server sent no mapname in its serverinfo")?;
        match phase {
            Phase::Live(_) => vcod_common::laps::begin_load("cod1 map change"),
            Phase::Connecting => vcod_common::laps::mark(|| "gamestate".into()),
            Phase::Loading { loader, .. } => log::info!(
                "a gamestate for another level: loading it instead of {}",
                loader.map()
            ),
        }
        if let Some(r) = &mut self.renderer {
            r.unload_world();
        }
        self.world = None;
        if let Some(hud) = &mut self.hud {
            hud.on_gamestate();
        }
        // Until the first HUD frame `^8`/`^9` draw white, as a fresh 1.5 or UO client's do.
        hud::font::set_team_colours(net.protocol().team_colour_codes, &|_| None);
        self.audio.set_protocol(net.protocol());
        self.audio.on_gamestate(&map);
        self.fx.restart_cgame();
        let loader = map_loader(
            net,
            &map,
            &self.home,
            &download_dirs(&self.mod_dir, &self.fs_game),
            allow_download(&self.shell),
            self.fs.vanilla(),
        );
        *phase = Phase::Loading {
            loader: Box::new(loader),
            download: None,
            screen: Vec::new(),
        };
        self.set_title(format!("{} — loading {map}", version_tag()));
        Ok(())
    }

    /// Does what the loader of `map` asked for.
    fn load_step(&mut self, tick: &Tick, map: &str, action: loading::Action) -> Result<()> {
        let Mode::Online(online) = &mut self.mode else {
            unreachable!()
        };
        let OnlineGame { net, phase, .. } = &mut **online;
        let Phase::Loading { download, .. } = phase else {
            unreachable!()
        };
        match action {
            loading::Action::BeginDownload { remote, dest } => {
                let pak = cod4_loading::Download {
                    name: remote.rsplit('/').next().unwrap_or(&remote).to_string(),
                    got: 0,
                    size: 0,
                    started: tick.now,
                };
                *download = Some(Box::new((pak, Default::default())));
                let server = net.transport().server_addr();
                net.set_download_list(download_list(&self.home, server));
                net.begin_download(&remote, &dest)
                    .map_err(|e| net::JoinError::download(remote, format!("{e:#}")).into())
            }
            loading::Action::Reopen => {
                *download = None;
                let feed = net.gamestate().map_or(0, |g| g.checksum_feed);
                self.reopen_search_path(self.fs_game.clone(), self.fs_lists.clone())?;
                // `CL_DownloadsComplete`'s `FS_Restart`.
                self.fs.restart_fake_checksum();
                self.fs_feed = feed;
                Ok(())
            }
            loading::Action::FinishDownloads => {
                net.finish_downloads();
                Ok(())
            }
            // The server's files, whatever is in them.
            loading::Action::Ready => fatal::contained(map, || self.enter_map(tick, map)),
            loading::Action::Failed(why) => Err(anyhow!(why)),
            loading::Action::Wait(_) => Ok(()),
        }
    }

    fn enter_map(&mut self, tick: &Tick, map: &str) -> Result<()> {
        // The console and the menus stand over the screen: no step is drawn under them.
        let covered = self.console.visible() || self.ui.active();
        let Some(r) = &mut self.renderer else {
            unreachable!()
        };
        let Mode::Online(online) = &mut self.mode else {
            unreachable!()
        };
        let OnlineGame { net, phase, player } = &mut **online;
        let LocalPlayer {
            input,
            predictor,
            view,
            join,
            ..
        } = player;
        r.set_image_gamma(image_gamma(
            &mut self.shell,
            self.ignore_hw_gamma,
            self.fs.game(),
        ));
        let screen = match phase {
            Phase::Loading { screen, .. } if !covered => Some(std::mem::take(screen)),
            _ => None,
        };
        let steps = LoadSteps {
            screen,
            tick: *tick,
        };
        let t_load = Instant::now();
        *phase = load_map(
            map,
            net,
            &mut self.fs,
            &mut self.audio,
            &mut self.world,
            r,
            self.window.as_deref(),
            &mut self.title,
            &steps,
        )?;
        vcod_common::laps::span(t_load, || format!("load_map {map}"));
        // `CL_DownloadsComplete`; a pure server drops a client without it.
        let feed = net.gamestate().map_or(0, |g| g.checksum_feed);
        net.send_reliable(&self.fs.pure_command(feed, net.protocol().pure_dlls));
        view.set_protocol(net.protocol());
        prewarm_viewmodels(view, r, &self.fs, net.configstrings());
        steps.draw(r, &self.fs, 0.46);
        if let Phase::Live(live) = &mut *phase {
            prewarm_level(&mut self.fx, r, &self.fs, net, live, Some(&steps));
        }
        self.audio.prewarm(&self.fs);
        fresh_cgame(
            view,
            input,
            predictor,
            self.hud.as_mut(),
            &mut self.flame,
            &mut self.quick_chat,
        );
        cgame_init(view, join, &mut self.shell, &self.fs, net, &mut self.config)
            .map_err(anyhow::Error::msg)?;
        let t_menus = Instant::now();
        load_script_menus(
            &mut self.ui,
            &self.fs,
            &self.shell,
            net.configstrings(),
            &net.protocol().cs,
        )
        .map_err(anyhow::Error::msg)?;
        vcod_common::laps::span(t_menus, || "script menus".into());
        let cvar = |c: &str| join.cvars.get(c, net.configstrings(), &self.shell);
        let hud = self.hud.as_ref();
        prewarm_hud(hud, &self.ui, &self.shell, r, &self.fs, net, phase, &cvar);
        Ok(())
    }

    /// The connect screen, or the loading screen once nothing is to be fetched, chat and the votes
    /// still flowing through the normal HUD build over it.
    fn loading_frame(&mut self, tick: &Tick, hud_quads: &mut Vec<hud::HudQuad>) -> renderer::Frame {
        let (Mode::Online(online), Some(r)) = (&mut self.mode, &self.renderer) else {
            unreachable!()
        };
        let OnlineGame { net, phase, .. } = &mut **online;
        let (loc, size) = (&self.localized, r.screen_size());
        let info = |k| net::info_value_for_key(net.configstring(0), k).unwrap_or("");
        let (download, loads) = match phase {
            Phase::Connecting => (&mut None, false),
            Phase::Loading {
                loader, download, ..
            } => (download, !loader.fetches()),
            Phase::Live(_) => (&mut None, true),
        };
        *hud_quads = if loads {
            let map = info("mapname");
            let picture = map_picture(&self.fs, map);
            let titles = [picture.as_str(), info("g_gametype"), map];
            self.ui.loading_screen(size, titles, loc)
        } else {
            let head = self.connect_addr.as_deref().map_or(String::new(), |a| {
                fill(&loc.translate("@EXE_CONNECTINGTO"), &[a])
            });
            let (name, sent, message) = net.join_stage();
            let stage = match download {
                Some(_) => String::new(),
                None => fill(loc.get(name).unwrap_or(name), &[&sent.to_string()]),
            };
            let message = loc.message(message);
            let mut screen = self.ui.connect_screen(size, &head, &stage, &message);
            if let Some((pak, left)) = download.as_deref_mut() {
                screen.extend(self.ui.download_lines(size, pak, left, loc));
            }
            screen
        };
        if let Some(hud) = &mut self.hud {
            let (screen_w, screen_h) = r.screen_size();
            hud_quads.extend(hud.build(&hud::HudFrame {
                now: tick.time,
                screen_w,
                screen_h,
                configstrings: net.configstrings(),
                clients: &BTreeMap::new(),
                protocol: net.protocol(),
                server_time: 0,
                snap_time: 0,
                ps: None,
                snap_ps: None,
                entities: &vcod_common::net::snapshot::EntityMap::new(),
                predicted: None,
                weapons: &[],
                localized: &self.localized,
                view_yaw: 0.0,
                eye: [0.0; 3],
                fov: camera::DEFAULT_FOV_DEG,
                entity_origin: &|_| None,
                turret_weapon: None,
                vehicle_turret_yaw: None,
                cvar: &|n| self.shell.cvar(n).map(str::to_string),
                bound_key: &|_| None,
                draw: hud::DrawToggles::default(),
                weapon_select: 0,
                own_client: None,
                crosshair_client: None,
                server_address: None,
                interrupted: false,
            }));
        }
        if let Phase::Loading { screen, .. } = phase {
            screen.clone_from(hud_quads);
        }
        if loads {
            let done = f32::from(u8::from(matches!(phase, Phase::Live(_))));
            hud_quads.extend(load_bar(size, done));
        }
        empty_frame(tick)
    }

    /// The search path of a gamestate's `fs_game` and pak lists (docs/research/cod11-front-end.md,
    /// section 16). A demo's systeminfo sets neither (CoDMP.exe 0x415eb0).
    fn gamestate_search_path(&mut self) -> Result<()> {
        let Mode::Online(online) = &self.mode else {
            return Ok(());
        };
        let net = &online.net;
        let feed = net.gamestate().map_or(0, |g| g.checksum_feed);
        let (game, lists) = if net.is_demo() {
            (self.fs_game.clone(), self.fs_lists.clone())
        } else {
            (
                self.fs_game_cvar(),
                ServerPaks::of(net.configstring(1), self.fs.game()),
            )
        };
        let game_moved = game != self.fs_game;
        let pure = lists.pure().is_some();
        let new_pure = pure && lists.pure() != self.fs_lists.pure();
        if game_moved || !self.fs.reads_same_under(&lists) {
            log::info!(
                "fs_game {}{}: restarting the search path",
                game.as_deref().unwrap_or("(none)"),
                if pure { ", pure server" } else { "" },
            );
            self.reopen_search_path(game, lists)?;
            restart_ui(
                &mut self.ui,
                &mut self.shell,
                &self.fs,
                &self.home,
                &self.mod_dir,
            );
        } else {
            self.fs_lists = lists;
        }
        // The fake checksum's clears (cod11-server-handshake.md, "Loose files"; CoDMP.exe
        // 0x416258..0x416273 for 1.1).
        if new_pure {
            self.fs.pure_list_fake_checksum();
        }
        if game_moved || feed != self.fs_feed {
            self.fs.restart_fake_checksum();
            self.fs_feed = feed;
        }
        Ok(())
    }

    /// True when a gamestate came.
    pub(crate) fn online_events(
        &mut self,
        tick: &Tick,
        events: &[net::NetEvent],
        fatal: &mut Option<anyhow::Error>,
        demo_over: &mut bool,
    ) -> bool {
        let Tick { time, local_ms, .. } = *tick;
        let Some(r) = &mut self.renderer else {
            unreachable!()
        };
        let Mode::Online(online) = &mut self.mode else {
            unreachable!()
        };
        let OnlineGame { net, phase, player } = &mut **online;
        let LocalPlayer {
            input,
            predictor,
            view,
            join,
            ..
        } = player;
        let mut gamestate_ready = false;
        // `cg.time` as the cgame reads the events at, 0 before its first snapshot.
        let cg_now = match &*phase {
            Phase::Live(live) => live.clock.time_at(
                local_ms as i32,
                self.shell.cvar_i32("cl_timeNudge"),
                Default::default(),
            ),
            _ => None,
        }
        .unwrap_or(0);
        for ev in events {
            if let net::NetEvent::Chat { team, .. } = ev
                && !hud::chat::takes(*team, self.shell.cvar_bool("cg_teamChatsOnly"))
            {
                continue;
            }
            if let Some(hud) = &mut self.hud {
                let p = net.protocol();
                let bound = |cmd: &str| bound_key(&self.shell, &self.localized, p, cmd);
                hud.on_net_event(ev, time, &self.localized, &bound);
            }
            match ev {
                // `player_talk` with every chat line, as
                // `CG_ServerCommand`'s `h`/`i` play it.
                net::NetEvent::Chat { text, .. } => {
                    console::log::print(&self.localized.message(text));
                    self.audio.play_local(&self.fs, "player_talk");
                }
                net::NetEvent::Print(s) => console::log::print(s),
                net::NetEvent::Dropped(why) => *fatal = Some(anyhow!("{why}")),
                net::NetEvent::DemoEnded(_) => *demo_over = true,
                net::NetEvent::OutOfBand(text) => {
                    if let Phase::Live(live) = &mut *phase
                        && let Some(loads) = ServerLoads::parse(text)
                    {
                        live.server_loads = Some(loads);
                    }
                }
                net::NetEvent::ConfigstringChanged(3) => {
                    self.audio
                        .ambient_configstring(&self.fs, net.configstring(3), cg_now);
                }
                // Off a command only: retail does not read the gamestate's (uo cgame 0x30039313).
                net::NetEvent::ConfigstringChanged(CS_WIND_V22) if net.protocol().is_uo() => {
                    self.fx.set_wind(net.configstring(CS_WIND_V22));
                }
                // `CG_ConfigStringModified` re-runs
                // `CG_RegisterItems` on CS 8 (cgame 0x3002c70a).
                net::NetEvent::ConfigstringChanged(8) if matches!(phase, Phase::Live(_)) => {
                    prewarm_viewmodels(view, r, &self.fs, net.configstrings());
                }
                // A mirror slot writes every pair into the
                // console again (cgame 0x3002c72a).
                net::NetEvent::ConfigstringChanged(i)
                    if matches!(phase, Phase::Live(_)) && join.cvars.in_mirror(*i) =>
                {
                    let out = join
                        .cvars
                        .apply_mirror(net.configstrings(), &mut self.shell);
                    cvar_effects(&self.shell, net, &mut self.config, out);
                }
                // `j/k/l` is quick chat; `s <idx>` is the announcer.
                net::NetEvent::ServerCommand(tokens) => {
                    let cmd = tokens.first().map_or("", String::as_str);
                    match cmd {
                        // `CG_MapRestart` (cgame 0x3002ca60, events doc 9.8).
                        _ if play::join::is_map_restart(tokens) => {
                            join.on_restart();
                            let out = join.cvars.on_map_restart(&mut self.shell);
                            cvar_effects(&self.shell, net, &mut self.config, out);
                            // The next snapshot runs the respawn reset (0x30028a70) whatever its
                            // spawn count.
                            view.map_restart();
                            input.new_gamestate();
                            self.fx.clear();
                            r.clear_marks();
                            self.audio.stop_all();
                            self.audio
                                .ambient_configstring(&self.fs, net.configstring(3), cg_now);
                            input.force_stance(play::input::Stance::Stand);
                            let closes = play::join::RestartCloses::for_command(
                                tokens,
                                net.protocol().is_v1(),
                                net.protocol().is_uo(),
                            );
                            let out = self.ui.map_restart(closes, &self.shell);
                            self.ui_pending.extend(out);
                            // the last syscall re-pegs the clock,
                            // unless the snapshot is `SNAPFLAG_NOT_ACTIVE`
                            if let Phase::Live(live) = &mut *phase
                                && net
                                    .snapshots()
                                    .newest()
                                    .is_some_and(|s| s.snap_flags & 2 == 0)
                            {
                                live.clock.map_restart();
                            }
                        }
                        // UO's `F <ms>`, `rewindFx` (uo cgame
                        // 0x3003ac90, trap 0xf0).
                        "F" if net.protocol().is_uo() => {
                            if let Some(ms) = tokens.get(1).and_then(|t| t.parse::<i32>().ok()) {
                                self.fx.rewind(ms as f32);
                            }
                        }
                        // `v` sets a client cvar in the console's store. A UO seat's `v cl_stance
                        // 0` (game 0x8998d) moves vcod's stance, which lives in the input.
                        "v" => {
                            if let Some(out) = join.cvars.on_server_command(tokens, &mut self.shell)
                            {
                                cvar_effects(&self.shell, net, &mut self.config, out);
                                if tokens[1].eq_ignore_ascii_case("cl_stance") {
                                    let value = tokens.get(2).map_or("", String::as_str);
                                    input.force_stance(match value.trim() {
                                        "1" => play::input::Stance::Crouch,
                                        "2" => play::input::Stance::Prone,
                                        _ => play::input::Stance::Stand,
                                    });
                                }
                            }
                        }
                        // `a <weapon>` selects (cgame 0x3002e139).
                        "a" => input.server_select(tokens.get(1).map_or("", String::as_str)),
                        // `g`, the bold game message, beeps.
                        "g" => {
                            self.audio.play_local(&self.fs, "game_message");
                        }
                        "E" => {
                            let shot = screenshot::auto_command(
                                net.protocol().is_v1(),
                                self.shell.cvar("cg_autoscreenshot").unwrap_or("0"),
                                self.shell.cvar("name").unwrap_or(""),
                                play::demos::stamp_now,
                            );
                            if shot.is_some() {
                                self.shot = shot;
                            }
                        }
                        "C" | "D" => match play::demos::auto_command(
                            cmd,
                            net.protocol(),
                            self.shell.cvar("cg_autodemo").unwrap_or("0"),
                            self.shell.cvar("name").unwrap_or(""),
                            play::demos::stamp_now,
                        ) {
                            Some(play::demos::AutoRecord::Start(name)) => {
                                let dirs = demo_dirs(
                                    self.config.path(),
                                    &self.home,
                                    &self.fs_game,
                                    &self.mod_dir,
                                    &self.shell,
                                );
                                let (Ok(line) | Err(line)) =
                                    start_record(net, &dirs[0], Some(&name));
                                console::log::print(&line);
                            }
                            Some(play::demos::AutoRecord::Stop) => {
                                if net.stop_recording().unwrap_or(false) {
                                    console::log::print("Stopped demo.");
                                }
                            }
                            None => {}
                        },
                        _ => {}
                    }
                    // The menus, quick chat and the sounds see every command, after the above.
                    use play::join::MenuCommand;
                    // A demo answers no menu.
                    let menu = if net.is_demo() {
                        None
                    } else {
                        join.on_server_command(tokens, net.configstrings(), net.server_id())
                    };
                    match menu {
                        Some(MenuCommand::Send(cmd)) => net.send_reliable(&cmd),
                        Some(MenuCommand::Popup {
                            name,
                            index,
                            no_mouse,
                        }) => {
                            let mut out = Vec::new();
                            self.ui
                                .set_server_cvars(join.cvars.all(net.configstrings(), &self.shell));
                            if !self
                                .ui
                                .open_script_popup(&name, no_mouse, &self.shell, &mut out)
                                && let Some(noop) = join.wait(play::join::Waiting {
                                    name,
                                    index,
                                    no_mouse,
                                })
                            {
                                net.send_reliable(&noop);
                            }
                            self.ui_pending.extend(out);
                        }
                        Some(MenuCommand::Close) => {
                            let out = self.ui.close_script_popup(&self.shell);
                            self.ui_pending.extend(out);
                        }
                        None => {}
                    }
                    let newest = net.snapshots().newest();
                    let protocol = net.protocol();
                    let quick_chat = self.quick_chat.on_server_command(&self.fs, tokens, |num| {
                        newest
                            .and_then(|s| s.clients.get(&num))
                            .map(|c| c.get(protocol, CsField::Team))
                    });
                    if !quick_chat {
                        self.audio
                            .on_server_command(&self.fs, tokens, net.configstrings());
                    }
                }
                net::NetEvent::GamestateReady => {
                    join.set_layout(net.protocol().cs);
                    join.on_gamestate();
                    // The UI catcher goes down with it, so an
                    // in-game menu closes (CoDMP.exe 0x40ffb0).
                    self.ui.close_all();
                    gamestate_ready = true;
                    predictor.fall_heights =
                        pmove::FallHeights::from_systeminfo(net.configstring(1));
                    system_info_changed(&mut self.shell, net, &mut self.config);
                }
                net::NetEvent::ConfigstringChanged(1) => {
                    predictor.fall_heights =
                        pmove::FallHeights::from_systeminfo(net.configstring(1));
                    system_info_changed(&mut self.shell, net, &mut self.config);
                }
                _ => {}
            }
        }

        // The cgame offers a refused `t` again each frame
        // (cgame_mp_x86.dll 0x3002dd10).
        if let Some(w) = join.waiting() {
            let mut out = Vec::new();
            self.ui
                .set_server_cvars(join.cvars.all(net.configstrings(), &self.shell));
            if self
                .ui
                .open_script_popup(&w.name, w.no_mouse, &self.shell, &mut out)
            {
                join.opened_waiting();
            }
            self.ui_pending.extend(out);
        }
        if self.ui.active() {
            self.ui
                .set_server_cvars(join.cvars.all(net.configstrings(), &self.shell));
        }

        // One quick-chat line per second, played and shown
        // like a chat line (retail queues text + alias).
        if let Some(line) = self.quick_chat.drain(time) {
            // `cg_noVoiceChats` drops the sound and the icon, not the
            // text (cgame 0x3002d473).
            let voice = !self.shell.cvar_bool("cg_noVoiceChats");
            if voice && let Some(s) = net.snapshots().newest() {
                let viewer = s.ps.get(net.protocol(), PsField::ClientNum);
                let ms = f64::from(self.shell.cvar_f32("cg_voiceSpriteTime"));
                self.quick_chat.show_sprite(&line, viewer, time, ms);
            }
            let name = net
                .snapshots()
                .newest()
                .and_then(|s| s.clients.get(&line.client_num))
                .map(|c| c.name(net.protocol()))
                .unwrap_or_else(|| format!("player {}", line.client_num));
            console::log::print(&format!("{name}: {}", line.text));
            if let Some(hud) = &mut self.hud {
                let now_ms = (time * 1000.0) as i32;
                hud.chat.push(&format!("{name}: {}", line.text), now_ms);
            }
            if voice {
                self.audio.play(&self.fs, line.cue);
            }
        }

        // Re-send `score` every 2 s while Tab is held, as the
        // stock client does (cod11-hud-protocol.md, section 4).
        if let Some(hud) = &mut self.hud
            && hud.scoreboard.due(time)
        {
            net.send_reliable("score");
            hud.scoreboard.mark_requested(time);
        }
        gamestate_ready
    }

    /// The soak's keys for this frame's cmds.
    #[cfg(feature = "testing")]
    fn soak_keys(&mut self, time: f32) {
        if let Some(soak) = &mut self.soak
            && let Mode::Online(online) = &mut self.mode
            && !online.net.is_demo()
        {
            let OnlineGame { net, phase, player } = &mut **online;
            let ps = match &*phase {
                Phase::Live(_) => net.snapshots().newest().map(|s| &s.ps),
                _ => None,
            };
            let menu_up = self.ui.active();
            let (wire, info) = (net.protocol(), net.configstring(0));
            let feet = player.cam.pos;
            soak.act(&mut player.input, ps, wire, info, feet, time, menu_up);
        }
    }

    /// The demo clock and the cmds.
    pub(crate) fn online_cmds(
        &mut self,
        tick: &Tick,
        gamestate_ready: bool,
        demo_clock: play::clock::DemoClock,
    ) {
        #[cfg(feature = "testing")]
        self.soak_keys(tick.time as f32);
        let local_ms = tick.local_ms;
        let Mode::Online(online) = &mut self.mode else {
            unreachable!()
        };
        let OnlineGame { net, phase, player } = &mut **online;
        let LocalPlayer {
            input,
            cmd_clock,
            cmd_ring,
            predictor,
            ..
        } = player;
        if gamestate_ready {
            cmd_clock.reset();
            cmd_ring.clear();
            predictor.reset();
        }
        if net.is_demo()
            && !gamestate_ready
            && let (Phase::Live(live), Some(s)) = (&mut *phase, net.snapshots().newest())
        {
            let nudge = self.shell.cvar_i32("cl_timeNudge");
            live.clock
                .update_demo(local_ms as i32, s.server_time.raw(), nudge, demo_clock);
        }
        // Only with the map up: the first cmd after a gamestate enters the client into the world
        // (docs/protocol-1.1.md, "Entering the world"). A demo sends none.
        if matches!(phase, Phase::Live(_))
            && !gamestate_ready
            && !net.is_demo()
            && net.state() == net::NetState::Active
        {
            let realtime = local_ms as i32;
            // Before the first snapshot there is no clock yet;
            // the entering cmd goes out on the gamestate's.
            let server_now = match (&mut *phase, net.snapshots().newest()) {
                (Phase::Live(live), Some(s)) => {
                    let nudge = self.shell.cvar_i32("cl_timeNudge");
                    live.clock.update(
                        realtime,
                        play::clock::SnapTimes {
                            newest: s.server_time.raw(),
                            prev: net.snapshots().before_newest().map(|s| s.server_time.raw()),
                            num: s.message_num,
                        },
                        nudge,
                    );
                    live.clock.cmd_time(s.server_time.raw())
                }
                _ => net.server_clock_ms(),
            };
            let times = cmd_clock.due(server_now);
            if !times.is_empty() {
                let weapons = match &*phase {
                    Phase::Live(live) => live.weapons.as_slice(),
                    _ => &[],
                };
                let held = net
                    .snapshots()
                    .newest()
                    .map_or_else(play::input::Held::default, |s| {
                        play::input::Held::from_ps(&s.ps, net.protocol(), weapons)
                    });
                input.sync(&held);
                // The cgame writes the cvar (0x30037f20, 0x30028a70).
                if input.take_run_reset() {
                    self.shell.execute("set cl_run 1");
                }
                input.cl_run = play::input::ClRun(self.shell.cvar_i32("cl_run"));
                input.go_stand.jump_time = self.shell.cvar_i32("cl_goStandJumpTime");
                input.go_stand.now = realtime;
                input.talking = play::input::talking(
                    self.console.open,
                    self.ui.active(),
                    self.hud.as_ref().is_some_and(|h| h.chat_field.is_some()),
                    self.shell.int("cl_bypassMouseInput"),
                );
                for &t in &times {
                    cmd_ring.push(input.build(t, &held));
                }
            }
            let lan = net.transport().is_lan();
            let max_packets = self.shell.cvar_i32("cl_maxpackets");
            if cmd_ring.packet_due(realtime, lan, max_packets) {
                let dup = self.shell.cvar_i32("cl_packetdup");
                net.send_cmds(&cmd_ring.packet(realtime, dup));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::gamestate::Gamestate;
    use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V22};

    /// An app at a demo of `p` that is one gamestate, `cs` its configstrings.
    fn app_on(p: &'static Cod1Wire, cs: &[(usize, &str)]) -> App {
        let mut gs = Gamestate {
            configstrings: vec![String::new(); p.transport.max_configstrings],
            ..Default::default()
        };
        for &(i, v) in cs {
            gs.configstrings[i] = v.into();
        }
        let huff = net::huffman::Huffman::new();
        let msg = net::demo::gamestate_message(p, &huff, 0, &gs);
        let mut w = net::demo::DemoWriter::new(Vec::new());
        w.write_message(1, &msg).unwrap();
        let data = w.finish().unwrap();
        let net = net::NetClient::play_demo(net::UdpTransport::none(), Instant::now(), p, data);
        let fs = Pk3Fs::empty();
        let mut app = crate::tests::bare_app_on(fs);
        app.mode = online_mode(net, None, None);
        app
    }

    /// The updated file lands beside the old pak. A join the lists change nothing for keeps the
    /// search path, and with it the overlay.
    #[test]
    fn an_updated_pak_wins_over_the_old_one_at_the_join() {
        use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V6};
        use vcod_common::testing::pk3_with;
        for (p, base, stock, folder) in [
            (&PROTOCOL_V1, "main", "pak0", false),
            (&PROTOCOL_V6, "main", "pak0", false),
            (&PROTOCOL_V22, "uo", "pakuo00", false),
            (&PROTOCOL_V22, "uo", "pakuo00", true),
        ] {
            let write = |root: &std::path::Path, name: &str, file: &str, text: &str| {
                std::fs::create_dir_all(root.join(base)).unwrap();
                let pak = root.join(base).join(format!("{name}.pk3"));
                std::fs::write(pak, pk3_with(&[(file, text.as_bytes())])).unwrap();
            };
            let home = tempfile::tempdir().unwrap();
            write(home.path(), stock, "maps/mp/mp_x.bsp", "");
            let fs = Pk3Fs::open(&home.path().join(base)).unwrap();
            let mut app = crate::tests::bare_app_on(fs);
            let own = tempfile::tempdir().unwrap();
            let folder = folder.then(|| own.path());
            app.home = Home::new(home.path(), folder);
            app.mod_dir = base.into();
            for (version, reopens) in [("0", true), ("1", true), ("1", false), ("0", true)] {
                let served = tempfile::tempdir().unwrap();
                write(served.path(), stock, "maps/mp/mp_x.bsp", "");
                let menus = b"{ loadMenu { \"ui_mp/z.menu\" } }";
                let menu = b"{ menuDef { name \"sent\" } }";
                let mod_pak = pk3_with(&[
                    ("vcod/f.txt", version.as_bytes()),
                    ("ui_mp/menus.txt", menus),
                    ("ui_mp/z.menu", menu),
                    ("default_mp.cfg", b"sent"),
                ]);
                std::fs::write(served.path().join(base).join("zzz_mod.pk3"), mod_pak).unwrap();
                app.fs.overlay("kept", Vec::new());
                join_until_loaded(&mut app, p, &served.path().join(base));
                let case = format!("{} version {version}", p.transport.short_version);
                let read = app.fs.read("vcod/f.txt");
                assert_eq!(read.as_deref(), Some(version.as_bytes()), "{case}");
                assert_eq!(app.fs.contains("kept"), !reopens, "{case}: reopened");
            }
            // The same server again, and off it: its menus and configs count there alone.
            let served = tempfile::tempdir().unwrap();
            write(served.path(), stock, "maps/mp/mp_x.bsp", "");
            let own = Home::new(home.path(), folder).root().join(base);
            std::fs::copy(
                own.join("zzz_mod.pk3"),
                served.path().join(base).join("zzz_mod.pk3"),
            )
            .unwrap();
            for on_it in [false, true, false] {
                match on_it {
                    true => join_until_loaded(&mut app, p, &served.path().join(base)),
                    false => app.leave_fs_game(),
                }
                let case = format!("{} on its server: {on_it}", p.transport.short_version);
                let origin = console::shell::Origin::Menu;
                let cfg = exec_text(&app.fs, &[], "default_mp.cfg", origin);
                assert_eq!(cfg.is_some(), on_it, "{case}: exec");
                assert_eq!(app.ui.has_menu("sent"), on_it, "{case}: menus");
                assert!(app.fs.contains("vcod/f.txt"), "{case}: the rest");
            }
            let paks = |root: &std::path::Path| {
                let files = std::fs::read_dir(root.join(base)).unwrap().flatten();
                files
                    .filter(|f| f.path().extension().is_some_and(|e| e == "pk3"))
                    .count()
            };
            if let Some(folder) = folder {
                assert_eq!(
                    (paks(home.path()), paks(folder)),
                    (1, 2),
                    "the home folder's"
                );
            }
        }
    }

    /// A vcod-server of one protocol on mp_x over the paks of a folder, on a clock of its own.
    struct Served {
        sv: vcod_server::Server,
        sock: std::net::UdpSocket,
        client: Option<std::net::SocketAddr>,
        now: Instant,
    }

    impl Served {
        /// `app` connects to it.
        fn join(app: &mut App, p: &'static Cod1Wire, dir: &std::path::Path) -> Served {
            let now = Instant::now();
            let cfg = vcod_server::ServerConfig {
                map: "mp_x".into(),
                hostname: "paks".into(),
                max_clients: 4,
                gametype: "dm".into(),
                test_entities: 0,
                trace: false,
                bots: 0,
                bots_shoot: false,
            };
            let mut sv = vcod_server::Server::new(cfg, now);
            sv.set_protocol(p);
            sv.test_mount_paks(std::rc::Rc::new(Pk3Fs::open(dir).unwrap()));
            let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            sock.set_nonblocking(true).unwrap();
            let addr = sock.local_addr().unwrap().to_string();
            let net = net::NetClient::connect(&addr).unwrap();
            app.mode = online_mode(net, None, None);
            Served {
                sv,
                sock,
                client: None,
                now,
            }
        }

        /// 50 ms of the server.
        fn step(&mut self) {
            self.now += std::time::Duration::from_millis(50);
            let mut buf = [0u8; 4096];
            vcod_common::net::recv_each(&self.sock, &mut buf, |d, from| {
                self.sv.handle_packet(from, d, self.now);
            });
            self.sv.tick(self.now);
            for (to, packet) in self.sv.take_outgoing() {
                self.sock.send_to(&packet, to).unwrap();
                self.client = Some(to);
            }
            vcod_common::testing::loopback_delivered();
        }
    }

    /// Joins a server of `p` over the paks of `dir`, up to where `app` would load the map.
    fn join_until_loaded(app: &mut App, p: &'static Cod1Wire, dir: &std::path::Path) {
        let mut served = Served::join(app, p, dir);
        for _ in 0..2000 {
            served.step();
            let now = served.now;
            let Mode::Online(online) = &mut app.mode else {
                unreachable!()
            };
            let events = online.net.pump_at(now);
            if events.contains(&net::NetEvent::GamestateReady) {
                app.gamestate_search_path().unwrap();
                if app.starts_load() {
                    app.begin_load().unwrap();
                    continue;
                }
            }
            let Mode::Online(online) = &mut app.mode else {
                continue;
            };
            let Phase::Loading { loader, .. } = &mut online.phase else {
                continue;
            };
            match loader.step(&events, online.net.download_progress(), true, now) {
                loading::Action::Ready => return,
                action => app.load_step(&tick(), "mp_x", action).unwrap(),
            }
        }
        panic!("{}: the map never came to load", p.transport.short_version);
    }

    /// From a pak on its way over the map's picture to the server's next map.
    #[test]
    fn the_screens_of_a_download_a_load_and_the_server_s_next_map() {
        use vcod_common::net::protocol::PROTOCOL_V1;
        use vcod_common::testing::pk3_with;
        let dir = tempfile::tempdir().unwrap();
        let served = dir.path().join("main");
        std::fs::create_dir(&served).unwrap();
        let pak = |name: &str, files: &[(&str, &[u8])]| {
            std::fs::write(served.join(name), pk3_with(files)).unwrap();
        };
        pak("pak0.pk3", &[("maps/mp/mp_x.bsp", b"")]);
        let many_blocks: Vec<u8> = (0..300_000u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
            .collect();
        pak("zzz.pk3", &[("levelshots/mp_x.tga", &many_blocks)]);
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("main")).unwrap();
        std::fs::copy(served.join("pak0.pk3"), home.path().join("main/pak0.pk3")).unwrap();
        let fs = Pk3Fs::open(&home.path().join("main")).unwrap();
        let mut app = crate::tests::bare_app_on(fs);
        app.home = Home::new(home.path(), None);
        app.mod_dir = "main".into();
        let Some((r, _)) = Renderer::headless_sized(&app.fs, false, 1, (640, 480)) else {
            return;
        };
        app.renderer = Some(r);
        app.hud = Some(hud::tests::bare_hud());
        app.ui = crate::frontend::tests::connect_ui();
        let mut server = Served::join(&mut app, &PROTOCOL_V1, &served);
        let mut t = tick();
        let mut frame = |app: &mut App, now: Instant| {
            (t.now, t.local_ms, t.time) = (now, t.local_ms + 50.0, t.time + 0.05);
            let (mut quads, mut fatal, mut over) = (Vec::new(), None, false);
            app.online_frame(&t, &mut quads, &mut fatal, &mut over);
            (quads, fatal)
        };
        let red = |q: &&hud::HudQuad| q.rgba == [1.0, 0.0, 0.0, 0.15];
        let (mut shares, mut screens) = (Vec::new(), Vec::new());
        let failed = (0..2000).find_map(|_| {
            server.step();
            let (quads, fatal) = frame(&mut app, server.now);
            // the narrowest of the three bands
            shares.extend(quads.iter().rfind(red).map(|q| q.verts[2][0]));
            let first = quads.first().map(|q| q.texture.to_string());
            if screens.last() != first.as_ref() {
                screens.extend(first);
            }
            fatal
        });
        assert!(failed.is_some(), "an empty bsp");
        assert_eq!(screens, ["$default:menu/art/unknownmap", "levelshots/mp_x"]);
        assert!(shares.is_sorted() && shares[0] < 20.0, "{shares:?}");
        assert!(
            shares.iter().any(|w| (310.0..330.0).contains(w)),
            "{shares:?}"
        );

        let Mode::Online(online) = &mut app.mode else {
            unreachable!()
        };
        let live = LivePhase::new(vcod_common::collision::test_world(&[]), Vec::new());
        online.phase = Phase::Live(Box::new(live));
        let waits = |quads: &[hud::HudQuad]| {
            let first = quads.first();
            first.is_some_and(|q| &*q.texture == "levelshots/mp_x" && q.rgba[0] == 0.75)
        };
        let word = b"\xff\xff\xff\xffloadingnewmap\nmp_x\ntdm";
        let (quads, _) = frame(&mut app, server.now);
        let filled = &quads.last().unwrap().verts;
        assert_eq!(&*quads[0].texture, "levelshots/mp_x", "no snapshot yet");
        assert_eq!(filled[1][0] - filled[0][0], 238.0, "all of it loaded");
        for (case, word, silent) in [
            ("a silent server", None, true),
            ("snapshots", None, false),
            ("the word and snapshots", Some(word), false),
            ("the word, then silence", None, true),
        ] {
            if let Some(word) = word {
                server.sock.send_to(word, server.client.unwrap()).unwrap();
                vcod_common::testing::loopback_delivered();
            }
            for _ in 0..80 {
                match silent {
                    true => server.now += std::time::Duration::from_millis(50),
                    false => server.step(),
                }
                let (quads, fatal) = frame(&mut app, server.now);
                assert!(fatal.is_none(), "{case}: {fatal:?}");
                if waits(&quads) {
                    assert!(case == "the word, then silence", "{case}");
                    return;
                }
            }
        }
        panic!("the server's next map never showed");
    }

    fn tick() -> Tick {
        Tick {
            now: Instant::now(),
            dt: 0.0,
            elapsed: Default::default(),
            time: 0.0,
            local_ms: 0.0,
            cull: renderer::CullMode::On,
            blood: true,
            eject_brass: true,
            aspect: 4.0 / 3.0,
            widescreen: false,
        }
    }

    /// `CL_SetCGameTime` (CoDMP.exe 0x404d60): a `timedemo` steps 50 ms a frame, a `demo` runs on
    /// the wall.
    #[test]
    fn a_timedemo_steps_the_frame_clock_with_the_demo() {
        let step = Some(std::time::Duration::from_millis(50));
        let mut app = app_on(&PROTOCOL_V22, &[]);
        let Mode::Online(online) = &mut app.mode else {
            unreachable!()
        };
        let live = LivePhase::new(vcod_common::collision::test_world(&[]), Vec::new());
        online.phase = Phase::Live(Box::new(live));
        assert_eq!(app.timedemo_step(), None, "UO's demo");
        app.shell.execute("set timedemo 1");
        assert_eq!(app.timedemo_step(), step, "UO's timedemo");
        let data = include_bytes!("../../cod2/tests/fixtures/demos/mp_toujane-retail.dm_1");
        app.mode = Mode::Session(FlyCamera::new(Vec3::ZERO, 0.0));
        for (timed, want) in [(false, None), (true, step)] {
            let s = play::cod2::Cod2Session::play_demo(data.to_vec(), timed).unwrap();
            let mut c = cod2_client::Cod2Client::new(None);
            c.session = Some(s);
            app.session = session::Session::Cod2(Box::new(c));
            assert_eq!(app.timedemo_step(), want, "CoD2, timed {timed}");
        }
    }

    /// UO's vote starts at configstring 16, 1.1's at 15, and `^8` is no colour on 1.1. No pak holds
    /// the map.
    #[test]
    fn a_join_names_its_map_a_frame_before_it_loads() {
        let frame = |app: &mut App| -> (Vec<hud::HudQuad>, Option<String>) {
            let (mut quads, mut fatal, mut over) = (Vec::new(), None, false);
            app.online_frame(&tick(), &mut quads, &mut fatal, &mut over);
            (quads, fatal.map(|e| e.to_string()))
        };
        // what the frame lays under the chat
        let shows = |quads: &[hud::HudQuad], screen: &[hud::HudQuad], what: &str| {
            let same = |(a, b): (&hud::HudQuad, &hud::HudQuad)| {
                (a.verts, a.uvs, &a.texture) == (b.verts, b.uvs, &b.texture)
            };
            let drawn = quads.len() >= screen.len() && quads.iter().zip(screen).all(same);
            assert!(drawn, "{what}");
        };
        let join = |message: &str, chat: &str| {
            let cs = [(0, "\\g_gametype\\dm\\mapname\\mp_x"), (15, message)];
            let mut app = app_on(&PROTOCOL_V22, &cs);
            app.renderer = Some(Renderer::headless_sized(&app.fs, false, 1, (64, 64))?.0);
            app.shell.force("g_TeamColor_Allies", "0.25 0.5 0.75");
            let mut hud = hud::tests::bare_hud();
            hud.chat.push(chat, 0);
            app.hud = Some(hud);
            app.ui = crate::frontend::tests::connect_ui();
            Some(app)
        };
        let (Some(mut app), Some(mut plain)) = (join("24/7 rush", "^8a"), join("", "a")) else {
            return;
        };
        app.fs.overlay("levelshots/mp_x.jpg", Vec::new());
        let (quads, fatal) = frame(&mut app);
        assert_eq!(fatal, None);
        let (other, _) = frame(&mut plain);
        for (quads, picture) in [(&quads, "levelshots/mp_x"), (&other, "menu/art/unknownmap")] {
            let titles = [picture, "Deathmatch", "mp_x"];
            let screen = (app.ui).loading_screen((64.0, 64.0), titles, &app.localized);
            shows(quads, &screen, picture);
            let bar = quads[quads.len() - 2..].iter();
            let widths = bar.map(|q| (q.verts[1][0] - q.verts[0][0]).round());
            assert!(widths.eq([24.0, 0.0]), "nothing loaded yet");
        }
        assert!(app.title.ends_with("loading mp_x"));
        assert_eq!(quads.len(), other.len(), "a vote or a code");
        let allies = |q: &hud::HudQuad| q.rgba[..3] == [0.25, 0.5, 0.75];
        assert!(quads.iter().any(allies), "the console's team colour");
        assert_eq!(frame(&mut app).1, Some(couldnt_load("mp_x")), "loaded late");
        // a server that does not answer
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap().to_string();
        plain.mode = online_mode(net::NetClient::connect(&addr).unwrap(), None, None);
        plain.connect_addr = Some("a.host".into());
        let exe = "REFERENCE CONNECTINGTO\nLANG_ENGLISH \"Connecting to %s\"\n\
            REFERENCE AWAITINGCONNECTION\nLANG_ENGLISH \"Awaiting connection...%i\"\n";
        plain.localized.parse_into("exe", exe, "english");
        let (quads, _) = frame(&mut plain);
        let lines = ["Connecting to a.host", "Awaiting connection...1"];
        let screen = (plain.ui).connect_screen((64.0, 64.0), lines[0], lines[1], "");
        assert!(screen[0].texture.ends_with("menu/art/unknownmap"));
        shows(&quads, &screen, "the connect screen");
    }

    mod uo {
        use super::*;
        use vcod_common::net::snapshot::Snapshot;

        /// Each frame of a retail UO capture played as its recorder's demo: the newest snapshot, the
        /// app and the black over the HUD.
        fn play_seat_demo(name: &str, mut each: impl FnMut(&Snapshot, &mut App, f32)) {
            let Some(fs) = vcod_common::testing::uo_fs() else {
                return;
            };
            let Some(mut app) = capture_demo(&PROTOCOL_V22, fs, name) else {
                return;
            };
            let mut t = tick();
            t.dt = 0.05;
            loop {
                t.local_ms += 50.0;
                t.time += 0.05;
                t.now += std::time::Duration::from_millis(50);
                let (mut quads, mut fatal, mut over) = (Vec::new(), None, false);
                app.online_frame(&t, &mut quads, &mut fatal, &mut over);
                assert!(fatal.is_none(), "{fatal:?}");
                if over {
                    return;
                }
                let full = |q: &&hud::HudQuad| q.verts[2] == [64.0; 2] && q.rgba[..3] == [0.0; 3];
                let black = quads.last().filter(full).map_or(0.0, |q| q.rgba[3]);
                let Mode::Online(online) = &app.mode else {
                    unreachable!()
                };
                if let Some(s) = online.net.snapshots().newest().cloned() {
                    each(&s, &mut app, black);
                }
            }
        }

        /// A demo's recorder draws as a followed player (`CG_InterpolatePlayerState`), by the rules of
        /// his own seat. The tank's driver takes three shells, then sits at the gun and gets out.
        #[test]
        fn a_demo_shows_its_recorder_s_seat() {
            let p = &PROTOCOL_V22;
            let view = |s: &Snapshot| [0, 1].map(|i| s.ps.viewangles(p)[i]);
            let (mut seats, mut blacks, mut sways) = (Vec::new(), Vec::new(), Vec::new());
            let (mut hits, mut last) = (0, None::<Snapshot>);
            play_seat_demo("uo-shellveh", |s, app, black| {
                let Mode::Online(online) = &mut app.mode else {
                    unreachable!()
                };
                let cam = &online.player.cam;
                let Phase::Live(live) = &mut online.phase else {
                    unreachable!()
                };
                blacks.push(black);
                let seat = play::seat::of_snapshot(p, s);
                let pos = seat.map_or(0, |(seat, ..)| seat.pos);
                if last.as_ref().is_some_and(|l| pos != seat_of(l)) {
                    seats.push((pos, blacks.len() - 1));
                }
                // The tank's flash is the gunner's own alone.
                let flash = seat.filter(|_| pos == 2).map(|(_, num, _)| num);
                if pos != 0 {
                    assert_eq!(fx::registry::view_flash(p, s, false), flash, "seat {pos}");
                }
                let was = last.replace(s.clone());
                let Some((was, (_, num, _))) = was.filter(|w| seat_of(w) == pos).zip(seat) else {
                    return;
                };
                if pos == 1 {
                    let hit = |s: &Snapshot| s.ps.get(p, PsField::DamageEvent);
                    hits += i32::from(hit(&was) != hit(s));
                    // Drawn between the two newest snapshots' views, a hit's kick left out.
                    let drawn = [-cam.pitch, cam.yaw].map(f32::to_degrees);
                    for ((a, b), at) in view(&was).into_iter().zip(view(s)).zip(drawn) {
                        let out = (a.min(b) - at).max(at - a.max(b));
                        assert!(out < 0.02, "the driver's view {drawn:?} at a hit");
                    }
                } else if let Some(eye) = live.scene.tag_pose(&app.fs, num, "tag_secondary_view") {
                    sways.push(cam.pos.distance(eye.origin));
                }
            });
            if last.is_none() {
                return;
            }
            assert_eq!(hits, 3);
            let order: Vec<i32> = seats.iter().map(|s| s.0).collect();
            assert_eq!(order, [1, 2, 1, 0]);
            for (seat, at) in seats {
                let next = [0, 2, 10, 20].map(|i| blacks[at + i]);
                assert!(
                    next[..2] == [1.0; 2] && (0.1..0.9).contains(&next[2]) && next[3] == 0.0,
                    "into seat {seat}: {next:?}"
                );
            }
            let (most, rest) = (sways.iter().copied().fold(0.0, f32::max), sways[100]);
            assert!(most > 0.5 && rest < 0.01, "the gunner's sway {most} {rest}");

            // The jeep's driver at the wheel, once his view has left it with the sight button: the
            // capture never presses it, so the last frame's sight is put up here.
            let mut drawn = Vec::new();
            play_seat_demo("uo-jeep", |s, app, _| {
                let Mode::Online(online) = &mut app.mode else {
                    unreachable!()
                };
                let Phase::Live(live) = &mut online.phase else {
                    unreachable!()
                };
                if seat_of(s) == 1 {
                    let own = s.ps.get(p, PsField::ClientNum) as u32;
                    drawn.push(live.drawn_pos.contains_key(&own));
                    live.seat_frac = f32::from(drawn.len() > 10);
                }
            });
            assert_eq!(drawn[10..12], [false, true], "his body in the view");
        }

        /// `CG_FireWeapon`'s sound (uo cgame 0x30047fad).
        #[test]
        fn a_tanks_shells_sound_from_its_muzzle() {
            let (mut frames, mut shots, mut seen) = (0, Vec::new(), HashSet::new());
            play_seat_demo("uo-overheat", |_, app, _| {
                frames += 1;
                if frames == 1 {
                    app.audio.mock_mixer();
                    app.audio.on_gamestate("mp_cassino");
                }
                let Mode::Online(online) = &mut app.mode else {
                    unreachable!()
                };
                let Phase::Live(live) = &mut online.phase else {
                    unreachable!()
                };
                for (id, source) in app.audio.voice_sources() {
                    if let audio::cues::Source::Tag { num, pos } = source
                        && seen.insert(id)
                    {
                        let flash = live.scene.tag_pose(&app.fs, num, "tag_flash").unwrap();
                        let hull = live.drawn_pos[&num];
                        shots.push((pos.distance(flash.origin), pos.distance(hull)));
                    }
                }
            });
            if frames > 0 {
                assert_eq!(shots.len(), 2, "{shots:?}");
                let at_muzzle = |&(flash, hull): &(f32, f32)| flash < 1.0 && hull > 100.0;
                assert!(shots.iter().all(at_muzzle), "{shots:?}");
            }
        }

        fn seat_of(s: &Snapshot) -> i32 {
            play::seat::of_snapshot(&PROTOCOL_V22, s).map_or(0, |(seat, ..)| seat.pos)
        }

        /// An app on a retail capture played as a demo, past its map load.
        fn capture_demo(p: &'static Cod1Wire, fs: Pk3Fs, name: &str) -> Option<App> {
            let gs =
                vcod_common::testing::fixture_gamestate(p, &format!("net/gamestate-{name}.bin"));
            let msg = net::demo::gamestate_message(p, &net::huffman::Huffman::new(), 0, &gs);
            let mut w = net::demo::DemoWriter::new(Vec::new());
            w.write_message(0, &msg).unwrap();
            let mut data = w.finish().unwrap();
            data.truncate(data.len() - 8);
            data.extend(vcod_common::testing::fixture(&format!(
                "net/snapshots-{name}.bin"
            )));
            data.extend([0xff; 8]);
            let mut net =
                net::NetClient::play_demo(net::UdpTransport::none(), Instant::now(), p, data);
            net.pump_demo(Instant::now(), None);
            let weapons = live_weapons(&fs, net.configstring(7));
            let mut app = crate::tests::bare_app_on(fs);
            app.renderer = Some(Renderer::headless_sized(&app.fs, false, 1, (64, 64))?.0);
            app.hud = Some(hud::tests::bare_hud());
            app.mode = online_mode(net, None, None);
            let Mode::Online(online) = &mut app.mode else {
                unreachable!()
            };
            let live = LivePhase::new(vcod_common::collision::test_world(&[]), weapons);
            online.phase = Phase::Live(Box::new(live));
            Some(app)
        }
    }
}
