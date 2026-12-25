//! 1.7's server browser behind `pc_join_unranked` (cod4-handshake.md 12):
//! three lists as `ui_netSource` numbers them, Local (a `getinfo`
//! broadcast to 28960..28963), Internet (the master's `getserversResponse`)
//! and Favorites (`servercache.dat`); every listed server pinged with
//! `getinfo xxx` a few a frame; `getstatus` for the server info popup.
//! Nothing blocks a frame: the socket, the master's resolve and the
//! broadcast are the front end's [`ServerScan`].

use std::net::{Ipv4Addr, SocketAddrV4};
#[cfg(test)]
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::mpsc;
use std::time::{Duration, Instant};

use vcod_cod4::assets::ui::TypeData;
use vcod_cod4::net::browser::{
    MAX_FAVORITES, MAX_GLOBAL, MAX_LOCAL, NO_PING, PROTOCOL, Record, ServerCache, ServerInfo,
    Status, info_protocol, parse_servers_response,
};
use vcod_common::files;
use vcod_common::net::master::{GETINFO, GETSTATUS, LAN_PORTS, is_host_name, parse_address};

use super::controls::list_rows;
use crate::frontend::scan::{
    Lookup, MASTER_TIMEOUT, NOBODY_LOCAL, REFRESH_FAILED, Reply, ServerScan,
};

/// `CL_UpdateVisiblePings` (0x4703c0) stops once nothing was sent and
/// 2000 ms passed since the newest ping went out.
const PING_WAIT: Duration = Duration::from_millis(2000);
/// How long the status popup's `getstatus` waits before it is sent again.
const STATUS_RESEND: Duration = Duration::from_secs(1);

/// `ui_netSource`'s values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Local = 0,
    Internet = 1,
    Favorites = 2,
}

impl Source {
    pub fn of(v: i32) -> Source {
        match v {
            1 => Source::Internet,
            2 => Source::Favorites,
            _ => Source::Local,
        }
    }
}

/// A listed server: its cached row, and when its `getinfo` went.
#[derive(Clone, Debug)]
pub struct Server {
    pub rec: Record,
    sent: Option<Instant>,
}

impl Server {
    fn new(addr: SocketAddrV4) -> Server {
        Server {
            rec: Record::new(addr),
            sent: None,
        }
    }

    pub fn info(&self) -> &ServerInfo {
        &self.rec.info
    }
}

/// What `addFavorite` and `createFavorite` report
/// (`ui_favorite_message`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddFavorite {
    Added,
    InList,
    Full,
    BadAddress,
}

pub struct Browser {
    /// One socket for the session, opened on the first send.
    scan: ServerScan,
    /// `masterServerName` and `masterPort` as the last refresh read them.
    pub master_name: String,
    pub master_port: u16,
    pub lists: [Vec<Server>; 3],
    /// The list the pings and replies go to (`cls.pingUpdateSource`).
    pub source: Source,
    /// A refresh running, and when it started.
    pub refreshing: bool,
    started: Option<Instant>,
    /// The newest `getinfo` sent.
    last_ping: Option<Instant>,
    /// `getinfo`s a frame: `cl_maxppf`'s default (iw3mp.exe 0x46e4df).
    pub pings_per_frame: usize,
    /// Where Local sends its broadcasts; tests point it at loopback.
    pub lan_targets: Vec<SocketAddrV4>,
    /// `servercache.dat`; `None` keeps the lists in memory.
    cache: Option<PathBuf>,
    /// The file found in the cache's place that cannot be used.
    bad_cache: Option<PathBuf>,
    /// The player knows that favourites are not saved, once a run.
    save_told: bool,
    /// What to tell the player ([`Browser::take_failure`]).
    failure: Option<String>,
    /// When the master asked by the last Internet refresh is given up;
    /// `None` once it answered.
    master_due: Option<Instant>,
    /// What the refresh line says of a refresh that listed nothing.
    trouble: Option<&'static str>,
    /// New Favorite's host name being looked up.
    lookup: Option<Lookup>,
    /// The status popup's server, its answer, and when it was asked.
    pub status: Option<(SocketAddrV4, Option<Status>)>,
    status_sent: Option<Instant>,
    /// The status popup's server answered since its rows were built.
    status_new: bool,
    /// A listed server changed since the rows shown were built.
    pub(super) dirty: bool,
}

impl Default for Browser {
    fn default() -> Self {
        Browser {
            scan: ServerScan::lazy("cod4 browser"),
            master_name: vcod_common::net::master::COD4_MASTER.host.into(),
            master_port: vcod_common::net::master::COD4_MASTER.port,
            lists: Default::default(),
            source: Source::Local,
            refreshing: false,
            started: None,
            last_ping: None,
            pings_per_frame: 5,
            lan_targets: LAN_PORTS
                .iter()
                .map(|&p| SocketAddrV4::new(Ipv4Addr::BROADCAST, p))
                .collect(),
            cache: None,
            bad_cache: None,
            save_told: false,
            failure: None,
            master_due: None,
            trouble: None,
            lookup: None,
            status: None,
            status_sent: None,
            status_new: false,
            dirty: true,
        }
    }
}

impl Browser {
    /// A browser over `cache`, read now as `LAN_LoadCachedServers` reads
    /// it at UI start: the Internet list and the favourites. A file that is
    /// not one, or that cannot be read, is never written.
    pub fn with_cache(cache: PathBuf) -> Browser {
        let mut b = Browser::default();
        let file = match read_cache(&cache) {
            Ok(file) => file,
            Err(e) => {
                log::warn!(
                    "cod4 browser: {}: {e}; favourites stay in memory",
                    cache.display()
                );
                b.bad_cache = Some(cache);
                return b;
            }
        };
        if let Some(c) = file.as_deref().and_then(ServerCache::read) {
            let take = |v: Vec<Record>| {
                v.into_iter()
                    .filter(|r| r.adr_type == 4)
                    .map(|rec| Server { rec, sent: None })
                    .collect()
            };
            b.lists[Source::Internet as usize] = take(c.global);
            b.lists[Source::Favorites as usize] = take(c.favorites);
        }
        b.cache = Some(cache);
        b
    }

    pub fn list(&self, source: Source) -> &[Server] {
        &self.lists[source as usize]
    }

    /// `UI_StartServerRefresh` (0x54aaf0): a full refresh marks every
    /// server of the source and forgets its pings (`LAN_ResetPings`), then
    /// Local broadcasts (`localservers`, clearing the list first), Internet
    /// asks the master (`globalservers 0 6 full empty`, the list kept and
    /// added to), and Favorites only pings. A quick refresh
    /// (`full` false) only forgets the pings.
    pub fn refresh(&mut self, source: Source, full: bool) {
        let now = browser_now();
        self.dirty = true;
        self.source = source;
        self.refreshing = true;
        self.started = Some(now);
        self.last_ping = None;
        for s in &mut self.lists[source as usize] {
            s.rec.visible = full || s.rec.visible;
            (s.rec.ping, s.sent) = (NO_PING, None);
        }
        self.master_due = None;
        self.trouble = None;
        if !full {
            return;
        }
        match source {
            Source::Local => {
                self.lists[0].clear();
                self.scan.broadcast(&self.lan_targets, log::Level::Debug);
                // The broadcast's answers are timed from the broadcast.
                self.last_ping = Some(now);
            }
            Source::Internet => {
                self.scan.ask_master(&self.master_name, self.master_port);
                self.master_due = Some(now + MASTER_TIMEOUT);
            }
            Source::Favorites => {}
        }
    }

    /// `closeJoin`: the refresh stops; the lists stay.
    pub fn stop(&mut self) {
        self.refreshing = false;
        self.master_due = None;
        self.scan.stop_master();
    }

    /// What went wrong since the last call, for `App::tell_player`.
    pub fn take_failure(&mut self) -> Option<String> {
        self.failure.take()
    }

    /// The favourites did not reach the disk: told once a run.
    fn save_failed(&mut self, why: &str) {
        if !std::mem::replace(&mut self.save_told, true) {
            self.failure = Some(crate::frontend::scan::unsaved_favourites(why));
        }
    }

    /// Reads the replies and sends the next pings; once a frame.
    pub fn pump(&mut self, now: Instant) {
        if !self.scan.poll_master(Some(PROTOCOL)) {
            self.refreshing = false;
            self.master_due = Some(now);
        }
        self.receive(now);
        // vcod's own: 1.7 leaves the list empty without a word.
        if self.master_due.is_some_and(|t| now >= t) {
            self.master_due = None;
            self.failure = Some(crate::frontend::scan::NO_MASTER.into());
            self.trouble = Some(REFRESH_FAILED);
        }
        self.status_resend(now);
        if !self.refreshing {
            return;
        }
        let waiting_master = self.scan.master_pending()
            || (self.source == Source::Internet
                && self.scan.asked_master()
                && self.lists[1].is_empty()
                && self.started.is_some_and(|t| now - t < MASTER_TIMEOUT));
        let sent = self.send_pings(now);
        let last = self.last_ping.or(self.started);
        if sent == 0 && !waiting_master && last.is_none_or(|t| now - t >= PING_WAIT) {
            self.finish();
        }
    }

    /// `CL_UpdateVisiblePings`: up to `pings_per_frame` `getinfo xxx`s to
    /// marked servers with no ping and none in flight.
    fn send_pings(&mut self, now: Instant) -> usize {
        let src = self.source as usize;
        let n = self.pings_per_frame;
        let targets: Vec<usize> = (0..self.lists[src].len())
            .filter(|&i| {
                let s = &self.lists[src][i];
                s.rec.visible && s.rec.ping == NO_PING && s.sent.is_none()
            })
            .take(n)
            .collect();
        if targets.is_empty() {
            return 0;
        }
        if !self.scan.ensure() {
            return 0;
        }
        for &i in &targets {
            let s = &mut self.lists[src][i];
            self.scan.send(GETINFO, s.rec.addr);
            s.sent = Some(now);
        }
        self.last_ping = Some(now);
        targets.len()
    }

    /// The refresh is done; a Favorites refresh saves what the
    /// favourites answered.
    fn finish(&mut self) {
        self.refreshing = false;
        if self.source == Source::Favorites {
            self.save();
        }
        if self.source == Source::Local && self.lists[0].is_empty() {
            self.trouble = Some(NOBODY_LOCAL);
        }
    }

    fn receive(&mut self, now: Instant) {
        for reply in self.scan.recv() {
            self.dirty = true;
            match reply {
                Reply::Servers(body) => {
                    self.master_due = None;
                    let list = &mut self.lists[1];
                    for addr in parse_servers_response(&body) {
                        if list.len() < MAX_GLOBAL && !list.iter().any(|s| s.rec.addr == addr) {
                            list.push(Server::new(addr));
                        }
                    }
                }
                Reply::Info(from, text) => self.info_response(from, &text, now),
                Reply::Status(from, text) => {
                    if let Some((addr, st)) = &mut self.status
                        && *addr == from
                    {
                        let status = Status::parse(&text);
                        if status.is_cod4x() {
                            for s in self.lists.iter_mut().flatten() {
                                s.rec.info.cod4x |= s.rec.addr == from;
                            }
                        }
                        *st = Some(status);
                        self.status_new = true;
                    }
                }
            }
        }
    }

    /// `CL_ServerInfoPacket` (0x470ce0): another protocol is dropped; the
    /// server of the source being pinged takes the info and its ping; a
    /// Local answer from a server not listed is added, up to 128.
    fn info_response(&mut self, from: SocketAddrV4, text: &str, now: Instant) {
        let text = text.trim_start_matches('\n');
        if info_protocol(text) != PROTOCOL as i32 {
            log::debug!("cod4 browser: different protocol info packet from {from}");
            return;
        }
        let src = self.source as usize;
        let local = self.source == Source::Local;
        let list = &mut self.lists[src];
        if local && !list.iter().any(|s| s.rec.addr == from) && list.len() < MAX_LOCAL {
            let mut s = Server::new(from);
            s.sent = self.last_ping;
            list.push(s);
        }
        let Some(s) = list.iter_mut().find(|s| s.rec.addr == from) else {
            return;
        };
        let Some(sent) = s.sent else {
            return;
        };
        // A CoD4x mark its status gave stays.
        let cod4x = s.rec.info.cod4x;
        s.rec.info = ServerInfo::parse(text);
        s.rec.info.cod4x |= cod4x;
        s.rec.answered = true;
        s.rec.misses = 0;
        s.rec.ping = (now - sent).as_millis().clamp(0, 999) as u16;
    }

    /// `ServerStatus`: asks `addr` for its status (`getstatus`, 0x4722ef).
    pub fn ask_status(&mut self, addr: SocketAddrV4) {
        self.status = Some((addr, None));
        (self.status_sent, self.status_new) = (None, false);
        self.status_resend(browser_now());
    }

    fn status_resend(&mut self, now: Instant) {
        let Some((addr, None)) = self.status else {
            return;
        };
        if self.status_sent.is_some_and(|t| now - t < STATUS_RESEND) {
            return;
        }
        self.scan.send(GETSTATUS, addr);
        self.status_sent = Some(now);
    }

    /// `LAN_AddServer` into the favourites.
    pub fn add_favorite(&mut self, addr: Option<SocketAddrV4>, name: &str) -> AddFavorite {
        let Some(addr) = addr else {
            return AddFavorite::BadAddress;
        };
        let favs = &mut self.lists[Source::Favorites as usize];
        if favs.iter().any(|s| s.rec.addr == addr) {
            return AddFavorite::InList;
        }
        if favs.len() >= MAX_FAVORITES - 1 {
            return AddFavorite::Full;
        }
        let mut s = Server::new(addr);
        s.rec.info.hostname = name.chars().take(31).collect();
        favs.push(s);
        self.dirty = true;
        self.save();
        AddFavorite::Added
    }

    /// `LAN_RemoveServer` from the favourites.
    pub fn remove_favorite(&mut self, addr: SocketAddrV4) {
        self.lists[Source::Favorites as usize].retain(|s| s.rec.addr != addr);
        self.dirty = true;
        self.save();
    }

    /// `LAN_SaveServersToCache`'s favourites over the file's old bytes:
    /// vcod leaves the Internet block as retail last wrote it. The file is
    /// replaced whole through a temp file, as CoD1's is.
    pub fn save(&mut self) {
        if let Err(e) = self.write_favorites() {
            self.save_failed(&e);
        }
    }

    fn write_favorites(&self) -> Result<(), String> {
        let Some(path) = self.cache.as_ref().or(self.bad_cache.as_ref()) else {
            return Ok(());
        };
        if self.cache.is_none() {
            return Err(format!("{} is no CoD4 server list", path.display()));
        }
        let mut file = read_cache(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?
            .unwrap_or_else(|| vec![0; vcod_cod4::net::browser::CACHE_LEN]);
        let favorites: Vec<Record> = self.lists[2].iter().map(|s| s.rec.clone()).collect();
        ServerCache::write_favorites(&favorites, &mut file);
        files::write_whole(path, &file).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }
}

/// The server cache's bytes, `None` when there is none; an error for a
/// file that cannot be read or is no 1.7 cache.
fn read_cache(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let file = files::read_if_any(path)?;
    match file.as_deref().map(ServerCache::read) {
        Some(None) => Err(std::io::Error::other("not a CoD4 server cache")),
        _ => Ok(file),
    }
}

/// The join menu's list boxes: the servers (`FEEDER_SERVERS`) and the
/// info popup's status (`FEEDER_SERVERSTATUS`).
pub const FEEDER_SERVERS: f32 = 2.0;
pub const FEEDER_SERVERSTATUS: f32 = 13.0;
/// The join menu's owner draws: the source, the refresh line, the game
/// type filter.
pub const UI_NETSOURCE: i32 = 220;
pub const UI_SERVERREFRESHDATE: i32 = 247;
pub const UI_JOINGAMETYPE: i32 = 253;
/// The server info popup, `ServerStatus`'s.
const STATUS_MENU: &str = "serverinfo_popmenu";
/// The menu `JoinGame` opens.
pub const JOIN_MENU: &str = "pc_join_unranked";

/// The UI's browser dvars and their registered defaults (iw3mp.exe
/// 0x541d5b, 0x54205b..0x542342; cod4-handshake.md 12.3).
pub const UI_DVARS: [(&str, &str); 15] = [
    ("ui_netSource", "1"),
    ("ui_browserShowFull", "1"),
    ("ui_browserShowEmpty", "1"),
    ("ui_browserShowPassword", "-1"),
    ("ui_browserShowPure", "1"),
    ("ui_browserShowDedicated", "0"),
    ("ui_browserMod", "0"),
    ("ui_browserFriendlyfire", "-1"),
    ("ui_browserKillcam", "-1"),
    ("ui_browserHardcore", "-1"),
    ("ui_browserOldSchool", "-1"),
    ("ui_browserShowPunkBuster", "-1"),
    ("ui_joinGametype", "0"),
    ("ui_favoriteAddress", ""),
    ("password", ""),
];

/// vcod's own dvar, no retail one: 1 (the default) lists CoD4x servers,
/// 0 leaves them out of every list. A shell cvar, archived.
pub const SHOW_COD4X: &str = "ui_browserShowCoD4x";
/// What a CoD4x row's name column starts with: vcod joins one only when it
/// does not authenticate clients, which no answer shows
/// (cod4x-protocol.md 14, 18.4).
const COD4X_TAG: &str = "[CoD4x] ";

/// A dvar the browser's menus own: drawn and set though vcod has no cvar.
pub fn ui_dvar(name: &str) -> Option<&'static str> {
    UI_DVARS
        .iter()
        .find(|(d, _)| d.eq_ignore_ascii_case(name))
        .map(|&(_, v)| v)
}

/// The months `ui_lastServerRefresh_<n>` names (iw3mp.exe 0x723dc0).
const MONTHS: [&str; 12] = [
    "EXE_MONTH_ABV_JANUARY",
    "EXE_MONTH_ABV_FEBRUARY",
    "EXE_MONTH_ABV_MARCH",
    "EXE_MONTH_ABV_APRIL",
    "EXE_MONTH_ABV_MAY",
    "EXE_MONTH_ABV_JUN",
    "EXE_MONTH_ABV_JULY",
    "EXE_MONTH_ABV_AUGUST",
    "EXE_MONTH_ABV_SEPTEMBER",
    "EXE_MONTH_ABV_OCTOBER",
    "EXE_MONTH_ABV_NOVEMBER",
    "EXE_MONTH_ABV_DECEMBER",
];
/// `ui_netSource`'s names (0x723df0).
const SOURCES: [&str; 3] = ["EXE_LOCAL", "EXE_INTERNET", "EXE_FAVORITES"];
/// The status popup's labelled keys, in the order they lead the list,
/// and how each value reads: 0 as sent, 1 yes or no, 2 a game type,
/// 3 a map (0x723e00).
const STATUS_KEYS: [(&str, &str, u8); 25] = [
    ("sv_hostname", "@EXE_SV_INFO_SERVERNAME", 0),
    ("address", "@EXE_SV_INFO_ADDRESS", 0),
    ("pswrd", "@EXE_SV_INFO_PASSWORD", 1),
    ("gamename", "@EXE_SV_INFO_GAMENAME", 0),
    ("g_gametype", "@EXE_SV_INFO_GAMETYPE", 2),
    ("sv_pure", "@EXE_SV_INFO_PURE", 1),
    ("mapname", "@EXE_SV_INFO_MAP", 3),
    ("shortversion", "@EXE_SV_INFO_VERSION", 0),
    ("protocol", "@EXE_SV_INFO_PROTOCOL", 0),
    ("sv_maxping", "@EXE_SV_INFO_MAXPING", 0),
    ("sv_minping", "@EXE_SV_INFO_MINPING", 0),
    ("sv_maxrate", "@EXE_SV_INFO_MAXRATE", 0),
    ("sv_floodprotect", "@EXE_SV_INFO_FLOODPROTECT", 1),
    ("sv_allowanonymous", "@EXE_SV_INFO_ALLOWANON", 0),
    ("sv_maxclients", "@EXE_SV_INFO_MAXCLIENTS", 0),
    ("sv_privateclients", "@EXE_SV_INFO_PRIVATECLIENTS", 0),
    ("scr_friendlyFire", "@EXE_SV_INFO_FRIENDLY_FIRE", 0),
    ("fs_game", "@EXE_SV_INFO_MOD", 0),
    ("mod", "@MENU_MODS", 1),
    ("scr_killcam", "@EXE_SV_INFO_KILLCAM", 1),
    ("g_antilag", "@EXE_SV_INFO_ANTILAG", 1),
    ("g_compassShowEnemies", "@EXE_SV_INFO_COMPASS_ENEMIES", 1),
    ("sv_voice", "@EXE_SV_INFO_VOICE", 1),
    ("sv_punkbuster", "@MPUI_PUNKBUSTER", 1),
    ("sv_disableClientConsole", "@EXE_SV_INFO_CLIENT_CONSOLE", 1),
];
/// The hardware column's icons by `hw` (0x549183..0x54924b).
const HARDWARE: [(u8, &str); 6] = [
    (0, "server_hardware_unknown"),
    (1, "server_hardware_linux_dedicated"),
    (2, "server_hardware_win_dedicated"),
    (3, "server_hardware_mac_dedicated"),
    (6, "server_hardware_win_listen"),
    (7, "server_hardware_mac_listen"),
];

/// What `JoinServer` asks the host to do: connect to `addr` with the
/// `password` dvar in the userinfo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinRequest {
    pub addr: SocketAddrV4,
    pub password: String,
}

/// The browser's display state: the rows shown (indexes into the
/// source's list), the picked server, the sort and the join asked for.
#[derive(Clone, Debug, Default)]
pub struct Display {
    pub rows: Vec<usize>,
    /// By address, as the rows move while servers answer.
    pub selected: Option<SocketAddrV4>,
    /// `ServerSort`'s column and its flip (0xcaf79b4, 0xcaf79b8).
    pub sort: Option<i32>,
    pub reverse: bool,
    pub join: Option<JoinRequest>,
    /// What [`Self::rows`] were built for.
    shown: Option<Shown>,
    /// The status popup's rows ([`ScriptMenus::status_rows`]).
    status: Vec<[String; 4]>,
}

/// What picks and orders the rows beside the servers themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Shown {
    source: Source,
    sort: Option<i32>,
    reverse: bool,
    show_full: bool,
    show_empty: bool,
    password: i32,
    pure: bool,
    dedicated: bool,
    modded: i32,
    /// Friendly fire, kill cam, hardcore, old school, PunkBuster: a value
    /// below 0 takes any.
    exact: [i32; 5],
    cod4x: bool,
    gametype: Option<String>,
}

/// No row of a list box is picked.
const NO_ROW: usize = usize::MAX;

/// A sort column's key: a number or a text, one kind per column.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum SortCol {
    Number(i64),
    Text(String),
}

use super::ScriptMenus;
use vcod_cod4::menuexp::atoi;
use vcod_cod4::net::parse::Gamestate;

impl ScriptMenus {
    /// Join Game: `pc_join_unranked` opens over the menu up, its
    /// `onOpen` (`UpdateFilter`) refreshing a Local source.
    #[cfg(test)]
    pub fn open_join(&mut self, gs: &Gamestate) -> Vec<String> {
        let mut out = Vec::new();
        self.push_menu(JOIN_MENU, gs, &mut out, 0);
        out
    }

    /// The browser's work for a frame: replies read, pings sent, the
    /// display rebuilt.
    pub fn pump_browser(&mut self, now: Instant) {
        if self.browser.status.is_some() && !self.is_open(STATUS_MENU) {
            self.browser.status = None;
            self.display.status.clear();
        }
        if let Some(to) = self.browser.lookup.as_ref().and_then(|l| l.poll()) {
            self.browser.lookup = None;
            self.create_favorite(to);
            if self.net_source() == Source::Favorites {
                self.refresh(Source::Favorites, true);
            }
        }
        self.browser.pump(now);
        if std::mem::take(&mut self.browser.status_new) {
            self.display.status = self.status_rows();
        }
        self.build_display();
    }

    /// The join `JoinServer` asked for, once.
    pub fn take_join(&mut self) -> Option<JoinRequest> {
        self.display.join.take()
    }

    fn net_source(&self) -> Source {
        Source::of(atoi(&self.dvar("ui_netSource").unwrap_or_default()))
    }

    /// The servers of the current source, as shown.
    #[cfg(test)]
    pub fn shown_servers(&self) -> Vec<&Server> {
        let list = self.browser.list(self.net_source());
        self.display
            .rows
            .iter()
            .filter_map(|&i| list.get(i))
            .collect()
    }

    fn selected_server(&self) -> Option<&Server> {
        let addr = self.display.selected?;
        let list = self.browser.list(self.net_source());
        list.iter().find(|s| s.rec.addr == addr)
    }

    /// The picked server's row, `None` when it is not shown.
    fn selected_row(&self) -> Option<usize> {
        let list = self.browser.list(self.net_source());
        let addr = self.display.selected?;
        (self.display.rows.iter()).position(|&i| list.get(i).is_some_and(|s| s.rec.addr == addr))
    }

    fn select_row(&mut self, row: usize) {
        let list = self.browser.list(self.net_source());
        let server = self.display.rows.get(row).and_then(|&i| list.get(i));
        self.display.selected = server.map(|s| s.rec.addr);
    }

    /// Every server list box picks the picked server's row. Its first row
    /// moves along while the pick was in view, as retail's does (0x5488a5),
    /// or goes to the `top`, and never past the last page.
    fn follow_selection(&mut self, top: bool) {
        let (picked, len) = (self.selected_row(), self.display.rows.len());
        for m in self.below.iter_mut().chain(self.open.as_mut()) {
            let Some(layout) = &m.layout else {
                continue;
            };
            for (i, it) in layout.items.iter().enumerate() {
                let TypeData::ListBox(lb) = &it.type_data else {
                    continue;
                };
                if it.feeder != FEEDER_SERVERS {
                    continue;
                }
                let rows = list_rows(lb, it.rect[3]);
                let (start, old) = m.lists.get(&i).copied().unwrap_or((0, NO_ROW));
                let start = match picked {
                    _ if top => 0,
                    Some(new) if (start..start + rows).contains(&old) => {
                        (start + new).saturating_sub(old)
                    }
                    _ => start,
                };
                let start = start.min(len.saturating_sub(rows));
                m.lists.insert(i, (start, picked.unwrap_or(NO_ROW)));
            }
        }
    }

    /// The game types `ui_joinGametype` walks: "All", then the zones'.
    fn join_gametype(&self) -> Option<&(String, String)> {
        let at = atoi(&self.dvar("ui_joinGametype").unwrap_or_default());
        usize::try_from(at - 1)
            .ok()
            .and_then(|i| self.lists.gametypes.get(i))
    }

    /// `UI_BuildServerDisplayList` (0x5472b0): the source's marked rows
    /// with a ping (any favourite), through the filter dvars, sorted.
    /// vcod also leaves out CoD4x servers when [`SHOW_COD4X`] is 0
    /// (cod4x-protocol.md 18.4). The first server shown is picked while none
    /// is; built again only when a server or a filter changed.
    pub(super) fn build_display(&mut self) {
        let src = self.net_source();
        let d = |n: &str| atoi(&self.dvar(n).unwrap_or_default());
        let shown = Shown {
            source: src,
            sort: self.display.sort,
            reverse: self.display.reverse,
            show_full: d("ui_browserShowFull") != 0,
            show_empty: d("ui_browserShowEmpty") != 0,
            password: d("ui_browserShowPassword"),
            pure: d("ui_browserShowPure") != 0,
            dedicated: d("ui_browserShowDedicated") != 0,
            modded: d("ui_browserMod"),
            exact: [
                d("ui_browserFriendlyfire"),
                d("ui_browserKillcam"),
                d("ui_browserHardcore"),
                d("ui_browserOldSchool"),
                d("ui_browserShowPunkBuster"),
            ],
            cod4x: self.dvar(SHOW_COD4X).is_none_or(|v| atoi(&v) != 0),
            gametype: self.join_gametype().map(|(g, _)| g.clone()),
        };
        let old = self.display.shown.as_ref();
        if !std::mem::take(&mut self.browser.dirty) && old == Some(&shown) {
            return;
        }
        let new_source = old.is_some_and(|o| o.source != src);
        let list = self.browser.list(src);
        let mut rows: Vec<usize> = (0..list.len())
            .filter(|&i| {
                let r = &list[i].rec;
                let i = &r.info;
                r.visible
                    && (r.ping as i16 > 0 || src == Source::Favorites)
                    && (shown.show_empty || i.clients != 0)
                    && (shown.show_full || i.clients != i.max_clients)
                    && (shown.password < 0 || i32::from(i.password) == shown.password)
                    && (!shown.pure || i.pure != 0)
                    && (!shown.dedicated || matches!(i.hw, 1..=3))
                    && (shown.modded < 0 || i32::from(i.modded) == shown.modded)
                    && (shown.cod4x || !i.cod4x)
                    && [i.ff, i.kc, i.hc, i.od, u8::from(i.pb)]
                        .iter()
                        .zip(shown.exact)
                        .all(|(&v, want)| want < 0 || i32::from(v) == want)
                    && (shown.gametype.as_ref()).is_none_or(|g| g.eq_ignore_ascii_case(&i.gametype))
            })
            .collect();
        if let Some(col) = shown.sort {
            // Each row's key is built once, not twice a comparison.
            if shown.reverse {
                rows.sort_by_cached_key(|&i| std::cmp::Reverse(self.sort_key(&list[i], col)));
            } else {
                rows.sort_by_cached_key(|&i| self.sort_key(&list[i], col));
            }
        }
        self.display.rows = rows;
        self.display.shown = Some(shown);
        if new_source || self.display.selected.is_none() {
            self.select_row(0);
        }
        self.follow_selection(new_source);
    }

    /// `LAN_CompareServers` (0x475b20) as a key: the column's, then the
    /// ping, the game type and the host name.
    fn sort_key(&self, s: &Server, col: i32) -> (SortCol, i16, String, String) {
        let i = s.info();
        let ping = s.rec.ping as i16;
        let host = || super::controls::clean(&i.hostname).to_lowercase();
        let n = |v: i64| SortCol::Number(v);
        let key = match col {
            0 => n(i.password.into()),
            // A `hw` of 0 sorts last.
            1 => n(i64::from(i.hw == 0) << 8 | i64::from(i.hw)),
            2 => SortCol::Text(host()),
            3 => SortCol::Text(self.map_name(&i.mapname)),
            4 => n(i.clients.into()),
            5 => SortCol::Text(self.gametype_name(&i.gametype)),
            6 => n(i.voice.into()),
            7 => n(i.pure.into()),
            8 => n(i.modded.into()),
            9 => n(i.pb.into()),
            _ => n(ping.into()),
        };
        (key, ping, i.gametype.clone(), host())
    }

    fn localized(&self, key: &str) -> String {
        match &self.strings {
            Some(l) => l.get(key).unwrap_or(key).to_string(),
            None => key.to_string(),
        }
    }

    /// A map's display name: its arena's long name, else itself.
    fn map_name(&self, map: &str) -> String {
        self.lists
            .maps
            .iter()
            .find(|a| a.map.eq_ignore_ascii_case(map))
            .map_or_else(|| map.to_string(), |a| self.localized(&a.longname))
    }

    /// A game type's display name, `?` for one the zones do not list.
    fn gametype_name(&self, g: &str) -> String {
        self.lists
            .gametypes
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(g))
            .map_or_else(|| "?".into(), |(_, k)| self.localized(k))
    }

    pub(super) fn browser_feeder_count(&self, feeder: f32) -> Option<usize> {
        if feeder == FEEDER_SERVERS {
            Some(self.display.rows.len())
        } else if feeder == FEEDER_SERVERSTATUS {
            Some(self.display.status.len())
        } else {
            None
        }
    }

    /// `UI_FeederItemText` (0x5483e0) for the two browser feeders.
    pub(super) fn browser_feeder_text(
        &self,
        feeder: f32,
        row: usize,
        col: usize,
    ) -> Option<String> {
        if feeder == FEEDER_SERVERSTATUS {
            return Some(
                (self.display.status.get(row))
                    .and_then(|r| r.get(col).cloned())
                    .unwrap_or_default(),
            );
        }
        if feeder != FEEDER_SERVERS {
            return None;
        }
        let list = self.browser.list(self.net_source());
        let Some(s) = self.display.rows.get(row).and_then(|&i| list.get(i)) else {
            return Some(String::new());
        };
        let i = s.info();
        let x = |on: bool| if on { "X".to_string() } else { String::new() };
        let ping = s.rec.ping as i16;
        Some(match col {
            0 => x(i.password != 0),
            2 if ping <= 0 => s.rec.addr.to_string(),
            2 if i.cod4x => format!("{COD4X_TAG}{}", i.hostname)
                .chars()
                .take(37)
                .collect(),
            2 => i.hostname.chars().take(37).collect(),
            3 => self.map_name(&i.mapname),
            4 => format!("{} ({})", i.clients, i.max_clients),
            5 => self.gametype_name(&i.gametype),
            6 => x(i.voice != 0),
            7 => x(i.pure != 0),
            8 => x(i.modded == 0),
            9 => x(i.pb),
            10 if ping <= 0 => "...".into(),
            10 => ping.to_string(),
            _ => String::new(),
        })
    }

    /// `UI_FeederItemImage`: the hardware column's icon.
    pub fn feeder_image(&self, feeder: f32, row: usize, col: usize) -> Option<&'static str> {
        if feeder != FEEDER_SERVERS || col != 1 {
            return None;
        }
        let list = self.browser.list(self.net_source());
        let s = self.display.rows.get(row).and_then(|&i| list.get(i))?;
        HARDWARE
            .iter()
            .find(|(hw, _)| *hw == s.info().hw)
            .map(|&(_, m)| m)
    }

    pub(super) fn browser_feeder_select(&mut self, feeder: f32, row: usize) -> bool {
        if feeder == FEEDER_SERVERS {
            self.select_row(row);
            true
        } else {
            feeder == FEEDER_SERVERSTATUS
        }
    }

    /// The status popup's rows, four columns each (`UI_BuildServerStatus`
    /// 0x548160): the address and the info, the labelled keys first in
    /// their table's order, a blank row and the header, then the players.
    fn status_rows(&self) -> Vec<[String; 4]> {
        let Some((addr, Some(st))) = &self.browser.status else {
            return Vec::new();
        };
        let mut pairs: Vec<(String, String)> = vec![("address".into(), addr.to_string())];
        pairs.extend(st.info.iter().cloned());
        let mut rows = Vec::new();
        for (key, label, kind) in STATUS_KEYS {
            if let Some((_, v)) = pairs.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
                let v = match kind {
                    1 if atoi(v) != 0 => "@EXE_YES".into(),
                    1 => "@EXE_NO".into(),
                    2 => self.gametype_name(v),
                    3 => self.map_name(v),
                    _ => v.clone(),
                };
                rows.push([label.to_string(), String::new(), String::new(), v]);
            }
        }
        for (k, v) in &pairs {
            if !STATUS_KEYS
                .iter()
                .any(|(key, _, _)| key.eq_ignore_ascii_case(k))
            {
                rows.push([k.clone(), String::new(), String::new(), v.clone()]);
            }
        }
        rows.push(Default::default());
        rows.push(
            [
                "@EXE_SV_INFO_NUM",
                "@EXE_SV_INFO_SCORE",
                "@EXE_SV_INFO_PING",
                "@EXE_SV_INFO_NAME",
            ]
            .map(String::from),
        );
        for (n, p) in st.players.iter().enumerate() {
            rows.push([
                n.to_string(),
                p.score.to_string(),
                p.ping.to_string(),
                p.name.clone(),
            ]);
        }
        rows
    }

    /// The text of the join menu's owner draws: the source, the game type
    /// filter and the refresh line (0x543a60, 0x543940, 0x543ef0).
    pub(super) fn browser_owner_text(&self, owner_draw: i32) -> Option<String> {
        let message = |text: &str| match &self.strings {
            Some(l) => l.message(text),
            None => text.to_string(),
        };
        let src = self.net_source() as usize;
        Some(match owner_draw {
            UI_NETSOURCE => message(&format!("EXE_NETSOURCE\u{14}{}", SOURCES[src])),
            UI_JOINGAMETYPE => match self.join_gametype() {
                Some((_, key)) => format!("@{key}"),
                None => "@EXE_ALL".into(),
            },
            UI_SERVERREFRESHDATE => {
                let b = &self.browser;
                if b.refreshing && b.waiting_master() {
                    "@EXE_WAITINGFORMASTERSERVERRESPONSE".into()
                } else if b.refreshing {
                    let total = b.list(self.net_source()).len();
                    let sent = b
                        .list(self.net_source())
                        .iter()
                        .filter(|s| s.sent.is_some())
                        .count();
                    message("EXE_GETTINGINFOFORSERVERS").replace("&&1", &format!("{sent}/{total}"))
                } else if let Some(why) = b.trouble.filter(|_| b.source as usize == src) {
                    why.into()
                } else {
                    let when = self
                        .dvar(&format!("ui_lastServerRefresh_{src}"))
                        .unwrap_or_default();
                    message("EXE_REFRESHTIME").replace("&&1", &when)
                }
            }
            _ => return None,
        })
    }

    /// A click or Enter (`forward`) or a back step on the source or the
    /// game type filter (0x544d00, 0x544c80); false for other items.
    pub(super) fn browser_owner_key(&mut self, owner_draw: i32, forward: bool) -> bool {
        match owner_draw {
            UI_NETSOURCE => {
                let cur = self.net_source() as i32;
                let next = (cur + if forward { 1 } else { 2 }) % 3;
                self.set_dvar("ui_netSource", &next.to_string());
                if next != 1 {
                    self.refresh(Source::of(next), true);
                }
            }
            UI_JOINGAMETYPE => {
                let n = self.lists.gametypes.len().min(31) as i32 + 1;
                let cur = atoi(&self.dvar("ui_joinGametype").unwrap_or_default());
                let next = (cur + if forward { 1 } else { n - 1 }).rem_euclid(n);
                self.set_dvar("ui_joinGametype", &next.to_string());
            }
            _ => return false,
        }
        self.build_display();
        true
    }

    /// `UI_StartServerRefresh`, the refresh date first.
    fn refresh(&mut self, src: Source, full: bool) {
        let now = jiff::ZonedDateTime::now();
        let month = self.localized(MONTHS[(now.month() - 1) as usize]);
        let date = format!(
            "{month} {}, {}   {}:{:02}",
            now.day(),
            now.year(),
            now.hour(),
            now.minute()
        );
        self.ui
            .dvars
            .insert(format!("ui_lastserverrefresh_{}", src as usize), date);
        let name = self.dvar("masterServerName");
        if let Some(n) = name.filter(|n| !n.is_empty()) {
            self.browser.master_name = n;
        }
        if let Some(p) = self.dvar("masterPort").and_then(|p| p.parse().ok()) {
            self.browser.master_port = p;
        }
        self.browser.refresh(src, full);
    }

    /// The browser's `uiScript`s (`UI_RunMenuScript`, 0x546186..0x546a77);
    /// false for another script.
    pub(super) fn browser_script(
        &mut self,
        name: &str,
        args: &[String],
        gs: &Gamestate,
        out: &mut Vec<String>,
    ) -> bool {
        let src = self.net_source();
        match name.to_ascii_lowercase().as_str() {
            "refreshservers" => self.refresh(src, true),
            "refreshfilter" => self.refresh(src, false),
            "updatefilter" => {
                if src == Source::Local {
                    self.refresh(src, true);
                }
                self.build_display();
                self.select_row(0);
                self.follow_selection(true);
            }
            "serverstatus" => {
                if let Some(addr) = self.selected_server().map(|s| s.rec.addr) {
                    self.browser.ask_status(addr);
                    self.display.status.clear();
                }
            }
            "joinserver" => {
                let Some((addr, pb)) = self.selected_server().map(|s| (s.rec.addr, s.info().pb))
                else {
                    return true;
                };
                // vcod runs no PunkBuster (`cl_punkbuster` 0).
                if pb && !self.joinpb_answered {
                    self.push_menu("joinpb_popmenu", gs, out, 1);
                    return true;
                }
                self.joinpb_answered = false;
                let password = self.dvar("password").unwrap_or_default();
                log::info!("cod4 browser: joining {addr}");
                self.display.join = Some(JoinRequest { addr, password });
            }
            "serversort" => {
                let col = args.first().map_or(0, |a| atoi(a));
                if self.display.sort == Some(col) {
                    self.display.reverse = !self.display.reverse;
                }
                self.display.sort = Some(col);
                self.build_display();
            }
            "addfavorite" => {
                if src != Source::Favorites
                    && let Some(s) = self.selected_server()
                {
                    let (addr, host) = (s.rec.addr, s.info().hostname.clone());
                    let r = self.browser.add_favorite(Some(addr), &host);
                    self.favorite_message(r);
                }
            }
            "deletefavorite" => {
                if src == Source::Favorites
                    && let Some(addr) = self.selected_server().map(|s| s.rec.addr)
                {
                    let row = self.selected_row();
                    self.browser.remove_favorite(addr);
                    // The row that takes its place is picked, as retail's
                    // row number stays.
                    self.build_display();
                    let last = self.display.rows.len().saturating_sub(1);
                    self.select_row(row.unwrap_or(0).min(last));
                    self.follow_selection(false);
                }
            }
            "createfavorite" => {
                if src == Source::Favorites {
                    let text = self.dvar("ui_favoriteAddress").unwrap_or_default();
                    self.browser.lookup = None;
                    if text.trim().is_empty() {
                        self.set_dvar("ui_favorite_message", "@EXE_FAVORITEADDRESSEMPTY");
                    } else if is_host_name(&text) {
                        // Retail waits for the name.
                        let lookup = Lookup::start(&text);
                        self.set_dvar("ui_favorite_message", &lookup.line());
                        self.browser.lookup = Some(lookup);
                    } else {
                        self.create_favorite(parse_address(&text));
                    }
                    self.refresh(src, true);
                }
            }
            "closejoin" => {
                if self.browser.refreshing {
                    self.browser.stop();
                    self.build_display();
                } else {
                    let cmds = [
                        vcod_cod4::scriptmenu::Cmd::Close("joinserver".into()),
                        vcod_cod4::scriptmenu::Cmd::Open("main".into()),
                    ];
                    self.run(JOIN_MENU, &cmds, gs, out, 1);
                }
            }
            "setpbclstatus" => {
                // `joinpb_popmenu`'s Yes: vcod joins without PunkBuster.
                self.joinpb_answered = true;
            }
            _ => return false,
        }
        true
    }

    fn create_favorite(&mut self, to: Option<SocketAddrV4>) {
        let r = self.browser.add_favorite(to, "default");
        self.favorite_message(r);
    }

    fn favorite_message(&mut self, r: AddFavorite) {
        let key = match r {
            AddFavorite::Added => "@EXE_FAVORITEADDED",
            AddFavorite::InList => "@EXE_FAVORITEINLIST",
            AddFavorite::Full => "@EXE_FAVORITELISTFULL",
            AddFavorite::BadAddress => "@EXE_BADSERVERADDRESS",
        };
        self.set_dvar("ui_favorite_message", key);
    }
}

impl Browser {
    /// Waiting on the master's name or its first answer.
    pub fn waiting_master(&self) -> bool {
        self.scan.master_pending()
            || (self.source == Source::Internet
                && self.scan.asked_master()
                && self.lists[1].is_empty())
    }
}

/// Now for the browser's ping clock: the wall's, or the clock a live test
/// runs its server on (`crate::harness::sim`).
pub(crate) fn browser_now() -> Instant {
    #[cfg(test)]
    if let Some(t) = crate::harness::sim::now() {
        return t;
    }
    Instant::now()
}

/// vcod-server's CoD4 `war` on mp_crash on a loopback port, served on a
/// thread for tests (the browser's, the front end's) until it is dropped:
/// `password` its `g_password`; [`TestServer::command`] sends client 0 a
/// server command. The server runs on a `sim` clock the starting thread
/// is put on, so only that thread's sleeps (`clk_sleep`) move it and a
/// loaded machine cannot starve the server past a client's wait.
#[cfg(test)]
pub(crate) struct TestServer {
    pub(crate) addr: SocketAddrV4,
    run: std::sync::Arc<std::sync::atomic::AtomicBool>,
    commands: mpsc::Sender<String>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(test)]
impl TestServer {
    pub(crate) fn start(password: &str) -> Option<TestServer> {
        use crate::harness::{serve_until, sim};
        use std::sync::atomic::{AtomicBool, Ordering};
        use vcod_server::cod4::{Cod4Config, Cod4Server};
        let install = vcod_cod4::testing::cod4_install()?;
        let run = std::sync::Arc::new(AtomicBool::new(true));
        let flag = run.clone();
        let password = password.to_string();
        let (tx, rx) = mpsc::channel();
        let (cmd_tx, cmd_rx) = mpsc::channel::<String>();
        let clock = sim::Clock::new();
        let served = clock.clone();
        // The server is built on its own thread: it is not `Send`.
        let h = std::thread::spawn(move || {
            let mut sv = Cod4Server::new(
                Cod4Config {
                    map: "mp_crash".into(),
                    gametype: "war".into(),
                    hostname: "^1vcod ^7browser".into(),
                    max_clients: 6,
                },
                7,
            );
            sv.load(Some(&install)).unwrap();
            sv.set_cvar("g_password", &password);
            let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
            sock.set_nonblocking(true).unwrap();
            tx.send(sock.local_addr().unwrap()).unwrap();
            let finished = || !flag.load(Ordering::Relaxed);
            serve_until(&mut sv, &sock, &served, finished, |sv, _, _| {
                while let Ok(c) = cmd_rx.try_recv() {
                    sv.send_server_command(0, &c);
                }
                true
            });
        });
        let SocketAddr::V4(addr) = rx.recv().ok()? else {
            return None;
        };
        sim::install(Some(clock));
        Some(TestServer {
            addr,
            run,
            commands: cmd_tx,
            handle: Some(h),
        })
    }

    pub(crate) fn command(&self, text: &str) {
        let _ = self.commands.send(text.to_string());
    }
}

#[cfg(test)]
impl Drop for TestServer {
    fn drop(&mut self) {
        self.run.store(false, std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        crate::harness::sim::install(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cod4_hud::{Cod4Hud, MenuAssets};
    use crate::cod4_menu::paint;
    use crate::hud::cod2elem::ScreenPlacement;
    use crate::hud::font;
    use crate::play::cod4_menus::{Join, MenuKey};

    const SIZE: (f32, f32) = (640.0, 480.0);

    /// The front end's menus: `ui_mp`'s over the HUD zones, as the main
    /// menu loads them, with the zones' game types, maps and strings.
    fn front_end(hud: &Cod4Hud) -> ScriptMenus {
        let (defs, tables) = hud.script_menus().unwrap();
        let mut m = ScriptMenus::new(Join::default());
        m.set_defs(defs.clone(), tables.clone());
        m.set_lists(hud.ui_lists().unwrap().clone());
        m.strings = hud.strings();
        m
    }

    fn texts(m: &ScriptMenus, a: &MenuAssets) -> Vec<(String, [f32; 2])> {
        paint(m, a, SIZE, 0, true).1
    }

    fn click_at(m: &mut ScriptMenus, gs: &Gamestate, p: [f32; 2]) -> Vec<String> {
        m.mouse_move(None, Some(p), SIZE, gs);
        m.click(SIZE, gs)
    }

    /// Moves the cursor onto the drawn text `label` and clicks.
    fn click(m: &mut ScriptMenus, a: &MenuAssets, gs: &Gamestate, label: &str) -> Vec<String> {
        let t = texts(m, a);
        let p = t
            .iter()
            .find(|(s, _)| s == label)
            .unwrap_or_else(|| panic!("no {label:?} in {t:?}"))
            .1;
        click_at(m, gs, [p[0] + 2.0, p[1] - 4.0])
    }

    /// Pumps the browser a frame at a time until `done` or 5 s pass, the
    /// frame's sleep first: a Local reply read in the broadcast's own
    /// millisecond has ping 0, which the display list hides (retail's
    /// `time - start` at 0x470df3 has no `+ 1` either). The 5 s are on a
    /// [`TestServer`]'s clock where one runs, and on the wall too: a
    /// loopback helper thread (a fake master, the resolve) answers in
    /// wall time.
    fn pump_until(m: &mut ScriptMenus, done: impl Fn(&ScriptMenus) -> bool) -> bool {
        use crate::harness::{clk_now, clk_sleep};
        let (t0, wall) = (clk_now(), Instant::now());
        let budget = Duration::from_secs(5);
        while clk_now() - t0 < budget || wall.elapsed() < budget {
            clk_sleep(Duration::from_millis(16));
            // the helpers' turn
            std::thread::sleep(Duration::from_millis(1));
            m.pump_browser(browser_now());
            if done(m) {
                return true;
            }
        }
        false
    }

    fn open_name(m: &ScriptMenus) -> &str {
        m.open().map_or("", |o| o.name.as_str())
    }

    /// Join Game against vcod-server on loopback, through the zone's
    /// `pc_join_unranked`: Local finds the server (its broadcast pointed
    /// at the server's port), the row draws the cleaned host name, the
    /// map's display name, `0 (6)`, the game type and a ping; Server Info
    /// lists `getstatus`'s keys over the join menu and Esc uncovers it;
    /// the password popup's field takes typed text into `password`; Join
    /// asks the host to connect with it, and the server lets a client with
    /// that password in and refuses one without.
    #[test]
    fn cod4_join_game_lists_a_lan_server_and_joins_it_with_its_password() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let Some(server) = TestServer::start("secret") else {
            return;
        };
        let addr = server.addr;
        let mut hud = Cod4Hud::default();
        hud.load(&install.root().join("main"), "ui_mp");
        let a = hud.menu_assets().unwrap();
        let gs = Gamestate::default();
        let mut m = front_end(&hud);
        m.browser.lan_targets = vec![addr];
        m.set_dvar("ui_netSource", "0");
        m.open_join(&gs);
        assert_eq!(open_name(&m), JOIN_MENU);
        assert!(
            m.open().unwrap().layout.is_some(),
            "the join menu evaluates"
        );
        assert!(
            pump_until(&mut m, |m| !m.shown_servers().is_empty()
                && !m.browser.refreshing),
            "Local found no server"
        );
        let t: Vec<String> = texts(&m, &a).into_iter().map(|(s, _)| s).collect();
        let row = m.shown_servers()[0].clone();
        assert_eq!(row.rec.addr, addr);
        assert!(row.rec.ping > 0 && row.rec.ping < 999, "{}", row.rec.ping);
        for want in ["^1vcod ^7browser", "Crash", "0 (6)", "Team Deathmatch", "X"] {
            assert!(t.iter().any(|s| s == want), "{want:?} not in {t:?}");
        }
        assert!(t.iter().any(|s| s == &row.rec.ping.to_string()), "{t:?}");
        // The source line and the refresh line localize.
        assert!(t.iter().any(|s| s.contains("Local")), "{t:?}");
        assert!(!t.iter().any(|s| s.contains("EXE_")), "{t:?}");
        // The hardware icon draws in its column.
        let tex = hud.texture_of("server_hardware_linux_dedicated").unwrap();
        assert!(
            paint(&m, &a, SIZE, 0, true)
                .0
                .iter()
                .any(|q| q.texture == tex)
        );

        // The row picked, Server Info opens over the join menu.
        click_at(&mut m, &gs, [100.0, 89.0]);
        assert_eq!(m.display.selected, Some(addr));
        click(&mut m, &a, &gs, "Server Info");
        assert_eq!(open_name(&m), "serverinfo_popmenu");
        assert!(pump_until(&mut m, |m| !m.display.status.is_empty()));
        let t: Vec<String> = texts(&m, &a).into_iter().map(|(s, _)| s).collect();
        for want in ["Crash", "1.7", "Call of Duty 4", "Password Protected"] {
            assert!(t.iter().any(|s| s.contains(want)), "{want:?} not in {t:?}");
        }
        let mut out = Vec::new();
        m.key(MenuKey::Escape, &gs, &mut out);
        assert_eq!(open_name(&m), JOIN_MENU);

        // The password popup: its field takes the text, Enter accepts.
        click(&mut m, &a, &gs, "Password");
        assert_eq!(open_name(&m), "password_popmenu");
        assert!(m.editing());
        m.type_text("secrex");
        m.key(MenuKey::Char(127), &gs, &mut out);
        m.type_text("t");
        m.key(MenuKey::Enter, &gs, &mut out);
        assert_eq!(open_name(&m), JOIN_MENU);
        assert_eq!(m.dvar("password").as_deref(), Some("secret"));

        click(&mut m, &a, &gs, "Join Server");
        let join = m.take_join().expect("Join Server asks for a join");
        assert_eq!(
            join,
            JoinRequest {
                addr,
                password: "secret".into()
            }
        );
        use crate::play::cod4::{Cod4Session, Connect};
        let to = SocketAddr::V4(addr);
        let s = Cod4Session::connect(
            to,
            Connect {
                info: vcod_common::net::Userinfo {
                    name: "joiner".into(),
                    password: "secret".into(),
                    ..Default::default()
                },
                ..Connect::default()
            },
        );
        assert!(s.is_ok(), "{:?}", s.err());
        let refused = Cod4Session::connect(to, Connect::new("nopass", Join::default()));
        let why = format!("{:#}", refused.err().expect("no password, no join"));
        assert!(why.contains("GAME_INVALIDPASSWORD"), "{why}");
        drop(server);
    }

    /// A master that never answers is told once; one whose list came, or a
    /// refresh the player stopped, is not.
    #[test]
    fn a_silent_master_is_told() {
        let t0 = browser_now();
        let mut b = Browser {
            master_due: Some(t0 + MASTER_TIMEOUT),
            ..Browser::default()
        };
        b.pump(t0);
        assert_eq!(b.take_failure(), None);
        b.pump(t0 + MASTER_TIMEOUT);
        let told = b.take_failure();
        assert_eq!(told.as_deref(), Some(crate::frontend::scan::NO_MASTER));
        assert_eq!(b.trouble, Some(REFRESH_FAILED));
        b.pump(t0 + MASTER_TIMEOUT * 2);
        assert_eq!(b.take_failure(), None);
        b.master_due = Some(t0);
        b.stop();
        b.pump(t0 + MASTER_TIMEOUT);
        assert_eq!(b.take_failure(), None);
    }

    /// [`JOIN_MENU`] with a list of four rows a page, open on `n`
    /// favourites that answered, `10.0.0.0` first and slowest last.
    fn favourites(n: u8) -> ScriptMenus {
        use vcod_cod4::assets::ui::ListBox;
        use vcod_cod4::scriptmenu::{Layout, LayoutItem, ScriptMenu};
        let list = LayoutItem {
            feeder: FEEDER_SERVERS,
            kind: 6,
            rect: [0.0, 0.0, 100.0, 50.0],
            type_data: TypeData::ListBox(ListBox {
                element_height: 10.0,
                ..ListBox::default()
            }),
            ..LayoutItem::default()
        };
        let menu = |name: &str, items: Vec<LayoutItem>| {
            let layout = Layout {
                items,
                ..Layout::default()
            };
            let m = ScriptMenu {
                name: name.into(),
                layout: Some(std::sync::Arc::new(layout)),
                ..ScriptMenu::default()
            };
            (name.to_string(), m)
        };
        let menus = [
            menu(JOIN_MENU, vec![list]),
            menu("joinpb_popmenu", Vec::new()),
        ];
        let mut m = ScriptMenus::new(Join::default());
        m.set_defs(menus.into(), Default::default());
        m.browser.lan_targets.clear();
        m.set_dvar("ui_netSource", "2");
        for i in 0..n {
            let mut s = Server::new(fav(i));
            s.rec.ping = 10 + u16::from(i);
            s.rec.info.pure = 1;
            m.browser.lists[2].push(s);
        }
        m.open_join(&Gamestate::default());
        m.build_display();
        m
    }

    fn fav(i: u8) -> SocketAddrV4 {
        SocketAddrV4::new([10, 0, 0, i].into(), 28960)
    }

    fn script(m: &mut ScriptMenus, name: &str, args: &[&str]) {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        assert!(m.browser_script(name, &args, &Gamestate::default(), &mut Vec::new()));
    }

    /// The pick stays on its server while rows go in above it, its list box
    /// row and the page with it, and Join joins that server, through the
    /// PunkBuster popup too.
    #[test]
    fn the_join_goes_to_the_server_picked() {
        let mut m = favourites(10);
        assert_eq!(m.list_state(0), (0, 0), "the first row is picked");
        script(&mut m, "serversort", &["10"]);
        // A click on the third row.
        m.open.as_mut().unwrap().lists.insert(0, (0, 2));
        m.browser_feeder_select(FEEDER_SERVERS, 2);
        assert_eq!(m.list_state(0), (0, 2));
        let ping = |m: &mut ScriptMenus, i: usize, ping: u16| {
            m.browser.lists[2][i].rec.ping = ping;
            m.browser.dirty = true;
            m.build_display();
        };
        ping(&mut m, 7, 1);
        ping(&mut m, 8, 1);
        assert_eq!(m.list_state(0), (2, 4), "two rows went in above");
        m.browser.lists[2][2].rec.info.pb = true;
        script(&mut m, "joinserver", &[]);
        assert_eq!(open_name(&m), "joinpb_popmenu");
        ping(&mut m, 9, 1);
        script(&mut m, "setpbclstatus", &[]);
        script(&mut m, "joinserver", &[]);
        assert_eq!(m.take_join().map(|j| j.addr), Some(fav(2)));

        m.close();
        assert_eq!(m.list_state(0), (3, 5));
        // Out of view the page stays; a pick a filter hides is not drawn.
        m.open.as_mut().unwrap().lists.insert(0, (0, 5));
        ping(&mut m, 6, 1);
        assert_eq!(m.list_state(0), (0, 6));
        script(&mut m, "deletefavorite", &[]);
        assert_eq!(m.browser.lists[2].len(), 9);
        assert_eq!(m.list_state(0).1, 6, "the next row takes its place");
        script(&mut m, "updatefilter", &[]);
        assert_eq!(m.list_state(0), (0, 0));
        m.set_dvar("ui_browserShowDedicated", "1");
        m.build_display();
        assert_eq!(m.list_state(0), (0, NO_ROW));
    }

    /// New Favorite with a host name says that it looks the name up, then
    /// how it went.
    #[test]
    fn a_favourite_by_host_name_is_looked_up() {
        let mut m = favourites(0);
        // No name holds a NUL, so no name server is asked.
        for (addr, ends) in [
            ("localhost:29661", "@EXE_FAVORITEADDED"),
            ("no\0where", "@EXE_BADSERVERADDRESS"),
        ] {
            m.set_dvar("ui_favoriteAddress", addr);
            script(&mut m, "createfavorite", &[]);
            let message = |m: &ScriptMenus| m.dvar("ui_favorite_message").unwrap();
            assert_eq!(message(&m), format!("Looking up {addr}..."));
            assert!(pump_until(&mut m, |m| m.browser.lookup.is_none()));
            assert_eq!(message(&m), ends);
        }
        let home = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 29661);
        assert_eq!(m.browser.lists[2].len(), 1);
        assert_eq!(m.browser.lists[2][0].rec.addr, home);
    }

    /// The rows are built again only for a server or a filter that changed,
    /// and the status popup's once for an answer.
    #[test]
    fn unchanged_rows_are_not_built_again() {
        let mut m = favourites(3);
        m.display.rows = vec![1];
        m.pump_browser(browser_now());
        assert_eq!(m.display.rows, [1]);
        m.set_dvar("ui_browserShowFull", "0");
        m.pump_browser(browser_now());
        assert!(m.display.rows.is_empty(), "0 of 0 players is full");
        m.display.status = vec![["a", "b", "c", "d"].map(String::from)];
        let cell = m.browser_feeder_text(FEEDER_SERVERSTATUS, 0, 3);
        assert_eq!(cell.as_deref(), Some("d"));
        // With its popup closed nobody is asked again.
        m.browser.status = Some((fav(1), None));
        m.pump_browser(browser_now());
        assert!(m.browser.status.is_none() && m.display.status.is_empty());
    }

    /// The refresh line of a Local refresh nobody answers says so, on Local
    /// alone and until the next refresh.
    #[test]
    fn an_empty_network_is_told() {
        let mut m = ScriptMenus::new(Join::default());
        m.browser.lan_targets.clear();
        m.set_dvar("ui_netSource", "0");
        let line = |m: &ScriptMenus| m.browser_owner_text(UI_SERVERREFRESHDATE).unwrap();
        m.refresh(Source::Local, true);
        assert_ne!(line(&m), NOBODY_LOCAL);
        m.pump_browser(browser_now() + PING_WAIT * 2);
        assert_eq!(line(&m), NOBODY_LOCAL);
        m.set_dvar("ui_netSource", "1");
        assert_ne!(line(&m), NOBODY_LOCAL);
    }

    /// A cache that is no CoD4 cache, or that cannot be read, keeps its
    /// bytes when a favourite is added, also when it only broke since.
    #[test]
    fn favourites_spare_a_cache_that_does_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(vcod_cod4::net::browser::CACHE_FILE);
        let add =
            |b: &mut Browser, a: &str| b.add_favorite(a.parse().ok(), "Home") == AddFavorite::Added;
        let mut good = Browser::with_cache(path.clone());
        assert!(add(&mut good, "10.0.0.1:28960"));
        assert_eq!(Browser::with_cache(path.clone()).lists[2].len(), 1);
        std::fs::write(&path, b"torn").unwrap();
        assert!(add(
            &mut Browser::with_cache(path.clone()),
            "10.0.0.2:28960"
        ));
        assert!(add(&mut good, "10.0.0.3:28960"));
        assert_eq!(std::fs::read(&path).unwrap(), b"torn");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let mut unread = Browser::with_cache(path.clone());
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, b"back").unwrap();
        assert!(add(&mut unread, "10.0.0.4:28960"));
        assert_eq!(std::fs::read(&path).unwrap(), b"back");
    }

    /// Favorites and Internet: New Favorite's popup takes an address,
    /// `CreateFavorite` adds it, says so in `fav_message_popmenu` and
    /// pings it; `servercache.dat` keeps it. The source steps to Internet,
    /// whose refresh asks a fake master on loopback (`masterServerName`,
    /// `masterPort`) for `getservers 6 full empty`; the server it lists
    /// is pinged and shown.
    #[test]
    fn cod4_favorites_and_a_fake_masters_list() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let Some(server) = TestServer::start("") else {
            return;
        };
        let addr = server.addr;
        let mut hud = Cod4Hud::default();
        hud.load(&install.root().join("main"), "ui_mp");
        let a = hud.menu_assets().unwrap();
        let gs = Gamestate::default();
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join(vcod_cod4::net::browser::CACHE_FILE);
        let mut m = front_end(&hud);
        m.browser = Browser::with_cache(cache.clone());
        m.browser.lan_targets.clear();
        m.set_dvar("ui_netSource", "2");
        m.open_join(&gs);
        click(&mut m, &a, &gs, "New Favorite");
        assert_eq!(open_name(&m), "createfavorite_popmenu");
        assert!(m.editing());
        m.type_text(&addr.to_string());
        let mut out = Vec::new();
        m.key(MenuKey::Enter, &gs, &mut out);
        assert_eq!(open_name(&m), "fav_message_popmenu");
        assert_eq!(
            m.dvar("ui_favorite_message").as_deref(),
            Some("@EXE_FAVORITEADDED")
        );
        let t: Vec<String> = texts(&m, &a).into_iter().map(|(s, _)| s).collect();
        assert!(!t.iter().any(|s| s.contains("EXE_")), "{t:?}");
        click(&mut m, &a, &gs, "OK");
        assert_eq!(open_name(&m), JOIN_MENU);
        assert!(pump_until(&mut m, |m| {
            m.shown_servers()
                .first()
                .is_some_and(|s| s.rec.ping != NO_PING && !m.browser.refreshing)
        }));
        let t: Vec<String> = texts(&m, &a).into_iter().map(|(s, _)| s).collect();
        assert!(t.iter().any(|s| s == "^1vcod ^7browser"), "{t:?}");
        let saved = ServerCache::read(&std::fs::read(&cache).unwrap()).unwrap();
        assert_eq!(saved.favorites.len(), 1);
        assert_eq!(saved.favorites[0].addr, addr);
        assert_eq!(saved.favorites[0].info.hostname, "^1vcod ^7browser");
        assert_eq!(
            Browser::with_cache(cache.clone())
                .list(Source::Favorites)
                .len(),
            1
        );

        // A fake master on loopback lists the server.
        let master = UdpSocket::bind("127.0.0.1:0").unwrap();
        master
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let port = master.local_addr().unwrap().port();
        let answer = std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            let (n, from) = master.recv_from(&mut buf).ok()?;
            let mut reply = b"\xff\xff\xff\xffgetserversResponse\n\0".to_vec();
            reply.push(b'\\');
            reply.extend_from_slice(&addr.ip().octets());
            reply.extend_from_slice(&addr.port().to_be_bytes());
            reply.extend_from_slice(b"\\EOT\0\0\0");
            master.send_to(&reply, from).ok()?;
            Some(buf[..n].to_vec())
        });
        m.set_dvar("masterServerName", "127.0.0.1");
        m.set_dvar("masterPort", &port.to_string());
        // Favorites -> Local -> Internet.
        for _ in 0..2 {
            let t = texts(&m, &a);
            let p = t.iter().find(|(s, _)| s.starts_with("Source")).unwrap().1;
            click_at(&mut m, &gs, [p[0] + 2.0, p[1] - 4.0]);
        }
        assert_eq!(m.dvar("ui_netSource").as_deref(), Some("1"));
        click(&mut m, &a, &gs, "Refresh List");
        assert!(pump_until(&mut m, |m| m
            .shown_servers()
            .first()
            .is_some_and(|s| s.rec.addr == addr && !m.browser.refreshing)));
        assert_eq!(
            answer.join().unwrap().as_deref(),
            Some(&b"\xff\xff\xff\xffgetservers 6 full empty"[..])
        );
        drop(server);
    }

    /// A fake server on loopback: it answers `getinfo` with `info` until
    /// `run` drops.
    fn fake_server(
        info: &'static str,
        run: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> (SocketAddrV4, std::thread::JoinHandle<()>) {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let SocketAddr::V4(addr) = sock.local_addr().unwrap() else {
            unreachable!()
        };
        let run = run.clone();
        let h = std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            while run.load(std::sync::atomic::Ordering::Relaxed) {
                if let Ok((n, from)) = sock.recv_from(&mut buf)
                    && buf[..n].starts_with(b"\xff\xff\xff\xffgetinfo")
                {
                    let reply = format!("\u{ff}\u{ff}\u{ff}\u{ff}infoResponse\n{info}");
                    let bytes: Vec<u8> = reply.chars().map(|c| c as u32 as u8).collect();
                    let _ = sock.send_to(&bytes, from);
                }
            }
        });
        (addr, h)
    }

    /// CoD4x servers are listed and marked (cod4x-protocol.md 14, 18.4): a
    /// fake master on loopback lists a stock 1.7 server (`kc\\1`) and a
    /// CoD4x one (`shortversion\\x21`, `ki\\1`); Internet shows both, the
    /// CoD4x row's name marked, and the killcam filter reads `ki` on it.
    /// `ui_browserShowCoD4x` 0 leaves it out, there and in Local's
    /// broadcast.
    #[test]
    fn cod4_browser_lists_and_marks_cod4x_servers() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut hud = Cod4Hud::default();
        hud.load(&install.root().join("main"), "ui_mp");
        let a = hud.menu_assets().unwrap();
        let gs = Gamestate::default();
        let run = std::sync::Arc::new(AtomicBool::new(true));
        let (stock, h1) = fake_server(
            "\\protocol\\6\\hostname\\stock host\\mapname\\mp_crash\\clients\\1\\sv_maxclients\\8\\gametype\\war\\pure\\1\\kc\\1\\hw\\1",
            &run,
        );
        let (x, h2) = fake_server(
            "\\voice\\0\\mod\\0\\hw\\1\\od\\0\\hc\\0\\ki\\1\\ff\\0\\pswrd\\0\\shortversion\\x21\\build\\1231\\pure\\1\\gametype\\war\\sv_maxclients\\8\\g_humanplayers\\1\\clients\\1\\mapname\\mp_crash\\hostname\\x host\\protocol\\6",
            &run,
        );
        let master = UdpSocket::bind("127.0.0.1:0").unwrap();
        master
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let port = master.local_addr().unwrap().port();
        let answer = std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            let (_, from) = master.recv_from(&mut buf).ok()?;
            let mut reply = b"\xff\xff\xff\xffgetserversResponse\n\0".to_vec();
            for addr in [stock, x] {
                reply.push(b'\\');
                reply.extend_from_slice(&addr.ip().octets());
                reply.extend_from_slice(&addr.port().to_be_bytes());
            }
            reply.extend_from_slice(b"\\EOT\0\0\0");
            master.send_to(&reply, from).ok()
        });
        let mut m = front_end(&hud);
        m.browser.lan_targets.clear();
        m.set_dvar("ui_netSource", "1");
        m.set_dvar("masterServerName", "127.0.0.1");
        m.set_dvar("masterPort", &port.to_string());
        m.open_join(&gs);
        click(&mut m, &a, &gs, "Refresh List");
        let answered = |m: &ScriptMenus, src: Source| {
            let l = m.browser.list(src);
            l.len() == 2 && l.iter().all(|s| s.rec.answered) && !m.browser.refreshing
        };
        assert!(pump_until(&mut m, |m| answered(m, Source::Internet)));
        assert!(answer.join().unwrap().is_some());
        let shown = |m: &ScriptMenus| -> Vec<SocketAddrV4> {
            let mut v: Vec<_> = m.shown_servers().iter().map(|s| s.rec.addr).collect();
            v.sort();
            v
        };
        let mut both = vec![stock, x];
        both.sort();
        assert_eq!(shown(&m), both);
        let t: Vec<String> = texts(&m, &a).into_iter().map(|(s, _)| s).collect();
        assert!(t.iter().any(|s| s == "[CoD4x] x host"), "{t:?}");
        assert!(t.iter().any(|s| s == "stock host"), "{t:?}");
        let row = |m: &ScriptMenus, at: SocketAddrV4| {
            let l = m.browser.list(Source::Internet);
            l.iter().find(|s| s.rec.addr == at).unwrap().info().clone()
        };
        assert!(row(&m, x).cod4x && !row(&m, stock).cod4x);
        assert_eq!((row(&m, x).kc, row(&m, stock).kc), (1, 1));
        m.set_dvar("ui_browserKillcam", "1");
        m.pump_browser(Instant::now());
        assert_eq!(shown(&m), both);
        m.set_dvar("ui_browserKillcam", "0");
        m.pump_browser(Instant::now());
        assert!(shown(&m).is_empty());
        m.set_dvar("ui_browserKillcam", "-1");

        m.set_dvar(SHOW_COD4X, "0");
        m.pump_browser(Instant::now());
        assert_eq!(shown(&m), [stock]);
        let t: Vec<String> = texts(&m, &a).into_iter().map(|(s, _)| s).collect();
        assert!(!t.iter().any(|s| s.contains("x host")), "{t:?}");

        // Local: the broadcast pointed at both.
        m.browser.lan_targets = vec![stock, x];
        m.set_dvar("ui_netSource", "0");
        m.refresh(Source::Local, true);
        assert!(pump_until(&mut m, |m| answered(m, Source::Local)));
        assert_eq!(shown(&m), [stock]);
        m.set_dvar(SHOW_COD4X, "1");
        m.pump_browser(Instant::now());
        assert_eq!(shown(&m), both);
        run.store(false, Ordering::Relaxed);
        let _ = (h1.join(), h2.join());
    }

    /// A double-click on a PunkBuster server's row in Internet: the
    /// list's `doubleClick` runs `JoinServer`, which opens
    /// `joinpb_popmenu`, and the click's `Item_Action` then runs the list
    /// item's own `action`, not an item of the popup (the playtest's
    /// panic: item 58 of a 15-item menu).
    #[test]
    fn cod4_double_click_on_a_pb_server_opens_the_pb_popup() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut hud = Cod4Hud::default();
        hud.load(&install.root().join("main"), "ui_mp");
        let a = hud.menu_assets().unwrap();
        let gs = Gamestate::default();
        let run = std::sync::Arc::new(AtomicBool::new(true));
        let (pb, h) = fake_server(
            "\\protocol\\6\\hostname\\pb host\\mapname\\mp_crash\\clients\\1\\sv_maxclients\\8\\gametype\\war\\pure\\1\\hw\\1\\pb\\1",
            &run,
        );
        let master = UdpSocket::bind("127.0.0.1:0").unwrap();
        master
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let port = master.local_addr().unwrap().port();
        let answer = std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            let (_, from) = master.recv_from(&mut buf).ok()?;
            let mut reply = b"\xff\xff\xff\xffgetserversResponse\n\0\\".to_vec();
            reply.extend_from_slice(&pb.ip().octets());
            reply.extend_from_slice(&pb.port().to_be_bytes());
            reply.extend_from_slice(b"\\EOT\0\0\0");
            master.send_to(&reply, from).ok()
        });
        let mut m = front_end(&hud);
        m.browser.lan_targets.clear();
        m.set_dvar("ui_netSource", "1");
        m.set_dvar("masterServerName", "127.0.0.1");
        m.set_dvar("masterPort", &port.to_string());
        m.open_join(&gs);
        click(&mut m, &a, &gs, "Refresh List");
        assert!(pump_until(&mut m, |m| {
            m.shown_servers()
                .first()
                .is_some_and(|s| s.rec.answered && !m.browser.refreshing)
        }));
        assert!(answer.join().unwrap().is_some());
        click(&mut m, &a, &gs, "pb host");
        click(&mut m, &a, &gs, "pb host");
        assert_eq!(open_name(&m), "joinpb_popmenu");
        assert!(m.take_join().is_none());
        run.store(false, Ordering::Relaxed);
        let _ = h.join();
    }

    /// `joinpb_popmenu`'s message is `autowrapped` (static flag
    /// 0x800000): it draws as lines inside the popup's 280-unit text
    /// rect, not one line running off its right edge (the playtest).
    #[test]
    fn cod4_pb_popup_text_wraps_inside_the_popup() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut hud = Cod4Hud::default();
        hud.load(&install.root().join("main"), "ui_mp");
        let a = hud.menu_assets().unwrap();
        let gs = Gamestate::default();
        let mut m = front_end(&hud);
        m.open_by_name("joinpb_popmenu", &gs);
        assert_eq!(open_name(&m), "joinpb_popmenu");
        let layout = m.open().unwrap().layout.as_ref().unwrap();
        let msg = layout
            .items
            .iter()
            .find(|it| it.static_flags & 0x80_0000 != 0)
            .expect("an autowrapped item");
        let scale = msg.text_scale;
        let (texts, f) = (
            texts(&m, &a),
            a.fonts
                .pick(1, scale, &ScreenPlacement::new(SIZE.0, SIZE.1)),
        );
        let full = crate::cod4_menu::localize(&a, "@MPUI_ENABLEPUNKBUSTERTOCONNECT");
        let lines: Vec<_> = texts
            .iter()
            .filter(|(t, _)| full.contains(t.as_str()) && t.len() > 1)
            .collect();
        assert!(lines.len() >= 2, "{full:?} in {texts:?}");
        // The popup's text rect: x -138..142 off the centre, on 640 wide.
        let (sx, left) = (SIZE.0 / 640.0, SIZE.0 / 2.0 - 138.0 * SIZE.0 / 640.0);
        for (t, p) in &lines {
            let w = font::measure(f, t, scale / f.unit_scale()) * sx;
            assert!(p[0] >= left - 0.5, "{t:?} at {p:?}");
            assert!(p[0] + w <= left + 280.0 * sx + 0.5, "{t:?} {w} at {p:?}");
        }
        assert!(lines.windows(2).all(|l| l[1].1[1] > l[0].1[1]));
    }

    /// The browser against a server outside the process
    /// (`COD4_BROWSER_SERVER=ip:port`, retail `cod4_lnxded` in its
    /// namespace): Local with its broadcast sent to that address's
    /// `COD4_BROWSER_BROADCAST` (a broadcast address, ports 28960..28963)
    /// or to the server itself finds it; Server Info lists its status.
    /// Prints both lists.
    #[test]
    #[ignore = "tool: set COD4_BROWSER_SERVER=ip:port"]
    fn cod4_browser_against_a_named_server() {
        let addr = std::env::var("COD4_BROWSER_SERVER")
            .ok()
            .and_then(|a| a.parse::<SocketAddrV4>().ok())
            .expect("set COD4_BROWSER_SERVER=ip:port");
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut hud = Cod4Hud::default();
        hud.load(&install.root().join("main"), "ui_mp");
        let a = hud.menu_assets().unwrap();
        let gs = Gamestate::default();
        let mut m = front_end(&hud);
        m.browser.lan_targets = match std::env::var("COD4_BROWSER_BROADCAST") {
            Ok(b) => {
                let ip: Ipv4Addr = b.parse().unwrap();
                LAN_PORTS
                    .iter()
                    .map(|&p| SocketAddrV4::new(ip, p))
                    .collect()
            }
            Err(_) => vec![addr],
        };
        m.set_dvar("ui_netSource", "0");
        m.open_join(&gs);
        assert!(pump_until(&mut m, |m| m
            .shown_servers()
            .iter()
            .any(|s| s.rec.addr == addr)
            && !m.browser.refreshing));
        let t: Vec<String> = texts(&m, &a).into_iter().map(|(s, _)| s).collect();
        eprintln!("list: {t:?}");
        let row = m
            .shown_servers()
            .iter()
            .position(|s| s.rec.addr == addr)
            .unwrap();
        eprintln!("row: {:?}", m.shown_servers()[row].rec);
        m.select_row(row);
        click(&mut m, &a, &gs, "Server Info");
        assert!(pump_until(&mut m, |m| !m.display.status.is_empty()));
        for r in m.display.status {
            eprintln!("status: {r:?}");
        }
    }

    /// The join menu with a found server drawn offscreen through the
    /// renderer's HUD pass, as the window draws it (lavapipe will do; no
    /// adapter, no test): the server row's band holds lit text and the
    /// hardware column its icon. `VCOD_C4_SHOTS=<dir>` writes the frame
    /// as `join.tga`.
    #[test]
    fn cod4_join_menu_draws_offscreen() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let fs = crate::cod4_fly::open_fs(install.root(), None, None).unwrap();
        let Some((mut r, errors)) =
            crate::renderer::Renderer::headless_sized(&fs, false, 1, (640, 480))
        else {
            return;
        };
        let Some(server) = TestServer::start("") else {
            return;
        };
        let addr = server.addr;
        let mut hud = Cod4Hud::default();
        hud.load(&install.root().join("main"), "ui_mp");
        let a = hud.menu_assets().unwrap();
        let gs = Gamestate::default();
        let mut m = front_end(&hud);
        m.browser.lan_targets = vec![addr];
        m.set_dvar("ui_netSource", "0");
        m.open_join(&gs);
        assert!(pump_until(&mut m, |m| !m.shown_servers().is_empty()
            && !m.browser.refreshing));
        drop(server);
        r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
        r.set_hud_quads(&fs, paint(&m, &a, SIZE, 0, false).0);
        let (eye, fwd, up) = (glam::Vec3::ZERO, glam::Vec3::X, glam::Vec3::Z);
        r.render(
            crate::renderer::Frame {
                view_proj: crate::camera::view_proj_from(eye, 0.0, 0.0, 0.0, 80.0, r.aspect()),
                eye,
                fwd,
                up,
                time: 0.0,
                fov_x: 80.0,
                cull: crate::renderer::CullMode::On,
                hud_lines: Vec::new(),
            },
            None,
        );
        let (w, h, bgra) = r.read_offscreen().expect("offscreen target");
        let errors = errors.lock().unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        let lit = |x0: u32, x1: u32, y0: u32, y1: u32| {
            (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let p = &bgra[((y * w + x) * 4) as usize..][..3];
                    p.iter().any(|&c| c > 96)
                })
                .count()
        };
        // The first row: y 81..97 on the 640x480 grid; the host name from
        // x 52, the hardware icon in x 27..43.
        if let Some(dir) = std::env::var_os("VCOD_C4_SHOTS") {
            let rgba: Vec<u8> = bgra
                .chunks(4)
                .flat_map(|p| [p[2], p[1], p[0], 255])
                .collect();
            let path = std::path::Path::new(&dir).join("join.tga");
            image::save_buffer(path, &rgba, w, h, image::ExtendedColorType::Rgba8).unwrap();
        }
        let text = lit(52, 250, 81, 97);
        let icon = lit(27, 43, 81, 97);
        let above = lit(52, 250, 120, 136);
        eprintln!(
            "row text {text}, icon {icon}, empty row {above}, all {}",
            lit(0, w, 0, h)
        );
        assert!(text > 40 && icon > 10 && above < text / 4);
    }
}
