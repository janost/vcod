//! CoD4's sniper scope on the live path (cod4-client-view.md 4.6): the
//! overlay's clear centre matches the same view drawn bare.

use super::*;
use crate::harness::{clk_now, since};
use crate::play::input::Action;
use crate::play::rig::{Cod4Opts, Rig, WAR, War};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
struct Seen {
    /// The hip frame drew the gun; the scoped one did not.
    hip_gun: bool,
    scoped_gun: bool,
    /// The sight's lerp and fov at the scoped frame.
    pos_frac: f32,
    fov: f32,
    /// The scoped frame's HUD quads (the overlay among them).
    hud_quads: usize,
    /// Of the centre box's pixels, those the live scoped frame draws as
    /// the bare view does, and the box's size.
    centre_same: usize,
    centre: usize,
    /// The centre box's mean brightness, live and bare.
    centre_luma: [f32; 2],
    /// Pixels the overlay darkens out at the frame's corners.
    corner_dark: usize,
}

#[test]
fn cod4_live_sniper_scope_shows_the_world_through_its_centre() {
    let war = War {
        rig: Cod4Opts {
            class: "sniper_mp,0",
            ..WAR.rig
        },
        ..WAR
    };
    let Some(seen) = war.play(play, |_, _, _| true) else {
        return;
    };
    println!("{seen:#?}");
    assert!(seen.hip_gun, "the hip frame draws the gun");
    assert_eq!(seen.pos_frac, 1.0, "fully sighted");
    assert!(!seen.scoped_gun, "the gun hides under the scope's overlay");
    assert!(seen.hud_quads > 0, "the overlay draws");
    assert!(
        seen.centre_same * 10 > seen.centre * 8,
        "{} of {} centre pixels show the world",
        seen.centre_same,
        seen.centre
    );
    assert!(
        seen.corner_dark > 1000,
        "{} dark corner pixels",
        seen.corner_dark
    );
}

fn luma(p: &[u8]) -> f32 {
    (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) as f32 / 3.0
}

/// The centre box (a sixth of the height square) of `live` against
/// `bare`: pixels within 24 summed levels, the box's size, and each
/// box's mean brightness.
fn centre(live: &[u8], bare: &[u8]) -> (usize, usize, [f32; 2]) {
    let (w, h) = (WAR.rig.size.0 as usize, WAR.rig.size.1 as usize);
    let half = h / 12;
    let (mut same, mut n, mut sum) = (0, 0, [0.0; 2]);
    for y in h / 2 - half..h / 2 + half {
        for x in w / 2 - half..w / 2 + half {
            let i = (y * w + x) * 4;
            let (p, q) = (&live[i..i + 4], &bare[i..i + 4]);
            let d: u32 = (0..3).map(|k| u32::from(p[k].abs_diff(q[k]))).sum();
            same += usize::from(d <= 24);
            n += 1;
            sum[0] += luma(p);
            sum[1] += luma(q);
        }
    }
    (same, n, sum.map(|s| s / n as f32))
}

/// Pixels in the frame's four corner boxes the live frame draws near
/// black where the bare one does not.
fn corner_dark(live: &[u8], bare: &[u8]) -> usize {
    let (w, h) = (WAR.rig.size.0 as usize, WAR.rig.size.1 as usize);
    let s = h / 6;
    let mut n = 0;
    for (x0, y0) in [(0, 0), (w - s, 0), (0, h - s), (w - s, h - s)] {
        for y in y0..y0 + s {
            for x in x0..x0 + s {
                let i = (y * w + x) * 4;
                n += usize::from(luma(&live[i..i + 4]) < 8.0 && luma(&bare[i..i + 4]) >= 8.0);
            }
        }
    }
    n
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
        if turned_at.is_none() {
            // the spawn may face a wall
            rig.cam.yaw = rig.open_yaw(rig.cam.pos, 2000.0);
            turned_at = Some(clk_now());
            return true;
        }
        // The waits draw nothing: no later frame reads one, and lavapipe
        // takes most of a second for each.
        let wait = |from: Option<Instant>, secs| {
            from.is_some_and(|t| since(t) < Duration::from_secs(secs))
        };
        if wait(turned_at, 1) || wait(sighted_at, 3) {
            return true;
        }
        // the frame main draws: the pump's gun, depth of field and HUD
        let (gun, fov) = (vm.is_some(), drawn.fov_x);
        rig.r.render(drawn, vm);
        if sighted_at.is_none() {
            seen.hip_gun = gun;
            rig.r.shot("scope_hip");
            rig.key(Action::Ads, true);
            sighted_at = Some(clk_now());
            return true;
        }
        seen.scoped_gun = gun;
        seen.pos_frac = rig.cod4_mut().view_ps().map_or(0.0, |p| p.pos_frac);
        seen.fov = fov;
        seen.hud_quads = rig.hud.len();
        let last = |part: &str| rig.hud.iter().rposition(|image| image.contains(part));
        let (scope, rounds) = (last("scope"), last("ammo_counter"));
        assert!(
            scope.is_some() && scope < rounds,
            "the scope's black under the HUD: {scope:?}, {rounds:?}"
        );
        let live = rig.r.shot("scope_live");
        // the same view bare: no gun, no HUD, no depth of field
        rig.r.cod4_options = Cod4Options {
            dof: false,
            ..Default::default()
        };
        let view = rig.view_from(rig.cam.pos, (rig.cam.yaw, rig.cam.pitch));
        let bare = rig.shot(view, "scope_bare");
        (seen.centre_same, seen.centre, seen.centre_luma) = centre(&live, &bare);
        seen.corner_dark = corner_dark(&live, &bare);
        false
    });
    seen
}
