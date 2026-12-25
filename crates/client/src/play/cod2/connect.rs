//! Joining a CoD2 server: the options, the handshake on its thread and
//! the CD key challenge (cod2-protocol.md 1).

use super::*;

/// What the session answers the stock script menus with
/// (`maps/mp/gametypes/_menus.gsc`'s `menuresponse` loop).
#[derive(Clone, Debug)]
pub struct Join {
    /// `allies`, `axis`, `autoassign` or `spectator`.
    pub team: String,
    /// A weapon file name the weapon menu allows; `None` takes the
    /// nation's bolt-action rifle.
    pub weapon: Option<String>,
}

impl Join {
    /// The response to script menu `menu` (its configstring name), or
    /// `None` for one a joining player leaves alone.
    pub fn response(&self, menu: &str) -> Option<String> {
        if menu.starts_with("serverinfo_") {
            return Some("close".into());
        }
        if menu.starts_with("team_") {
            return Some(self.team.clone());
        }
        let nation = menu.strip_prefix("weapon_")?;
        if let Some(w) = &self.weapon {
            return Some(w.clone());
        }
        Some(
            match nation {
                "german" => "kar98k_mp",
                "british" => "enfield_mp",
                "american" => "m1garand_mp",
                "russian" => "mosin_nagant_mp",
                _ => return None,
            }
            .into(),
        )
    }
}

/// A connect running on its own thread ([`Cod2Session::connect_in_background`]).
/// Dropped, it calls the connect off: a challenge still unanswered or a
/// download ends at its next step, and a session already connected says
/// `disconnect`. Once `connect` went out the server may hold a slot, which
/// it frees only for a `disconnect` past the gamestate: the thread sends no
/// further `connect` but waits for that gamestate, up to the timeout, to
/// say it. A newer connect to the same server ends that wait: it goes out
/// on the same qport, so the server gives it the slot (cod2-protocol.md
/// 17.1 item 4).
pub struct Connecting {
    pub addr: String,
    handoff: Arc<std::sync::Mutex<Handoff>>,
    job: std::thread::JoinHandle<()>,
    cancel: Arc<AtomicBool>,
    progress: Arc<std::sync::Mutex<Option<Progress>>>,
}

/// The connect thread's result as [`Connecting`] and its thread hand it
/// over: whichever side comes second sends `disconnect` for a session no
/// one will take.
enum Handoff {
    Running,
    Done(anyhow::Result<Box<Cod2Session>>),
    Abandoned,
}

/// Whether a connect was called off ([`Connecting`]'s drop), and whether a
/// newer one to the same server took over its qport.
struct Cancel<'a> {
    flag: Option<&'a AtomicBool>,
    server: std::net::SocketAddr,
    /// Which connect to `server` this one is, of the process's.
    turn: u32,
}

type Turns = std::collections::BTreeMap<std::net::SocketAddr, u32>;

/// How many connects went to each server.
static TURNS: std::sync::Mutex<Turns> = std::sync::Mutex::new(Turns::new());

fn turns() -> std::sync::MutexGuard<'static, Turns> {
    TURNS.lock().unwrap_or_else(|p| p.into_inner())
}

impl<'a> Cancel<'a> {
    fn new(flag: Option<&'a AtomicBool>, server: std::net::SocketAddr) -> Self {
        let mut turns = turns();
        let turn = turns.entry(server).or_default();
        *turn += 1;
        Cancel {
            flag,
            server,
            turn: *turn,
        }
    }

    fn asked(&self) -> bool {
        self.flag.is_some_and(|c| c.load(Ordering::Relaxed))
    }

    /// Called off with a newer connect on the way: a packet from this one
    /// would move the slot they share to this one's port.
    fn superseded(&self) -> bool {
        self.asked() && turns().get(&self.server) != Some(&self.turn)
    }

    fn error(&self) -> anyhow::Error {
        anyhow::anyhow!("connect to {} cancelled", self.server)
    }
}

/// What the client sends and fetches on a connect: its name, and where
/// and whether it downloads the server's iwds (`cl_allowDownload`,
/// `cl_wwwDownload`).
#[derive(Clone, Debug)]
pub struct ConnectOpts {
    pub name: String,
    /// `fs_homepath`, which on the Windows and Mac clients is the install
    /// (`Sys_DefaultHomePath` returns nothing, cod2-protocol.md 17.5):
    /// `main/` and the mod directories sit in it. `None` downloads nothing.
    pub home: Option<PathBuf>,
    pub allow_download: bool,
    pub www_download: bool,
    /// The `rate` and `snaps` userinfo dvars, and `password` (left out
    /// when empty).
    pub rate: String,
    pub snaps: String,
    pub password: String,
    /// `cl_voice` (default 1, flags 0x1003: archived, userinfo;
    /// `CL_InitOnceForAllClients`, Mac 0x1485e2): the server relays voice
    /// only to a client sending it on (cod2-voice.md 3).
    pub voice: bool,
}

impl ConnectOpts {
    /// Retail's defaults (both cvars 1) with `fs`'s install as the homepath.
    pub fn new(name: &str, fs: &Pk3Fs) -> Self {
        ConnectOpts {
            name: name.to_string(),
            home: home_of(fs),
            ..Self::default()
        }
    }

    /// The userinfo string: CoD2's stock keys (cod2-protocol.md 1.2), the
    /// values [`vcod_common::net::Userinfo::cleaned`]. `connect` adds
    /// `protocol`, `challenge` and `qport`.
    pub fn userinfo(&self) -> String {
        let v = vcod_common::net::Userinfo {
            name: self.name.clone(),
            rate: self.rate.clone(),
            snaps: self.snaps.clone(),
            password: self.password.clone(),
            ..Default::default()
        }
        .cleaned();
        let mut ui = format!(
            "\\name\\{}\\rate\\{}\\snaps\\{}\\cl_punkbuster\\0\\cl_voice\\{}\\cl_wwwDownload\\{}",
            v.name,
            v.rate,
            v.snaps,
            u8::from(self.voice),
            u8::from(self.www_download)
        );
        if !v.password.is_empty() {
            ui.push_str(&format!("\\password\\{}", v.password));
        }
        ui
    }
}

impl ConnectOpts {
    /// These options with the console's userinfo dvars; an empty `rate` or
    /// `snaps` keeps the default.
    pub fn with_userinfo(self, info: &vcod_common::net::Userinfo) -> Self {
        let or = |v: &str, d: String| if v.is_empty() { d } else { v.to_string() };
        let d = ConnectOpts::default();
        ConnectOpts {
            name: info.name.clone(),
            rate: or(&info.rate, d.rate),
            snaps: or(&info.snaps, d.snaps),
            password: info.password.clone(),
            www_download: info
                .www_download
                .trim()
                .parse::<f32>()
                .is_ok_and(|v| v != 0.0),
            ..self
        }
    }
}

impl Default for ConnectOpts {
    fn default() -> Self {
        ConnectOpts {
            name: String::new(),
            home: None,
            allow_download: true,
            www_download: true,
            rate: "25000".into(),
            snaps: "20".into(),
            password: String::new(),
            voice: true,
        }
    }
}

/// The install `fs`'s `main/` sits in.
pub fn home_of(fs: &Pk3Fs) -> Option<PathBuf> {
    fs.dirs()
        .iter()
        .find(|d| {
            d.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("main"))
        })
        .and_then(|d| d.parent())
        .map(Path::to_path_buf)
}

impl Connecting {
    /// The file the connect is downloading, for the connect screen.
    pub fn progress(&self) -> Option<Progress> {
        self.progress.lock().ok()?.clone()
    }

    /// The session once the gamestate is in, or why the connect failed;
    /// `None` while it runs.
    pub fn poll(&self) -> Option<anyhow::Result<Cod2Session>> {
        let mut slot = self.handoff.lock().ok()?;
        match std::mem::replace(&mut *slot, Handoff::Running) {
            Handoff::Done(r) => Some(r.map(|s| *s)),
            _ if self.job.is_finished() => Some(Err(anyhow::anyhow!("the connect thread ended"))),
            _ => None,
        }
    }
}

impl Connecting {
    /// Whether the connect's thread still runs.
    #[cfg(test)]
    pub(super) fn running(&self) -> bool {
        !self.job.is_finished()
    }
}

impl Connecting {
    /// The quit's drop: the process ends next, so the thread gets `wait`
    /// to say its `disconnect`.
    pub fn leave(self, wait: Duration) {
        self.call_off();
        let until = Instant::now() + wait;
        while !self.job.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn call_off(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Ok(mut slot) = self.handoff.lock() {
            if let Handoff::Done(Ok(s)) = &mut *slot {
                s.disconnect();
            }
            *slot = Handoff::Abandoned;
        }
    }
}

impl Drop for Connecting {
    fn drop(&mut self) {
        self.call_off();
    }
}

impl Cod2Session {
    /// Challenge, plain-text connect, then wait for the gamestate and its
    /// downloads; the `cp` waits for the first [`Self::fly`], over the
    /// search path the map loads from (`CL_DownloadsComplete` sends it
    /// after `CL_InitCGame`). Blocks for at most `timeout` until the
    /// gamestate.
    pub fn connect(addr: &str, opts: &ConnectOpts, timeout: Duration) -> anyhow::Result<Self> {
        Self::connect_with(addr, opts, timeout, None, None)
    }

    /// [`Self::connect`] on a thread of its own, for the front end's
    /// `connect`; [`Connecting::progress`] follows its downloads.
    pub fn connect_in_background(addr: &str, opts: ConnectOpts, timeout: Duration) -> Connecting {
        let handoff = Arc::new(std::sync::Mutex::new(Handoff::Running));
        let cancel = Arc::new(AtomicBool::new(false));
        let a = addr.to_string();
        let progress = Arc::new(std::sync::Mutex::new(None));
        let shown = progress.clone();
        let (slot, flag) = (handoff.clone(), cancel.clone());
        // A live test's join runs on its clock (`crate::harness::sim`).
        #[cfg(test)]
        let clock = crate::harness::sim::current();
        let job = std::thread::spawn(move || {
            #[cfg(test)]
            if clock.is_some() {
                crate::harness::sim::install(clock);
            }
            let r = Self::connect_with(&a, &opts, timeout, Some(shown), Some(&flag));
            let Ok(mut slot) = slot.lock() else {
                return;
            };
            match (&*slot, r) {
                (Handoff::Abandoned, Ok(mut s)) => s.disconnect(),
                (Handoff::Abandoned, Err(_)) => {}
                (_, r) => *slot = Handoff::Done(r.map(Box::new)),
            }
        });
        Connecting {
            addr: addr.to_string(),
            handoff,
            job,
            cancel,
            progress,
        }
    }

    /// The handshake, then the gamestate and every download it asks for:
    /// the session comes back once the map can load (`CL_DownloadsComplete`).
    fn connect_with(
        addr: &str,
        opts: &ConnectOpts,
        timeout: Duration,
        progress: Option<Arc<std::sync::Mutex<Option<Progress>>>>,
        cancel: Option<&AtomicBool>,
    ) -> anyhow::Result<Self> {
        // Shown as it is, with no "cannot connect" ahead of it.
        let to = vcod_common::net::master::resolve(addr)
            .map_err(|e| JoinError::Refused(e.to_string()))?;
        let cancel = Cancel::new(cancel, std::net::SocketAddr::V4(to));
        let sock = UdpSocket::bind("0.0.0.0:0")?;
        sock.connect(to)
            .with_context(|| format!("cannot reach {addr}"))?;
        sock.set_read_timeout(Some(Duration::from_millis(5)))?;
        let key = KeyAuth {
            key: cdkey::lookup(KeyGame::Cod2),
            server: sock.peer_addr().ok(),
        };
        let hash = key.key.as_ref().map(|k| k.hash(KeyGame::Cod2));
        let challenge = ask_keyed(
            &sock,
            &oob::getchallenge(hash.as_deref()),
            Some(&key),
            &cancel,
            |r| match r {
                Reply::Challenge(c) => Some(*c),
                _ => None,
            },
        )?;
        // Below 0x8000: retail's `SV_VoicePacket` reads the qport signed and
        // never matches a higher one (cod2-voice.md 3).
        let qport = std::process::id() as u16 & 0x7fff;
        // `cl_wwwDownload` is a userinfo dvar (flags 0x1003,
        // `CL_InitOnceForAllClients`, Mac 0x1485e2).
        let ui = opts.userinfo();
        let connect = oob::connect(&ui, challenge, qport);
        ask_keyed(&sock, &connect, None, &cancel, |r| {
            matches!(r, Reply::Connect).then_some(())
        })?;
        log::info!("cod2: connected to {addr}, challenge {challenge}");
        let mut s = Cod2Session::new(Some(sock), Client::new(qport, challenge));
        s.opts = opts.clone();
        s.progress = progress;
        // `timeout` counts from the last packet. Past the first gamestate only
        // `cl_timeout` gives up: a download takes as long as it takes.
        while !s.settled() {
            if cancel.superseded() {
                return Err(cancel.error());
            }
            // Ahead of the gamestate the server reads no `disconnect`.
            if cancel.asked() && s.view.gamestates > 0 {
                s.disconnect();
                return Err(cancel.error());
            }
            if s.view.gamestates == 0 && since(s.last_msg) > timeout {
                return Err(JoinError::NoGamestate(to.to_string()).into());
            }
            s.poll(None);
            if let Some(why) = s.dropped.take() {
                // `Com_Error`'s `CL_Disconnect`: the server hears of it.
                s.disconnect();
                return Err(JoinError::Refused(why).into());
            }
            s.send_due()?;
            clock_sleep(Duration::from_millis(2));
        }
        s.level_gamestates = s.view.gamestates;
        s.loaded_map = s.map_name().unwrap_or_default().to_string();
        Ok(s)
    }
}

/// The CD key a `getchallenge` goes out beside, and the server it asks.
struct KeyAuth {
    key: Option<CdKey>,
    server: Option<std::net::SocketAddr>,
}

impl KeyAuth {
    /// `CL_RequestAuthorization` (CoD2MP_s.exe 0x40d130), fire and forget.
    fn request(&self) {
        if let (Some(key), Some(server)) = (&self.key, self.server) {
            cdkey::request_authorization(KeyGame::Cod2, key, server);
        }
    }
}

/// Send `p` until an out-of-band reply `want` accepts comes back, each
/// send after the key's authorization when `auth` is given, as it is for
/// the challenge (`CL_CheckForResend`, CoD2MP_s.exe 0x40e316). A `needcdkey` without a
/// key ends it with `EXE_ERR_INVALID_CD_KEY`, where retail stops before it
/// sends; with one it sends the key again and keeps asking (0x40f07b),
/// and a timeout then reads [`JoinError::KeyNotChecked`]. A cancel ends the
/// challenge's ask; the connect's sends no more but waits out its time for
/// the answer ([`Connecting`]).
fn ask_keyed<T>(
    sock: &UdpSocket,
    p: &[u8],
    auth: Option<&KeyAuth>,
    cancel: &Cancel,
    want: impl Fn(&Reply) -> Option<T>,
) -> anyhow::Result<T> {
    ask_keyed_paced(sock, p, auth, cancel, want, Duration::from_secs(1))
}

/// [`ask_keyed`] with its five sends `wait` apart.
fn ask_keyed_paced<T>(
    sock: &UdpSocket,
    p: &[u8],
    auth: Option<&KeyAuth>,
    cancel: &Cancel,
    want: impl Fn(&Reply) -> Option<T>,
    wait: Duration,
) -> anyhow::Result<T> {
    let mut buf = vec![0u8; 0x10000];
    let mut awaiting_key = false;
    let mut sent = false;
    // The server holds nothing yet, or a newer connect took it over.
    let over = |sent: bool| cancel.superseded() || cancel.asked() && (auth.is_some() || !sent);
    for _ in 0..5 {
        if over(sent) {
            return Err(cancel.error());
        }
        if !cancel.asked() {
            if let Some(a) = auth {
                a.request();
            }
            // An ICMP refusal of the last send comes back here: no answer yet.
            let _ = sock.send(p);
            sent = true;
        }
        let until = clock_now() + wait;
        while clock_now() < until {
            if over(sent) {
                return Err(cancel.error());
            }
            // The read waited its timeout on the wall.
            let Ok(n) = sock.recv(&mut buf) else {
                clock_sleep(Duration::ZERO);
                continue;
            };
            let Some(pl) = oob::payload(&buf[..n]) else {
                continue;
            };
            let r = oob::parse_reply(pl);
            if let Reply::Error(e) = &r {
                return Err(JoinError::Refused(e.clone()).into());
            }
            if let (Reply::NeedCdKey, Some(a)) = (&r, auth) {
                if a.key.is_none() {
                    cdkey::warn_no_key();
                    return Err(JoinError::Refused("EXE_ERR_INVALID_CD_KEY".into()).into());
                }
                awaiting_key = true;
                a.request();
            }
            if let Some(t) = want(&r) {
                return Ok(t);
            }
        }
    }
    Err(match awaiting_key {
        true => JoinError::KeyNotChecked,
        false => JoinError::NoAnswer(cancel.server.to_string()),
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loopback server answering each `getchallenge` with `reply`: what
    /// the challenge ask comes back with, with and without a key.
    fn challenge_with(reply: &'static str, key: Option<CdKey>) -> anyhow::Result<i32> {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0u8; 256];
            server
                .set_read_timeout(Some(Duration::from_secs(6)))
                .unwrap();
            while let Ok((n, from)) = server.recv_from(&mut buf) {
                if buf[..n].starts_with(b"\xff\xff\xff\xffgetchallenge") {
                    let _ = server.send_to(&oob::packet(reply), from);
                }
            }
        });
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.connect(addr).unwrap();
        sock.set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        let auth = KeyAuth {
            server: sock.peer_addr().ok(),
            key,
        };
        let want = |r: &Reply| match r {
            Reply::Challenge(c) => Some(*c),
            _ => None,
        };
        ask_keyed_paced(
            &sock,
            &oob::getchallenge(None),
            Some(&auth),
            &Cancel::new(None, addr),
            want,
            Duration::from_millis(10),
        )
    }

    #[test]
    fn a_key_leaves_a_loopback_challenge_unchanged() {
        let key = || CdKey::parse("AAAA-AAAA-AAAA-AAAA");
        assert_eq!(challenge_with("challengeResponse 9", None).unwrap(), 9);
        assert_eq!(challenge_with("challengeResponse 9", key()).unwrap(), 9);
        let why = |reply, key| {
            let e = challenge_with(reply, key).unwrap_err();
            e.downcast::<JoinError>().unwrap()
        };
        assert_eq!(
            why("needcdkey", None),
            JoinError::Refused("EXE_ERR_INVALID_CD_KEY".into())
        );
        assert_eq!(why("needcdkey", key()), JoinError::KeyNotChecked);
        assert!(matches!(why("print\nhello", key()), JoinError::NoAnswer(a) if a.contains(':')));
    }

    /// The next packet of a connect to `server` that opens with `cmd`.
    fn packet(server: &UdpSocket, cmd: &str) -> std::net::SocketAddr {
        let mut buf = [0u8; 2048];
        loop {
            let (n, from) = server.recv_from(&mut buf).expect(cmd);
            if buf[..n].starts_with(&[b"\xff\xff\xff\xff", cmd.as_bytes()].concat()) {
                return from;
            }
        }
    }

    /// How long a connect goes on by itself, and what counts as at once: a
    /// CI machine once stood still for 13 s.
    const LONG: Duration = Duration::from_secs(120);
    const SOON: Duration = Duration::from_secs(40);

    fn silent() -> (UdpSocket, String) {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(LONG)).unwrap();
        let addr = server.local_addr().unwrap().to_string();
        (server, addr)
    }

    fn join(addr: &str) -> Connecting {
        Cod2Session::connect_in_background(addr, ConnectOpts::default(), LONG)
    }

    /// Whether the connect's thread ends within `wait`.
    fn ends_in(job: &std::thread::JoinHandle<()>, wait: Duration) -> bool {
        let t0 = Instant::now();
        while !job.is_finished() && t0.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(1));
        }
        job.is_finished()
    }

    /// Drops `c` as Esc does; its thread goes on without it.
    fn esc(mut c: Connecting) -> std::thread::JoinHandle<()> {
        std::mem::replace(&mut c.job, std::thread::spawn(|| ()))
    }

    /// Esc with the challenge unanswered: the thread ends, and an answer
    /// that comes after it brings no `connect`, so no slot is taken.
    #[test]
    fn a_connect_dropped_before_the_challenge_sends_nothing_more() {
        let (server, addr) = silent();
        let c = join(&addr);
        let from = packet(&server, "getchallenge");
        let job = esc(c);
        assert!(ends_in(&job, SOON), "the handshake went on");
        let _ = server.send_to(&oob::packet("challengeResponse 9"), from);
        server
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let more = server.recv_from(&mut [0u8; 2048]);
        assert!(more.is_err(), "a packet after the cancel");
    }

    /// A quit waits for the thread's goodbye, and no longer than it was
    /// told for one that waits on the server.
    #[test]
    fn a_quit_waits_for_the_connect_only_so_long() {
        let (server, addr) = silent();
        let c = join(&addr);
        let from = packet(&server, "getchallenge");
        let t0 = Instant::now();
        c.leave(LONG);
        assert!(t0.elapsed() < SOON, "nothing to wait for");
        let c = join(&addr);
        let again = packet(&server, "getchallenge");
        assert_ne!(from, again);
        server
            .send_to(&oob::packet("challengeResponse 9"), again)
            .unwrap();
        packet(&server, "connect");
        let t0 = Instant::now();
        c.leave(Duration::from_millis(300));
        let waited = t0.elapsed();
        assert!(waited >= Duration::from_millis(300), "{waited:?}");
        assert!(waited < SOON, "{waited:?}");
    }

    /// Esc with `connect` sent: the server may hold a slot, so the thread
    /// waits, without asking again, to say `disconnect`. A newer connect to
    /// the same server takes the slot over by its qport and ends that wait.
    #[test]
    fn a_connect_dropped_after_its_request_waits_until_a_newer_one() {
        let (server, addr) = silent();
        let c = join(&addr);
        let from = packet(&server, "getchallenge");
        server
            .send_to(&oob::packet("challengeResponse 9"), from)
            .unwrap();
        packet(&server, "connect");
        let job = esc(c);
        // Past its next resend.
        assert!(
            !ends_in(&job, Duration::from_millis(1200)),
            "it left a slot behind"
        );
        server
            .set_read_timeout(Some(Duration::from_millis(1)))
            .unwrap();
        let more = server.recv_from(&mut [0u8; 2048]);
        assert!(more.is_err(), "another connect after the cancel");
        let _newer = join(&addr);
        assert!(ends_in(&job, SOON), "two connects on one qport");
    }

    /// The wait for the gamestate counts from the server's last packet.
    #[test]
    fn a_connect_waits_while_the_server_still_sends() {
        let (server, addr) = silent();
        let wait = Duration::from_secs(1);
        let c = Cod2Session::connect_in_background(&addr, ConnectOpts::default(), wait);
        let from = packet(&server, "getchallenge");
        let answer = |p: &[u8]| server.send_to(p, from).unwrap();
        answer(&oob::packet("challengeResponse 9"));
        packet(&server, "connect");
        answer(&oob::packet("connectResponse"));
        for _ in 0..30 {
            // A sequence already read.
            answer(&[0; 8]);
            let sent = Instant::now();
            std::thread::sleep(Duration::from_millis(50));
            // A machine that stood still was silent itself.
            assert!(c.running() || sent.elapsed() >= wait, "given up too soon");
        }
        assert!(ends_in(&c.job, SOON));
        let e = c.poll().unwrap().err().unwrap();
        let why = e.downcast_ref::<JoinError>();
        assert_eq!(why, Some(&JoinError::NoGamestate(addr)));
    }
}
