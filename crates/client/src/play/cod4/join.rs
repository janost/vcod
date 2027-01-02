//! Joining a server: the connects, the missing-file downloads before the
//! join, the server probe, and a drop's or refusal's text in the install's
//! words.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use vcod_cod4::net::conn::{Conn, Cp, Join};
use vcod_cod4::net::download::DownloadProgress;
use vcod_cod4::net::parse::Op;
use vcod_common::game_dir::Home;
use vcod_common::net::download::DownloadBudget;
use vcod_common::net::{JoinError, Userinfo};

use super::{CS_SERVERINFO, Cod4Session, ET_PLAYER, Source, clock_now, info_value};
use crate::play::cod4_menus::{Join as MenuJoin, ScriptMenus};

/// How [`Cod4Session::connect`] joins.
#[derive(Default)]
pub struct Connect<'a> {
    /// The userinfo dvars' values; [`Fetch::www`] is `cl_wwwDownload`'s.
    pub info: Userinfo,
    pub cp: Cp,
    /// Answers the team and class menus on their own.
    pub join: MenuJoin,
    /// `None` fetches nothing and lets missing files be.
    pub downloads: Option<Fetch<'a>>,
    /// The stats and the file the server's `N`s go back to; `None` loads the player's own.
    pub(crate) profile: Option<(
        super::cod4_profile::ProfileStats,
        vcod_cod4::net::stats::Stats,
    )>,
}

impl<'a> Connect<'a> {
    pub fn new(name: &str, join: MenuJoin) -> Connect<'a> {
        Connect {
            info: Userinfo {
                name: name.into(),
                ..Userinfo::default()
            },
            join,
            ..Connect::default()
        }
    }
}

impl Cod4Session {
    /// Joins `addr` and waits for its gamestate and, with [`Connect::downloads`], the files the
    /// install lacks; with downloads off a missing file refuses the join (cod4-handshake.md 11). A
    /// disconnected HTTP fetch (`sv_wwwDlDisconnected`) joins again once it lands.
    pub fn connect(addr: SocketAddr, c: Connect<'_>) -> Result<Cod4Session> {
        let Connect {
            mut info,
            cp,
            join,
            mut downloads,
            profile,
        } = c;
        let mut profile = profile.or_else(super::cod4_profile::ProfileStats::load);
        let mut fetched = Fetched::default();
        let cancel = downloads.as_ref().and_then(|d| d.cancel.clone());
        let notes = downloads.as_ref().and_then(|d| d.notes.clone());
        let www = downloads.as_ref().is_some_and(|d| d.www);
        info.www_download = u8::from(www).to_string();
        let qport = new_qport();
        // A round a disconnected fetch. Each lands a file `fetched` did not hold, or fails.
        loop {
            // The profile's stats under the server's `fs_game`, as 1.7
            // loads them on `connectResponse` (cod4-front-end.md 6).
            let under: Arc<std::sync::Mutex<Option<_>>> = Arc::new(std::sync::Mutex::new(None));
            let stats_for = profile.as_ref().map(|(p, _)| {
                let (base, slot) = (p.dir().to_path_buf(), under.clone());
                Box::new(move |fs_game: &str| {
                    let (p, stats) = super::cod4_profile::ProfileStats::in_dir(&base, fs_game)?;
                    let sent = stats.clone();
                    *slot.lock().ok()? = Some((p, stats));
                    Some(sent)
                }) as vcod_cod4::net::conn::StatsFor
            });
            let conn = Self::join_conn(
                addr,
                Join {
                    qport,
                    info: info.clone(),
                    cp: cp.clone(),
                    cancel: cancel.clone(),
                    notes: notes.clone(),
                    stats: profile.as_ref().map(|(_, s)| s.clone()),
                    stats_for,
                    ..Join::default()
                },
            )?;
            if let Some(p) = under.lock().ok().and_then(|mut u| u.take()) {
                profile = Some(p);
            }
            let Some(conn) = (match downloads.as_mut() {
                Some(d) => fetch_missing(conn, d, &mut fetched)?,
                None => Some(conn),
            }) else {
                log::info!("cod4: reconnecting to {addr}");
                continue;
            };
            let mut s = Self::new(Source::Live {
                conn: Box::new(conn),
                last_msg: clock_now(),
            });
            s.menus = ScriptMenus::new(join);
            if let Some((p, stats)) = profile.take() {
                s.menus.set_stats(stats);
                s.profile = Some(p);
            }
            s.set_loaded();
            return Ok(s);
        }
    }

    /// The connect and its first gamestate. No `cp` goes here: a join a disconnected fetch leaves
    /// sends none.
    fn join_conn(addr: SocketAddr, join: Join) -> Result<Conn> {
        let mut conn = Conn::join(
            addr,
            Join {
                voice: true,
                ..join
            },
        )?;
        while conn.client.gamestate.is_none() {
            if conn.silence() > Duration::from_secs(30) {
                return Err(JoinError::NoGamestate(addr.to_string()).into());
            }
            if conn.ready_to_send() {
                conn.send(&[], None)?;
            }
            conn.poll_joining(clock_now() + Duration::from_millis(50))?;
        }
        Ok(conn)
    }
}

/// One qport for a connect and its reconnects: a CoD4x server takes a reconnect on it for the slot
/// it dropped (cod4x-protocol.md 7.2.8). Under 0x8000, as retail's stats lookup misses a larger
/// one.
fn new_qport() -> u16 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    (nanos ^ std::process::id()) as u16 & 0x7fff
}

/// How [`Cod4Session::connect`] fetches what the install lacks.
pub struct Fetch<'a> {
    /// Where the files land, at their referenced paths.
    pub home: &'a Home,
    /// `cl_allowDownload`.
    pub allow: bool,
    /// `cl_wwwDownload`: sent in the userinfo, and a redirect fetched over
    /// HTTP.
    pub www: bool,
    /// `None` once the downloads end, for the connect screen.
    pub progress: Option<&'a mut dyn FnMut(Option<DownloadProgress>)>,
    /// Esc on the connect screen: once set the join's next read fails (`conn::Cancelled`).
    pub cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// The connect screen's `print` lines and stages.
    pub notes: Option<vcod_cod4::net::conn::Notes>,
    /// `cl_maxpackets`, which paces a download off the LAN.
    pub max_packets: i32,
}

impl Fetch<'_> {
    pub(super) fn report(&mut self, p: Option<DownloadProgress>) {
        if let Some(f) = self.progress.as_mut() {
            f(p);
        }
    }
}

/// What one [`Cod4Session::connect`] fetched, over its reconnects.
#[derive(Default)]
struct Fetched {
    names: std::collections::HashSet<String>,
    budget: DownloadBudget,
}

/// `CL_InitDownloads` (iw3mp.exe 0x46ac60) until no referenced file is missing. `None`: a
/// disconnected HTTP fetch landed, join again. An error sends `disconnect`, so the server frees the
/// slot; so does a file that still differs after its download, which retail asks for forever.
fn fetch_missing(mut conn: Conn, fetch: &mut Fetch, fetched: &mut Fetched) -> Result<Option<Conn>> {
    match fetch_rounds(&mut conn, fetch, fetched) {
        Ok(true) => Ok(Some(conn)),
        Ok(false) => Ok(None),
        Err(e) => {
            let _ = conn.disconnect();
            Err(e)
        }
    }
}

/// `false` when a disconnected HTTP fetch landed.
fn fetch_rounds(conn: &mut Conn, fetch: &mut Fetch, fetched: &mut Fetched) -> Result<bool> {
    loop {
        let gs = conn.client.gamestate.as_ref().context("gamestate")?;
        let si = gs.text(1);
        let map = info_value(gs.configstring(CS_SERVERINFO), "mapname")
            .filter(|m| vcod_cod4::install::is_zone_name(m));
        let wanted = vcod_cod4::net::download::missing_in(fetch.home, &si, map.as_deref());
        if wanted.is_empty() {
            return Ok(true);
        }
        let names: Vec<&str> = wanted.iter().map(|w| w.remote.as_str()).collect();
        log::info!("cod4: need files: {}", names.join(" "));
        if !fetch.allow {
            bail!(
                "You are missing some files referenced by the server: {}\nGo to the Multiplayer \
                 options menu to allow downloads",
                names.join(" ")
            );
        }
        if let Some(again) = names.iter().find(|n| fetched.names.contains(**n)) {
            let why = "it still differs from the server's";
            return Err(JoinError::download(*again, why).into());
        }
        if !download_round(conn, fetch, fetched, wanted)? {
            return Ok(false);
        }
    }
}

/// `CL_NextDownload` through the list, then `donedl` and the gamestate it brings. `false` when a
/// disconnected HTTP fetch landed.
fn download_round(
    conn: &mut Conn,
    fetch: &mut Fetch,
    fetched: &mut Fetched,
    wanted: Vec<vcod_cod4::net::download::Wanted>,
) -> Result<bool> {
    use vcod_cod4::net::download::{DownloadEvent, Downloads, XAsk};
    let mut dls = Downloads::new(fetch.home.root(), wanted)
        .with_budget(fetched.budget.clone())
        .with_www(fetch.www)
        .with_dialect(conn.client.dialect)
        .with_server(Some(conn.server().ip()));
    conn.set_max_packets(fetch.max_packets);
    let mut events = dls.next_download();
    let mut waiting = false;
    let mut last_heard = clock_now();
    let mut last_report = clock_now();
    let mut shown: Option<DownloadProgress> = None;
    loop {
        events.extend(dls.poll());
        for e in events.drain(..) {
            match e {
                DownloadEvent::Command(c) => {
                    waiting |= c == "donedl";
                    conn.command(c);
                }
                DownloadEvent::Side(ask) => {
                    waiting |= ask == XAsk::Done;
                    conn.side_download(&ask)?;
                }
                DownloadEvent::Flush => {
                    conn.send(&[], None)?;
                    conn.send(&[], None)?;
                }
                DownloadEvent::Finished(name, p, size) => {
                    log::info!("cod4: downloaded {}", p.display());
                    // A fast fetch can land before a look ever saw it (or saw its size).
                    shown = None;
                    fetch.report(Some(DownloadProgress {
                        file: name.clone(),
                        bytes: size,
                        total: size,
                    }));
                    fetched.names.insert(name);
                }
                DownloadEvent::Failed(why) => {
                    fetch.report(None);
                    return Err(JoinError::Refused(why).into());
                }
                DownloadEvent::Reconnect => {
                    fetch.report(None);
                    // CoD4x: op 6 reaches the server, which drops the client, before the
                    // `disconnect` (7.2.8).
                    let until = clock_now() + Duration::from_secs(3);
                    while !conn.side_idle() && clock_now() < until {
                        if conn
                            .poll_joining(clock_now() + Duration::from_millis(10))
                            .is_err()
                        {
                            break;
                        }
                    }
                    let _ = conn.disconnect();
                    return Ok(false);
                }
            }
        }
        conn.set_downloading(dls.in_flight());
        if dls.is_done() && !waiting {
            fetch.report(None);
            return Ok(true);
        }
        // A disconnected fetch hears nothing from the server it left.
        if clock_now().saturating_duration_since(last_heard) > Duration::from_secs(30)
            && !dls.is_disconnected()
        {
            let file = dls.progress().map_or("a file".into(), |p| p.file);
            return Err(JoinError::download(file, "nothing came for 30 s").into());
        }
        let now = dls.progress();
        if now != shown {
            shown = now.clone();
            fetch.report(now);
        }
        if clock_now().saturating_duration_since(last_report) > Duration::from_secs(1)
            && let Some(p) = &shown
        {
            last_report = clock_now();
            log::info!(
                "cod4: downloading {}: {} of {} bytes",
                p.file,
                p.bytes,
                p.total
            );
        }
        if conn.ready_to_send() {
            conn.send(&[], None)?;
        }
        // A look each 10 ms, as retail's gate is asked each frame.
        let got = conn.poll_joining(clock_now() + Duration::from_millis(10))?;
        // CoD4x's come on the side channel, ahead of the gamestate they
        // lead to.
        for m in conn.take_side_downloads() {
            last_heard = clock_now();
            events.extend(dls.on_side(&m));
        }
        for got in got {
            last_heard = clock_now();
            for op in &got.parsed.ops {
                match op {
                    Op::Download(m) => events.extend(dls.on_message(m)),
                    Op::Gamestate if waiting => {
                        fetch.report(None);
                        return Ok(true);
                    }
                    Op::Gamestate => events.extend(dls.on_gamestate()),
                    _ => {}
                }
            }
        }
    }
}

/// `vcod --game cod4 --net-probe ADDR [--team T [--class C]]`: joins headless for `secs` through
/// the window's session steps, in its order (`App::cod4_level`, then `Cod4Client::pump`), a line a
/// second. With `home`, missing files are downloaded into it first.
pub fn probe(
    addr: SocketAddr,
    secs: u64,
    name: &str,
    cp: Cp,
    join: MenuJoin,
    home: Option<&Home>,
) -> Result<()> {
    let fetch = home.map(|home| Fetch {
        home,
        allow: true,
        www: true,
        progress: None,
        cancel: None,
        notes: None,
        max_packets: vcod_cod4::net::conn::MAX_PACKETS,
    });
    let mut s = Cod4Session::connect(
        addr,
        Connect {
            cp,
            downloads: fetch,
            ..Connect::new(name, join)
        },
    )?;
    println!(
        "cod4: joined {addr}, map {}",
        s.map_name().unwrap_or_default()
    );
    let t0 = Instant::now();
    let mut next = 0;
    let (mut menus, mut spawned) = (0, false);
    // as CoD2's probe records
    let mut record = std::env::var_os("VCOD_PROBE_RECORD").map(PathBuf::from);
    while t0.elapsed() < Duration::from_secs(secs) {
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        // Headless, the new level has nothing to load.
        if let Some(map) = s.take_map_change() {
            println!("{ms:.0} map change {map}");
        }
        s.step(ms)?;
        if !s.client().snapshots.is_empty()
            && let Some(path) = record.take()
        {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            let dir = path.parent().unwrap_or(Path::new("."));
            let (Ok(line) | Err(line)) = s.start_recording(dir, name.as_deref());
            println!("{ms:.0} {line}");
        }
        let scene = s.scene();
        for m in &s.menus.opened[menus..] {
            println!("{ms:.0} menu {m}");
        }
        menus = s.menus.opened.len();
        if let Some(sp) = s.spawn().filter(|_| !spawned) {
            spawned = true;
            println!("{ms:.0} spawned {sp}");
        }
        for f in s.take_fired() {
            println!("{ms:.0} event {} entity {:?}", f.event.name(), f.entity);
        }
        for l in s.take_lines() {
            println!("{ms:.0} {l}");
        }
        if t0.elapsed().as_secs() >= next {
            next = t0.elapsed().as_secs() + 1;
            if let Some(sc) = &scene {
                let kinds: Vec<u32> = sc.entities.iter().map(|d| d.etype).collect();
                let players: Vec<String> = sc
                    .entities
                    .iter()
                    .filter(|d| d.etype == ET_PLAYER)
                    .map(|d| {
                        format!(
                            "{} ({:.0} {:.0} {:.0})",
                            d.number, d.origin.x, d.origin.y, d.origin.z
                        )
                    })
                    .collect();
                println!(
                    "t={next} snapshots {} time {} eye ({:.0} {:.0} {:.0}) drawn {kinds:?} players {}",
                    s.client().snapshots.len(),
                    sc.server_time,
                    sc.eye.x,
                    sc.eye.y,
                    sc.eye.z,
                    players.join(", ")
                );
            }
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    s.disconnect();
    Ok(())
}

/// `n` or `B`, which a `fast_restart` queues in place of a gamestate (cod4-map-cycle.md 2).
pub(super) fn is_map_restart(text: &[u8]) -> bool {
    matches!(text.split(|&b| b == b' ').next(), Some(b"n" | b"B"))
}

/// `CL_CGameNeedsServerCommand`'s `w` (`iw3mp.exe` 0x45b1d9): `w "<reason>"`, or
/// `EXE_SERVER_DISCONNECTED` with none; a `PB` third argument is PunkBuster's kick. `None` for any
/// other command.
pub(super) fn drop_reason(text: &[u8]) -> Option<String> {
    let text = vcod_common::text::latin1(text);
    let args = vcod_common::text::cmd_tokenize(vcod_common::game::Game::Cod4, &text);
    // The switch reads the first token's first character.
    if !args.first()?.starts_with('w') {
        return None;
    }
    Some(match args.get(1) {
        Some(why) => format!("EXE_SERVERDISCONNECTREASON\u{15}{why}"),
        None => "EXE_SERVER_DISCONNECTED".into(),
    })
}

/// A drop's reason in the install's own words: an `EXE_*` key translated,
/// `EXE_SERVERDISCONNECTREASON` with its `&&1` filled (`CL_DisconnectError`, `iw3mp.exe` 0x46b4e0);
/// a key the strings lack stays as it is.
pub fn localize_drop(why: &str, install: &std::path::Path) -> String {
    let strings = vcod_cod4::install::Install::at(install)
        .and_then(|i| i.code_strings("english").ok())
        .unwrap_or_default();
    let tr = |k: &str| strings.get(k).cloned().unwrap_or_else(|| k.to_string());
    match why.split_once('\u{15}') {
        Some((outer, arg)) => tr(outer).replace("&&1", &tr(arg)),
        None => tr(why),
    }
}

/// A failed join's `EXE_*` reason ([`JoinError`]) in the install's own words
/// (`localized_code_post_gfx_mp`); any other error as it came.
pub fn localize_refusal(e: anyhow::Error, install: &std::path::Path) -> anyhow::Error {
    let Some(why) = e.downcast_ref::<JoinError>().map(ToString::to_string) else {
        return e;
    };
    let Some(strings) =
        vcod_cod4::install::Install::at(install).and_then(|i| i.code_strings("english").ok())
    else {
        return e;
    };
    match localize_message(&why, |k| strings.get(k).cloned()) {
        Some(t) => anyhow::anyhow!("{t}"),
        None => e,
    }
}

/// `SEH_LocalizeTextMessage` (cod4-front-end.md 7): 0x14 before a token to localize, 0x15 before
/// one to keep. `None` when a localized token has no string, where CoD2's `Localized::message`
/// keeps the token and also escapes `%s`.
pub fn localize_message(msg: &str, get: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut out = String::new();
    let mut next = 1;
    let mut localize = true;
    let mut token = String::new();
    let mut tokens = Vec::new();
    for c in msg.chars() {
        match c {
            '\u{14}' | '\u{15}' => {
                tokens.push((std::mem::take(&mut token), localize));
                localize = c == '\u{14}';
            }
            c => token.push(c),
        }
    }
    tokens.push((token, localize));
    for (i, (t, loc)) in tokens.into_iter().enumerate() {
        if t.is_empty() {
            continue;
        }
        let t = if loc { get(&t)? } else { t };
        let slot = format!("&&{next}");
        match out.find(&slot) {
            Some(at) if i > 0 => {
                out.replace_range(at..at + slot.len(), &t);
                next += 1;
            }
            _ => out.push_str(&t),
        }
    }
    Some(out)
}

/// `timedemo 1` looks for `demos/1.dm_1` (cod4-demos.md 1).
#[cfg(test)]
#[test]
fn a_drop_reads_localized() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let t = localize_drop("EXE_ERR_NOT_FOUND\u{15}demos/1.dm_1", install.root());
    assert!(t.contains("demos/1.dm_1") && !t.contains("EXE_"), "{t}");
    let t = localize_drop(&JoinError::Overflow.to_string(), install.root());
    assert_eq!(t, "Client command overflow");
}

/// `EXE_SERVER_IS_DIFFERENT_VER` with its 0x15 version (cod4-handshake.md).
#[cfg(test)]
#[test]
fn a_refusal_fills_its_arguments_in() {
    let get = |k: &str| match k {
        "EXE_SERVER_IS_DIFFERENT_VER" => Some("Server is a different version:\n&&1".to_string()),
        "EXE_SERVERISFULL" => Some("Server is full.".to_string()),
        _ => None,
    };
    assert_eq!(
        localize_message("EXE_SERVER_IS_DIFFERENT_VER\u{15}1.7", get).as_deref(),
        Some("Server is a different version:\n1.7")
    );
    assert_eq!(
        localize_message("EXE_SERVERISFULL", get).as_deref(),
        Some("Server is full.")
    );
    assert_eq!(localize_message("EXE_NOPE", get), None);
}
