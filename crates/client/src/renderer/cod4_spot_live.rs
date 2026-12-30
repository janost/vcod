//! CoD4's spot light shadow map on the live path (cod4-world.md 3.5), under
//! mp_crash's spot light 3, its beam straight down onto a tiled room.

use super::*;
use crate::play::rig::{Rig, WAR, War};
use glam::Vec3;
use std::time::Duration;

/// mp_crash's spot light 3 (`--example spot_lights`).
const LIGHT: usize = 3;
const LIGHT_AT: Vec3 = Vec3::new(60.0, -684.0, 255.0);
/// The tiles 70 units off the light toward the room's open side (yaw
/// 67.5), where the view looks.
const BODY_AT: Vec3 = Vec3::new(86.8, -619.3, 185.125);
/// Behind the light, on the room's other side.
const OUR_AT: Vec3 = Vec3::new(37.0, -739.4, 185.125);

#[derive(Debug, Default)]
struct Seen {
    chosen: Option<usize>,
    /// Pixels the body's shadow darkened against
    /// `r_spotLightEntityShadows` 0, and brightened (none expected).
    darker: usize,
    brighter: usize,
    /// Pixels the map moved against `r_spotLightShadows` 0: the body's
    /// shadow and the baked visibility the map stands in for.
    changed: usize,
}

#[test]
fn cod4_live_spot_light_shadows_its_ground() {
    // a body standing on the tiles in the light, its shadow cast away from
    // the light into the view
    let war = War { bots: 1, ..WAR };
    let seen = war.play(play, |sv, _, _| {
        let bot = sv.bots_mut().and_then(|b| b.bots().keys().next().copied());
        // the bot on the tiles, us behind the light (in the room, so the
        // snapshots carry the bot)
        if let Some(l) = sv.game.level.as_mut() {
            for slot in 0..4 {
                let at = if Some(slot) == bot { BODY_AT } else { OUR_AT };
                let Some(ps) = l.playerstate(slot) else {
                    continue;
                };
                let o =
                    [0, 1].map(|k| f32::from_bits(ps.get(&format!("origin[{k}]")).unwrap_or(0)));
                if (o[0] - at.x).hypot(o[1] - at.y) > 2.0 {
                    l.set_view_pos(slot, [at.x, at.y, at.z + 60.0], [0.0, 67.5, 0.0]);
                }
            }
        }
        true
    });
    let Some(seen) = seen else {
        return;
    };
    println!("{seen:#?}");
    assert_eq!(seen.chosen, Some(LIGHT));
    assert!(seen.darker > 300, "{seen:?}");
    assert!(seen.brighter < seen.darker / 20, "{seen:?}");
    assert!(seen.changed > seen.darker, "{seen:?}");
}

fn luma(p: &[u8]) -> i32 {
    i32::from(p[0]) + i32::from(p[1]) + i32::from(p[2])
}

fn play(rig: &mut Rig) -> Seen {
    rig.play(Duration::from_secs(30), |rig| {
        rig.frame().unwrap();
        rig.time < 3.0
    });
    // from 30 under the light, 40 degrees down along its most open side
    let eye = LIGHT_AT - Vec3::Z * 30.0;
    let yaw = rig.open_yaw(eye, 1000.0);
    let view = |rig: &Rig, later: f64| Frame {
        time: rig.time + later,
        ..rig.view_from(eye, (yaw, (-40f32).to_radians()))
    };
    println!("eye {eye} yaw {}", yaw.to_degrees());
    // the pick, then past its 1 s fade
    rig.r.spot_shadow_set = crate::cod4_spotshadow::Settings::default();
    rig.r.render(view(rig, 0.0), None);
    let on = rig.shot(view(rig, 2.0), "spot_on");
    let chosen = rig
        .r
        .shadowed_spots()
        .iter()
        .map(|s| s.0)
        .find(|&l| l == LIGHT);
    let render = |rig: &mut Rig, settings, name| {
        rig.r.spot_shadow_set = settings;
        rig.shot(view(rig, 2.0), name)
    };
    // the same light kept, its fade run: then the map off
    let no_ents = render(
        rig,
        crate::cod4_spotshadow::Settings {
            entities: false,
            ..Default::default()
        },
        "spot_no_entities",
    );
    let off = render(
        rig,
        crate::cod4_spotshadow::Settings {
            on: false,
            ..Default::default()
        },
        "spot_off",
    );
    let count = |a: &[u8], b: &[u8]| {
        a.chunks(4).zip(b.chunks(4)).fold((0, 0), |(d, l), (p, q)| {
            let k = luma(p) - luma(q);
            (d + usize::from(k < -8), l + usize::from(k > 8))
        })
    };
    let (darker, brighter) = count(&on, &no_ents);
    let (d, l) = count(&on, &off);
    Seen {
        chosen,
        darker,
        brighter,
        changed: d + l,
    }
}
