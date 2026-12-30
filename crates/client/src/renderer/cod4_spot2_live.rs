//! CoD4's spot shadow history on the live path (cod4-world.md 3.5), among
//! mp_carentan's house lights 3 to 8: `sm_maxLights` 1 fades the others out
//! over `sm_spotShadowFadeTime` rather than at once.

use super::*;
use crate::play::rig::{Rig, WAR, War};
use glam::Vec3;
use std::time::Duration;

/// Among mp_carentan's house lights 3 to 8 (`--example spot_lights`).
const EYE: Vec3 = Vec3::new(-760.0, 1900.0, 230.0);

#[derive(Debug, Default)]
struct Seen {
    /// The tiles held with `sm_maxLights` 4, a frame after 1, and past
    /// the fade.
    four: Vec<(usize, f32)>,
    dropping: Vec<(usize, f32)>,
    one: Vec<(usize, f32)>,
    /// Pixels the tiles past the first moved.
    changed: usize,
}

#[test]
fn cod4_live_spot_shadows_hold_several_lights_and_fade_out() {
    let war = War {
        map: "mp_carentan",
        ..WAR
    };
    let Some(seen) = war.play(play, |_, _, _| true) else {
        return;
    };
    println!("{seen:#?}");
    assert!(seen.four.len() >= 2, "{seen:?}");
    // one frame on: the dropped lights still held, fading
    assert_eq!(seen.dropping.len(), seen.four.len(), "{seen:?}");
    assert!(seen.dropping[1..].iter().all(|e| e.1 < 1.0), "{seen:?}");
    assert_eq!(seen.one.len(), 1, "{seen:?}");
    assert_eq!(seen.one[0].0, seen.four[0].0, "{seen:?}");
    assert!(seen.changed > 100, "{seen:?}");
}

fn luma(p: &[u8]) -> i32 {
    i32::from(p[0]) + i32::from(p[1]) + i32::from(p[2])
}

fn play(rig: &mut Rig) -> Seen {
    rig.play(Duration::from_secs(30), |rig| {
        rig.frame().unwrap();
        rig.time < 3.0
    });
    // along the room's most open side, 20 degrees down
    let yaw = rig.open_yaw(EYE, 1000.0);
    let draw = |rig: &mut Rig, max_lights, later: f64| {
        rig.r.spot_shadow_set = crate::cod4_spotshadow::Settings {
            max_lights,
            ..Default::default()
        };
        let view = rig.view_from(EYE, (yaw, (-20f32).to_radians()));
        let time = rig.time + later;
        let name = if max_lights == 1 {
            "spots_one"
        } else {
            "spots_four"
        };
        rig.shot(Frame { time, ..view }, name)
    };
    draw(rig, 4, 0.0);
    let many = draw(rig, 4, 0.5);
    let four = rig.r.shadowed_spots();
    draw(rig, 1, 0.75);
    draw(rig, 1, 1.0);
    let dropping = rig.r.shadowed_spots();
    let fades = (1..=4).map(|k| draw(rig, 1, 1.0 + f64::from(k) * 0.5));
    let one = fades.last().unwrap();
    let moved = |(p, q): &(&[u8], &[u8])| (luma(p) - luma(q)).abs() > 8;
    Seen {
        four,
        dropping,
        one: rig.r.shadowed_spots(),
        changed: many.chunks(4).zip(one.chunks(4)).filter(moved).count(),
    }
}
