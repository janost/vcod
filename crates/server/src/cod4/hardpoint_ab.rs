//! The hardpoint flight captures (`play-1.7-hardpoint.txt`,
//! `play-1.7-heli-*.txt`; cod4-gsc.md 3.2) on ours: the probe gsc under
//! `crates/cod4/tests/fixtures/gsc/` flies planes and helicopters on fixed
//! paths with no script random draw. Ours loads the same file over the zones'
//! (`Cod4Server::set_script_overrides`), the probe joins in process on retail's
//! level clock, and each vehicle's wire state is compared at the same time past
//! its spawn, word for word.

use std::collections::{BTreeMap, VecDeque};
use std::time::Instant;

use vcod_cod4::net::delta::EntityState;

use super::test_harness::{Probe, Side, retail, run_frames, side, test_cfg};
use super::*;
use crate::game::cod4::vehicle::{ET_HELICOPTER, ET_PLANE};

/// The run's `srand` seed (`G_InitGame`), recovered off the probe's
/// challenge by `wire_ab::recover_game_seed` (cod4-combat.md 10.9).
const SEED: u32 = 1_936_999_990;

/// The probe gsc's directory, read over the zones' scripts.
static GSC: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../cod4/tests/fixtures/gsc/hardpoint_flight");

/// The fields of a plane or helicopter the comparison reads.
const FIELDS: &[&str] = &[
    "lerp.pos.trType",
    "lerp.pos.trBase[0]",
    "lerp.pos.trBase[1]",
    "lerp.pos.trBase[2]",
    "lerp.pos.trDelta[0]",
    "lerp.pos.trDelta[1]",
    "lerp.pos.trDelta[2]",
    "lerp.pos.trDuration",
    "lerp.apos.trType",
    "lerp.apos.trBase[0]",
    "lerp.apos.trBase[1]",
    "lerp.apos.trBase[2]",
    "lerp.u.vehicle.teamAndOwnerIndex",
    "lerp.u.vehicle.gunPitch",
    "lerp.u.vehicle.gunYaw",
    "lerp.u.vehicle.bodyPitch",
    "lerp.u.vehicle.bodyRoll",
    "un1.helicopterStage",
    "index",
    "un2",
    "weapon",
    "time2",
];

fn word(e: &EntityState, name: &str) -> Option<u32> {
    EntityState::table(e.etype())
        .iter()
        .find(|f| f.name == name)
        .map(|f| e.0[f.word()])
}

/// A field as a number: a float field's value, else the word.
fn value(e: &EntityState, name: &str) -> Option<f32> {
    let f = EntityState::table(e.etype())
        .iter()
        .find(|f| f.name == name)?;
    let w = e.0[f.word()];
    Some(if f.bits <= 0 {
        f32::from_bits(w)
    } else {
        w as f32
    })
}

/// Each vehicle of the run by its spawn order within its type (planes 0
/// and 1, helicopter 0): (time past its first snapshot, its state).
type Tracks = BTreeMap<(u32, usize), Vec<(i32, EntityState)>>;

fn tracks(s: &Side) -> Tracks {
    let mut order: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut first: BTreeMap<u32, i32> = BTreeMap::new();
    let mut out = Tracks::new();
    for f in &s.snaps {
        for e in f
            .entities
            .iter()
            .filter(|e| matches!(e.etype(), ET_PLANE | ET_HELICOPTER))
        {
            let nums = order.entry(e.etype()).or_default();
            if !nums.contains(&e.number()) {
                nums.push(e.number());
            }
            let k = nums.iter().position(|&n| n == e.number()).unwrap();
            let t0 = *first.entry(e.number()).or_insert(f.server_time.raw());
            out.entry((e.etype(), k))
                .or_default()
                .push(((f.server_time - t0).raw(), *e));
        }
    }
    out
}

/// The owner on ours under the probe gsc in `gsc` and the game seed
/// `seed`: joins on retail's clock, axis and the rifle class at its twin's
/// times, spawned on its twin's spot.
fn ours(
    install: &vcod_cod4::install::Install,
    r: &Side,
    gsc: &str,
    seed: u32,
) -> (Side, Vec<String>) {
    let cs0 = String::from_utf8_lossy(r.gs.configstring(0)).into_owned();
    let mut sv = Cod4Server::new(test_cfg("mp_crash", "war"), 7);
    for (k, v) in vcod_common::net::connectionless::info_pairs(&cs0) {
        if !matches!(k, "protocol" | "shortversion" | "fs_game") {
            sv.set_cvar(k, v);
        }
    }
    sv.set_cvar("sv_cheats", "1");
    sv.pin_game_seed(seed);
    sv.set_script_overrides(gsc.into());
    sv.load(Some(install)).unwrap();
    let spawn = r
        .snaps
        .iter()
        .find(|f| f.ps.get("pm_type") == Some(0) && f.ps.get("clientNum") == Some(0))
        .expect("the owner spawns");
    let yaw = spawn.ps.get_f32("viewangles[1]").unwrap_or(0.0);
    let origin = ["origin[0]", "origin[1]", "origin[2]"].map(|n| spawn.ps.get_f32(n).unwrap());
    let mut pins = vec![VecDeque::new(); crate::server::MAX_CLIENTS];
    pins[0].push_back(Some((origin, [0.0, yaw, 0.0])));
    sv.game.level.as_mut().unwrap().rt.host.spawn_pins =
        Some(std::rc::Rc::new(std::cell::RefCell::new(pins)));
    let first_snap = r.snaps[0].server_time;
    let mut probe = Probe::new(
        "owner",
        0,
        28961,
        first_snap.raw(),
        &[
            (1050, "mr {sid} 8 axis"),
            (2550, "mr {sid} 15 assault_mp,0"),
        ],
    );
    // To the capture's last snapshot and a frame.
    let run_ms = r.snaps.last().expect("snapshots").server_time + 50;
    run_frames(
        &mut sv,
        std::slice::from_mut(&mut probe),
        run_ms.raw(),
        &mut Instant::now(),
        &mut |_, _, _| {},
    );
    let aborts = sv.game.level.as_ref().unwrap().rt.aborts();
    (side(&probe.lines), aborts)
}

/// The largest difference of each [`FIELDS`] field between retail's
/// vehicles and ours at the same time past spawn, the rows ours lacks and
/// every row whose words differ.
fn compare(rt: &Tracks, ot: &Tracks) -> (Vec<String>, Vec<String>) {
    assert_eq!(
        rt.keys().collect::<Vec<_>>(),
        ot.keys().collect::<Vec<_>>(),
        "the vehicles"
    );
    let mut worst: BTreeMap<&str, (f32, String)> = BTreeMap::new();
    let mut missing = Vec::new();
    let mut unexplained = Vec::new();
    for (key, rows) in rt {
        let ours: BTreeMap<i32, &EntityState> = ot[key].iter().map(|(t, e)| (*t, e)).collect();
        for (t, re) in rows {
            let Some(oe) = ours.get(t) else {
                missing.push(format!("{key:?} +{t}"));
                continue;
            };
            for name in FIELDS {
                let (Some(a), Some(b)) = (value(re, name), value(oe, name)) else {
                    continue;
                };
                if word(re, name) == word(oe, name) {
                    continue;
                }
                let d = if name.contains("apos") || name.contains("gun") {
                    // An angle: the short way round.
                    (a - b).rem_euclid(360.0).min((b - a).rem_euclid(360.0))
                } else {
                    (a - b).abs()
                }
                .max(f32::MIN_POSITIVE);
                unexplained.push(format!("{key:?} +{t} {name}: retail {a} ours {b}"));
                let w = worst.entry(name).or_insert((0.0, String::new()));
                if d > w.0 {
                    *w = (d, format!("{key:?} +{t}: retail {a} ours {b}"));
                }
            }
        }
    }
    for (name, (d, at)) in &worst {
        eprintln!("{name}: worst {d} at {at}");
    }
    eprintln!("rows missing on ours: {}", missing.len());
    (missing, unexplained)
}

/// Retail's vehicles and ours, row by row: every [`FIELDS`] word.
#[test]
fn hardpoint_flights_match_retail() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let r = side(&retail("hardpoint"));
    let (o, aborts) = ours(&install, &r, &GSC, SEED);
    assert!(aborts.is_empty(), "{aborts:?}");
    let (missing, unexplained) = compare(&tracks(&r), &tracks(&o));
    assert!(missing.is_empty(), "{missing:?}");
    assert!(unexplained.is_empty(), "{}", unexplained.join("\n"));
}

/// The idle probe gsc (`heli_idle`), read over the zones' scripts.
static IDLE_GSC: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../cod4/tests/fixtures/gsc/heli_idle");

/// The no-goal think (0x808ba22), the link's snap of its yaw and `VEH_UpdateAim` on a body
/// that holds still, then a pass-through goal (cod4-gsc.md 3.2).
#[test]
fn helicopter_idle_matches_retail() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let r = side(&retail("heli-idle"));
    let (o, aborts) = ours(&install, &r, &IDLE_GSC, SEED);
    assert!(aborts.is_empty(), "{aborts:?}");
    let (rt, ot) = (tracks(&r), tracks(&o));
    assert!(
        rt.get(&(ET_HELICOPTER, 0))
            .is_some_and(|rows| rows.len() > 100),
        "the capture's helicopter"
    );
    let (missing, unexplained) = compare(&rt, &ot);
    assert!(missing.is_empty(), "{missing:?}");
    assert!(unexplained.is_empty(), "{}", unexplained.join("\n"));
}

/// The yaw probe gsc (`heli_yaw`), read over the zones' scripts.
static YAW_GSC: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../cod4/tests/fixtures/gsc/heli_yaw");

/// Goal yaws on a stop and in the hover, a target yaw, then `setLookAtEnt`
/// while hovering and flying (cod4-gsc.md 3.2).
#[test]
fn helicopter_yaw_matches_retail() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let r = side(&retail("heli-yaw"));
    let (o, aborts) = ours(&install, &r, &YAW_GSC, SEED);
    assert!(aborts.is_empty(), "{aborts:?}");
    let (rt, ot) = (tracks(&r), tracks(&o));
    assert!(
        rt.get(&(ET_HELICOPTER, 0))
            .is_some_and(|rows| rows.len() > 700),
        "the capture's helicopter"
    );
    let (missing, unexplained) = compare(&rt, &ot);
    assert!(missing.is_empty(), "{missing:?}");
    assert!(unexplained.is_empty(), "{}", unexplained.join("\n"));
}

/// The collision probe gsc (`heli_collide`), read over the zones' scripts.
static COLLIDE_GSC: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../cod4/tests/fixtures/gsc/heli_collide");

/// A capture's `PROBE` lines (the probe gsc's `iPrintLn`s): the words and
/// the numbers of each, the time since the spawn first.
fn probe_lines(s: &Side) -> Vec<(Vec<String>, Vec<f32>)> {
    s.commands
        .iter()
        .filter_map(|(_, c)| Some(&c[c.find("PROBE ")? + 6..]))
        .map(|line| {
            let mut words = Vec::new();
            let mut nums = Vec::new();
            for tok in line.split(|c: char| c.is_whitespace() || "(),\"".contains(c)) {
                match tok.parse::<f32>() {
                    Ok(v) => nums.push(v),
                    Err(_) if !tok.is_empty() => words.push(tok.to_string()),
                    Err(_) => {}
                }
            }
            (words, nums)
        })
        .collect()
}

/// The posed gun tags, a trace through them (its normal is left in the bind pose's space)
/// and the think's `script_vehicle_collision` notifies (cod4-gsc.md 3.2).
#[test]
fn helicopter_collision_and_pose_match_retail() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let r = side(&retail("heli-collide"));
    let (o, aborts) = ours(&install, &r, &COLLIDE_GSC, SEED);
    assert!(aborts.is_empty(), "{aborts:?}");
    let (rl, ol) = (probe_lines(&r), probe_lines(&o));
    assert_eq!(rl.len(), 8, "{rl:?}");
    assert_eq!(
        rl.iter().map(|l| &l.0).collect::<Vec<_>>(),
        ol.iter().map(|l| &l.0).collect::<Vec<_>>(),
        "the lines"
    );
    for ((words, a), (_, b)) in rl.iter().zip(&ol) {
        assert_eq!(a.len(), b.len(), "{words:?} {a:?} {b:?}");
        // The time and the count are exact, the posed places within the print's
        // last digit, the descent's last within its float model.
        let tol = match words.first().map(String::as_str) {
            Some("tags" | "trace") => 0.002,
            Some("count") => 0.2,
            _ => 0.0,
        };
        assert_eq!(a[0], b[0], "{words:?} time");
        for (x, y) in a.iter().zip(b).skip(1) {
            assert!((x - y).abs() <= tol, "{words:?}: retail {a:?} ours {b:?}");
        }
    }
}
