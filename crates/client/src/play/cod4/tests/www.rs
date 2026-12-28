//! `sv_wwwDownload`: a join's files fetched over HTTP, and its fallbacks
//! to UDP.

use vcod_cod4::net::download::DownloadProgress;

use super::*;
use crate::harness::link_dirs;
use crate::play::cod4_menus::Join as MenuJoin;

/// A loopback HTTP server over `root` on `port` (0: any): a file under `pad` goes out a byte
/// longer, one under `deny` is a 404. It runs on the wall, so [`live_www`] holds its sim clock on
/// [`HttpServer::busy`] while an exchange is open.
pub(super) fn http_server(
    port: u16,
    root: std::path::PathBuf,
    deny: &'static [&'static str],
    pad: &'static [&'static str],
) -> HttpServer {
    use std::io::{BufRead, Write};
    let l = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    l.set_nonblocking(true).unwrap();
    let port = l.local_addr().unwrap().port();
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (lg, st, bz) = (log.clone(), stop.clone(), busy.clone());
    std::thread::spawn(move || {
        while !st.load(std::sync::atomic::Ordering::Relaxed) {
            let Ok((sock, _)) = l.accept() else {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            };
            bz.store(true, std::sync::atomic::Ordering::SeqCst);
            sock.set_nonblocking(false).unwrap();
            sock.set_read_timeout(Some(Duration::from_secs(60)))
                .unwrap();
            let mut r = std::io::BufReader::new(sock);
            let mut first = String::new();
            r.read_line(&mut first).unwrap();
            let mut line = String::new();
            while r.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
            lg.lock().unwrap().push(path.clone());
            let mut body = (!deny.contains(&path.as_str()))
                .then(|| std::fs::read(root.join(path.trim_start_matches('/'))).ok())
                .flatten();
            if let Some(b) = body.as_mut().filter(|_| pad.contains(&path.as_str())) {
                b.push(0);
            }
            let mut w = r.into_inner();
            let _ = match body {
                Some(b) => write!(w, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", b.len())
                    .and_then(|()| w.write_all(&b)),
                None => write!(w, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"),
            };
            // Open until the client has read it all and hung up.
            let _ = w.shutdown(std::net::Shutdown::Write);
            let _ = std::io::Read::read(&mut w, &mut [0u8; 1]);
            bz.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    });
    HttpServer {
        port,
        asked: log,
        stop,
        busy,
    }
}

/// [`http_server`]'s handles.
pub(super) struct HttpServer {
    pub(super) port: u16,
    pub(super) asked: Arc<std::sync::Mutex<Vec<String>>>,
    pub(super) stop: Arc<std::sync::atomic::AtomicBool>,
    /// An exchange is open: accepted, not yet closed by the client.
    busy: Arc<std::sync::atomic::AtomicBool>,
}

/// What [`live_www`] saw.
struct Www {
    pub(super) asked: Vec<String>,
    progress: Vec<Option<DownloadProgress>>,
    /// The files as they landed in the client's install, and as served.
    landed: Vec<(Option<Vec<u8>>, Vec<u8>)>,
    pub(super) spawned: Option<String>,
    /// Why the join ended before the world, if it did.
    pub(super) refused: Option<String>,
    /// The client's search path reads the iwd's `vcod/f.bin` as served.
    newest: bool,
}

/// A client with an empty install joins vcod-server under `fs_game mods/test` (a generated iwd and
/// a stock fastfile as its `mod.ff`) with `sv_wwwDownload` on, over [`http_server`] with `deny` and
/// `pad`, and spawns.
fn live_www(
    sets: &[(&str, &str)],
    deny: &'static [&'static str],
    pad: &'static [&'static str],
) -> Option<Www> {
    let home = tempfile::tempdir().unwrap();
    live_www_into(home.path(), 0, &[], sets, deny, pad)
}

/// The client's install is at `home`; the iwd's `vcod/f.bin` is its `version`th. Each of `guns` has
/// an iwd of its own beside it.
fn live_www_into(
    home: &std::path::Path,
    version: u32,
    guns: &[&str],
    sets: &[(&str, &str)],
    deny: &'static [&'static str],
    pad: &'static [&'static str],
) -> Option<Www> {
    use vcod_server::cod4::{Cod4Config, Cod4Server};
    let install = vcod_cod4::testing::cod4_install()?;
    let base = tempfile::tempdir().unwrap();
    link_dirs(install.root(), base.path(), &["main", "zone"]);
    let game = base.path().join("mods/test");
    std::fs::create_dir_all(&game).unwrap();
    let stock_fs = install.open_iwds().unwrap();
    let stock = stock_fs.read("weapons/mp/ak47_mp").unwrap();
    let filler: Vec<u8> = (version..version + 20000)
        .map(|i| (i.wrapping_mul(2654435761) >> 24) as u8)
        .collect();
    let iwd =
        vcod_common::testing::pk3_with(&[("weapons/mp/ak47_mp", &stock), ("vcod/f.bin", &filler)]);
    std::fs::write(game.join("z_test.iwd"), &iwd).unwrap();
    for gun in guns {
        let name = format!("weapons/mp/{gun}");
        let iwd = vcod_common::testing::pk3_with(&[(&name, &stock_fs.read(&name).unwrap())]);
        std::fs::write(game.join(format!("{gun}.iwd")), iwd).unwrap();
    }
    let ff = std::fs::read(install.zone_dir("english").join("code_post_gfx_mp.ff")).unwrap();
    std::fs::write(game.join("mod.ff"), &ff).unwrap();

    let HttpServer {
        port,
        asked,
        stop,
        busy,
    } = http_server(0, base.path().to_path_buf(), deny, pad);
    let _live = live_slot();
    let mut sv = Cod4Server::new(
        Cod4Config {
            map: "mp_crash".into(),
            gametype: "war".into(),
            hostname: "vcod".into(),
            max_clients: 4,
        },
        7,
    );
    sv.game.cvars_mut().set("fs_game", "mods/test");
    sv.load(Some(&vcod_cod4::install::Install::at(base.path()).unwrap()))
        .unwrap();
    sv.game.cvars_mut().set("sv_wwwDownload", "1");
    sv.game
        .cvars_mut()
        .set("sv_wwwBaseURL", &format!("http://127.0.0.1:{port}"));
    for (k, v) in sets {
        sv.game.cvars_mut().set(k, v);
    }
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_nonblocking(true).unwrap();
    let addr = sock.local_addr().unwrap();
    let root = home.to_path_buf();
    let clock = sim::Clock::new();
    let client = sim::spawn(&clock, move || {
        let join = MenuJoin {
            team: Some("allies".into()),
            class: Some("assault_mp,0".into()),
        };
        let mut progress = Vec::new();
        let mut report = |p| progress.push(p);
        let joined = Cod4Session::connect(
            addr,
            Connect {
                downloads: Some(Fetch {
                    home: &(&root).into(),
                    allow: true,
                    www: true,
                    progress: Some(&mut report),
                    cancel: None,
                    notes: None,
                    max_packets: vcod_cod4::net::conn::MAX_PACKETS,
                }),
                ..Connect::new("joiner", join)
            },
        );
        let mut s = match joined {
            Ok(s) => s,
            Err(e) => return (progress, None, Some(format!("{e:#}")), None),
        };
        let map = s.map_name();
        let reads =
            crate::cod4_fly::open_level_fs(&(&root).into(), &s.server_path(), map.as_deref())
                .ok()
                .and_then(|fs| fs.read("vcod/f.bin"));
        let t0 = clk_now();
        let mut spawned = None;
        while since(t0) < Duration::from_secs(60) && spawned.is_none() {
            s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            spawned = s.spawn();
            clk_sleep(Duration::from_millis(16));
        }
        s.disconnect();
        (progress, spawned, None, reads)
    });
    // The fetch runs on the wall: no server frame runs while one is in flight, or a slow machine
    // would see war's time limit pass before the spawn.
    serve(&mut sv, &sock, &clock, &client, |_, _, _| {
        let wall = Instant::now();
        while busy.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(
                wall.elapsed() < Duration::from_secs(50),
                "an HTTP fetch hung"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    });
    let (progress, spawned, refused, reads) = client.join().unwrap();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let landed = [("z_test.iwd", iwd), ("mod.ff", ff)]
        .into_iter()
        .map(|(n, b)| (std::fs::read(home.join("mods/test").join(n)).ok(), b))
        .collect();
    let asked = asked.lock().unwrap().clone();
    Some(Www {
        asked,
        progress,
        landed,
        spawned,
        refused,
        newest: reads.is_some_and(|r| r == filler),
    })
}

/// cod4-handshake.md 11.
#[test]
fn cod4_live_www_redirect_fetches_over_http_and_joins() {
    let Some(w) = live_www(&[], &[], &[]) else {
        return;
    };
    assert_eq!(w.asked, ["/mods/test/z_test.iwd", "/mods/test/mod.ff"]);
    for (got, want) in &w.landed {
        assert!(got.as_ref() == Some(want), "a file did not land whole");
    }
    for (name, (_, want)) in ["mods/test/z_test.iwd", "mods/test/mod.ff"]
        .iter()
        .zip(&w.landed)
    {
        let full = DownloadProgress {
            file: name.to_string(),
            bytes: want.len() as u64,
            total: want.len() as u64,
        };
        assert!(w.progress.contains(&Some(full)), "{:?}", w.progress);
    }
    assert_eq!(w.progress.last(), Some(&None));
    assert!(w.spawned.is_some());
}

/// The file would be asked for again on each gamestate.
#[test]
fn cod4_live_a_folder_that_takes_no_file_ends_the_join() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("mods"), b"a file, no folder").unwrap();
    let Some(w) = live_www_into(home.path(), 0, &[], &[], &[], &[]) else {
        return;
    };
    let why = w.refused.expect("the join went on");
    assert!(why.contains("Cannot write mods/test/z_test.iwd: "), "{why}");
    assert!(w.asked.is_empty(), "{:?}", w.asked);
}

/// The updated file lands beside the old iwd.
#[test]
fn cod4_live_an_updated_mod_iwd_wins_over_the_old_one() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    link_dirs(install.root(), home.path(), &["main", "zone"]);
    for version in [0, 1] {
        let w = live_www_into(home.path(), version, &[], &[], &[], &[]).unwrap();
        assert!(w.spawned.is_some(), "{:?}", w.refused);
        assert!(w.newest, "version {version}: another iwd's file was read");
        let iwds = std::fs::read_dir(home.path().join("mods/test")).unwrap();
        let iwds = iwds.flatten().map(|e| e.path());
        let iwds = iwds.filter(|p| p.extension().is_some_and(|e| e == "iwd"));
        assert_eq!(iwds.count(), version as usize + 1);
    }
}

/// `wwwdl fail`: the server sends the gamestate again (0x816fc72).
#[test]
fn cod4_live_www_failure_falls_back_to_udp() {
    let Some(w) = live_www(&[], &["/mods/test/z_test.iwd"], &[]) else {
        return;
    };
    assert_eq!(w.asked, ["/mods/test/z_test.iwd", "/mods/test/mod.ff"]);
    for (got, want) in &w.landed {
        assert!(got.as_ref() == Some(want), "a file did not land whole");
    }
    assert!(w.spawned.is_some());
}

/// `sv_wwwDlDisconnected`: `wwwdl ack` and `wwwdl bbl8r`, and the server drops us.
#[test]
fn cod4_live_disconnected_www_reconnects_after_each_file() {
    let home = tempfile::tempdir().unwrap();
    let sets = [("sv_wwwDlDisconnected", "1")];
    let guns = [
        "ak47_acog_mp",
        "ak47_gl_mp",
        "ak47_reflex_mp",
        "ak47_silencer_mp",
        "ak74u_acog_mp",
        "ak74u_mp",
        "ak74u_reflex_mp",
        "ak74u_silencer_mp",
        "aw50_acog_mp",
        "aw50_mp",
        "barrett_acog_mp",
        "barrett_mp",
        "beretta_mp",
        "beretta_silencer_mp",
        "colt45_mp",
    ];
    let Some(w) = live_www_into(home.path(), 0, &guns, &sets, &[], &[]) else {
        return;
    };
    assert!(w.refused.is_none(), "{:?}", w.refused);
    assert_eq!(
        w.asked.len(),
        guns.len() + 2,
        "a fetch a file: {:?}",
        w.asked
    );
    for (got, want) in &w.landed {
        assert!(got.as_ref() == Some(want), "a file did not land whole");
    }
    assert!(w.spawned.is_some());

    // A longer list: the reconnects share one join's budget.
    let install = vcod_cod4::testing::cod4_install().unwrap();
    let stock = install.open_iwds().unwrap().list_prefix("weapons/mp/");
    let many: Vec<&str> = (stock.iter().take(66))
        .map(|p| &p["weapons/mp/".len()..])
        .collect();
    let home = tempfile::tempdir().unwrap();
    let w = live_www_into(home.path(), 0, &many, &sets, &[], &[]).unwrap();
    let why = w.refused.expect("a 65th file");
    assert!(why.contains("64 files and 4 GiB"), "{why}");
    assert_eq!(w.asked.len(), 64);
}

/// 1.7 keeps the long file and fetches it again on every gamestate.
#[test]
fn cod4_live_www_file_past_its_size_falls_back_to_udp() {
    let Some(w) = live_www(&[], &[], &["/mods/test/mod.ff"]) else {
        return;
    };
    assert_eq!(w.asked, ["/mods/test/z_test.iwd", "/mods/test/mod.ff"]);
    for (got, want) in &w.landed {
        assert!(got.as_ref() == Some(want), "a file did not land whole");
    }
    assert!(w.spawned.is_some(), "{:?}", w.refused);
}
