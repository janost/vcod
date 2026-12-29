//! Start New Server (docs/research/cod11-front-end.md, section 18): the lists
//! of `ui_mp/createserver.menu`, and the `vcod-server` child its Start button
//! launches where retail runs `map` in process. Dedicated No runs the same
//! child and joins it once it answers.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use vcod_common::fguard;
use vcod_common::game::Game;
use vcod_common::game_dir::Home;

use anyhow::{Context, Result};
use vcod_common::localize::Localized;
use vcod_common::pk3::Pk3Fs;
use vcod_common::ui_menu::{UiItem, UiMenu, script_commands};

use super::feeder::List;
use super::{Ui, UiEffect};
use crate::console::rcon::OwnRcon;
use crate::console::shell::bare;

/// One `mp/*.arena` entry (`UI_LoadArenas`, ui_mp_x86.dll 0x40007400).
#[derive(Debug, Clone, PartialEq)]
pub struct Arena {
    /// `map`: the bsp name `map` loads.
    pub map: String,
    /// `longname`: the list's text.
    pub long_name: String,
    /// `gametype`'s words; `None` when the key is missing or empty, which
    /// retail reads as every game type.
    pub gametypes: Option<Vec<String>>,
}

impl Arena {
    pub fn allows(&self, gametype: &str) -> bool {
        self.gametypes
            .as_ref()
            .is_none_or(|g| g.iter().any(|t| t.eq_ignore_ascii_case(gametype)))
    }
}

/// `UI_LoadInfosFromFile`'s caps: 64 infos in all (0x40007170), files of up
/// to 8191 bytes (0x400072f0).
const MAX_ARENAS: usize = 64;
const MAX_ARENA_FILE: usize = 0x1fff;

/// Every `{ key value ... }` block of an info file, as key/value pairs.
pub(crate) fn info_blocks(text: &str) -> Vec<Vec<(String, String)>> {
    let tokens = tokens(text);
    let mut out = Vec::new();
    let mut it = tokens.into_iter();
    while let Some(t) = it.next() {
        if t != "{" {
            // "Missing { in info file".
            break;
        }
        let mut pairs = Vec::new();
        while let Some(key) = it.next() {
            if key == "}" {
                break;
            }
            let value = it.next().unwrap_or_default();
            pairs.push((key.to_ascii_lowercase(), value));
        }
        out.push(pairs);
    }
    out
}

/// `COM_Parse`'s words: whitespace-split, quotes kept together, `//`
/// comments skipped.
fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '/' && text_starts_comment(&mut chars) {
            for c in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
        } else if c == '"' {
            chars.next();
            out.push(chars.by_ref().take_while(|&c| c != '"').collect());
        } else {
            let mut w = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                w.push(c);
                chars.next();
            }
            out.push(w);
        }
    }
    out
}

fn text_starts_comment(chars: &mut std::iter::Peekable<std::str::Chars>) -> bool {
    let mut ahead = chars.clone();
    ahead.next();
    ahead.peek() == Some(&'/')
}

/// `UI_LoadArenas`: the `.arena` files directly under `mp/`, in
/// `FS_GetFileList`'s search-path order.
pub fn load_arenas(fs: &Pk3Fs) -> Vec<Arena> {
    let mut out = Vec::new();
    for path in fs.file_list("mp", ".arena") {
        let Some(bytes) = fs.read(&path) else {
            continue;
        };
        if bytes.len() > MAX_ARENA_FILE {
            log::warn!("{path} is {} bytes, past {MAX_ARENA_FILE}", bytes.len());
            continue;
        }
        for info in info_blocks(&vcod_common::text::latin1(&bytes)) {
            if out.len() == MAX_ARENAS {
                log::warn!("Max infos exceeded");
                return out;
            }
            let get = |k: &str| {
                info.iter()
                    .find(|(key, _)| key == k)
                    .map_or(String::new(), |(_, v)| v.clone())
            };
            let gametype = get("gametype");
            out.push(Arena {
                map: get("map"),
                long_name: get("longname"),
                gametypes: (!gametype.is_empty())
                    .then(|| gametype.split_whitespace().map(str::to_string).collect()),
            });
        }
    }
    out
}

/// What `uiScript StartServer` (0x4000a62b) asks for: retail sets
/// `dedicated` to `ui_dedicated` clamped to 0..2 and `g_gametype`, then runs
/// `map`; vcod hands the same to a `vcod-server` it starts.
#[derive(Debug, Clone, PartialEq)]
pub struct StartServer {
    pub map: String,
    pub gametype: String,
    pub dedicated: i32,
    /// The cvars the create server and game type settings menus edit; the
    /// app reads their values when it launches.
    pub cvars: Vec<String>,
    pub game: Game,
}

/// A row of Start New Server that retail lacks.
pub struct BotRow {
    pub label: &'static str,
    /// One of docs/bots.md's.
    pub cvar: &'static str,
    /// What it steps through, and the cvar's value for each.
    pub choices: &'static [(&'static str, f32)],
}

/// On every game's page.
pub const BOT_ROWS: [BotRow; 2] = [
    BotRow {
        label: "Fill With Bots:  ",
        cvar: "vc_bot_minplayers",
        choices: &[
            ("Off", 0.0),
            ("2 Players", 2.0),
            ("4 Players", 4.0),
            ("6 Players", 6.0),
            ("8 Players", 8.0),
            ("10 Players", 10.0),
            ("12 Players", 12.0),
            ("16 Players", 16.0),
        ],
    },
    BotRow {
        label: "Bot Skill:  ",
        cvar: "vc_bot_skill",
        choices: &[
            ("Easy", 0.0),
            ("Normal", 1.0),
            ("Hard", 2.0),
            ("Expert", 3.0),
        ],
    },
];

/// Where [`BOT_ROWS`] go on a page with rows at `ys`: below the last, spaced as the row at `y` and
/// the next.
pub fn bot_row_heights(ys: &[f32], y: f32) -> [f32; 2] {
    let last = ys.iter().copied().fold(y, f32::max);
    let step = (ys.iter().map(|o| o - y).filter(|d| *d > 0.0)).fold(last - y, f32::min);
    [last + step, last + 2.0 * step]
}

/// Adds [`BOT_ROWS`] to the page that picks `ui_dedicated`, each a copy of that row.
pub(super) fn add_bot_rows(menus: &mut [UiMenu]) {
    let picks =
        |i: &UiItem| (i.cvar.as_deref()).is_some_and(|c| c.eq_ignore_ascii_case("ui_dedicated"));
    let Some(menu) = menus.iter_mut().find(|m| m.items.iter().any(picks)) else {
        return;
    };
    let Some(dedicated) = menu.items.iter().find(|i| picks(i)).cloned() else {
        return;
    };
    let [x, y, ..] = dedicated.rect;
    // CoD2's last three rows are in no group.
    let page = |i: &UiItem| i.group == dedicated.group || i.group.is_empty();
    let ys: Vec<f32> = (menu.items.iter())
        .filter(|i| page(i) && i.rect[0] == x && i.cvar.is_some())
        .map(|i| i.rect[1])
        .collect();
    let heights = bot_row_heights(&ys, y);
    let mut rows = Vec::new();
    for (row, to) in BOT_ROWS.iter().zip(heights) {
        for i in menu.items.iter().filter(|i| page(i) && i.rect[1] == y) {
            let mut i = i.clone();
            i.rect[1] = to;
            // CoD2 has the label in an item of its own.
            if !i.text.trim().is_empty() {
                i.text = row.label.into();
            }
            if picks(&i) {
                i.cvar = Some(row.cvar.into());
                i.float_list = row.choices.iter().map(|&(l, v)| (l.into(), v)).collect();
            }
            rows.push(i);
        }
    }
    let end = (menu.items.iter()).rposition(|i| page(i) && i.rect[0] == x && i.cvar.is_some());
    let end = end.map_or(0, |i| i + 1);
    menu.items.splice(end..end, rows);
    // CoD2's page is full: it moves up, into the gap under the title.
    let foot = heights[1] + dedicated.rect[3];
    let over = (foot - menu.rect[1] - menu.rect[3]).max(0.0);
    menu.items.iter_mut().for_each(|i| i.rect[1] -= over);
}

/// What the started server has for the cvars nobody set, by lower-case name: `default_mp.cfg`'s,
/// which `vcod-server` runs too, over the votes the game registers on (1.5 and UO the kinds'
/// too). A row shows these; [`server_args`] passes none of them (cod11-front-end.md 18.5).
pub(super) fn server_defaults(fs: &Pk3Fs) -> HashMap<String, String> {
    let on = [
        "g_allowvote",
        "g_allowvotegametype",
        "g_allowvotemap",
        "g_allowvotemaprestart",
        "g_allowvotemaprotate",
        "g_allowvotetypemap",
    ];
    let cfg = vcod_common::text::startup_cvars(fs.game(), |n| fs.read(n));
    (on.into_iter().map(|n| (n.to_string(), "1".to_string())))
        .chain(cfg.into_iter().map(|(n, v)| (n.to_ascii_lowercase(), v)))
        .collect()
}

/// `value` reads a cvar; an empty one stays at the server's default. Dedicated
/// 0 (No) runs as 1, as the child is a dedicated server either way and only 2
/// heartbeats. A `vanilla` client's server runs no mod.
pub fn server_args(
    req: &StartServer,
    port: u16,
    (home, mod_dir, fs_game, vanilla): (&Home, &str, Option<&str>, bool),
    value: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut args = vec![
        req.map.clone(),
        "--game-dir".into(),
        home.install().display().to_string(),
        "--mod-dir".into(),
        mod_dir.into(),
        "--port".into(),
        port.to_string(),
        "--gametype".into(),
        req.gametype.clone(),
        "--set".into(),
        format!("dedicated={}", req.dedicated.max(1)),
    ];
    if let Some(folder) = home.folder() {
        args.extend(["--home".into(), folder.display().to_string()]);
    }
    if req.game != Game::Cod1 {
        args.extend(["--game".into(), req.game.id().into()]);
    }
    // `--vanilla` is CoD1's; the other servers refuse it.
    if vanilla && req.game == Game::Cod1 {
        args.push("--vanilla".into());
    } else if let Some(game) = fs_game.filter(|g| !g.is_empty()) {
        args.extend(["--set".into(), format!("fs_game={game}")]);
    }
    for name in &req.cvars {
        let Some(v) = value(name).filter(|v| !v.is_empty()) else {
            continue;
        };
        if name.eq_ignore_ascii_case("sv_hostname") {
            args.extend(["--hostname".into(), v]);
        } else if name.eq_ignore_ascii_case("sv_maxclients") {
            // The server takes a count; a field left at junk keeps its default.
            if let Ok(n) = v.trim().parse::<usize>()
                && n > 0
            {
                // `sv_maxclients` caps at 64, which the server refuses past.
                args.extend(["--max-clients".into(), n.min(64).to_string()]);
            }
        } else {
            args.extend(["--set".into(), format!("{name}={v}")]);
        }
    }
    args
}

impl Ui {
    /// `ui_netGametype` as an index into the game type list; one past the
    /// end reads as 0 (`UI_DrawNetGameType`, 0x40008820).
    pub(super) fn net_gametype(&self) -> usize {
        let i = self
            .ui_cvar("ui_netGametype")
            .trim()
            .parse::<usize>()
            .unwrap_or(0);
        if i < self.game_types.len() { i } else { 0 }
    }

    /// The maps the selected game type allows, in load order
    /// (0x4000b5c0 marks them).
    pub(super) fn active_maps(&self) -> Vec<&Arena> {
        let gt = self
            .game_types
            .get(self.net_gametype())
            .map_or("", |g| g.script.as_str());
        self.arenas.iter().filter(|a| a.allows(gt)).collect()
    }

    fn select_gametype(&mut self, i: usize, out: &mut Vec<UiEffect>) {
        let name = self
            .game_types
            .get(i)
            .map_or(String::new(), |g| g.script.clone());
        self.set_cvar("ui_netGametype", &i.to_string(), out);
        self.set_cvar("ui_netGametypeName", &name, out);
        self.map_row = 0;
        self.tops[List::Maps] = 0;
    }

    /// `uiScript loadArenas` (0x4000a980): the game type follows
    /// `g_gametype` when the list has it (0x4000b510), and the first map
    /// is selected.
    pub(super) fn load_arenas(&mut self, out: &mut Vec<UiEffect>) {
        let current = self.ui_cvar("g_gametype");
        match self
            .game_types
            .iter()
            .position(|g| g.script.eq_ignore_ascii_case(&current))
        {
            Some(i) => self.select_gametype(i, out),
            // CoD2's first `g_gametype` is "random"; its name picks the settings page.
            None => self.select_gametype(self.net_gametype(), out),
        }
    }

    /// A click on `UI_NETGAMETYPE` (0x40009a60): the next game type, the
    /// previous on a right click (`back`), wrapping, and the map list
    /// starts over.
    pub(super) fn step_gametype(&mut self, back: bool, out: &mut Vec<UiEffect>) {
        let n = self.game_types.len();
        if n == 0 {
            return;
        }
        let next = (self.net_gametype() + if back { n - 1 } else { 1 }) % n;
        self.select_gametype(next, out);
        self.set_cvar("ui_currentNetMap", "0", out);
    }

    /// `UI_STARTMAPCINEMATIC`'s image, which `UI_LoadArenas` names for the selected
    /// map: `levelshots/<map>`, on CoD2 `loadscreen_<map>` (Mac 0x180bee).
    pub(super) fn start_map_preview(&self) -> String {
        let map = self.active_maps().get(self.map_row).map(|a| a.map.clone());
        match map {
            Some(map) if self.cod2.is_some() => format!("loadscreen_{}", map.to_ascii_lowercase()),
            map => self.levelshot(&map.unwrap_or_default()),
        }
    }

    /// `UI_NETGAMETYPE`'s text: the game type's localized name, `EXE_ALL`
    /// when it has none.
    pub(super) fn gametype_text(&self, loc: &Localized) -> String {
        let key = self
            .game_types
            .get(self.net_gametype())
            .map_or("EXE_ALL", |g| g.name.as_str());
        loc.get(key).unwrap_or(key).to_string()
    }

    /// `uiScript StartServer` (0x4000a62b): the selected map with the game
    /// type and `ui_dedicated` clamped to 0..2. `g_gametype` takes the
    /// game type, as retail sets it.
    pub(super) fn start_server(&mut self, out: &mut Vec<UiEffect>) {
        let Some(map) = self.active_maps().get(self.map_row).map(|a| a.map.clone()) else {
            out.push(UiEffect::Tell(NO_MAP.into()));
            return;
        };
        let Some(gametype) = self
            .game_types
            .get(self.net_gametype())
            .map(|g| g.script.clone())
        else {
            out.push(UiEffect::Tell(NO_MAP.into()));
            return;
        };
        let dedicated = fguard::clamp(
            self.ui_cvar("ui_dedicated")
                .trim()
                .parse::<f32>()
                .unwrap_or(0.0),
            0.0,
            2.0,
        ) as i32;
        self.set_cvar("g_gametype", &gametype, out);
        out.push(UiEffect::StartServer(StartServer {
            map,
            gametype,
            dedicated,
            cvars: self.server_cvars(),
            game: match self.cod2 {
                Some(_) => Game::Cod2,
                None => Game::Cod1,
            },
        }));
    }

    /// `uiScript voteMap`, `voteTypeMap` and `voteGame` (ui_mp_x86.dll
    /// 0x4000af4c..0x4000b016) to the console's `callvote`. Nothing without a map
    /// selected, where one is asked for.
    pub(super) fn vote_script(&self, script: &str, out: &mut Vec<UiEffect>) {
        let map = self.active_maps().get(self.map_row).map(|a| bare(&a.map));
        let gametype = self
            .game_types
            .get(self.net_gametype())
            .map(|g| bare(&g.script));
        let line = match (script, map, gametype) {
            ("votemap", Some(map), _) => format!("callvote map {map}"),
            ("votetypemap", Some(map), Some(gt)) => format!("callvote typemap {gt} {map}"),
            ("votegame", _, Some(gt)) => format!("callvote g_gametype {gt}"),
            _ => return,
        };
        out.push(UiEffect::Command(line));
    }

    /// The cvars the server settings menus edit, their `ui_` shadows left out:
    /// what a listen server would read off the shared console.
    pub(super) fn server_cvars(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        let menus = self.menus.iter().filter(|m| {
            let n = m.name.to_ascii_lowercase();
            n == "createserver_op"
                || n == "createserver_serversettings"
                || n.starts_with("settings_")
        });
        for item in menus.flat_map(|m| &m.items) {
            let set = script_commands(&item.action)
                .into_iter()
                .filter(|c| c.len() > 1 && c[0].eq_ignore_ascii_case("setcvar"))
                .map(|c| c[1].clone());
            for name in item.cvar.clone().into_iter().chain(set) {
                if !name.to_ascii_lowercase().starts_with("ui_")
                    && !names.iter().any(|n| n.eq_ignore_ascii_case(&name))
                {
                    names.push(name);
                }
            }
        }
        names
    }
}

/// The first UDP port from `start` that binds, for the child to take.
pub fn free_port(start: u16) -> Option<u16> {
    (start..start.saturating_add(32)).find(|&p| UdpSocket::bind(("0.0.0.0", p)).is_ok())
}

/// How long Dedicated No waits for its server to answer `getinfo`; a map
/// load in a debug build takes several seconds.
const JOIN_TIMEOUT: Duration = Duration::from_secs(60);

/// How often the join probe asks again.
const PROBE_INTERVAL: Duration = Duration::from_millis(250);

/// What a started server came to.
#[derive(Debug, PartialEq)]
pub enum JoinStep {
    Wait,
    /// It answered: Dedicated No joins it.
    Up,
    /// It ended or never answered, in a player's words.
    Fail(String),
}

/// Start with nothing to start, on every game's Start New Server.
pub const NO_MAP: &str = "No map is picked. Pick a game type and a map in the list, then start.";

/// The step while a server starts: up once it has answered, given up when
/// the process ended (`exited` says why) or the wait ran out.
pub fn join_step(answered: bool, exited: Option<String>, waited: Duration) -> JoinStep {
    if answered {
        JoinStep::Up
    } else if let Some(why) = exited {
        JoinStep::Fail(format!("The server stopped: {why}."))
    } else if waited >= JOIN_TIMEOUT {
        JoinStep::Fail(format!(
            "The server did not answer in {} s.",
            JOIN_TIMEOUT.as_secs()
        ))
    } else {
        JoinStep::Wait
    }
}

/// The last `ERROR` record of a `vcod-server` log, or `main`'s `Error: ` with
/// its last cause, on one line.
fn last_error(log: &str) -> Option<String> {
    let mut found = None;
    let mut causes = false;
    for line in log.lines() {
        if let Some(top) = line.strip_prefix("Error: ") {
            found = Some((top.to_string(), None));
        } else if line == "Caused by:" {
            causes = found.is_some();
        } else if causes && line.starts_with("    ") {
            let cause = line.trim();
            let cause = match cause.split_once(": ") {
                Some((n, c)) if n.bytes().all(|b| b.is_ascii_digit()) => c,
                _ => cause,
            };
            if let Some((_, last)) = &mut found {
                *last = Some(cause.to_string());
            }
        } else {
            causes = false;
            if let Some((_, text)) = (line.strip_prefix('['))
                .and_then(|l| l.split_once("] "))
                .filter(|(head, _)| head.split_whitespace().any(|w| w == "ERROR"))
            {
                found = Some((text.to_string(), None));
            }
        }
    }
    let (top, cause) = found?;
    let text = cause.map_or(top.clone(), |c| format!("{top}: {c}"));
    let short: String = text.trim_end_matches('.').chars().take(200).collect();
    Some(short)
}

/// The wait for a started server: a `getinfo` to the child every
/// [`PROBE_INTERVAL`] until an `infoResponse` comes back.
struct JoinProbe {
    sock: UdpSocket,
    started: Instant,
    last_sent: Option<Instant>,
}

/// A `vcod-server` this client started. Dropping it kills the process, so
/// the child never outlives the client.
pub struct ServerProcess {
    child: Child,
    /// The server's stdin (`vcod-server --quit-on-eof`).
    stdin: Option<std::process::ChildStdin>,
    pub port: u16,
    pub rcon: OwnRcon,
    pub log: PathBuf,
    pub map: String,
    /// Dedicated No: the client joins it, and leaving the game stops it.
    pub joined: bool,
    probe: Option<JoinProbe>,
    quit_wait: Duration,
}

impl ServerProcess {
    /// Starts `exe` with `args` on `map`, its output going to a new `log`.
    /// `join`: Dedicated No. Its rcon password goes over the pipe, as other users of this
    /// machine can read a command line.
    pub fn spawn(
        game: Game,
        exe: &Path,
        args: &[String],
        map: &str,
        port: u16,
        log: PathBuf,
        join: bool,
    ) -> Result<ServerProcess> {
        // A server still on its way out keeps writing to the old file.
        let _ = std::fs::remove_file(&log);
        let out = File::create(&log).with_context(|| format!("creating {}", log.display()))?;
        let err = out.try_clone()?;
        let sock = UdpSocket::bind(("127.0.0.1", 0)).context("binding the join probe")?;
        sock.set_nonblocking(true)?;
        let probe = JoinProbe {
            sock,
            started: Instant::now(),
            last_sent: None,
        };
        // The server reads its stdin as our pipe: `quit` on it stops it
        // cleanly, and its end, this process gone however it went, too.
        let mut child = Command::new(exe)
            .args(args)
            .arg("--quit-on-eof")
            .stdin(Stdio::piped())
            .stdout(out)
            .stderr(err)
            .spawn()
            .with_context(|| format!("starting {}", exe.display()))?;
        let mut stdin = child.stdin.take();
        let rcon = OwnRcon::new(port);
        if let Some(pipe) = &mut stdin {
            // A child that is gone already is told by `poll`.
            let _ = pipe.write_all(rcon.set_line(game).as_bytes());
        }
        Ok(ServerProcess {
            child,
            stdin,
            port,
            rcon,
            log,
            map: map.to_string(),
            joined: join,
            probe: Some(probe),
            quit_wait: QUIT_WAIT,
        })
    }

    /// The exit status once the process has ended on its own.
    pub fn exited(&mut self) -> Option<std::process::ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    /// It has not answered yet.
    pub fn starting(&self) -> bool {
        self.probe.is_some()
    }

    /// Why the process ended, once it has: its log's last error, else its
    /// exit status.
    fn ended(&mut self) -> Option<String> {
        let status = self.exited()?;
        let log = std::fs::read(&self.log).unwrap_or_default();
        let error = last_error(&vcod_common::text::utf8_or_latin1(log));
        Some(error.unwrap_or_else(|| format!("vcod-server {status}")))
    }

    /// Stops the server off this thread, as it can take `quit_wait`. A client that quits joins
    /// the thread (`App::leave`).
    pub fn stop(self) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || drop(self))
    }

    /// One frame of the wait for the server, then of a dedicated one's
    /// life; the end of one we joined is the game's to tell.
    pub fn poll(&mut self, now: Instant) -> JoinStep {
        if self.probe.is_none() {
            let why = if self.joined { None } else { self.ended() };
            return why.map_or(JoinStep::Wait, |w| {
                join_step(false, Some(w), Duration::ZERO)
            });
        }
        let ended = self.ended();
        let Some(probe) = self.probe.as_mut() else {
            return JoinStep::Wait;
        };
        let mut answered = false;
        let mut buf = [0u8; 2048];
        vcod_common::net::recv_each(&probe.sock, &mut buf, |d, _| {
            answered |= d.starts_with(b"\xff\xff\xff\xffinfoResponse");
        });
        if !answered && probe.last_sent.is_none_or(|t| now - t >= PROBE_INTERVAL) {
            probe.last_sent = Some(now);
            let _ = probe
                .sock
                .send_to(b"\xff\xff\xff\xffgetinfo vcod", ("127.0.0.1", self.port));
        }
        let waited = now.saturating_duration_since(probe.started);
        let step = join_step(answered, ended, waited);
        if step != JoinStep::Wait {
            self.probe = None;
        }
        step
    }
}

impl Drop for ServerProcess {
    /// `quit` first, so the players get their disconnect and a master its
    /// flatline; a server still up after `quit_wait` is killed.
    fn drop(&mut self) {
        if let Some(mut pipe) = self.stdin.take() {
            let _ = pipe.write_all(b"quit\n");
        }
        let until = Instant::now() + self.quit_wait;
        while Instant::now() < until {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// How long a stopped server gets to run `quit` before it is killed.
const QUIT_WAIT: Duration = Duration::from_secs(2);

/// `vcod-server` beside the running executable.
pub fn server_exe() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("locating vcod")?;
    let dir = exe.parent().context("vcod has no directory")?;
    let path = dir.join(format!("vcod-server{}", std::env::consts::EXE_SUFFIX));
    anyhow::ensure!(
        path.is_file(),
        "vcod-server is not next to vcod ({})",
        path.display()
    );
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The child of `a_stopped_server_gets_quit_before_a_kill`, which runs this
    /// binary: it ends on `quit`, or never when told `deaf`.
    #[test]
    fn stands_in_for_a_server() {
        let told = |arg: &str| std::env::args().any(|a| a == arg);
        if !told("--quit-on-eof") {
            return;
        }
        let mut lines = String::new();
        if !told("deaf") {
            std::io::stdin().read_line(&mut lines).unwrap();
            assert!(lines.starts_with("set rcon_password "));
            std::io::stdin().read_line(&mut lines).unwrap();
        }
        if !lines.ends_with("\nquit\n") {
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    #[test]
    fn a_start_with_no_map_is_told() {
        let mut out = Vec::new();
        super::super::tests::ui_with_menu("{ }").start_server(&mut out);
        assert_eq!(out, [UiEffect::Tell(NO_MAP.into())]);
        let mut m = crate::play::cod4_menus::ScriptMenus::front_end();
        let args = Vec::new();
        assert!(m.front_script(
            "StartServer",
            &args,
            &Default::default(),
            &mut Vec::new(),
            0
        ));
        use crate::play::cod4_menus::front::Request;
        assert_eq!(m.front.requests, [Request::Tell(NO_MAP.into())]);
    }

    #[test]
    fn a_stopped_server_gets_quit_before_a_kill() {
        const SHORT_WAIT: Duration = Duration::from_millis(200);
        let dir = tempfile::tempdir().unwrap();
        let exe = std::env::current_exe().unwrap();
        let name = concat!(module_path!(), "::stands_in_for_a_server");
        let (_, name) = name.split_once("::").unwrap();
        // How long the quit right after the stop of a child told `word` takes, once it is up.
        let stop = |word: &str| {
            let log = dir.path().join(word);
            let args = [name, "--exact", "--nocapture", "--", word].map(String::from);
            let mut server =
                ServerProcess::spawn(Game::Cod4, &exe, &args, "m", 0, log.clone(), false).unwrap();
            let start = Instant::now();
            while !std::fs::read_to_string(&log).is_ok_and(|l| l.contains("running 1 test")) {
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "{word} never ran"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            // Only the deaf one waits it out: a loaded machine can take long to quit.
            if word == "deaf" {
                server.quit_wait = SHORT_WAIT;
            }
            let mut app = crate::tests::bare_app(Game::Cod4);
            app.server_process = Some(server);
            let t0 = Instant::now();
            app.stop_server();
            app.leave();
            t0.elapsed()
        };
        let quits = stop("quits");
        assert!(quits < QUIT_WAIT, "{quits:?}");
        let deaf = stop("deaf");
        assert!(deaf >= SHORT_WAIT, "{deaf:?}");
    }

    #[test]
    fn arena_blocks_parse_and_an_empty_gametype_allows_all() {
        let infos = info_blocks(
            "{\n\tmap \"mp_a\"\n\tlongname \"A\" // note\n\tgametype \"dm tdm\"\n}\n{ map mp_b longname B }",
        );
        assert_eq!(infos.len(), 2);
        assert_eq!(infos[0][2], ("gametype".into(), "dm tdm".into()));
        let a = Arena {
            map: "mp_a".into(),
            long_name: "A".into(),
            gametypes: Some(vec!["dm".into(), "TDM".into()]),
        };
        assert!(a.allows("tdm") && !a.allows("sd"));
        let b = Arena {
            gametypes: None,
            ..a
        };
        assert!(b.allows("sd"));
        let mut fs = Pk3Fs::empty();
        let file = b"{ map mp_c longname \"M\xfchle\" }";
        fs.overlay("mp/c.arena", file.to_vec());
        assert_eq!(load_arenas(&fs)[0].long_name, "M\u{fc}hle");
    }

    #[test]
    fn start_maps_the_menu_cvars_onto_the_command_line() {
        let req = StartServer {
            game: Game::Cod1,
            map: "mp_carentan".into(),
            gametype: "tdm".into(),
            dedicated: 2,
            cvars: [
                "sv_hostname",
                "sv_maxclients",
                "sv_pure",
                "g_password",
                "scr_tdm_timelimit",
            ]
            .map(String::from)
            .to_vec(),
        };
        let value = |n: &str| match n {
            "sv_hostname" => Some("My Host".to_string()),
            "sv_maxclients" => Some("12".to_string()),
            "sv_pure" => Some("0".to_string()),
            "g_password" => Some(String::new()),
            _ => None,
        };
        let args = server_args(
            &req,
            28961,
            (&Home::from("/cod"), "main", Some("mymod"), false),
            &value,
        );
        assert_eq!(
            args,
            [
                "mp_carentan",
                "--game-dir",
                "/cod",
                "--mod-dir",
                "main",
                "--port",
                "28961",
                "--gametype",
                "tdm",
                "--set",
                "dedicated=2",
                "--set",
                "fs_game=mymod",
                "--hostname",
                "My Host",
                "--max-clients",
                "12",
                "--set",
                "sv_pure=0",
            ]
        );
    }

    #[test]
    fn dedicated_no_waits_for_the_answer_and_gives_up_on_an_exit_or_the_timeout() {
        let t = Duration::from_secs(1);
        assert_eq!(join_step(false, None, t), JoinStep::Wait);
        assert_eq!(join_step(true, None, t), JoinStep::Up);
        // An answer that raced the exit still joins; the connect reports it.
        assert_eq!(join_step(true, Some("exit 1".into()), t), JoinStep::Up);
        assert_eq!(
            join_step(false, Some("no map".into()), t),
            JoinStep::Fail("The server stopped: no map.".into())
        );
        assert!(matches!(
            join_step(false, None, JOIN_TIMEOUT),
            JoinStep::Fail(_)
        ));
    }

    #[test]
    fn the_last_error_of_the_log_is_told() {
        let log = "[2026-01-01T00:00:00Z ERROR vcod_server] an old one\n\
                   [2026-01-01T00:00:00Z INFO  vcod_server] ERROR in a name\n";
        assert_eq!(last_error(log).as_deref(), Some("an old one"));
        let main = format!("{log}Error: loading mp_x\n\nCaused by:\n    0: a\n    1: no b\n");
        assert_eq!(last_error(&main).as_deref(), Some("loading mp_x: no b"));
        assert_eq!(last_error("all is well"), None);
    }

    #[test]
    fn a_bad_player_count_keeps_the_default() {
        let req = StartServer {
            game: Game::Cod1,
            map: "m".into(),
            gametype: "dm".into(),
            dedicated: 0,
            cvars: vec!["sv_maxclients".into()],
        };
        let args = server_args(&req, 1, (&Home::from("d"), "main", None, false), &|_| {
            Some("x".into())
        });
        assert!(!args.iter().any(|a| a == "--max-clients"));
        // Dedicated No runs a dedicated child too, one without heartbeats.
        assert!(args.iter().any(|a| a == "dedicated=1"));
    }

    #[test]
    fn a_vanilla_client_starts_a_vanilla_server() {
        let req = StartServer {
            game: Game::Cod1,
            map: "m".into(),
            gametype: "dm".into(),
            dedicated: 1,
            cvars: Vec::new(),
        };
        let home = Home::new(Path::new("d"), Some(Path::new("own")));
        let dirs = (&home, "main", Some("mymod"), true);
        let args = server_args(&req, 1, dirs, &|_| None);
        assert!(args.iter().any(|a| a == "--vanilla"));
        assert!(!args.iter().any(|a| a.starts_with("fs_game")));
        assert!(args.windows(2).any(|w| w == ["--home", "own"]), "{args:?}");
        let req = StartServer {
            game: Game::Cod4,
            ..req
        };
        let args = server_args(&req, 1, dirs, &|_| None);
        assert!(args.windows(2).any(|w| w == ["--game", "cod4"]), "{args:?}");
        assert!(!args.iter().any(|a| a == "--vanilla"), "CoD1's alone");
    }

    #[test]
    fn stock_arenas_filter_by_game_type() {
        let Some(fs) = vcod_common::testing::stock_fs() else {
            return;
        };
        let arenas = load_arenas(&fs);
        let carentan = arenas.iter().find(|a| a.map == "mp_carentan").unwrap();
        assert!(carentan.allows("bel"));
        let chateau = arenas.iter().find(|a| a.map == "mp_chateau").unwrap();
        assert!(!chateau.allows("sd"));
    }

    mod uo {
        use super::*;

        /// 1.5's and UO's page copies the vote kinds into `ui_` rows as it opens and back as it
        /// closes, unset ones as 0.
        #[test]
        fn a_page_opened_and_closed_turns_no_vote_off() {
            use crate::console::shell::Shell;
            use vcod_common::testing::{game_fs_15, uo_fs};
            for fs in [game_fs_15(), uo_fs()].into_iter().flatten() {
                let (mut ui, mut shell, mut out) = (Ui::new(&fs, "0"), Shell::new(), Vec::new());
                ui.browser.lan_targets.clear();
                ui.open_menu("createserver", &shell, &mut out);
                super::super::super::tests::apply(&mut shell, &out);
                let rows = [
                    "g_allowvote",
                    "g_allowvotemap",
                    "ui_allow_vote_gametype",
                    "scr_killcam",
                ];
                for row in rows {
                    assert_eq!(ui.cvar(row, &shell).as_deref(), Some("1"), "{row}");
                }
                out.clear();
                ui.close_menu("createserver", &shell, &mut out);
                super::super::super::tests::apply(&mut shell, &out);
                let cvars = ui.server_cvars();
                let passed = |n: &str| {
                    assert!(cvars.iter().any(|c| c.eq_ignore_ascii_case(n)), "{n}");
                    shell.cvar(n).map(str::to_string)
                };
                assert_eq!(passed("g_allowvotegametype").as_deref(), Some("1"));
                assert_eq!(passed("g_allowvotetypemap").as_deref(), Some("1"));
                assert_eq!(passed("scr_killcam"), None, "left to the server");
            }
        }
    }
}
