//! A `vcod_cod4::net::conn` client fetches a mod's iwd and mod.ff from a
//! bare level over `svc_download` and joins after the gamestate `donedl`
//! brings (cod4-handshake.md 11): temp directories only, generated files.

use super::*;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::time::Duration;
use vcod_cod4::net::conn::{Conn, Cp, Join};
use vcod_cod4::net::download::{DownloadEvent, DownloadMsg, Downloads, Wanted, iwd_file_checksum};
use vcod_cod4::net::parse::Op;
use vcod_common::game_dir::Home;

/// What the client saw.
#[derive(Default)]
struct Seen {
    events: Vec<DownloadEvent>,
    blocks: usize,
    gamestates: usize,
    snapshots: usize,
}

/// A server install at `base` holding `mods/test/z_test.iwd` and
/// `mods/test/mod.ff`; a client fetches `wanted` into `home`, then moves.
fn fetch(base: &Path, home: &Path, wanted: Vec<Wanted>, sets: &[(&str, &str)]) -> Seen {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_nonblocking(true).unwrap();
    let addr = sock.local_addr().unwrap();
    let home = home.to_path_buf();
    let client = std::thread::spawn(move || {
        let mut conn = Conn::join(
            addr,
            Join {
                cp: Cp::Bare,
                ..Join::default()
            },
        )
        .unwrap();
        let mut seen = Seen::default();
        let mut dls: Option<Downloads> = None;
        let mut wanted = Some(wanted);
        let mut waiting = false;
        let end = Instant::now() + Duration::from_secs(60);
        while Instant::now() < end && seen.snapshots < 10 {
            let busy = waiting || dls.as_ref().is_some_and(|d| !d.is_done());
            let cmds = match (&conn.client.gamestate, busy) {
                (Some(_), false) => {
                    conn.cgame_up().unwrap();
                    let snap = conn
                        .client
                        .snapshots
                        .last()
                        .map_or(0, |s| s.server_time.raw());
                    vec![UserCmd {
                        server_time: (snap + 10).max(conn.last_cmd().server_time + 1),
                        ..UserCmd::default()
                    }]
                }
                _ => Vec::new(),
            };
            conn.send(&cmds, None).unwrap();
            for got in conn
                .poll(Instant::now() + Duration::from_millis(20))
                .unwrap()
            {
                for op in &got.parsed.ops {
                    let events = match op {
                        Op::Gamestate => {
                            seen.gamestates += 1;
                            waiting = false;
                            match wanted.take() {
                                Some(w) => {
                                    // No number: `atoi` reads 0, so no redirect.
                                    conn.command(r#"userinfo "\rate\25000\cl_wwwDownload\off""#);
                                    let d = dls.insert(Downloads::new(&home, w));
                                    d.next_download()
                                }
                                None => Vec::new(),
                            }
                        }
                        Op::Download(m) => {
                            if matches!(m, DownloadMsg::Block { .. }) {
                                seen.blocks += 1;
                            }
                            dls.as_mut().map_or_else(Vec::new, |d| d.on_message(m))
                        }
                        Op::Snapshot(_) => {
                            seen.snapshots += 1;
                            Vec::new()
                        }
                        _ => Vec::new(),
                    };
                    for e in events {
                        match &e {
                            DownloadEvent::Command(c) if c == "donedl" => {
                                waiting = true;
                                conn.done_downloading();
                            }
                            DownloadEvent::Command(c) => {
                                conn.command(c.clone());
                            }
                            _ => {}
                        }
                        seen.events.push(e);
                    }
                }
            }
        }
        seen
    });
    let mut server = Cod4Server::new(
        Cod4Config {
            map: "mp_crash".into(),
            gametype: "war".into(),
            hostname: "vcod".into(),
            max_clients: 4,
        },
        7,
    );
    server.load(None).unwrap();
    server.game.install = Install::at(base).map(|i| i.with_fs_game(Some("mods/test")));
    for (k, v) in sets {
        server.game.cvars_mut().set(k, v);
    }
    let mut next = Instant::now();
    let mut buf = [0u8; 2048];
    while !client.is_finished() {
        vcod_common::net::recv_each(&sock, &mut buf, |d, from| {
            server.handle_packet(from, d, Instant::now());
            for (to, p) in server.take_outgoing() {
                sock.send_to(&p, to).unwrap();
            }
        });
        let now = Instant::now();
        if now >= next {
            server.tick_frames(now, 1);
            next += Duration::from_millis(FRAME_MS as u64);
            for (to, p) in server.take_outgoing() {
                sock.send_to(&p, to).unwrap();
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    client.join().unwrap()
}

/// The served install: an iwd of generated filler and a fastfile of bytes.
fn base() -> (tempfile::TempDir, Vec<u8>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("zone")).unwrap();
    std::fs::create_dir_all(dir.path().join("mods/test")).unwrap();
    let filler: Vec<u8> = (0..9000u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 24) as u8)
        .collect();
    let iwd = vcod_common::testing::pk3_with(&[("vcod/filler.bin", &filler)]);
    let ff: Vec<u8> = (0..3000u32).map(|i| (i * 7) as u8).collect();
    std::fs::write(dir.path().join("mods/test/z_test.iwd"), &iwd).unwrap();
    std::fs::write(dir.path().join("mods/test/mod.ff"), &ff).unwrap();
    (dir, iwd, ff)
}

fn wanted(base: &Path, ff: &[u8]) -> Vec<Wanted> {
    vec![
        Wanted {
            remote: "mods/test/z_test.iwd".into(),
            checksum: iwd_file_checksum(&base.join("mods/test/z_test.iwd")),
            size: None,
        },
        Wanted {
            remote: "mods/test/mod.ff".into(),
            checksum: None,
            size: Some(ff.len() as i64),
        },
    ]
}

#[test]
fn a_mod_downloads_and_the_client_joins_on_the_next_gamestate() {
    let (base, iwd, ff) = base();
    let home = tempfile::tempdir().unwrap();
    let www = [("sv_wwwDownload", "1"), ("sv_wwwBaseURL", "http:")];
    let seen = fetch(base.path(), home.path(), wanted(base.path(), &ff), &www);
    let finished: Vec<&PathBuf> = seen
        .events
        .iter()
        .filter_map(|e| match e {
            DownloadEvent::Finished(_, p, _) => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(finished.len(), 2, "{:?}", seen.events);
    assert_eq!(
        std::fs::read(home.path().join("mods/test/z_test.iwd")).unwrap(),
        iwd
    );
    assert_eq!(
        std::fs::read(home.path().join("mods/test/mod.ff")).unwrap(),
        ff
    );
    // Block 0..n of each file and the empty block past each.
    let want = iwd.len().div_ceil(2048) + 1 + ff.len().div_ceil(2048) + 1;
    assert_eq!(seen.blocks, want, "one send a block, no retransmit");
    assert_eq!(seen.gamestates, 2);
    assert!(seen.snapshots >= 10, "{} snapshots", seen.snapshots);
}

#[test]
fn a_server_without_downloads_refuses_with_retails_key() {
    let (base, _, ff) = base();
    let home = tempfile::tempdir().unwrap();
    let seen = fetch(
        base.path(),
        home.path(),
        wanted(base.path(), &ff),
        &[("sv_allowDownload", "0")],
    );
    assert_eq!(
        seen.events.last(),
        Some(&DownloadEvent::Failed(
            "EXE_AUTODL_SERVERDISABLED_PURE\x15mods/test/z_test.iwd".into()
        )),
        "{:?}",
        seen.events
    );
    assert!(!home.path().join("mods/test/z_test.iwd").exists());
}

/// The level still loads.
#[test]
fn an_unreadable_iwd_is_left_out_of_the_pure_lists() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("main");
    std::fs::create_dir(&main).unwrap();
    let iwd = vcod_common::testing::pk3_bytes();
    std::fs::write(main.join("good.iwd"), &iwd).unwrap();
    std::fs::write(main.join("bad.iwd"), b"no zip").unwrap();
    let lists = pure_lists(&Home::from(root.path()).layer("main"), 7).unwrap();
    assert_eq!(lists.names, ["good"]);
    assert_eq!((lists.sums.len(), lists.keyed.len()), (1, 1));
}

/// Images and sounds are never read here, so a client has no other way to learn of their iwd.
#[test]
fn a_mods_and_a_maps_unread_iwds_are_offered() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("zone")).unwrap();
    for file in [
        "main/iw_00",
        "main/iw_01",
        "mods/t/a_art",
        "mods/t/z_scripts",
        "usermaps/mp_x/mp_x",
        "usermaps/mp_y/mp_y",
    ] {
        let path = root.path().join(format!("{file}.iwd"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = vcod_common::testing::pk3_with(&[(&format!("{file}.gsc"), b"x")]);
        std::fs::write(path, bytes).unwrap();
    }
    let install = Install::at(root.path())
        .unwrap()
        .with_fs_game(Some("mods/t"));
    let iwds = install.with_map(Some("mp_x")).open_iwds().unwrap();
    for read in ["main/iw_01.gsc", "mods/t/z_scripts.gsc"] {
        assert!(iwds.read(read).is_some());
    }
    let names: Vec<String> = (referenced_iwds(&iwds, "mods/t", "mp_x").into_iter())
        .map(|(name, _)| name)
        .collect();
    let read = ["main/iw_01", "mods/t/z_scripts"];
    assert_eq!(names[..2], read);
    assert_eq!(names[2..], ["mods/t/a_art", "usermaps/mp_x/mp_x"]);
}
