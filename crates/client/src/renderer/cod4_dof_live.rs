//! CoD4's depth of field (up the sight) and effect feather on the live path.

use super::frame_rig::diff;
use super::*;
use crate::harness::{clk_now, since};
use crate::play::input::Action;
use crate::play::rig::{Rig, WAR};
use glam::Vec3;
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
struct Seen {
    hip: Option<crate::cod4_dof::Dof>,
    ads: Option<crate::cod4_dof::Dof>,
    /// Pixels the depth of field moved, and its frame's sum against the
    /// sharp one's.
    dof_pixels: usize,
    /// The sprite's summed difference from the frame without it, drawn
    /// feathered and hard, and the pixels it covers drawn hard.
    feathered: u64,
    hard: u64,
    sprite_pixels: usize,
    material: String,
    /// A second fireball over the first, in the channels the first lifted
    /// by 32 or more: how far its frame is from (InvDestColor, One) and
    /// from a plain add, summed.
    fire_off_inv: f64,
    fire_off_add: f64,
}

#[test]
fn cod4_live_sight_blurs_and_smoke_feathers() {
    let Some(seen) = WAR.play(play, |_, _, _| true) else {
        return;
    };
    println!("{seen:#?}");
    let hip = seen.hip.expect("a hip frame");
    assert!(!hip.used(), "{hip:?}");
    let ads = seen.ads.expect("a sighted frame");
    assert!(ads.used(), "{ads:?}");
    assert_eq!((ads.near_start, ads.near_blur), (1.0, 6.0));
    assert!(seen.dof_pixels > 1000, "{} pixels", seen.dof_pixels);
    assert!(seen.sprite_pixels > 1000, "{} pixels", seen.sprite_pixels);
    assert!(
        seen.feathered < seen.hard,
        "{} feathered, {} hard",
        seen.feathered,
        seen.hard
    );
    assert!(
        seen.fire_off_inv * 2.0 < seen.fire_off_add,
        "a fireball dims over a bright background: {} off that, {} off a plain add",
        seen.fire_off_inv,
        seen.fire_off_add
    );
}

fn play(rig: &mut Rig) -> Seen {
    let mut seen = Seen::default();
    let mut sighted_at: Option<Instant> = None;
    let mut turned_at: Option<Instant> = None;
    rig.play(Duration::from_secs(40), |rig| {
        let (drawn, vm) = rig.frame().unwrap();
        if rig.time < 2.0 {
            return true;
        }
        let Some(dof) = rig.r.cod4_dof else {
            return true;
        };
        let Some(turned) = turned_at else {
            // the spawn may face a wall
            rig.cam.yaw = rig.open_yaw(rig.cam.pos, 2000.0);
            turned_at = Some(clk_now());
            return true;
        };
        // The waits draw nothing: the pump sets the depth of field without
        // the last frame, and lavapipe takes most of a second for one.
        if since(turned) < Duration::from_secs(1) {
            return true;
        }
        let Some(sighted) = sighted_at else {
            seen.hip = Some(dof);
            rig.key(Action::Ads, true);
            sighted_at = Some(clk_now());
            return true;
        };
        if since(sighted) <= Duration::from_secs(3) {
            return true;
        }
        seen.ads = Some(dof);
        // the frame main would draw, the gun under the depth of field,
        // which settles the caches too
        rig.r.render(drawn, vm);
        // the pump's depth of field, then the same frame sharp; the
        // gun stays out of both, as its sway moves it frame to frame
        let [blurred, sharp] = [("dof_on", true), ("dof_off", false)].map(|(name, on)| {
            rig.r.set_cod4_dof(dof);
            rig.r.cod4_options = Cod4Options {
                dof: on,
                ..Default::default()
            };
            let view = rig.view_from(rig.cam.pos, (rig.cam.yaw, rig.cam.pitch));
            rig.shot(view, name)
        });
        seen.dof_pixels = diff(&blurred, &sharp, 8).0;
        feather(rig, &mut seen);
        false
    });
    seen
}

/// A `zfeather` smoke sprite 80 units square, half in the ground 120
/// ahead of the eye, seen 30 degrees down: none, feathered and hard. Then
/// one fireball there and two.
fn feather(rig: &mut Rig, seen: &mut Seen) {
    let lib = &rig.r.shader_lib;
    let mut names: Vec<&str> = lib
        .names()
        .filter(|n| {
            lib.get(n)
                .is_some_and(|m| m.feather_view_depth && m.feather.is_some_and(|f| f > 0.0))
        })
        .collect();
    names.sort();
    let name = names
        .iter()
        .find(|n| **n == "gfx_smk_white_atlas")
        .or(names.first())
        .map(|n| n.to_string())
        .expect("a zfeather effect material in the session's library");
    seen.material.clone_from(&name);
    let (fwd, right, _) = crate::camera::basis(rig.cam.yaw, 0.0);
    let ahead = rig.cam.pos + fwd * 120.0;
    let world = rig.cod4_mut().session.world().expect("the world");
    let down = world
        .clip
        .trace(ahead, ahead - Vec3::Z * 500.0, Vec3::ZERO, Vec3::ZERO, 1);
    let ground = ahead - Vec3::Z * 500.0 * down.fraction;
    let corner = |dx: f32, dz: f32| (ground + right * dx + Vec3::Z * dz).to_array();
    let quad = |shader: &str| crate::fx::sim::FxQuad {
        blast: 0,
        verts: [
            corner(-40.0, 40.0),
            corner(40.0, 40.0),
            corner(40.0, -40.0),
            corner(-40.0, -40.0),
        ],
        uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        rgba: [[1.0; 4]; 4],
        shader: shader.into(),
        depth_hack: false,
    };
    let pitch = (-30f32).to_radians();
    let mut draw = |zfeather: bool, quads: Vec<_>, label: &str| {
        rig.r.cod4_options = Cod4Options {
            zfeather,
            dof: false,
            glow: false,
            film: false,
            ..Default::default()
        };
        rig.r.set_fx_quads(&rig.fs, quads, rig.time);
        let view = rig.view_from(rig.cam.pos, (rig.cam.yaw, pitch));
        rig.shot(view, label)
    };
    let none = draw(true, Vec::new(), "smoke_none");
    let feathered = draw(true, vec![quad(&name)], "smoke_feathered");
    let hard = draw(false, vec![quad(&name)], "smoke_hard");
    let (n, hard_sum) = diff(&hard, &none, 8);
    seen.sprite_pixels = n;
    seen.hard = hard_sum;
    seen.feathered = diff(&feathered, &none, 8).1;

    let fire = "gfx_fire_ball_atlas_sa";
    let one = draw(true, vec![quad(fire)], "fire_one");
    let two = draw(true, vec![quad(fire), quad(fire)], "fire_two");
    for ((b, o), t) in none.iter().zip(&one).zip(&two) {
        let [b, o, t] = [b, o, t].map(|v| f64::from(*v));
        if o - b >= 32.0 {
            seen.fire_off_inv += (t - (o + (o - b) * (255.0 - o) / (255.0 - b))).abs();
            seen.fire_off_add += (t - (2.0 * o - b).min(255.0)).abs();
        }
    }
}
