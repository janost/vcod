//! What the guard posts' builds cost, per objective and band: wall ms and
//! user-space instructions (the least of three), the traces each runs, and a digest of the posts
//! it makes (`Server::test_post_build_times`), on 1.1's mp_carentan `sd`,
//! UO's mp_foy `ctf` and mp_rhinevalley `dom`, CoD2's mp_toujane `sd` and
//! CoD4's mp_crash `sd`. A measurement, not a gate: it asserts only that
//! it timed builds. Each test returns early without its install.
//! `cargo test --release -p vcod-server --test server -- --ignored --nocapture --test-threads 1 cover_build::`.

use crate::common;
use std::rc::Rc;
use std::time::{Duration, Instant};

const FRAME: Duration = Duration::from_millis(50);

/// Ticks a match runs before the builds are timed: long enough for a
/// bomb to go down in `sd`, whose ring is a new anchor.
const TICKS: usize = 2400;

type Build = (String, f64, u64, u64, usize, u64);

/// Prints `rounds` of `builds`, the least ms of each, and returns the count.
fn report(game: &str, map: &str, gametype: &str, rounds: Vec<Vec<Build>>) -> usize {
    let Some(first) = rounds.first() else {
        return 0;
    };
    for (i, (name, _, _, traces, posts, digest)) in first.iter().enumerate() {
        let ms = rounds.iter().map(|r| r[i].1).fold(f64::INFINITY, f64::min);
        let insns = rounds.iter().map(|r| r[i].2).min().unwrap_or(0) as f64 / 1e6;
        eprintln!(
            "cover_build {game} {map} {gametype} {name}: {ms:.2} ms, {insns:.1} M insns, \
             {traces} traces, {posts} posts, digest {digest:016x}"
        );
    }
    first.len()
}

fn cod1(fs: vcod_common::pk3::Pk3Fs, uo: bool, map: &str, gametype: &str) -> usize {
    let cfg = vcod_server::ServerConfig {
        max_clients: 10,
        bots: 8,
        bots_shoot: false,
        ..common::cfg(map, gametype)
    };
    let (mut sv, mut now) = common::Boot {
        proto: Some(match uo {
            true => &vcod_common::net::protocol::PROTOCOL_V22,
            false => &vcod_common::net::protocol::PROTOCOL_V1,
        }),
        cvars: &[("sv_pure", "0")],
        prep: Some(&|sv: &mut vcod_server::Server| sv.test_seed_rng(7)),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    for _ in 0..TICKS {
        now += FRAME;
        sv.tick(now);
    }
    let rounds = (0..3).map(|_| sv.test_post_build_times()).collect();
    report(if uo { "uo" } else { "11" }, map, gametype, rounds)
}

#[test]
#[ignore = "tool: builds a nav graph and runs a match; COD_DIR at a 1.1 install"]
fn cover_build_11() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    assert!(cod1(fs, false, "mp_carentan", "sd") > 0);
}

#[test]
#[ignore = "tool: builds nav graphs and runs matches; COD_DIR at a UO install"]
fn cover_build_uo() {
    if vcod_common::testing::uo_fs().is_none() {
        return;
    }
    for (map, gt) in [("mp_foy", "ctf"), ("mp_rhinevalley", "dom")] {
        assert!(cod1(vcod_common::testing::uo_fs().unwrap(), true, map, gt) > 0);
    }
}

#[test]
#[ignore = "tool: builds a nav graph and runs a match; needs COD2_DIR"]
fn cover_build_cod2() {
    use vcod_server::cod2::{Cod2Config, Cod2Server};
    vcod_server::nav::testing::keep_graphs();
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut now = Instant::now();
    let cfg = Cod2Config {
        map: "mp_toujane".into(),
        gametype: "sd".into(),
        hostname: "vcod test".into(),
        max_clients: 12,
        gametype_script: None,
    };
    let mut sv = Cod2Server::new(cfg, 3, now);
    sv.load(Some(Rc::new(fs))).expect("load the level");
    sv.add_peaceful_bots(10);
    sv.bots_mut().unwrap().wait_for_graph();
    for _ in 0..TICKS {
        now += FRAME;
        sv.drain_console(now);
        sv.tick_frames(now, 1);
        sv.take_outgoing();
    }
    let rounds = (0..3).map(|_| sv.test_post_build_times()).collect();
    assert!(report("cod2", "mp_toujane", "sd", rounds) > 0);
}

#[test]
#[ignore = "tool: builds a nav graph and runs a match; needs COD4_DIR"]
fn cover_build_cod4() {
    use vcod_server::cod4::{Cod4Config, Cod4Game, Cod4Server};
    use vcod_server::engine::GameModule;
    vcod_server::nav::testing::keep_graphs();
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let mut now = Instant::now();
    let cfg = Cod4Config {
        map: "mp_crash".into(),
        gametype: "sd".into(),
        hostname: "vcod test".into(),
        max_clients: 12,
    };
    let mut sv = Cod4Server::new(cfg, 3);
    sv.load(Some(&install)).expect("load the level");
    sv.add_peaceful_bots(10);
    sv.bots_mut().unwrap().wait_for_graph();
    for _ in 0..TICKS {
        now += FRAME;
        Cod4Game::drain_console(&mut sv, now);
        sv.tick_frames(now, 1);
        sv.take_outgoing();
    }
    let rounds = (0..3).map(|_| sv.test_post_build_times()).collect();
    assert!(report("cod4", "mp_crash", "sd", rounds) > 0);
}
