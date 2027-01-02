//! Every stock MP map converts to a `MapWorld` that holds the invariants the
//! renderer, the cell vis and the collision model index by, and the
//! converted world draws cells and stops a fall at a spawn. Needs
//! `COD2_DIR`.

use crate::stock::{MAPS, load, spawns};
use glam::{Mat4, Vec3};
use vcod_common::mapworld::{LIGHTMAP_SIZE, MapWorld, NO_LIGHTMAP};
use vcod_common::testing;
use vcod_common::vis::{Frustum, WorldVis};

fn check(map: &str, w: &MapWorld) {
    // Render geometry.
    assert_eq!(w.tangents.len(), w.verts.len(), "{map}");
    for p in &w.lightmaps {
        assert_eq!(p.len(), LIGHTMAP_SIZE * LIGHTMAP_SIZE * 3, "{map}");
    }
    assert!(!w.lightmaps.is_empty(), "{map}");
    for (i, s) in w.soups.iter().enumerate() {
        assert!(
            s.lightmap == NO_LIGHTMAP || (s.lightmap as usize) < w.lightmaps.len(),
            "{map} soup {i} lightmap {}",
            s.lightmap
        );
        assert_eq!(s.index_count % 3, 0, "{map} soup {i}");
    }

    // The tree: from node 0 every node is reached, and every leaf it reaches
    // has a PVS row.
    let mut seen = vec![false; w.nodes.len()];
    let mut leaf_seen = vec![false; w.leafs.len()];
    let mut stack = vec![0i32];
    while let Some(i) = stack.pop() {
        if i < 0 {
            let l = (-(i + 1)) as usize;
            leaf_seen[l] = true;
            continue;
        }
        let n = i as usize;
        seen[n] = true;
        stack.extend(w.nodes[n].children);
    }
    assert!(seen.iter().all(|&s| s), "{map}: a node off the tree");
    let pvs = w.pvs.as_ref().expect("every stock map ships a pvs");
    assert!(pvs.row_bytes * 8 >= pvs.cluster_count, "{map}");
    for (l, leaf) in w.leafs.iter().enumerate() {
        assert!(leaf.cluster < pvs.cluster_count as i32, "{map} leaf {l}");
        if leaf_seen[l] && leaf.cluster >= 0 {
            assert!(pvs.visible(leaf.cluster, leaf.cluster), "{map} leaf {l}");
        }
    }

    assert_eq!(w.leaf_lists.len(), w.leafs.len(), "{map}");
    assert!(w.entities.contains("worldspawn"), "{map}");
}

#[test]
fn stock_maps_convert_to_a_world() {
    let Some(fs) = testing::cod2_fs() else {
        return;
    };
    for map in MAPS {
        let (b, data) = load(&fs, map);
        let w = vcod_cod2::world::from_bsp(&b, &data).unwrap();
        check(map, &w);

        // From a spawn: the vis finds the camera cell and draws something,
        // and a fall from just above the spawn lands within reach.
        let spots = spawns(&w.entities);
        assert!(!spots.is_empty(), "{map}: no spawns");
        let vis = WorldVis::build(&w);
        let col = vcod_cod2::map::collision_world(
            &b,
            &w,
            &vcod_common::collision::StaticModels::default(),
        )
        .unwrap();
        let (mut in_cell, mut landed) = (0, 0);
        for &p in &spots {
            let eye = p + Vec3::new(0.0, 0.0, 60.0);
            if vis.cell_for_point(eye).is_some() {
                in_cell += 1;
                let view = glam::camera::rh::view::look_to_mat4(eye, Vec3::X, Vec3::Z);
                let proj = glam::camera::rh::proj::directx::perspective(1.4, 1.333, 4.0, 20000.0);
                let m: Mat4 = proj * view;
                let v = vis.visible(eye, &Frustum::from_view_proj(m), Some(m));
                assert!(v.soups.iter().any(|&s| s), "{map}: nothing drawn at {p}");
            }
            let t = col.point_trace(
                p + Vec3::new(0.0, 0.0, 16.0),
                p - Vec3::new(0.0, 0.0, 256.0),
                1,
                false,
            );
            if t.fraction < 1.0 && !t.startsolid {
                landed += 1;
            }
        }
        assert_eq!(in_cell, spots.len(), "{map}: spawns outside every cell");
        assert_eq!(landed, spots.len(), "{map}: spawns with no floor");
    }
}

/// A soup bounded by its whole vertex run (a material batch) is map-sized and in almost every view
/// (cod2-d3dbsp-format.md, "Surface bounds").
#[test]
fn the_frustum_culls_soups_from_the_spawns() {
    let Some(fs) = testing::cod2_fs() else {
        return;
    };
    for map in MAPS {
        let (b, data) = load(&fs, map);
        let w = vcod_cod2::world::from_bsp(&b, &data).unwrap();
        let vis = WorldVis::build(&w);
        let (mut soups, mut views) = (0usize, 0usize);
        for &p in spawns(&w.entities).iter().take(16) {
            let eye = p + Vec3::new(0.0, 0.0, 60.0);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::TAU / 8.0;
                let view = glam::camera::rh::view::look_to_mat4(
                    eye,
                    Vec3::new(a.cos(), a.sin(), 0.0),
                    Vec3::Z,
                );
                let proj = glam::camera::rh::proj::directx::perspective(1.4, 1.777, 4.0, 20000.0);
                let m: Mat4 = proj * view;
                soups += vis
                    .visible(eye, &Frustum::from_view_proj(m), Some(m))
                    .stats
                    .soups;
                views += 1;
            }
        }
        let share = soups as f64 / views as f64 / w.soups.len() as f64;
        assert!(
            share < 0.5,
            "{map}: a view marks {:.0}% of the soups",
            share * 100.0
        );
    }
}

/// Not a check: prints the CoD1 recursive walk against retail's queued one
/// (`WorldVis::walk_queued`, cod2-client-perf.md 9). `VCOD_PROFILE_MAPS` picks the maps.
#[test]
#[ignore = "tool: a profile, COD2_DIR, VCOD_PROFILE_MAPS"]
fn cell_walks_side_by_side() {
    let Some(fs) = testing::cod2_fs() else {
        return;
    };
    let maps = std::env::var("VCOD_PROFILE_MAPS").ok();
    let maps: Vec<&str> = match &maps {
        Some(m) => m.split_whitespace().collect(),
        None => MAPS.to_vec(),
    };
    for map in maps {
        let (b, data) = load(&fs, map);
        let mut w = vcod_cod2::world::from_bsp(&b, &data).unwrap();
        let queued = WorldVis::build(&w);
        w.portals_only = false;
        let recursive = WorldVis::build(&w);
        let (mut marks, mut only, mut visits, mut ms) =
            ([0usize; 2], [0usize; 2], [0usize; 2], [0f64; 2]);
        let (mut views, mut work) = (0, 0);
        for &p in &spawns(&w.entities) {
            let eye = p + Vec3::new(0.0, 0.0, 60.0);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::TAU / 8.0;
                let view = glam::camera::rh::view::look_to_mat4(
                    eye,
                    Vec3::new(a.cos(), a.sin(), 0.0),
                    Vec3::Z,
                );
                let proj = glam::camera::rh::proj::directx::perspective(1.4, 1.777, 4.0, 20000.0);
                let m: Mat4 = proj * view;
                let f = Frustum::from_view_proj(m);
                let mut sets = Vec::new();
                for (i, vis) in [&recursive, &queued].into_iter().enumerate() {
                    let t = std::time::Instant::now();
                    let v = vis.visible(eye, &f, Some(m));
                    ms[i] += t.elapsed().as_secs_f64() * 1000.0;
                    marks[i] += v.stats.soups;
                    visits[i] += v.stats.cells_visited;
                    // the recursive walk counts none
                    work = work.max(if i == 1 { v.stats.work } else { 0 });
                    sets.push(v.soups);
                }
                for (&r, &q) in sets[0].iter().zip(&sets[1]) {
                    only[0] += usize::from(r && !q);
                    only[1] += usize::from(q && !r);
                }
                views += 1;
            }
        }
        // the intermission spot, where cod4_perf.sh's spectator stands
        if let Some(spot) = vcod_common::bsp::entity_blocks(&w.entities)
            .find(|b| b.get("classname") == Some("mp_global_intermission"))
        {
            let eye =
                Vec3::from(vcod_common::bsp::parse_vec3(spot.get("origin").unwrap()).unwrap());
            let ang = spot
                .get("angles")
                .and_then(vcod_common::bsp::parse_vec3)
                .unwrap_or([0.0; 3]);
            let (yaw, pitch) = (ang[1].to_radians(), ang[0].to_radians());
            let fwd = Vec3::new(
                yaw.cos() * pitch.cos(),
                yaw.sin() * pitch.cos(),
                -pitch.sin(),
            );
            let view = glam::camera::rh::view::look_to_mat4(eye, fwd, Vec3::Z);
            let proj = glam::camera::rh::proj::directx::perspective(1.4, 1.72, 4.0, 20000.0);
            let m: Mat4 = proj * view;
            let f = Frustum::from_view_proj(m);
            for (name, vis) in [("recursive", &recursive), ("queued", &queued)] {
                let t = std::time::Instant::now();
                for _ in 0..49 {
                    vis.visible(eye, &f, Some(m));
                }
                let v = vis.visible(eye, &f, Some(m));
                eprintln!(
                    "INTERMISSION {map} {name}: {} soups, {} visits, {:.3} ms",
                    v.stats.soups,
                    v.stats.cells_visited,
                    t.elapsed().as_secs_f64() * 1000.0 / 50.0
                );
            }
        }
        eprintln!("WORK {map}: {work} steps at most (PORTAL_WORK_MAX)");
        let per = |x: usize| x as f64 / views as f64;
        eprintln!(
            "WALK {map}: {views} views, {} cells; recursive {:.0} soups, {:.1} visits, {:.3} ms; queued {:.0} soups, {:.1} visits, {:.3} ms; only recursive {:.1}, only queued {:.1}",
            recursive.cell_count(),
            per(marks[0]),
            per(visits[0]),
            ms[0] / views as f64,
            per(marks[1]),
            per(visits[1]),
            ms[1] / views as f64,
            per(only[0]),
            per(only[1]),
        );
    }
}

/// `game_world` leaves out what only a renderer reads: the collision and the sight a server builds
/// off it answer as those off the whole world do.
#[test]
fn the_games_world_collides_and_sees_as_the_whole_one() {
    let Some(fs) = testing::cod2_fs() else {
        return;
    };
    for map in MAPS {
        let (b, data) = load(&fs, map);
        let whole = vcod_cod2::world::from_bsp(&b, &data).unwrap();
        let game = vcod_cod2::world::game_world(&b);
        assert!(game.verts.is_empty() && game.lightmap_basis.is_empty());
        let apart = game.leafs.iter().filter(|l| l.area > 0).count();
        assert_eq!(apart, 0, "{map}: 1.3 has no area test");
        let eyes: Vec<Vec3> = (spawns(&whole.entities).iter())
            .map(|p| *p + Vec3::new(0.0, 0.0, 60.0))
            .collect();
        let answers = |w: &MapWorld| {
            let col = vcod_cod2::map::collision_world(
                &b,
                w,
                &vcod_common::collision::StaticModels::default(),
            )
            .unwrap();
            let vis = w.visibility();
            let pairs = eyes.iter().flat_map(|a| eyes.iter().map(move |z| (*a, *z)));
            pairs
                .map(|(a, z)| {
                    let t = col.box_trace(a, z, Vec3::splat(-15.0), Vec3::splat(15.0));
                    let [from, to] = [a, z].map(|p| vis.cluster_at(p.to_array()));
                    (t.fraction.to_bits(), t.normal, vis.visible(from, to))
                })
                .collect::<Vec<_>>()
        };
        assert!(answers(&whole) == answers(&game), "{map}");
    }
}
