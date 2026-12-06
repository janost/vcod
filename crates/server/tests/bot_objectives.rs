//! Bots playing stock `sd.gsc`: an attacker walks to a bombzone and plants,
//! a defender walks to the bomb and defuses it; and stock `re.gsc`: an
//! attacker picks an objective up and carries it to its goal, on
//! mp_carentan and on mp_depot, whose objective takes a leap
//! (docs/research/bot-objectives.md).
//!
//! Needs `COD_DIR`; without the paks it returns early. The United Offensive
//! rounds are ignored for their cost, a UO graph build each: the bots gate
//! runs them (`-- --ignored bot_objectives::` with `COD_DIR` at a UO install).

use crate::common;
use std::time::{Duration, Instant};

const FRAME: Duration = Duration::from_millis(50);

fn server(bots: usize) -> Option<(vcod_server::Server, Instant)> {
    server_on("mp_carentan", "sd", bots)
}

fn server_on(map: &str, gametype: &str, bots: usize) -> Option<(vcod_server::Server, Instant)> {
    server_from(
        vcod_common::testing::game_fs_11()?,
        None,
        map,
        gametype,
        bots,
    )
}

fn server_from(
    fs: vcod_common::pk3::Pk3Fs,
    protocol: Option<&'static vcod_common::net::protocol::Cod1Wire>,
    map: &str,
    gametype: &str,
    bots: usize,
) -> Option<(vcod_server::Server, Instant)> {
    let cfg = vcod_server::ServerConfig {
        bots,
        // Nobody dies, so the round runs until the bomb settles it.
        bots_shoot: false,
        ..common::cfg(map, gametype)
    };
    Some(
        common::Boot {
            proto: Some(protocol.unwrap_or(&vcod_common::net::protocol::PROTOCOL_V1)),
            // The seed decides the bots' weapons, sites and roam picks; a fixed
            // one keeps the run the same every time.
            prep: Some(&|sv: &mut vcod_server::Server| sv.test_seed_rng(7)),
            ..common::Boot::on(cfg)
        }
        .start(fs),
    )
}

/// The tick a `logPrint` line ending in `event` (`sd.gsc`'s
/// `A;<num>;<team>;<name>;bomb_plant`) first appears, within `limit` ticks.
fn wait_for(
    sv: &mut vcod_server::Server,
    now: &mut Instant,
    event: &str,
    limit: usize,
) -> Option<usize> {
    for tick in 0..limit {
        *now += FRAME;
        sv.tick(*now);
        if sv
            .script_log()
            .iter()
            .any(|l| l.trim_end().ends_with(event))
        {
            return Some(tick);
        }
    }
    None
}

#[test]
fn an_attacker_bot_plants_and_a_defender_bot_defuses() {
    let Some((mut sv, mut now)) = server(2) else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    // The match-start restart comes once both teams have a player; the
    // round after it is the one the bomb can be planted in.
    // Seed 7 plants at tick 641 (32 s).
    let planted = wait_for(&mut sv, &mut now, "bomb_plant", 1200);
    eprintln!("planted at tick {planted:?}");
    assert!(planted.is_some(), "no bomb planted in 60 s");
    // The fuse is 60 s; seed 7 defuses 226 ticks after the plant.
    let defused = wait_for(&mut sv, &mut now, "bomb_defuse", 1200);
    eprintln!("defused {defused:?} ticks after the plant");
    assert!(
        defused.is_some(),
        "the bomb was not defused before its fuse"
    );
    assert_eq!(sv.script_aborts(), Vec::<String>::new());
}

#[test]
fn an_attacker_bot_carries_a_retrieval_objective_home() {
    let Some((mut sv, mut now)) = server_on("mp_carentan", "re", 2) else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    // Seed 7 picks the documents up at tick 416 and delivers them 346
    // ticks later; the lone defender guards and never shoots.
    let picked = wait_for(&mut sv, &mut now, "re_pickup", 1200);
    eprintln!("picked up at tick {picked:?}");
    assert!(picked.is_some(), "nothing picked up in 60 s");
    let captured = wait_for(&mut sv, &mut now, "re_capture", 1200);
    eprintln!("captured {captured:?} ticks after the pickup");
    assert!(captured.is_some(), "the objective never reached its goal");
    assert_eq!(sv.script_aborts(), Vec::<String>::new());
}

/// The carrier killed with the objective: it drops where he fell
/// (`drop_objective_on_disconnect_or_death`, `re.gsc` 2617), the bots'
/// view counts down its 60 s return, and another attacker picks it up off
/// the floor before then (bot-objectives.md 4.2).
#[test]
fn a_dropped_retrieval_objective_is_picked_up_again() {
    let Some((mut sv, mut now)) = server_on("mp_carentan", "re", 4) else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let pickups = |sv: &vcod_server::Server| -> Vec<String> {
        sv.script_log()
            .iter()
            .filter_map(|l| {
                let f: Vec<&str> = l.trim_end().split(';').collect();
                (f.last() == Some(&"re_pickup")).then(|| f.get(1).map(|s| s.to_string()))?
            })
            .collect()
    };
    wait_for(&mut sv, &mut now, "re_pickup", 2400).expect("nothing picked up in 120 s");
    let carrier = pickups(&sv)[0].clone();
    let slot = carrier.parse::<usize>().expect("the carrier's client num");
    sv.test_bot_command(slot, "kill");
    let mut dropped = None;
    for tick in 0..2400 {
        now += FRAME;
        sv.tick(now);
        let clocks = sv.re_returns();
        match dropped {
            None => dropped = clocks.iter().position(Option::is_some).map(|i| (i, tick)),
            // Taken off the floor: the clock goes with it.
            Some((i, _)) if clocks.get(i).is_some_and(Option::is_none) => {
                eprintln!("dropped at tick {dropped:?}, taken at {tick}");
                assert!(pickups(&sv).iter().skip(1).any(|n| *n != carrier));
                assert_eq!(sv.script_aborts(), Vec::<String>::new());
                return;
            }
            Some((i, at)) => {
                let left = clocks[i].unwrap().1;
                let want = 60.0 - (tick - at) as f32 * 0.05;
                assert!((left - want).abs() < 0.1, "clock {left} at {want}");
            }
        }
    }
    panic!("dropped {dropped:?}, not taken again in 120 s");
}

/// mp_depot's documents lie on a crate top a jump across a gap from the
/// step below it: the attacker gets there only by the graph's leap, coming
/// to rest at its foot and jumping at the lip (bot-navigation.md, "Jumps").
#[test]
fn an_attacker_bot_leaps_onto_depots_crate_for_the_documents() {
    let Some((mut sv, mut now)) = server_on("mp_depot", "re", 2) else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    // Seed 7 picks the documents up at tick 483 and delivers them 272
    // ticks later.
    let picked = wait_for(&mut sv, &mut now, "re_pickup", 1200);
    eprintln!("picked up at tick {picked:?}");
    assert!(picked.is_some(), "nothing picked up in 60 s");
    let captured = wait_for(&mut sv, &mut now, "re_capture", 1200);
    eprintln!("captured {captured:?} ticks after the pickup");
    assert!(captured.is_some(), "the objective never reached its goal");
    assert_eq!(sv.script_aborts(), Vec::<String>::new());
}

/// The same on a United Offensive server, whose `sd.gsc` asks the same of
/// a planter and a defuser (`canPlantGMI` adds only ground under the
/// feet): mp_cassino under UO's movement. Needs `COD_DIR` at a UO install.
#[test]
#[ignore = "builds mp_cassino's UO sd graph and plays a bot round on it; run with --ignored and COD_DIR at a UO install"]
fn uo_bots_plant_and_defuse_on_cassino() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        eprintln!("COD_DIR has no uo/: skipping");
        return;
    };
    let p = &vcod_common::net::protocol::PROTOCOL_V22;
    let (mut sv, mut now) = server_from(fs, Some(p), "mp_cassino", "sd", 2).unwrap();
    let planted = wait_for(&mut sv, &mut now, "bomb_plant", 2400);
    eprintln!("planted at tick {planted:?}");
    assert!(planted.is_some(), "no bomb planted in 120 s");
    let defused = wait_for(&mut sv, &mut now, "bomb_defuse", 1200);
    eprintln!("defused {defused:?} ticks after the plant");
    assert!(
        defused.is_some(),
        "the bomb was not defused before its fuse"
    );
    assert_eq!(sv.script_aborts(), Vec::<String>::new());
}

/// A UO server on `map` running `gametype` with two bots, one a side, and
/// `cvars` set before the scripts load, the RNG seeded with `seed`. `None`
/// without a UO install.
fn uo_server(
    map: &str,
    gametype: &str,
    shoot: bool,
    cvars: &[(&str, &str)],
    seed: u64,
) -> Option<(vcod_server::Server, Instant)> {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        eprintln!("COD_DIR has no uo/: skipping");
        return None;
    };
    let p = &vcod_common::net::protocol::PROTOCOL_V22;
    let cfg = vcod_server::ServerConfig {
        bots: 2,
        bots_shoot: shoot,
        ..common::cfg(map, gametype)
    };
    let (sv, now) = common::Boot {
        proto: Some(p),
        cvars,
        prep: Some(&|sv: &mut vcod_server::Server| {
            sv.test_seed_rng(seed);
        }),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    Some((sv, now))
}

/// UO capture the flag on mp_cassino: the lone bot of a side takes the
/// other side's flag and carries it to the goal (`ctf.gsc`
/// `flag_carrier_atgoal_wait`).
#[test]
#[ignore = "builds mp_cassino's UO ctf graph and plays a bot round on it; run with --ignored and COD_DIR at a UO install"]
fn uo_bots_take_and_capture_a_flag_on_cassino() {
    // A seed draw: any bot change reshuffles which seeds take a flag
    // in 150 s and capture one in 200 s more. Over the even seeds 2-160,
    // 79 took one and 54 captured before the jump cue (24cff5ab), 77 and 47
    // after (2026-10-21); from 2026-11-13 every seed played the script's one
    // spawn draw, and 80 took one and 60 captured once a lone carrier no
    // longer waited at home for good. Each seed draws its own spawns again
    // since the test seed reaches `holdrand`: of seeds 1-16, 10 captured
    // (bot-objectives.md 14.15). The first of these to capture passes.
    let mut runs = Vec::new();
    for seed in [14, 16, 18, 20, 22] {
        let Some((mut sv, mut now)) = uo_server("mp_cassino", "ctf", true, &[], seed) else {
            return;
        };
        // Both sides take the other's flag, and a capture waits on a kill
        // that drops one and a touch that returns it.
        let taken = wait_for(&mut sv, &mut now, "ctf_pickup", 3000);
        let captured = taken.and_then(|_| wait_for(&mut sv, &mut now, "ctf_captured", 4000));
        eprintln!("seed {seed}: taken at tick {taken:?}, captured {captured:?} ticks after");
        assert_eq!(sv.script_aborts(), Vec::<String>::new());
        if captured.is_some() {
            return;
        }
        runs.push((seed, taken));
    }
    panic!("no flag captured on any seed (seed, pickup tick): {runs:?}");
}

/// UO capture the flag: a carrier who falls leaves the flag lying in the
/// bots' view, though `drop_flag` keeps the flag's `carried_by` naming him
/// (bot-objectives.md 14.11). Read that way, the flag stayed carried by
/// the dead bot until it went home.
#[test]
#[ignore = "builds mp_cassino's UO ctf graph and plays a bot round on it; run with --ignored and COD_DIR at a UO install"]
fn a_fallen_uo_ctf_carrier_leaves_the_flag_lying() {
    use vcod_server::game::script::UoObjectives;
    // A seed draw: a bot change reshuffles which seeds see a carrier fall
    // within 4000 ticks of the first pickup. Over seeds 1-120, 41 did on
    // master f678b03fd and 39 with the closed search (bot-navigation.md
    // 3.13.4), and with it none of the old seeds 14 to 22 did; these five
    // did on both.
    // The first of them to drop a flag passes.
    for seed in [8, 9, 19, 23, 48] {
        let Some((mut sv, mut now)) = uo_server("mp_cassino", "ctf", true, &[], seed) else {
            return;
        };
        if wait_for(&mut sv, &mut now, "ctf_pickup", 3000).is_none() {
            continue;
        }
        for _ in 0..4000 {
            now += FRAME;
            sv.tick(now);
            let Some(UoObjectives::Ctf(flags)) = sv.bot_uo() else {
                panic!("no ctf state");
            };
            if flags.iter().any(|f| f.dropped.is_some()) {
                return;
            }
        }
    }
    panic!("no flag seen lying on any seed");
}

/// UO domination on mp_cassino: the bots stand in flag zones until they
/// turn (`dom.gsc` `Flag_ZoneThink`).
#[test]
#[ignore = "builds mp_cassino's UO dom graph and plays a bot round on it; run with --ignored and COD_DIR at a UO install"]
fn uo_bots_capture_domination_flags_on_cassino() {
    let Some((mut sv, mut now)) = uo_server("mp_cassino", "dom", false, &[], 7) else {
        return;
    };
    let first = wait_for(&mut sv, &mut now, "dom_captured", 3000);
    eprintln!("first flag at tick {first:?}");
    assert!(first.is_some(), "no flag captured in 150 s");
    let mut count = 0;
    for _ in 0..1200 {
        now += FRAME;
        sv.tick(now);
    }
    count += sv
        .script_log()
        .iter()
        .filter(|l| l.trim_end().ends_with("dom_captured"))
        .count();
    eprintln!("{count} captures by 60 s after the first");
    assert!(count >= 3, "only {count} captures");
    assert_eq!(sv.script_aborts(), Vec::<String>::new());
}

/// UO headquarters on mp_cassino: once a radio shows, a bot stands at it
/// until its side holds it (`hq.gsc` `hq_radio_think`).
#[test]
#[ignore = "builds mp_cassino's UO hq graph and plays a bot round on it; run with --ignored and COD_DIR at a UO install"]
fn uo_bots_set_up_a_headquarters_on_cassino() {
    let Some((mut sv, mut now)) = uo_server("mp_cassino", "hq", true, &[], 7) else {
        return;
    };
    let held = (0..4000).find(|_| {
        now += FRAME;
        sv.tick(now);
        matches!(sv.bot_uo(), Some(vcod_server::game::script::UoObjectives::Hq { radios, .. })
            if radios.iter().any(|r| r.team != vcod_server::game::script::TEAM_NONE))
    });
    eprintln!("radio held at tick {held:?}");
    assert!(held.is_some(), "no radio captured in 200 s");
    assert_eq!(sv.script_aborts(), Vec::<String>::new());
}

/// UO base assault on mp_foy with the bases breached from the start
/// (`scr_bas_basehealth 0`; bots drive no tanks): an attacker plants a
/// charge on a base and the defender goes to defuse it (`bas.gsc`
/// `BaseAssault_ObjectiveZone_think`, `BaseAssault_bomb_think`).
#[test]
#[ignore = "builds mp_foy's UO bas graph and plays a bot round on it; run with --ignored and COD_DIR at a UO install"]
fn uo_bots_plant_on_a_breached_base_on_foy() {
    let Some((mut sv, mut now)) =
        uo_server("mp_foy", "bas", false, &[("scr_bas_basehealth", "0")], 7)
    else {
        return;
    };
    let planted = wait_for(&mut sv, &mut now, "bas_planted", 4000);
    eprintln!("planted at tick {planted:?}");
    assert!(planted.is_some(), "no charge planted in 200 s");
    // The countdown is `scr_bas_bombtime`; the lone defender is off at the
    // other side's bases, so the charge goes off.
    let settled = (0..2400).find(|_| {
        now += FRAME;
        sv.tick(now);
        sv.script_log().iter().any(|l| {
            let l = l.trim_end();
            l.ends_with("bas_destroyed") || l.ends_with("bas_defused")
        })
    });
    eprintln!("settled {settled:?} ticks after the plant");
    assert!(
        settled.is_some(),
        "the charge neither went off nor was defused"
    );
    assert_eq!(sv.script_aborts(), Vec::<String>::new());
}
