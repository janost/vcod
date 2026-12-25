//! `BotView::enemy_from` on the stock maps: a bot's enemy comes from the
//! mean of the other side's spawns for the level's gametype. Each test needs
//! its install and returns early without it. Ignored for their cost: they
//! build the nav graph. The spawn classes of CoD1's gametypes:
//! `nav::spawns`' unit tests.
//!
//! `cargo test -p vcod-server --test server -- --ignored bot_enemy_from::`

use std::rc::Rc;
use std::time::{Duration, Instant};

use vcod_server::nav::Spawn;

const FRAME: Duration = Duration::from_millis(50);
/// How far the dealt point may lie off the mean the test computes.
const NEAR: f32 = 300.0;
const TICKS: usize = 600;

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter()
        .zip(&b)
        .map(|(x, y)| (x - y) * (x - y))
        .sum::<f32>()
        .sqrt()
}

/// The mean of the spawns of `all` that `keep` takes.
fn mean(all: &[Spawn], keep: impl Fn(&str) -> bool) -> [f32; 3] {
    let at: Vec<[f32; 3]> = all
        .iter()
        .filter(|s| keep(&s.class))
        .map(|s| s.at)
        .collect();
    assert!(!at.is_empty(), "no spawn of the class on the map");
    let n = at.len() as f32;
    std::array::from_fn(|i| at.iter().map(|p| p[i]).sum::<f32>() / n)
}

/// A defender's point lies at the attacker spawns and an attacker's at the
/// defenders', read where each bot stands near its own spawns.
#[test]
#[ignore = "builds a nav graph; needs COD2_DIR"]
fn enemy_from_follows_the_attackers_on_toujane_sd() {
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
    let mut slots = sv.add_bots(6, true);
    slots.sort_unstable();
    sv.bots_mut().unwrap().wait_for_graph();
    let all = sv.level().unwrap().world.spawns.clone();
    let attack = mean(&all, |c| c == "mp_sd_spawn_attacker");
    let defend = mean(&all, |c| c == "mp_sd_spawn_defender");
    let mut done = std::collections::BTreeSet::new();
    let mut seen = [0u32; 2];
    for _ in 0..TICKS {
        now += FRAME;
        sv.drain_console(now);
        sv.tick_frames(now, 1);
        sv.take_outgoing();
        for &slot in &slots {
            let Some(from) = sv.bots_mut().unwrap().enemy_from(slot) else {
                continue;
            };
            let Some(at) = sv
                .level()
                .and_then(|l| l.players.get(slot)?.as_ref())
                .map(|p| p.ps.origin.to_array())
            else {
                continue;
            };
            // Only the tick a bot is first dealt a point, still near its own spawns.
            if !done.insert(slot) {
                continue;
            }
            let (own, enemy, side) = if dist(from, attack) < NEAR {
                (defend, attack, 0)
            } else {
                (attack, defend, 1)
            };
            assert!(
                dist(from, enemy) < NEAR,
                "{from:?} is at neither side's spawns"
            );
            assert!(
                dist(at, own) < dist(at, enemy),
                "bot {slot} at {at:?} is not on the side its point opposes"
            );
            seen[side] += 1;
        }
    }
    assert!(seen[0] > 0 && seen[1] > 0, "checked {seen:?}");
}

/// The same on CoD4's mp_crash `sd`.
#[test]
#[ignore = "builds a nav graph; needs COD4_DIR"]
fn enemy_from_follows_the_attackers_on_crash_sd() {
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
    let mut slots = sv.add_bots(6, true);
    slots.sort_unstable();
    sv.bots_mut().unwrap().wait_for_graph();
    // The bots' world is built on the first tick.
    let mut means = None;
    let mut done = std::collections::BTreeSet::new();
    let mut seen = [0u32; 2];
    for _ in 0..TICKS {
        now += FRAME;
        Cod4Game::drain_console(&mut sv, now);
        sv.tick_frames(now, 1);
        sv.take_outgoing();
        for &slot in &slots {
            let Some(from) = sv.bots_mut().unwrap().enemy_from(slot) else {
                continue;
            };
            let all = sv.bots_mut().unwrap().spawns();
            let (attack, defend) = *means.get_or_insert_with(|| {
                (
                    mean(&all, |c| c == "mp_sd_spawn_attacker"),
                    mean(&all, |c| c == "mp_sd_spawn_defender"),
                )
            });
            let Some(at) = sv
                .level()
                .and_then(|l| l.pm_state(slot))
                .map(|ps| ps.origin.to_array())
            else {
                continue;
            };
            if !done.insert(slot) {
                continue;
            }
            let (own, enemy, side) = if dist(from, attack) < NEAR {
                (defend, attack, 0)
            } else {
                (attack, defend, 1)
            };
            assert!(
                dist(from, enemy) < NEAR,
                "{from:?} is at neither side's spawns"
            );
            assert!(
                dist(at, own) < dist(at, enemy),
                "bot {slot} at {at:?} is not on the side its point opposes"
            );
            seen[side] += 1;
        }
    }
    assert!(seen[0] > 0 && seen[1] > 0, "checked {seen:?}");
}
