//! `G_MoverPush` lists a player only when its trace names the pusher
//! (`client-probes/probe_pushcand`, cod11-movers.md 12.5). Both clients replay
//! the capture's cmds, one packet a cmd, in the order of the sends' wall clocks
//! (`CMDS`' `w=`): which of a stalled pair moves first depends on it. A
//! spectator joins first, which on 1.1 keeps `StuckInClient` off; on 1.5b and
//! UO ours draws each push's jitter from the seed recovered off the capture
//! (`Server::pin_stuck_rand`, player-clip doc 13.4).

use crate::common;

use common::{Lobby, ProbeHold, holding};
use vcod_common::net::NetEvent;

const MAP: &str = "mp_carentan";
const FIXTURE: &str = "tests/fixtures/movers/mp_carentan-dm-pushcand.txt";
const FIXTURE_15: &str = "tests/fixtures/movers/mp_carentan-dm-pushcand-1.5.txt";
const FIXTURE_UO: &str = "tests/fixtures/movers/mp_carentan-dm-pushcand-uo.txt";

/// The spectator joined this long before the first allied client.
const SPECTATOR_AHEAD_MS: i64 = 2000;
/// The capture's allied clients, slots 1 and 2.
const WHO: [&str; 2] = ["p1", "p2"];

/// Every logged origin, `tag slot (x, y, z)`, the slab's as slot `bz`, the
/// frame tags with their level times.
fn rows<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<String> {
    lines
        .filter_map(|l| l.find("PROBE ").map(|i| l[i + 6..].trim_end()))
        .filter(|l| {
            l.splitn(3, ' ')
                .nth(2)
                .is_some_and(|at| at.starts_with('('))
        })
        .map(str::to_string)
        .collect()
}

/// The glibc `srand` seed of the capture's server and the `rand()` draws
/// before its first `StuckInClient` push, recovered off the `RIDE` lines
/// (player-clip doc 13.4); 1.1's spectator keeps the push off.
fn stuck_seed(fixture: &str) -> Option<(u32, usize)> {
    match fixture {
        FIXTURE_15 => Some((428, 8)),
        FIXTURE_UO => Some((439, 8)),
        _ => None,
    }
}

struct Ours {
    log: Vec<String>,
    /// Each allied client's first snapshot time.
    first: [Option<i32>; 2],
}

/// The probe on ours: the spectator, then both allied clients joined so
/// their first snapshots fall on retail's, `late` starting each that much
/// earlier.
fn run_once(
    fs: std::rc::Rc<vcod_common::pk3::Pk3Fs>,
    retail: &str,
    seed: Option<(u32, usize)>,
    late: [i64; 2],
) -> Ours {
    let p = vcod_server::server::install_protocol(&fs);
    let (sv, now) = common::Boot {
        proto: Some(p),
        script: Some(include_str!(
            "../../gsc/tests/fixtures/semantics/client-probes/probe_pushcand.gsc"
        )),
        prep: Some(&|sv: &mut vcod_server::Server| {
            if let Some((seed, skip)) = seed {
                sv.pin_stuck_rand(seed, skip);
            }
        }),
        ..common::Boot::new(MAP, "probe_pushcand")
    }
    .start(fs);

    let mut holds: [ProbeHold; 2] = WHO.map(|who| ProbeHold {
        base: Some([0.0; 3]),
        framed: true,
        times: common::Cmds::parse(retail, who).times(),
        ran: common::Cmds::parse(retail, who).ran(),
        ..Default::default()
    });
    // Each client's cmd times to the wall clock of their sends.
    let walls: [std::collections::BTreeMap<i32, u64>; 2] = WHO.map(|who| {
        common::Cmds::parse(retail, who)
            .walls()
            .into_iter()
            .collect()
    });
    let starts: [i64; 2] = std::array::from_fn(|i| {
        holds[i].ran.first().expect("the capture's CMDS lines").0 as i64
            - common::FIRST_SNAP_AFTER_JOIN_MS
            - late[i]
    });
    let spec_start = starts[0] - SPECTATOR_AHEAD_MS;
    let mut l = Lobby::new(sv, now);
    // Each client's peer index, once it has joined: they are added in the order they start.
    let mut joined = [None::<usize>; 3];
    let teams = ["spectator", "allies", "allies"];
    let mut first = [None; 2];
    l.run_until_done(3000, |l| {
        let t = l.sv.game_time_ms() as i64;
        for (k, start) in [spec_start, starts[0], starts[1]].into_iter().enumerate() {
            if joined[k].is_none() && t >= start {
                joined[k] = Some(l.add(teams[k], "m1carbine_mp"));
            }
        }
        // The spectator's frame, then the allied clients' cmds one packet
        // each, in the order of their times.
        if let Some(k) = joined[0] {
            let cl = &mut l.peers[k].cl;
            cl.send_frame(&holding(cl));
        }
        let mut cmds = Vec::new();
        for i in 0..2 {
            let Some(k) = joined[i + 1] else {
                continue;
            };
            let peer = &mut l.peers[k];
            let live = peer
                .cl
                .snapshots()
                .newest()
                .is_some_and(|s| s.ps.field_i32(p, "pm_type") <= 1);
            if live {
                cmds.extend(holds[i].cmds(&peer.cl, 0).into_iter().map(|c| {
                    let wall = walls[i].get(&c.server_time).copied().unwrap_or(u64::MAX);
                    (wall, c.server_time, i, k, c)
                }));
            } else if let Some(c) = peer.cl.send_frame(&holding(&peer.cl)) {
                holds[i].last = c.server_time;
            }
        }
        // Captured cmds in the order retail read them, any other after.
        cmds.sort_by_key(|c| (c.0, c.1, c.2));
        let order: Vec<usize> = joined.iter().flatten().copied().collect();
        let events = l.step_read(&order, cmds.into_iter().map(|c| (c.3, c.4)));
        for (k, events) in events.into_iter().enumerate() {
            for e in events {
                if let NetEvent::Dropped(r) = e {
                    panic!("client {k} dropped: {r}");
                }
            }
        }
        for i in 0..2 {
            if let Some(k) = joined[i + 1]
                && let Some(s) = l.peers[k].cl.snapshots().newest()
            {
                first[i].get_or_insert(s.server_time.raw());
            }
        }
    });
    let sv = l.sv;
    assert_eq!(sv.script_aborts(), Vec::<String>::new());
    Ours {
        log: sv.script_log().to_vec(),
        first,
    }
}

/// Runs the probe on ours under `fs`'s protocol and diffs every logged
/// origin with `fixture`'s.
fn check(fs: fn() -> Option<vcod_common::pk3::Pk3Fs>, fixture: &str) {
    let Some(first_fs) = fs() else {
        eprintln!("no install of this version under COD_DIR: skipping");
        return;
    };
    let retail_text = std::fs::read_to_string(fixture).unwrap();
    let fs = std::rc::Rc::new(first_fs);
    let want: [i32; 2] = WHO.map(|who| common::Cmds::parse(&retail_text, who).ran()[0].0);
    let guess = common::join_guess(vcod_server::server::install_protocol(&fs));
    // A join that took a frame more or less than retail's runs again,
    // shifted by the difference.
    let ours = common::aligned([guess; 2], |late| {
        let ours = run_once(fs.clone(), &retail_text, stuck_seed(fixture), late);
        if ours.first.iter().zip(want).all(|(f, w)| *f == Some(w)) {
            return Ok(ours);
        }
        Err(std::array::from_fn(|i| {
            late[i] + ours.first[i].map_or(0, |f| (f - want[i]) as i64)
        }))
    });
    assert!(
        ours.log.iter().any(|l| l.contains("PROBE done")),
        "the probe never finished on ours"
    );
    let ours = rows(ours.log.iter().map(String::as_str));
    let retail = rows(retail_text.lines());
    assert!(retail.len() > 50, "the fixture has no rows");
    assert_eq!(ours, retail, "\nours:\n{}", ours.join("\n"));
}

#[test]
fn a_push_lists_only_players_its_trace_names_the_pusher_for() {
    check(vcod_common::testing::game_fs_11, FIXTURE);
}

#[test]
fn a_push_lists_only_players_its_trace_names_the_pusher_for_on_15() {
    check(vcod_common::testing::game_fs_15, FIXTURE_15);
}

#[test]
fn a_push_lists_only_players_its_trace_names_the_pusher_for_on_uo() {
    check(vcod_common::testing::uo_fs, FIXTURE_UO);
}
