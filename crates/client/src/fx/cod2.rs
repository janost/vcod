//! CoD2 effects on vcod's fx system: a parsed [`vcod_cod2::efx::Effect`]
//! becomes [`efx::Emitter`]s that carry their primitive, and each particle's
//! [`Live`] evaluates its channels as the engine does
//! (docs/research/cod2-efx.md 2, 4). The CoD1 start/end curves hold the
//! channels' ends, for the paths that never ask a [`Live`] (decals).

use crate::fx::efx::{self, Curve, CurveV3, Emitter, R1, R3};
use crate::fx::sim::Rng;
use glam::Vec3;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use vcod_cod2::efx::{Channel, Kind, Primitive, attr};
use vcod_common::asset_source::{Asset, AssetSource};
use vcod_common::fguard;

/// One primitive, shared by every particle it spawns.
#[derive(Debug)]
pub struct Element {
    pub prim: Primitive,
    /// Each material's atlas, `(rows, columns)` from its file header
    /// (cod2-materials.md, `textureAtlasRowCount`); 1 x 1 when unread.
    pub atlas: HashMap<String, (u32, u32)>,
}

/// The `.efx` at `path` (any of `fx/a/b`, `/fx/a/b`, `fx/a/b.efx`) as fx
/// emitters; an error carries the engine's reason for refusing it.
pub fn load(fs: &dyn AssetSource, path: &str) -> Result<efx::Effect, String> {
    let e = vcod_cod2::efx::Effect::find(fs, path).map_err(|e| e.to_string())?;
    // An effect may list one material any number of times.
    let atlases = RefCell::new(HashMap::new());
    let atlas = |m: &str| {
        let mut atlases = atlases.borrow_mut();
        *(atlases.entry(m.to_string())).or_insert_with(|| atlas_of(fs, m))
    };
    Ok(efx::Effect {
        emitters: e
            .primitives
            .into_iter()
            .map(|p| to_emitter(p, &atlas))
            .collect(),
    })
}

/// An effect name as the sim chains it: `fx/...` without a leading slash.
fn fx_name(n: &str) -> Arc<str> {
    let key = vcod_cod2::efx::effect_key(n);
    efx::chained_path(key.as_deref().unwrap_or(n)).into()
}

fn r1((a, b): (f32, f32)) -> R1 {
    R1 { a, b }
}

fn r3(v: [(f32, f32); 3]) -> R3 {
    R3 {
        a: v.map(|r| r.0),
        b: v.map(|r| r.1),
    }
}

fn mid((a, b): (f32, f32)) -> f32 {
    (a + b) * 0.5
}

/// A channel's two ends as a CoD1 `linear` curve, each with the range of the channel's scale and,
/// under `random`, its rand curve. Only a decal draws from it (`GetDecalSize`, Mac 0x61f0a).
fn ends(p: &Primitive, c: Channel, random: u32) -> Curve {
    let ch = p.channel(c);
    let far = &p.channels[c as usize + usize::from(p.has(random))];
    let v = |t: f32| R1 {
        a: ch.curve.sample1(t) * ch.scale.0,
        b: far.curve.sample1(t) * ch.scale.1,
    };
    Curve {
        start: v(0.0),
        end: v(1.0),
        ramp: efx::Ramp::LINEAR,
    }
}

fn atlas_of(fs: &dyn AssetSource, name: &str) -> (u32, u32) {
    fs.read(&format!("materials/{name}"))
        .and_then(|b| vcod_cod2::material::MaterialFile::parse(&b).ok())
        .map_or((1, 1), |m| {
            (
                u32::from(m.atlas_rows.max(1)),
                u32::from(m.atlas_columns.max(1)),
            )
        })
}

/// What the sim reads, from the primitive, each material's atlas
/// `(rows, columns)` read by `atlas`; the primitive itself rides along in
/// [`Emitter::cod2`].
pub fn to_emitter(p: Primitive, atlas: &dyn Fn(&str) -> (u32, u32)) -> Emitter {
    let rgb = {
        let ch = p.channel(Channel::Rgb);
        let s = mid(ch.scale);
        let v = |t: f32| {
            let c = ch.curve.sample(t).map(|x| x * s);
            R3 { a: c, b: c }
        };
        CurveV3 {
            start: v(0.0),
            end: v(1.0),
            ramp: efx::Ramp::LINEAR,
        }
    };
    let atlas = p.materials.iter().map(|m| (m.clone(), atlas(m))).collect();
    let names = |v: &[String]| v.iter().map(|n| fx_name(n)).collect();
    Emitter {
        kind: p.kind,
        flags: p.flags,
        spawn_flags: p.spawn_flags,
        count: r1(p.count),
        life: r1(p.life),
        delay: r1(p.delay),
        radius: r1(p.radius),
        height: r1(p.height),
        origin: r3(p.origin),
        origin2: r3(p.origin2),
        cullrange: p.spawn_range.1,
        rotation: r1(p.rotation),
        angle: r3(p.angle),
        angle_delta: r3(p.angle_delta),
        bounce: p.bounce.map(r1),
        bbox: efx::trace_box(p.flags, [p.min.into(), p.max.into()]),
        models: p.models.iter().map(|m| m.as_str().into()).collect(),
        impact_fx: names(&p.impact_fx),
        emit_fx: names(&p.emit_fx),
        death_fx: names(&p.death_fx),
        play_fx: names(&p.play_fx),
        density: r1(p.density),
        variance: r1(p.variance),
        size: ends(&p, Channel::Size, attr::USE_RANDOM_SIZE),
        size2: ends(&p, Channel::Size2, attr::USE_RANDOM_SIZE2),
        non_uniform_scale: p.non_uniform_scale,
        length: ends(&p, Channel::Length, attr::USE_RANDOM_LENGTH),
        alpha: ends(&p, Channel::Alpha, attr::USE_RANDOM_ALPHA),
        rgb,
        shaders: p.materials.iter().map(|m| m.as_str().into()).collect(),
        cod2: Some(Arc::new(Element { prim: p, atlas })),
        ..Emitter::default()
    }
}

/// The per-particle draws of `FX_InitParticle` and the channel instances
/// (Mac 0x59d78, 0x9ffba), and where the particle started.
#[derive(Debug)]
pub struct Live {
    el: Arc<Element>,
    /// `flrand(0, 1)` per random channel, 0 when its flag is off: rgb,
    /// alpha, size, size2, length, rotation delta.
    weight: [f32; 6],
    vel_w: [f32; 3],
    vel2_w: [f32; 3],
    /// Each channel's scale, drawn once.
    scale: [f32; vcod_cod2::efx::CHANNELS],
    /// Spawn point and effect axis, in the space the particle's `pos` is in.
    pub origin: Vec3,
    pub axis: [Vec3; 3],
    /// Up, in the same space; gravity pulls along `-up * -gravity`.
    pub up: Vec3,
    pub life_ms: f32,
    /// Units per second squared, along `up`.
    pub gravity: f32,
    /// Off once a hit has bounced it: the sim's own integration takes over.
    pub moving: bool,
    /// The material drawn and its first atlas frame and rate (frames per
    /// ms), `FX_SetMaterialAndSequenceParams` (Mac 0x5a4fc).
    frame0: u32,
    rate: f32,
    frames: u32,
    grid: (u32, u32),
    /// A `Cloud`'s spin axis (`fx::cod2_cloud::spin_axis`); `None` for
    /// every other kind.
    pub cloud_axis: Option<Vec3>,
}

impl Live {
    /// A new particle of `el` at `origin` on `axis`, drawing `material`;
    /// `index` is its place in the spawn's count.
    pub fn spawn(
        el: Arc<Element>,
        rng: &mut Rng,
        (origin, axis): (Vec3, [Vec3; 3]),
        up: Vec3,
        life_ms: f32,
        material: &str,
        index: u32,
    ) -> Live {
        let p = &el.prim;
        let mut flag = |bits: u32| if p.has(bits) { rng.next_f32() } else { 0.0 };
        let weight = [
            flag(attr::USE_RANDOM_COLORS),
            flag(attr::USE_RANDOM_ALPHA),
            flag(attr::USE_RANDOM_SIZE),
            flag(attr::USE_RANDOM_SIZE2),
            flag(attr::USE_RANDOM_LENGTH),
            flag(attr::USE_RANDOM_ROTATION_DELTA),
        ];
        let mut three = |bits: u32| {
            if p.has(bits) {
                // Drawn z, y, x (`SetRandomVelocityWeights`' arguments).
                let (z, y, x) = (rng.next_f32(), rng.next_f32(), rng.next_f32());
                [x, y, z]
            } else {
                [0.0; 3]
            }
        };
        let vel_w = three(attr::USE_RANDOM_VELOCITY);
        let vel2_w = three(attr::USE_RANDOM_VELOCITY2);
        let gravity = rng.range(p.gravity.0, p.gravity.1);
        let scale = std::array::from_fn(|i| {
            let (a, b) = p.channels[i].scale;
            rng.range(a, b)
        });
        let grid = el.atlas.get(material).copied().unwrap_or((1, 1));
        let frames = grid.0 * grid.1;
        let (frame0, rate) = if frames <= 1 {
            (0, 0.0)
        } else {
            let start = match p.sequence_start_frame_mode {
                0 => p.sequence_fixed_frame.saturating_sub(1).max(0) as u32,
                1 => ((rng.next_f32() * frames as f32) as u32).min(frames - 1),
                _ => index,
            };
            let rate = match p.sequence_play_rate_mode {
                0 => p.sequence_fixed_fps / 1000.0,
                _ => frames as f32 / life_ms.max(1.0),
            };
            (start, rate)
        };
        let cloud_axis = (p.kind == Kind::Cloud)
            .then(|| crate::fx::cod2_cloud::spin_axis(|| rng.range(-1.0, 1.0)));
        Live {
            weight,
            vel_w,
            vel2_w,
            scale,
            origin,
            axis,
            up,
            life_ms,
            gravity,
            moving: true,
            frame0,
            rate,
            frames,
            grid,
            cloud_axis,
            el,
        }
    }

    /// `lerp(curve, rand curve, weight) * scale` at life fraction `t`.
    fn chan(&self, c: Channel, w: f32, t: f32) -> f32 {
        let p = &self.el.prim;
        let a = p.channel(c).curve.sample1(t);
        let b = p.channels[c as usize + 1].curve.sample1(t);
        (a + (b - a) * w) * self.scale[c as usize]
    }

    /// A particle's colour, 0..1 as the byte store clamps it.
    pub fn rgb(&self, t: f32) -> Vec3 {
        self.light_rgb(t).clamp(Vec3::ZERO, Vec3::ONE)
    }

    /// `Particle::UpdateRGB` (Mac 0xa1c6a). `Light::Update` (Mac 0xa2bc8)
    /// passes it on as floats, so a light goes past 1.
    pub fn light_rgb(&self, t: f32) -> Vec3 {
        let p = &self.el.prim;
        let a = Vec3::from(p.channel(Channel::Rgb).curve.sample(t));
        let b = Vec3::from(p.channel(Channel::RgbRand).curve.sample(t));
        a.lerp(b, self.weight[0]) * self.scale[Channel::Rgb as usize]
    }

    /// `Particle::UpdateAlpha` (Mac 0xa5178), clamped to 0..1.
    pub fn alpha(&self, t: f32) -> f32 {
        fguard::clamp(self.chan(Channel::Alpha, self.weight[1], t), 0.0, 1.0)
    }

    pub fn size(&self, t: f32) -> f32 {
        self.chan(Channel::Size, self.weight[2], t)
    }

    pub fn size2(&self, t: f32) -> f32 {
        self.chan(Channel::Size2, self.weight[3], t)
    }

    pub fn length(&self, t: f32) -> f32 {
        self.chan(Channel::Length, self.weight[4], t)
    }

    /// Degrees per 100 ms: `Particle::Update` adds it times the frame's ms
    /// times 0.01 (Mac 0xa7970).
    pub fn rotation_delta(&self, t: f32) -> f32 {
        self.chan(Channel::RotationDelta, self.weight[5], t)
    }

    /// One velocity's displacement integral over life fraction `t`, in
    /// the effect frame, life-seconds (`Particle::IntegrateVelocity`).
    fn integral(&self, first: Channel, w: [f32; 3], t: f32) -> Vec3 {
        let p = &self.el.prim;
        Vec3::from_array(std::array::from_fn(|i| {
            let c = first as usize + i;
            let a = p.channels[c].curve.integrate(t);
            let b = p.channels[c + 3].curve.integrate(t);
            (a + (b - a) * w[i]) * self.scale[c]
        }))
    }

    fn to_frame(&self, v: Vec3, absolute: bool) -> Vec3 {
        if absolute {
            v
        } else {
            self.axis[0] * v.x + self.axis[1] * v.y + self.axis[2] * v.z
        }
    }

    /// Where the particle is `age_s` after its spawn: the path of
    /// [`Live::velocity`], which `Particle::UpdateOrigin` (Mac 0xa47f0) adds up
    /// frame by frame.
    pub fn position(&self, age_s: f32) -> Vec3 {
        let p = &self.el.prim;
        let life_s = self.life_ms * 0.001;
        let t = if life_s > 0.0 {
            (age_s / life_s).min(1.0)
        } else {
            1.0
        };
        let v1 = self.integral(Channel::VelocityX, self.vel_w, t);
        let v2 = self.integral(Channel::Velocity2X, self.vel2_w, t);
        let d = self.to_frame(v1, p.has(attr::ABSOLUTE_VEL))
            + self.to_frame(v2, p.has(attr::ABSOLUTE_VEL2));
        self.origin + d * life_s + self.up * (0.5 * self.gravity * age_s * age_s)
    }

    /// `Particle::GetTotalVelocity` (Mac 0xa3e5e).
    pub fn velocity(&self, age_s: f32) -> Vec3 {
        let p = &self.el.prim;
        let life_s = self.life_ms * 0.001;
        let t = (age_s / life_s).min(1.0);
        let value = |first: Channel, w: [f32; 3]| {
            Vec3::from_array(std::array::from_fn(|i| {
                let c = first as usize + i;
                let a = p.channels[c].curve.sample1(t);
                let b = p.channels[c + 3].curve.sample1(t);
                (a + (b - a) * w[i]) * self.scale[c]
            }))
        };
        let v1 = value(Channel::VelocityX, self.vel_w);
        let v2 = value(Channel::Velocity2X, self.vel2_w);
        self.to_frame(v1, p.has(attr::ABSOLUTE_VEL))
            + self.to_frame(v2, p.has(attr::ABSOLUTE_VEL2))
            + self.up * (self.gravity * t * life_s)
    }

    /// The atlas cell drawn `age_ms` in, as the quad's four uvs in
    /// `make_quad`'s corner order; `None` for a one-frame material
    /// (`Particle::Update`'s sequence step, Mac 0xa7970).
    pub fn uvs(&self, age_ms: f32) -> Option<[[f32; 2]; 4]> {
        if self.frames <= 1 {
            return None;
        }
        let p = &self.el.prim;
        let mut f = ((age_ms * self.rate) as u32).saturating_add(self.frame0);
        if f >= self.frames {
            f = if p.sequence_loop_mode == 1
                && (p.sequence_loop_times < 1
                    || (p.sequence_loop_times as u32)
                        .saturating_add(1)
                        .saturating_mul(self.frames)
                        <= f)
            {
                self.frames - 1
            } else {
                f % self.frames
            };
        }
        let (rows, cols) = self.grid;
        let (cw, ch) = (1.0 / cols as f32, 1.0 / rows as f32);
        let (u0, v0) = ((f % cols) as f32 * cw, (f / cols) as f32 * ch);
        Some([[u0, v0], [u0 + cw, v0], [u0 + cw, v0 + ch], [u0, v0 + ch]])
    }

    /// Whether a sprite of this kind has a length.
    pub fn stretches(&self) -> bool {
        matches!(self.el.prim.kind, Kind::Tail | Kind::Cylinder)
    }

    /// The frame `f` maps points and directions through, applied to the
    /// spawn point and axes (a delayed element posed on its tag).
    pub fn carry(&mut self, point: impl Fn(Vec3) -> Vec3, dir: impl Fn(Vec3) -> Vec3) {
        self.origin = point(self.origin);
        self.axis = self.axis.map(&dir);
        self.up = dir(self.up);
    }

    pub fn prim(&self) -> &Primitive {
        &self.el.prim
    }

    /// A CoD4 element's alpha scale at `dist` from the camera, 0..=1 and 1
    /// without a range: `FX_EvaluateDistanceFade` (iw3mp.exe 0x498010;
    /// cod4-effects.md 18).
    pub fn distance_fade(&self, dist: f32) -> f32 {
        let [fade_in, fade_out] = self.el.prim.fade_ranges;
        if fade_in.1 == 0.0 && fade_out.1 == 0.0 {
            return 1.0;
        }
        // `FX_ClampRangeLerp` (0x497fb0).
        let lerp = |(base, amplitude): (f32, f32)| {
            let x = dist - base;
            if x < 0.0 {
                1.0
            } else if amplitude > x {
                1.0 - x / amplitude
            } else {
                0.0
            }
        };
        let i = if fade_in.1 != 0.0 { lerp(fade_in) } else { 1.0 };
        let o = if fade_out.1 != 0.0 {
            1.0 - lerp(fade_out)
        } else {
            1.0
        };
        (i.min(o) * 255.0 + 0.5).trunc() / 255.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(text: &[u8]) -> Arc<Element> {
        let p = vcod_cod2::efx::parse(text).unwrap().primitives.remove(0);
        Arc::new(Element {
            prim: p,
            atlas: HashMap::new(),
        })
    }

    const UP: [Vec3; 3] = [Vec3::Z, Vec3::X, Vec3::Y];

    /// A Particle whose x velocity runs 0 -> 100 over its life, size 4 at
    /// scale 2, alpha 1 -> 0 over a 2 s life.
    fn rising() -> Live {
        let el = element(
            b"Particle\n{\n\tlife 2000\n\tshaders\n\t[\n\t\tm\n\t]\n\
              \tvelocityX\n\t{\n\t\tcurve\n\t\t[\n\t\t\t0 0 0 0\n\t\t\t1 1 0 0\n\t\t]\n\t\tscale 100\n\t}\n\
              \tsize\n\t{\n\t\tcurve\n\t\t[\n\t\t\t0 4 0 0\n\t\t\t1 4 0 0\n\t\t]\n\t\tscale 2\n\t}\n}\n",
        );
        Live::spawn(
            el,
            &mut Rng::new(7),
            (Vec3::ZERO, UP),
            Vec3::Z,
            2000.0,
            "m",
            0,
        )
    }

    #[test]
    fn a_material_listed_often_is_read_once() {
        let mut fs = vcod_common::pk3::Pk3Fs::empty_of(vcod_common::game::Game::Cod2);
        fs.overlay("materials/m", vec![0; 8 << 20]);
        let list = "m\n".repeat(30_000);
        let text = format!("Particle\n{{\nlife 1\nshaders\n[\n{list}]\n}}\n");
        fs.overlay("fx/a.efx", text.into_bytes());
        let start = std::time::Instant::now();
        let e = load(&fs, "fx/a").unwrap();
        assert_eq!(e.emitters[0].shaders.len(), 30_000);
        assert!(start.elapsed().as_secs() < 2);
    }

    #[test]
    fn position_is_the_velocity_integral_over_the_life() {
        let l = rising();
        // v(t) = 100 t along axis[0] (world z); the integral to t = 0.5 is
        // 100 * 0.5^2 / 2 = 12.5, times the 2 s life = 25.
        let at = l.position(1.0);
        assert!((at - Vec3::new(0.0, 0.0, 25.0)).length() < 1e-3, "{at}");
        // At the end: 100 / 2 * 2 = 100.
        assert!((l.position(2.0).z - 100.0).abs() < 1e-3);
    }

    #[test]
    fn channels_scale_their_curve() {
        let l = rising();
        assert!((l.size(0.3) - 8.0).abs() < 1e-5);
        // Init's default alpha, 1 down to 0.
        assert!((l.alpha(0.25) - 0.75).abs() < 1e-5);
    }

    #[test]
    fn gravity_is_an_acceleration() {
        let mut l = rising();
        l.gravity = -100.0;
        // 25 up from the velocity curve, half of -100 * 1^2 from gravity.
        assert!((l.position(1.0).z - (25.0 - 50.0)).abs() < 1e-3);
        let step = (l.position(1.01) - l.position(0.99)).z / 0.02;
        assert!((step - l.velocity(1.0).z).abs() < 0.1, "{step}");
    }

    #[test]
    fn a_random_weight_blends_towards_the_rand_curve() {
        let el = element(
            b"Particle\n{\n\tflags useRandomAlpha\n\tshaders\n\t[\n\t\tm\n\t]\n\
              \talpha\n\t{\n\t\tcurve\n\t\t[\n\t\t\t0 0 0 0\n\t\t\t1 0 0 0\n\t\t]\n\t}\n\
              \talphaRand\n\t{\n\t\tcurve\n\t\t[\n\t\t\t0 1 0 0\n\t\t\t1 1 0 0\n\t\t]\n\t}\n}\n",
        );
        let mut l = Live::spawn(
            el,
            &mut Rng::new(3),
            (Vec3::ZERO, UP),
            Vec3::Z,
            100.0,
            "m",
            0,
        );
        assert!((0.0..1.0).contains(&l.weight[1]));
        l.weight[1] = 0.25;
        assert!((l.alpha(0.5) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn atlas_frames_step_and_wrap() {
        let mut el =
            element(b"Particle\n{\n\tsequenceFixedFpsValue 10\n\tshaders\n\t[\n\t\tm\n\t]\n}\n");
        Arc::get_mut(&mut el)
            .unwrap()
            .atlas
            .insert("m".into(), (2, 2));
        let l = Live::spawn(
            el,
            &mut Rng::new(1),
            (Vec3::ZERO, UP),
            Vec3::Z,
            1000.0,
            "m",
            0,
        );
        // 10 fps: frame 1 (top right) at 150 ms, frame 2 (bottom left) at
        // 250, back to 0 at 450 (loop mode 0 wraps).
        assert_eq!(l.uvs(150.0).unwrap()[0], [0.5, 0.0]);
        assert_eq!(l.uvs(250.0).unwrap()[0], [0.0, 0.5]);
        assert_eq!(l.uvs(450.0).unwrap()[0], [0.0, 0.0]);
    }

    /// The engine refuses one stock file.
    #[test]
    fn stock_effects_run_through_the_sim() {
        use crate::fx::sim::{FxSystem, Play, SpawnAt};
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let names: Vec<String> = fs
            .names_with_suffix(".efx")
            .into_iter()
            .filter(|n| n.starts_with("fx/"))
            .collect();
        assert_eq!(names.len(), 375);
        let mut refused = Vec::new();
        let (mut drew, mut lit) = (0, 0);
        for n in &names {
            if let Err(e) = load(&fs, n) {
                refused.push(format!("{n}: {e}"));
                continue;
            }
            let mut fx = FxSystem::new();
            let mut now = 1.0;
            let point = SpawnAt::Point { pos: Vec3::ZERO };
            fx.play(&fs, &Play::at(n, point), now);
            let at = SpawnAt::Surface {
                pos: Vec3::new(64.0, 0.0, 0.0),
                normal: Vec3::Z,
            };
            fx.play(&fs, &Play::at(n, at), now);
            let (mut quads, mut lights) = (0, 0);
            for _ in 0..80 {
                now += 0.05;
                fx.step(0.05, now, None);
                fx.spawn_chained(&fs, now);
                let q = fx.build_quads(Vec3::new(-200.0, 0.0, 50.0), Vec3::Y, Vec3::Z, now);
                for quad in &q {
                    assert!(quad.verts.iter().flatten().all(|v| v.is_finite()), "{n}");
                    assert!(
                        quad.rgba.iter().flatten().all(|v| (0.0..=1.0).contains(v)),
                        "{n}"
                    );
                }
                quads += q.len();
                lights += fx.lights(Vec3::ZERO, now).len();
            }
            drew += usize::from(quads > 0);
            lit += usize::from(lights > 0);
        }
        assert_eq!(refused.len(), 1, "{refused:#?}");
        println!("{drew} effects drew quads, {lit} lit");
        assert!(drew > 300, "{drew}");
        assert!(lit > 20, "{lit}");
    }

    #[test]
    fn preloaded_stock_effects_chain_without_reading_a_file() {
        use crate::fx::sim::{FxSystem, Play, SpawnAt};
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let names: Vec<String> = fs
            .names_with_suffix(".efx")
            .into_iter()
            .filter(|n| n.starts_with("fx/"))
            .collect();
        let mut fx = FxSystem::new();
        fx.preload(&fs, names.iter().map(String::as_str));
        let cached = fx.cached_paths();
        let empty = vcod_common::pk3::Pk3Fs::empty();
        let mut now = 1.0;
        for n in &names {
            let at = SpawnAt::Point { pos: Vec3::ZERO };
            fx.play(&empty, &Play::at(n, at), now);
        }
        for _ in 0..80 {
            now += 0.05;
            fx.step(0.05, now, None);
            fx.spawn_chained(&empty, now);
        }
        let read: Vec<_> = fx.cached_paths().difference(&cached).cloned().collect();
        assert!(read.is_empty(), "read in play: {read:?}");
    }

    /// `size` 300, `size2` 1.5 under `nonUniformScale`, no `useLength`.
    #[test]
    fn snow_draws_as_clouds_of_flakes() {
        use crate::fx::sim::{FxSystem, Play, SpawnAt};
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let mut fx = FxSystem::new();
        let mut now = 1.0;
        let path = "fx/misc/snow_light_mp_downtown.efx";
        fx.play(
            &fs,
            &Play::at(path, SpawnAt::Point { pos: Vec3::ZERO }),
            now,
        );
        for _ in 0..20 {
            now += 0.05;
            fx.step(0.05, now, None);
        }
        let eye = Vec3::new(0.0, 0.0, 100.0);
        assert!(fx.build_quads(eye, Vec3::NEG_Y, Vec3::Z, now).is_empty());
        let clouds = fx.clouds(eye, Vec3::NEG_Y, Vec3::Z, now);
        assert_eq!(clouds.list.len(), 12);
        for c in &clouds.list {
            assert!(c.shader.starts_with("cloud_snowflake0"), "{}", c.shader);
            assert!((c.axis[0].length() - 300.0).abs() < 0.01, "{:?}", c.axis);
            assert_eq!(c.matrix, [1.5, 0.0, 0.0, 1.5]);
            assert_eq!(&c.rgba[..3], &[1.0, 1.0, 1.0]);
            assert!(
                c.origin.x.abs() < 1900.0 && c.origin.y.abs() < 1900.0,
                "{}",
                c.origin
            );
        }
        // far to near
        let d: Vec<f32> = clouds.list.iter().map(|c| c.origin.distance(eye)).collect();
        assert!(d.windows(2).all(|w| w[0] >= w[1]), "{d:?}");
    }
}
