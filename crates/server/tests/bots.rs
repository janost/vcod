//! The `--bots` debug feature end to end: two synthetic clients join through
//! the stock menus, wander, and, with shoot on, wound each other.
//!
//! Needs `COD_DIR`; without the paks it returns early. `BOTS_SEED=<n>`
//! replaces the server's fixed seed, for sweeping a scenario over many games.

use crate::common;
use std::rc::Rc;
use std::time::{Duration, Instant};

const MAP: &str = "mp_carentan";

fn cfg(bots: usize, shoot: bool, gametype: &str) -> vcod_server::ServerConfig {
    vcod_server::ServerConfig {
        bots,
        bots_shoot: shoot,
        ..common::cfg(MAP, gametype)
    }
}

fn server_with(bots: usize, shoot: bool) -> Option<(vcod_server::Server, Instant)> {
    server_on(bots, shoot, "tdm")
}

fn server_on(bots: usize, shoot: bool, gametype: &str) -> Option<(vcod_server::Server, Instant)> {
    let fs = vcod_common::testing::game_fs_11()?;
    let bsp_path = fs.resolve_map(MAP).expect("map in the mounted paks");
    let bsp_bytes = fs.read(&bsp_path).expect("read the bsp");
    let bsp = vcod_common::bsp::parse(&bsp_bytes).expect("parse the bsp");
    let now = Instant::now();
    let cfg = cfg(bots, shoot, gametype);
    let mut sv = match std::env::var("BOTS_SEED") {
        Ok(seed) => vcod_server::Server::with_seed(cfg, now, seed.parse().expect("BOTS_SEED")),
        Err(_) => vcod_server::Server::new(cfg, now),
    };
    sv.set_cvar("sv_pure", "0");
    sv.load_world(vcod_server::world::World::from_bsp(&bsp, Some(&fs)));
    sv.load_scripts(Rc::new(fs)).expect("load the scripts");
    Some((sv, now))
}

/// `50 ms` of wall clock per tick, `sv_fps 20`.
const FRAME: Duration = Duration::from_millis(50);

fn run(sv: &mut vcod_server::Server, now: &mut Instant, ticks: usize) {
    for _ in 0..ticks {
        *now += FRAME;
        sv.tick(*now);
    }
}

/// Two floors 100 units apart along +x near `at` with a clear eye line
/// between them, for a fight whose first taps land. Where a bot stands
/// after the warm-up depends on its roam, and a wall, a pillar or a brush
/// at the second spot leaves the pair blind and the fight silent.
fn fight_spot(sv: &vcod_server::Server, at: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    (0..49)
        .find_map(|i| {
            let (dx, dy) = ((i % 7 - 3) as f32 * 96.0, (i / 7 - 3) as f32 * 96.0);
            let a = sv.test_ground_under([at[0] + dx, at[1] + dy, at[2] + 64.0])?;
            let b = sv.test_ground_under([a[0] + 100.0, a[1], a[2] + 32.0])?;
            ((b[2] - a[2]).abs() < 8.0 && sv.test_clear_line(a, 0.0, 100.0)).then_some((a, b))
        })
        .unwrap_or_else(|| panic!("no floor with a sightline for a fight round {at:?}"))
}

/// Puts the two bots of `pair` eye to eye at `spot`, facing each other.
fn face_off(sv: &mut vcod_server::Server, pair: [usize; 2], spot: ([f32; 3], [f32; 3])) {
    sv.place_client(pair[0], spot.0, 0.0);
    sv.place_client(pair[1], spot.1, 180.0);
}

#[test]
fn two_bots_join_through_the_stock_menus_and_wander() {
    let Some((mut sv, mut now)) = server_with(2, false) else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    run(&mut sv, &mut now, 100);

    let slots = sv.bot_slots();
    assert_eq!(slots.len(), 2, "two bots took two slots");
    for slot in &slots {
        let body = sv.bot_body(*slot).expect("a bot with no body");
        assert!(body.playing, "bot {slot} never spawned as a player");
        assert!(!body.dead);
    }
    // The stock roster knows them, by name and team, like any client.
    let (t0, t1) = (sv.bot_team(slots[0]), sv.bot_team(slots[1]));
    assert_ne!(t0, t1, "the two bots landed on one team");

    let before: Vec<[f32; 3]> = slots
        .iter()
        .map(|s| sv.bot_body(*s).unwrap().origin)
        .collect();
    run(&mut sv, &mut now, 100);
    let moved = slots
        .iter()
        .zip(&before)
        .filter(|(s, o)| (sv.bot_body(**s).unwrap().origin[0] - o[0]).abs() > 50.0)
        .count();
    assert!(moved >= 1, "no bot wandered in 5 s");
}

/// A bot killed in the fight comes back on its own use press and keeps
/// playing; it never sits out the round as a corpse.
#[test]
fn a_dead_bot_respawns_and_keeps_playing() {
    let Some((mut sv, mut now)) = server_with(2, true) else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    run(&mut sv, &mut now, 100);
    let slots = sv.bot_slots();
    let pair = [slots[0], slots[1]];
    let spot = fight_spot(&sv, sv.bot_body(slots[0]).unwrap().origin);
    face_off(&mut sv, pair, spot);

    // Fight until someone dies, then give the use press 10 s to work. The
    // two wander apart, so pull them eye to eye again whenever both are
    // alive; only the death itself ends the loop.
    let mut died = None;
    for tick in 0..1200 {
        run(&mut sv, &mut now, 1);
        if tick % 50 == 0 {
            let (ba, bb) = (
                sv.bot_body(slots[0]).unwrap(),
                sv.bot_body(slots[1]).unwrap(),
            );
            if ba.playing && bb.playing {
                face_off(&mut sv, pair, spot);
            }
        }
        let dead = slots
            .iter()
            .copied()
            .find(|s| sv.bot_body(*s).unwrap().dead);
        if let Some(d) = dead {
            died = Some(d);
            break;
        }
    }
    let Some(dead) = died else {
        panic!("no bot died in 60 s; the respawn gate has nothing to test");
    };
    for _ in 0..200 {
        run(&mut sv, &mut now, 1);
        let b = sv.bot_body(dead).unwrap();
        if !b.dead && b.playing {
            return;
        }
    }
    panic!("the dead bot never respawned");
}

#[test]
fn a_bot_with_shoot_off_never_presses_the_trigger() {
    let Some((mut sv, mut now)) = server_with(2, false) else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    run(&mut sv, &mut now, 100);
    let slots = sv.bot_slots();
    let pair = [slots[0], slots[1]];
    // Eye to eye with a clear line, so a silent run is the switch and not a
    // wall between them.
    let spot = fight_spot(&sv, sv.bot_body(slots[0]).unwrap().origin);
    face_off(&mut sv, pair, spot);
    let (ha, hb) = (
        sv.bot_body(slots[0]).unwrap().health,
        sv.bot_body(slots[1]).unwrap().health,
    );
    for tick in 0..200 {
        run(&mut sv, &mut now, 1);
        if tick % 50 == 49 {
            face_off(&mut sv, pair, spot);
        }
    }
    let (ha2, hb2) = (
        sv.bot_body(slots[0]).unwrap().health,
        sv.bot_body(slots[1]).unwrap().health,
    );
    assert_eq!((ha, hb), (ha2, hb2), "an unarmed bot drew blood");
}

/// A restart reruns `ClientConnect` for every bot in one frame, and `dm`'s
/// spawn picker (`_spawnlogic::getSpawnpoint_DM`) compares every other
/// player's `sessionstate` against strings before the first spawn lands.
/// Retail reads "spectator" on a client that nothing has written yet;
/// ours read undefined, the compare aborted every bot's spawn thread, and
/// the bots sat out the rest of the level as spectators.
#[test]
fn bots_spawn_again_after_a_dm_map_restart() {
    let Some((mut sv, mut now)) = server_on(3, false, "dm") else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    run(&mut sv, &mut now, 100);
    sv.push_console("map_restart");
    run(&mut sv, &mut now, 200);

    let aborts = sv.script_aborts();
    assert!(
        aborts.is_empty(),
        "thread(s) aborted across the restart\n{}",
        aborts.join("\n")
    );
    for slot in sv.bot_slots() {
        let body = sv.bot_body(slot).expect("a bot with no body");
        assert!(
            body.playing,
            "bot {slot} did not spawn again after the restart"
        );
    }
}

/// Roaming follows the navigation graph to destinations at least 1000 units
/// off, so in 20 s each bot gets far from where it spawned; a random
/// heading that turns at every wall mostly does not.
#[test]
fn bots_roam_far_along_the_graph() {
    let Some((mut sv, mut now)) = server_with(2, false) else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    run(&mut sv, &mut now, 60);
    let slots = sv.bot_slots();
    let start: Vec<[f32; 3]> = slots
        .iter()
        .map(|s| sv.bot_body(*s).unwrap().origin)
        .collect();
    let mut far = vec![0.0f32; slots.len()];
    for _ in 0..400 {
        run(&mut sv, &mut now, 1);
        for (i, s) in slots.iter().enumerate() {
            let o = sv.bot_body(*s).unwrap().origin;
            let d = ((o[0] - start[i][0]).powi(2) + (o[1] - start[i][1]).powi(2)).sqrt();
            far[i] = far[i].max(d);
        }
    }
    for (s, d) in slots.iter().zip(&far) {
        assert!(
            *d > 800.0,
            "bot {s} got no further than {d:.0} from its spawn"
        );
    }
}

/// Gunfire carries through walls: a third bot with no line to a fight
/// 900-1300 units off, and a route to it on the graph, walks toward it.
#[test]
fn a_bot_walks_toward_gunfire_it_cannot_see() {
    let Some((mut sv, mut now)) = server_with(3, true) else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    run(&mut sv, &mut now, 100);
    let slots = sv.bot_slots();
    let (fighters, listener) = ([slots[0], slots[1]], slots[2]);
    let fight = fight_spot(&sv, sv.bot_body(fighters[0]).unwrap().origin);
    let a = fight.0;
    // A floor in a ring round the fight with the eye line to it blocked and
    // a route to it short enough to walk most of in 20 s. A spot with no
    // route (a roof, a closed yard) tests the graph, not the hearing.
    let spot = (0..48)
        .filter_map(|i| {
            let r = 900.0 + 200.0 * (i / 16) as f32;
            let yaw = (i % 16) as f32 * 22.5;
            let (s, c) = yaw.to_radians().sin_cos();
            let p = sv.test_ground_under([a[0] + c * r, a[1] + s * r, a[2] + 64.0])?;
            let back = yaw + 180.0;
            let route = sv.test_nav_route(p, a)?;
            (!sv.test_clear_line(p, back, r) && route < 1.5 * r).then_some((p, back))
        })
        .next()
        .expect("no walled-off floor with a route to the fight");
    let dist = |p: [f32; 3]| (p[0] - a[0]).hypot(p[1] - a[1]);
    // Facing away, so it does not stumble on the fight by looking.
    sv.place_client(listener, spot.0, spot.1 + 180.0);
    let start = dist(spot.0);

    // 20 s: each death in the fight silences it until the respawn, and the
    // listener heads off on a roam between bursts.
    let mut closest = start;
    for tick in 0..400 {
        if tick % 50 == 0 {
            let (ba, bb) = (
                sv.bot_body(fighters[0]).unwrap(),
                sv.bot_body(fighters[1]).unwrap(),
            );
            if ba.playing && bb.playing {
                face_off(&mut sv, fighters, fight);
            }
        }
        run(&mut sv, &mut now, 1);
        closest = closest.min(dist(sv.bot_body(listener).unwrap().origin));
    }
    assert!(
        closest < start - 500.0,
        "the listener got from {start:.0} to {closest:.0} of the fight"
    );
}

/// mp_ship's ladders, climbed by six roaming bots: none hangs on one for
/// longer than the 560-unit hold ladder takes at the full rate (11 s).
/// Seed 1 used to hold a bot on the hold ladder for a minute, slowed onto
/// a leap's foot at its head, and others for good under a spar on a deck
/// ladder, wandering with a level view.
#[test]
#[ignore = "runs 6 bots on mp_ship for 4 seeds, ~5 s; run with --ignored"]
fn bots_on_mp_ships_ladders_keep_climbing() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let mut cfg = cfg(6, false, "dm");
    cfg.map = "mp_ship".into();
    let (mut sv, mut now) = common::Boot {
        prep: Some(&|sv: &mut vcod_server::Server| {
            sv.test_seed_rng(1);
        }),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    let mut hanging = [0usize; 8];
    let mut climbs = 0;
    for _ in 0..2000 {
        run(&mut sv, &mut now, 1);
        for slot in sv.bot_slots() {
            let on = sv.bot_body(slot).is_some_and(|b| b.playing && b.on_ladder);
            climbs += usize::from(on && hanging[slot] == 0);
            hanging[slot] = if on { hanging[slot] + 1 } else { 0 };
            assert!(
                hanging[slot] < 300,
                "bot {slot} on a ladder for 15 s at {:?}",
                sv.bot_body(slot).map(|b| b.origin)
            );
        }
    }
    assert!(climbs >= 3, "only {climbs} ladder grabs");
}

/// mp_ship, seed 5: a bot pinned on the deck lip at (3288, -455, 56) took
/// its random unstick heading off the deck to the hull 50 below (tick 1671
/// before the drop probe). No unstick spell that starts on the ground off
/// a ladder lands more than a jump below where it started, on a floor the
/// graph does not walk straight back up from. A run down a stair can
/// leave the ground at its top and land a storey down; the stair walks
/// back.
#[test]
#[ignore = "runs 6 bots on mp_ship for 90 s of game time, ~4 s; run with --ignored"]
fn bots_on_mp_ship_unstick_without_walking_off_the_deck() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let mut cfg = cfg(6, false, "dm");
    cfg.map = "mp_ship".into();
    let (mut sv, mut now) = common::Boot {
        prep: Some(&|sv: &mut vcod_server::Server| {
            sv.test_seed_rng(5);
        }),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    // Per slot, where the spell under way started, when it started on the
    // ground off a ladder and has touched no ladder since; it is judged
    // where the body first stands once the spell is over.
    let mut spell: [Option<[f32; 3]>; 8] = [None; 8];
    let mut was = [false; 8];
    for tick in 0..1800 {
        run(&mut sv, &mut now, 1);
        for slot in sv.bot_slots() {
            let Some(b) = sv.bot_body(slot).filter(|b| b.playing) else {
                spell[slot] = None;
                continue;
            };
            if b.unsticking && !was[slot] {
                spell[slot] = (b.on_ground && !b.on_ladder).then_some(b.origin);
            }
            was[slot] = b.unsticking;
            if b.on_ladder {
                spell[slot] = None;
            }
            let Some(from) = spell[slot].filter(|_| !b.unsticking && b.on_ground) else {
                continue;
            };
            spell[slot] = None;
            if b.origin[2] > from[2] - vcod_common::pmove::JUMP_HEIGHT {
                continue;
            }
            // Off the graph (no node within a column on its floor) the spell
            // started in a pocket the graph does not cover, which a cornered
            // bot drops out of on purpose: mp_ship's lip under the shelf at
            // 396, (5424, -187, 344), 47 units from the nodes at 352.
            if sv.test_nav_route(from, from).is_none() {
                continue;
            }
            let flat = (b.origin[0] - from[0]).hypot(b.origin[1] - from[1]);
            let back = sv.test_nav_route(b.origin, from);
            assert!(
                back.is_some_and(|r| r < 2.0 * flat + 128.0),
                "tick {tick}: bot {slot} fell from {from:?} to {:?} on its unstick heading, \
                 route back {back:?}",
                b.origin
            );
        }
    }
}

/// mp_ship, seed 19: a bot climbed the mast ladder at (3696, 57) to the
/// hatch at 992, turned on the rungs for the platform node 47 units west,
/// let go of them and fell back down the shaft, again and again (tick
/// 1169 before the fix). No bot stays 12 s within 150 units of one spot.
#[test]
#[ignore = "runs 6 bots on mp_ship for 65 s of game time, ~4 s; run with --ignored"]
fn bots_on_mp_ship_get_off_the_mast_ladder() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let mut cfg = cfg(6, false, "dm");
    cfg.map = "mp_ship".into();
    let (mut sv, mut now) = common::Boot {
        prep: Some(&|sv: &mut vcod_server::Server| {
            sv.test_seed_rng(19);
        }),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    let mut hist: [std::collections::VecDeque<[f32; 3]>; 8] = Default::default();
    for tick in 0..1300 {
        run(&mut sv, &mut now, 1);
        for slot in sv.bot_slots() {
            let h = &mut hist[slot];
            let Some(b) = sv.bot_body(slot).filter(|b| b.playing) else {
                h.clear();
                continue;
            };
            h.push_back(b.origin);
            if h.len() > 240 {
                h.pop_front();
            }
            let first = h[0];
            let near = |p: &[f32; 3]| {
                (0..3).map(|i| (p[i] - first[i]).powi(2)).sum::<f32>() < 150.0 * 150.0
            };
            assert!(
                h.len() < 240 || !h.iter().all(near),
                "tick {tick}: bot {slot} 12 s round {first:?}, now at {:?}",
                b.origin
            );
        }
    }
}

/// mp_hurtgen's crease at (436.8, 2824.3, -97.2): terrain on two sides and
/// a clip brush hold a body off the ground at rest under any key, on
/// retail as on ours. Master c7ca821a's seed
/// 43 held a bot there 3 730 bot-ticks; now it types `kill`.
#[test]
#[ignore = "builds mp_hurtgen's graph and runs a bot for 25 s of game time; run with --ignored"]
fn a_bot_held_in_mp_hurtgens_crease_kills_itself() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let mut cfg = cfg(1, false, "dm");
    cfg.map = "mp_hurtgen".into();
    let (mut sv, mut now) = common::Boot::on(cfg).start(fs);
    let slot = (0..400)
        .find_map(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_slots()
                .into_iter()
                .find(|s| sv.bot_body(*s).is_some_and(|b| b.playing))
        })
        .expect("the bot plays");
    let crease = [436.8, 2824.3, -97.2];
    sv.place_client(slot, crease, 45.0);
    run(&mut sv, &mut now, 20);
    let b = sv.bot_body(slot).expect("the bot");
    assert!(
        !b.on_ground && (b.origin[0] - crease[0]).abs() < 1.0,
        "not held: {:?}",
        b.origin
    );
    let died = (0..140).any(|_| {
        run(&mut sv, &mut now, 1);
        sv.bot_body(slot).is_some_and(|b| b.dead)
    });
    assert!(
        died,
        "still held at {:?}",
        sv.bot_body(slot).map(|b| b.origin)
    );
}

/// mp_rocket's crease at (9499.24, 1955.04, 280.29), where a `re`
/// carrier held 387 ticks: a body at rest there stays in the air, on
/// retail as on ours, and no key frees it in 50 ms cmds. A bot held there sends its ticks split and
/// runs out before [`Bot::wedged`]'s kill.
#[test]
#[ignore = "builds mp_rocket's graph and runs a bot for 10 s of game time; run with --ignored"]
fn a_bot_held_in_mp_rockets_crease_runs_out() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let mut cfg = cfg(1, false, "dm");
    cfg.map = "mp_rocket".into();
    let (mut sv, mut now) = common::Boot::on(cfg).start(fs);
    let slot = (0..400)
        .find_map(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_slots()
                .into_iter()
                .find(|s| sv.bot_body(*s).is_some_and(|b| b.playing))
        })
        .expect("the bot plays");
    let crease = [9499.24, 1955.04, 280.29];
    for yaw in [0.0, 90.0, 180.0, 270.0] {
        sv.place_client(slot, crease, yaw);
        let out = (0..90).find(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_body(slot).is_some_and(|b| {
                !b.dead && glam::Vec3::from(b.origin).distance(glam::Vec3::from(crease)) > 16.0
            })
        });
        eprintln!("yaw {yaw}: out at tick {out:?}");
        assert!(
            out.is_some(),
            "yaw {yaw}: still held at {:?}",
            sv.bot_body(slot).map(|b| b.origin)
        );
    }
}

/// mp_ship's boat at (5250, -500, 27): a dish off the graph, walled off
/// from the deck at 56 beside it, whose way out is a drop over its rim to
/// the floor at -64. Master cb5f98d0's seed 297 held a bot in it for 143
/// bot-ticks, planning from the deck nodes beyond the wall.
#[test]
#[ignore = "builds mp_ship's graph and runs a bot for 30 s of game time; run with --ignored"]
fn a_bot_in_mp_ships_boat_drops_out_over_its_rim() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let mut cfg = cfg(1, false, "dm");
    cfg.map = "mp_ship".into();
    let (mut sv, mut now) = common::Boot::on(cfg).start(fs);
    let slot = (0..400)
        .find_map(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_slots()
                .into_iter()
                .find(|s| sv.bot_body(*s).is_some_and(|b| b.playing))
        })
        .expect("the bot plays");
    for spot in [[5270.0, -450.0, 27.0], [5340.0, -520.0, 28.0]] {
        sv.place_client(slot, spot, 90.0);
        let out = (0..600).any(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_body(slot).is_some_and(|b| b.origin[2] < -32.0)
        });
        assert!(
            out,
            "from {spot:?} still in the boat at {:?}",
            sv.bot_body(slot).map(|b| b.origin)
        );
    }
}

/// mp_ship's ladder at (3354, -380), rungs on its east face from the floor
/// at 56 to the deck at 352. One bot climbs it while the other stands at
/// its head to back down: master 7de7be23 pinned them head-on (seed 313), the climber hung under the lip and the
/// other stood where it steps off. The one at the head now waits aside.
#[test]
#[ignore = "builds mp_ship's graph and runs two bots for 20 s of game time; run with --ignored"]
fn bots_meeting_head_on_at_a_ladder_take_turns() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let mut cfg = cfg(2, false, "dm");
    cfg.map = "mp_ship".into();
    let (mut sv, mut now) = common::Boot::on(cfg).start(fs);
    let playing = |sv: &vcod_server::Server| {
        let s = sv.bot_slots();
        (s.len() == 2 && s.iter().all(|&s| sv.bot_body(s).is_some_and(|b| b.playing))).then_some(s)
    };
    let slots = (0..600)
        .find_map(|_| {
            run(&mut sv, &mut now, 1);
            playing(&sv).filter(|_| {
                sv.test_nav_route([3370.0, -380.0, 56.1], [3370.0, -380.0, 56.1])
                    .is_some()
            })
        })
        .expect("both bots play on a built graph");
    let (up, down) = (slots[0], slots[1]);
    let (deck, floor) = ([3268.0, -352.0, 352.1], [3391.0, -420.0, 56.1]);
    // Out of the way while the climber starts up.
    sv.place_client(down, [3420.0, -320.0, 352.2], 0.0);
    sv.test_bot_goal(down, Some([3420.0, -320.0, 352.1]));
    sv.place_client(up, [3375.0, -380.0, 56.2], 180.0);
    sv.test_bot_goal(up, Some(deck));
    // High on the rungs, but under the other's feet once it stands at the
    // head: a body placed into the climber's is pushed off it.
    let high = (0..300).any(|_| {
        run(&mut sv, &mut now, 1);
        sv.bot_body(up)
            .is_some_and(|b| b.on_ladder && b.origin[2] > 270.0)
    });
    assert!(
        high,
        "never climbed: {:?}",
        sv.bot_body(up).map(|b| b.origin)
    );
    // Where seed 313's bot stood: where the climber steps off.
    sv.place_client(down, [3346.4, -387.9, 352.2], 0.0);
    sv.test_bot_goal(down, Some(floor));
    let (mut topped, mut landed) = (None, None);
    for tick in 0..400 {
        run(&mut sv, &mut now, 1);
        let (u, d) = (sv.bot_body(up).unwrap(), sv.bot_body(down).unwrap());
        if topped.is_none() && u.on_ground && !u.on_ladder && u.origin[2] > 340.0 {
            topped = Some(tick);
        }
        if landed.is_none() && d.on_ground && d.origin[2] < 100.0 {
            landed = Some(tick);
        }
    }
    // Master: the climber fell back to the floor and was off the rungs at
    // the top at tick 353.
    assert!(
        topped.is_some_and(|t| t < 120) && landed.is_some_and(|t| t < 300),
        "climber off the rungs at {topped:?}, the other down at {landed:?}"
    );
}

/// mp_ship's crow's nest ladder (rungs on the face at x 4975, y 59 to 69,
/// from the deck at 692 to the head (4963.9, 64, 1219.1) on the plate in
/// the hatch). A bot backing down the rungs onto a climber within 140
/// under climbs back to the head (`nav::Follower::head_on_yield`). That
/// climb can bob under the plate and fall back; the climber holds still
/// under it (`nav::Follower::under_hold`), but not under the bot waiting
/// aside on the head's floor. From each start a unit apart across the
/// rungs the bot gets back onto the head, the climber gets up after it,
/// and neither dies.
#[test]
#[ignore = "builds mp_ship's graph and runs two bots on its crow's nest ladder from 18 starts; run with --ignored"]
fn a_bot_backing_onto_a_climber_climbs_back_onto_the_crows_nest() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let fs = Rc::new(fs);
    let bsp = vcod_common::bsp::parse(&fs.read(&fs.resolve_map("mp_ship").unwrap()).unwrap())
        .expect("parse the bsp");
    let (head, foot) = ([4963.9, 64.0, 1219.2], [4959.0, 64.0, 692.2]);
    for y in (55..=72).map(|y| y as f32) {
        let mut now = Instant::now();
        let mut cfg = cfg(2, false, "dm");
        cfg.map = "mp_ship".into();
        let mut sv = vcod_server::Server::new(cfg, now);
        sv.load_world(vcod_server::world::World::from_bsp(&bsp, Some(&*fs)));
        sv.load_scripts(fs.clone()).expect("load the scripts");
        let slots = (0..600)
            .find_map(|_| {
                run(&mut sv, &mut now, 1);
                let s = sv.bot_slots();
                (s.len() == 2
                    && s.iter().all(|&s| sv.bot_body(s).is_some_and(|b| b.playing))
                    && sv.test_nav_route(head, foot).is_some())
                .then_some(s)
            })
            .expect("both bots play on a built graph");
        let (up, down) = (slots[0], slots[1]);
        sv.place_client(down, [5021.0, 35.0, 1254.2], 0.0);
        sv.test_bot_goal(down, Some([5021.0, 35.0, 1254.1]));
        sv.place_client(up, [4959.0, 64.0, 692.2], 0.0);
        sv.test_bot_goal(up, Some(head));
        let high = (0..400).any(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_body(up)
                .is_some_and(|b| b.on_ladder && b.origin[2] > 960.0)
        });
        assert!(
            high,
            "never climbed: {:?}",
            sv.bot_body(up).map(|b| b.origin)
        );
        // On the rungs under the head, backing down for the deck.
        sv.place_client(down, [4959.0, y, 1150.0], 0.0);
        sv.test_bot_goal(down, Some(foot));
        let (mut back, mut topped, mut died) = (None, None, false);
        for tick in 0..400 {
            run(&mut sv, &mut now, 1);
            let (u, d) = (sv.bot_body(up).unwrap(), sv.bot_body(down).unwrap());
            died |= u.dead || d.dead;
            if back.is_none() && d.on_ground && !d.on_ladder && d.origin[2] > 1210.0 {
                back = Some(tick);
            }
            if topped.is_none() && u.on_ground && !u.on_ladder && u.origin[2] > 1210.0 {
                topped = Some(tick);
            }
        }
        // Without the hold (c65001bfe): from y 71 the climb back bobbed, fell back onto
        // the climber's head and pushed him off the rungs to his death.
        assert!(
            back.is_some_and(|t| t < 60) && topped.is_some_and(|t| t < 200) && !died,
            "from y {y}: back on the head at {back:?}, the climber up at {topped:?}, a death {died}"
        );
    }
}

/// mp_ship's hold ladder, rungs on the face at y -78 from the floor at 56
/// to 615, its head (4332, -87, 615) on the lip across the face. On the
/// rungs past the head's height, master ce5fdb33 backed off the face, and
/// the climb fell short of the lip, dropped back onto the rungs and lost
/// about 100 ticks to an unstick spell on five of these nine starts (seeds
/// 189, 309, 503 and 631 of the stall sweep stalled there). Now
/// it climbs on over the top.
#[test]
#[ignore = "builds mp_ship's graph and runs a bot up a ladder from 5 starts; run with --ignored"]
fn a_bot_climbs_over_mp_ships_hold_ladder_top() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let fs = Rc::new(fs);
    let bsp = vcod_common::bsp::parse(&fs.read(&fs.resolve_map("mp_ship").unwrap()).unwrap())
        .expect("parse the bsp");
    let (foot, deck) = ([4332.0, -94.0, 56.1], [4352.0, -122.0, 600.1]);
    for x in [4328.0, 4330.0, 4332.8, 4335.0, 4337.0] {
        let mut now = Instant::now();
        let mut cfg = cfg(1, false, "dm");
        cfg.map = "mp_ship".into();
        let mut sv = vcod_server::Server::new(cfg, now);
        sv.load_world(vcod_server::world::World::from_bsp(&bsp, Some(&*fs)));
        sv.load_scripts(fs.clone()).expect("load the scripts");
        let slot = (0..600)
            .find_map(|_| {
                run(&mut sv, &mut now, 1);
                sv.bot_slots().into_iter().find(|s| {
                    sv.bot_body(*s).is_some_and(|b| b.playing)
                        && sv.test_nav_route(foot, deck).is_some()
                })
            })
            .expect("the bot plays on a built graph");
        sv.place_client(slot, [x, -94.0, 56.2], 90.0);
        sv.test_bot_goal(slot, Some(deck));
        let top = (0..260).any(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_body(slot)
                .is_some_and(|b| b.on_ground && b.origin[2] > 599.0)
        });
        assert!(
            top,
            "from x {x}: not over the top, at {:?}",
            sv.bot_body(slot).map(|b| b.origin)
        );
    }
}

/// mp_ship's mast ladder (rungs on the face at y -86.5 from the platform at
/// 896 to the spar at 1145): the head (3675, -95.1, 1147.1) stands on the
/// spar beside the rungs' top, and the creep back down from a running start
/// leaves their reach before it has dropped the 8 they hold from. Before,
/// the graph had no way down there; the creep from rest gets onto the rungs,
/// and a bot sent from the head to the platform climbs down.
#[test]
#[ignore = "builds mp_ship's graph and runs a bot down a ladder; run with --ignored"]
fn a_bot_climbs_down_mp_ships_mast_from_the_spar() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let fs = Rc::new(fs);
    let (head, foot) = ([3675.0, -95.1, 1147.2], [3675.0, -103.0, 896.2]);
    let mut cfg = cfg(1, false, "dm");
    cfg.map = "mp_ship".into();
    let (mut sv, mut now) = common::Boot::on(cfg).start(fs.clone());
    let slot = (0..600)
        .find_map(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_slots().into_iter().find(|s| {
                sv.bot_body(*s).is_some_and(|b| b.playing)
                    && sv.test_nav_route(head, foot).is_some()
            })
        })
        .expect("a route down from the spar");
    sv.place_client(slot, head, 0.0);
    sv.test_bot_goal(slot, Some(foot));
    let down = (0..200).any(|_| {
        run(&mut sv, &mut now, 1);
        sv.bot_body(slot)
            .is_some_and(|b| b.on_ground && (b.origin[2] - 896.1).abs() < 2.0)
    });
    assert!(
        down,
        "not down on the platform, at {:?}",
        sv.bot_body(slot).map(|b| b.origin)
    );
}

/// mp_depot's roof at 508 by the ladder at x -2750, and the ledges at 326
/// south and north of the ladder's foot. Bots sent from across the roof onto either ledge, seed 183's
/// way among them (west along y -1246 with the south ledge below), get
/// down without falling past the ledge to the yard at -24 and stand on it.
/// Off that turn a bot once left the lip of the drop onto the south ledge
/// at 81 units/s to the proving walk's 14 and fell; the drop is now a risky
/// edge and the bots back down the ladder.
#[test]
#[ignore = "builds mp_depot's graph and runs a bot 28 times down off its roof; run with --ignored"]
fn a_bot_gets_down_off_mp_depots_roof_onto_the_ledges() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let fs = Rc::new(fs);
    let bsp = vcod_common::bsp::parse(&fs.read(&fs.resolve_map("mp_depot").unwrap()).unwrap())
        .expect("parse bsp");
    let ledges = [[-2747.6, -1270.8, 326.2], [-2754.6, -1150.3, 326.2]];
    let mut failed = Vec::new();
    // Across the roof east of the ladder's head; (-2600, -1300) and
    // (-2730, -1300) stand on the floor at 344 south of it.
    let mut starts = Vec::new();
    for x in [-2600.0, -2650.0, -2700.0, -2730.0] {
        for y in [-1300.0, -1246.0, -1215.0, -1150.0] {
            if y != -1300.0 || x == -2650.0 || x == -2700.0 {
                starts.push([x, y]);
            }
        }
    }
    for ledge in ledges {
        for &[x, y] in &starts {
            let mut now = Instant::now();
            let mut cfg = cfg(1, false, "dm");
            cfg.map = "mp_depot".into();
            let mut sv = vcod_server::Server::new(cfg, now);
            sv.load_world(vcod_server::world::World::from_bsp(&bsp, Some(&*fs)));
            sv.load_scripts(fs.clone()).expect("load scripts");
            let slot = (0..900)
                .find_map(|_| {
                    run(&mut sv, &mut now, 1);
                    sv.bot_slots().into_iter().find(|s| {
                        sv.bot_body(*s).is_some_and(|b| b.playing)
                            && sv
                                .test_nav_route([-2714.2, -1217.0, 527.5], ledge)
                                .is_some()
                    })
                })
                .expect("the bot plays on the built graph");
            let (z, _) = sv.test_floor_under([x, y, 600.0]).expect("the roof");
            assert!(z > 500.0, "({x}, {y}) is on the roof, not at {z}");
            sv.place_client(slot, [x, y, z + 0.2], 180.0);
            sv.test_bot_goal(slot, Some(ledge));
            let mut lowest = f32::MAX;
            let on_ledge = (0..250).any(|_| {
                run(&mut sv, &mut now, 1);
                let b = sv.bot_body(slot).unwrap();
                lowest = lowest.min(b.origin[2]);
                b.on_ground
                    && (b.origin[2] - ledge[2]).abs() < 4.0
                    && (b.origin[0] - ledge[0]).hypot(b.origin[1] - ledge[1]) < 24.0
            });
            if !on_ledge || lowest < 320.0 {
                failed.push(([x, y], ledge, lowest, sv.bot_body(slot).map(|b| b.origin)));
            }
        }
    }
    assert!(
        failed.is_empty(),
        "(start, ledge, lowest z, at): {failed:?}"
    );
}

/// mp_ship's deep drops onto narrow floors: off the decks at 664, 535 and
/// 520, down 105 to 184, onto ledges a run at 190 units/s flies past. Bots
/// that ran off them landed on the floor beyond or slid over its far edge,
/// and died in the hold and on the decks under it. From every start a bot
/// comes down first within 32 of the node it drops to, on its floor.
#[test]
#[ignore = "builds mp_ship's graph and runs a bot down four drops from 5 starts each; run with --ignored"]
fn a_bot_comes_down_on_the_floor_a_deep_drop_leads_to() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let fs = Rc::new(fs);
    let bsp = vcod_common::bsp::parse(&fs.read(&fs.resolve_map("mp_ship").unwrap()).unwrap())
        .expect("parse the bsp");
    // Where the bot sets off on the top, and the floor it is sent to.
    let drops = [
        ([3328.0, -150.0, 664.125], [3391.0, -224.0, 480.125]),
        ([3328.0, 280.0, 664.125], [3390.0, 352.0, 480.125]),
        ([2824.0, 186.0, 520.125], [2781.0, 324.0, 415.125]),
        ([4927.0, 128.0, 535.125], [4832.0, 98.0, 400.125]),
    ];
    let mut failed = Vec::new();
    for (top, floor) in drops {
        for aside in [-8.0, -4.0, 0.0, 4.0, 8.0] {
            let mut now = Instant::now();
            let mut cfg = cfg(1, false, "dm");
            cfg.map = "mp_ship".into();
            let mut sv = vcod_server::Server::new(cfg, now);
            sv.load_world(vcod_server::world::World::from_bsp(&bsp, Some(&*fs)));
            sv.load_scripts(fs.clone()).expect("load the scripts");
            let slot = (0..600)
                .find_map(|_| {
                    run(&mut sv, &mut now, 1);
                    sv.bot_slots().into_iter().find(|s| {
                        sv.bot_body(*s).is_some_and(|b| b.playing)
                            && sv.test_nav_route(top, floor).is_some()
                    })
                })
                .expect("the bot plays on a built graph");
            let at = [top[0] + aside, top[1], top[2]];
            sv.place_client(slot, at, 0.0);
            sv.test_bot_goal(slot, Some(floor));
            let first = (0..200).find_map(|_| {
                run(&mut sv, &mut now, 1);
                let b = sv.bot_body(slot).unwrap();
                (b.on_ground && b.origin[2] < top[2] - 45.0).then_some(b.origin)
            });
            let on = |p: [f32; 3]| {
                (p[2] - floor[2]).abs() < 4.0 && (p[0] - floor[0]).hypot(p[1] - floor[1]) < 32.0
            };
            if !first.is_some_and(on) {
                failed.push((at, floor, first));
            }
        }
    }
    assert!(
        failed.is_empty(),
        "(start, floor, came down on): {failed:?}"
    );
}

/// Bots on mp_ship at a run by a lip their way stops or turns at, each at
/// the place and the pace one had there in a match four ticks before its
/// own momentum took it over: the hold's gangway at 342, the deck's step at
/// 503 and the mast platform at 1030. No body falls more than 250 at once
/// from there, the least that hurts.
#[test]
#[ignore = "builds mp_ship's graph and runs a bot at three lips; run with --ignored"]
fn a_bot_at_a_run_does_not_coast_over_a_lip() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR unset or has no main/: skipping");
        return;
    };
    let fs = Rc::new(fs);
    let bsp = vcod_common::bsp::parse(&fs.read(&fs.resolve_map("mp_ship").unwrap()).unwrap())
        .expect("parse the bsp");
    // The body, its velocity and where it is bound for.
    let lips = [
        (
            [4190.0, -187.0, 342.2],
            [189.0, 0.0],
            [4224.0, -188.0, 342.0],
        ),
        ([4803.0, 163.0, 503.2], [9.0, -169.0], [4768.0, 71.0, 394.0]),
        (
            [3568.0, 302.0, 1030.2],
            [113.0, 87.0],
            [3494.0, 319.0, 760.0],
        ),
    ];
    let mut failed = Vec::new();
    for (at, pace, to) in lips {
        let mut now = Instant::now();
        let mut cfg = cfg(1, false, "dm");
        cfg.map = "mp_ship".into();
        let mut sv = vcod_server::Server::new(cfg, now);
        sv.load_world(vcod_server::world::World::from_bsp(&bsp, Some(&*fs)));
        sv.load_scripts(fs.clone()).expect("load the scripts");
        let slot = (0..600)
            .find_map(|_| {
                run(&mut sv, &mut now, 1);
                sv.bot_slots().into_iter().find(|s| {
                    sv.bot_body(*s).is_some_and(|b| b.playing)
                        && sv.test_nav_route(at, to).is_some()
                })
            })
            .expect("the bot plays on a built graph");
        // Onto the ground there first, then off at the pace.
        sv.place_client(slot, at, 0.0);
        sv.test_bot_goal(slot, Some(at));
        run(&mut sv, &mut now, 3);
        sv.test_set_client_origin(slot, at);
        sv.test_set_client_velocity(slot, [pace[0], pace[1], 0.0]);
        sv.test_bot_goal(slot, Some(to));
        let (mut stood, mut fall) = (at[2], 0.0f32);
        for _ in 0..60 {
            run(&mut sv, &mut now, 1);
            let b = sv.bot_body(slot).unwrap();
            if b.dead {
                fall = f32::INFINITY;
                break;
            }
            if b.on_ground || b.on_ladder {
                fall = fall.max(stood - b.origin[2]);
                stood = b.origin[2];
            }
        }
        if fall > 250.0 {
            failed.push((at, to, fall));
        }
    }
    assert!(failed.is_empty(), "(from, bound for, fell): {failed:?}");
}

/// Six shooting bots on a United Offensive server (protocol 22) in stock
/// `tdm` on mp_cassino for 90 s of game time: they fight with the weapons
/// UO's menus offer, never a light machine gun (UO fires one only off its
/// bipod) and never their own frag, sprint most of the long straight legs
/// they run, and no bot spends 12 s of play without an enemy within 150
/// units of one spot (a sniper holding a long duel stands
/// still on purpose), seated or not: they board, drive and leave the map's
/// tanks. Needs `COD_DIR` at a UO install.
#[test]
#[ignore = "builds mp_cassino's UO graph and runs 6 bots for 90 s of game time, ~6 s; run with --ignored"]
fn uo_bots_fight_and_sprint_in_tdm() {
    if vcod_common::testing::uo_fs().is_none() {
        eprintln!("COD_DIR has no uo/: skipping");
        return;
    }
    // `SEED=<odd n>` replays another game.
    uo_tdm_game(
        std::env::var("SEED").map_or(1, |v| v.parse().expect("SEED")),
        true,
    );
}

/// mp_cassino's roof dent at (4948, -1413, 280), off the graph between
/// roof nodes at 303 and walled 23 units high on every side: only a jump
/// gets out. Seed 17 on master 973e0e94 dropped a bot into it off the walk
/// from (4938, -1393, 303) to (4991, -1440, 303) and held it there 12 s,
/// pressing at the node at 280 beyond the wall.
#[test]
#[ignore = "builds mp_cassino's UO graph and runs a bot for 30 s of game time; run with --ignored"]
fn a_uo_bot_in_mp_cassinos_roof_dent_jumps_out() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        eprintln!("COD_DIR has no uo/: skipping");
        return;
    };
    let mut cfg = cfg(1, false, "tdm");
    cfg.map = "mp_cassino".into();
    let (mut sv, mut now) = common::Boot {
        proto: Some(&vcod_common::net::protocol::PROTOCOL_V22),
        cvars: &[("vc_bot_vehicles", "0")],
        ..common::Boot::on(cfg)
    }
    .start(fs);
    let goal = [4896.0, -1337.0, 280.0];
    let slot = (0..900)
        .find_map(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_slots().into_iter().find(|s| {
                sv.bot_body(*s).is_some_and(|b| b.playing)
                    && sv.test_nav_route([4944.0, -1433.0, 303.0], goal).is_some()
            })
        })
        .expect("the bot plays on the built graph");
    for spot in [[4951.7, -1414.5, 280.125], [4943.0, -1418.0, 280.125]] {
        sv.place_client(slot, spot, 180.0);
        sv.test_bot_goal(slot, Some(goal));
        let out = (0..300).any(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_body(slot).is_some_and(|b| {
                b.on_ground && (b.origin[0] - 4948.0).hypot(b.origin[1] + 1413.0) > 40.0
            })
        });
        assert!(
            out,
            "from {spot:?} still in the dent at {:?}",
            sv.bot_body(slot).map(|b| b.origin)
        );
    }
}

/// The games of [`uo_bots_fight_and_sprint_in_tdm`] that failed it before
/// the fixes they name and two more, with vehicles
/// off for two, one thread each.
#[test]
#[ignore = "runs eight 90 s mp_cassino UO games, ~8 s on 8 threads; run with --ignored"]
fn uo_tdm_games_that_stalled_or_never_sprinted() {
    if vcod_common::testing::uo_fs().is_none() {
        return;
    }
    // Seed, vehicles: 13 pre-aim off the sprint, 43 two exits on one frame
    // (a driver and a gunner leave one tank a frame apart; seed 15's game
    // lost that pair to the grenade rules' draws and stalls a bot on a
    // ledge instead), 25 a tank's headway, 33 sprint legs, 17 a tank's
    // gunner taking a wheel with its headway spent and 19 a driver idle by
    // a spot its hull came no nearer; with
    // vehicles off, 31 a stall, and 1 the standoff of a bot circling behind teammates on the sights for 12 s, gone
    // once a cover spot held at a death is let go. Seed 45's
    // rider headway is fixed, but its game now dithers a tank elsewhere.
    let games = [
        (43, true),
        (17, true),
        (13, true),
        (19, true),
        (25, true),
        (33, true),
        (31, false),
        (1, false),
    ];
    std::thread::scope(|s| {
        let runs: Vec<_> = games
            .iter()
            .map(|&(seed, vehicles)| {
                std::thread::Builder::new()
                    .name(format!("seed {seed} vehicles {vehicles}"))
                    .spawn_scoped(s, move || uo_tdm_game(seed, vehicles))
                    .unwrap()
            })
            .collect();
        let failed: Vec<_> = runs
            .into_iter()
            .zip(games)
            .filter_map(|(r, g)| r.join().is_err().then_some(g))
            .collect();
        assert!(failed.is_empty(), "failed (seed, vehicles): {failed:?}");
    });
}

/// One game of [`uo_bots_fight_and_sprint_in_tdm`].
fn uo_tdm_game(seed: u64, vehicles: bool) {
    let fs = vcod_common::testing::uo_fs().expect("uo/");
    let mut cfg = cfg(6, true, "tdm");
    cfg.map = "mp_cassino".into();
    let (mut sv, mut now) = common::Boot {
        proto: Some(&vcod_common::net::protocol::PROTOCOL_V22),
        cvars: if vehicles {
            &[]
        } else {
            &[("vc_bot_vehicles", "0")]
        },
        prep: Some(&|sv: &mut vcod_server::Server| sv.test_seed_rng(seed)),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    let mut hist: [std::collections::VecDeque<[f32; 3]>; 8] = Default::default();
    // Bot-ticks on foot out of a fight: what a sprint leg is a share of.
    let (mut sprints, mut legs, mut foot) = (0, 0, 0);
    for tick in 0..1800 {
        run(&mut sv, &mut now, 1);
        for slot in sv.bot_slots() {
            // A deployed LMG holds still on purpose.
            let Some(b) = sv.bot_body(slot).filter(|b| b.playing && !b.deployed) else {
                hist[slot].clear();
                continue;
            };
            sprints += usize::from(b.sprinting);
            legs += usize::from(b.sprint_leg);
            // An engaged bot holds still to shoot, and a driver for a
            // teammate walking up to board; the window counts the rest.
            if b.engaged || b.crew_wait {
                continue;
            }
            foot += usize::from(b.seat.is_none());
            let h = &mut hist[slot];
            h.push_back(b.origin);
            if h.len() > 240 {
                h.pop_front();
            }
            let first = h[0];
            let still = h.len() == 240
                && h.iter().all(|p| {
                    (0..3).map(|i| (p[i] - first[i]).powi(2)).sum::<f32>() < 150.0 * 150.0
                });
            assert!(
                !still,
                "tick {tick}: bot {slot} 12 s at {first:?} seat {:?}",
                b.seat
            );
        }
    }
    let kills: Vec<Vec<String>> = sv
        .script_log()
        .iter()
        .filter_map(|l| {
            // Not the `TANK;` of a `D;` line's `MOD_CRUSH_TANK`.
            l.trim_end()
                .split_once("K;")
                .filter(|(pre, _)| !pre.ends_with(|c: char| c.is_ascii_alphanumeric()))
                .map(|(_, k)| k)
        })
        .map(|k| k.split(';').map(str::to_string).collect())
        .collect();
    eprintln!(
        "{} kills, {sprints} sprinting bot-ticks, {legs} on sprint legs of {foot} on foot",
        kills.len()
    );
    assert!(kills.len() >= 5, "only {} kills in 90 s", kills.len());
    for k in &kills {
        // victim guid, num, team, name, attacker guid, num, team, name,
        // weapon, damage, means of death, hit location
        let (weapon, mod_) = (&k[8], &k[10]);
        let frag = ["grenade", "granate", "frag"]
            .iter()
            .any(|g| weapon.contains(g));
        assert!(
            !(k[1] == k[5] && frag),
            "a bot's own frag killed it ({mod_}): {k:?}"
        );
    }
    // How many sprint legs a game routes over rides the seed, and of
    // those a bot sprints the ones it has the breath for. The floor is a
    // share, under the low seeds, so a game that routes no leg at all
    // fails and a short-legged seed does not.
    assert!(
        legs * 100 >= foot,
        "only {legs} bot-ticks on sprint legs of {foot} on foot"
    );
    assert!(
        sprints * 2 >= legs,
        "{sprints} sprinting bot-ticks of {legs} on sprint legs"
    );
    // Stock UO tdm reads `level.teamkill_penalty`, which nothing sets, on a
    // death to no player (a tank its own attacker): retail's own error,
    // which it runs on past below `developer 1` (coduo-vehicles.md 11.6,
    // cod11-gsc-language.md "Runtime errors below developer 1").
    let aborts: Vec<String> = sv
        .script_aborts()
        .into_iter()
        .filter(|a| !a.starts_with("maps/mp/gametypes/tdm::Callback_PlayerKilled:815:"))
        .collect();
    assert_eq!(aborts, Vec::<String>::new());
}

/// United Offensive's walled-in spawns: mp_cassino's allied upper floor at
/// (180, 1150, 208), whose way down is a window sill 240 over the street,
/// and mp_streets' allied rooms at (-260, -6900, 8), left by a window
/// whose sill a standing body fits on only off every lattice line, and
/// the three rooms left only by a crouched jump through a window
/// (mp_cassino's axis room, mp_streets' at z 101 and -24). A bot placed in
/// each leaves within 30 s of game time. Needs `COD_DIR` at a UO install.
#[test]
#[ignore = "builds mp_cassino's and mp_streets' UO graphs and runs a bot in five rooms, ~5 s; run with --ignored"]
fn uo_bots_leave_their_walled_in_spawns() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    // A map, a spot, and the box the bot has to leave.
    type Case = (&'static str, [f32; 3], [f32; 3], [f32; 3]);
    let cases: [Case; 5] = [
        (
            "mp_cassino",
            [180.0, 1150.0, 224.0],
            [130.0, 990.0, 190.0],
            [240.0, 1350.0, 300.0],
        ),
        (
            "mp_streets",
            [-230.0, -6860.0, 24.0],
            [-370.0, -7080.0, 0.0],
            [-155.0, -6780.0, 100.0],
        ),
        // The rooms left only by a crouched jump through a window: the
        // bot is out once it is below the sill's floor.
        (
            "mp_cassino",
            [5420.0, -1500.0, 144.0],
            [5200.0, -1760.0, 100.0],
            [5620.0, -1220.0, 300.0],
        ),
        (
            "mp_streets",
            [430.0, -6740.0, 117.0],
            [240.0, -6950.0, 90.0],
            [620.0, -6520.0, 300.0],
        ),
        (
            "mp_streets",
            [580.0, -3250.0, -8.0],
            [440.0, -3415.0, -40.0],
            [720.0, -3070.0, 60.0],
        ),
    ];
    for (map, spot, lo, hi) in cases {
        let mut cfg = cfg(1, false, "tdm");
        cfg.map = map.into();
        let (mut sv, mut now) = common::Boot {
            proto: Some(&vcod_common::net::protocol::PROTOCOL_V22),
            ..common::Boot::on(cfg)
        }
        .start(fs.clone());
        let slot = (0..400)
            .find_map(|_| {
                run(&mut sv, &mut now, 1);
                sv.bot_slots()
                    .into_iter()
                    .find(|s| sv.bot_body(*s).is_some_and(|b| b.playing))
            })
            .expect("the bot plays");
        sv.place_client(slot, spot, 0.0);
        let inside = |p: [f32; 3]| (0..3).all(|i| p[i] > lo[i] && p[i] < hi[i]);
        let out = (0..600).any(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_body(slot)
                .is_some_and(|b| b.playing && !inside(b.origin))
        });
        assert!(
            out,
            "{map}: from {spot:?} still in at {:?}",
            sv.bot_body(slot).map(|b| b.origin)
        );
    }
}

/// Two bots, one a side, play UO base assault on mp_foy with nobody
/// shooting: each, a lone attacker, fetches rocket launchers, breaches the
/// other side's bases from a stand with a shot at them, plants and sees
/// the charge off, until one side has no base left. Bases take three direct rockets here (`scr_bas_basehealth 3000`);
/// the stock 24500 is 25, and the round runs half an hour. Needs `COD_DIR`
/// at a UO install.
#[test]
#[ignore = "builds mp_foy's UO graph and its rebuilds, runs 2 bots for up to 29 min of game time, ~2 min; run with --ignored"]
fn uo_bots_breach_bases_until_a_bas_round_ends() {
    for map in bas_maps() {
        bas_round(&map, 2, false);
    }
}

/// Four bots, two a side, shooting: an attacker and a defender each. The
/// planter holds its charge's room against the defuse and clears the blast
/// before it goes, and no bot fires a rocket at an enemy close enough to
/// take it too. Needs `COD_DIR` at a UO install.
#[test]
#[ignore = "builds mp_foy's UO graph and its rebuilds, runs 4 bots for up to 29 min of game time; run with --ignored"]
fn four_shooting_uo_bots_end_a_bas_round() {
    for map in bas_maps() {
        let Some(sv) = bas_round(&map, 4, true) else {
            return;
        };
        own_rocket_kills(&sv);
    }
}

fn own_rocket_kills(sv: &vcod_server::Server) {
    for k in kills(sv) {
        let (weapon, mod_) = (&k[8], &k[10]);
        let rocket = ["bazooka", "panzerschreck", "panzerfaust"]
            .iter()
            .any(|r| weapon.contains(r));
        // UO's lines can log 0 for both numbers; the names tell.
        assert!(
            !(k[1] == k[5] && k[3] == k[7] && rocket),
            "a bot's own rocket killed it ({mod_}): {k:?}"
        );
    }
}

/// Four bots, two a side, nobody shooting: a defender that cannot shoot
/// attacks too, on another base than its partner's, and defuses only a
/// charge it passes near, so a charge goes off while its base's side is
/// away. Needs `COD_DIR` at a UO install.
#[test]
#[ignore = "builds mp_foy's UO graph and its rebuilds, runs 4 bots for up to 29 min of game time; run with --ignored"]
fn four_uo_bots_end_a_bas_round_without_shooting() {
    for map in bas_maps() {
        bas_round(&map, 4, false);
    }
}

/// The maps the bas gates play: `BAS_MAP`, a comma list or `all` for the
/// five stock bas maps, mp_foy by default.
fn bas_maps() -> Vec<String> {
    match std::env::var("BAS_MAP").as_deref() {
        Ok("all") => [
            "mp_foy",
            "mp_italy",
            "mp_kursk",
            "mp_ponyri",
            "mp_rhinevalley",
        ]
        .map(String::from)
        .to_vec(),
        Ok(list) => list.split(',').map(String::from).collect(),
        Err(_) => vec!["mp_foy".into()],
    }
}

/// The script log's kills: victim guid, num, team, name, attacker guid,
/// num, team, name, weapon, damage, means of death, hit location.
fn kills(sv: &vcod_server::Server) -> Vec<Vec<String>> {
    sv.script_log()
        .iter()
        .filter_map(|l| {
            // Not the `TANK;` of a `D;` line's `MOD_CRUSH_TANK`.
            l.trim_end()
                .split_once("K;")
                .filter(|(pre, _)| !pre.ends_with(|c: char| c.is_ascii_alphanumeric()))
                .map(|(_, k)| k)
        })
        .map(|k| k.split(';').map(str::to_string).collect())
        .collect()
}

/// `bots` bots play `map`'s bas round, seed 7 (`BOTS_SEED`; the seed is
/// made odd), three rockets a base (`BAS_HEALTH`, 3000; stock is 24500);
/// the round has to end on its bases. `None` without a UO install.
fn bas_round(map: &str, bots: usize, shoot: bool) -> Option<vcod_server::Server> {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        eprintln!("COD_DIR has no uo/: skipping");
        return None;
    };
    let mut cfg = cfg(bots, shoot, "bas");
    cfg.map = map.into();
    let health = std::env::var("BAS_HEALTH").unwrap_or_else(|_| "3000".into());
    let (mut sv, mut now) = common::Boot {
        proto: Some(&vcod_common::net::protocol::PROTOCOL_V22),
        cvars: &[("scr_bas_basehealth", &health)],
        prep: Some(&|sv: &mut vcod_server::Server| {
            sv.test_seed_rng(
                std::env::var("BOTS_SEED").map_or(7, |v| v.parse().expect("BOTS_SEED")),
            );
        }),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    let count = |sv: &vcod_server::Server, event: &str| {
        sv.script_log()
            .iter()
            .filter(|l| l.trim_end().ends_with(event))
            .count()
    };
    let mut first = None;
    let mut end = None;
    // `BAS_TRACE=1`: the bots (clip, engaged, waypoint) and the bases
    // every 5 s (`BAS_TRACE_EVERY` ticks), and each `A;`, `K;` and `D;` line.
    let trace = std::env::var_os("BAS_TRACE").is_some();
    let mut logged = 0;
    for tick in 0..BAS_ROUND_TICKS {
        run(&mut sv, &mut now, 1);
        if trace {
            let log = sv.script_log();
            // A restart starts a new log.
            if log.len() < logged {
                logged = 0;
            }
            for l in &log[logged..] {
                if l.contains("A;") || l.contains("K;") || l.contains("D;") {
                    eprintln!("{tick}: {}", l.trim_end());
                }
            }
            logged = log.len();
            let every = std::env::var("BAS_TRACE_EVERY").map_or(100, |v| v.parse().unwrap());
            if tick % every == 0 {
                for slot in sv.bot_slots() {
                    let team = sv.bot_team(slot);
                    if let Some(b) = sv.bot_body(slot) {
                        let wp = sv.bot_waypoints(slot).0;
                        eprintln!(
                            "{tick}: bot {slot} team {team} at {:?} dead {} hp {} clip {} engaged {} wp {:?}",
                            b.origin.map(|v| v as i32),
                            b.dead,
                            b.health,
                            b.clip,
                            b.engaged,
                            wp.map(|w| w.map(|v| v as i32))
                        );
                    }
                }
                if let Some(vcod_server::game::script::UoObjectives::Bas(bases)) = sv.bot_uo() {
                    for b in bases {
                        eprintln!(
                            "{tick}: base team {} at {:?} breached {} planted {} blows_in {:?} charge {:?}",
                            b.team,
                            b.at.map(|v| v as i32),
                            b.breached,
                            b.planted,
                            b.blows_in,
                            b.charge.map(|c| c.1.map(|v| v as i32))
                        );
                    }
                }
            }
        }
        if first.is_none() && count(&sv, "bas_breached") > 0 {
            first = Some(tick);
        }
        // `bas.gsc`'s round end logs the winners (`W;`).
        if sv.script_log().iter().any(|l| l.starts_with("W;")) {
            end = Some(tick);
            break;
        }
    }
    eprintln!(
        "{map}: {bots} bots, shoot {shoot}: first breach at tick {first:?}, round over at {end:?}: \
         {} breached, {} planted, {} destroyed, {} defused, {} kills, {} boardings",
        count(&sv, "bas_breached"),
        count(&sv, "bas_planted"),
        count(&sv, "bas_destroyed"),
        count(&sv, "bas_defused"),
        kills(&sv).len(),
        sv.bot_slots()
            .iter()
            .filter_map(|s| sv.bot_body(*s))
            .map(|b| b.boardings)
            .sum::<u32>(),
    );
    assert!(
        first.is_some_and(|t| t < BAS_BREACH_TICKS),
        "no base breached in {} s",
        BAS_BREACH_TICKS / 20
    );
    assert!(end.is_some(), "the round never ended on its bases");
    assert!(
        count(&sv, "bas_destroyed") >= 3,
        "the round ended on its clock"
    );
    // Stock `BaseAssault_bomb_think` decrements a `count` it never sets
    // when a charge's trigger fires outside a round, and at `developer 0`
    // runs on to compare it: a bot looking at a live charge in the
    // end-of-round delay.
    let aborts: Vec<String> = sv
        .script_aborts()
        .into_iter()
        .filter(|a| {
            !["3152:", "3153:"].iter().any(|l| {
                a.starts_with(&format!(
                    "maps/mp/gametypes/bas::BaseAssault_bomb_think:{l}"
                ))
            })
        })
        .collect();
    assert_eq!(aborts, Vec::<String>::new());
    Some(sv)
}

/// The same seeded bas match twice in one process, the second beside a
/// match without shooting on the map and a busy thread, all three on one
/// nav cache: both play out alike. The cache once keyed a rebuild on the
/// brush links alone, so a gate got the graph whichever test beside it
/// reached those links first had built round its own vehicles. Needs `COD_DIR` at a UO install.
#[test]
#[ignore = "builds mp_foy's UO graph and its rebuilds, runs three 4-bot matches of 4 min of game time, ~2 min; run with --ignored"]
fn a_seeded_bas_match_replays_beside_another() {
    if vcod_common::testing::uo_fs().is_none() {
        return;
    }
    vcod_server::nav::clear_cache();
    let first = bas_fingerprint(true);
    vcod_server::nav::clear_cache();
    let done = std::sync::atomic::AtomicBool::new(false);
    let again = std::thread::scope(|s| {
        s.spawn(|| bas_fingerprint(false));
        s.spawn(|| {
            let mut x = 1u64;
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1));
            }
        });
        let again = bas_fingerprint(true);
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        again
    });
    assert_eq!(
        first.len(),
        again.len(),
        "the matches ran different lengths"
    );
    let diverged = first.iter().zip(&again).position(|(a, b)| a != b);
    assert_eq!(
        diverged,
        None,
        "the replay diverged at {:?}",
        diverged.map(|i| (&first[i], &again[i]))
    );
}

/// Four bots on mp_foy's bas round, seed 7, shooting or not, for
/// `BAS_FINGERPRINT_TICKS`: every 20 ticks each bot's origin and health,
/// then each new script log line.
fn bas_fingerprint(shoot: bool) -> Vec<String> {
    let fs = vcod_common::testing::uo_fs().expect("a UO install");
    let mut cfg = cfg(4, shoot, "bas");
    cfg.map = "mp_foy".into();
    let (mut sv, mut now) = common::Boot {
        proto: Some(&vcod_common::net::protocol::PROTOCOL_V22),
        cvars: &[("scr_bas_basehealth", "3000")],
        prep: Some(&|sv: &mut vcod_server::Server| {
            sv.test_seed_rng(7);
        }),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    let mut out = Vec::new();
    let mut logged = 0;
    for tick in 0..BAS_FINGERPRINT_TICKS {
        run(&mut sv, &mut now, 1);
        let log = sv.script_log();
        if log.len() < logged {
            logged = 0;
        }
        out.extend(
            log[logged..]
                .iter()
                .map(|l| format!("{tick}: {}", l.trim_end())),
        );
        logged = log.len();
        if tick % 20 == 0 {
            for slot in sv.bot_slots() {
                if let Some(b) = sv.bot_body(slot) {
                    out.push(format!("{tick}: bot {slot} {:?} {}", b.origin, b.health));
                }
            }
        }
    }
    out
}

/// Four minutes: past the first breaches and the rebuilds after them.
const BAS_FINGERPRINT_TICKS: usize = 4 * 60 * 20;

/// `scr_bas_roundlength` is 30 minutes; the round ends by then whatever
/// the bases did, so the gate stops short of it.
const BAS_ROUND_TICKS: usize = 29 * 60 * 20;
const BAS_BREACH_TICKS: usize = 5 * 60 * 20;

/// mp_foy's hollow at (4620, -2225, -14): its rims stand 38 to 58 over its
/// floor, and the graph drops into it with no way out, so a roam from in
/// it picks only its own nodes. Master 447d904f's UO tdm seed 51 held a bot
/// there 751 bot-ticks, jumping at the lip of a marginal edge out that the
/// graph no longer proves; now a bot in it types `kill`.
#[test]
#[ignore = "builds mp_foy's UO graph and runs a bot for 20 s of game time; run with --ignored"]
fn a_bot_in_mp_foys_hollow_kills_itself() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        eprintln!("COD_DIR has no uo/: skipping");
        return;
    };
    let mut cfg = cfg(1, false, "tdm");
    cfg.map = "mp_foy".into();
    let (mut sv, mut now) = common::Boot {
        proto: Some(&vcod_common::net::protocol::PROTOCOL_V22),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    let slot = (0..2000)
        .find_map(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_slots()
                .into_iter()
                .find(|s| sv.bot_body(*s).is_some_and(|b| b.playing))
        })
        .expect("the bot plays");
    // The graph builds on its own thread; a bot off it does not roam.
    assert!(
        (0..2000).any(|_| {
            run(&mut sv, &mut now, 1);
            sv.test_nav_route([4612.0, -2234.0, -15.0], [4652.0, -2208.0, -13.0])
                .is_some()
        }),
        "no graph"
    );
    sv.place_client(slot, [4635.0, -2241.0, -12.0], 0.0);
    let died = (0..400).any(|_| {
        run(&mut sv, &mut now, 1);
        sv.bot_body(slot).is_some_and(|b| b.dead)
    });
    assert!(
        died,
        "still in the hollow at {:?}",
        sv.bot_body(slot).map(|b| b.origin)
    );
}

/// Two shooting bots fight in stock `tdm` on `map` until one yells: its
/// `mr` on a quick-message menu runs `_teams.gsc`'s `doQuickMessage`, the
/// one script that puts up the quick-message head icon (bots/yell.rs).
fn a_fighting_bot_yells_on(
    fs: vcod_common::pk3::Pk3Fs,
    protocol: &'static vcod_common::net::protocol::Cod1Wire,
    map: &str,
) {
    let mut cfg = cfg(2, true, "tdm");
    cfg.map = map.into();
    let (mut sv, mut now) = common::Boot {
        proto: Some(protocol),
        cvars: &[("vc_bot_vehicles", "0")],
        ..common::Boot::on(cfg)
    }
    .start(fs);
    run(&mut sv, &mut now, 100);
    let slots = sv.bot_slots();
    let pair = [slots[0], slots[1]];
    let spot = fight_spot(&sv, sv.bot_body(slots[0]).unwrap().origin);
    face_off(&mut sv, pair, spot);
    // A yell is a roll (bots/yell.rs); five minutes give a few dozen.
    for tick in 0..6000 {
        run(&mut sv, &mut now, 1);
        if tick % 50 == 0 {
            let (ba, bb) = (
                sv.bot_body(slots[0]).unwrap(),
                sv.bot_body(slots[1]).unwrap(),
            );
            if ba.playing && bb.playing {
                face_off(&mut sv, pair, spot);
            }
        }
        if slots.iter().any(|&s| {
            sv.client_field(s, "headicon").as_deref() == Some("gfx/hud/headicon@quickmessage")
        }) {
            return;
        }
    }
    panic!("five minutes of fighting on {map} and no bot yelled");
}

#[test]
fn a_fighting_bot_yells_a_stock_quick_message() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR has no 1.1 install: skipping");
        return;
    };
    a_fighting_bot_yells_on(fs, &vcod_common::net::protocol::PROTOCOL_V1, MAP);
}

/// As [`a_fighting_bot_yells_a_stock_quick_message`] on 1.5's `main/`;
/// needs `COD_DIR` at a 1.5 install (a UO one's `main/` is 1.5).
#[test]
fn a_fighting_15_bot_yells_a_stock_quick_message() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        eprintln!("COD_DIR unset: skipping");
        return;
    };
    let v6 = &vcod_common::net::protocol::PROTOCOL_V6;
    if vcod_server::server::install_protocol(&fs).transport.version != v6.transport.version {
        eprintln!("COD_DIR is not a 1.5 install: skipping");
        return;
    }
    a_fighting_bot_yells_on(fs, v6, MAP);
}

/// As [`a_fighting_bot_yells_a_stock_quick_message`] on United Offensive;
/// needs `COD_DIR` at a UO install.
#[test]
fn a_fighting_uo_bot_yells_a_stock_quick_message() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        eprintln!("COD_DIR has no uo/: skipping");
        return;
    };
    a_fighting_bot_yells_on(fs, &vcod_common::net::protocol::PROTOCOL_V22, "mp_cassino");
}

/// mp_rhinevalley's suspended panzerschreck at (1938, -2254, 2054)
/// (`spawnflags 9`) is tapped from either side of its corridor and from
/// the stairs below, by a lone `bas` bot holding its rifle and an empty
/// bazooka, so the pickup has to swap. At the last start a corner stands
/// between its eye and the launcher: three taps there took nothing, and the
/// bot went for another one. Needs `COD_DIR` at a UO install.
#[test]
#[ignore = "builds mp_rhinevalley's UO graph and runs a bot from four starts, ~55 s; run with --ignored"]
fn a_bas_bot_taps_mp_rhinevalleys_corridor_launcher() {
    if vcod_common::testing::uo_fs().is_none() {
        eprintln!("COD_DIR has no uo/: skipping");
        return;
    }
    for (start, within) in [
        ([2002.0, -2254.0, 2017.0], 600),
        ([1874.0, -2254.0, 2001.0], 600),
        ([1700.0, -2254.0, 1940.0], 600),
        ([1903.3, -2280.1, 2008.1], 200),
    ] {
        let fs = vcod_common::testing::uo_fs().unwrap();
        let mut c = cfg(1, false, "bas");
        c.map = "mp_rhinevalley".into();
        let (mut sv, mut now) = common::Boot {
            proto: Some(&vcod_common::net::protocol::PROTOCOL_V22),
            ..common::Boot::on(c)
        }
        .start(fs);
        let schreck = sv
            .defs()
            .weapon_index("panzerschreck_mp")
            .expect("the panzerschreck") as u8;
        // Set down on its first tick in play, before it walks to the
        // launcher by its spawn.
        let slot = loop {
            run(&mut sv, &mut now, 1);
            if let Some(&s) = sv.bot_slots().first()
                && sv.bot_body(s).is_some_and(|b| b.playing)
            {
                break s;
            }
        };
        sv.place_client(slot, start, 0.0);
        assert!(sv.test_give_weapon(slot, "bazooka_mp"));
        let took = (0..within).find(|_| {
            run(&mut sv, &mut now, 1);
            sv.bot_body(slot).is_some_and(|b| b.weapon == schreck)
        });
        eprintln!("from {start:?}: the panzerschreck in hand at tick {took:?}");
        assert!(
            took.is_some(),
            "from {start:?}: no panzerschreck in {within} ticks"
        );
    }
}

/// The install's stock paks with a stock map on them: `main/`'s (1.1's or
/// 1.5's), and on a UO install `uo/`'s over it. `None` without `COD_DIR`.
fn stock_installs() -> Option<Vec<(&'static str, Rc<vcod_common::pk3::Pk3Fs>, &'static str)>> {
    let mut out = vec![(
        "main",
        Rc::new(vcod_common::testing::stock_fs()?),
        "mp_carentan",
    )];
    let root = vcod_common::testing::install_root("COD_DIR", "cod1", "main")?;
    if root.join("uo").is_dir() {
        out.push(("uo", Rc::new(vcod_common::testing::uo_fs()?), "mp_arnhem"));
    }
    Some(out)
}

/// The bots' fuse and defuse hold on `map` under `gametype`, its level
/// loaded off `fs`.
fn bomb_times(
    fs: &Rc<vcod_common::pk3::Pk3Fs>,
    map: &str,
    gametype: &str,
) -> (Option<i32>, Option<i32>) {
    let mut c = cfg(0, false, gametype);
    c.map = map.into();
    let (sv, _) = common::Boot::on(c).start(fs.clone());
    sv.test_bomb_times()
}

/// The whole seconds of the first `<lhs> = N;` in `fs`'s stock `sd.gsc`,
/// as ms.
fn stock_seconds(fs: &vcod_common::pk3::Pk3Fs, lhs: &str) -> i32 {
    let text = vcod_common::testing::stock_file(fs, "maps/mp/gametypes/sd.gsc");
    let text = String::from_utf8_lossy(&text);
    let at = text
        .find(&format!("{lhs} = "))
        .unwrap_or_else(|| panic!("no `{lhs} = ` in the stock sd.gsc"))
        + lhs.len()
        + 3;
    let n: String = text[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    n.parse::<i32>().expect("whole seconds") * 1000
}

/// The bots' S&D fuse is `bomb_countdown`'s `countdowntime` in the
/// install's stock `sd.gsc`, 1.1's, 1.5's and UO's alike.
#[test]
#[ignore = "loads an sd level per install, ~1 s; run with --ignored"]
fn the_fuse_matches_the_stock_script() {
    let Some(installs) = stock_installs() else {
        eprintln!("COD_DIR unset: skipping");
        return;
    };
    for (dir, fs, map) in installs {
        let stock = stock_seconds(&fs, "countdowntime");
        assert_eq!(bomb_times(&fs, map, "sd").0, Some(stock), "{dir}'s sd.gsc");
    }
}

/// The bots' S&D defuse hold is `level.defusetime` in the install's stock
/// `sd.gsc`.
#[test]
#[ignore = "loads an sd level per install, ~1 s; run with --ignored"]
fn the_defuse_time_matches_the_stock_script() {
    let Some(installs) = stock_installs() else {
        eprintln!("COD_DIR unset: skipping");
        return;
    };
    for (dir, fs, map) in installs {
        let stock = stock_seconds(&fs, "level.defusetime");
        assert_eq!(bomb_times(&fs, map, "sd").1, Some(stock), "{dir}'s sd.gsc");
    }
}

/// Off S&D no level runs a bomb: neither time is known.
#[test]
#[ignore = "loads a tdm level per install, ~1 s; run with --ignored"]
fn the_bomb_times_are_none_off_sd() {
    let Some(installs) = stock_installs() else {
        eprintln!("COD_DIR unset: skipping");
        return;
    };
    for (dir, fs, map) in installs {
        assert_eq!(bomb_times(&fs, map, "tdm"), (None, None), "{dir}");
    }
}

/// A player on mp_carentan's `tdm` allies with `vc_bot_follow 1` and four
/// allied bots behind him on a clear street 1200 units long from a spawn,
/// sampled every 8 units with no step over 16, so neither a fence between
/// samples nor a curb can hide. The player stands 464 units down it facing
/// along it, the bots between him and the spawn.
struct FollowStreet {
    sv: vcod_server::Server,
    cl: vcod_common::net::NetClient<common::ClientEnd>,
    q: Rc<std::cell::RefCell<common::Queues>>,
    now: Instant,
    me: usize,
    bots: Vec<usize>,
    /// `ground[i]` is 8 (i + 1) units from the spawn.
    ground: Vec<[f32; 3]>,
    /// The street's heading, degrees.
    yaw: f32,
    /// A cmd standing still, the view along the street.
    hold: vcod_common::net::msg::UserCmd,
}

impl FollowStreet {
    /// `None` without a 1.1 install.
    fn new() -> Option<Self> {
        let fs = Rc::new(vcod_common::testing::game_fs_11()?);
        let cfg = vcod_server::ServerConfig {
            max_clients: 8,
            bots: 0,
            bots_shoot: true,
            ..common::cfg(MAP, "tdm")
        };
        let (mut sv, mut now) = common::Boot {
            proto: Some(&vcod_common::net::protocol::PROTOCOL_V1),
            cvars: &[("sv_pure", "0"), ("vc_bot_follow", "1")],
            ..common::Boot::on(cfg)
        }
        .start(fs.clone());
        let q = Rc::new(std::cell::RefCell::new(common::Queues::default()));
        let (cl, join) = common::join(&mut sv, &q, &mut now, "allies", "m1carbine_mp");
        assert!(join.findings().is_empty(), "{}", join.summary());
        let p = cl.protocol();
        let me = cl
            .snapshots()
            .newest()
            .unwrap()
            .ps
            .field_i32(p, "clientNum") as usize;
        let hold = vcod_common::net::msg::UserCmd {
            weapon: common::holding(&cl).weapon,
            ..vcod_common::net::msg::NULL_USERCMD
        };
        let mut s = Self {
            sv,
            cl,
            q,
            now,
            me,
            bots: Vec::new(),
            ground: Vec::new(),
            yaw: 0.0,
            hold,
        };
        s.sv.core.console.push_back("addbot allies 4".into());
        for _ in 0..200 {
            s.frame(hold);
        }
        s.bots = s.sv.bot_slots();
        assert_eq!(s.bots.len(), 4, "four bots joined");
        let bsp =
            vcod_common::bsp::parse(&fs.read(&fs.resolve_map(MAP).unwrap()).unwrap()).unwrap();
        let street = |sv: &vcod_server::Server, at: [f32; 3], yaw: f32| {
            let (s, c) = yaw.to_radians().sin_cos();
            let mut z = at[2];
            let mut ground = Vec::new();
            (8..=1200)
                .step_by(8)
                .all(|d| {
                    let x = [at[0] + c * d as f32, at[1] + s * d as f32, z + 32.0];
                    let Some(g) = sv.test_ground_under(x).filter(|g| (g[2] - z).abs() <= 16.0)
                    else {
                        return false;
                    };
                    z = g[2];
                    ground.push(g);
                    true
                })
                .then_some(ground)
        };
        (s.ground, s.yaw) = vcod_server::nav::spawns(&bsp.entities)
            .iter()
            .filter_map(|sp| {
                s.sv.test_ground_under([sp.at[0], sp.at[1], sp.at[2] + 32.0])
            })
            .flat_map(|at| (0..24).map(move |k| (at, k as f32 * 15.0)))
            .find_map(|(at, yaw)| Some((street(&s.sv, at, yaw)?, yaw)))
            .expect("a clear street on mp_carentan");
        s.hold = s.looking(s.yaw);
        s.sv.place_client(me, s.along(464), s.yaw);
        for (k, slot) in s.bots.clone().into_iter().enumerate() {
            s.sv.place_client(slot, s.along(464 - 152 - 96 * k), s.yaw);
        }
        s.frame(s.hold);
        Some(s)
    }

    /// The street's ground `d` units from the spawn.
    fn along(&self, d: usize) -> [f32; 3] {
        self.ground[d / 8 - 1]
    }

    /// [`Self::hold`] with the view turned to `yaw`, degrees. `send_frame`
    /// takes world angles and rebases them on `delta_angles`.
    fn looking(&self, yaw: f32) -> vcod_common::net::msg::UserCmd {
        vcod_common::net::msg::UserCmd {
            angles: [0, (yaw * 65536.0 / 360.0) as i32 & 0xffff, 0],
            ..self.hold
        }
    }

    fn frame(&mut self, cmd: vcod_common::net::msg::UserCmd) {
        self.now += FRAME;
        vcod_common::net::NetClient::send_frame(&mut self.cl, &cmd);
        common::step(&mut self.sv, &self.q, &mut self.cl, self.now);
    }

    fn origin(&self) -> [f32; 3] {
        let p = self.cl.protocol();
        let ps = &self.cl.snapshots().newest().unwrap().ps;
        ["origin[0]", "origin[1]", "origin[2]"].map(|n| ps.field_f32(p, n))
    }

    /// Sends "Follow me" (`quickcommands` row 1) and waits up to 100 ticks
    /// for a bot's "Yes sir" (`quickresponses` row 1, whose alias the
    /// script then plays).
    fn call(&mut self) -> bool {
        use vcod_common::net::protocol::CsRange;
        let first = self.cl.protocol().cs.bounds(CsRange::Menu).0;
        let menu = (0..32)
            .find(|i| self.cl.configstring(first + i) == "quickcommands")
            .expect("the quickcommands menu");
        let sid = self.cl.server_id();
        self.cl.send_reliable(&format!("mr {sid} {menu} 1"));
        (0..100).any(|_| {
            self.frame(self.hold);
            self.cl
                .configstrings()
                .iter()
                .any(|c| c.ends_with("_yes_sir"))
        })
    }

    /// Walks along the street until `units` from where it began.
    fn walk(&mut self, units: f32) -> bool {
        let walk = vcod_common::net::msg::UserCmd {
            forward: 127,
            ..self.hold
        };
        let from = self.origin();
        (0..200).any(|_| {
            self.frame(walk);
            let o = self.origin();
            (o[0] - from[0]).hypot(o[1] - from[1]) >= units
        })
    }
}

/// `vc_bot_follow 1` on mp_carentan's `tdm` ([`FollowStreet`]): the player
/// sends "Follow me". Within 100 ticks a bot answers "Yes sir", and once
/// the player has walked 600 units down the street two bots stand 150 to
/// 350 units behind him.
#[test]
#[ignore = "builds mp_carentan's graph and runs a player with four bots for about 30 s of game time; run with --ignored"]
fn a_follow_me_draws_escorts_on_carentan() {
    let Some(mut st) = FollowStreet::new() else {
        return;
    };
    assert!(st.call(), "no bot said yes sir");
    assert!(st.walk(600.0), "the player never walked 600 units");
    let (s, c) = st.yaw.to_radians().sin_cos();
    let behind = |st: &FollowStreet, o: [f32; 3]| {
        (st.bots.iter())
            .filter_map(|s| st.sv.bot_body(*s))
            .filter(|b| {
                let (dx, dy) = (b.origin[0] - o[0], b.origin[1] - o[1]);
                (150.0..=350.0).contains(&dx.hypot(dy)) && dx * c + dy * s < 0.0
            })
            .count()
    };
    let mut most = 0;
    for _ in 0..100 {
        st.frame(st.hold);
        most = most.max(behind(&st, st.origin()));
    }
    assert!(most >= 2, "{most} bots stood 150 to 350 behind the player");
}

/// [`FollowStreet`]'s player sends "Follow me", walks 200 units and
/// stands. Once his escorts have come to their points they stay there
/// while he looks back over his shoulder and forward again, four times.
/// With the point read off his view while he stood, they walked up past
/// him each time he looked back, and back each time he looked forward.
#[test]
#[ignore = "builds mp_carentan's graph and runs a player with four bots for about 20 s of game time; run with --ignored"]
fn escorts_hold_while_their_leader_looks_about() {
    let Some(mut st) = FollowStreet::new() else {
        return;
    };
    assert!(st.call(), "no bot said yes sir");
    assert!(st.walk(200.0), "the player never walked 200 units");
    for _ in 0..60 {
        st.frame(st.hold);
    }
    let escorts: Vec<(usize, [f32; 3])> = (st.bots.iter())
        .filter(|s| st.sv.test_bot_escorting(**s) == Some(st.me))
        .filter_map(|s| Some((*s, st.sv.bot_body(*s)?.origin)))
        .collect();
    assert_eq!(escorts.len(), 2, "two escorts");
    for k in 0..4 {
        let look = match k % 2 {
            0 => st.looking(st.yaw + 180.0),
            _ => st.hold,
        };
        for t in 0..40 {
            st.frame(look);
            for &(s, at) in &escorts {
                let o = st.sv.bot_body(s).unwrap().origin;
                let moved = (o[0] - at[0]).hypot(o[1] - at[1]);
                assert!(
                    moved < 32.0,
                    "escort {s} moved {moved} by look {k} tick {t}"
                );
            }
        }
    }
}

/// [`FollowStreet`]'s player sends "Follow me" and walks 300 units. An
/// axis bot that does not shoot comes onto the street behind his
/// escorts, who watch his back. They kill it, and then fall in behind
/// him again: the fight ends no escort.
#[test]
#[ignore = "builds mp_carentan's graph and runs a player with five bots for about 30 s of game time; run with --ignored"]
fn escorts_fall_in_again_after_a_fight() {
    let Some(mut st) = FollowStreet::new() else {
        return;
    };
    assert!(st.call(), "no bot said yes sir");
    assert!(st.walk(300.0), "the player never walked 300 units");
    for _ in 0..40 {
        st.frame(st.hold);
    }
    let escorts: Vec<usize> = (st.bots.iter().copied())
        .filter(|s| st.sv.test_bot_escorting(*s) == Some(st.me))
        .collect();
    assert_eq!(escorts.len(), 2, "two escorts");
    st.sv.core.console.push_back("addbot axis 1".into());
    let enemy = (0..100)
        .find_map(|_| {
            st.frame(st.hold);
            (st.sv.bot_slots().into_iter())
                .find(|s| !st.bots.contains(s) && st.sv.bot_body(*s).is_some_and(|b| b.playing))
        })
        .expect("the axis bot");
    st.sv.test_bot_shoot(enemy, false);
    st.sv.place_client(enemy, st.along(96), st.yaw);
    let killed = (0..400).find(|_| {
        st.frame(st.hold);
        st.sv.bot_body(enemy).is_none_or(|b| b.dead)
    });
    assert!(killed.is_some(), "the escorts never killed the axis bot");
    let (s, c) = st.yaw.to_radians().sin_cos();
    let mut back = Vec::new();
    for t in 0..200 {
        st.frame(st.hold);
        let o = st.origin();
        for &e in &escorts {
            assert_eq!(
                st.sv.test_bot_escorting(e),
                Some(st.me),
                "escort {e} at tick {t}"
            );
            let b = st.sv.bot_body(e).unwrap();
            let (dx, dy) = (b.origin[0] - o[0], b.origin[1] - o[1]);
            if dx.hypot(dy) <= 450.0 && dx * c + dy * s < 0.0 && !back.contains(&e) {
                back.push(e);
            }
        }
    }
    assert_eq!(back.len(), 2, "escorts back behind the player: {back:?}");
}

/// 1.1 mp_carentan `sd` with the bomb planted on bombzone A's stand as the
/// stock script plants it, and `Bot::retake` on four axis defenders from
/// their starts on, two of them 900 to 1400 path units out behind each of
/// two ways into the bomb's guard ring 60 degrees or more apart, past the
/// retake's 800-unit gather search. The starts are the widest pair the
/// retake would split two and two with a gather node on each
/// (`test_retake_plan`), the walks to the gathers within 450 units of each
/// other, the defuser on way 1 and its gather no farther from the bomb than
/// way 2's: of up to four pairs of starts behind each way, nearest the way
/// first, the first such. Every plan tried takes way 1 nearest by the
/// four's mean straight distance and way 2 the nearest 60 degrees or more
/// from it. A defender holds each gather; the side goes once all four stand
/// at their gathers or 3 s after the first arrival; the defuser fixed at
/// the plant reaches the bomb after another defender came within 300 units
/// of it.
#[test]
#[ignore = "builds mp_carentan's graph and runs four bots for up to 60 s of game time; run with --ignored"]
fn a_retake_goes_in_by_two_ways_on_carentan() {
    use glam::Vec3;
    use vcod_server::game::script::TEAM_AXIS;
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let cfg = vcod_server::ServerConfig {
        max_clients: 8,
        bots: 0,
        // Nobody dies: the retake alone moves them.
        bots_shoot: false,
        ..common::cfg(MAP, "sd")
    };
    let (mut sv, mut now) = common::Boot {
        proto: Some(&vcod_common::net::protocol::PROTOCOL_V1),
        cvars: &[("sv_pure", "0")],
        ..common::Boot::on(cfg)
    }
    .start(Rc::new(fs));
    sv.core.console.push_back("addbot axis 4".into());
    run(&mut sv, &mut now, 200);
    let bots = sv.bot_slots();
    assert_eq!(bots.len(), 4, "four bots joined");
    for &s in &bots {
        assert_eq!(sv.bot_team(s), TEAM_AXIS);
        // Off until the bot stands at its start: on, the side would fix its
        // retake at the plant from the spawn.
        sv.test_bot_retake(s, false);
    }
    let bomb = Vec3::from(sv.test_sd_state().expect("an sd round").sites[0]);
    // The guard ring's ways in, as the bomb planted on A's stand reads them.
    let ways: Vec<Vec3> = sv.test_bomb_ways(0).into_iter().map(Vec3::from).collect();
    let nodes: Vec<Vec3> = sv.test_nav_nodes().into_iter().map(Vec3::from).collect();
    assert!(sv.test_plant_bomb(0), "planted on A");
    run(&mut sv, &mut now, 2);
    let planted = sv
        .test_sd_state()
        .and_then(|s| s.bomb)
        .expect("the bomb down");
    assert_eq!(Vec3::from(planted.0), bomb, "on A's stand");
    let bearing = |w: Vec3| (w.y - bomb.y).atan2(w.x - bomb.x).to_degrees();
    let apart = |a: Vec3, b: Vec3| {
        let d = (bearing(a) - bearing(b)).rem_euclid(360.0);
        d.min(360.0 - d)
    };
    let route = |sv: &vcod_server::Server, x: Vec3, y: Vec3| sv.test_nav_route(x.into(), y.into());
    // Up to four pairs of starts 900 to 1400 path units out past `way`,
    // nearer it than `other`, on its floor, nearest it first.
    let starts = |sv: &vcod_server::Server, way: Vec3, other: Vec3| {
        let mut near: Vec<Vec3> = (nodes.iter().copied())
            .filter(|n| (700.0..1300.0).contains(&n.distance(way)))
            .filter(|n| n.distance(bomb) > way.distance(bomb) + 300.0)
            .filter(|n| n.distance(way) < n.distance(other) && (n.z - way.z).abs() < 64.0)
            .collect();
        near.sort_by(|x, y| x.distance(way).total_cmp(&y.distance(way)));
        let mut found: Vec<Vec3> = Vec::new();
        for n in near.into_iter().step_by(3).take(300) {
            let out = route(sv, n, way).filter(|r| (900.0..1400.0).contains(r));
            if out.is_some() && found.iter().all(|f| f.distance(n) > 96.0) {
                found.push(n);
                if found.len() == 8 {
                    break;
                }
            }
        }
        found.as_chunks::<2>().0.to_vec()
    };
    // The pair of ways 60 degrees or more apart, widest first, whose
    // starts the retake would split two and two with a gather on each.
    let mut pairs: Vec<(usize, usize)> = (0..ways.len())
        .flat_map(|i| (i + 1..ways.len()).map(move |j| (i, j)))
        .filter(|&(i, j)| apart(ways[i], ways[j]) >= 60.0)
        .collect();
    pairs.sort_by(|x, y| apart(ways[y.0], ways[y.1]).total_cmp(&apart(ways[x.0], ways[x.1])));
    let (feet, plan) = pairs
        .iter()
        .find_map(|&(i, j)| {
            let (behind_i, behind_j) =
                (starts(&sv, ways[i], ways[j]), starts(&sv, ways[j], ways[i]));
            let tries = behind_i
                .iter()
                .flat_map(|x| behind_j.iter().map(move |y| [*x, *y]));
            tries.into_iter().find_map(|[x, y]| {
                let feet: Vec<Vec3> = x.into_iter().chain(y).collect();
                let at: Vec<[f32; 3]> = feet.iter().map(|f| (*f + Vec3::Z).into()).collect();
                let plan = sv.test_retake_plan(&at)?;
                // Way 1 the nearest by the four's mean straight distance, way 2
                // the nearest 60 degrees or more from it; nobody has a contact.
                let cost = |w: Vec3| at.iter().map(|f| Vec3::from(*f).distance(w)).sum::<f32>();
                let cheapest = |keep: &dyn Fn(Vec3) -> bool| {
                    (ways.iter().copied())
                        .filter(|w| keep(*w))
                        .min_by(|x, y| cost(*x).total_cmp(&cost(*y)))
                };
                let first = cheapest(&|_| true).expect("a way in");
                let second = cheapest(&|w| apart(w, first) >= 60.0).expect("a second way");
                let want: Vec<[f32; 3]> = vec![first.into(), second.into()];
                assert_eq!(plan.ways, want, "the ways for starts behind {i} and {j}");
                let two = plan.gathers.len() == 2 && plan.gathers.iter().all(Option::is_some);
                let split = (0..2).all(|w| plan.retakers.iter().filter(|r| r.1 == w).count() == 2);
                if !(two && split && plan.inside.is_empty()) {
                    return None;
                }
                // Walks to the gathers within 2.4 s of each other, so the
                // gather's 3 s cap does not end it before both ways arrive.
                let walks: Vec<f32> = (plan.retakers.iter())
                    .map(|&(s, w)| route(&sv, feet[s], Vec3::from(plan.gathers[w].unwrap())))
                    .collect::<Option<_>>()?;
                let spread = walks.iter().copied().fold(f32::MIN, f32::max)
                    - walks.iter().copied().fold(f32::MAX, f32::min);
                // The defuser on way 1, the nearer the bomb from its gather,
                // where the way's other retaker goes ahead of it.
                let d = plan.retakers.iter().find(|r| Some(r.0) == plan.defuser)?.1;
                let in_from = |w: usize| route(&sv, Vec3::from(plan.gathers[w].unwrap()), bomb);
                let first_way = d == 0 && in_from(0)? <= in_from(1)?;
                (spread < 450.0 && first_way).then_some((at, plan))
            })
        })
        .expect("starts the retake takes by two gathered ways");
    for (slot, at) in bots.iter().zip(&feet) {
        sv.place_client(*slot, *at, 0.0);
        sv.test_bot_retake(*slot, true);
    }
    let near = |sv: &vcod_server::Server, s: usize, reach: f32| {
        sv.bot_body(s).is_some_and(|b| {
            let d = Vec3::from(b.origin) - bomb;
            d.truncate().length() < reach && d.z.abs() < 96.0
        })
    };
    let mut fixed: Option<usize> = None;
    let mut held = [false; 2];
    let mut entered: Option<usize> = None;
    let mut reached: Option<usize> = None;
    let mut probe = None;
    // At the side's go, every retaker stood at its gather.
    let mut all_in: Option<bool> = None;
    for tick in 0..1100 {
        run(&mut sv, &mut now, 1);
        let Some(p) = sv.test_retake(TEAM_AXIS) else {
            continue;
        };
        let d = *fixed.get_or_insert(p.defuser.expect("a defuser at the plant"));
        assert_eq!(p.defuser, Some(d), "the defuser stays");
        assert_eq!(p.gathers, plan.gathers, "as planned");
        if p.go.is_none() {
            for (k, g) in p.gathers.iter().enumerate().take(2) {
                let at = |s: &usize| {
                    sv.bot_body(*s).is_some_and(|b| {
                        g.is_some_and(|g| {
                            let d = Vec3::from(b.origin) - Vec3::from(g);
                            d.truncate().length() < 64.0 && d.z.abs() < 96.0
                        })
                    })
                };
                held[k] |= bots.iter().any(at);
            }
        }
        if p.go.is_some() && all_in.is_none() {
            let at_gather = |&(k, w): &(usize, usize)| {
                let g = Vec3::from(plan.gathers[w].expect("a gather"));
                sv.bot_body(bots[k]).is_some_and(|b| {
                    let d = Vec3::from(b.origin) - g;
                    d.truncate().length() < 72.0 && d.z.abs() < 96.0
                })
            };
            all_in = Some(plan.retakers.iter().all(at_gather));
        }
        if entered.is_none() && bots.iter().any(|s| *s != d && near(&sv, *s, 300.0)) {
            entered = Some(tick);
        }
        probe = Some(p);
        if near(&sv, d, 64.0) {
            reached = Some(tick);
            break;
        }
    }
    let p = probe.expect("a retake ran");
    eprintln!("{p:?} entered {entered:?} reached {reached:?}");
    assert_eq!(fixed, Some(bots[plan.defuser.expect("a defuser")]));
    assert_eq!(held, [true, true], "a defender held each gather");
    let (first, go) = (p.first_in.expect("an arrival"), p.go.expect("the go"));
    // The 3 s cap, on one tick's slack, or every retaker in before it.
    let capped = (3000..=3000 + common::FRAME_MS as i32).contains(&(go - first));
    let arrived = all_in == Some(true) && go - first < 3000;
    assert!(
        capped || arrived,
        "gathered {} ms, all in {all_in:?}",
        go - first
    );
    let reached = reached.expect("the defuser reached the bomb");
    assert!(
        entered.is_some_and(|e| e < reached),
        "another defender went in first"
    );
}
