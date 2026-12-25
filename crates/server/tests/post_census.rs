//! How today's guard posts cover the ways in, on the stock maps: per
//! objective, per way in, the posts that are hull down, corners, open and
//! blind against it (`bots::posts::classify`). A census, not a gate: it
//! asserts only that it counted objectives.
//!
//! Each objective is one the bots asked posts for in a short round (the
//! driver's own anchors, so the gametype's rules decide what counts). Needs
//! `COD_DIR`, 1.1 or a UO install, and returns early without it. Ignored by
//! default: it builds a nav graph per map and gametype. Run
//! `cargo test -p vcod-server --test server post_census -- --ignored --nocapture`.

use crate::common;
use std::rc::Rc;
use std::time::{Duration, Instant};

const FRAME: Duration = Duration::from_millis(50);

/// Ticks a round runs: past the match-start restart, long enough for both
/// sides to pick objectives.
const TICKS: usize = 600;

const STOCK_MAPS: [&str; 12] = [
    "mp_brecourt",
    "mp_carentan",
    "mp_chateau",
    "mp_dawnville",
    "mp_depot",
    "mp_harbor",
    "mp_hurtgen",
    "mp_pavlov",
    "mp_powcamp",
    "mp_railyard",
    "mp_rocket",
    "mp_ship",
];

const UO_MAPS: [&str; 19] = [
    "mp_arnhem",
    "mp_berlin",
    "mp_cassino",
    "mp_foy",
    "mp_italy",
    "mp_kharkov",
    "mp_kursk",
    "mp_ponyri",
    "mp_rhinevalley",
    "mp_sicily",
    "mp_uo_stanjel",
    "mp_peaks",
    "mp_streets",
    "mp_uo_carentan",
    "mp_uo_dawnville",
    "mp_uo_depot",
    "mp_uo_harbor",
    "mp_uo_hurtgen",
    "mp_uo_powcamp",
];

/// One objective: its map and gametype, centre, and per way in the counts of
/// hull down, corner, open and blind posts.
struct Line {
    map: &'static str,
    gametype: &'static str,
    at: [f32; 3],
    ways: Vec<[u32; 4]>,
}

fn census(
    fs: &Rc<vcod_common::pk3::Pk3Fs>,
    proto: &'static vcod_common::net::protocol::Cod1Wire,
    map: &'static str,
    gametype: &'static str,
) -> Vec<Line> {
    if fs.resolve_map(map).is_none() {
        eprintln!("{map}: not in the paks, skipped");
        return Vec::new();
    }
    let cfg = vcod_server::ServerConfig {
        bots: 4,
        bots_shoot: false,
        ..common::cfg(map, gametype)
    };
    let (mut sv, mut now): (vcod_server::Server, Instant) = common::Boot {
        proto: Some(proto),
        prep: Some(&|sv: &mut vcod_server::Server| sv.test_seed_rng(7)),
        ..common::Boot::on(cfg)
    }
    .start(fs.clone());
    for _ in 0..TICKS {
        now += FRAME;
        sv.tick(now);
    }
    sv.test_post_census()
        .into_iter()
        .map(|(at, ways)| Line {
            map,
            gametype,
            at,
            ways,
        })
        .collect()
}

/// Prints the lines and the totals; returns the objective count.
fn report(lines: &[Line]) -> usize {
    let (mut ways, mut hull, mut corner) = (0, 0, 0);
    let mut total = [0u32; 4];
    for l in lines {
        let per: Vec<String> = l
            .ways
            .iter()
            .map(|w| format!("{}/{}/{}/{}", w[0], w[1], w[2], w[3]))
            .collect();
        eprintln!(
            "{} {} at {:?}: {} ways (hull/corner/open/blind): {}",
            l.map,
            l.gametype,
            l.at.map(|v| v.round() as i32),
            l.ways.len(),
            per.join(" ")
        );
        for w in &l.ways {
            ways += 1;
            hull += (w[0] > 0) as usize;
            corner += (w[1] > 0) as usize;
            (0..4).for_each(|i| total[i] += w[i]);
        }
    }
    eprintln!(
        "{} objectives, {ways} ways in; posts hull/corner/open/blind {total:?}; \
         ways with a hull-down post {hull}, with a corner post {corner}",
        lines.len()
    );
    lines.len()
}

#[test]
#[ignore = "tool: builds a nav graph per stock map and gametype; run with --ignored and COD_DIR at a 1.1 install"]
fn post_census() {
    let Some(fs) = vcod_common::testing::stock_maps_fs().map(Rc::new) else {
        eprintln!("COD_DIR unset, or a UO install: skipping");
        return;
    };
    let proto = &vcod_common::net::protocol::PROTOCOL_V1;
    let mut lines = Vec::new();
    for map in STOCK_MAPS {
        for gametype in ["sd", "re"] {
            lines.extend(census(&fs, proto, map, gametype));
        }
    }
    assert!(report(&lines) > 0, "no objective counted");
}

#[test]
#[ignore = "tool: builds a nav graph per UO map and gametype; run with --ignored and COD_DIR at a UO install"]
fn post_census_uo() {
    let Some(fs) = vcod_common::testing::uo_fs().map(Rc::new) else {
        eprintln!("COD_DIR has no uo/: skipping");
        return;
    };
    let proto = &vcod_common::net::protocol::PROTOCOL_V22;
    let mut lines = Vec::new();
    for map in UO_MAPS {
        for gametype in ["sd", "re", "ctf", "dom", "hq", "bas"] {
            lines.extend(census(&fs, proto, map, gametype));
        }
    }
    assert!(report(&lines) > 0, "no objective counted");
}
