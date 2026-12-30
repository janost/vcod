//! What a CoD4 frame draws and binds (cod4-client-perf.md 21), at
//! mp_crossfire's heavy views. Prints per view the [`PassCensus`] and the
//! encode-to-readback time.

use super::cod4_worldfx_live::{plain, session};
use super::*;
use crate::play::rig::{WAR, War};
use glam::Vec3;

/// mp_crossfire's views: `cod4_perf.sh`'s held one (cod4-client-perf.md 1), the
/// heaviest spawn view beside it and one near the median. `VCOD_CENSUS_VIEWS="x
/// y z yaw pitch; ..."` replaces them.
const VIEWS: [[f32; 5]; 3] = [
    [5232.0, -888.0, 240.0, 225.0, 0.0],
    [5232.0, -888.0, 240.0, 270.0, 0.0],
    [3990.0, -1110.0, 60.0, 180.0, 0.0],
];

fn views() -> Vec<(Vec3, f32, f32)> {
    let parse = |v: &[f32]| (Vec3::new(v[0], v[1], v[2]), v[3], v[4]);
    match std::env::var("VCOD_CENSUS_VIEWS") {
        Ok(s) => s
            .split(';')
            .map(|v| {
                let v: Vec<f32> = v.split_whitespace().map(|x| x.parse().unwrap()).collect();
                parse(&v)
            })
            .collect(),
        Err(_) => VIEWS.iter().map(|v| parse(v)).collect(),
    }
}

#[test]
fn cod4_live_crossfire_draw_census() {
    use std::sync::{Arc, Mutex};
    let rows = Arc::new(Mutex::new(Vec::new()));
    let out = rows.clone();
    let mut at = 0;
    let views = views();
    let want = views.len();
    let war = War {
        map: "mp_crossfire",
        rig: plain((1920, 1080)),
        ..WAR
    };
    let ran = session(war, move |l| {
        if l.t < 2.0 {
            return false;
        }
        let Some(&(eye, yaw, pitch)) = views.get(at) else {
            return true;
        };
        at += 1;
        l.eye = eye;
        l.yaw = yaw.to_radians();
        l.pitch = pitch.to_radians();
        l.rig.r.depth_prepass = true;
        let name = format!("crossfire_census_{at}");
        // the caches settle on the first frame
        let quads = l.quads();
        let first = l.shot_with(Cod4Options::default(), quads, &name);
        let t = std::time::Instant::now();
        let quads = l.quads();
        let again = l.shot_with(Cod4Options::default(), quads, &name);
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        assert!(again == first, "view {at}: the frame holds still");
        let tris = l.rig.r.vis_counts().tris.0;
        // gamma 1 and no overbright: no gamma pass (cod4-client-perf.md 30)
        assert!(l.rig.r.gamma_skipped, "view {at}");
        out.lock().unwrap().push((at, tris, l.rig.r.census(), ms));
        false
    });
    if !ran {
        return;
    }
    let rows = rows.lock().unwrap();
    for (at, tris, c, ms) in rows.iter() {
        println!(
            "view {at} ({tris} tris): {} draws (sky {} world {} ents {} gun {} marks {} fx {} dlights {} prepass world {} ents {}), {} multidraws, {} pipelines, {} bind groups, {ms:.0} ms",
            c.draws(),
            c.sky,
            c.world,
            c.ents,
            c.gun,
            c.marks,
            c.fx,
            c.dlights,
            c.prepass_world,
            c.prepass_ents,
            c.multidraws,
            c.pipelines,
            c.bind_groups,
        );
        assert!(c.bind_groups * 3 < c.draws() * 2, "view {at}");
    }
    assert_eq!(rows.len(), want, "every view drew");
}
