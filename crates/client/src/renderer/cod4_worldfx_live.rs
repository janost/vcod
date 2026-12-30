//! CoD4's world fx on the live path: the tracer's beam, the vision set's glow,
//! the distortion glass and a static model's feathered beam (cod4-effects.md
//! 12, 14 and 17, cod4-world.md 11.4). The world tests move the drawn eye in
//! front of their surface.

use super::frame_rig::diff;
use super::*;
use crate::play::input::Action;
use crate::play::rig::{Cod4Opts, Rig, WAR, War};
use glam::Vec3;
use std::time::Duration;
use vcod_common::fguard;

/// What a test's step sees each frame.
pub(super) struct Live<'a> {
    pub rig: &'a mut Rig,
    /// Seconds since the spawn's first drawn frame.
    pub t: f32,
    /// The drawn eye and angles (radians), which a step may move.
    pub eye: Vec3,
    pub yaw: f32,
    pub pitch: f32,
}

impl Live<'_> {
    fn frame(&self) -> Frame {
        self.rig.view_from(self.eye, (self.yaw, self.pitch))
    }

    /// One frame under `options` with this frame's fx quads, its BGRA
    /// bytes ([`Renderer::shot`]).
    fn shot(&mut self, options: Cod4Options, name: &str) -> Vec<u8> {
        let quads = self.quads();
        self.shot_with(options, quads, name)
    }

    pub(super) fn shot_with(
        &mut self,
        options: Cod4Options,
        quads: Vec<crate::fx::sim::FxQuad>,
        name: &str,
    ) -> Vec<u8> {
        let frame = self.frame();
        let rig = &mut *self.rig;
        // the options first: the quads' feather reads `r_zFeather`
        rig.r.cod4_options = options;
        rig.r.set_fx_quads(&rig.fs, quads, rig.time);
        let px = rig.shot(frame, name);
        rig.r.cod4_options = Cod4Options::default();
        px
    }

    /// This frame's fx quads from the drawn eye.
    pub(super) fn quads(&self) -> Vec<crate::fx::sim::FxQuad> {
        let (_, right, up) = crate::camera::basis(self.yaw, self.pitch);
        self.rig.fx.build_quads(self.eye, right, up, self.rig.time)
    }

    /// The soups drawn with a material `pick` takes, as (centre, normal).
    fn surfaces(&self, pick: impl Fn(&Material) -> bool) -> Vec<(Vec3, Vec3)> {
        let bsp = &self.rig.bsp;
        bsp.soups
            .iter()
            .filter(|s| {
                let name = &bsp.materials[s.material as usize].name;
                self.rig.r.shader_lib.get(name).is_some_and(&pick)
            })
            .filter_map(|s| {
                let v = &bsp.verts
                    [s.first_vertex as usize..s.first_vertex as usize + s.vertex_count as usize];
                let n = v.len().max(1) as f32;
                let c = v.iter().map(|v| Vec3::from(v.pos)).sum::<Vec3>() / n;
                let nrm = v.iter().map(|v| Vec3::from(v.normal)).sum::<Vec3>();
                (nrm.length_squared() > 0.0).then(|| (c, nrm.normalize()))
            })
            .collect()
    }

    /// Puts the eye `dist` out from `at` along `normal`, looking back at it.
    fn face(&mut self, (at, normal): (Vec3, Vec3), dist: f32) {
        self.eye = at + normal * dist;
        let d = -normal;
        self.yaw = d.y.atan2(d.x);
        self.pitch = fguard::clamp(d.z, -1.0, 1.0).asin();
    }
}

impl Live<'_> {
    /// Whether the frame draws the same bytes with `r_vc_depthprepass`
    /// (cod4-client-perf.md 12).
    fn prepass_matches(&mut self, name: &str) -> bool {
        let off = self.shot(Cod4Options::default(), &format!("{name}_prepass0"));
        self.rig.r.depth_prepass = true;
        let on = self.shot(Cod4Options::default(), &format!("{name}_prepass1"));
        self.rig.r.depth_prepass = false;
        off == on
    }
}

/// `war` with `step` run every frame past the spawn, turned to its longest open view, until it
/// returns true or 90 s pass.
pub(super) fn session(war: War, mut step: impl FnMut(&mut Live) -> bool + Send + 'static) -> bool {
    let play = move |rig: &mut Rig| {
        let mut first: Option<f64> = None;
        rig.play(Duration::from_secs(90), |rig| {
            rig.frame().unwrap();
            // the effects' `spawnRange` culls against the drawn camera
            assert_eq!(rig.fx.view(), Some(rig.cam.pos), "no fx view");
            if rig.time < 2.0 {
                return true;
            }
            let Some(first) = first else {
                // the spawn may face a wall
                rig.cam.yaw = rig.open_yaw(rig.cam.pos, 2000.0);
                first = Some(rig.time);
                return true;
            };
            let mut l = Live {
                t: (rig.time - first) as f32,
                eye: rig.cam.pos,
                yaw: rig.cam.yaw,
                pitch: rig.cam.pitch,
                rig,
            };
            !step(&mut l)
        });
    };
    war.play(play, |_, _, _| true).is_some()
}

/// Cheats on, for `setviewpos`.
const CHEATS: &[(&str, &str)] = &[("sv_cheats", "1")];

/// [`WAR`]'s rig at `size`, one sample.
pub(super) const fn plain(size: (u32, u32)) -> Cod4Opts {
    Cod4Opts {
        samples: 1,
        size,
        ..WAR.rig
    }
}

/// cod4-effects.md 12.
#[test]
fn cod4_live_tracer_draws_the_corkscrew_beam() {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new((0usize, 0usize, 0usize)));
    let out = seen.clone();
    let mut pressed: Option<f32> = None;
    let ran = session(WAR, move |l| {
        // past the prematch's freeze, bursts until a tracer flies
        if l.t > 4.0 {
            let down = pressed.is_some_and(|p| l.t - p < 0.4);
            if pressed.is_none_or(|p| l.t - p > 0.8) {
                l.rig.cod4_mut().session.input.key(Action::Attack, true);
                pressed = Some(l.t);
            } else if !down {
                l.rig.cod4_mut().session.input.key(Action::Attack, false);
            }
        }
        let quads = l.quads();
        let beam = quads.iter().filter(|q| &*q.shader == "gfx_tracer").count();
        if beam == 0 {
            return l.t > 40.0;
        }
        // The beam alone: the muzzle flash saturates the beam's pixels when it
        // fires the same frame.
        let beam_only: Vec<_> = quads
            .into_iter()
            .filter(|q| &*q.shader == "gfx_tracer")
            .collect();
        let on = l.shot_with(Cod4Options::default(), beam_only, "tracer_on");
        let off = l.shot_with(Cod4Options::default(), Vec::new(), "tracer_off");
        *out.lock().unwrap() = (1, beam, diff(&on, &off, 8).0);
        true
    });
    if !ran {
        return;
    }
    let (tracers, quads, lit) = *seen.lock().unwrap();
    println!("tracers {tracers} beam quads {quads} lit pixels {lit}");
    assert_eq!(tracers, 1, "no tracer flew");
    // a cap, at least a segment, a cap
    assert!(quads >= 3, "{quads} quads");
    assert!(lit > 20, "{lit} pixels lit");
}

/// mp_bloc's cutoff is 0.23; mp_bog's 0.93 blooms only a fire's flicker
/// (cod4-world.md 11.4).
#[test]
fn cod4_live_bloc_vision_set_glows() {
    use std::sync::{Arc, Mutex};
    let mut shell = crate::console::shell::Shell::cod4();
    shell.apply_systeminfo(r"\sv_cheats\1");
    let seen = Arc::new(Mutex::new(None));
    let out = seen.clone();
    let war = War {
        map: "mp_bloc",
        ..WAR
    };
    let ran = session(war, move |l| {
        // the set is the map's once the prematch ends
        let glow = l.rig.r.level.look.as_ref().and_then(|k| k.glow);
        if glow.is_none() || l.t < 3.0 {
            return l.t > 40.0;
        }
        let on = l.shot(crate::cod4_options(&shell), "glow_on");
        shell.execute("r_glow 0");
        let off = l.shot(crate::cod4_options(&shell), "glow_off");
        *out.lock().unwrap() = Some(diff(&on, &off, 8).0);
        true
    });
    if !ran {
        return;
    }
    let lit = seen
        .lock()
        .unwrap()
        .expect("mp_bloc's set never named a glow");
    println!("glow moved {lit} pixels");
    assert!(lit > 10_000, "{lit} pixels");
}

/// `wc/office_brickglass` (cod4-world.md 9.5).
#[test]
fn cod4_live_overgrown_glass_bends_the_scene() {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(None));
    let out = seen.clone();
    let war = War {
        map: "mp_overgrown",
        ..WAR
    };
    let ran = session(war, move |l| {
        if l.t < 1.0 {
            return false;
        }
        assert!(l.rig.r.world_fx.is_some(), "no world fx pipelines");
        let glass = l.surfaces(|m| m.distortion.is_some());
        assert!(!glass.is_empty(), "no distortion surface");
        let mut best = 0;
        let mut view = (l.eye, l.yaw, l.pitch);
        // the panes either side, until one shows the bend
        for (i, &(at, n)) in glass.iter().enumerate().take(8) {
            for (side, nrm) in [("front", n), ("back", -n)] {
                l.face((at, nrm), 64.0);
                let on = l.shot(Cod4Options::default(), &format!("glass{i}_{side}_on"));
                let off = l.shot(
                    Cod4Options {
                        distortion: false,
                        ..Default::default()
                    },
                    &format!("glass{i}_{side}_off"),
                );
                let m = diff(&on, &off, 8).0;
                println!(
                    "glass {i} {side}: eye {:.0} yaw {:.0} pitch {:.0}: {m} bent",
                    l.eye,
                    l.yaw.to_degrees(),
                    l.pitch.to_degrees()
                );
                if m > best {
                    best = m;
                    view = (l.eye, l.yaw, l.pitch);
                }
            }
            if best > 2000 {
                break;
            }
        }
        (l.eye, l.yaw, l.pitch) = view;
        let same = l.prepass_matches("glass");
        *out.lock().unwrap() = Some((glass.len(), best, same));
        true
    });
    if !ran {
        return;
    }
    let (panes, bent, same) = seen.lock().unwrap().expect("never drew");
    println!("{panes} glass surfaces, {bent} pixels bent");
    assert!(bent > 2000, "{bent} pixels bent");
    assert!(same, "the glass draws differently under the depth prepass");
}

/// cod4-effects.md 17's spot, reached with `setviewpos`.
#[test]
fn cod4_live_overgrown_glass_spot_shows_the_bricks() {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(None));
    let out = seen.clone();
    let mut sent = None;
    let war = War {
        map: "mp_overgrown",
        sets: CHEATS,
        ..WAR
    };
    let ran = session(war, move |l| {
        if l.t < 3.0 {
            return false;
        }
        let Some(at) = sent else {
            l.rig
                .cod4_mut()
                .session
                .command("setviewpos -525 77 -116 -90 -5");
            sent = Some(l.t);
            return false;
        };
        if l.t - at < 1.5 {
            return l.t > 40.0;
        }
        let on = l.shot(Cod4Options::default(), "bricks_on");
        let off = l.shot(
            Cod4Options {
                distortion: false,
                ..Default::default()
            },
            "bricks_off",
        );
        *out.lock().unwrap() = Some((l.eye, l.yaw.to_degrees(), diff(&on, &off, 8).0));
        true
    });
    if !ran {
        return;
    }
    let (eye, yaw, bent) = seen.lock().unwrap().expect("never drew");
    println!("eye {eye:.1} yaw {yaw:.1}: {bent} pixels bent");
    assert!(
        (eye - Vec3::new(-525.0, 77.0, -116.0)).length() < 2.0,
        "{eye}"
    );
    assert!(bent > 20_000, "{bent} pixels bent");
}

/// `mc_effect_zfeather_falloff_add_nofog_eyeoffset` (cod4-effects.md 14).
#[test]
fn cod4_live_crash_floodlight_beams_feather() {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(None));
    let out = seen.clone();
    let ran = session(WAR, move |l| {
        if l.t < 1.0 {
            return false;
        }
        let beams = l.surfaces(|m| {
            m.feather_view_depth && m.feather.is_some_and(|k| k > 0.0) && !m.stages.is_empty()
        });
        assert!(!beams.is_empty(), "no feathered world surface");
        let mut best = 0;
        let mut view = (l.eye, l.yaw, l.pitch);
        for (i, &b) in beams.iter().enumerate().take(6) {
            l.face(b, 160.0);
            let on = l.shot(Cod4Options::default(), &format!("beam{i}_on"));
            let off = l.shot(
                Cod4Options {
                    zfeather: false,
                    ..Default::default()
                },
                &format!("beam{i}_off"),
            );
            let m = diff(&on, &off, 8).0;
            println!(
                "beam {i}: eye {:.0} yaw {:.0} pitch {:.0}: {m} faded",
                l.eye,
                l.yaw.to_degrees(),
                l.pitch.to_degrees()
            );
            if m > best {
                best = m;
                view = (l.eye, l.yaw, l.pitch);
            }
            if best > 500 {
                break;
            }
        }
        (l.eye, l.yaw, l.pitch) = view;
        let same = l.prepass_matches("beam");
        *out.lock().unwrap() = Some((beams.len(), best, same));
        true
    });
    if !ran {
        return;
    }
    let (n, faded, same) = seen.lock().unwrap().expect("never drew");
    println!("{n} feathered surfaces, {faded} pixels faded");
    assert!(faded > 500, "{faded} pixels faded");
    assert!(same, "the beam draws differently under the depth prepass");
}

/// cod4-effects.md 18: the nearest fire's smoke draws under a fifth of its
/// alpha, the farther two are past the element's 1250 range.
#[test]
fn cod4_live_crash_sedan_spot_fades_the_fire_smoke() {
    use std::sync::{Arc, Mutex};
    // firelp_small_pm's placements (maps/createfx/mp_crash_fx.gsc)
    const FIRES: [Vec3; 3] = [
        Vec3::new(373.468, 419.477, 161.112),
        Vec3::new(786.87, 611.93, 157.891),
        Vec3::new(766.895, 479.279, 148.814),
    ];
    let seen = Arc::new(Mutex::new(None));
    let out = seen.clone();
    let mut sent = None;
    let war = War {
        sets: CHEATS,
        ..WAR
    };
    let ran = session(war, move |l| {
        if l.t < 3.0 {
            return false;
        }
        let Some(at) = sent else {
            l.rig
                .cod4_mut()
                .session
                .command("setviewpos -279 1396 233 -56 10");
            sent = Some(l.t);
            return false;
        };
        if l.t - at < 6.0 {
            return l.t > 60.0;
        }
        let quads = l.quads();
        let smoke: Vec<(f32, f32)> = quads
            .iter()
            .filter(|q| q.shader.ends_with("gfx_smk_white_atlas"))
            .filter_map(|q| {
                let c = q.verts.iter().map(|v| Vec3::from(*v)).sum::<Vec3>() / 4.0;
                FIRES
                    .iter()
                    .any(|f| (c - *f).truncate().length() < 250.0)
                    .then(|| ((c - l.eye).length(), q.rgba[3]))
            })
            .collect();
        l.shot(Cod4Options::default(), "crash_sedan");
        *out.lock().unwrap() = Some((l.eye, quads.len(), smoke));
        true
    });
    if !ran {
        return;
    }
    let (eye, n, smoke) = seen.lock().unwrap().take().expect("never drew");
    println!("eye {eye:.1}: {n} quads, fire smoke {smoke:?}");
    assert!(
        (eye.truncate() - glam::Vec2::new(-279.0, 1396.0)).length() < 2.0,
        "{eye}"
    );
    assert!(!smoke.is_empty(), "no fire smoke drawn");
    for (dist, alpha) in &smoke {
        assert!(*dist < 1300.0, "a farther fire smokes: {dist}");
        assert!(*alpha < 0.2, "{dist} {alpha}");
    }
}

/// What [`floatz_against_the_copy`] measured at one view.
#[derive(Debug, Default)]
struct FloatzDiff {
    /// The frame's pixels that moved, and by up to how many levels.
    moved: usize,
    max_level: u8,
    /// `floatZ` texels nearer and farther in the prepass's than in the copy.
    nearer: usize,
    farther: usize,
    /// The prepass's draws with the copy, and writing `floatZ`.
    prepass: (usize, usize),
    /// The pixels the feather moves (`r_zFeather` 0 against 1).
    feathered: usize,
}

/// `floatZ` from the split's depth copy against the depth prepass's
/// (cod4-client-perf.md 35). With `r_zFeather` 0 the two paths draw the same
/// bytes.
fn floatz_against_the_copy(l: &mut Live, name: &str) -> FloatzDiff {
    l.rig.r.depth_prepass = true;
    let mut d = FloatzDiff::default();
    let mut shots = Vec::new();
    for floatz in [false, true] {
        l.rig.r.floatz_prepass = floatz;
        let off = l.shot(
            Cod4Options {
                zfeather: false,
                ..Default::default()
            },
            &format!("{name}_floatz{}_zfeather0", u8::from(floatz)),
        );
        let frame = l.shot(
            Cod4Options::default(),
            &format!("{name}_floatz{}", u8::from(floatz)),
        );
        let n = l.rig.r.prepass_drawn.get();
        if floatz {
            d.prepass.1 = n;
        } else {
            d.prepass.0 = n;
        }
        shots.push((off, frame, l.rig.r.read_floatz()));
    }
    l.rig.r.floatz_prepass = true;
    l.rig.r.depth_prepass = false;
    let [(off0, f0, z0), (off1, f1, z1)] = &shots[..] else {
        unreachable!()
    };
    assert!(off0 == off1, "{name}: r_zFeather 0 draws differently");
    d.feathered = diff(off1, f1, 8).0;
    for (p, q) in f0.chunks(4).zip(f1.chunks(4)) {
        let m = (0..3).map(|i| p[i].abs_diff(q[i])).max().unwrap();
        if m > 0 {
            d.moved += 1;
            d.max_level = d.max_level.max(m);
        }
    }
    for (a, b) in z0.iter().zip(z1) {
        if (a - b).abs() > a.abs() * 1e-4 {
            if b < a {
                d.nearer += 1;
            } else {
                d.farther += 1;
            }
        }
    }
    // the two `floatZ`s as raw little-endian f32 rows
    if let Some(dir) = std::env::var_os("VCOD_C4_SHOTS") {
        for (z, tag) in [(z0, "copy"), (z1, "prepass")] {
            let bytes: Vec<u8> = z.iter().flat_map(|v| v.to_le_bytes()).collect();
            let path = std::path::Path::new(&dir).join(format!("{name}_floatz_{tag}.f32"));
            std::fs::write(path, bytes).unwrap();
        }
    }
    d
}

/// [`floatz_against_the_copy`] at `view` (`setviewpos`'s x y z yaw pitch), on
/// the first of a frame a second past 6 s where the feather moves 2000 pixels,
/// or at 40 s.
fn floatz_view(map: &'static str, view: &'static str) -> Option<FloatzDiff> {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(None));
    let out = seen.clone();
    let mut sent = None;
    let mut next = 6.0;
    let war = War {
        map,
        sets: CHEATS,
        rig: plain((960, 540)),
        ..WAR
    };
    let ran = session(war, move |l| {
        if l.t < 3.0 {
            return false;
        }
        let Some(at) = sent else {
            l.rig
                .cod4_mut()
                .session
                .command(&format!("setviewpos {view}"));
            sent = Some(l.t);
            return false;
        };
        if l.t - at < next {
            return l.t > 60.0;
        }
        next = l.t - at + 1.0;
        let v: Vec<f32> = view.split(' ').map(|w| w.parse().unwrap()).collect();
        l.eye = Vec3::new(v[0], v[1], v[2]);
        l.yaw = v[3].to_radians();
        l.pitch = -v[4].to_radians();
        let off = l.shot(
            Cod4Options {
                zfeather: false,
                ..Default::default()
            },
            "probe",
        );
        let on = l.shot(Cod4Options::default(), "probe");
        if diff(&off, &on, 8).0 < 2000 && l.t - at < 40.0 {
            return false;
        }
        let d = floatz_against_the_copy(l, map);
        println!("{map} at {:.0} yaw {:.0}: {d:?}", l.eye, l.yaw.to_degrees());
        *out.lock().unwrap() = Some(d);
        true
    });
    let d = seen.lock().unwrap().take();
    ran.then(|| d.expect("the session ended before a view was compared"))
}

/// [`floatz_against_the_copy`] on `map` from 160 units before the feathered
/// surface or sprite the feather moves most pixels at (six of each tried).
fn floatz_search(map: &'static str) -> Option<FloatzDiff> {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(None));
    let out = seen.clone();
    let name = format!("{map}_search");
    let war = War {
        map,
        rig: plain((960, 540)),
        ..WAR
    };
    let ran = session(war, move |l| {
        if l.t < 4.0 {
            return false;
        }
        let feathered = |m: &Material| m.feather.is_some_and(|k| k > 0.0) && !m.stages.is_empty();
        let mut spots = l.surfaces(|m| m.feather_view_depth && feathered(m));
        spots.truncate(6);
        let sprites: Vec<(Vec3, Vec3)> = l
            .quads()
            .iter()
            .filter(|q| l.rig.r.shader_lib.get(&q.shader).is_some_and(feathered))
            .map(|q| {
                let c = q.verts.iter().map(|v| Vec3::from(*v)).sum::<Vec3>() / 4.0;
                let to_eye = (l.eye - c).with_z(0.0).normalize_or(Vec3::X);
                (c, (to_eye + Vec3::Z * 0.4).normalize())
            })
            .step_by(7)
            .take(6)
            .collect();
        spots.extend(sprites);
        let mut best = (0, (l.eye, l.yaw, l.pitch));
        for &spot in &spots {
            l.face(spot, 160.0);
            let on = l.shot(Cod4Options::default(), "probe");
            let off = l.shot(
                Cod4Options {
                    zfeather: false,
                    ..Default::default()
                },
                "probe",
            );
            let m = diff(&on, &off, 8).0;
            if m > best.0 {
                best = (m, (l.eye, l.yaw, l.pitch));
            }
        }
        (l.eye, l.yaw, l.pitch) = best.1;
        let d = floatz_against_the_copy(l, &name);
        println!(
            "{name} at {:.0} yaw {:.0}: {d:?}",
            l.eye,
            l.yaw.to_degrees()
        );
        *out.lock().unwrap() = Some(d);
        true
    });
    let d = seen.lock().unwrap().take();
    ran.then(|| d.expect("the session ended before a view was compared"))
}

/// The sedan spot of cod4-client-perf.md 32.
#[test]
fn cod4_live_floatz_prepass_against_the_copy_at_the_sedan() {
    if let Some(d) = floatz_view("mp_crash", "-279 1396 233 -15 28") {
        assert!(d.prepass.1 > 0, "{d:?}");
    }
}

#[test]
fn cod4_live_floatz_prepass_against_the_copy_on_crossfire() {
    if let Some(d) = floatz_view("mp_crossfire", "5232 -888 180 225 0") {
        assert!(d.prepass.1 > 0, "{d:?}");
    }
}

#[test]
fn cod4_live_floatz_prepass_against_the_copy_facing_a_feather() {
    if let Some(d) = floatz_search("mp_crash") {
        assert!(d.feathered > 500, "{d:?}");
    }
}

#[test]
fn cod4_live_floatz_prepass_against_the_copy_facing_a_crossfire_feather() {
    if let Some(d) = floatz_search("mp_crossfire") {
        assert!(d.feathered > 500, "{d:?}");
    }
}

/// The main pass's fragment counts by kind ([`crate::frame_prof::FRAG_NAMES`])
/// at the current view, `r_zFeather` as `zfeather`, after a few frames
/// (the counts read back late); `None` without `VCOD_FRAG_STATS`.
fn frag_counts(l: &mut Live, zfeather: bool) -> Option<[u64; crate::frame_prof::FRAG_NAMES.len()]> {
    l.rig.r.frag_stats.as_ref()?;
    l.rig.r.cod4_options = Cod4Options {
        zfeather,
        ..Default::default()
    };
    let quads = l.quads();
    l.rig.r.set_fx_quads(&l.rig.fs, quads, l.rig.time);
    for _ in 0..8 {
        let frame = l.frame();
        l.rig.r.render(frame, None);
        let _ = l.rig.r.read_offscreen();
    }
    l.rig.r.cod4_options = Cod4Options::default();
    l.rig.r.frag_stats.as_ref()?.last.map(|(_, c)| c)
}

/// cod4-client-perf.md 37. `VCOD_FRAG_STATS=1` also prints the entities'
/// fragments, per instance and surface.
#[test]
fn cod4_live_sedan_entity_fill() {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(None));
    let out = seen.clone();
    let mut sent = None;
    let view = "-279 1396 293 -15 28";
    let war = War {
        sets: CHEATS,
        rig: plain((1920, 1080)),
        ..WAR
    };
    let ran = session(war, move |l| {
        if l.t < 3.0 {
            return false;
        }
        let Some(at) = sent else {
            l.rig
                .cod4_mut()
                .session
                .command(&format!("setviewpos {view}"));
            sent = Some(l.t);
            return false;
        };
        if l.t - at < 6.0 {
            return l.t > 60.0;
        }
        let v: Vec<f32> = view.split(' ').map(|w| w.parse().unwrap()).collect();
        l.eye = Vec3::new(v[0], v[1], v[2]);
        l.yaw = v[3].to_radians();
        l.pitch = -v[4].to_radians();
        l.rig.r.depth_prepass = true;
        l.shot(Cod4Options::default(), "sedan_fill");
        let names = l.rig.cod4_mut().drawn_names.borrow().clone();
        let census = l.rig.r.ent_census.borrow().clone();
        let sedan = names
            .iter()
            .find(|x| x.1.starts_with("vehicle_80s_sedan1") && (x.3 - l.eye).length() < 200.0)
            .map(|x| x.0);
        let opaque = |inst| census.iter().filter(move |c| c.0 == inst && c.5);
        *out.lock().unwrap() = sedan.map(|i| {
            (
                opaque(i).count(),
                opaque(i).filter(|c| c.4).count(),
                l.rig.r.floatz_drawn.get(),
            )
        });
        let (Some(on), Some(off)) = (frag_counts(l, true), frag_counts(l, false)) else {
            println!("no fragment counts (VCOD_FRAG_STATS)");
            return true;
        };
        println!("feather on  {on:?}\nfeather off {off:?}");
        let n = l.rig.r.dynamic.instances.len() as u32;
        for i in 0..n {
            let draws: Vec<_> = census.iter().filter(|c| c.0 == i).collect();
            if draws.is_empty() {
                continue;
            }
            l.rig.r.ent_only.set(Some((i, None)));
            let f = frag_counts(l, true).unwrap_or_default();
            let name = names
                .iter()
                .find(|x| x.0 == i)
                .map_or("(body)".to_string(), |x| {
                    format!("{} ent {} at {:.0}", x.1, x.2, x.3)
                });
            let tris: u32 = draws.iter().map(|d| d.2).sum();
            let stages: usize = draws.iter().map(|d| d.3).sum();
            let equal = draws.iter().filter(|d| d.4).count();
            println!(
                "inst {i} {name}: {} surfaces ({equal} under EQUAL), {stages} stages, {tris} tris, ents frags {}",
                draws.len(),
                f[1]
            );
            for d in &draws {
                l.rig.r.ent_only.set(Some((i, Some(d.1))));
                let f = frag_counts(l, true).unwrap_or_default();
                println!(
                    "  surface {} {} tris, {} stages, EQUAL {}: {} frags",
                    d.1, d.2, d.3, d.4, f[1]
                );
            }
        }
        l.rig.r.ent_only.set(None);
        l.rig.r.depth_prepass = false;
        true
    });
    if !ran {
        return;
    }
    let (opaque, equal, floatz) = seen.lock().unwrap().expect("no sedan by the eye");
    println!("sedan: {equal} of {opaque} opaque surfaces under EQUAL, floatZ prepass {floatz}");
    assert!(floatz, "the feather drew no floatZ prepass");
    assert!(opaque > 0 && equal == opaque);
}
