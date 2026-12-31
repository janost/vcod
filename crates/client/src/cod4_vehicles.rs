//! The hardpoint vehicles as the cgame draws them (`CG_VehProcessEntity`, cod4-client-view.md 11),
//! the mounted guns, and the tags of any drawn model an effect is bolted to.

use glam::{Mat4, Quat, Vec3};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use vcod_common::model::Model;
use vcod_common::skeleton::{AnimBinding, PoseBuffer, Skeleton};
use vcod_common::turretpose::angles_quat;
use vcod_common::xanim::XAnim;

use crate::fx::sim::{SpawnAt, TagBolt, TagPose};
use crate::fx::tags::Placed;
use crate::play::cod4::VehicleView;

/// The rotor clip's goal weight, blend time and rate (`CG_PreProcess_GetDObj`, iw3mp.exe 0x435288;
/// 0.2 at 0x70b198, 1.5 at 0x70b4e0).
const ROTOR_BLEND_S: f32 = 0.2;
const ROTOR_RATE: f32 = 1.5;

/// The damage stages' smoke and its tag (iw3mp.exe 0x44f72d; the names registered at
/// 0x43f0ae..0x43f0f8): 0 fire, 1 black, 2 white, 3 none.
fn stage_smoke(stage: u32) -> Option<(&'static str, &'static str)> {
    Some(match stage {
        0 => ("fire/fire_smoke_trail_L", "tag_engine_left"),
        1 => ("smoke/smoke_trail_black_heli", "tag_engine_left"),
        2 => ("smoke/smoke_trail_white_heli", "tag_engine_right"),
        _ => return None,
    })
}
/// A smoke puff every 50 ms (`add eax,0x32` at 0x44f7ba).
const SMOKE_MS: i32 = 50;
/// The rotor wash: dust, or spray over water (surface type 20,
/// `0x1400000` at 0x44f6d8), at 0x6cc024 and 0x6cc040.
const DUST: &str = "treadfx/heli_dust_default";
const WATER: &str = "treadfx/heli_water";
const WATER_SURFACE: u32 = 20;
/// The wash's trace: 1200 down (0x70bb50), a 0.5 box, mask 0x831.
const WASH_REACH: f32 = 1200.0;
const WASH_MASK: u32 = 0x831;

type BoneWorlds = Arc<[(Vec3, Quat)]>;

/// A model's bones and, for a helicopter, its rotor clip bound to them.
struct Rig {
    skeleton: Skeleton,
    rotors: Option<AnimBinding>,
    /// The bind pose's bone worlds, which any unposed model's tags read.
    bind: BoneWorlds,
    /// A gun's clips bound to its bones, by clip name.
    clips: HashMap<String, AnimBinding>,
}

/// `XAnimSetGoalWeightKnobAll`'s blend time for a gun's anim, 0.1 s
/// (the float at 0x6b72dc, pushed at iw3mp.exe 0x432dc8).
const GUN_BLEND_MS: i32 = 100;

/// The gun's idle and fire clips, the one it should play and the render time.
pub(crate) struct GunAnims<'a> {
    pub clips: &'a [Arc<XAnim>; 2],
    pub goal: usize,
    pub render_ms: i32,
}

/// `nextDustFx` and `nextSmokeFx`, whole ms on the fx clock.
#[derive(Default)]
struct HeliClock {
    dust: i32,
    smoke: i32,
}

/// The effect's name, where, and the tag it rides.
pub(crate) type VehicleFx = (&'static str, SpawnAt, Option<TagBolt>);

#[derive(Default)]
pub(crate) struct Cod4Vehicles {
    rotors: Option<Arc<XAnim>>,
    rigs: Vec<Rig>,
    /// A model name's index in `rigs`.
    by_name: HashMap<String, usize>,
    /// When each helicopter was first drawn (render ms): its rotor clip's
    /// start.
    born: HashMap<u32, i32>,
    /// On an index in `rigs`.
    placed: HashMap<u32, Placed<usize, BoneWorlds>>,
    /// Helicopters drawn this frame: number, origin, damage stage.
    helis: Vec<(u32, Vec3, u32)>,
    clocks: HashMap<u32, HeliClock>,
    /// 0 for the weapon's idle (anim 1) or 1 for its fire (anim 2), blended over [`GUN_BLEND_MS`]
    /// (`CG_mg42_PreControllers`).
    pub(crate) guns: HashMap<u32, crate::turret::GunClock<usize>>,
    /// Tags an effect rides, posed while their entity draws.
    bolts: HashSet<TagBolt>,
    /// Helicopter frames posed and effects the helicopters started, for
    /// F3 and the gates.
    pub(crate) posed: usize,
    pub(crate) smoke: usize,
    pub(crate) wash: usize,
}

impl Cod4Vehicles {
    /// `rotors` is the helicopter clip (`anim::ENTITY_CLIPS`).
    pub(crate) fn new(rotors: Option<XAnim>) -> Self {
        Cod4Vehicles {
            rotors: rotors.map(Arc::new),
            ..Default::default()
        }
    }

    /// A new frame: last frame's placements go.
    pub(crate) fn begin(&mut self) {
        self.placed.clear();
        self.helis.clear();
    }

    /// Returns the skin matrices of a helicopter, whose rotors turn from its first frame on
    /// `render_ms` and whose controllers take `vehicle`; `None` for a model in its bind pose.
    pub(crate) fn place(
        &mut self,
        number: u32,
        model: &Model,
        transform: Mat4,
        vehicle: Option<&VehicleView>,
        render_ms: i32,
    ) -> Option<Vec<Mat4>> {
        let i = self.rig(model);
        let rig = &self.rigs[i];
        let Some(v) = vehicle else {
            self.placed.insert(
                number,
                Placed {
                    model: i,
                    transform,
                    worlds: rig.bind.clone(),
                },
            );
            return None;
        };
        let born = *self.born.entry(number).or_insert(render_ms);
        let mut pose = PoseBuffer::new(&rig.skeleton);
        if let (Some(c), Some(b)) = (&self.rotors, &rig.rotors) {
            // The tree's weight eases in over the blend; the clip runs at
            // its rate from the entity's first frame.
            let t = (render_ms - born).max(0) as f32 / 1000.0;
            let w = (t / ROTOR_BLEND_S).min(1.0);
            let at = c.frame_pos(t * ROTOR_RATE, true);
            if w >= 1.0 {
                pose.apply(c, b, at);
            } else {
                pose.apply_weighted(c, b, at, w);
            }
        }
        // `CG_VehPoseControllers`: the body pitches and rolls, the turret
        // yaws and the barrel pitches, each as a local tag.
        let turns = [
            ("tag_body", [v.body_pitch, 0.0, v.body_roll]),
            ("tag_turret", [0.0, v.gun_yaw, 0.0]),
            ("tag_barrel", [v.gun_pitch, 0.0, 0.0]),
        ];
        let skins = self.finish(number, i, transform, pose, turns);
        self.helis
            .push((number, transform.w_axis.truncate(), v.stage));
        Some(skins)
    }

    /// `CG_mg42_PreControllers`, then `turret_controller`: `tag_aim` and `tag_aim_animated` turn by
    /// the barrel's pitch and yaw, `tag_flash` by the third angle. The gun's tags are kept for the
    /// effects and the gunner's eye.
    pub(crate) fn place_turret(
        &mut self,
        number: u32,
        model: &Model,
        transform: Mat4,
        gun: [f32; 3],
        anims: Option<GunAnims>,
    ) -> Option<Vec<Mat4>> {
        let i = self.rig(model);
        let rig = &mut self.rigs[i];
        let mut pose = PoseBuffer::new(&rig.skeleton);
        if let Some(a) = anims {
            let now = a.render_ms;
            let c = self
                .guns
                .entry(number)
                .or_insert(crate::turret::GunClock::new(a.goal, now));
            c.set(a.goal, now);
            let c = *c;
            let mut play = |pose: &mut PoseBuffer, n: usize, start: i32, w: f32| {
                let clip = &a.clips[n];
                let b = rig
                    .clips
                    .entry(clip.name.clone())
                    .or_insert_with(|| rig.skeleton.bind(clip));
                let at = clip.frame_pos((now - start).max(0) as f32 / 1000.0, clip.looping);
                pose.apply_weighted(clip, b, at, w);
            };
            for (n, start, w) in c.layers(now, GUN_BLEND_MS) {
                play(&mut pose, n, start, w);
            }
        }
        let turns = [
            ("tag_aim", [gun[0], gun[1], 0.0]),
            ("tag_aim_animated", [gun[0], gun[1], 0.0]),
            ("tag_flash", [gun[2], 0.0, 0.0]),
        ];
        Some(self.finish(number, i, transform, pose, turns))
    }

    /// `model`'s index in `rigs`, built the first time.
    fn rig(&mut self, model: &Model) -> usize {
        if let Some(&i) = self.by_name.get(&model.name) {
            return i;
        }
        let i = self.rigs.len();
        self.rigs.push(rig(model, self.rotors.as_deref()));
        self.by_name.insert(model.name.clone(), i);
        i
    }

    /// Turns the tags of `pose`, each on its own axes, keeps the bones for [`Self::tag`] and
    /// returns the skin matrices.
    fn finish(
        &mut self,
        number: u32,
        i: usize,
        transform: Mat4,
        mut pose: PoseBuffer,
        turns: [(&str, [f32; 3]); 3],
    ) -> Vec<Mat4> {
        let skeleton = &self.rigs[i].skeleton;
        for (name, angles) in turns {
            if let Some(b) = skeleton.bone_index(name) {
                let (p, q) = pose.local(b);
                pose.set_local(b, p, q * angles_quat(angles));
            }
        }
        let worlds = pose.bone_worlds(skeleton);
        let skins = skeleton.skin_matrices(&worlds, 0);
        self.posed += 1;
        self.placed.insert(
            number,
            Placed {
                model: i,
                transform,
                worlds: worlds.into(),
            },
        );
        skins
    }

    /// Forgets a helicopter, a clock or a bolt whose entity no longer draws.
    pub(crate) fn end(&mut self) {
        let placed = &self.placed;
        self.born.retain(|n, _| placed.contains_key(n));
        self.clocks.retain(|n, _| placed.contains_key(n));
        self.guns.retain(|n, _| placed.contains_key(n));
        self.bolts.retain(|b| placed.contains_key(&b.entity));
    }

    /// [`Self::tag`]'s world origin and turn, as weapon tags carry them.
    pub(crate) fn tag_origin_turn(&self, number: u32, tag: &str) -> Option<(Vec3, Quat)> {
        self.tag(number, tag).map(|(_, p)| {
            let q = Quat::from_mat3(&glam::Mat3::from_cols(p.axis[0], p.axis[1], p.axis[2]));
            (p.origin, q)
        })
    }

    pub(crate) fn tag(&self, number: u32, tag: &str) -> Option<(TagBolt, TagPose)> {
        let p = self.placed.get(&number)?;
        p.bolt(number, &self.rigs[p.model].skeleton, tag)
    }

    /// [`Self::tag`], kept posing while its entity draws (`FX_PlayBoltedEffect`).
    pub(crate) fn bolt(&mut self, number: u32, tag: &str) -> Option<(TagBolt, TagPose)> {
        let (b, pose) = self.tag(number, tag)?;
        self.bolts.insert(b);
        Some((b, pose))
    }

    pub(crate) fn tags(&self) -> HashMap<TagBolt, TagPose> {
        self.bolts
            .iter()
            .filter_map(|b| Some((*b, self.placed.get(&b.entity)?.pose(*b)?)))
            .collect()
    }

    /// iw3mp.exe 0x44f568, `now_ms` on the fx clock: the wash where a trace 1200 down meets the
    /// clip map, again 50 to 150 ms later by height (1 s when it meets nothing), and the stage's
    /// smoke every 50 ms.
    pub(crate) fn heli_fx(
        &mut self,
        now_ms: i32,
        clip: Option<&vcod_cod4::collision::ClipMap>,
    ) -> Vec<VehicleFx> {
        let mut out = Vec::new();
        for (n, origin, stage) in self.helis.clone() {
            let clock = self.clocks.entry(n).or_default();
            if clock.dust <= now_ms {
                let mut next = 1000;
                if let Some(clip) = clip {
                    let end = origin - Vec3::Z * WASH_REACH;
                    let half = Vec3::splat(0.5);
                    let tr = clip.trace(origin, end, -half, half, WASH_MASK);
                    if tr.fraction < 1.0 {
                        let ground = origin.lerp(end, tr.fraction);
                        let dist = ground.distance(origin);
                        next = (((dist - 350.0) / 850.0 * 0.1 + 0.05) * 1000.0) as i32;
                        let surf = (tr.surface_flags & 0x1f0_0000) >> 20;
                        let name = if surf == WATER_SURFACE { WATER } else { DUST };
                        out.push((
                            name,
                            SpawnAt::Directed {
                                pos: ground,
                                dir: Vec3::Z,
                            },
                            None,
                        ));
                        self.wash += 1;
                    }
                }
                self.clocks.entry(n).or_default().dust = now_ms + next;
            }
            let clock = self.clocks.entry(n).or_default();
            let Some((name, tag)) = stage_smoke(stage) else {
                continue;
            };
            if clock.smoke > now_ms {
                continue;
            }
            clock.smoke = now_ms + SMOKE_MS;
            if let Some((b, pose)) = self.bolt(n, tag) {
                out.push((
                    name,
                    SpawnAt::Oriented {
                        pos: pose.origin,
                        axis: pose.axis,
                    },
                    Some(b),
                ));
                self.smoke += 1;
            }
        }
        out
    }

    /// The models drawn this frame, by entity.
    #[cfg(test)]
    pub(crate) fn models(&self) -> impl Iterator<Item = (u32, &str)> + '_ {
        let name = |i: usize| self.by_name.iter().find(|(_, n)| **n == i).unwrap().0;
        self.placed
            .iter()
            .map(move |(&n, p)| (n, name(p.model).as_str()))
    }

    /// For the sounds riding the entities.
    pub(crate) fn origins(&self) -> impl Iterator<Item = (u32, Vec3)> + '_ {
        self.placed
            .iter()
            .map(|(&n, p)| (n, p.transform.w_axis.truncate()))
    }
}

fn rig(model: &Model, rotors: Option<&XAnim>) -> Rig {
    let skeleton = Skeleton::build(&[model]);
    let bind = PoseBuffer::new(&skeleton).bone_worlds(&skeleton);
    Rig {
        rotors: rotors.map(|c| skeleton.bind(c)),
        skeleton,
        bind: bind.into(),
        clips: HashMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::play::cod4::{Cod4Session, ET_HELICOPTER, ET_PLANE};
    use crate::play::input::Action;
    use crate::play::rig::{Cod4Opts, Rig, WAR, War};
    use crate::renderer::Frame;
    use std::time::Duration;
    use vcod_common::fguard;

    /// What the live test asks of the server's loop.
    enum Call {
        /// `triggerHardpoint("helicopter_mp")` for our player.
        Heli,
        /// The airstrike on a point.
        Airstrike([f32; 3]),
    }

    /// What the live client saw.
    #[derive(Debug, Default)]
    struct Seen {
        heli_model: Option<String>,
        plane_models: HashSet<String>,
        rotor_turned: bool,
        heli_pixels: usize,
        /// The helicopter's damage stages as drawn, in order.
        stages: Vec<u32>,
        heli_gone: bool,
        smoke: usize,
        wash: usize,
        effects: HashSet<String>,
        /// The loop sounds the client asked the mixer for, and the aliases the mixer held.
        loops: HashSet<String>,
        sounds: HashSet<String>,
        /// The looping voices but the map's ambient the mixer still played 25 s after the strike.
        stuck: Vec<String>,
        /// The most trail quads one frame drew while our launcher's grenade flew.
        gl_trail_quads: usize,
        /// The crash debris's emissions (`fire/fire_smoke_trail_m`).
        emits: usize,
    }

    /// About the body's up between `main_rotor_jnt` and `tag_body`, degrees.
    fn rotor_angle(v: &Cod4Vehicles, n: u32) -> Option<f32> {
        let (_, rotor) = v.tag(n, "main_rotor_jnt")?;
        let (_, body) = v.tag(n, "tag_body")?;
        let a = fguard::clamp(rotor.axis[0].dot(body.axis[0]), -1.0, 1.0).acos();
        Some(a.to_degrees())
    }

    /// `play-1.7-hardpoint.txt`: a probe gametype flies two planes and a helicopter (cod4-gsc.md
    /// 3.2).
    #[test]
    fn retail_hardpoint_capture_draws_and_poses_the_vehicles() {
        use crate::play::cod4::Visual;
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let path =
            vcod_common::manifest_path!("/../cod4/tests/fixtures/net/play-1.7-hardpoint.txt");
        let mut s = Cod4Session::open_capture(&std::fs::read_to_string(path).unwrap()).unwrap();
        let map = s.map_name().unwrap();
        let mut loaded = None;
        let mut v = Cod4Vehicles::default();
        let (mut helis, mut planes) = (HashSet::new(), HashSet::new());
        let (mut rotor, mut turned, mut engines) = (None::<f32>, false, false);
        let mut flash = None;
        let mut ms = 0.0;
        while !s.finished() {
            ms += 1000.0 / 60.0;
            s.step(ms).unwrap();
            s.take_fired();
            let Some(scene) = s.scene() else { continue };
            let models = loaded.get_or_insert_with(|| {
                let m =
                    crate::cod4_fly::load(install.home(), None, &map, &s.entity_assets()).unwrap();
                let clip = m.level.bodies.as_ref().and_then(|b| {
                    use vcod_common::asset_source::AssetSource;
                    b.decoded_anim(vcod_cod4::anim::ENTITY_CLIPS[0])?.ok()
                });
                v = Cod4Vehicles::new(clip);
                m.level.models
            });
            v.begin();
            for d in &scene.entities {
                let Visual::Model(name) = &d.visual else {
                    continue;
                };
                let pose =
                    Mat4::from_rotation_translation(angles_quat(d.angles.to_array()), d.origin);
                match d.etype {
                    ET_PLANE => {
                        planes.insert(name.clone());
                    }
                    ET_HELICOPTER => {
                        helis.insert(name.clone());
                        let m = models.get(name).expect("the zones hold the helicopter");
                        let skins =
                            v.place(d.number, m, pose, d.vehicle.as_ref(), scene.render_time);
                        assert_eq!(skins.map(|k| k.len()), Some(m.bones.len()));
                        engines |= v.tag(d.number, "tag_engine_left").is_some();
                        if let Some((_, f)) = v.tag(d.number, "tag_flash") {
                            let (fwd, up) = (pose.x_axis.truncate(), pose.z_axis.truncate());
                            let off = f.origin - d.origin;
                            flash = Some((off.dot(fwd), off.dot(up), f.axis[0].dot(fwd)));
                        }
                        let a = rotor_angle(&v, d.number);
                        match rotor {
                            None => rotor = a,
                            Some(r0) => turned |= a.is_some_and(|a| (a - r0).abs() > 5.0),
                        }
                    }
                    _ => {}
                }
            }
            v.end();
        }
        assert_eq!(
            helis,
            HashSet::from(["vehicle_cobra_helicopter_fly".to_string()])
        );
        assert!(!planes.is_empty(), "no plane drew");
        assert!(turned, "the rotors stood still");
        assert!(engines);
        // The gun's flash (`CG_FireWeapon`'s helicopter arm): ahead of the
        // body and under it, pointing forward, not up at the rotor.
        let (ahead, up, along) = flash.expect("the helicopter's tag_flash");
        println!("tag_flash {ahead} ahead, {up} up, forward {along}");
        assert!(ahead > 50.0 && up < 0.0 && along > 0.7, "{flash:?}");
    }

    /// The stock helicopter, set to fall apart on its own, then the airstrike.
    /// `VCOD_C4_SHOTS=<dir>` writes the frames. Needs an adapter.
    #[test]
    fn cod4_live_hardpoints_draw_smoke_and_sound() {
        let war = War {
            // `heli_health`: no armour, light smoke at once, heavy at 8 of 10, 5 more each second in
            // heavy smoke (2.5 in light) until past 10 it crashes.
            sets: &[
                ("scr_heli_maxhealth", "10"),
                ("scr_heli_armor", "0"),
                ("scr_heli_health_degrade", "5"),
            ],
            rig: Cod4Opts {
                samples: 1,
                ..WAR.rig
            },
            ..WAR
        };
        let (tx, rx) = std::sync::mpsc::channel::<Call>();
        let client = war.play(
            move |rig| play(rig, tx),
            |sv, _, _| {
                if let Ok(call) = rx.try_recv() {
                    let l = sv.game.level.as_mut().unwrap();
                    match call {
                        Call::Heli => l
                            .start_player_script(
                                0,
                                "maps/mp/gametypes/_hardpoints",
                                "triggerHardpoint",
                                &["helicopter_mp"],
                            )
                            .unwrap(),
                        Call::Airstrike(at) => l.start_airstrike(0, at).unwrap(),
                    }
                }
                true
            },
        );
        let Some(seen) = client else {
            return;
        };
        println!("{seen:#?}");
        assert_eq!(
            seen.heli_model.as_deref(),
            Some("vehicle_cobra_helicopter_fly")
        );
        assert!(seen.rotor_turned, "the rotors stood still");
        assert!(seen.heli_pixels > 400, "{} pixels", seen.heli_pixels);
        // Whether the mixer takes the loop rides its distance (the crash
        // can come before it nears us).
        assert!(
            seen.loops.contains("mp_cobra_helicopter"),
            "{:?}",
            seen.loops
        );
        // `heli_health` sets 3 and, with no armour, 2 in its first pass.
        assert!(seen.stages.ends_with(&[2, 1, 0]), "{:?}", seen.stages);
        assert!(seen.heli_gone, "it never crashed");
        // The trails (cod4-effects.md 16) and the crash debris's emissions
        // (15).
        assert!(
            seen.gl_trail_quads > 0,
            "the launcher's grenade drew no trail"
        );
        assert!(seen.emits > 0, "the crash debris emitted nothing");
        assert!(seen.wash > 0);
        assert!(seen.smoke > 0);
        for fx in [
            // the cgame's stages
            "smoke/smoke_trail_white_heli",
            "smoke/smoke_trail_black_heli",
            "fire/fire_smoke_trail_L",
            // `heli_crash`'s and `heli_explode`'s
            "explosions/aerial_explosion_large",
            "explosions/aerial_explosion",
            "explosions/helicopter_explosion_cobra",
            // the airstrike's bomb
            "explosions/clusterbomb",
        ] {
            assert!(seen.effects.contains(fx), "{fx}: {:?}", seen.effects);
        }
        for alias in [
            "cobra_helicopter_hit",
            "cobra_helicopter_secondary_exp",
            "cobra_helicopter_dying_loop",
            "cobra_helicopter_crash",
            "veh_mig29_dist_loop",
            "veh_mig29_close_loop",
            "veh_mig29_sonic_boom",
            "artillery_impact",
        ] {
            assert!(seen.sounds.contains(alias), "{alias}: {:?}", seen.sounds);
        }
        assert!(seen.effects.iter().any(|e| e.starts_with("treadfx/")));
        assert!(seen.stuck.is_empty(), "loops left on: {:?}", seen.stuck);
        assert!(
            seen.plane_models.contains("vehicle_mig29_desert"),
            "{:?}",
            seen.plane_models
        );
    }

    fn play(rig: &mut Rig, tx: std::sync::mpsc::Sender<Call>) -> Seen {
        let mut seen = Seen::default();
        // When the helicopter first drew, its rotor angle then, and when
        // the airstrike went to the server.
        let (mut heli_at, mut rotor0, mut struck) = (None, None, None);
        // The launcher first: its grenade's `projTrailEffect` on its `tag_fx`; then the helicopter.
        let (mut gl_weapon, mut gl_fired, mut heli_called) = (None::<u32>, None::<f64>, false);
        let trail_quads = |fx: &crate::fx::sim::FxSystem, time: f64| {
            fx.build_quads(Vec3::ZERO, Vec3::Y, Vec3::Z, time)
                .iter()
                .filter(|q| q.shader.contains("smoke_trail"))
                .count()
        };
        rig.play(Duration::from_secs(110), |rig| {
            rig.frame().unwrap();
            let time = rig.time;
            if !heli_called {
                let ps = rig.cod4_mut().session.client().snapshots.last();
                let ps = ps.map(|s| s.ps.clone());
                let u = |n: &str| ps.as_ref().and_then(|p| p.get(n)).unwrap_or(0);
                match (gl_weapon, gl_fired) {
                    (None, _) => {
                        if let Some(k) = (0..4).find(|k| u(&format!("actionSlotType[{k}]")) == 2)
                            && rig.cod4_mut().session.action_slot(k + 1)
                        {
                            gl_weapon = Some(u("weapon"));
                        }
                    }
                    (Some(w), None) => {
                        if u("weapon") != w && u("weaponstate") == 0 {
                            rig.key(Action::Attack, true);
                            gl_fired = Some(time);
                        }
                    }
                    (Some(_), Some(t)) => {
                        if time > t + 0.3 {
                            rig.key(Action::Attack, false);
                        }
                        seen.gl_trail_quads = seen.gl_trail_quads.max(trail_quads(&rig.fx, time));
                    }
                }
                if time > gl_fired.map_or(20.0, |t| t + 4.0) {
                    heli_called = true;
                    tx.send(Call::Heli).unwrap();
                }
            }
            seen.sounds
                .extend(rig.audio.mix().into_iter().map(|(row, _)| row.name));
            let c = rig.sess.cod4_mut().unwrap();
            let snap = c.session.client().snapshots.last().cloned();
            if let (Some(sn), Some(gs)) = (&snap, c.session.gamestate()) {
                let cs = |n: u16| gs.text(n);
                let loops = crate::cod4_audio::loop_sounds(
                    &sn.entities,
                    &cs,
                    &[],
                    &crate::play::cod4::origin_of,
                );
                seen.loops
                    .extend(loops.into_values().filter_map(|(_, a, _)| a));
            }
            let of = |t: u32| {
                snap.iter()
                    .flat_map(|s| s.entities.iter())
                    .filter(move |e| e.etype() == t)
                    .map(|e| e.number())
                    .collect::<Vec<_>>()
            };
            let drawn: HashMap<u32, String> = c
                .vehicles
                .models()
                .map(|(n, m)| (n, m.to_string()))
                .collect();
            for n in of(ET_PLANE) {
                seen.plane_models.extend(drawn.get(&n).cloned());
            }
            if let Some(&n) = of(ET_HELICOPTER).first()
                && let Some(model) = drawn.get(&n)
            {
                seen.heli_model = Some(model.clone());
                let a = rotor_angle(&c.vehicles, n);
                match rotor0 {
                    None => rotor0 = a,
                    Some(r0) => {
                        seen.rotor_turned |= a.is_some_and(|a| (a - r0).abs() > 5.0);
                    }
                }
                let first = *heli_at.get_or_insert(time);
                // An offscreen frame aimed at it, with and without the
                // models this frame drew.
                if seen.heli_pixels == 0 && time > first + 2.0 {
                    let h = c.vehicles.origins().find(|o| o.0 == n).unwrap().1;
                    let eye = h + Vec3::new(-260.0, -260.0, -80.0);
                    let d = h - eye;
                    let yaw = d.y.atan2(d.x);
                    let pitch = d.z.atan2(d.truncate().length());
                    let mut shot = |name| {
                        let aspect = rig.r.aspect();
                        let frame = Frame::new(eye, (yaw, pitch), 80.0, aspect, time);
                        let px = rig.shot(frame, name);
                        rig.r.set_dynamic_models(&[]);
                        px
                    };
                    let (with, without) = (shot("heli_with"), shot("heli_without"));
                    // The middle third, where the helicopter is.
                    seen.heli_pixels = with
                        .chunks(4)
                        .zip(without.chunks(4))
                        .enumerate()
                        .filter(|(i, _)| {
                            let (x, y) = (i % 640, i / 640);
                            (213..427).contains(&x) && (128..256).contains(&y)
                        })
                        .filter(|(_, (p, q))| (0..3).any(|i| p[i].abs_diff(q[i]) > 8))
                        .count();
                }
                let stage = snap
                    .iter()
                    .flat_map(|s| s.entities.iter())
                    .find(|e| e.number() == n)
                    .map(|e| e.0[vcod_cod4::es_word!(ET_HELICOPTER, "un1.helicopterStage")]);
                if let Some(st) = stage
                    && seen.stages.last() != Some(&st)
                {
                    seen.stages.push(st);
                }
            } else if heli_at.is_some() && !seen.heli_gone {
                // It crashed and blew up: the airstrike next, 400 from us.
                seen.heli_gone = true;
                let ps = &snap.as_ref().unwrap().ps;
                let o = |k: usize| ps.get_f32(&format!("origin[{k}]")).unwrap_or(0.0);
                tx.send(Call::Airstrike([o(0) + 400.0, o(1), o(2)]))
                    .unwrap();
                struck = Some(time);
            }
            if struck.is_some_and(|t| time > t + 25.0) {
                seen.stuck = rig
                    .audio
                    .mix()
                    .into_iter()
                    // The map's ambient plays on for good.
                    .filter(|(row, _)| row.looping && !row.name.starts_with("ambient_"))
                    .map(|(row, _)| row.name)
                    .collect();
                return false;
            }
            true
        });
        let emitted = crate::cod4_fx::key("fire/fire_smoke_trail_m");
        seen.emits = rig.fx.chained.iter().filter(|p| **p == emitted).count();
        let c = rig.cod4_mut();
        seen.effects = c.effects_named().unwrap_or_default();
        seen.smoke = c.vehicles.smoke;
        seen.wash = c.vehicles.wash;
        seen
    }
}
