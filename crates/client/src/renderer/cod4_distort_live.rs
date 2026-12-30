//! CoD4's distortion effects on the live path (cod4-effects.md 17): a thrown
//! frag's explode bends the frame.

use super::frame_rig::diff;
use super::*;
use crate::harness::{clk_now, since};
use crate::play::input::Action;
use crate::play::rig::{Cod4Opts, Rig, WAR, War};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
struct Seen {
    thrown: bool,
    /// Frames drawn with the explode's distortion run in the fx pass.
    haze_frames: usize,
    /// The most pixels the bend moved in one frame, against the same
    /// frame under `r_distortion` 0.
    bent_pixels: usize,
    /// The images of the distortion runs.
    images: Vec<String>,
}

#[test]
fn cod4_live_grenade_haze_bends_the_scene() {
    let war = War {
        rig: Cod4Opts {
            samples: 1,
            ..WAR.rig
        },
        ..WAR
    };
    let Some(seen) = war.play(play, |_, _, _| true) else {
        return;
    };
    println!("{seen:#?}");
    assert!(seen.thrown, "no frag thrown");
    assert!(seen.haze_frames > 0, "the explode drew no distortion run");
    assert!(
        seen.images.iter().any(|m| m.contains("distortion_heat")),
        "{:?}",
        seen.images
    );
    assert!(seen.bent_pixels > 500, "{} pixels bent", seen.bent_pixels);
}

fn play(rig: &mut Rig) -> Seen {
    let mut seen = Seen::default();
    let mut turned_at: Option<Instant> = None;
    let mut thrown_at: Option<Instant> = None;
    let mut explode_at: Option<Instant> = None;
    let mut pressed_at: Option<Instant> = None;
    // only the pair is drawn, so the fx step keeps pace on a slow adapter
    rig.play(Duration::from_secs(90), |rig| {
        rig.frame().unwrap();
        if rig.time < 2.0 {
            return true;
        }
        let Some(turned) = turned_at else {
            // the spawn may face a wall
            rig.cam.yaw = rig.open_yaw(rig.cam.pos, 2000.0);
            turned_at = Some(clk_now());
            return true;
        };
        // past the prematch freeze, a frag held 600 ms and let go, the
        // press and the release a frame apart at least
        if thrown_at.is_none() && since(turned) > Duration::from_secs(3) {
            match pressed_at {
                None => {
                    rig.key(Action::Frag, true);
                    pressed_at = Some(clk_now());
                }
                Some(p) if since(p) > Duration::from_millis(600) => {
                    rig.key(Action::Frag, false);
                    thrown_at = Some(clk_now());
                }
                Some(_) => {}
            }
        }
        if let Some(t) = thrown_at {
            let snap = rig.cod4_mut().session.client().snapshots.last();
            seen.thrown |= snap.is_some_and(|f| {
                f.entities
                    .iter()
                    .any(|e| e.etype() == crate::play::cod4::ET_MISSILE)
            });
            if since(t) > Duration::from_secs(9) {
                return false;
            }
        }
        // the explode's haze; mp_crash's fires draw `gfx_distortion_heat` from
        // the start, bending little
        let (_, right, up) = crate::camera::basis(rig.cam.yaw, rig.cam.pitch);
        let quads = rig.fx.build_quads(rig.cam.pos, right, up, rig.time);
        if !quads
            .iter()
            .any(|q| &*q.shader == "gfx_distortion_heat_far")
        {
            return true;
        }
        // The haze lives 500 ms and grows from nothing: one pair of
        // frames 200 ms into it, as a pair takes lavapipe a while.
        let born = *explode_at.get_or_insert_with(clk_now);
        if since(born) < Duration::from_millis(200) || seen.haze_frames > 0 {
            return true;
        }
        seen.haze_frames += 1;
        for run in rig.r.fx.runs.iter().filter(|run| run.distort) {
            if !seen.images.contains(&run.image) {
                seen.images.push(run.image.clone());
            }
        }
        // the frame as drawn, then the same one under r_distortion 0
        let [bent, flat] = [("haze_on", true), ("haze_off", false)].map(|(name, distortion)| {
            rig.r.cod4_options = Cod4Options {
                distortion,
                ..Default::default()
            };
            let view = rig.view_from(rig.cam.pos, (rig.cam.yaw, rig.cam.pitch));
            rig.shot(view, name)
        });
        rig.r.cod4_options = Cod4Options::default();
        seen.bent_pixels = diff(&bent, &flat, 8).0;
        true
    });
    seen
}
