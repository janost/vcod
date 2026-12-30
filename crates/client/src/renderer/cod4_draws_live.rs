//! What a CoD4 frame draws and binds (cod4-client-perf.md 21), at
//! mp_crossfire's heavy views. Prints per view the [`PassCensus`] and the
//! encode-to-readback time.

use super::cod4_worldfx_live::{
    FRAME, PLAIN, floatz_against_the_copy, floatz_facing_a_feather, joined,
};
use super::*;
use crate::play::rig::{WAR, War};

/// mp_crossfire's views: `cod4_perf.sh`'s held one (cod4-client-perf.md 1), the
/// heaviest spawn view beside it and one near the median. `VCOD_CENSUS_VIEWS="x
/// y z yaw pitch; ..."` replaces them.
const VIEWS: [[f32; 5]; 3] = [
    [5232.0, -888.0, 240.0, 225.0, 0.0],
    [5232.0, -888.0, 240.0, 270.0, 0.0],
    [3990.0, -1110.0, 60.0, 180.0, 0.0],
];

fn views() -> Vec<[f32; 5]> {
    let Ok(s) = std::env::var("VCOD_CENSUS_VIEWS") else {
        return VIEWS.to_vec();
    };
    let view = |v: &str| {
        let v: Vec<f32> = v.split_whitespace().map(|x| x.parse().unwrap()).collect();
        v.try_into().expect("x y z yaw pitch")
    };
    s.split(';').map(view).collect()
}

/// Then `floatZ`, at the held view's many draws and before a feather.
#[test]
fn cod4_live_crossfire_draw_census_and_floatz() {
    let war = War {
        map: "mp_crossfire",
        rig: PLAIN,
        ..WAR
    };
    joined(war, |l| {
        l.run(2.0);
        for (at, view) in views().into_iter().enumerate() {
            l.run(FRAME);
            l.look(view);
            l.rig.r.depth_prepass = true;
            let name = format!("crossfire_census_{}", at + 1);
            // the caches settle on the first frame
            let first = l.shot(Cod4Options::default(), &name);
            let t = std::time::Instant::now();
            let again = l.shot(Cod4Options::default(), &name);
            let ms = t.elapsed().as_secs_f32() * 1000.0;
            assert!(again == first, "view {at}: the frame holds still");
            // gamma 1 and no overbright: no gamma pass (cod4-client-perf.md 30)
            assert!(l.rig.r.gamma_skipped, "view {at}");
            let (tris, c) = (l.rig.r.vis_counts().tris.0, l.rig.r.census());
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
        l.look(VIEWS[0]);
        floatz_against_the_copy(l, "mp_crossfire");
        floatz_facing_a_feather(l, "mp_crossfire_search");
    });
}
