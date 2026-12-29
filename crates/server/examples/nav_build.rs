//! Builds the bots' nav graph of each map and prints its size, its build time, how many spawns
//! reach each other, and a `digest` that two builds share only when they built the same graph.
//! `COD_DIR=<install> cargo run --release -p vcod-server --example nav_build [map...]`
//! `GAME=cod2|cod4`: that game's graph (`COD2_DIR`, `COD4_DIR`). `UO=1`: UO's, `uo/` over `main/`.
//! `RULES=1.1|1.5|uo`: the movement alone. `UNLINK=<n,...>`: without those submodels.
//! `GAMETYPE=<name>`: without the other gametypes' script brushes; unset, without `bas`'s rubble.
//! `NEAR=x,y,r`: the nodes within `r`, their edges under `EDGES=1`. `JUMPS=x,y,r`: their jumps.
//! `ROUTE=x,y,z,x,y,z`: the route between the nodes nearest two points.
//! `LOST=1`: the spawns off the main component. `CROUCH=1`: the crouched jumps. `BACKED=1`: the
//! plain drops, more than a step and at most 64 down, that a forward walk misses.

use std::time::Instant;
use vcod_common::bsp::entity_blocks;
use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V22};
use vcod_common::pmove::MoveRules;
use vcod_server::nav::{NavGraph, spawn_points};

fn main() {
    if std::env::var("GAME").is_ok_and(|g| g == "cod4") {
        return cod4_main();
    }
    if std::env::var("GAME").is_ok_and(|g| g == "cod2") {
        return cod2_main();
    }
    let uo = std::env::var("UO").is_ok_and(|v| v == "1");
    let fs = if uo {
        vcod_common::testing::uo_fs()
    } else {
        vcod_common::testing::game_fs()
    };
    let Some(fs) = fs else {
        eprintln!("no game fs (set COD_DIR)");
        return;
    };
    let rules = match std::env::var("RULES").as_deref() {
        Ok("1.1") => MoveRules::V1_1,
        Ok("1.5") => MoveRules::V1_5,
        Ok("uo") => MoveRules::Uo,
        _ if uo => MoveRules::Uo,
        _ => MoveRules::V1_1,
    };
    let proto = if rules.v15() {
        &PROTOCOL_V22
    } else {
        &PROTOCOL_V1
    };
    let mut maps: Vec<String> = std::env::args().skip(1).collect();
    if maps.is_empty() {
        maps = fs
            .find_maps()
            .into_iter()
            .filter(|m| m.starts_with("mp_"))
            .collect();
    }
    for map in maps {
        let Some(entry) = fs.resolve_map(&map) else {
            eprintln!("{map}: not found");
            continue;
        };
        let bsp = vcod_common::bsp::parse(&fs.read(&entry).unwrap()).unwrap();
        let world = vcod_server::world::World::try_from_bsp(&bsp, Some(&fs), proto).unwrap();
        let seeds = spawn_points(&entity_blocks(&bsp.entities).collect::<Vec<_>>());
        let t = Instant::now();
        if let Ok(gt) = std::env::var("GAMETYPE") {
            world.collision.unlink_script_brushes(&bsp.entities, &gt);
        } else {
            // As a server's build: without the brushes `bas.gsc` lifts away.
            for &m in &world.rubble {
                world.collision.set_model_linked(m, false);
            }
        }
        for m in std::env::var("UNLINK")
            .unwrap_or_default()
            .split(',')
            .filter_map(|m| m.parse().ok())
        {
            world.collision.set_model_linked(m, false);
        }
        let g = NavGraph::build(&world, rules);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let on = seeds.iter().filter(|s| g.nearest(**s).is_some()).count();
        let (reach, leave) = g.spawn_census(&world.collision, &seeds);
        println!(
            "{map}: spacing {}, {} nodes, {} edges, {ms:.0} ms, spawns {}/{} on graph, {reach} in one component, {leave} reach it, {} leaps, {} crouched jumps, {} aimed jumps, {} aimed walks, digest {:016x}",
            g.spacing,
            g.len(),
            g.edge_count(),
            on,
            seeds.len(),
            g.edges_where(|k| k.leap).count(),
            g.edges_where(|k| k.crouched).count(),
            g.edges_where(|k| k.jump && k.aim.is_some()).count(),
            g.edges_where(|k| !k.jump && k.aim.is_some()).count(),
            digest(&g),
        );
        if std::env::var("CROUCH").is_ok_and(|v| v == "1") {
            for (a, b) in g.edges_where(|k| k.crouched) {
                println!(
                    "  crouched jump {a} {:?} -> {b} {:?}",
                    g.nodes[a as usize].round(),
                    g.nodes[b as usize].round()
                );
            }
        }
        if std::env::var("BACKED").is_ok_and(|v| v == "1") {
            let b = g.census_backed(&world.collision);
            let near = b.iter().filter(|x| x.2).count();
            println!("  backed drops {} (near a ladder {near})", b.len());
            for (p, q, l) in b {
                println!("    backed {:?} -> {:?} near {l}", p.round(), q.round());
            }
        }
        if std::env::var("LOST").is_ok_and(|v| v == "1") {
            for (i, n) in g.census_lost(&world.collision, &seeds).1 {
                let s = seeds[i].map(f32::round);
                match n {
                    Some(n) => println!(
                        "  lost spawn {i} {s:?} node {n} {:?} edges {}",
                        g.nodes[n as usize].round(),
                        g.edges[n as usize].len()
                    ),
                    None => println!("  lost spawn {i} {s:?} no node"),
                }
            }
        }
        inspect(&g);
    }
}

fn inspect(g: &NavGraph) {
    if let Ok(route) = std::env::var("ROUTE") {
        let v: Vec<f32> = route
            .split(',')
            .map(|x| x.parse().expect("ROUTE"))
            .collect();
        let (a, b) = (g.nearest([v[0], v[1], v[2]]), g.nearest([v[3], v[4], v[5]]));
        let path = a.zip(b).and_then(|(a, b)| g.path(a, b));
        println!(
            "  route {a:?} -> {b:?}: {:?}",
            path.map(|p| p
                .iter()
                .map(|n| g.nodes[*n as usize].round())
                .collect::<Vec<_>>())
        );
    }
    if let Ok(near) = std::env::var("JUMPS") {
        let v: Vec<f32> = near.split(',').map(|x| x.parse().expect("JUMPS")).collect();
        for (a, b) in g.edges_where(|k| k.jump) {
            let n = g.nodes[a as usize];
            if (n.x - v[0]).hypot(n.y - v[1]) < v[2] {
                println!(
                    "  jump {:?} -> {:?} leap {} aim {:?}",
                    n.round(),
                    g.nodes[b as usize].round(),
                    g.has(a, b, |k| k.leap),
                    g.edge(a, b).and_then(|e| e.aim)
                );
            }
        }
    }
    if let Ok(near) = std::env::var("NEAR") {
        let v: Vec<f32> = near.split(',').map(|x| x.parse().expect("NEAR")).collect();
        for (i, n) in g.nodes.iter().enumerate() {
            if (n.x - v[0]).hypot(n.y - v[1]) < v[2] {
                println!("  node {i} {:?} edges {}", n.round(), g.edges[i].len());
                if std::env::var("EDGES").is_ok_and(|v| v == "1") {
                    for e in &g.edges[i] {
                        let b = e.to;
                        let tag = [
                            (e.jump, "jump"),
                            (e.leap, "leap"),
                            (e.crouched, "crouch"),
                            (e.risky, "risky"),
                            (e.mantle, "mantle"),
                        ]
                        .iter()
                        .filter(|(on, _)| *on)
                        .map(|(_, t)| *t)
                        .collect::<Vec<_>>()
                        .join(",");
                        println!("    -> {b} {:?} {tag}", g.nodes[b as usize].round());
                    }
                }
            }
        }
    }
}

fn digest(g: &NavGraph) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |x: u32| {
        for b in x.to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for n in &g.nodes {
        n.to_array().iter().for_each(|c| eat(c.to_bits()));
    }
    for e in &g.edges {
        eat(e.len() as u32);
        e.iter().for_each(|e| eat(e.to));
    }
    let kinds: [fn(&vcod_server::nav::Edge) -> bool; 3] = [|e| e.jump, |e| e.leap, |e| e.risky];
    for kind in kinds {
        let mut v: Vec<_> = g.edges_where(kind).collect();
        v.sort_unstable();
        eat(v.len() as u32);
        v.iter().for_each(|&(a, b)| {
            eat(a);
            eat(b);
        });
    }
    let mut p: Vec<_> = g.perches.iter().copied().collect();
    p.sort_unstable();
    p.iter().for_each(|&x| eat(x));
    h
}

/// The graph CoD4's bots build, over each map's clip map from its spawn points.
fn cod4_main() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        eprintln!("no CoD4 install (set COD4_DIR)");
        return;
    };
    let mut maps: Vec<String> = std::env::args().skip(1).collect();
    if maps.is_empty() {
        maps = vec!["mp_crash".into()];
    }
    for map in maps {
        let zones = match vcod_server::game::cod4::Cod4Zones::load(&install, &map) {
            Ok(z) => z,
            Err(e) => {
                eprintln!("{map}: {e:#}");
                continue;
            }
        };
        let Some(clip) = zones.clip.clone() else {
            eprintln!("{map}: no clip map");
            continue;
        };
        use vcod_server::nav::cod4;
        let world = cod4::bot_world(clip.clone(), &zones.map.entities, Vec::new());
        let seeds = world.spawn_points.clone();
        let step = vcod_server::bots::cod4::walk_step(
            clip.clone(),
            vcod_cod4::pmove::Rules::default(),
            &zones.map.entities,
        );
        let mantle = cod4::mantle_probe(clip, vcod_cod4::pmove::Rules::default());
        let t = Instant::now();
        let g = vcod_server::nav::with_falls(cod4::FALLS, || {
            NavGraph::build_opts(
                &world.collision,
                &seeds,
                &[],
                &world.nav_goals,
                &[],
                cod4::GRAPH_RULES,
                Some(&mantle),
                step,
                cod4::LIP,
            )
        });
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let on = seeds.iter().filter(|s| g.nearest(**s).is_some()).count();
        let (reach, leave) = g.spawn_census(&world.collision, &seeds);
        println!(
            "{map}: spacing {}, {} nodes, {} edges, {ms:.0} ms, spawns {}/{} on graph, {reach} in one component, {leave} reach it, {} leaps, {} crouched jumps, {} aimed jumps, {} aimed walks, {} mantles, digest {:016x}",
            g.spacing,
            g.len(),
            g.edge_count(),
            on,
            seeds.len(),
            g.edges_where(|k| k.leap).count(),
            g.edges_where(|k| k.crouched).count(),
            g.edges_where(|k| k.jump && k.aim.is_some()).count(),
            g.edges_where(|k| !k.jump && k.aim.is_some()).count(),
            g.edges_where(|k| k.mantle).count(),
            digest(&g),
        );
        inspect(&g);
    }
}

/// The graph CoD2's bots build, over each level's world as the server loads it for `GAMETYPE`.
fn cod2_main() {
    use std::rc::Rc;
    use vcod_server::cod2::{Cod2Config, Cod2Server};
    use vcod_server::nav::cod2;
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        eprintln!("no CoD2 install (set COD2_DIR)");
        return;
    };
    let fs = Rc::new(fs);
    let mut maps: Vec<String> = std::env::args().skip(1).collect();
    if maps.is_empty() {
        maps = vec!["mp_toujane".into()];
    }
    let gametype = std::env::var("GAMETYPE").unwrap_or_else(|_| "tdm".into());
    for map in maps {
        let mut sv = Cod2Server::new(
            Cod2Config {
                map: map.clone(),
                gametype: gametype.clone(),
                hostname: "nav".into(),
                max_clients: 8,
                gametype_script: None,
            },
            1,
            Instant::now(),
        );
        if let Err(e) = sv.load(Some(fs.clone())) {
            eprintln!("{map}: {e:#}");
            continue;
        }
        let level = sv.level().expect("a loaded level");
        let world = &level.world;
        let collision = world.collision.clone();
        for &m in &world.rubble {
            collision.set_model_linked(m, false);
        }
        let seeds = world.spawn_points.clone();
        let mantle = cod2::mantle_probe(cod2::mantle_rules(&level.rules));
        let t = Instant::now();
        let g = NavGraph::build_opts(
            &collision,
            &seeds,
            &world.nav_cover,
            &[],
            &world.hazards,
            cod2::GRAPH_RULES,
            Some(&mantle),
            None,
            cod2::LIP,
        );
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let on = seeds.iter().filter(|s| g.nearest(**s).is_some()).count();
        let (reach, leave) = g.spawn_census(&collision, &seeds);
        println!(
            "{map}: spacing {}, {} nodes, {} edges, {ms:.0} ms, spawns {}/{} on graph, {reach} in one component, {leave} reach it, {} leaps, {} crouched jumps, {} aimed jumps, {} aimed walks, {} mantles, digest {:016x}",
            g.spacing,
            g.len(),
            g.edge_count(),
            on,
            seeds.len(),
            g.edges_where(|k| k.leap).count(),
            g.edges_where(|k| k.crouched).count(),
            g.edges_where(|k| k.jump && k.aim.is_some()).count(),
            g.edges_where(|k| !k.jump && k.aim.is_some()).count(),
            g.edges_where(|k| k.mantle).count(),
            digest(&g),
        );
        inspect(&g);
    }
}
