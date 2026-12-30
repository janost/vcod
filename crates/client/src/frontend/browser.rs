//! The server lists behind `joinserver.menu`'s list box, one per source as
//! `ui_netSource` numbers them: Local (a `getinfo` broadcast), Internet (the
//! master's list) and Favorites (`servercache.dat`). Nothing blocks the frame
//! ([`ServerScan`]; docs/research/cod11-front-end.md, "Master query", "Local
//! servers", "Favourites").

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use vcod_common::net::master::{
    GETINFO, LAN_PORTS, Master, ServerInfo, parse_ip, parse_servers_response,
};
use vcod_common::net::server_cache::{self, Entry, Layout};
use vcod_common::net::wire::Transport;

use super::scan::{MASTER_TIMEOUT, Reply, ServerScan, read_cache, write_cache};

/// `MAX_PINGREQUESTS`: the ping slots (CoDMP.exe 0x15ca660, 16 of
/// `0x41c` bytes).
const MAX_IN_FLIGHT: usize = 16;
/// `cl_maxPing`'s default and floor (CoDMP.exe 0x41228d, 0x413a7d), ms.
pub const MAX_PING_DEFAULT: u32 = 800;
const MAX_PING_FLOOR: u32 = 100;
/// How long a Local refresh waits before the menu says that nobody answered.
const LOCAL_WAIT: Duration = Duration::from_secs(1);
/// `MAX_OTHER_SERVERS`, the Local list's cap.
const MAX_LOCAL: usize = 0x80;

/// The Internet list's cap and the overflow addresses kept past it: 1.1's 2048
/// and `0x800` (`CL_ServersResponsePacket` 0x4107b0), else 20000 and none
/// (front-end doc 8).
fn max_internet(protocol: u32) -> (usize, usize) {
    if protocol == 1 {
        (2048, 0x800)
    } else {
        (20000, 0)
    }
}

/// The master an Internet refresh asks and the one protocol it asks for:
/// the install's, never another the client could also join.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MasterQuery {
    pub master: Master,
    pub protocol: u32,
}

impl MasterQuery {
    pub fn of(t: &Transport) -> MasterQuery {
        MasterQuery {
            master: t.master(),
            protocol: t.version,
        }
    }
}

/// `ui_netSource`'s values, in the order the source owner draw cycles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Local = 0,
    Internet = 1,
    Favorites = 2,
}

impl Source {
    /// The names `UI_NETSOURCE` prints (ui_mp_x86.dll table 0x40036ad8).
    pub const NAMES: [&'static str; 3] = ["@EXE_LOCAL", "@EXE_INTERNET", "@EXE_FAVORITES"];

    /// `ui_netSource`'s value; out of range reads as Local, as
    /// `UI_NetSource_HandleKey` wraps it.
    pub fn from_cvar(v: &str) -> Source {
        match v.trim().parse::<f32>().map(|f| f as i32) {
            Ok(1) => Source::Internet,
            Ok(2) => Source::Favorites,
            _ => Source::Local,
        }
    }

    /// The next source on a click (ui_mp_x86.dll 0x40009b90).
    pub fn next(self) -> Source {
        match self {
            Source::Local => Source::Internet,
            Source::Internet => Source::Favorites,
            Source::Favorites => Source::Local,
        }
    }

    /// The previous source on a right click (0x40009b90).
    pub fn prev(self) -> Source {
        self.next().next()
    }
}

/// The filter popup's four switches and the game type filter
/// (`UI_BuildServerDisplayList`, ui_mp_x86.dll 0x4000b800). All on and no
/// game type by default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub show_full: bool,
    pub show_empty: bool,
    pub show_password: bool,
    pub show_no_password: bool,
    pub pure_only: bool,
    pub dedicated_only: bool,
    /// The value the server's must have, any below 0.
    pub modded: i32,
    pub friendly_fire: i32,
    pub killcam: i32,
    pub punkbuster: i32,
    /// UO's, whose 0 takes any server too (uo_ui_mp_x86.dll 0x4000dd9e, 0x4000ddde).
    pub jeeps: i32,
    pub tanks: i32,
    /// The `ui_joinGametype` entry's script name; `None` for "All".
    pub game_type: Option<String>,
}

impl Default for Filter {
    fn default() -> Self {
        Filter {
            show_full: true,
            show_empty: true,
            show_password: true,
            show_no_password: true,
            pure_only: false,
            dedicated_only: false,
            modded: -1,
            friendly_fire: -1,
            killcam: -1,
            punkbuster: -1,
            jeeps: -1,
            tanks: -1,
            game_type: None,
        }
    }
}

impl Filter {
    /// 1.5's part: ui_mp_x86.dll 0x4000bf4b..0x4000c0fa, UO's 0x4000dbca..0x4000de1a, CoD2's
    /// `UI_BuildServerDisplayList` (Mac 0x1520b4).
    fn passes(&self, info: &ServerInfo) -> bool {
        let uo = |want: i32| if want == 0 { -1 } else { want };
        let rules = [
            (self.modded, info.modded.into()),
            (self.friendly_fire, info.friendly_fire),
            (self.killcam, info.killcam),
            (self.punkbuster, info.punkbuster.into()),
            (uo(self.jeeps), info.jeeps),
            (uo(self.tanks), info.tanks),
        ];
        (self.show_empty || info.clients != 0)
            && (self.show_full || info.clients != info.max_clients)
            && (self.show_password || !info.password)
            && (self.show_no_password || info.password)
            && (!self.pure_only || info.pure)
            && (!self.dedicated_only || matches!(info.hardware, 1..=3))
            && rules.iter().all(|&(want, has)| want < 0 || want == has)
            // `Q_stricmp` (0x4000bac5): a `^7dm` matches no filter.
            && self
                .game_type
                .as_ref()
                .is_none_or(|g| g.eq_ignore_ascii_case(&info.gametype))
    }
}

pub struct Server {
    pub addr: SocketAddrV4,
    /// The favourite's stored name; a reply's hostname replaces it.
    pub name: String,
    pub info: Option<ServerInfo>,
    /// Round trip of the `getinfo`, once it came back.
    pub ping: Option<u32>,
    sent: Option<Instant>,
    timed_out: bool,
}

impl Server {
    pub(super) fn new(addr: SocketAddrV4) -> Server {
        Server {
            addr,
            name: String::new(),
            info: None,
            ping: None,
            sent: None,
            timed_out: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    /// Resolving the master or waiting on its list.
    Master,
    Pinging,
    Done,
    Failed,
}

/// `LAN_AddServer`'s answers (CoDMP.exe 0x417640), in the order it checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddFavorite {
    Added,
    Full,
    BadAddress,
    InList,
}

pub struct Browser {
    /// A fresh socket each refresh, closed when the refresh ends.
    scan: ServerScan,
    /// The install's master and protocol; `None` asks no master.
    pub master_query: Option<MasterQuery>,
    started: Option<Instant>,
    pub source: Source,
    /// Indexed by [`Source`].
    pub(super) lists: [Vec<Server>; 3],
    pub status: Status,
    /// `ServerSort`'s column (`uiInfo.serverStatus.sortKey`); `None` is the
    /// UI init's, [`Browser::sort_key`].
    pub sort: Option<usize>,
    /// `sortDir`: `ServerSort` on the sorted column flips it.
    pub sort_dir: bool,
    /// What each list column shows, set off the loaded `joinserver.menu`.
    pub columns: &'static [Column],
    /// CoD2: the arenas' `longname`s by lower-case map name, else empty.
    pub map_names: HashMap<String, String>,
    pub filter: Filter,
    /// Where a Local refresh sends its broadcasts; tests empty it.
    pub(super) lan_targets: Vec<SocketAddrV4>,
    /// `None` keeps favourites in memory only, as does a file that is not a
    /// cache of that layout.
    cache: Option<(PathBuf, Layout)>,
    /// Why the file found in the cache's place stays as it is.
    bad_cache: Option<String>,
    /// The player knows that favourites are not saved, once a run.
    save_told: bool,
    /// What to tell the player ([`Browser::take_failure`]).
    failure: Option<String>,
    /// The cached favourites as read, so a save writes their bytes back.
    cached: HashMap<SocketAddrV4, Entry>,
    /// Favourites vcod cannot address (IPX, loopback), written back as read.
    foreign: Vec<Entry>,
    /// 1.1's master addresses past the 2048 entries: they replace ones that
    /// timed out, from the end (`CL_UpdateVisiblePings` 0x4140a7).
    overflow: Vec<SocketAddrV4>,
    /// Whether the Internet list is the one the master sent for this refresh:
    /// its end alone may drop servers from the cache.
    whole: bool,
    /// A Local refresh has waited [`LOCAL_WAIT`] and nobody answered.
    pub nobody: bool,
    /// Refreshes started since the UI last dated them: the source and the
    /// local time, for `ui_lastServerRefresh_<source>`.
    pub(super) stamps: Vec<(Source, jiff::civil::DateTime)>,
    /// `cl_maxPing`, ms: how long a ping waits for its reply.
    pub max_ping: u32,
}

impl Default for Browser {
    fn default() -> Self {
        Browser {
            scan: ServerScan::new("browser"),
            master_query: Some(MasterQuery::of(
                &vcod_common::net::protocol::PROTOCOL_V1.transport,
            )),
            started: None,
            source: Source::Local,
            lists: Default::default(),
            status: Status::Idle,
            sort: None,
            sort_dir: false,
            columns: &COLUMNS_V1,
            map_names: Default::default(),
            filter: Filter::default(),
            lan_targets: LAN_PORTS
                .iter()
                .map(|&p| SocketAddrV4::new(Ipv4Addr::BROADCAST, p))
                .collect(),
            cache: None,
            bad_cache: None,
            save_told: false,
            failure: None,
            cached: Default::default(),
            foreign: Vec::new(),
            overflow: Vec::new(),
            whole: false,
            nobody: false,
            stamps: Vec::new(),
            max_ping: MAX_PING_DEFAULT,
        }
    }
}

impl Browser {
    /// Reads the favourites and the saved Internet list, as
    /// `LAN_LoadCachedServers` does at UI start. A file that is no cache of
    /// `layout`, or cannot be read, is never written.
    pub fn with_cache(cache: PathBuf, layout: Layout) -> Browser {
        let mut b = Browser::default();
        let file = match read_cache(&cache, layout) {
            Ok(file) => file,
            Err(why) => {
                log::warn!("browser: {why}");
                b.bad_cache = Some(why);
                return b;
            }
        };
        let read = |f: fn(Layout, &[u8]) -> Option<Vec<Entry>>| {
            let entries = file.as_deref().and_then(|bytes| f(layout, bytes));
            entries.unwrap_or_default()
        };
        // The list shows each with its saved row while its ping is above 0
        // (`UI_BuildServerDisplayList`), until a refresh pings it again.
        for e in read(server_cache::read_internet) {
            let Some(addr) = e.addr() else { continue };
            let saved = e.info().filter(|(_, ping)| *ping > 0);
            b.lists[Source::Internet as usize].push(Server {
                name: e.hostname(),
                info: saved.as_ref().map(|(info, _)| info.clone()),
                ping: saved.map(|(_, ping)| ping as u32),
                ..Server::new(addr)
            });
        }
        if let Some(bytes) = &file {
            b.overflow = server_cache::read_overflow(layout, bytes);
        }
        for e in read(server_cache::read_favorites) {
            match e.addr() {
                Some(addr) => {
                    b.lists[Source::Favorites as usize].push(Server {
                        name: e.hostname(),
                        ..Server::new(addr)
                    });
                    b.cached.insert(addr, e);
                }
                None => b.foreign.push(e),
            }
        }
        b.cache = Some((cache, layout));
        b
    }

    /// How many favourites the cache can hold and still load.
    fn max_favorites(&self) -> usize {
        self.cache
            .as_ref()
            .map_or(server_cache::MAX_FAVORITES, |(_, l)| l.max_favorites())
    }

    fn list(&self) -> &Vec<Server> {
        &self.lists[self.source as usize]
    }

    fn list_mut(&mut self) -> &mut Vec<Server> {
        &mut self.lists[self.source as usize]
    }

    /// A master's addresses not listed yet, up to [`max_internet`]: the
    /// list first, then 1.1's overflow.
    fn add_master_servers(&mut self, addrs: impl IntoIterator<Item = SocketAddrV4>) {
        let (cap, spill) = max_internet(self.master_query.map_or(1, |q| q.protocol));
        let mut listed: HashSet<SocketAddrV4> = (self.list().iter().map(|s| s.addr))
            .chain(self.overflow.iter().copied())
            .collect();
        for addr in addrs {
            if !listed.insert(addr) {
                continue;
            }
            if self.list().len() < cap {
                self.list_mut().push(Server::new(addr));
            } else if self.overflow.len() < spill {
                self.overflow.push(addr);
            } else {
                break;
            }
        }
    }

    /// Stops the refresh running for the old source and starts one for Local
    /// and Favorites, as `UI_NetSource_HandleKey` does.
    pub fn set_source(&mut self, source: Source) {
        if source == self.source {
            return;
        }
        self.stop();
        self.source = source;
        self.status = Status::Idle;
        if source != Source::Internet {
            self.refresh();
        }
    }

    /// `RefreshServers`: the old Internet list stays until the new one comes.
    pub fn refresh(&mut self) {
        self.stamp();
        self.failure = None;
        (self.whole, self.nobody) = (false, false);
        if !self.scan.reopen() {
            self.status = Status::Failed;
            self.failure = Some(super::scan::NO_SOCKET.into());
            return;
        }
        let now = Instant::now();
        self.scan.forget_master();
        self.started = Some(now);
        match (self.source, self.master_query) {
            (Source::Internet, None) => {
                log::info!("browser: no master query for this game; use Local or a favourite");
                self.list_mut().clear();
                self.status = Status::Failed;
                self.scan.close();
            }
            (Source::Internet, Some(q)) => {
                self.scan.ask_master(q.master.host, q.master.port);
                self.status = Status::Master;
            }
            (Source::Local, _) => {
                self.list_mut().clear();
                self.scan.broadcast(&self.lan_targets, log::Level::Warn);
                self.status = Status::Pinging;
            }
            (Source::Favorites, _) => {
                self.reset_pings();
                self.status = Status::Pinging;
            }
        }
    }

    /// `UI_StartServerRefresh` (ui_mp_x86.dll 0x4000ea90) dates the source
    /// before it asks anyone, on a full and a quick refresh alike.
    fn stamp(&mut self) {
        self.stamps
            .push((self.source, jiff::ZonedDateTime::now().datetime()));
    }

    fn reset_pings(&mut self) {
        for s in self.list_mut() {
            (s.info, s.ping, s.sent, s.timed_out) = (None, None, None, false);
        }
    }

    /// `CL_UpdateVisiblePings`' fill pass on Internet (0x414096..0x4140c6): each
    /// entry that timed out takes the last overflow address, to be pinged on a
    /// later pass.
    fn refill_timed_out(&mut self) {
        if self.source != Source::Internet {
            return;
        }
        for s in self.lists[Source::Internet as usize].iter_mut() {
            if !s.timed_out {
                continue;
            }
            let Some(addr) = self.overflow.pop() else {
                break;
            };
            *s = Server::new(addr);
        }
    }

    /// `RefreshFilter` (the Quick Refresh button): pings the servers already
    /// listed again without asking the master.
    pub fn requery(&mut self) {
        if self.list().is_empty() {
            return self.refresh();
        }
        self.stamp();
        self.whole = false;
        if !self.scan.reopen() {
            self.failure = Some(super::scan::NO_SOCKET.into());
            return;
        }
        self.reset_pings();
        self.scan.stop_master();
        self.started = Some(Instant::now());
        self.status = Status::Pinging;
    }

    /// `stopRefresh` / `closeJoin`: stops pinging, keeps what came back.
    pub fn stop(&mut self) {
        self.scan.close();
        self.scan.stop_master();
        match self.status {
            Status::Master => self.status = Status::Idle,
            Status::Pinging => {
                self.whole = false;
                self.finish();
            }
            Status::Idle | Status::Done | Status::Failed => {}
        }
    }

    /// `UI_StopServerRefresh` (ui_mp_x86.dll 0x4000e9b0): the counts go
    /// to the console, not the browser.
    fn finish(&mut self) {
        let rows = self.rows();
        let listed = rows.len();
        let players: u64 = rows
            .iter()
            .filter_map(|s| s.info.as_ref())
            .map(|i| u64::from(i.clients))
            .sum();
        let hidden = self.list().len().saturating_sub(listed);
        crate::console::log::print(&format!(
            "{listed} servers listed in browser with {players} players."
        ));
        if hidden > 0 {
            crate::console::log::print(&format!(
                "{hidden} servers not listed (filtered out by game browser settings)"
            ));
        }
        self.status = Status::Done;
        self.scan.close();
        match self.source {
            Source::Favorites => self.save(),
            Source::Internet => self.save_internet(),
            Source::Local => {}
        }
    }

    /// What went wrong since the last call, for `App::tell_player`.
    pub fn take_failure(&mut self) -> Option<String> {
        self.failure.take()
    }

    /// The favourites did not reach the disk: told once a run.
    fn save_failed(&mut self, why: &str) {
        if !std::mem::replace(&mut self.save_told, true) {
            self.failure = Some(super::scan::unsaved_favourites(why));
        }
    }

    /// Reads replies and sends the next pings; once a frame.
    pub fn poll(&mut self, now: Instant) {
        if !self.scan.poll_master(self.master_query.map(|q| q.protocol)) {
            self.status = Status::Failed;
            self.failure = Some(super::scan::NO_MASTER.into());
            self.scan.close();
        }
        if !self.scan.is_open() {
            return;
        }
        for reply in self.scan.recv() {
            match reply {
                Reply::Servers(body) => {
                    if self.status == Status::Master {
                        self.list_mut().clear();
                        self.overflow.clear();
                        self.whole = true;
                    }
                    self.add_master_servers(parse_servers_response(&body));
                    self.status = Status::Pinging;
                }
                Reply::Info(from4, text) => {
                    let info = ServerInfo::parse(&text);
                    // The master lists by what a server told it; one that
                    // answers with another protocol is dropped.
                    if self.source == Source::Internet
                        && let Some(q) = self.master_query
                        && info.protocol != 0
                        && info.protocol != q.protocol
                    {
                        self.list_mut().retain(|s| s.addr != from4);
                        continue;
                    }
                    let local = self.source == Source::Local;
                    let list = self.list_mut();
                    // On Local `CL_ServerInfoPacket` adds a broadcast's answer
                    // unanswered, to be pinged as any other (front-end doc 7).
                    let pinged = list
                        .iter()
                        .any(|s| s.addr == from4 && s.sent.is_some() && s.info.is_none());
                    if local && !pinged {
                        if !list.iter().any(|s| s.addr == from4) && list.len() < MAX_LOCAL {
                            list.push(Server::new(from4));
                        }
                        continue;
                    }
                    // The round trip plus one, as `CL_ServerInfoPacket`
                    // stores it (0x412d4a).
                    if let Some(s) = list.iter_mut().find(|s| s.addr == from4)
                        && let Some(sent) = s.sent
                        && s.info.is_none()
                        && !s.timed_out
                    {
                        s.name.clone_from(&info.hostname);
                        s.info = Some(info);
                        s.ping = Some((now - sent).as_millis() as u32 + 1);
                    }
                }
                Reply::Status(..) => {}
            }
        }
        let since = self.started.map_or(Duration::ZERO, |t| now - t);
        if self.status == Status::Master && since > MASTER_TIMEOUT {
            self.failure = Some(super::scan::NO_MASTER.into());
            self.status = Status::Failed;
            self.scan.close();
            return;
        }
        if self.status != Status::Pinging {
            return;
        }
        // `CL_UpdateVisiblePings` (0x413de0): past `cl_maxPing` a server stays
        // hidden (0x413a8d). Local waits while its list is empty (0x4000ea00).
        let waiting = |s: &Server| s.sent.is_some() && s.info.is_none() && !s.timed_out;
        let busy = self.list().iter().filter(|s| waiting(s)).count();
        let free = MAX_IN_FLIGHT.saturating_sub(busy);
        let src = self.source as usize;
        let sent = (self.lists[src].iter_mut())
            .filter(|s| s.sent.is_none())
            .take(free)
            .map(|s| {
                self.scan.send(GETINFO, s.addr);
                s.sent = Some(now);
            })
            .count();
        if free > 0 {
            self.refill_timed_out();
        }
        let acted = busy + sent > 0;
        let max_ping = Duration::from_millis(self.max_ping.max(MAX_PING_FLOOR).into());
        for s in self.list_mut().iter_mut().filter(|s| waiting(s)) {
            if now - s.sent.unwrap() >= max_ping {
                s.timed_out = true;
            }
        }
        let wait = self.source == Source::Local && self.list().is_empty();
        self.nobody = wait && since >= LOCAL_WAIT;
        if !acted && !wait {
            self.finish();
        }
    }

    /// The servers the filter keeps, in the list's order.
    fn filtered(&self) -> impl Iterator<Item = &Server> {
        let all = self.source == Source::Favorites;
        let blank = ServerInfo::default();
        self.list().iter().filter(move |s| {
            (all || s.info.is_some()) && self.filter.passes(s.info.as_ref().unwrap_or(&blank))
        })
    }

    /// Tests: `addr` listed under `source`, not answered yet.
    #[cfg(test)]
    pub fn list_server(&mut self, source: Source, addr: SocketAddrV4) {
        self.lists[source as usize].push(Server::new(addr));
    }

    /// Tests: the addresses listed under `source`.
    #[cfg(test)]
    pub fn listed(&self, source: Source) -> Vec<SocketAddrV4> {
        self.lists[source as usize].iter().map(|s| s.addr).collect()
    }

    /// `rows().len()`, without the sort.
    pub fn row_count(&self) -> usize {
        self.filtered().count()
    }

    pub fn row(&self, addr: SocketAddrV4) -> Option<&Server> {
        self.filtered().find(|s| s.addr == addr)
    }

    /// The sort key in force: the last `ServerSort`'s, else the UI's first: 1
    /// (the name) on 1.1 (0x4000d667), 8 (the ping) on 1.5 (0x4000de41) and UO
    /// (0x4000fd45), 10 (the ping) on CoD2 (CoD2MP_s.exe 0x5381f6).
    pub fn sort_key(&self) -> Option<usize> {
        self.sort.or(match self.columns.len() {
            6 => Some(1),
            9 => Some(8),
            11 => Some(10),
            _ => None,
        })
    }

    /// `ServerSort <column>`: the sorted column again flips `sortDir`
    /// (ui_mp_x86.dll 1.1 0x4000aed6, 1.5 0x4000b295, UO 0x4000cc9e).
    pub fn server_sort(&mut self, column: usize) {
        if self.sort_key() == Some(column) {
            self.sort_dir = !self.sort_dir;
        }
        self.sort = Some(column);
    }

    /// The servers the list shows, sorted by `LAN_CompareServers`: those that
    /// answered, and every favourite. A tie keeps the list's order; retail's
    /// sorts (1.5 0x4000bc10) place it by their probes.
    pub fn rows(&self) -> Vec<&Server> {
        let mut rows: Vec<&Server> = self.filtered().collect();
        let Some(key) = self.sort_key() else {
            return rows;
        };
        let blank = ServerInfo::default();
        let dir = self.sort_dir;
        let of = |s| Compared::of(s, &blank, self);
        match self.columns.len() {
            6 => rows.sort_by(|a, b| compare_v1(key, dir, &of(a), &of(b))),
            _ => {
                if let Some(&col) = self.columns.get(key) {
                    rows.sort_by(|a, b| compare_v5(col, dir, &of(a), &of(b)));
                }
            }
        }
        rows
    }

    /// CoD2's `UI_GetMapDisplayName` (CoD2MP_s.exe 0x532cd0): the arena's
    /// `longname`, or `map` itself.
    pub fn map_name<'a>(&'a self, map: &'a str) -> &'a str {
        self.map_names
            .get(&map.to_ascii_lowercase())
            .map_or(map, String::as_str)
    }

    /// The source's list length (`LAN_GetServerCount`) and how many
    /// answered.
    pub fn counts(&self) -> (usize, usize) {
        let answered = self.list().iter().filter(|s| s.info.is_some()).count();
        (self.list().len(), answered)
    }

    /// `LAN_AddServer(AS_FAVORITES, name, address)`: tests the cap, the
    /// address, then a duplicate.
    pub fn add_favorite(&mut self, name: &str, address: &str) -> AddFavorite {
        let max = self.max_favorites();
        let favs = &mut self.lists[Source::Favorites as usize];
        if favs.len() + self.foreign.len() >= max {
            return AddFavorite::Full;
        }
        let Some(addr) = parse_ip(address) else {
            return AddFavorite::BadAddress;
        };
        if favs.iter().any(|s| s.addr == addr) {
            return AddFavorite::InList;
        }
        favs.push(Server {
            name: name.chars().take(31).collect(),
            ..Server::new(addr)
        });
        self.cached.remove(&addr);
        self.save();
        AddFavorite::Added
    }

    /// `LAN_RemoveServer(AS_FAVORITES, address)`.
    pub fn remove_favorite(&mut self, addr: SocketAddrV4) {
        let favs = &mut self.lists[Source::Favorites as usize];
        let before = favs.len();
        favs.retain(|s| s.addr != addr);
        if favs.len() != before {
            self.save();
        }
    }

    /// The Internet list into the server cache with rows and pings, 0 for a
    /// server that timed out, -1 for one never answered. A list that is empty
    /// or not [`Browser::whole`] drops no row of the file.
    fn save_internet(&self) {
        let Some((_, layout)) = &self.cache else {
            return;
        };
        let list = &self.lists[Source::Internet as usize];
        let merge = !self.whole || list.is_empty();
        let entry = |s: &Server| {
            let mut e = Entry::new(*layout, s.addr, &s.name);
            let blank = ServerInfo {
                hostname: s.name.clone(),
                ..ServerInfo::default()
            };
            let ping = match s.ping {
                Some(p) => p as i32,
                None if s.timed_out => 0,
                None => -1,
            };
            e.set_info(s.info.as_ref().unwrap_or(&blank), ping);
            e
        };
        let new = |old: Option<&[u8]>| {
            let (mut kept, mut spill) = (Vec::new(), Vec::new());
            if merge && let Some(old) = old {
                kept = server_cache::read_internet(*layout, old).unwrap_or_default();
                spill = server_cache::read_overflow(*layout, old);
            }
            let answered = |s: &&Server| s.ping.is_some() || s.timed_out;
            let rows = list.iter().filter(answered).map(entry);
            let waiting = list.iter().filter(|s| !answered(s)).map(entry);
            let mut seen = HashSet::new();
            let entries: Vec<Entry> = (rows.chain(kept).chain(waiting))
                .filter(|e| e.addr().is_none_or(|a| seen.insert(a)))
                .collect();
            let overflow: Vec<SocketAddrV4> = (self.overflow.iter().copied().chain(spill))
                .filter(|a| seen.insert(*a))
                .collect();
            server_cache::write_internet(*layout, old, &entries, &overflow)
        };
        // The next refresh brings the list again: nothing of the player's.
        if let Err(e) = self.write(new) {
            log::debug!("browser: the Internet list is not saved: {e}");
        }
    }

    /// A file that changed into something not a cache, or cannot be read, is
    /// left alone; the new one goes in whole or not at all.
    fn save(&mut self) {
        let Some((_, layout)) = &self.cache else {
            if let Some(why) = self.bad_cache.clone() {
                self.save_failed(&why);
            }
            return;
        };
        let mut entries: Vec<Entry> = self.lists[Source::Favorites as usize]
            .iter()
            .map(|s| {
                let mut e = match self.cached.get(&s.addr) {
                    Some(e) => e.clone(),
                    None => Entry::new(*layout, s.addr, &s.name),
                };
                if let Some(info) = &s.info {
                    e.set_info(info, s.ping.map_or(-1, |p| p as i32));
                }
                e
            })
            .collect();
        entries.extend(self.foreign.iter().cloned());
        let new = |old: Option<&[u8]>| server_cache::write_favorites(*layout, old, &entries);
        if let Err(e) = self.write(new) {
            self.save_failed(&e);
        }
    }

    /// [`write_cache`], when there is a cache.
    fn write(&self, update: impl FnOnce(Option<&[u8]>) -> Option<Vec<u8>>) -> Result<(), String> {
        match &self.cache {
            Some((path, _)) => write_cache(path, update),
            None => Ok(()),
        }
    }
}

/// A list entry as `LAN_CompareServers` reads it, its strings cut to 32 bytes
/// (cod15-protocol-diff.md 11, cod11-front-end.md 8).
struct Compared<'a> {
    password: bool,
    hardware: u8,
    hostname: &'a [u8],
    mapname: &'a [u8],
    gametype: &'a [u8],
    clients: u32,
    punkbuster: bool,
    modded: bool,
    voice: bool,
    pure: bool,
    /// -1 unpinged, as `LAN_ResetPings` leaves it.
    ping: i32,
}

impl<'a> Compared<'a> {
    fn of(s: &'a Server, blank: &'a ServerInfo, b: &'a Browser) -> Compared<'a> {
        let i = s.info.as_ref().unwrap_or(blank);
        let field = |t: &'a str| &t[..t.floor_char_boundary(31)];
        Compared {
            password: i.password,
            hardware: i.hardware as u8,
            hostname: field(&i.hostname).as_bytes(),
            mapname: b.map_name(field(&i.mapname)).as_bytes(),
            gametype: field(&i.gametype).as_bytes(),
            clients: i.clients,
            punkbuster: i.punkbuster,
            modded: i.modded,
            voice: i.voice,
            pure: i.pure,
            ping: s.ping.map_or(-1, |p| p as i32),
        }
    }
}

/// `Q_stricmp`: a-z folded to upper over signed chars, -1 or 1 at the
/// first difference (CoDMP.exe 1.1 0x44aa90, 1.5 0x44d980).
fn q_stricmp(a: &[u8], b: &[u8]) -> i32 {
    let at = |s: &[u8], i: usize| s.get(i).map_or(0, |&c| i32::from(c as i8));
    let fold = |c: i32| {
        if (0x61..=0x7a).contains(&c) {
            c - 0x20
        } else {
            c
        }
    };
    for i in 0.. {
        let (c1, c2) = (at(a, i), at(b, i));
        if c1 != c2 && fold(c1) != fold(c2) {
            return if fold(c1) < fold(c2) { -1 } else { 1 };
        }
        if c1 == 0 {
            break;
        }
    }
    0
}

/// `r` under `sortDir`, as an ordering.
fn directed(r: i32, dir: bool) -> std::cmp::Ordering {
    if dir { 0.cmp(&r) } else { r.cmp(&0) }
}

/// 1.1's `LAN_CompareServers` (CoDMP.exe 0x417d40): keys 0..5 are the six
/// columns, a password after none; a tie is a tie.
fn compare_v1(key: usize, dir: bool, a: &Compared, b: &Compared) -> std::cmp::Ordering {
    let ord = |o: std::cmp::Ordering| o as i32;
    let r = match key {
        0 => ord(a.password.cmp(&b.password)),
        1 => q_stricmp(a.hostname, b.hostname),
        2 => q_stricmp(a.mapname, b.mapname),
        3 => ord(a.clients.cmp(&b.clients)),
        4 => q_stricmp(a.gametype, b.gametype),
        5 => ord(a.ping.cmp(&b.ping)),
        _ => 0,
    };
    directed(r, dir)
}

/// 1.5's and UO's `LAN_CompareServers` (CoDMP.exe 1.5 0x419c00, UO 0x41b110)
/// and CoD2's (CoD2MP_s.exe 0x4154e0): a tie goes on to ping, game type and
/// name, ascending whatever `sortDir`.
fn compare_v5(col: Column, dir: bool, a: &Compared, b: &Compared) -> std::cmp::Ordering {
    let byte = |x: bool, y: bool| i32::from(x) - i32::from(y);
    let first = match col {
        Column::Password => byte(a.password, b.password),
        Column::Hardware | Column::Hardware2 => match i32::from(a.hardware) - i32::from(b.hardware)
        {
            0 => 0,
            // an unknown `hw` after every known one (0x419c4d)
            r if r < 0 && a.hardware == 0 => return directed(1, dir),
            r if r > 0 && b.hardware == 0 => return directed(-1, dir),
            r => return directed(r, dir),
        },
        Column::Name => hostname_v5(a, b),
        Column::Map => q_stricmp(a.mapname, b.mapname),
        Column::Players => i32::from(a.clients as u8) - i32::from(b.clients as u8),
        Column::GameType => q_stricmp(a.gametype, b.gametype),
        Column::PunkBuster | Column::PunkBusterText => byte(a.punkbuster, b.punkbuster),
        Column::Mod => byte(a.modded, b.modded),
        Column::Ping => return directed(ping_chain_v5(a, b), dir),
        Column::Voice => byte(a.voice, b.voice),
        Column::Pure => byte(a.pure, b.pure),
    };
    match first {
        0 => directed(ping_chain_v5(a, b), false),
        r => directed(r, dir),
    }
}

/// 1.5's tie chain (0x419ce0): the short ping, then game type, then name.
fn ping_chain_v5(a: &Compared, b: &Compared) -> i32 {
    let ping = |c: &Compared| i32::from(c.ping as i16);
    match ping(a) - ping(b) {
        0 => match q_stricmp(a.gametype, b.gametype) {
            0 => hostname_v5(a, b),
            r => r,
        },
        r => r,
    }
}

/// 1.5's name compare (0x419b80): the names' alphanumerics alone, then the
/// whole names on a tie.
fn hostname_v5(a: &Compared, b: &Compared) -> i32 {
    let alnum = |s: &[u8]| -> Vec<u8> {
        s.iter()
            .copied()
            .filter(u8::is_ascii_alphanumeric)
            .collect()
    };
    match q_stricmp(&alnum(a.hostname), &alnum(b.hostname)) {
        0 => q_stricmp(a.hostname, b.hostname),
        r => r,
    }
}

/// What a server list column shows. `ServerSort` numbers the columns the
/// same way (research doc "Server list columns").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Password,
    /// 1.5: the `hw` icon.
    Hardware,
    Name,
    Map,
    Players,
    GameType,
    /// 1.5: the PunkBuster logo on a `pb` server.
    PunkBuster,
    /// 1.5: `X` on a `mod` server.
    Mod,
    Ping,
    /// CoD2: the `hw` icon out of CoD2's own materials.
    Hardware2,
    /// CoD2: `X` on a `voice` server.
    Voice,
    /// CoD2: `X` on a `pure` server.
    Pure,
    /// CoD2: `X` on a `pb` server, no logo.
    PunkBusterText,
}

/// 1.1's `joinserver.menu`, six columns (ui_mp_x86.dll 0x4000c8ad).
pub const COLUMNS_V1: [Column; 6] = [
    Column::Password,
    Column::Name,
    Column::Map,
    Column::Players,
    Column::GameType,
    Column::Ping,
];

/// 1.5's, nine (`paka.pk3`; ui_mp_x86.dll 1.5 `UI_FeederItemText` 0x4000ce00,
/// jump table 0x4000d22c).
pub const COLUMNS_V5: [Column; 9] = [
    Column::Password,
    Column::Hardware,
    Column::Name,
    Column::Map,
    Column::Players,
    Column::GameType,
    Column::PunkBuster,
    Column::Mod,
    Column::Ping,
];

/// CoD2 1.3's, eleven (`UI_FeederItemText`, Mac 0x152e8a: the `hw` icon,
/// then `X` for `voice`, `pure`, `mod` and `pb`).
pub const COLUMNS_V118: [Column; 11] = [
    Column::Password,
    Column::Hardware2,
    Column::Name,
    Column::Map,
    Column::Players,
    Column::GameType,
    Column::Voice,
    Column::Pure,
    Column::Mod,
    Column::PunkBusterText,
    Column::Ping,
];

/// The layout a list box of `count` columns is: CoD2's eleven, 1.5's nine,
/// else 1.1's.
pub fn columns_for(count: usize) -> &'static [Column] {
    match count {
        11 => &COLUMNS_V118,
        9 => &COLUMNS_V5,
        _ => &COLUMNS_V1,
    }
}

/// `hw` 0..5 to the icon the 1.5 UI registers for it (0x4000ddce on).
const HARDWARE_ICONS: [&str; 6] = [
    "ui_mp/assets/server_hardware_unknown",
    "ui_mp/assets/server_hardware_linux_dedicated",
    "ui_mp/assets/server_hardware_win_dedicated",
    "ui_mp/assets/server_hardware_mac_dedicated",
    "ui_mp/assets/server_hardware_win_listen",
    "ui_mp/assets/server_hardware_mac_listen",
];

/// `hw` 0..6 to the material CoD2's `UI_Init` registers for it (Mac 0x1506ba;
/// 4 registers nothing).
const HARDWARE_ICONS_V118: [&str; 7] = [
    "server_hardware_unknown",
    "server_hardware_linux_dedicated",
    "server_hardware_win_dedicated",
    "server_hardware_mac_dedicated",
    "",
    "server_hardware_win_listen",
    "server_hardware_mac_listen",
];

/// One list cell: an icon, or text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    Text(String),
    Image(&'static str),
}

/// A list column's cell, as the UI module's server feeder builds it. A
/// favourite that has not answered reads as zeros with its address.
pub fn column_cell(s: &Server, col: Column) -> Cell {
    let blank = ServerInfo::default();
    let info = s.info.as_ref().unwrap_or(&blank);
    let ping = s.ping.unwrap_or(0);
    let text = |t: &str| Cell::Text(t.to_string());
    match col {
        Column::Password if info.password => text("X"),
        Column::Hardware => match usize::try_from(info.hardware) {
            Ok(i) if i < HARDWARE_ICONS.len() => Cell::Image(HARDWARE_ICONS[i]),
            _ => text(""),
        },
        Column::Name if ping > 0 => text(&info.hostname),
        Column::Name => Cell::Text(s.addr.to_string()),
        Column::Map => text(&info.mapname),
        Column::Players => Cell::Text(format!("{} ({})", info.clients, info.max_clients)),
        Column::GameType if info.gametype.is_empty() => text("?"),
        Column::GameType => text(&info.gametype),
        Column::PunkBuster if info.punkbuster => Cell::Image("ui_mp/assets/punkbusterlogo"),
        Column::Mod if info.modded => text("X"),
        Column::Ping if ping > 0 => Cell::Text(ping.to_string()),
        Column::Ping => text("..."),
        Column::Hardware2 => match usize::try_from(info.hardware) {
            Ok(i) if i < HARDWARE_ICONS_V118.len() && !HARDWARE_ICONS_V118[i].is_empty() => {
                Cell::Image(HARDWARE_ICONS_V118[i])
            }
            _ => text(""),
        },
        Column::Voice if info.voice => text("X"),
        Column::Pure if info.pure => text("X"),
        Column::PunkBusterText if info.punkbuster => text("X"),
        Column::Password
        | Column::PunkBuster
        | Column::Mod
        | Column::Voice
        | Column::Pure
        | Column::PunkBusterText => text(""),
    }
}

/// [`column_cell`] of 1.1's column `col` as text.
#[cfg(test)]
pub fn column_text(s: &Server, col: usize) -> String {
    match COLUMNS_V1.get(col).map(|&c| column_cell(s, c)) {
        Some(Cell::Text(t)) => t,
        _ => String::new(),
    }
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "the test is the server")]
mod tests {
    use super::*;
    use std::net::{SocketAddr, UdpSocket};
    use vcod_common::net::connectionless::build_oob;

    /// A scan with its socket open, as a refresh leaves it.
    fn opened() -> ServerScan {
        let mut scan = ServerScan::new("browser");
        assert!(scan.reopen());
        scan
    }

    fn server(name: &str, clients: u32, ping: u32) -> Server {
        Server {
            info: Some(ServerInfo {
                hostname: name.into(),
                mapname: "mp_harbor".into(),
                gametype: "^7dm".into(),
                clients,
                max_clients: 20,
                protocol: 1,
                password: true,
                ..Default::default()
            }),
            ping: Some(ping),
            ..Server::new("203.0.113.4:28960".parse().unwrap())
        }
    }

    fn names(b: &Browser) -> Vec<String> {
        b.rows()
            .iter()
            .map(|s| s.info.as_ref().unwrap().hostname.clone())
            .collect()
    }

    #[test]
    fn columns_follow_the_feeder() {
        let s = server("^1Red", 3, 42);
        let cols: Vec<String> = (0..6).map(|c| column_text(&s, c)).collect();
        assert_eq!(cols, ["X", "^1Red", "mp_harbor", "3 (20)", "^7dm", "42"]);
    }

    #[test]
    fn the_player_total_of_huge_counts_does_not_overflow() {
        let mut b = Browser::default();
        b.lists[0] = vec![server("a", u32::MAX, 10), server("b", u32::MAX, 10)];
        b.finish();
        assert_eq!(b.status, Status::Done);
    }

    /// `Q_stricmp` folds to upper, so `[` and `^` come after the letters.
    #[test]
    fn the_11_list_sorts_as_lan_compare_servers_does() {
        let mut b = Browser::default();
        b.lists[0] = ["_x", "^1zed", "Beta", "[clan]a", "alpha"]
            .iter()
            .zip([5, 1, 9, 4, 2])
            .map(|(n, c)| server(n, c, 50))
            .collect();
        assert_eq!(names(&b), ["alpha", "Beta", "[clan]a", "^1zed", "_x"]);
        b.server_sort(1);
        assert_eq!(names(&b), ["_x", "^1zed", "[clan]a", "Beta", "alpha"]);
        // `sortDir` stays as it was on another column.
        b.server_sort(3);
        assert_eq!(names(&b), ["Beta", "_x", "[clan]a", "alpha", "^1zed"]);
        b.server_sort(3);
        assert_eq!(names(&b), ["^1zed", "alpha", "[clan]a", "_x", "Beta"]);
    }

    /// Key 8's own tie-breaks follow `sortDir`.
    #[test]
    fn the_15_list_breaks_ties_on_ping_game_type_and_name() {
        let mut b = Browser {
            columns: &COLUMNS_V5,
            ..Browser::default()
        };
        b.lists[0] = vec![
            server("b", 1, 40),
            server("^1zed", 1, 20),
            server("[a]", 1, 20),
            server("c", 1, 30),
        ];
        // "1zed" before "a"
        assert_eq!(names(&b), ["^1zed", "[a]", "c", "b"]);
        b.server_sort(8);
        assert_eq!(names(&b), ["b", "c", "[a]", "^1zed"]);
        b.server_sort(0);
        assert!(b.sort_dir);
        assert_eq!(names(&b), ["^1zed", "[a]", "c", "b"]);
    }

    /// 1.5's compare; a map sorts by its arena's name.
    #[test]
    fn the_cod2_list_sorts_by_its_columns_both_ways() {
        let mut b = Browser {
            columns: &COLUMNS_V118,
            ..Browser::default()
        };
        let mut open = server("open", 2, 90);
        let info = open.info.as_mut().unwrap();
        (info.password, info.mapname, info.voice) = (false, "mp_z".into(), true);
        info.gametype = "^7DM".into();
        b.lists[0] = vec![open, server("b", 5, 40), server("a", 1, 60)];
        b.map_names.insert("mp_z".into(), "Aachen".into());
        b.map_names.insert("mp_harbor".into(), "Harbor".into());
        assert_eq!(names(&b), ["b", "a", "open"]);
        b.server_sort(10);
        assert_eq!(names(&b), ["open", "a", "b"]);
        b.server_sort(10);
        for (column, order) in [
            (0, ["open", "b", "a"]),
            (3, ["open", "b", "a"]),
            (4, ["a", "open", "b"]),
            (5, ["b", "a", "open"]),
            (6, ["b", "a", "open"]),
        ] {
            b.server_sort(column);
            assert_eq!(names(&b), order, "column {column}");
        }
    }

    #[test]
    fn the_filter_drops_empty_full_and_locked_servers() {
        let mut b = Browser::default();
        let mut open = server("open", 3, 10);
        open.info.as_mut().unwrap().password = false;
        b.lists[0] = vec![server("empty", 0, 10), server("full", 20, 10), open];
        assert_eq!(names(&b).len(), 3);
        b.filter.show_empty = false;
        b.filter.show_full = false;
        assert_eq!(names(&b), ["open"]);
        b.filter = Filter {
            show_no_password: false,
            ..Filter::default()
        };
        assert_eq!(names(&b), ["empty", "full"]);
    }

    /// Each row 1.5, UO and CoD2 add keeps the one server its value names.
    #[test]
    fn the_later_filters_match_what_a_server_says_of_itself() {
        let info = |s: &str| ServerInfo::parse(&format!("\\gametype\\dm\\sv_maxclients\\9{s}"));
        let any = Filter::default();
        let (bare, full) = (
            info(""),
            info("\\pure\\1\\hw\\3\\mod\\1\\ff\\2\\kc\\1\\pb\\1\\jps\\1\\tnk\\1"),
        );
        assert!(any.passes(&bare) && any.passes(&full), "all rows on All");
        type Row = (&'static str, fn(&mut Filter, i32), i32);
        let rows: [Row; 8] = [
            ("pure", |f, v| f.pure_only = v > 0, 1),
            ("dedicated", |f, v| f.dedicated_only = v > 0, 1),
            ("mod", |f, v| f.modded = v, 1),
            ("friendly fire", |f, v| f.friendly_fire = v, 2),
            ("killcam", |f, v| f.killcam = v, 1),
            ("PunkBuster", |f, v| f.punkbuster = v, 1),
            ("jeeps", |f, v| f.jeeps = v, 1),
            ("tanks", |f, v| f.tanks = v, 1),
        ];
        for (row, set, on) in rows {
            let passes = |v: i32| {
                let mut f = Filter::default();
                set(&mut f, v);
                (f.passes(&bare), f.passes(&full))
            };
            assert_eq!(passes(on), (false, true), "{row} on");
            // Off: no test for the two switches and UO's two rows, else a server without it.
            let all = matches!(row, "pure" | "dedicated" | "jeeps" | "tanks");
            assert_eq!(passes(0), (true, all), "{row} off");
        }
        assert!(
            !Filter {
                dedicated_only: true,
                ..Filter::default()
            }
            .passes(&info("\\hw\\5")),
            "a listen server"
        );
    }

    #[test]
    fn the_game_type_filter_matches_the_key_without_case_or_colour_stripping() {
        let mut b = Browser::default();
        let mut tdm = server("tdm", 3, 10);
        tdm.info.as_mut().unwrap().gametype = "TDM".into();
        let mut dm = server("dm", 3, 10);
        dm.info.as_mut().unwrap().gametype = "dm".into();
        b.lists[0] = vec![server("coloured", 3, 10), dm, tdm];
        b.filter.game_type = Some("tdm".into());
        assert_eq!(names(&b), ["tdm"]);
        b.filter.game_type = Some("dm".into());
        assert_eq!(names(&b), ["dm"]);
    }

    #[test]
    fn the_internet_list_stops_at_retails_size() {
        let addrs = |from: u32, n: u32| {
            (from..from + n).map(|i| SocketAddrV4::new(Ipv4Addr::from(0x0a00_0000 + i), 28960))
        };
        for (protocol, cap, spill) in [(1, 2048, 0x800), (6, 20000, 0)] {
            let mut b = Browser {
                source: Source::Internet,
                master_query: Some(MasterQuery {
                    master: vcod_common::net::master::COD1_MASTER,
                    protocol,
                }),
                ..Browser::default()
            };
            b.add_master_servers(addrs(0, 10));
            b.add_master_servers(addrs(5, 10));
            assert_eq!(b.list().len(), 15);
            for k in 0..100 {
                b.add_master_servers(addrs(k * 256, 256));
            }
            assert_eq!((b.list().len(), b.overflow.len()), (cap, spill));
        }
    }

    /// The rest go into the cache's third block and come back at the next
    /// start.
    #[test]
    fn timed_out_entries_take_the_overflow_from_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("servercache.dat");
        let mut b = Browser {
            master_query: Some(MasterQuery {
                master: vcod_common::net::master::COD1_MASTER,
                protocol: 1,
            }),
            ..Browser::with_cache(path.clone(), Layout::Cod11)
        };
        b.source = Source::Internet;
        let addr = |i: u32| SocketAddrV4::new(Ipv4Addr::from(0x0a00_0000 + i), 28960);
        b.add_master_servers((0..2048 + 3).map(addr));
        assert_eq!(b.overflow, [addr(2048), addr(2049), addr(2050)]);
        for i in [5, 9] {
            b.lists[1][i].timed_out = true;
        }
        b.refill_timed_out();
        assert_eq!(
            (b.lists[1][5].addr, b.lists[1][9].addr),
            (addr(2050), addr(2049))
        );
        assert!(!b.lists[1][5].timed_out && b.lists[1][5].sent.is_none());
        assert_eq!(b.overflow, [addr(2048)]);
        b.status = Status::Pinging;
        b.finish();
        let b = Browser::with_cache(path, Layout::Cod11);
        assert_eq!(b.overflow, [addr(2048)]);
        assert_eq!(b.lists[1].len(), 2048);
    }

    /// A loopback "server" that answers `getinfo` with `info`.
    fn answer(sock: &UdpSocket, info: &str) -> SocketAddr {
        let mut buf = [0u8; 256];
        let (n, from) = sock.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"\xff\xff\xff\xffgetinfo xxx");
        let mut reply = build_oob("infoResponse\n");
        reply.extend_from_slice(info.as_bytes());
        sock.send_to(&reply, from).unwrap();
        from
    }

    fn poll_until_done(b: &mut Browser, t: Instant) {
        // Loopback delivery is quick but not instant.
        for _ in 0..100 {
            b.poll(t);
            if b.status == Status::Done {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn info_replies_land_on_their_server_with_a_ping() {
        let server_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let SocketAddr::V4(addr) = server_sock.local_addr().unwrap() else {
            unreachable!()
        };
        let mut b = Browser {
            scan: opened(),
            status: Status::Pinging,
            ..Browser::default()
        };
        b.lists[0].push(Server::new(addr));
        let t0 = Instant::now();
        b.poll(t0);
        answer(
            &server_sock,
            "\\hostname\\test\\clients\\2\\sv_maxclients\\8",
        );
        poll_until_done(&mut b, t0 + Duration::from_millis(30));
        assert_eq!(b.status, Status::Done);
        assert_eq!(b.rows().len(), 1);
        // The round trip plus one.
        assert_eq!(b.list()[0].ping, Some(31));
        assert_eq!(column_text(&b.list()[0], 3), "2 (8)");
    }

    #[test]
    fn a_local_refresh_lists_whoever_answers_the_broadcast() {
        let a = UdpSocket::bind("127.0.0.1:0").unwrap();
        let b_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let target = |s: &UdpSocket| match s.local_addr().unwrap() {
            SocketAddr::V4(v) => v,
            _ => unreachable!(),
        };
        let mut b = Browser {
            lan_targets: vec![target(&a), target(&b_sock)],
            ..Browser::default()
        };
        b.refresh();
        let t0 = b.started.unwrap();
        // With nobody answering yet the refresh waits, however long.
        b.poll(t0 + Duration::from_secs(10));
        assert_eq!(b.status, Status::Pinging);
        // Two rounds to each port; a broadcast's answer only lists the
        // address.
        answer(&a, "\\hostname\\stale\\clients\\1\\sv_maxclients\\8");
        answer(&b_sock, "\\hostname\\stale\\clients\\0\\sv_maxclients\\8");
        let mut buf = [0u8; 64];
        assert!(a.recv_from(&mut buf).is_ok() && b_sock.recv_from(&mut buf).is_ok());
        std::thread::sleep(Duration::from_millis(20));
        let t1 = t0 + Duration::from_millis(100);
        b.poll(t1);
        assert_eq!(b.list().len(), 2);
        assert!(b.rows().is_empty());
        // Then each is pinged on its own, which brings its info and ping.
        answer(&a, "\\hostname\\alpha\\clients\\1\\sv_maxclients\\8");
        answer(&b_sock, "\\hostname\\beta\\clients\\0\\sv_maxclients\\8");
        poll_until_done(&mut b, t1 + Duration::from_millis(40));
        assert_eq!(b.status, Status::Done);
        b.sort = Some(1);
        assert_eq!(names(&b), ["alpha", "beta"]);
        assert!(b.list().iter().all(|s| s.ping == Some(41)));
    }

    #[test]
    fn sixteen_pings_fly_at_once_and_a_silent_server_times_out() {
        let mut b = Browser {
            scan: opened(),
            status: Status::Pinging,
            source: Source::Favorites,
            ..Browser::default()
        };
        for i in 0..20u16 {
            b.lists[2].push(Server::new(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9 + i)));
        }
        let t0 = Instant::now();
        b.poll(t0);
        assert_eq!(b.lists[2].iter().filter(|s| s.sent.is_some()).count(), 16);
        b.poll(t0 + Duration::from_millis(799));
        assert_eq!(b.lists[2].iter().filter(|s| s.timed_out).count(), 0);
        b.poll(t0 + Duration::from_millis(800));
        assert_eq!(b.lists[2].iter().filter(|s| s.timed_out).count(), 16);
        let t1 = t0 + Duration::from_millis(801);
        b.poll(t1);
        assert_eq!(b.lists[2].iter().filter(|s| s.sent.is_some()).count(), 20);
        b.poll(t1 + Duration::from_millis(800));
        b.poll(t1 + Duration::from_millis(801));
        assert_eq!(b.status, Status::Done);
        assert!(b.lists[2].iter().all(|s| s.ping.is_none()));
    }

    #[test]
    fn favourites_persist_in_the_server_cache() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("servercache.dat");
        let mut b = Browser::with_cache(path.clone(), Layout::Cod11);
        assert_eq!(b.add_favorite("Home", "10.0.0.1"), AddFavorite::Added);
        assert_eq!(
            b.add_favorite("Again", "10.0.0.1:28960"),
            AddFavorite::InList
        );
        assert_eq!(
            b.add_favorite("Bad", "10.0.0.1:port"),
            AddFavorite::BadAddress
        );
        assert_eq!(
            b.add_favorite("Other", "10.0.0.2:29661"),
            AddFavorite::Added
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().len() as usize,
            Layout::Cod11.file_len()
        );
        let mut b = Browser::with_cache(path.clone(), Layout::Cod11);
        b.source = Source::Favorites;
        // Unanswered favourites still list, by address.
        let rows: Vec<String> = b.rows().iter().map(|s| column_text(s, 1)).collect();
        assert_eq!(rows, ["10.0.0.1:28960", "10.0.0.2:29661"]);
        assert_eq!(b.list()[0].name, "Home");
        b.remove_favorite("10.0.0.1:28960".parse().unwrap());
        let b = Browser::with_cache(path, Layout::Cod11);
        assert_eq!(b.lists[2].len(), 1);
        assert_eq!(b.lists[2][0].name, "Other");
    }

    #[test]
    fn favourites_keep_each_games_cache_and_spare_a_foreign_file() {
        let dir = tempfile::tempdir().unwrap();
        for layout in [Layout::Cod15, Layout::Uo, Layout::Cod2] {
            let path = dir.path().join(layout.file_name());
            let _ = std::fs::remove_file(&path);
            let mut b = Browser::with_cache(path.clone(), layout);
            assert_eq!(b.add_favorite("Home", "10.0.0.1"), AddFavorite::Added);
            assert_eq!(
                std::fs::metadata(&path).unwrap().len() as usize,
                layout.file_len()
            );
            let b = Browser::with_cache(path.clone(), layout);
            assert_eq!(b.lists[2][0].name, "Home");
        }
        // UO's file read as 1.5's: not a 1.5 cache, so left as it was.
        let uo = std::fs::read(dir.path().join(Layout::Uo.file_name())).unwrap();
        let path = dir.path().join("other.dat");
        std::fs::write(&path, &uo).unwrap();
        let mut b = Browser::with_cache(path.clone(), Layout::Cod15);
        assert!(b.lists[2].is_empty());
        assert_eq!(b.add_favorite("Away", "10.0.0.2"), AddFavorite::Added);
        assert_eq!(std::fs::read(&path).unwrap(), uo);
        // Nor is a short file truncated or replaced.
        std::fs::write(&path, b"not a cache").unwrap();
        let mut b = Browser::with_cache(path.clone(), Layout::Cod11);
        assert_eq!(b.add_favorite("Away", "10.0.0.2"), AddFavorite::Added);
        assert_eq!(std::fs::read(&path).unwrap(), b"not a cache");
        let told = b.take_failure().unwrap();
        assert!(told.contains("Move it away"), "{told}");
        b.add_favorite("Far", "10.0.0.3");
        assert_eq!(b.take_failure(), None, "told once a run");
    }

    #[test]
    fn the_internet_list_persists_in_the_server_cache() {
        let dir = tempfile::tempdir().unwrap();
        for layout in [Layout::Cod11, Layout::Cod15, Layout::Uo] {
            let path = dir.path().join(layout.file_name());
            let mut b = Browser::with_cache(path.clone(), layout);
            b.add_favorite("Home", "10.0.0.9");
            b.source = Source::Internet;
            let mut up = server("^1Up", 3, 48);
            up.info.as_mut().unwrap().hardware = 2;
            let silent = Server {
                timed_out: true,
                ..Server::new("203.0.113.5:28960".parse().unwrap())
            };
            b.lists[1] = vec![up, silent];
            b.status = Status::Pinging;
            b.finish();
            let b = Browser::with_cache(path, layout);
            assert_eq!(b.lists[2][0].name, "Home", "{layout:?}");
            let net = &b.lists[1];
            assert_eq!(net.len(), 2);
            assert_eq!(net[0].ping, Some(48));
            let info = net[0].info.as_ref().unwrap();
            assert_eq!(
                (
                    info.hostname.as_str(),
                    info.mapname.as_str(),
                    info.gametype.as_str()
                ),
                ("^1Up", "mp_harbor", "^7dm")
            );
            assert_eq!(
                (info.clients, info.max_clients, info.password),
                (3, 20, true)
            );
            assert_eq!(info.hardware, if layout == Layout::Cod11 { 0 } else { 2 });
            assert!(net[1].info.is_none() && net[1].ping.is_none());
        }
    }

    fn listed_after(path: &std::path::Path) -> Vec<(String, Option<u32>)> {
        let b = Browser::with_cache(path.to_path_buf(), Layout::Cod11);
        let row = |s: &Server| (s.addr.to_string(), s.ping);
        b.lists[1].iter().map(row).collect()
    }

    /// The retail game reads the cache too.
    #[test]
    fn an_abandoned_refresh_drops_no_cached_server() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("servercache.dat");
        let (addr, late) = ("203.0.113.4:28960", "203.0.113.5:28960");
        let internet = || Browser {
            source: Source::Internet,
            master_query: None,
            ..Browser::with_cache(path.clone(), Layout::Cod11)
        };
        let master = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut b = internet();
        let second = Server {
            addr: late.parse().unwrap(),
            ..server("late", 2, 60)
        };
        b.lists[1] = vec![server("up", 3, 48), second];
        b.overflow = vec!["203.0.113.9:28960".parse().unwrap()];
        (b.whole, b.status) = (true, Status::Pinging);
        b.finish();
        let both = [(addr.to_string(), Some(48)), (late.to_string(), Some(60))];
        assert_eq!(listed_after(&path), both);

        let mut b = internet();
        b.master_query = Some(MasterQuery {
            master: Master {
                host: "127.0.0.1",
                port: master.local_addr().unwrap().port(),
            },
            protocol: 1,
        });
        b.refresh();
        assert_eq!(b.rows().len(), 2, "the old rows stay until the new list");
        b.stop();
        assert_eq!((b.status, b.rows().len()), (Status::Idle, 2));
        assert_eq!(listed_after(&path), both);

        // The first packet of the master's list, then Esc.
        b.refresh();
        let until = Instant::now() + Duration::from_secs(5);
        while !b.scan.asked_master() && Instant::now() < until {
            b.poll(Instant::now());
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut buf = [0u8; 256];
        let (_, from) = master.recv_from(&mut buf).unwrap();
        let mut list = build_oob("getserversResponse\n");
        list.extend_from_slice(b"\\\x7f\x00\x00\x01\x00\x01\\EOT");
        master.send_to(&list, from).unwrap();
        while b.status == Status::Master && Instant::now() < until {
            b.poll(Instant::now());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(b.listed(Source::Internet), ["127.0.0.1:1".parse().unwrap()]);
        b.stop();
        let mut after = listed_after(&path);
        assert_eq!(after.pop(), Some(("127.0.0.1:1".into(), None)));
        assert_eq!(after, both);
        assert_eq!(internet().overflow, ["203.0.113.9:28960".parse().unwrap()]);

        let mut b = internet();
        b.requery();
        b.stop();
        assert_eq!(listed_after(&path)[..2], both);

        let mut b = internet();
        b.lists[1] = vec![server("up", 3, 30)];
        (b.whole, b.status) = (true, Status::Pinging);
        b.finish();
        assert_eq!(listed_after(&path), [(addr.to_string(), Some(30))]);
    }

    #[test]
    fn a_silent_master_is_told() {
        let mut b = Browser {
            master_query: None,
            source: Source::Internet,
            ..Browser::default()
        };
        let t0 = Instant::now();
        assert!(b.scan.reopen());
        (b.status, b.started) = (Status::Master, Some(t0));
        b.poll(t0 + MASTER_TIMEOUT);
        assert_eq!(b.take_failure(), None);
        b.poll(t0 + MASTER_TIMEOUT * 2);
        assert_eq!(
            b.take_failure().as_deref(),
            Some(super::super::scan::NO_MASTER)
        );
        b.poll(t0 + MASTER_TIMEOUT * 3);
        assert_eq!(b.take_failure(), None);
    }

    #[test]
    fn no_master_asks_no_master() {
        let mut b = Browser {
            master_query: None,
            source: Source::Internet,
            ..Browser::default()
        };
        b.refresh();
        assert_eq!(b.status, Status::Failed);
        assert!(!b.scan.master_pending() && !b.scan.is_open());
    }

    /// Panics unless `VCOD_LIVE_NET` is set, so an unfiltered `--ignored`
    /// run contacts no one.
    fn live_net_allowed(test: &str, what: &str) {
        assert!(
            std::env::var_os("VCOD_LIVE_NET").is_some(),
            "{test} {what}: set VCOD_LIVE_NET=1 to run it"
        );
    }

    /// One `getservers 118` to cod.pm's live master, then every server it
    /// lists. Ignored; needs `VCOD_LIVE_NET=1`.
    #[test]
    #[ignore = "live: asks cod.pm's public master; needs VCOD_LIVE_NET=1"]
    fn master_list_live() {
        live_net_allowed("master_list_live", "asks cod.pm's public master");
        let mut b = Browser {
            master_query: Some(MasterQuery::of(&vcod_cod2::net::PROTOCOL_118.transport)),
            source: Source::Internet,
            ..Browser::default()
        };
        b.refresh();
        let t0 = Instant::now();
        while matches!(b.status, Status::Master | Status::Pinging)
            && t0.elapsed() < Duration::from_secs(60)
        {
            b.poll(Instant::now());
            std::thread::sleep(Duration::from_millis(10));
        }
        let rows = b.rows();
        for s in &rows {
            let i = s.info.as_ref().unwrap();
            println!(
                "{} {:?} {} {} ping {:?}",
                s.addr, i.hostname, i.mapname, i.protocol, s.ping
            );
        }
        println!("listed {} answered {}", b.list().len(), rows.len());
        assert!(
            rows.iter()
                .all(|s| s.info.as_ref().unwrap().protocol == 118)
        );
        assert!(!rows.is_empty());
    }

    /// Ignored; needs `VCOD_LIVE_NET=1` and our and the retail server on 29661
    /// and 29662 (front-end doc, "Local servers").
    #[test]
    #[ignore = "live: broadcasts on the LAN; needs VCOD_LIVE_NET=1"]
    fn lan_scan_live() {
        live_net_allowed("lan_scan_live", "broadcasts on the LAN");
        let mut b = Browser {
            lan_targets: [29661, 29662]
                .map(|p| SocketAddrV4::new(Ipv4Addr::BROADCAST, p))
                .to_vec(),
            ..Browser::default()
        };
        b.refresh();
        let t0 = Instant::now();
        while b.status == Status::Pinging && t0.elapsed() < Duration::from_secs(3) {
            b.poll(Instant::now());
            std::thread::sleep(Duration::from_millis(10));
        }
        for s in b.rows() {
            println!("{} {:?} ping {:?}", s.addr, s.info, s.ping);
        }
        assert!(!b.rows().is_empty());
    }

    #[test]
    fn the_15_layout_shows_and_sorts_hardware_punkbuster_and_mod() {
        assert_eq!(columns_for(6), &COLUMNS_V1[..]);
        assert_eq!(columns_for(9), &COLUMNS_V5[..]);
        let mut a = server("a", 1, 40);
        let info = a.info.as_mut().unwrap();
        (info.punkbuster, info.hardware, info.modded) = (true, 2, true);
        let b = server("b", 2, 20);
        assert_eq!(
            column_cell(&a, Column::Hardware),
            Cell::Image("ui_mp/assets/server_hardware_win_dedicated")
        );
        assert_eq!(
            column_cell(&a, Column::PunkBuster),
            Cell::Image("ui_mp/assets/punkbusterlogo")
        );
        assert_eq!(column_cell(&a, Column::Mod), Cell::Text("X".into()));
        assert_eq!(
            column_cell(&b, Column::PunkBuster),
            Cell::Text(String::new())
        );
        let mut br = Browser {
            columns: &COLUMNS_V5,
            ..Browser::default()
        };
        br.lists[0] = vec![a, b];
        // `ServerSort 6` is the PunkBuster column on 1.5's menu, 2 the name.
        br.sort = Some(6);
        assert_eq!(names(&br), ["b", "a"]);
        br.sort = Some(2);
        assert_eq!(names(&br), ["a", "b"]);
        br.sort = Some(8);
        assert_eq!(names(&br), ["b", "a"]);
        // `ServerSort 1`: an unknown `hw` after every known one.
        for (s, hw) in br.lists[0].iter_mut().zip([0, 3]) {
            s.info.as_mut().unwrap().hardware = hw;
        }
        br.sort = Some(1);
        assert_eq!(names(&br), ["b", "a"]);
    }
}
