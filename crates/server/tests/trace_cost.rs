//! What a bot's line-of-sight trace costs on each game family's stock map:
//! 2000 `shot_trace` calls at about 500, 1500 and 3000 units between seeded
//! random nav nodes (eye height), printed as ns a trace and the share that
//! ran clear. A timing, not a gate: it asserts only that it found pairs.
//!
//! One map per family: 1.1 mp_carentan (`COD_DIR` at 1.1), UO mp_rhinevalley
//! (`COD_DIR` at a UO install), CoD2 mp_toujane (`COD2_DIR`) and CoD4
//! mp_crash (`COD4_DIR`). Each family returns early without its install.
//! Ignored for its cost and its noise: run it alone, in release, with
//! `cargo test -p vcod-server --release --test server trace_cost -- --ignored --nocapture`.

use glam::Vec3;
use std::hint::black_box;
use std::time::{Duration, Instant};
use vcod_common::collision::CollisionWorld;
use vcod_common::pmove::MoveRules;
use vcod_server::nav::NavGraph;

const TRACES: usize = 2000;
const LENGTHS: [f32; 3] = [500.0, 1500.0, 3000.0];
/// A pair counts for a length within this share of it.
const SLACK: f32 = 0.1;
/// Standing eye height over a node's feet.
const EYE: f32 = 60.0;
const FRAME: Duration = Duration::from_millis(50);

/// xorshift64: the pairs stay the same run to run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Times `TRACES` traces per length over pairs of `nodes`, printing a line each.
fn time(family: &str, map: &str, world: &CollisionWorld, nodes: &[Vec3]) {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut found = 0;
    for len in LENGTHS {
        let mut pairs = Vec::with_capacity(TRACES);
        let mut tries = 0;
        while pairs.len() < TRACES && tries < TRACES * 400 {
            tries += 1;
            let a = nodes[rng.next() as usize % nodes.len()] + Vec3::Z * EYE;
            let b = nodes[rng.next() as usize % nodes.len()] + Vec3::Z * EYE;
            if ((a - b).length() - len).abs() <= len * SLACK {
                pairs.push((a, b));
            }
        }
        if pairs.is_empty() {
            eprintln!("trace_cost {family} {map} {len:.0}: no node pair at that length");
            continue;
        }
        found += 1;
        // One pass warms the caches; the timed one repeats it to TRACES calls.
        let clear = |p: &(Vec3, Vec3)| world.shot_trace(p.0, p.1).fraction >= 1.0;
        pairs.iter().for_each(|p| {
            black_box(clear(p));
        });
        let start = Instant::now();
        let mut ran = 0;
        let mut open = 0;
        for p in pairs.iter().cycle().take(TRACES) {
            open += black_box(clear(black_box(p))) as usize;
            ran += 1;
        }
        let ns = start.elapsed().as_nanos() as f64 / ran as f64;
        eprintln!(
            "trace_cost {family} {map} {len:.0}: {ns:.0} ns a trace, {:.0}% clear, {} pairs",
            100.0 * open as f64 / ran as f64,
            pairs.len()
        );
    }
    assert!(found > 0, "{family} {map}: no pairs at any length");
}

fn cod1_family(fs: &vcod_common::pk3::Pk3Fs, family: &str, map: &str, rules: MoveRules) {
    let entry = fs.resolve_map(map).expect("map in the paks");
    let bsp = vcod_common::bsp::parse(&fs.read(&entry).unwrap()).unwrap();
    let world = vcod_server::world::World::from_bsp(&bsp, Some(fs));
    if family == "uo" {
        world.collision.unlink_script_brushes(&bsp.entities, "tdm");
    }
    let g = NavGraph::build(
        &world.collision,
        &world.spawn_points,
        &world.nav_cover,
        &world.hazards,
        rules,
    );
    time(family, map, &world.collision, &g.nodes);
}

#[test]
#[ignore = "times shot traces on one stock map per game family, builds each nav graph: run alone, in release, with the installs set"]
fn trace_cost() {
    if let Some(fs) = vcod_common::testing::stock_maps_fs() {
        cod1_family(&fs, "cod1", "mp_carentan", MoveRules::V1_1);
    } else if let Some(fs) = vcod_common::testing::uo_fs() {
        cod1_family(&fs, "uo", "mp_rhinevalley", MoveRules::Uo);
    } else {
        eprintln!("trace_cost: COD_DIR unset: no CoD1 or UO line");
    }
    cod2();
    cod4();
}

fn cod2() {
    use vcod_server::cod2::{Cod2Config, Cod2Server};
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        eprintln!("trace_cost: COD2_DIR unset: no CoD2 line");
        return;
    };
    let mut now = Instant::now();
    let cfg = Cod2Config {
        map: "mp_toujane".into(),
        gametype: "tdm".into(),
        hostname: "vcod test".into(),
        max_clients: 8,
        gametype_script: None,
    };
    let mut sv = Cod2Server::new(cfg, 3, now);
    sv.load(Some(std::rc::Rc::new(fs))).expect("load the level");
    sv.add_bots(2, true);
    sv.bots_mut().unwrap().wait_for_graph();
    for _ in 0..4 {
        now += FRAME;
        sv.drain_console(now);
        sv.tick_frames(now, 1);
        sv.take_outgoing();
    }
    let g = sv.bots_mut().unwrap().graph().expect("the graph").clone();
    let level = sv.level().unwrap();
    time("cod2", "mp_toujane", &level.world.collision, &g.nodes);
}

fn cod4() {
    use vcod_server::cod4::{Cod4Config, Cod4Game, Cod4Server};
    use vcod_server::engine::GameModule;
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        eprintln!("trace_cost: COD4_DIR unset: no CoD4 line");
        return;
    };
    let mut now = Instant::now();
    let cfg = Cod4Config {
        map: "mp_crash".into(),
        gametype: "war".into(),
        hostname: "vcod test".into(),
        max_clients: 8,
    };
    let mut sv = Cod4Server::new(cfg, 3);
    sv.load(Some(&install)).expect("load the level");
    sv.add_bots(2, true);
    sv.bots_mut().unwrap().wait_for_graph();
    for _ in 0..4 {
        now += FRAME;
        Cod4Game::drain_console(&mut sv, now);
        sv.tick_frames(now, 1);
        sv.take_outgoing();
    }
    let g = sv.bots_mut().unwrap().graph().expect("the graph").clone();
    let collision = sv.test_collision().expect("the bots' world");
    time("cod4", "mp_crash", collision, &g.nodes);
}
