//! Two gunners in each other's arc against retail's
//! (`client-probes/probe_gunduel`, cod11-turrets.md 13.10): one sweeps his gun
//! under the other's fire, the roles swap, then both fire and every hit kills.
//! Each hit logs its point and a grid of `bulletTrace`s, which reads the pose
//! the round met.

use crate::common;

use std::collections::BTreeMap;
use vcod_common::net::msg::UserCmd;

const SCRIPT: &str =
    include_str!("../../gsc/tests/fixtures/semantics/client-probes/probe_gunduel.gsc");

/// The two clients' names in the capture's `CMDS` lines, in slot order.
const WHO: [&str; 2] = ["allies", "axis"];

/// One retail capture and the join times its recipe gave: server time
/// before ours' allied client connects, and how long after it the axis one
/// does.
struct Case {
    fixture: &'static str,
    join_ms: i64,
    late_ms: i64,
}

/// A `PROBE spawnat` row's spawn point and angles for entity `num`.
fn spawn_at(fixture: &str, num: usize) -> Option<([f32; 3], [f32; 3])> {
    let l = fixture
        .lines()
        .filter_map(|l| l.strip_prefix("PROBE spawnat "))
        .find(|l| l.split(' ').next() == Some(&num.to_string()))?;
    let v: Vec<f32> = l.split(' ').skip(1).map(|t| t.parse().unwrap()).collect();
    Some(([v[0], v[1], v[2]], [v[3], v[4], v[5]]))
}

fn ours(fs: vcod_common::pk3::Pk3Fs, c: &Case) -> Vec<String> {
    let proto = vcod_server::server::install_protocol(&fs);
    let map = "mp_carentan";
    // The bodies and gear retail's character scripts drew. 1.5's and UO's scripts attach
    // every one with ignoreCollision (`_utility_mp::attachFromArray`).
    let flagged =
        proto.transport.version != vcod_common::net::protocol::PROTOCOL_V1.transport.version;
    let models = |sv: &mut vcod_server::Server| {
        for l in c
            .fixture
            .lines()
            .filter_map(|l| l.strip_prefix("PROBE models "))
        {
            let mut t = l.split(' ');
            let num = t.next().expect("an entity number");
            let key = format!("probe_model_{num}");
            sv.set_cvar(&key, t.next().expect("a body"));
            if flagged {
                sv.set_cvar(&format!("{key}_ic"), "1");
            }
            for (i, m) in t.enumerate() {
                sv.set_cvar(&format!("{key}_{i}"), m);
            }
        }
    };
    let (mut sv, mut now) = common::Boot {
        proto: Some(proto),
        script: Some(SCRIPT),
        prep: Some(&models),
        ..common::Boot::new(map, "probe_gunduel")
    }
    .start(fs);
    let pin = |num: usize| spawn_at(c.fixture, num).map(Some).into_iter().collect();
    sv.pin_spawns(vec![pin(0), pin(1)]);
    common::run_alone(&mut sv, &mut now, c.join_ms);
    let client = |k: usize| {
        let cmds = common::Cmds::parse(c.fixture, WHO[k]);
        let hold = common::ProbeHold {
            aim: true,
            framed: true,
            times: cmds.times(),
            ran: cmds.ran(),
            ..Default::default()
        };
        (hold, cmds.inputs())
    };
    let mut l = common::Lobby::new(sv, now);
    let first = l.add("allies", "m1carbine_mp");
    (l.peers[first].hold, l.peers[first].pressed) = client(first);
    // Each cmd's place in retail's read order, keyed by slot and
    // `serverTime`.
    let read: std::collections::HashMap<(usize, i32), usize> = common::cmds_read(c.fixture, &WHO)
        .into_iter()
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect();
    let mut i = 0;
    l.run_until_done(4000, |l| {
        if l.peers.len() == 1 && i * common::FRAME_MS >= c.late_ms {
            let late = l.add("axis", "kar98k_mp");
            (l.peers[late].hold, l.peers[late].pressed) = client(late);
        }
        i += 1;
        let sent: Vec<_> = l.peers.iter_mut().map(common::Peer::probe_cmds).collect();
        let mut batch: Vec<(usize, UserCmd)> = (sent.iter().enumerate())
            .flat_map(|(k, cmds)| cmds.iter().flatten().map(move |c| (k, *c)))
            .collect();
        if !batch.is_empty()
            && batch
                .iter()
                .all(|(k, c)| read.contains_key(&(*k, c.server_time)))
        {
            // One cmd a packet, in the order retail read them.
            batch.sort_by_key(|(k, c)| read[&(*k, c.server_time)]);
            l.step_read(&[], batch);
        } else {
            for (p, cmds) in l.peers.iter_mut().zip(sent) {
                if let Some(cmds) = cmds {
                    p.cl.send_cmds(&cmds);
                }
            }
            l.step(None);
        }
    });
    l.sv.script_log().to_vec()
}

fn probe_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    lines
        .into_iter()
        .map(str::trim)
        .filter(|l| l.starts_with("PROBE"))
        .map(str::to_string)
        .collect()
}

/// `fine1`'s `<int>:<thousandths>:<millionths of a thousandth>`.
fn fine(c: &str) -> f64 {
    let neg = c.starts_with('-');
    let mut t = c.trim_start_matches('-').split(':');
    let n: f64 = t.next().unwrap().parse().unwrap();
    let m: f64 = t.next().unwrap().parse().unwrap();
    let r: f64 = t.next().unwrap().parse().unwrap();
    let v = n + m / 1000.0 + r / 1e9;
    if neg { -v } else { v }
}

fn fine3(v: &str) -> [f64; 3] {
    let p: Vec<f64> = v.split(',').map(fine).collect();
    [p[0], p[1], p[2]]
}

/// A hit's location, damage, point and direction.
type Hit = (String, String, [f64; 3], [f64; 3]);

/// Every `PROBE hit` keyed `(time, victim, attacker)`.
fn hits(lines: &[String]) -> BTreeMap<(i32, u32, i32), Hit> {
    let mut out = BTreeMap::new();
    for l in lines {
        let Some(r) = l.strip_prefix("PROBE hit ") else {
            continue;
        };
        let t: Vec<&str> = r.split(' ').collect();
        out.insert(
            (
                t[0].parse().unwrap(),
                t[1].parse().unwrap(),
                t[2].parse().unwrap(),
            ),
            (t[3].into(), t[4].into(), fine3(t[5]), fine3(t[6])),
        );
    }
    out
}

/// Every `PROBE grid` row keyed `(time, victim, row)`.
fn grids(lines: &[String]) -> BTreeMap<(i32, u32, i32), Vec<Option<f64>>> {
    let mut out = BTreeMap::new();
    for l in lines {
        let Some(r) = l.strip_prefix("PROBE grid ") else {
            continue;
        };
        let t: Vec<&str> = r.split(' ').collect();
        let cells = t[3..]
            .iter()
            .map(|c| (*c != "-").then(|| fine(c)))
            .collect();
        out.insert(
            (
                t[0].parse().unwrap(),
                t[1].parse().unwrap(),
                t[2].parse().unwrap(),
            ),
            cells,
        );
    }
    out
}

/// Every `PROBE at` origin keyed `(time, entity)`.
fn origins(lines: &[String]) -> BTreeMap<(i32, u32), [f64; 3]> {
    let mut out = BTreeMap::new();
    for l in lines {
        let Some(r) = l.strip_prefix("PROBE at ") else {
            continue;
        };
        let t: Vec<&str> = r.split(' ').collect();
        out.insert((t[0].parse().unwrap(), t[1].parse().unwrap()), fine3(t[2]));
    }
    out
}

fn off3(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f64::max)
}

/// Rows a gate tolerates, each with the research section that explains it:
/// the hit points and grid cells on `victim` from `from` to `to` ms.
struct Gap {
    victim: u32,
    from: i32,
    to: i32,
    why: &'static str,
}

fn check(fs: Option<vcod_common::pk3::Pk3Fs>, c: &Case, near: Near, gaps: &[Gap]) {
    let Some(fs) = fs else { return };
    let retail = probe_lines(c.fixture.lines());
    let ours = ours(fs, c);
    let ours = probe_lines(ours.iter().map(String::as_str));
    let fixed = |l: &[String]| -> Vec<String> {
        l.iter()
            .filter(|l| {
                ["PROBE gun ", "PROBE site ", "PROBE player ", "PROBE phase "]
                    .iter()
                    .any(|p| l.starts_with(p))
            })
            .cloned()
            .collect()
    };
    assert_eq!(
        fixed(&retail),
        fixed(&ours),
        "the guns, the site and the phases"
    );
    let mut bad = Vec::new();
    // Each gap's worst row, which must stay past the bound.
    let mut gap_off = vec![0.0f64; gaps.len()];
    let mut gapped = |t: i32, v: u32, d: f64| -> bool {
        let Some(k) = gaps
            .iter()
            .position(|g| g.victim == v && (g.from..=g.to).contains(&t))
        else {
            return false;
        };
        gap_off[k] = gap_off[k].max(d);
        true
    };

    let (ro, oo) = (origins(&retail), origins(&ours));
    assert_eq!(
        ro.keys().collect::<Vec<_>>(),
        oo.keys().collect::<Vec<_>>(),
        "the origin rows"
    );
    for (k, r) in &ro {
        let d = off3(*r, oo[k]);
        if d > near.origin {
            bad.push(format!("origin {k:?}: retail {r:?} ours {:?}", oo[k]));
        }
    }

    // When, on whom and by whom each round struck: a gunner a lower slot's
    // round kills fires nothing on his own turn (turrets doc 13.10).
    let (rh, oh) = (hits(&retail), hits(&ours));
    assert_eq!(
        rh.keys().collect::<Vec<_>>(),
        oh.keys().collect::<Vec<_>>(),
        "the hits: when, on whom, by whom"
    );
    for (k, r) in &rh {
        let o = &oh[k];
        assert_eq!((&r.0, &r.1), (&o.0, &o.1), "hit {k:?}: location and damage");
        let dd = off3(r.3, o.3);
        if dd > near.dir {
            bad.push(format!(
                "hit {k:?} direction: retail {:?} ours {:?}",
                r.3, o.3
            ));
        }
        let d = off3(r.2, o.2);
        if d > near.point && !gapped(k.0, k.1, d) {
            bad.push(format!(
                "hit {k:?}: retail {:?} ours {:?} off {d}",
                r.2, o.2
            ));
        }
    }

    let (rg, og) = (grids(&retail), grids(&ours));
    assert_eq!(
        rg.keys().collect::<Vec<_>>(),
        og.keys().collect::<Vec<_>>(),
        "the grid rows"
    );
    for (k, r) in &rg {
        let o = &og[k];
        let d = r
            .iter()
            .zip(o)
            .map(|(r, o)| match (r, o) {
                (Some(r), Some(o)) => (r - o).abs(),
                (None, None) => 0.0,
                _ => f64::INFINITY,
            })
            .fold(0.0, f64::max);
        if d > near.cell && !gapped(k.0, k.1, d) {
            bad.push(format!("grid {k:?}:\n  retail {r:?}\n  ours   {o:?}"));
        }
    }
    for (g, off) in gaps.iter().zip(&gap_off) {
        if *off <= near.point.max(near.cell) {
            bad.push(format!(
                "gap on {} {}..{} reads retail's now ({off}): drop it ({})",
                g.victim, g.from, g.to, g.why
            ));
        }
    }
    assert!(bad.is_empty(), "off retail's:\n{}", bad.join("\n"));
}

/// How far a row may sit from retail's.
#[derive(Clone, Copy)]
struct Near {
    origin: f64,
    point: f64,
    dir: f64,
    cell: f64,
}

/// One float step at 1024..2048, where both guns' gunners stand, and the
/// millionth of a thousandth `fine1` prints to: the origins and points
/// ours reads off retail's (cod11-turrets.md 13.10).
const STEP: f64 = 1.0 / 8192.0 + 0.000001;

/// 1.5b and UO: origins to the step, points to two (the hit trace's
/// turned normal and fraction each round once), directions as retail
/// prints them, and grid cells within the 0.0011 the turn phases read.
const NEAR_15: Near = Near {
    origin: STEP,
    point: 2.0 * STEP,
    dir: 0.000001,
    cell: 0.0011,
};

#[test]
fn two_gunners_in_each_others_arc_match_retail() {
    let c = Case {
        fixture: include_str!("fixtures/gunduel/mp_carentan-gunduel.txt"),
        join_ms: 8500,
        late_ms: 3050,
    };
    check(vcod_common::testing::game_fs_11(), &c, NEAR_15, &[]);
}

#[test]
fn two_gunners_in_each_others_arc_match_15b() {
    let c = Case {
        fixture: include_str!("fixtures/gunduel/mp_carentan-gunduel-1.5.txt"),
        join_ms: 7800,
        late_ms: 3100,
    };
    check(vcod_common::testing::game_fs_15(), &c, NEAR_15, &[]);
}

#[test]
fn two_gunners_in_each_others_arc_match_uo() {
    let c = Case {
        fixture: include_str!("fixtures/gunduel/mp_carentan-gunduel-uo.txt"),
        join_ms: 8700,
        late_ms: 3100,
    };
    check(vcod_common::testing::uo_fs(), &c, NEAR_15, &[]);
}
