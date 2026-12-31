//! CoD4's world fx on the live path: the tracer's beam, the vision set's glow, the distortion
//! glass, a static model's feathered beam and the smoke by mp_crash's sedan (cod4-effects.md 12, 14,
//! 17 and 18, cod4-world.md 11.4). One session a map and sample count goes from view to view.

use super::frame_rig::diff;
use super::*;
use crate::play::input::Action;
use crate::play::rig::{Cod4Opts, Rig, WAR, War};
use glam::Vec3;
use std::time::Duration;
use vcod_common::fguard;

/// One frame of the game.
pub(super) const FRAME: f32 = 0.016;

/// A joined client past its spawn, and the eye its shots are drawn from.
pub(super) struct Live<'a> {
    pub rig: &'a mut Rig,
    pub eye: Vec3,
    /// Radians, the pitch up.
    pub yaw: f32,
    pub pitch: f32,
}

impl Live<'_> {
    /// Runs the game `secs` on; the eye is the drawn one after it.
    pub(super) fn run(&mut self, secs: f32) {
        self.rig.play(Duration::from_secs_f32(secs), |rig| {
            rig.frame().unwrap();
            // the effects' `spawnRange` culls against the drawn camera
            assert_eq!(rig.fx.view(), Some(rig.cam.pos), "no fx view");
            true
        });
        let cam = &self.rig.cam;
        (self.eye, self.yaw, self.pitch) = (cam.pos, cam.yaw, cam.pitch);
    }

    /// `setviewpos` (x y z yaw pitch), and `secs` there. Needs [`CHEATS`].
    fn stand(&mut self, [x, y, z, yaw, pitch]: [f32; 5], secs: f32) {
        let line = format!("setviewpos {x} {y} {z} {yaw} {pitch}");
        self.rig.cod4_mut().session.command(&line);
        self.run(secs);
        let off = self.eye.truncate().distance(glam::Vec2::new(x, y));
        assert!(off < 2.0, "{line}: at {}", self.eye);
    }

    /// Moves the eye alone, `setviewpos`'s numbers with the pitch down.
    pub(super) fn look(&mut self, [x, y, z, yaw, pitch]: [f32; 5]) {
        self.eye = Vec3::new(x, y, z);
        (self.yaw, self.pitch) = (yaw.to_radians(), -pitch.to_radians());
    }

    fn frame(&self) -> Frame {
        self.rig.view_from(self.eye, (self.yaw, self.pitch))
    }

    /// One frame under `options` with this frame's fx quads, its BGRA
    /// bytes ([`Renderer::shot`]).
    pub(super) fn shot(&mut self, options: Cod4Options, name: &str) -> Vec<u8> {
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

    /// One frame with this frame's clouds and no fx quads.
    fn clouds_shot(&mut self, name: &str) -> Vec<u8> {
        let (_, right, up) = crate::camera::basis(self.yaw, self.pitch);
        let frame = self.frame();
        let rig = &mut *self.rig;
        let clouds = rig.fx.clouds(self.eye, right, up, rig.time);
        rig.r.set_fx_quads(&rig.fs, Vec::new(), rig.time);
        rig.r.set_fx_clouds(&rig.fs, None, &clouds, rig.time);
        rig.shot(frame, name)
    }

    /// One frame with no fx quads, under `laser`.
    fn laser_shot(&mut self, laser: Option<crate::cod4_laser::Laser>, name: &str) -> Vec<u8> {
        let (fwd, right, up) = crate::camera::basis(self.yaw, self.pitch);
        let frame = self.frame();
        let rig = &mut *self.rig;
        rig.r.set_fx_quads(&rig.fs, Vec::new(), rig.time);
        if let Some(l) = laser {
            rig.r.set_laser(&rig.fs, &l, (self.eye, fwd, right, up));
        }
        rig.shot(frame, name)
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

/// The pixels that `r_zFeather` 0 moves, `name`d.
fn feathered(l: &mut Live, name: &str) -> usize {
    let on = l.shot(Cod4Options::default(), &format!("{name}_on"));
    let off = l.shot(no_feather(), &format!("{name}_off"));
    diff(&on, &off, 8).0
}

fn no_feather() -> Cod4Options {
    Cod4Options {
        zfeather: false,
        ..Default::default()
    }
}

/// `war` past its spawn, turned to its longest open view, for `play`.
pub(super) fn joined(war: War, play: impl FnOnce(&mut Live) + Send + 'static) {
    let client = move |rig: &mut Rig| {
        let mut l = Live {
            eye: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            rig,
        };
        l.run(2.0);
        // the spawn may face a wall
        l.rig.cam.yaw = l.rig.open_yaw(l.eye, 2000.0);
        l.run(FRAME);
        play(&mut l);
    };
    war.play(client, |_, _, _| true);
}

/// Cheats on, for `setviewpos`.
const CHEATS: &[(&str, &str)] = &[("sv_cheats", "1")];

/// [`WAR`]'s rig at 960 x 540, one sample: `floatZ` comes from the prepass at one alone.
pub(super) const PLAIN: Cod4Opts = Cod4Opts {
    samples: 1,
    size: (960, 540),
    ..WAR.rig
};

/// Four samples: `mc_effect_zfeather_falloff_add_nofog_eyeoffset` on the floodlights' beams
/// (cod4-effects.md 14), then the laser (23) and a tracer's beam (12).
#[test]
fn cod4_live_crash_floodlight_beams_feather_and_a_tracer_draws_its_corkscrew() {
    joined(WAR, |l| {
        l.run(1.0);
        let beams = l.surfaces(|m| m.feather_view_depth && has_feather(m));
        let mut spots = beams.iter().take(6).enumerate();
        let faded = spots.find_map(|(i, &at)| {
            l.face(at, 160.0);
            let n = feathered(l, &format!("beam{i}"));
            println!("beam {i}: eye {:.0}: {n} faded", l.eye);
            (n > 500).then_some(n)
        });
        assert!(faded.is_some(), "no beam of {} fades", beams.len());
        assert!(l.prepass_matches("beam"), "the depth prepass moves a beam");

        // past the prematch's freeze, the laser on the ground ahead
        l.run(3.0);
        let level = std::mem::replace(&mut l.rig.cam.pitch, -0.3);
        l.rig.shell.server_set("cg_laserForceOn", "1");
        l.run(FRAME);
        let laser = l.rig.cod4_mut().laser.expect("cg_laserForceOn 1");
        println!("{laser:?}, eye {}", l.eye);
        let none = l.laser_shot(None, "laser_off");
        let beam = crate::cod4_laser::Laser {
            light: None,
            ..laser
        };
        let beam = l.laser_shot(Some(beam), "laser_beam");
        let both = l.laser_shot(Some(laser), "laser_both");
        for (what, on, off) in [("beam", &beam, &none), ("light", &both, &beam)] {
            // BGRA: how much more red than green each pixel gained
            let gain = |i: usize, c: usize| i32::from(on[i + c]) - i32::from(off[i + c]);
            let red = (0..on.len()).step_by(4);
            let red = red.filter(|&i| gain(i, 2) > gain(i, 1) + 8).count();
            println!("laser {what}: {red} pixels redder");
            assert!(red > 20, "the laser's {what} turned {red} pixels red");
        }
        l.rig.shell.server_set("cg_laserForceOn", "0");
        l.rig.cam.pitch = level;
        l.run(FRAME);
        assert_eq!(l.rig.cod4_mut().laser, None, "cg_laserForceOn 0");

        // bursts until a tracer flies
        let (start, mut held) = (l.rig.time, false);
        loop {
            let t = l.rig.time - start;
            assert!(t < 40.0, "no tracer lit the frame");
            let down = t % 0.8 < 0.4;
            if down != held {
                l.rig.key(Action::Attack, down);
                held = down;
            }
            l.run(FRAME);
            // the beam alone: the muzzle flash saturates its pixels when it fires the same frame
            let mut beam = l.quads();
            beam.retain(|q| &*q.shader == "gfx_tracer");
            let n = beam.len();
            if n == 0 {
                continue;
            }
            // a cap, at least a segment, a cap
            assert!(n >= 3, "{n} quads");
            let on = l.shot_with(Cod4Options::default(), beam, "tracer_on");
            let off = l.shot_with(Cod4Options::default(), Vec::new(), "tracer_off");
            let lit = diff(&on, &off, 8).0;
            println!("tracer: {n} quads, {lit} pixels lit");
            if lit > 200 {
                break;
            }
        }
    });
}

/// mp_bloc's cutoff is 0.23; mp_bog's 0.93 blooms only a fire's flicker
/// (cod4-world.md 11.4). Its snow stops at the roofs (cod4-effects.md 13.1).
#[test]
fn cod4_live_bloc_vision_set_glows_and_snow_stays_out() {
    let war = War {
        map: "mp_bloc",
        sets: CHEATS,
        ..WAR
    };
    joined(war, |l| {
        let mut shell = crate::console::shell::Shell::cod4();
        shell.apply_systeminfo(r"\sv_cheats\1");
        // the set is the map's once the prematch ends
        l.run(3.0);
        while (l.rig.r.level.look.as_ref()).is_none_or(|k| k.glow.is_none()) {
            assert!(l.rig.time < 45.0, "mp_bloc's set never named a glow");
            l.run(1.0);
        }
        let on = l.shot(crate::cod4_options(&shell), "glow_on");
        shell.execute("r_glow 0");
        let off = l.shot(crate::cod4_options(&shell), "glow_off");
        let lit = diff(&on, &off, 8).0;
        println!("glow moved {lit} pixels");
        assert!(lit > 10_000, "{lit} pixels");

        // the tiled room with the lockers, then a spawn under the sky
        for (name, at, snows) in [
            ("room", [-1873.0, -4830.0, 135.0, 270.0, -13.0], false),
            ("street", [-184.0, -6688.0, 90.0, 95.0, -13.0], true),
        ] {
            l.stand(at, 2.0);
            let none = l.shot_with(
                Cod4Options::default(),
                Vec::new(),
                &format!("snow_{name}_off"),
            );
            let some = l.clouds_shot(&format!("snow_{name}_on"));
            let flakes = diff(&some, &none, 8).0;
            println!("{name}: {flakes} pixels of snow");
            assert_eq!(flakes > 100, snows, "{name}: {flakes} pixels of snow");
        }
    });
}

/// `wc/office_brickglass` (cod4-world.md 9.5) at cod4-effects.md 17's spot.
#[test]
fn cod4_live_overgrown_glass_bends_the_scene() {
    let war = War {
        map: "mp_overgrown",
        sets: CHEATS,
        ..WAR
    };
    joined(war, |l| {
        l.run(3.0);
        l.stand([-525.0, 77.0, -116.0, -90.0, -5.0], 1.5);
        let on = l.shot(Cod4Options::default(), "bricks_on");
        let flat = Cod4Options {
            distortion: false,
            ..Default::default()
        };
        let off = l.shot(flat, "bricks_off");
        let bent = diff(&on, &off, 8).0;
        println!("eye {:.1}: {bent} pixels bent", l.eye);
        assert!(bent > 20_000, "{bent} pixels bent");
        assert!(l.prepass_matches("glass"), "the depth prepass moves it");
    });
}

fn has_feather(m: &Material) -> bool {
    m.feather.is_some_and(|k| k > 0.0) && !m.stages.is_empty()
}

/// `floatZ` from the split's depth copy against the depth prepass's (cod4-client-perf.md 35): the
/// frame stays, and so does all but a sliver of `floatZ`. Returns the pixels the feather moves.
pub(super) fn floatz_against_the_copy(l: &mut Live, name: &str) -> usize {
    /// Of 518,400: an offset surface that 1.7's prepass leaves out. At most 1650 on lavapipe.
    const TEXELS: usize = 5000;
    /// None on lavapipe.
    const MOVED: usize = 200;
    l.rig.r.depth_prepass = true;
    let [(off0, frame0, z0), (off1, frame1, z1)] = [false, true].map(|floatz| {
        l.rig.r.floatz_prepass = floatz;
        let n = u8::from(floatz);
        let off = l.shot(no_feather(), &format!("{name}_floatz{n}_zfeather0"));
        let frame = l.shot(Cod4Options::default(), &format!("{name}_floatz{n}"));
        assert_eq!(l.rig.r.floatz_drawn.get(), floatz, "{name}: the path");
        let z = l.rig.r.read_floatz();
        if let Some(dir) = std::env::var_os("VCOD_C4_SHOTS") {
            let file = std::path::Path::new(&dir).join(format!("{name}_floatz{n}.f32"));
            std::fs::write(file, bytemuck::cast_slice::<f32, u8>(&z)).unwrap();
        }
        (off, frame, z)
    });
    l.rig.r.depth_prepass = false;
    assert!(off0 == off1, "{name}: r_zFeather 0 draws differently");
    let apart = |(a, b): (&f32, &f32)| (a - b).abs() > a.abs() * 1e-4;
    let texels = z0.iter().zip(&z1).filter(|&(a, b)| apart((a, b))).count();
    let (moved, feathered) = (diff(&frame0, &frame1, 2).0, diff(&off1, &frame1, 8).0);
    println!("{name}: {texels} texels apart, {moved} pixels moved, {feathered} feathered");
    assert!(texels <= TEXELS, "{name}: {texels} texels of floatZ apart");
    assert!(moved <= MOVED, "{name}: {moved} pixels moved");
    feathered
}

/// [`floatz_against_the_copy`] from 160 units before the feathered surface or sprite the feather
/// moves most pixels at (six of each tried).
pub(super) fn floatz_facing_a_feather(l: &mut Live, name: &str) {
    let mut spots = l.surfaces(|m| m.feather_view_depth && has_feather(m));
    spots.truncate(6);
    let sprites = l.quads();
    let sprites = sprites
        .iter()
        .filter(|q| l.rig.r.shader_lib.get(&q.shader).is_some_and(has_feather))
        .map(|q| {
            let c = q.verts.iter().map(|v| Vec3::from(*v)).sum::<Vec3>() / 4.0;
            let to_eye = (l.eye - c).with_z(0.0).normalize_or(Vec3::X);
            (c, (to_eye + Vec3::Z * 0.4).normalize())
        });
    spots.extend(sprites.step_by(7).take(6));
    let moves = |&spot: &(Vec3, Vec3)| {
        l.face(spot, 160.0);
        feathered(l, "probe")
    };
    let moved: Vec<usize> = spots.iter().map(moves).collect();
    let best = (0..spots.len()).max_by_key(|&i| moved[i]);
    l.face(spots[best.expect("no feather on the map")], 160.0);
    let n = floatz_against_the_copy(l, name);
    assert!(n > 500, "{name}: {n} pixels feathered");
}

/// Its fires' smoke and fades (cod4-effects.md 18), the sedan's surfaces under EQUAL
/// (cod4-client-perf.md 37), then `floatZ` there and before a feather (35).
#[test]
fn cod4_live_crash_sedan_spot_smokes_fills_and_writes_floatz() {
    // firelp_small_pm's placements (maps/createfx/mp_crash_fx.gsc)
    const FIRES: [Vec3; 3] = [
        Vec3::new(373.468, 419.477, 161.112),
        Vec3::new(786.87, 611.93, 157.891),
        Vec3::new(766.895, 479.279, 148.814),
    ];
    let war = War {
        sets: CHEATS,
        rig: PLAIN,
        ..WAR
    };
    joined(war, |l| {
        l.run(3.0);
        l.stand([-279.0, 1396.0, 233.0, -56.0, 10.0], 6.0);
        let mut smoke = Vec::new();
        for q in l.quads() {
            let c = q.verts.iter().map(|v| Vec3::from(*v)).sum::<Vec3>() / 4.0;
            let by_a_fire = |f: &Vec3| (c - *f).truncate().length() < 250.0;
            if q.shader.ends_with("gfx_smk_white_atlas") && FIRES.iter().any(by_a_fire) {
                smoke.push(((c - l.eye).length(), q.rgba[3]));
            }
        }
        l.shot(Cod4Options::default(), "crash_sedan");
        println!("fire smoke {smoke:?}");
        assert!(!smoke.is_empty(), "no fire smoke drawn");
        // the nearest fire's draws under a fifth of its alpha, the farther two are out of range
        for (dist, alpha) in &smoke {
            assert!(*dist < 1300.0, "a farther fire smokes: {dist}");
            assert!(*alpha < 0.2, "{dist} {alpha}");
        }

        l.look([-279.0, 1396.0, 293.0, -15.0, 28.0]);
        l.rig.r.depth_prepass = true;
        l.shot(Cod4Options::default(), "sedan_fill");
        l.rig.r.depth_prepass = false;
        assert!(l.rig.r.floatz_drawn.get(), "the feather drew no floatZ");
        let names = l.rig.cod4_mut().drawn_names.borrow().clone();
        let sedan = names
            .iter()
            .find(|x| x.1.starts_with("vehicle_80s_sedan1") && (x.3 - l.eye).length() < 200.0)
            .expect("no sedan by the eye")
            .0;
        let census = l.rig.r.ent_census.borrow().clone();
        let opaque: Vec<_> = census.iter().filter(|c| c.0 == sedan && c.2).collect();
        println!("sedan: {} opaque surfaces", opaque.len());
        assert!(!opaque.is_empty() && opaque.iter().all(|c| c.1), "EQUAL");

        // the fires' smoke spawns in the player's view alone
        let view = [-279.0, 1396.0, 233.0, -15.0, 28.0];
        l.stand(view, 6.0);
        l.look(view);
        while feathered(l, "probe") < 2000 {
            assert!(l.rig.time < 60.0, "the smoke never feathers");
            l.run(1.0);
            l.look(view);
        }
        floatz_against_the_copy(l, "mp_crash");
        floatz_facing_a_feather(l, "mp_crash_search");
    });
}
