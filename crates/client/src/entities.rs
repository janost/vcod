//! CoD1's snapshot entities to drawables, plus the per-entity legs/torso anim driver.
//! docs/research/clientstate-wire-format.md, docs/research/player-model-anim-system.md.

use crate::camera;
use crate::fx::sim::TagPose;
use crate::renderer::{DynamicModelInstance, ModelHandle, Renderer};
use crate::turret::{self, ET_TURRET, GunAnim, MsvcRand, TurretEye};
use glam::{Mat4, Quat, Vec3};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use vcod_common::animclock::{ChannelClock, Flavour, Seen, Times};
use vcod_common::animtree::PlayerAnims;
use vcod_common::asset_source::AssetSource;
use vcod_common::collision::MASK_PLAYERSOLID;
use vcod_common::model::{self, Model};
use vcod_common::movetrace::MoveWorld;
use vcod_common::net::flags::{EF_CORPSE_FRESH, EF_CROUCH, EF_DEAD, EF_PRONE, EF_TELEPORT_BIT};
use vcod_common::net::msg::{ClientState, CsField, EntityState, EsField, PlayerState, PsField};
use vcod_common::net::protocol::Cod1Wire;
use vcod_common::net::snapshot::Snapshot;
use vcod_common::net::trajectory::{TR_INTERPOLATE, TR_LINEAR_STOP, Trajectory};
use vcod_common::pk3::Pk3Fs;
use vcod_common::playerpose::{
    BG_SWING_SPEED, BodyAngles, BodyInput, BodySeat, BodySlope, Controllers, PoseInputs,
    SeatWeapon, pose_player_engine, seat_inputs,
};
use vcod_common::pmove::MoveRules;
use vcod_common::pmove::movers::SnapshotMovers;
use vcod_common::skeleton::{AnimBinding, PoseBuffer, Skeleton};
use vcod_common::static_light::SceneLight;
use vcod_common::turretpose::quat_angles;
use vcod_common::turretpose::{
    GunnerPlacement, GunnerRule, Mount, angles_quat, place_gunner, tag_weapon_local,
};
use vcod_common::vehiclepose::{self, VehicleFields};
use vcod_common::vis::Frustum;
use vcod_common::weapon::WeaponDef;
use vcod_common::xanim::{self, XAnim};

/// How long a turret's anim state survives unseen.
const STATE_TTL_MS: i32 = 5000;

/// `eFlags` bit that hides an entity's model.
use vcod_common::net::flags::EF_NODRAW;
pub use vcod_common::net::flags::SOLID_BMODEL;
use vcod_common::net::flags::{EF_IN_VEHICLE_V22, ET_VEHICLE_CORPSE_V22, ET_VEHICLE_V22};
pub use vcod_common::net::flags::{
    ET_CORPSE, ET_GENERAL, ET_ITEM, ET_MISSILE, ET_MOVER, ET_PLAYER, ET_SCRIPTMOVER,
};

/// Every seat but a four-wheel's seat 3 (`BG_AllowPlayerWeaponAtVehiclePos` 0x30008210, read off
/// the rider's `surfType` by 0x300058f0).
fn seat_unarmed(eflags: i32, surf_type: i32) -> bool {
    eflags & EF_IN_VEHICLE_V22 != 0 && !(surf_type >> 3 & 7 == 1 && surf_type & 7 == 3)
}

/// The xmodels a body is assembled from, by name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BodyModels<'a> {
    pub body: Cow<'a, str>,
    /// Up to 6, each with the tag it grafts onto.
    pub attachments: Vec<(Cow<'a, str>, Option<Cow<'a, str>>)>,
    /// The held weapon's, on `tag_weapon_right`. [`resolve_visual`] leaves it out.
    weapon: Option<Cow<'a, str>>,
}

impl BodyModels<'_> {
    fn into_owned(self) -> BodyModels<'static> {
        let own = |s: Cow<str>| Cow::Owned(s.into_owned());
        BodyModels {
            body: own(self.body),
            attachments: (self.attachments.into_iter())
                .map(|(model, tag)| (own(model), tag.map(own)))
                .collect(),
            weapon: self.weapon.map(own),
        }
    }

    /// The attachments and the weapon, with their tags.
    fn attached(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        let weapon = self
            .weapon
            .as_deref()
            .map(|w| (w, Some("tag_weapon_right")));
        (self.attachments.iter())
            .map(|(model, tag)| (&**model, tag.as_deref()))
            .chain(weapon)
    }
}

/// What one snapshot entity draws as.
#[derive(Debug, Clone, PartialEq)]
pub enum EntityVisual<'a> {
    Player(BodyModels<'a>),
    /// A single unskinned xmodel.
    Model(Cow<'a, str>),
    /// Dropped weapon: the raw `index`, 1-based into configstring 7.
    Item(usize),
    /// Flying missile: its `weapon`, 1-based into configstring 7. The wire's `index` is 0 on a
    /// retail grenade (docs/research/cod11-combat.md, 11.1).
    Missile(usize),
    /// Inline BSP submodel (`"*N"` configstring).
    Submodel(usize),
    /// A mounted gun: its xmodel, and its `weapon` (1-based into configstring 7).
    Turret {
        model: Cow<'a, str>,
        weapon: usize,
    },
    /// A United Offensive vehicle or its wreck: its xmodel.
    Vehicle(Cow<'a, str>),
    None,
}

/// Strip the `xmodel/` (or backslashed) prefix off a configstring model path.
fn model_name(cs: &str) -> Option<Cow<'_, str>> {
    fn bare(path: &str) -> &str {
        path.strip_prefix("xmodel/").unwrap_or(path)
    }
    let name = if cs.contains('\\') {
        Cow::Owned(bare(&cs.replace('\\', "/")).to_string())
    } else {
        Cow::Borrowed(bare(cs))
    };
    (!name.is_empty()).then_some(name)
}

/// `index` on 1.1, `xmodel` on United Offensive, whose `G_DObjUpdate` writes that field instead
/// (docs/research/coduo-diff.md 22).
fn dobj_model(ent: &EntityState, p: &Cod1Wire) -> i32 {
    if EsField::Xmodel.slot(p).is_some() {
        ent.get(p, EsField::Xmodel)
    } else {
        ent.get(p, EsField::Index)
    }
}

pub fn resolve_visual<'a>(
    ent: &EntityState,
    clients: &BTreeMap<u32, ClientState>,
    configstrings: &'a [String],
    p: &Cod1Wire,
) -> EntityVisual<'a> {
    let cs = |i: usize| configstrings.get(i).map(String::as_str).unwrap_or("");
    let (models, tags) = (p.cs.models(), p.cs.tags());
    let etype = ent.get(p, EsField::EType);
    match etype {
        ET_PLAYER | ET_CORPSE => {
            let cn = ent.get(p, EsField::ClientNum) as u32;
            let Some(client) = clients.get(&cn) else {
                return EntityVisual::None;
            };
            let mi = client.get(p, CsField::Modelindex);
            let Some(body) = (mi > 0)
                .then(|| model_name(cs(models + mi as usize)))
                .flatten()
            else {
                return EntityVisual::None; // spectators have no body
            };
            let mut attachments = Vec::new();
            let slots = CsField::ATTACH_MODEL_INDEX
                .into_iter()
                .zip(CsField::ATTACH_TAG_INDEX);
            for (model_field, tag_field) in slots {
                let am = client.get(p, model_field);
                if am <= 0 {
                    continue;
                }
                let Some(m) = model_name(cs(models + am as usize)) else {
                    continue;
                };
                let at = client.get(p, tag_field);
                let tag = (at > 0)
                    .then(|| cs(tags + at as usize))
                    .filter(|t| !t.is_empty())
                    .map(Cow::Borrowed);
                attachments.push((m, tag));
            }
            EntityVisual::Player(BodyModels {
                body,
                attachments,
                weapon: None,
            })
        }
        ET_MISSILE => {
            let weapon = ent.get(p, EsField::Weapon);
            if weapon <= 0 {
                return EntityVisual::None;
            }
            EntityVisual::Missile(weapon as usize)
        }
        ET_GENERAL | ET_SCRIPTMOVER | ET_MOVER => {
            let mi = if etype != ET_MOVER && ent.get(p, EsField::Solid) != SOLID_BMODEL {
                dobj_model(ent, p)
            } else {
                ent.get(p, EsField::Index)
            };
            if mi <= 0 || (etype == ET_SCRIPTMOVER && ent.get(p, EsField::EFlags) & EF_NODRAW != 0)
            {
                return EntityVisual::None;
            }
            if ent.get(p, EsField::Solid) == SOLID_BMODEL {
                return EntityVisual::Submodel(mi as usize);
            }
            let s = cs(models + mi as usize);
            if let Some(sub) = s.strip_prefix('*').and_then(|n| n.parse::<usize>().ok()) {
                return EntityVisual::Submodel(sub);
            }
            match model_name(s) {
                Some(m) => EntityVisual::Model(m),
                None => EntityVisual::None,
            }
        }
        ET_ITEM => {
            let mi = ent.get(p, EsField::Index);
            // `EF_NODRAW`: a taken item's respawn frame, or a script `hide()`
            // (cgame 0x3001ade9; 1.5 0x3001bf89, UO 0x3001e6b8).
            if mi <= 0 || ent.get(p, EsField::EFlags) & EF_NODRAW != 0 {
                return EntityVisual::None;
            }
            EntityVisual::Item(mi as usize)
        }
        ET_TURRET => {
            let mi = dobj_model(ent, p);
            if mi <= 0 || ent.get(p, EsField::EFlags) & EF_NODRAW != 0 {
                return EntityVisual::None;
            }
            match model_name(cs(models + mi as usize)) {
                Some(model) => EntityVisual::Turret {
                    model,
                    weapon: ent.get(p, EsField::Weapon).max(0) as usize,
                },
                None => EntityVisual::None,
            }
        }
        // A United Offensive vehicle, live or burnt out: its `xmodel`, one
        // DObj callback for both (docs/research/coduo-diff.md, 8, 9, 18).
        ET_VEHICLE_V22 | ET_VEHICLE_CORPSE_V22 if p.et_events > ET_VEHICLE_CORPSE_V22 => {
            let mi = ent.get(p, EsField::Xmodel);
            if mi <= 0 || ent.get(p, EsField::EFlags) & EF_NODRAW != 0 {
                return EntityVisual::None;
            }
            match model_name(cs(models + mi as usize)) {
                Some(m) => EntityVisual::Vehicle(m),
                None => EntityVisual::None,
            }
        }
        _ => EntityVisual::None, // portal, invisible, events
    }
}

/// One assembled, GPU-resident player model set, shared by loadout.
pub struct Assembly {
    pub handles: Vec<ModelHandle>, // parallel to the models given to the skeleton
    pub skeleton: Rc<Skeleton>,
    /// The skeleton's clip bindings, kept from pose to pose.
    pub binds: vcod_common::skeleton::BindCache,
}

/// By xmodel name, shared across assemblies, with the `Model` because `Skeleton::build_grafted`
/// re-reads bone data for every combination. `None` is a failed part, never retried.
type PartCache = HashMap<String, Option<(Rc<Model>, ModelHandle)>>;

/// By a body's models, so entities sharing a loadout share a skeleton. `None` is a body that failed
/// to load.
type AssemblyCache = HashMap<BodyModels<'static>, Option<Rc<Assembly>>>;

fn resolve_assembly(
    assemblies: &mut AssemblyCache,
    models: &BodyModels<'static>,
    fs: &Pk3Fs,
    renderer: &mut Renderer,
    parts: &mut PartCache,
) -> Option<Rc<Assembly>> {
    if let Some(cached) = assemblies.get(models) {
        return cached.clone();
    }
    for name in std::iter::once(&*models.body).chain(models.attached().map(|a| a.0)) {
        if !parts.contains_key(name) {
            load_part(parts, fs, renderer, name);
        }
    }
    let assembly = assemble(models, parts);
    assemblies.insert(models.clone(), assembly.clone());
    assembly
}

/// A failed body fails the assembly; a failed attachment is absent.
/// `handles` stays parallel to the models given to `build_grafted`.
fn assemble(models: &BodyModels, parts: &PartCache) -> Option<Rc<Assembly>> {
    let part = |name: &str| parts.get(name).and_then(Option::as_ref);
    let (body, body_handle) = part(&models.body)?;
    let mut refs: Vec<(&Model, Option<&str>)> = vec![(body, None)];
    let mut handles = vec![*body_handle];
    for (name, tag) in models.attached() {
        if let Some((model, handle)) = part(name) {
            refs.push((model, tag));
            handles.push(*handle);
        }
    }
    Some(Rc::new(Assembly {
        handles,
        skeleton: Rc::new(Skeleton::build_grafted(&refs)),
        binds: Default::default(),
    }))
}

/// `None` on failure, warned once here.
fn load_part(parts: &mut PartCache, fs: &Pk3Fs, renderer: &mut Renderer, name: &str) {
    let outcome = match model::load(fs, name) {
        Ok(m) => match renderer.upload_dynamic_model(fs, &m) {
            Some(handle) => Some((Rc::new(m), handle)),
            None => {
                log::warn!("player part '{name}' uploaded no geometry, drawing without it");
                None
            }
        },
        Err(e) => {
            log::warn!("player part '{name}': {e:#}, drawing without it");
            None
        }
    };
    parts.insert(name.to_string(), outcome);
}

pub struct EntityScene {
    assemblies: AssemblyCache,
    parts: PartCache,
    /// World-entity models by xmodel name. `None` is a failed load, warned once.
    model_cache: HashMap<String, Option<ModelHandle>>,
    /// The configstring 7 indices [`world_model`] has warned of.
    warned_weapons: HashSet<usize>,
    /// `None` until the first frame with entities; `Some(None)` once the load
    /// failed, so it warns once and every player draws in bind pose.
    anims: Option<Option<PlayerAnims>>,
    /// By tree-node name. `None` is a failed load (mods can name anims their pk3s lack).
    clips: HashMap<String, Option<Arc<XAnim>>>,
    states: HashMap<u32, EntityAnim>,
    bodies_seen: BodiesSeen,
    /// The last `cg.snap` the pass drew from: its message number and the clients it listed.
    cg_snap: Option<(u32, Vec<u32>)>,
    /// Turret models by xmodel name. `None` is a failed load, warned once.
    turret_rigs: HashMap<String, Option<TurretRig>>,
    /// Per turret entity: which of its two anims plays, and since when.
    turret_anims: HashMap<u32, TurretAnim>,
    /// The firing view's shake.
    shake: MsvcRand,
    /// The last pass's `render_time`: `cg.frametime` for the pitch swing.
    last_render_ms: Option<i32>,
    /// `bg_swingSpeed`, which the caller keeps in step with the console.
    pub swing_speed: f32,
    /// The view this frame draws, wire degrees, which a ridden UO gun turns with (uo cgame
    /// 0x3001e9f0). The caller sets it before the pass.
    pub view: Option<[f32; 3]>,
    drawn: HashMap<u32, Drawn>,
    /// By xmodel name, loaded on the first tag asked of one. `None` is a failed load.
    model_rigs: HashMap<String, Option<ModelRig>>,
    /// Vehicle models by xmodel name. `None` is a failed load, warned once.
    vehicle_rigs: HashMap<String, Option<VehicleRig>>,
    /// Each vehicle's posed bones this frame, model space.
    vehicle_worlds: HashMap<u32, Vec<(Vec3, Quat)>>,
}

/// One entity's drawn frame and the skeleton its tags come off.
#[derive(Clone)]
struct Drawn {
    pos: Vec3,
    rot: Quat,
    rig: Rig,
}

#[derive(Clone)]
enum Rig {
    /// Posed in [`EntityScene::states`].
    Player,
    /// Posed in [`EntityScene::turret_anims`], skeleton in `turret_rigs`.
    Turret(String),
    /// Unanimated: its bind pose (`EntityScene::model_rigs`).
    Model(String),
    /// Posed in [`EntityScene::vehicle_worlds`], skeleton in `vehicle_rigs`.
    Vehicle(String),
}

struct VehicleRig {
    handle: ModelHandle,
    skeleton: Skeleton,
}

/// Where it draws, its posed bones (model space) and the material clock.
struct VehicleFrame {
    model: String,
    pos: Vec3,
    rot: Quat,
    pose: vehiclepose::VehiclePose,
    worlds: Vec<(Vec3, Quat)>,
    skins: Vec<Mat4>,
}

impl VehicleFrame {
    /// At `pos` turned by `angles` (degrees), its controls lerped from `cur` to `next` by `f`, then
    /// `own` (the client's own seat: the steering wheel's ratio, the own gunner's gun).
    fn posed(
        skel: &Skeleton,
        model: String,
        (pos, angles): (Vec3, Vec3),
        (cur, next, f): (&VehicleFields, &VehicleFields, f32),
        own: impl FnOnce(&mut vehiclepose::VehiclePose),
    ) -> VehicleFrame {
        let mut pose = vehiclepose::lerp(cur, next, f);
        own(&mut pose);
        let mut bones = PoseBuffer::new(skel);
        vehiclepose::apply(&mut bones, skel, &pose);
        VehicleFrame {
            model,
            pos,
            rot: angles_quat(angles.to_array()),
            pose,
            worlds: bones.bone_worlds(skel),
            skins: bones.skin_matrices(skel, 0),
        }
    }
}

/// The steering wheel's roll a degree of steer (cgame 0x30020b8b): four times the steer when
/// `cg.snap`'s player (`snap`) drives vehicle `num` unsighted.
fn steering_ratio(snap: &PlayerState, num: u32, p: &Cod1Wire) -> f32 {
    let driving = snap.get(p, PsField::EFlags) & EF_IN_VEHICLE_V22 != 0
        && snap.get(p, PsField::VehPos) == 1
        && snap.get(p, PsField::ViewlockedEntNum) == num as i32;
    if driving && snap.get_f32(p, PsField::FWeaponPosFrac) == 0.0 {
        vehiclepose::STEERING_RATIO_OWN
    } else {
        vehiclepose::STEERING_RATIO
    }
}

/// `cg.snap`'s player (`snap`) mans vehicle `num`'s second gun, which then follows the view (cgame
/// 0x300207c0).
fn own_gunner(snap: &PlayerState, num: u32, p: &Cod1Wire) -> bool {
    snap.get(p, PsField::EFlags) & EF_IN_VEHICLE_V22 != 0
        && snap.get(p, PsField::VehPos) == 2
        && snap.get(p, PsField::ViewlockedEntNum) == num as i32
}

/// Where a UO rider in seat `surf_type & 7` of `v` draws: the seat tag as the vehicle is posed this
/// frame (cgame 0x30032fe0), its angles in the client info's `+0x3f4` (0x30033a77). `None` where
/// the seat has no tag.
fn rider_frame(
    skel: &Skeleton,
    v: &VehicleFrame,
    surf_type: i32,
    weapon: i32,
) -> Option<(Vec3, Quat, BodySeat)> {
    let seat = vehiclepose::rider_seat(surf_type);
    let (at, r) = vehiclepose::seat_frame(skel, &v.worlds, (v.pos, v.rot), v.pose.kind, seat)?;
    let body = BodySeat::new(quat_angles(r), v.pose.kind, seat, v.pose.steer)
        .drawn()
        .armed(weapon);
    Some((at, r, body))
}

/// A live rider's spine and `tag_origin` controls come off his seat (cgame 0x30004da0 on `eFlags`
/// 0x100000), anyone else's off the swung body angles; `None` for a 1.1 gunner.
fn body_controllers(
    rules: MoveRules,
    rider: Option<&BodySeat>,
    body: &BodyAngles,
    input: &BodyInput,
    slope: &BodySlope,
) -> Option<Controllers> {
    match rider {
        Some(seat) if input.eflags & EF_DEAD == 0 => Some(Controllers::rider(input, seat, slope)),
        _ => Controllers::target(rules, body, input, slope),
    }
}

/// A plain model's skeleton and its bind-pose bone frames, model space.
struct ModelRig {
    skeleton: Skeleton,
    worlds: Vec<(Vec3, Quat)>,
}

/// `name`'s bone index under the case fold the server's tag lookup uses.
fn bone_named(skel: &Skeleton, name: &str) -> Option<usize> {
    skel.bones()
        .iter()
        .position(|b| b.name.eq_ignore_ascii_case(name))
}

struct TurretRig {
    handle: ModelHandle,
    skeleton: Skeleton,
    bindings: HashMap<String, AnimBinding>,
    /// `tag_aim` and `tag_weapon` at the bind, model space.
    aim_tags: Option<(Vec3, Vec3)>,
}

/// One gun this frame: its world frame, the barrel's lerped `angles2`, and what the gunner
/// placement needs off it.
struct GunFrame {
    pos: Vec3,
    rot: Quat,
    barrel: [f32; 3],
    /// UO's ridden gun: its drawn pitch and yaw and the arcs the view is held in.
    uo: Option<([f32; 2], turret::UoArcs)>,
    /// `tag_weapon` turned by the barrel, in model space.
    tag_weapon: Option<(Vec3, Quat)>,
    /// The weapon file's `animHorRotateInc`.
    rotate_inc: f32,
}

struct TurretAnim {
    clock: turret::GunClock<GunAnim>,
    last_seen_ms: i32,
    /// This frame's posed bones, model space.
    worlds: Vec<(Vec3, Quat)>,
}

impl EntityScene {
    /// An effect's debris model by its `xmodel/...` path, through the entity model cache.
    pub fn fx_model(
        &mut self,
        renderer: &mut Renderer,
        fs: &Pk3Fs,
        path: &str,
    ) -> Option<ModelHandle> {
        let name = path.strip_prefix("xmodel/").unwrap_or(path);
        resolve_model(&mut self.model_cache, renderer, fs, name)
    }

    /// The `lerpOrigin` `CG_PlayFxOnTag` hands syscall 0xe5 beside the bolt (cgame 0x3001db80),
    /// which `cullrange` measures from.
    pub fn drawn_origin(&self, num: u32) -> Option<Vec3> {
        self.drawn.get(&num).map(|d| d.pos)
    }

    /// `name` on entity `num` as drawn this frame, in the world: what `PlayEffect`'s bolt reads
    /// (CoDMP.exe 0x49e8d0, docs/research/efx-grammar.md R10). `None` for an entity not drawn with
    /// an xmodel or a model without the tag.
    pub fn tag_pose(&mut self, fs: &dyn AssetSource, num: u32, name: &str) -> Option<TagPose> {
        let d = self.drawn.get(&num)?.clone();
        let (lp, lr) = match &d.rig {
            Rig::Player => {
                let st = self.states.get_mut(&num)?;
                let _bodies = crate::frame_prof::span(crate::frame_prof::Stage::Bodies);
                st.settle(&self.anims, &mut self.clips, fs);
                let skel = &st.assembly.skeleton;
                st.pose.bone_world(skel, bone_named(skel, name)?)
            }
            Rig::Turret(model) => {
                let rig = self.turret_rigs.get(model)?.as_ref()?;
                let bi = bone_named(&rig.skeleton, name)?;
                *self.turret_anims.get(&num)?.worlds.get(bi)?
            }
            Rig::Vehicle(model) => {
                let rig = self.vehicle_rigs.get(model)?.as_ref()?;
                let bi = bone_named(&rig.skeleton, name)?;
                *self.vehicle_worlds.get(&num)?.get(bi)?
            }
            Rig::Model(model) => {
                let parts = &self.parts;
                let rig = self
                    .model_rigs
                    .entry(model.clone())
                    .or_insert_with(|| {
                        // The level prewarm's copy, else read now.
                        let m = match parts.get(model.as_str()) {
                            Some(Some((m, _))) => Ok(m.clone()),
                            _ => model::load(fs, model).map(Rc::new),
                        };
                        match m {
                            Ok(m) => {
                                let skeleton = Skeleton::build(&[&*m]);
                                let worlds = PoseBuffer::new(&skeleton).bone_worlds(&skeleton);
                                Some(ModelRig { skeleton, worlds })
                            }
                            Err(e) => {
                                log::warn!("tag on entity model '{model}': {e:#}");
                                None
                            }
                        }
                    })
                    .as_ref()?;
                rig.worlds[bone_named(&rig.skeleton, name)?]
            }
        };
        let rot = d.rot * lr;
        Some(TagPose {
            origin: d.pos + d.rot * lp,
            axis: [rot * Vec3::X, rot * Vec3::Y, rot * Vec3::Z],
        })
    }

    /// Poses the bodies of `out` that `frustum` meets and those `needed` names, which the frame's
    /// events and effects read, and puts their tags and models into it. The others stay held for
    /// [`Self::tag_pose`]. Without a `frustum` it poses all.
    pub fn finish_bodies(
        &mut self,
        fs: &dyn AssetSource,
        p: &Cod1Wire,
        (snap, skip_num): (&Snapshot, i32),
        frustum: Option<&Frustum>,
        needed: &HashSet<u32>,
        out: &mut BuiltScene,
    ) {
        let _bodies = crate::frame_prof::span(crate::frame_prof::Stage::Bodies);
        let (anims, clips) = (&self.anims, &mut self.clips);
        let mut others = std::mem::take(&mut out.instances).into_iter();
        let mut placed = 0;
        for body in std::mem::take(&mut out.bodies) {
            let before = body.after - std::mem::replace(&mut placed, body.after);
            out.instances.extend(others.by_ref().take(before));
            let at = body.transform.w_axis.truncate();
            let shows = |f: &Frustum| f.intersects_aabb(at + BODY_BOX.0, at + BODY_BOX.1);
            if body.always || needed.contains(&body.num) || frustum.is_none_or(shows) {
                let st = self.states.get_mut(&body.num).expect("drawn this frame");
                st.settle(anims, clips, fs);
                draw_body(st, &body, out);
            }
        }
        out.instances.extend(others);
        // One not drawn any more gives the shot point of the frame he last was.
        for num in needed {
            if let Some(st) = self.states.get_mut(num).filter(|st| st.stand.is_some()) {
                st.settle(anims, clips, fs);
            }
        }
        stale_shot_points(&self.states, needed, StaleShots { snap, p, skip_num }, out);
    }

    /// At the map load, not in the frame that first draws a model (cod11-client-soak.md): the
    /// player animtree and every xmodel the level's configstrings and `weapons` register. Returns
    /// the models uploaded.
    pub fn prewarm(
        &mut self,
        renderer: &mut Renderer,
        fs: &Pk3Fs,
        configstrings: &[String],
        weapons: &[Option<WeaponDef>],
        p: &Cod1Wire,
    ) -> usize {
        use vcod_common::net::protocol::CsRange;
        if self.anims.is_none() {
            self.anims = Some(load_anims(fs));
        }
        let (first, last) = p.cs.bounds(CsRange::Model);
        let mut names: Vec<String> = configstrings
            .iter()
            .take(last + 1)
            .skip(first)
            .filter_map(|s| model_name(s).map(Cow::into_owned))
            .collect();
        names.extend(
            weapons
                .iter()
                .flatten()
                .flat_map(|d| [d.world_model.clone(), d.pickup_model.clone()])
                .flatten(),
        );
        names.extend(
            (0..p.max_weapons + 8).filter_map(|i| static_item_model(p, i).map(str::to_string)),
        );
        let mut seen = HashSet::new();
        names.retain(|n| {
            !n.starts_with('*') && !self.parts.contains_key(n) && seen.insert(n.clone())
        });
        let mut loaded: Vec<(String, Model)> = Vec::new();
        for name in names {
            match model::load(fs, &name) {
                Ok(m) => loaded.push((name, m)),
                Err(e) => {
                    log::warn!("xmodel '{name}': {e:#}, drawing nothing for it");
                    self.model_cache.insert(name.clone(), None);
                    self.parts.insert(name, None);
                }
            }
        }
        let refs: Vec<&Model> = loaded.iter().map(|(_, m)| m).collect();
        let handles = renderer.upload_dynamic_models(fs, &refs);
        let mut n = 0;
        for ((name, m), handle) in loaded.into_iter().zip(handles) {
            self.model_cache.entry(name.clone()).or_insert(handle);
            if let Some(h) = handle {
                self.parts.insert(name, Some((Rc::new(m), h)));
                n += 1;
            }
        }
        n
    }

    pub fn new() -> EntityScene {
        EntityScene {
            assemblies: HashMap::new(),
            parts: HashMap::new(),
            model_cache: HashMap::new(),
            warned_weapons: HashSet::new(),
            anims: None,
            clips: HashMap::new(),
            states: HashMap::new(),
            bodies_seen: BodiesSeen::default(),
            cg_snap: None,
            turret_rigs: HashMap::new(),
            turret_anims: HashMap::new(),
            shake: MsvcRand::default(),
            last_render_ms: None,
            swing_speed: BG_SWING_SPEED,
            view: None,
            drawn: HashMap::new(),
            model_rigs: HashMap::new(),
            vehicle_rigs: HashMap::new(),
            vehicle_worlds: HashMap::new(),
        }
    }
}

impl Default for EntityScene {
    fn default() -> Self {
        Self::new()
    }
}

/// One player's or corpse's playback state, kept for the cgame's life as retail's `clientInfo` lerp
/// frames are, a player's until his client leaves the snapshot ([`drop_departed`]).
struct EntityAnim {
    /// The models of the last frame this entity resolved, which `assembly` is built from.
    models: BodyModels<'static>,
    assembly: Rc<Assembly>,
    /// Shaped for `assembly`'s skeleton.
    pose: PoseBuffer,
    tree: BodyTree,
    /// `ci+0x8`: a corpse's is the client it was.
    client: i32,
    /// The render time `tree` was last stepped to.
    stepped_ms: i32,
    /// The record's legs and torso swings (combat doc 16.3, 16.4).
    body: BodyAngles,
    /// 1.5's and UO's controls as eased so far (cgame uo 0x30005730).
    controls: Option<Controllers>,
    /// 1.5's and UO's stance window (`ci+0x4a4` 1.5b, `ci+0x4c0` UO).
    stance_window_ms: i32,
    /// The last frame's inputs while `pose` is not yet taken from them.
    held: Option<HeldPose>,
    /// Where a round of this player's starts on frames his body is not drawn
    /// ([`stale_shot_points`]).
    shot: Option<ShotPoint>,
    /// Where he last drew, while `shot` is not yet taken from it.
    stand: Option<Stand>,
}

/// A drawn player's frame and his stance point.
#[derive(Clone, Copy)]
struct Stand {
    transform: Mat4,
    stance: Vec3,
}

/// What plays on a body's anim tree, which a reset ends whole (cod11-movers.md 15.8.4).
#[derive(Clone, Default)]
struct BodyTree {
    /// The cgame's two lerp frames (`ci+0x37c`, `ci+0x3ac`; cod11-movers.md 15.8).
    legs: ChannelClock,
    torso: ChannelClock,
    seat: SeatLeaves,
    turret: TurretLeaves,
}

impl BodyTree {
    /// Holds the clips from where they were stepped last, `stepped_ms`, until `until_ms`.
    fn pause(&mut self, until_ms: i32, stepped_ms: i32) {
        let ms = until_ms.wrapping_sub(stepped_ms).max(0);
        self.legs.pause(ms);
        self.torso.pause(ms);
    }
}

/// A drawn body's round start: its `tag_flash` in the body's frame, or none (the stance point), and
/// the world point that frame gave.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ShotPoint {
    tag: Option<Vec3>,
    world: Vec3,
}

/// One frame's pose inputs, owned: a body is posed when it shows ([`EntityScene::finish_bodies`])
/// or for a tag ([`EntityScene::tag_pose`]).
struct HeldPose {
    assembly: Rc<Assembly>,
    legs: i32,
    torso: i32,
    legs_layers: Vec<vcod_common::animclock::Layer>,
    torso_layers: Vec<vcod_common::animclock::Layer>,
    nodes: vcod_common::animclock::NodeWeights,
    group_pitch: f32,
    turret_leaves: Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
    turret_left: Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
    seat_leaves: Vec<(usize, Vec<(usize, f32)>)>,
    controllers: Option<Controllers>,
}

impl HeldPose {
    /// The server's pose drawn off the engine's records, as the clients' one sampler sums each
    /// clip's keys lerped unnormalized (cod11-movers.md 15.8.3).
    fn pose(
        self,
        anims: &PlayerAnims,
        clips: &mut HashMap<String, Option<Arc<XAnim>>>,
        fs: &dyn AssetSource,
    ) -> PoseBuffer {
        let inputs = PoseInputs {
            anims,
            legs: self.legs,
            torso: self.torso,
            legs_layers: self.legs_layers,
            torso_layers: self.torso_layers,
            nodes: self.nodes,
            group_pitch: self.group_pitch,
            turret_leaves: self
                .turret_leaves
                .as_ref()
                .map(|(n, rows)| (*n, rows.as_slice())),
            turret_left: self
                .turret_left
                .as_ref()
                .map(|(n, rows)| (*n, rows.as_slice())),
            seat_leaves: self.seat_leaves,
            controllers: self.controllers,
            leaf_times: Vec::new(),
            node_time: false,
            arith: vcod_common::patch::Arith::for_client(),
            binds: Some(&self.assembly.binds),
        };
        let skel = &self.assembly.skeleton;
        pose_player_engine(skel, &inputs, |n| load_clip(clips, fs, n))
    }
}

/// The cgame's two channel updates (0x30004e40, 0x30003be0; 1.5 0x30003870 and UO 0x30003a90 under
/// the stance window, coduo-vehicles.md 13).
fn update_channels(
    (legs, torso, window): (&mut ChannelClock, &mut ChannelClock, &mut i32),
    anims: &PlayerAnims,
    rules: MoveRules,
    (legs_wire, torso_wire): (i32, i32),
    seen: &Seen,
    at: Times,
) {
    let flavour = match rules {
        MoveRules::V1_1 => Flavour::V1_1,
        _ => Flavour::Cgame15,
    };
    let wires = (legs_wire, torso_wire);
    vcod_common::animclock::update_body((legs, torso), anims, wires, seen, at, flavour, window);
}

/// What a body's channel updates read off its entity; the rate is measured from the snapped origin.
fn seen(ent: &EntityState, p: &Cod1Wire) -> Seen {
    Seen {
        client_num: ent.get(p, EsField::ClientNum),
        tr_base: Vec3::new(
            ent.get_f32(p, EsField::PosTrBase0),
            ent.get_f32(p, EsField::PosTrBase1),
            ent.get_f32(p, EsField::PosTrBase2),
        ),
        eflags: ent.get(p, EsField::EFlags),
    }
}

/// Legs, torso, the stance window.
type BodyClocks = (ChannelClock, ChannelClock, i32);

/// The legs clip's time after this frame's step, which the gunner's placement reads first
/// (0x300282b4 runs before 0x300282c5): stepped on a copy of `clocks`.
fn gunner_legs_seconds(
    clocks: BodyClocks,
    anims: &PlayerAnims,
    rules: MoveRules,
    ent: &EntityState,
    p: &Cod1Wire,
    at: Times,
) -> f32 {
    let (mut legs, mut torso, mut window) = clocks;
    let wires = (
        ent.get(p, EsField::LegsAnim),
        ent.get(p, EsField::TorsoAnim),
    );
    let clocks = (&mut legs, &mut torso, &mut window);
    update_channels(clocks, anims, rules, wires, &seen(ent, p), at);
    legs.seconds_of(wires.0, at.clock_ms)
}

/// A rider's seat node and leaves this frame, and those of every node a legs change left, newest
/// first.
#[derive(Clone, Default)]
struct SeatLeaves {
    goal: Option<(usize, Vec<(usize, f32)>)>,
    left: Vec<(usize, Vec<(usize, f32)>)>,
}

impl SeatLeaves {
    /// This frame's seat goal, then each left node's leaves at the goals last set under it: the
    /// cgame's seat blend clears only the current node's children (coduo-vehicles.md 13.7.1).
    fn next(
        &mut self,
        goal: Option<(usize, Vec<(usize, f32)>)>,
    ) -> Vec<(usize, Vec<(usize, f32)>)> {
        let node = goal.as_ref().map(|g| g.0);
        if self.goal.as_ref().map(|g| g.0) != node
            && let Some(old) = self.goal.take()
        {
            self.left.retain(|l| l.0 != old.0);
            self.left.insert(0, old);
        }
        self.left.retain(|l| Some(l.0) != node);
        self.goal = goal.clone();
        goal.into_iter().chain(self.left.iter().cloned()).collect()
    }
}

/// A gunner's turret group and the one the last node change left, which fades out on the rows it
/// carried (cgame 0x300282bf; turrets doc 13.9.5.2). His own keeps its rows while his gun is out of
/// the snapshot; the release's teleport resets both.
#[derive(Clone, Default)]
struct TurretLeaves {
    goal: Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
    left: Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
}

impl TurretLeaves {
    fn next(&mut self, placed: Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>) {
        match &placed {
            Some((node, _)) => {
                if self.goal.as_ref().is_some_and(|(n, _)| n != node) {
                    self.left = self.goal.take();
                }
                if self.left.as_ref().is_some_and(|(n, _)| n == node) {
                    self.left = None;
                }
            }
            None => {
                if self.goal.is_some() {
                    self.left = self.goal.take();
                }
            }
        }
        self.goal = placed;
    }
}

impl EntityAnim {
    /// Client `client`'s body along `view`, with nothing playing yet.
    fn new(
        models: BodyModels<'static>,
        assembly: Rc<Assembly>,
        client: i32,
        view: Vec3,
    ) -> EntityAnim {
        let mut st = EntityAnim {
            models,
            pose: PoseBuffer::drawn(&assembly.skeleton),
            assembly,
            tree: BodyTree::default(),
            client,
            stepped_ms: 0,
            body: BodyAngles::default(),
            controls: None,
            stance_window_ms: 0,
            held: None,
            shot: None,
            stand: None,
        };
        st.reset(view);
        st
    }

    /// `CG_ResetPlayerEntity` (1.1 cgame 0x300285c0; cod11-movers.md 15.8.4).
    fn reset(&mut self, view: Vec3) {
        self.tree = BodyTree::default();
        self.body.face(view.to_array());
    }

    fn clocks(&self) -> BodyClocks {
        (self.tree.legs, self.tree.torso, self.stance_window_ms)
    }

    /// The held weapon's `tag_flash`. A gunner, whose weapon is not drawn, has none.
    fn flash_bone(&self) -> Option<usize> {
        self.models.weapon.as_ref()?;
        self.assembly.skeleton.bone_index("tag_flash")
    }

    /// Takes the pose from the held inputs, and the shot point it gives where he stands.
    fn settle(
        &mut self,
        anims: &Option<Option<PlayerAnims>>,
        clips: &mut HashMap<String, Option<Arc<XAnim>>>,
        fs: &dyn AssetSource,
    ) {
        if let Some(held) = self.held.take()
            && let Some(Some(anims)) = anims
        {
            self.pose = held.pose(anims, clips, fs);
        }
        let Some(Stand { transform, stance }) = self.stand.take() else {
            return;
        };
        let tag =
            (self.flash_bone()).map(|bone| self.pose.bone_world(&self.assembly.skeleton, bone).0);
        self.shot = Some(ShotPoint {
            tag,
            world: tag.map_or(stance, |tag| transform.transform_point3(tag)),
        });
    }
}

/// The players and corpses of the last snapshot the pass drew towards, which `CG_SetNextSnap`
/// compares the next one's with.
#[derive(Default)]
struct BodiesSeen {
    message_num: Option<u32>,
    /// The client whose view it was.
    view: i32,
    /// Each body's `eFlags` teleport bit by its entity number.
    bits: HashMap<u32, i32>,
}

/// `CG_ResetEntity` (1.1 cgame 0x3002f840) on the bodies of a new `b` that were not in the last
/// one, whose teleport bit flipped or whom the view went onto or left (0x3002fc80), ahead of all
/// that reads their clips. The times are the last pass's and this one's, `view` a body's angles.
fn reset_bodies(
    states: &mut HashMap<u32, EntityAnim>,
    seen: &mut BodiesSeen,
    b: SnapView,
    p: &Cod1Wire,
    (last_ms, now_ms): (i32, i32),
    view: impl Fn(u32, &EntityState) -> Vec3,
) {
    if seen.message_num == Some(b.snap.message_num) {
        return;
    }
    let bodies = || {
        b.entities()
            .filter(|(_, e)| matches!(e.get(p, EsField::EType), ET_PLAYER | ET_CORPSE))
    };
    let was = std::mem::replace(
        seen,
        BodiesSeen {
            message_num: Some(b.snap.message_num),
            view: b.snap.ps.get(p, PsField::ClientNum),
            bits: bodies()
                .map(|(n, e)| (n, e.get(p, EsField::EFlags) & EF_TELEPORT_BIT))
                .collect(),
        },
    );
    for (num, ent) in bodies() {
        let viewed = was.view != seen.view && [was.view, seen.view].contains(&(num as i32));
        if !viewed && was.bits.get(&num) == seen.bits.get(&num) {
            continue;
        }
        let eflags = ent.get(p, EsField::EFlags);
        if ent.get(p, EsField::EType) == ET_CORPSE {
            let client = ent.get(p, EsField::ClientNum);
            reset_corpse(
                states,
                (num, client, eflags & EF_CORPSE_FRESH != 0),
                p,
                (last_ms, now_ms),
            );
        } else if eflags & EF_DEAD == 0
            && let Some(st) = states.get_mut(&num)
        {
            st.reset(view(num, ent));
        }
    }
}

/// `CG_ResetEntity`'s corpse arm: the dead client's record as it is now, and for a fresh body his
/// tree. 1.5 and UO keep a stale one's (0x30031097, 0x3003c927), which held still out of the
/// snapshot (0x3001cf80), if it is of the same client.
fn reset_corpse(
    states: &mut HashMap<u32, EntityAnim>,
    (num, client, fresh): (u32, i32, bool),
    p: &Cod1Wire,
    (last_ms, now_ms): (i32, i32),
) {
    // A number's first corpse has no DObj to step yet (cod11-movers.md 15.8.5).
    let held_to = match states.contains_key(&num) {
        true => last_ms,
        false => now_ms,
    };
    if !fresh
        && !p.is_v1()
        && let Some(st) = states.get_mut(&num).filter(|st| st.client == client)
    {
        st.tree.pause(held_to, st.stepped_ms);
        return;
    }
    let corpse = states.get(&(client as u32)).map(|st| {
        let mut tree = BodyTree::default();
        if fresh {
            tree = st.tree.clone();
            tree.pause(held_to, st.stepped_ms);
        }
        EntityAnim {
            tree,
            stance_window_ms: st.stance_window_ms,
            ..EntityAnim::new(st.models.clone(), st.assembly.clone(), client, Vec3::ZERO)
        }
    });
    match corpse {
        Some(st) => drop(states.insert(num, st)),
        None => drop(states.remove(&num)),
    }
}

/// Without the `xmodel/` prefix the table spells (`weapon_table::static_items`).
fn static_item_model(
    p: &vcod_common::net::protocol::Cod1Wire,
    index: usize,
) -> Option<&'static str> {
    let (_, model) = vcod_common::weapon_table::static_item(p, index)?;
    Some(model.strip_prefix("xmodel/").unwrap_or(model))
}

/// Loads+uploads an xmodel by name (no `xmodel/` prefix), caching failures as `None`.
pub(crate) fn resolve_model(
    cache: &mut HashMap<String, Option<ModelHandle>>,
    renderer: &mut Renderer,
    fs: &Pk3Fs,
    name: &str,
) -> Option<ModelHandle> {
    if let Some(h) = cache.get(name) {
        return *h;
    }
    let handle = match model::load(fs, name) {
        Ok(m) => renderer.upload_dynamic_model(fs, &m),
        Err(e) => {
            log::warn!("live entity model '{name}': {e:#}, drawing nothing for it");
            None
        }
    };
    cache.insert(name.to_string(), handle);
    handle
}

/// The uncached ones load first and upload as one batch ([`Renderer::upload_dynamic_models`]).
pub(crate) fn resolve_models(
    cache: &mut HashMap<String, Option<ModelHandle>>,
    renderer: &mut Renderer,
    fs: &Pk3Fs,
    names: &[String],
) {
    let mut loaded: Vec<(&str, Model)> = Vec::new();
    for name in names {
        if cache.contains_key(name) || loaded.iter().any(|(n, _)| n == name) {
            continue;
        }
        match model::load(fs, name) {
            Ok(m) => loaded.push((name, m)),
            Err(e) => {
                log::warn!("live entity model '{name}': {e:#}, drawing nothing for it");
                cache.insert(name.to_string(), None);
            }
        }
    }
    let refs: Vec<&Model> = loaded.iter().map(|(_, m)| m).collect();
    let handles = renderer.upload_dynamic_models(fs, &refs);
    for ((name, _), h) in loaded.iter().zip(handles) {
        cache.insert(name.to_string(), h);
    }
}

/// `name` as the level prewarm uploaded it, else loaded and uploaded now.
fn loaded(
    parts: &PartCache,
    renderer: &mut Renderer,
    fs: &Pk3Fs,
    name: &str,
) -> anyhow::Result<(Rc<Model>, Option<ModelHandle>)> {
    if let Some(Some((m, h))) = parts.get(name) {
        return Ok((m.clone(), Some(*h)));
    }
    let m = model::load(fs, name)?;
    let h = renderer.upload_dynamic_model(fs, &m);
    Ok((Rc::new(m), h))
}

/// A gun's `tag_aim` and `tag_weapon` bind positions in model space.
fn aim_tags(skeleton: &Skeleton) -> Option<(Vec3, Vec3)> {
    let bind = PoseBuffer::new(skeleton);
    let tag = |n: &str| Some(bind.bone_world(skeleton, skeleton.bone_index(n)?).0);
    tag("tag_aim").zip(tag("tag_weapon"))
}

/// Loads and uploads a turret's xmodel with its skeleton, caching failures as `None`.
fn resolve_turret_rig<'a>(
    cache: &'a mut HashMap<String, Option<TurretRig>>,
    parts: &PartCache,
    renderer: &mut Renderer,
    fs: &Pk3Fs,
    name: &str,
) -> Option<&'a mut TurretRig> {
    if !cache.contains_key(name) {
        let rig = match loaded(parts, renderer, fs, name) {
            Ok((m, handle)) => handle.map(|handle| {
                let skeleton = Skeleton::build(&[&*m]);
                let aim_tags = aim_tags(&skeleton);
                TurretRig {
                    handle,
                    skeleton,
                    bindings: HashMap::new(),
                    aim_tags,
                }
            }),
            Err(e) => {
                log::warn!("turret model '{name}': {e:#}, drawing nothing for it");
                None
            }
        };
        cache.insert(name.to_string(), rig);
    }
    cache.get_mut(name).unwrap().as_mut()
}

/// Caches a failure as `None`.
fn resolve_vehicle_rig<'a>(
    cache: &'a mut HashMap<String, Option<VehicleRig>>,
    parts: &PartCache,
    renderer: &mut Renderer,
    fs: &Pk3Fs,
    name: &str,
) -> Option<&'a VehicleRig> {
    if !cache.contains_key(name) {
        let rig = match loaded(parts, renderer, fs, name) {
            Ok((m, handle)) => handle.map(|handle| VehicleRig {
                handle,
                skeleton: Skeleton::build(&[&*m]),
            }),
            Err(e) => {
                log::warn!("vehicle model '{name}': {e:#}, drawing nothing for it");
                None
            }
        };
        cache.insert(name.to_string(), rig);
    }
    cache.get(name).unwrap().as_ref()
}

fn load_anims(fs: &Pk3Fs) -> Option<PlayerAnims> {
    PlayerAnims::load(fs)
        .inspect_err(|e| log::warn!("player animtree: {e:#}, players will draw in bind pose"))
        .ok()
}

/// The world xmodel of configstring 7's weapon `index`, held or lying; 0 is none.
fn world_model<'a>(
    weapons: &'a [Option<WeaponDef>],
    warned_weapons: &mut HashSet<usize>,
    index: usize,
) -> Option<&'a str> {
    let missing = match weapons.get(index) {
        Some(None) => return None,
        Some(Some(def)) => match &def.world_model {
            Some(model) => return Some(model),
            None => "has no worldModel".to_string(),
        },
        None => format!(
            "is past configstring 7's {} names",
            weapons.len().saturating_sub(1)
        ),
    };
    if warned_weapons.insert(index) {
        log::warn!("weapon {index} {missing}, drawing nothing for it");
    }
    None
}

/// What item `index` lies on the ground as (UO's `BG_FillItems`, cgame 0x300103e0): the ammo and
/// health rows past the weapons (1.1 65-69, UO 129-133) carry a model of their own.
fn item_model<'a>(
    p: &Cod1Wire,
    weapons: &'a [Option<WeaponDef>],
    warned_weapons: &mut HashSet<usize>,
    index: usize,
) -> Option<&'a str> {
    static_item_model(p, index)
        .or_else(|| weapons.get(index)?.as_ref()?.pickup_model.as_deref())
        .or_else(|| world_model(weapons, warned_weapons, index))
}

/// A player anim clip, cached by name.
fn load_clip(
    cache: &mut HashMap<String, Option<Arc<XAnim>>>,
    fs: &dyn AssetSource,
    name: &str,
) -> Option<Arc<XAnim>> {
    xanim::load_cached(cache, fs, name, "player anim")
}

/// A player or corpse to draw, for [`EntityScene::finish_bodies`].
struct Body {
    num: u32,
    /// The instances that draw before it.
    after: usize,
    transform: Mat4,
    light_origin: Vec3,
    /// A player, who has a head and a shot point.
    live: bool,
    /// A corpse, whose death clip can carry it away from its origin, and a gunner, whom the
    /// placement moves, are posed out of view too.
    always: bool,
}

/// A live body's box, seen from its origin: over a prone one with its weapon, a lean, a pain anim.
const BODY_BOX: (Vec3, Vec3) = (
    Vec3::new(-112.0, -112.0, -76.0),
    Vec3::new(112.0, 112.0, 148.0),
);

/// [`build_instances`]'s result. A player's and a corpse's tags and instances join it in
/// [`EntityScene::finish_bodies`].
#[derive(Default)]
pub struct BuiltScene {
    pub instances: Vec<DynamicModelInstance>,
    bodies: Vec<Body>,
    /// Per player entity and gun: the weapon's `tag_flash` in the world, with the whole axis a flash
    /// spawns on (CoDMP.exe 0x49e8d0).
    pub muzzles: HashMap<u32, TagPose>,
    /// Per drawn player body with no `tag_flash`: where `CG_CalcMuzzlePoint` starts its tracers
    /// instead. It plays no flash there.
    pub shot_fallbacks: HashMap<u32, Vec3>,
    /// Per player entity: the held weapon's `tag_brass` and its forward, world space.
    pub brass: HashMap<u32, (Vec3, Vec3)>,
    /// Interpolated world position of every drawn entity, for entity-attached sound voices.
    pub entity_pos: HashMap<u32, Vec3>,
    /// Per entry of `entity_pos`: the centity's `lerpAngles` (+0x204). A player's are its view's,
    /// pitch included, not the yaw it draws with.
    pub entity_angles: HashMap<u32, Vec3>,
    /// Per drawn `ET_PLAYER`: its `bip01 head` bone in the world, where the head icon hangs.
    pub heads: HashMap<u32, Vec3>,
    /// The gun `b.ps` rides, when it was drawn: the first-person eye.
    pub turret_eye: Option<TurretEye>,
    /// Inline models drawn this frame with their pose, the identity for one where the map put it.
    pub submodels: Vec<(usize, Mat4)>,
    /// The cgame's scene lights in entity order: `constantLight` and a missile's
    /// `projectileDLight`.
    pub scene_lights: Vec<SceneLight>,
    /// Where each drawn live `ET_PLAYER` stands, for `CG_PlayerShadow`; a corpse never casts one.
    pub shadow_casters: Vec<Vec3>,
    /// Per drawn UO vehicle: the centity's `lerpAngles` (+0x214), which a seat's prediction and
    /// turn read.
    pub vehicle_angles: HashMap<u32, [f32; 3]>,
    /// Per drawn UO vehicle: its wheels, for the tread and wheel dust.
    pub vehicle_wheels: Vec<crate::fx::vehicle_trails::Wheels>,
}

/// `CG_AddCEntity` (0x3001af20): intensity the top byte times 4, red, green, blue the low bytes /
/// 255.
pub fn constant_light(cl: u32, origin: Vec3) -> Option<SceneLight> {
    (cl != 0).then(|| SceneLight {
        origin,
        color: Vec3::new(
            (cl & 0xff) as f32,
            (cl >> 8 & 0xff) as f32,
            (cl >> 16 & 0xff) as f32,
        ) / 255.0,
        intensity: ((cl >> 24) * 4) as f32,
    })
}

/// `CG_CalcMuzzlePoint`'s stance point for a player body without a `tag_flash`.
fn stance_point(ent: &EntityState, p: &Cod1Wire) -> Vec3 {
    let tr_base = Vec3::new(
        ent.get_f32(p, EsField::PosTrBase0),
        ent.get_f32(p, EsField::PosTrBase1),
        ent.get_f32(p, EsField::PosTrBase2),
    );
    crate::fx::registry::muzzle_fallback(tr_base, ent.get(p, EsField::EFlags))
}

/// What [`stale_shot_points`] reads of the frame.
struct StaleShots<'a> {
    snap: &'a Snapshot,
    p: &'a Cod1Wire,
    skip_num: i32,
}

/// Shooters not drawn this frame start their rounds at their last `tag_flash` or the stance point
/// (`CG_CalcMuzzlePoint`, 1.1 0x30039440, 1.5 0x3003ab90); UO asks that they are in the snapshot
/// (0x30048b60). The view's own body takes the playerstate's point instead.
fn stale_shot_points(
    states: &HashMap<u32, EntityAnim>,
    shooters: &HashSet<u32>,
    f: StaleShots,
    out: &mut BuiltScene,
) {
    for &num in shooters {
        let Some(shot) = states.get(&num).and_then(|st| st.shot) else {
            continue;
        };
        if num >= MAX_CLIENTS
            || num as i32 == f.skip_num
            || out.muzzles.contains_key(&num)
            || out.shot_fallbacks.contains_key(&num)
        {
            continue;
        }
        let at = match f.snap.entities.get(&num) {
            None if f.p.is_uo() => continue,
            None => shot.world,
            Some(ent) => match (shot.tag, out.entity_pos.get(&num)) {
                (Some(local), Some(&pos)) => {
                    let yaw = out.entity_angles.get(&num).map_or(0.0, |a| a.y);
                    pos + Quat::from_rotation_z(yaw.to_radians()) * local
                }
                (Some(_), None) => shot.world,
                (None, _) => stance_point(ent, f.p),
            },
        };
        out.shot_fallbacks.insert(num, at);
    }
}

/// Entity numbers below this are clients (`MAX_CLIENTS`).
const MAX_CLIENTS: u32 = vcod_common::net::protocol::MAX_CLIENTS as u32;

/// A snapshot as the frame draws it: its entities plus the body `cg.predictedPlayerEntity` adds
/// (`play::seat::own_body`), which stands in for any entity of its number.
#[derive(Clone, Copy)]
pub struct SnapView<'a> {
    pub snap: &'a Snapshot,
    pub own: Option<&'a EntityState>,
}

impl<'a> SnapView<'a> {
    fn entity(&self, num: u32) -> Option<&'a EntityState> {
        match self.own {
            Some(e) if e.number == num => Some(e),
            _ => self.snap.entities.get(&num),
        }
    }

    /// Every entity in number order, `own` in its place.
    fn entities(&self) -> impl Iterator<Item = (u32, &'a EntityState)> + use<'a> {
        let ents = &self.snap.entities;
        let own = self.own;
        let below = (ents.iter()).take_while(move |(n, _)| own.is_none_or(|e| **n < e.number));
        let above = (ents.iter()).skip_while(move |(n, _)| own.is_none_or(|e| **n <= e.number));
        below
            .chain(own.map(|e| (&e.number, e)))
            .chain(above)
            .map(|(&n, e)| (n, e))
    }
}

/// `CG_TransitionSnapshot`'s client pass (cgame 0x3002faf0..0x3002fb68, 1.5 0x300311f0, UO
/// 0x3003ca80; cod11-movers.md 15): a client that left `cg.snap` loses his lerp frames. `prev` is
/// the last pass's snapshot number and clients.
fn drop_departed<V>(
    states: &mut HashMap<u32, V>,
    prev: &mut Option<(u32, Vec<u32>)>,
    snap: &Snapshot,
) {
    if prev
        .as_ref()
        .is_some_and(|(num, _)| *num == snap.message_num)
    {
        return;
    }
    if let Some((_, old)) = prev.take() {
        for c in old.into_iter().filter(|c| !snap.clients.contains_key(c)) {
            states.remove(&c);
        }
    }
    *prev = Some((snap.message_num, snap.clients.keys().copied().collect()));
}

/// The older snapshot of the drawn pair with its movers, retail's `cg.snap`, and the newer one's
/// time.
struct LerpFrom<'a> {
    snap: SnapView<'a>,
    movers: SnapshotMovers,
    to_ms: i32,
}

impl<'a> LerpFrom<'a> {
    /// Retail's `cent->currentState`: the older state, or `ent` itself when it is new or its
    /// teleport bit flipped (1.1 cgame 0x300300f0, `CG_ResetEntity` 0x3002f840).
    fn current(&self, num: u32, ent: &'a EntityState, p: &Cod1Wire) -> &'a EntityState {
        let eflags = |e: &EntityState| e.get(p, EsField::EFlags);
        self.snap
            .entity(num)
            .filter(|old| (eflags(old) ^ eflags(ent)) & EF_TELEPORT_BIT == 0)
            .unwrap_or(ent)
    }
}

/// Where an entity model samples the light grid (`RF_LIGHTING_ORIGIN`,
/// cod11-light-grid-and-leaf-lights.md, section 13): a player or corpse by stance, a turret and
/// UO's vehicle and wreck 32 up, else the drawn origin.
fn light_origin(etype: i32, ent: &EntityState, p: &Cod1Wire, lerped: Vec3, drawn: Vec3) -> Vec3 {
    match etype {
        ET_PLAYER | ET_CORPSE => {
            let eflags = ent.get(p, EsField::EFlags);
            let stance = if eflags & EF_PRONE != 0 {
                12.0
            } else if eflags & EF_CROUCH != 0 {
                20.0
            } else {
                32.0
            };
            lerped + Vec3::Z * (ent.get_f32(p, EsField::FTorsoHeight) + stance)
        }
        ET_TURRET | ET_VEHICLE_V22 | ET_VEHICLE_CORPSE_V22 => lerped + Vec3::Z * 32.0,
        _ => drawn,
    }
}

/// `CG_CalcEntityLerpPositions` (cgame 0x3001d210), as origin and `[pitch, yaw, roll]`: lerped
/// between the two states (0x3001d090), or the older state's trajectory carried by its ground
/// mover, translation only (`CG_AdjustPositionForMover` at 0x3001d2ee).
fn lerp_pos_angles(
    num: u32,
    ent: &EntityState,
    from: &LerpFrom,
    f: f32,
    render_time: i32,
    p: &Cod1Wire,
) -> (Vec3, Vec3) {
    let cur = from.current(num, ent, p);
    let from_ms = from.snap.snap.server_time.raw();
    let at = |e: &EntityState, words, ms| Trajectory::read(e, p, words).evaluate_f32(ms);
    let tr_type = cur.get(p, EsField::PosTrType);
    if tr_type != TR_INTERPOLATE && (tr_type != TR_LINEAR_STOP || num >= MAX_CLIENTS) {
        let pos = from.movers.carry(
            at(cur, Trajectory::POS, render_time),
            cur.get(p, EsField::GroundEntityNum),
            from_ms,
            render_time,
        );
        return (pos, at(cur, Trajectory::APOS, render_time));
    }
    let pos = at(cur, Trajectory::POS, from_ms).lerp(at(ent, Trajectory::POS, from.to_ms), f);
    let aa = at(cur, Trajectory::APOS, from_ms);
    let ab = at(ent, Trajectory::APOS, from.to_ms);
    let angles = Vec3::from_array(std::array::from_fn(|i| camera::lerp_angle(aa[i], ab[i], f)));
    (pos, angles)
}

/// Where entity `num` is drawn at `t`.
#[cfg(test)]
pub(crate) fn drawn_at(
    snaps: &vcod_common::net::snapshot::SnapshotRing,
    num: u32,
    t: i32,
    p: &Cod1Wire,
) -> Option<Vec3> {
    let (a, b) = snaps.two_for_time(t)?;
    let from = LerpFrom {
        snap: SnapView { snap: a, own: None },
        movers: SnapshotMovers::from_entities(p, &a.entities),
        to_ms: b.server_time.raw(),
    };
    let gap = (b.server_time - a.server_time).max(1) as f32;
    let f = (t - a.server_time.raw()) as f32 / gap;
    let f = vcod_common::fguard::clamp(f, 0.0, 1.0);
    let pos = lerp_pos_angles(num, b.entities.get(&num)?, &from, f, t, p).0;
    Some(pos)
}

/// Players are yaw-only. Everything else, a corpse included, goes through `AnglesToAxis`
/// (`cgame_mp_x86.dll` 0x3003c770): pitch positive tips the nose down.
fn model_rotation(etype: i32, angles: Vec3) -> Quat {
    match etype {
        ET_PLAYER => Quat::from_rotation_z(angles.y.to_radians()),
        _ => angles_quat(angles.to_array()),
    }
}

/// 0x300279b0 (turrets doc 14.7): a mounted player's origin, body rotation and leaf blend, and the
/// gun's z for the trace down. `seconds` gives the legs clip's time (turrets doc 7.2). `None`
/// leaves the body where the snapshot put it.
fn place_body(
    anims: &PlayerAnims,
    ent: &EntityState,
    p: &Cod1Wire,
    guns: &HashMap<u32, GunFrame>,
    pos: Vec3,
    seconds: impl FnOnce() -> f32,
    clips: &mut HashMap<String, Option<Arc<XAnim>>>,
    fs: &dyn AssetSource,
) -> Option<(GunnerPlacement, f32)> {
    if ent.get(p, EsField::EFlags) & turret::EF_MOUNTED == 0 {
        return None;
    }
    // Entity numbers under 64 are clients, 1023 is none (0x300279c0).
    let gun = u32::try_from(ent.get(p, EsField::OtherEntityNum))
        .ok()
        .filter(|n| (64..1023).contains(n))?;
    let gun = guns.get(&gun)?;
    place_gunner(
        anims,
        |n| load_clip(clips, fs, n),
        &Mount {
            rule: GunnerRule::Cod1,
            legs_anim: ent.get(p, EsField::LegsAnim),
            tag_weapon: gun.tag_weapon?,
            turret: (gun.pos, gun.rot),
            player_origin: pos,
            rotate_inc: gun.rotate_inc,
            seconds: seconds(),
        },
    )
    .map(|g| (g, gun.pos.z))
}

/// 0x300279b0's trace (turrets doc 14.7): from the gun's height straight down under
/// `MASK_PLAYERSOLID`, every solid but the gunner's own clipping it.
fn trace_down(world: MoveWorld, gunner: u32, mut at: Vec3, gun_z: f32) -> Vec3 {
    let start = Vec3::new(at.x, at.y, gun_z);
    let world = MoveWorld {
        pass: gunner,
        ..world
    };
    let tr = world.cg_trace(start, at, Vec3::ZERO, Vec3::ZERO, MASK_PLAYERSOLID);
    if tr.fraction < 1.0 {
        at.z = tr.endpos.z;
    }
    at
}

/// `latest_snapshot_ms` is the newest received snapshot's `serverTime`, the clock a body's anim
/// rate is measured on. `skip_num` is the entity the camera is inside
/// (docs/research/cod11-events-and-fx.md, section 7).
pub fn build_instances(
    scene: &mut EntityScene,
    (a, b, f): (SnapView, SnapView, f32),
    render_time: i32,
    latest_snapshot_ms: i32,
    skip_num: i32,
    configstrings: &[String],
    weapons: &[Option<WeaponDef>],
    fs: &Pk3Fs,
    trace: Option<MoveWorld>,
    renderer: &mut Renderer,
    p: &Cod1Wire,
) -> BuiltScene {
    // Destructure so `anims` can be read while the other fields are written.
    let EntityScene {
        assemblies,
        parts,
        model_cache,
        warned_weapons,
        anims,
        clips,
        states,
        bodies_seen,
        cg_snap,
        turret_rigs,
        turret_anims,
        shake,
        last_render_ms,
        swing_speed,
        view,
        drawn,
        model_rigs: _,
        vehicle_rigs,
        vehicle_worlds,
    } = scene;
    drawn.clear();
    vehicle_worlds.clear();
    drop_departed(states, cg_snap, a.snap);
    let last_ms = last_render_ms.replace(render_time).unwrap_or(render_time);
    let frametime_ms = (render_time - last_ms).max(0);
    let anims = anims.get_or_insert_with(|| load_anims(fs)).as_ref();

    let ps_int = |name: PsField| b.snap.ps.get(p, name);
    let uo = p.is_uo();
    let rules = MoveRules::for_protocol(p);
    // 1.5's turret controller (0x3001c2b0) tests `eFlags` and
    // `viewlocked_entNum` but not `viewlocked`, as UO's does.
    let ridden = turret::ridden(
        ps_int(PsField::EFlags),
        ps_int(PsField::Viewlocked),
        ps_int(PsField::ViewlockedEntNum),
        !p.is_v1(),
    );
    let from = LerpFrom {
        snap: a,
        movers: SnapshotMovers::from_entities(p, &a.snap.entities),
        to_ms: b.snap.server_time.raw(),
    };
    reset_bodies(
        states,
        bodies_seen,
        b,
        p,
        (last_ms, render_time),
        |num, ent| lerp_pos_angles(num, ent, &from, f, render_time, p).1,
    );
    let fr = Frame {
        a,
        b,
        f,
        from: &from,
        render_time,
        latest_snapshot_ms,
        frametime_ms,
        skip_num,
        configstrings,
        weapons,
        fs,
        trace,
        p,
        rules,
        uo,
        ridden,
        view: *view,
        swing_speed: *swing_speed,
        anims,
    };
    let mut c = Caches {
        assemblies,
        parts,
        model_cache,
        warned_weapons,
        clips,
        states,
        turret_rigs,
        turret_anims,
        shake,
        drawn,
        vehicle_rigs,
        vehicle_worlds,
        renderer,
    };
    let mut out = BuiltScene::default();
    let guns = gun_frames(&fr, &mut c);
    let vehicles = vehicle_frames(&fr, &mut c, &mut out);
    let mounts = Mounts { guns, vehicles };
    for (num, ent) in b.entities() {
        draw_entity(&fr, &mut c, &mut out, &mounts, num, ent);
    }
    // `abs` so a render clock that jumps backwards prunes instead of keeping everything.
    c.turret_anims
        .retain(|_, s| (render_time - s.last_seen_ms).abs() < STATE_TTL_MS);
    out
}

/// What every step of [`build_instances`] reads.
#[derive(Clone, Copy)]
struct Frame<'a> {
    a: SnapView<'a>,
    b: SnapView<'a>,
    f: f32,
    from: &'a LerpFrom<'a>,
    render_time: i32,
    latest_snapshot_ms: i32,
    frametime_ms: i32,
    skip_num: i32,
    configstrings: &'a [String],
    weapons: &'a [Option<WeaponDef>],
    fs: &'a Pk3Fs,
    trace: Option<MoveWorld<'a>>,
    p: &'a Cod1Wire,
    rules: MoveRules,
    uo: bool,
    ridden: Option<u32>,
    view: Option<[f32; 3]>,
    swing_speed: f32,
    anims: Option<&'a PlayerAnims>,
}

/// What the steps of [`build_instances`] write.
struct Caches<'a> {
    assemblies: &'a mut AssemblyCache,
    parts: &'a mut PartCache,
    model_cache: &'a mut HashMap<String, Option<ModelHandle>>,
    warned_weapons: &'a mut HashSet<usize>,
    clips: &'a mut HashMap<String, Option<Arc<XAnim>>>,
    states: &'a mut HashMap<u32, EntityAnim>,
    turret_rigs: &'a mut HashMap<String, Option<TurretRig>>,
    turret_anims: &'a mut HashMap<u32, TurretAnim>,
    shake: &'a mut MsvcRand,
    drawn: &'a mut HashMap<u32, Drawn>,
    vehicle_rigs: &'a mut HashMap<String, Option<VehicleRig>>,
    vehicle_worlds: &'a mut HashMap<u32, Vec<(Vec3, Quat)>>,
    renderer: &'a mut Renderer,
}

/// The guns and vehicles posed before the bodies placed on them.
struct Mounts {
    guns: HashMap<u32, GunFrame>,
    vehicles: HashMap<u32, VehicleFrame>,
}

#[derive(Clone, Copy)]
struct EntDraw<'e> {
    num: u32,
    ent: &'e EntityState,
    /// [`LerpFrom::current`]'s state of it.
    cur: &'e EntityState,
    etype: i32,
    /// Posed for its tags and never drawn.
    hidden: bool,
    pos: Vec3,
    rot: Quat,
    angles: Vec3,
    transform: Mat4,
    light_origin: Vec3,
}

/// Where [`place_entity`] moved an entity: onto its gun or its seat.
struct Placement {
    pos: Vec3,
    rot: Quat,
    placed: Option<GunnerPlacement>,
    rider: Option<BodySeat>,
    seat_hidden: bool,
}

/// The guns first: a gunner's body is placed off its gun, whose number is
/// always above the gunner's.
fn gun_frames(fr: &Frame, c: &mut Caches) -> HashMap<u32, GunFrame> {
    let Frame {
        b,
        f,
        from,
        render_time,
        configstrings,
        weapons,
        fs,
        p,
        ridden,
        view,
        ..
    } = *fr;
    let Caches {
        parts,
        turret_rigs,
        renderer,
        ..
    } = c;
    let mut guns: HashMap<u32, GunFrame> = HashMap::new();
    for (num, ent) in b.entities() {
        if ent.get(p, EsField::EType) != ET_TURRET {
            continue;
        }
        let EntityVisual::Turret { model, weapon } =
            resolve_visual(ent, &b.snap.clients, configstrings, p)
        else {
            continue;
        };
        let Some(rig) = resolve_turret_rig(turret_rigs, parts, renderer, fs, &model) else {
            continue;
        };
        let cur = from.current(num, ent, p);
        let (pos, angles) = lerp_pos_angles(num, ent, from, f, render_time, p);
        let a2 = |e: &EntityState| EsField::ANGLES2.map(|n| e.get_f32(p, n));
        let mut barrel = turret::barrel(a2(cur), a2(ent), f);
        // 1.5's and UO's ridden gun turns with the view, inside its arcs
        // (1.5 0x3001c2b0, UO 0x3001e9f0).
        let uo_gun = (!p.is_v1() && ridden == Some(num)).then(|| {
            let arcs = |e: &EntityState| turret::UoArcs::FIELDS.map(|n| e.get_f32(p, n));
            let arcs = turret::UoArcs::lerp(arcs(cur), arcs(ent), f);
            ([angles.x, angles.y], arcs)
        });
        if let (Some((base, arcs)), Some(v)) = (&uo_gun, view) {
            [barrel[0], barrel[1]] = arcs.barrel(v, *base);
        }
        let def = weapons.get(weapon).and_then(Option::as_ref);
        guns.insert(
            num,
            GunFrame {
                pos,
                rot: angles_quat(angles.to_array()),
                barrel,
                uo: uo_gun,
                tag_weapon: rig
                    .aim_tags
                    .map(|(aim, weapon)| tag_weapon_local(aim, weapon, barrel)),
                rotate_inc: def.map_or(0.0, |d| d.anim_hor_rotate_inc),
            },
        );
    }
    guns
}

/// The vehicles next: a seated player draws at its vehicle's posed seat.
fn vehicle_frames(fr: &Frame, c: &mut Caches, out: &mut BuiltScene) -> HashMap<u32, VehicleFrame> {
    let Frame {
        a,
        b,
        f,
        from,
        render_time,
        configstrings,
        fs,
        p,
        uo,
        view,
        ..
    } = *fr;
    let Caches {
        parts,
        vehicle_rigs,
        renderer,
        ..
    } = c;
    let mut vehicles: HashMap<u32, VehicleFrame> = HashMap::new();
    if !uo {
        return vehicles;
    }
    for (num, ent) in b.entities() {
        if !matches!(
            ent.get(p, EsField::EType),
            ET_VEHICLE_V22 | ET_VEHICLE_CORPSE_V22
        ) {
            continue;
        }
        let EntityVisual::Vehicle(model) = resolve_visual(ent, &b.snap.clients, configstrings, p)
        else {
            continue;
        };
        let Some(rig) = resolve_vehicle_rig(vehicle_rigs, parts, renderer, fs, &model) else {
            continue;
        };
        let (pos, angles) = lerp_pos_angles(num, ent, from, f, render_time, p);
        if !pos.is_finite() || !angles.is_finite() {
            continue;
        }
        out.vehicle_angles.insert(num, angles.to_array());
        let next = VehicleFields::read(ent, p);
        let cur = VehicleFields::read(from.current(num, ent, p), p);
        let v = VehicleFrame::posed(
            &rig.skeleton,
            model.into_owned(),
            (pos, angles),
            (&cur, &next, f),
            |pose| {
                pose.steering_ratio = steering_ratio(&a.snap.ps, num, p);
                if let Some(v) = view.filter(|_| own_gunner(&a.snap.ps, num, p)) {
                    vehiclepose::own_gunner(pose, v, angles.to_array(), cur.gunner_spans);
                }
            },
        );
        out.vehicle_wheels.push(crate::fx::vehicle_trails::Wheels {
            entity: num,
            four_wheel: v.pose.kind == vehiclepose::KIND_FOUR_WHEEL,
            forward: v.rot * Vec3::X,
            up: v.rot * Vec3::Z,
            reach: ent.get(p, EsField::Time2) as f32 / 1000.0,
            points: vehiclepose::wheel_points(&rig.skeleton, &v.worlds, (v.pos, v.rot)),
            collmap: (ent.get(p, EsField::Solid) == vcod_common::net::flags::SOLID_BMODEL)
                .then(|| ent.get(p, EsField::Index))
                .filter(|&i| i > 0)
                .map(|i| (i as usize, pos, angles)),
        });
        vehicles.insert(num, v);
    }
    vehicles
}

/// One live entity of `b`: its lights, where it stands, and its draw.
fn draw_entity(
    fr: &Frame,
    c: &mut Caches,
    out: &mut BuiltScene,
    mounts: &Mounts,
    num: u32,
    ent: &EntityState,
) {
    let Caches { states, .. } = c;
    let Frame {
        b,
        f,
        from,
        render_time,
        skip_num,
        configstrings,
        fs,
        p,
        ..
    } = *fr;
    // The body the camera is inside is posed, for the tags `playFxOnTag`
    // reads, and never drawn (cgame 0x30028210's `renderfx` 2).
    let hidden = num as i32 == skip_num;
    let etype = ent.get(p, EsField::EType);
    if hidden && etype != ET_PLAYER {
        return;
    }
    // A corpse keeps the models it was copied with, whatever becomes of its client.
    let visual = match states.get(&num).filter(|_| etype == ET_CORPSE) {
        Some(st) => EntityVisual::Player(st.models.clone()),
        None => resolve_visual(ent, &b.snap.clients, configstrings, p),
    };
    // every entity's constantLight, drawn or not (0x3001d5f0)
    let cl = ent.get(p, EsField::ConstantLight) as u32;
    if cl == 0 && matches!(visual, EntityVisual::None) {
        return;
    }
    let (pos, angles) = lerp_pos_angles(num, ent, from, f, render_time, p);
    if let Some(l) = constant_light(cl, pos).filter(|l| !hidden && l.origin.is_finite()) {
        out.scene_lights.push(l);
    }
    if matches!(visual, EntityVisual::None) {
        return;
    }

    if !pos.is_finite() || !angles.is_finite() {
        return; // never feed a NaN transform to the GPU
    }
    let rot = model_rotation(etype, angles);
    let snap_pos = pos;
    let Placement {
        pos,
        rot,
        placed,
        rider,
        seat_hidden,
    } = place_entity(
        fr,
        c,
        mounts,
        (num, ent, etype),
        &visual,
        hidden,
        (pos, rot),
    );
    if !hidden {
        out.entity_pos.insert(num, pos);
        out.entity_angles.insert(num, angles);
    }
    // Posed for its tags and never drawn.
    let hidden = hidden || seat_hidden;
    // `CG_Player` (0x30028210) draws no player with `EF_NODRAW` or `EF_DEAD`: what a death leaves
    // lying is the corpse `cloneplayer` makes. Its events still sound from where it stands.
    if etype == ET_PLAYER && ent.get(p, EsField::EFlags) & (EF_DEAD | EF_NODRAW) != 0 {
        return;
    }
    if !hidden && etype == ET_PLAYER && matches!(visual, EntityVisual::Player(_)) {
        out.shadow_casters.push(pos);
    }
    let transform = Mat4::from_rotation_translation(rot, pos);
    let light_origin = light_origin(etype, ent, p, snap_pos, pos);
    let e = EntDraw {
        num,
        ent,
        cur: from.current(num, ent, p),
        etype,
        hidden,
        pos,
        rot,
        angles,
        transform,
        light_origin,
    };
    match visual {
        EntityVisual::Player(models) => draw_player(fr, c, out, &e, models, placed, &rider),
        EntityVisual::Model(m) => {
            if let Some(handle) = resolve_model(c.model_cache, c.renderer, fs, &m) {
                draw_plain(c.drawn, out, &e, m.into_owned(), handle);
            }
        }
        EntityVisual::Missile(index) => {
            let Caches {
                model_cache,
                renderer,
                drawn,
                ..
            } = c;
            let Some(def) = fr.weapons.get(index).and_then(Option::as_ref) else {
                return;
            };
            let Some(model) = def.projectile_model.clone() else {
                return;
            };
            let Some(handle) = resolve_model(model_cache, renderer, fs, &model) else {
                return;
            };
            // the panzerfaust's: black (weaponInfo `+0x130` is never
            // written) but it takes a scene light slot
            if def.projectile_dlight != 0.0 {
                out.scene_lights.push(SceneLight {
                    origin: pos,
                    color: Vec3::ZERO,
                    intensity: def.projectile_dlight,
                });
            }
            draw_plain(drawn, out, &e, model, handle);
        }
        EntityVisual::Item(index) => draw_item(fr, c, out, &e, index),
        EntityVisual::Vehicle(model) => {
            let Caches {
                vehicle_rigs,
                vehicle_worlds,
                drawn,
                ..
            } = c;
            let (Some(v), Some(rig)) = (
                mounts.vehicles.get(&num),
                vehicle_rigs.get(&*model).and_then(Option::as_ref),
            ) else {
                return;
            };
            out.instances.push(DynamicModelInstance {
                model: rig.handle,
                transform,
                bones: Some(v.skins.clone()),
                light_origin,
                shader_time: Some(v.pose.shader_time),
                lod_scale: 0.0,
                white: false,
            });
            // Its gun sounds from its own `tag_flash` (`CG_FireWeapon`, uo cgame 0x30047fad).
            if let Some(bone) = rig.skeleton.bone_index("tag_flash") {
                let flash = crate::fx::tags::tag_pose(transform, v.worlds[bone]);
                out.muzzles.insert(num, flash);
            }
            vehicle_worlds.insert(num, v.worlds.clone());
            drawn.insert(
                num,
                Drawn {
                    pos,
                    rot,
                    rig: Rig::Vehicle(model.into_owned()),
                },
            );
        }
        EntityVisual::Submodel(n) => {
            // At rest is the zero pose: no stock `script_brushmodel` carries an `origin` key, so
            // its brushes and surfaces are in world space.
            let at_rest = pos.abs().max_element() < 0.01 && angles.abs().max_element() < 0.01;
            out.submodels
                .push((n, if at_rest { Mat4::IDENTITY } else { transform }));
        }
        EntityVisual::Turret { model, weapon } => {
            draw_turret(fr, c, out, mounts, &e, model.into_owned(), weapon)
        }
        EntityVisual::None => unreachable!("skipped above"),
    }
}

/// An unskinned model in its bind pose where `e` stands: a script model,
/// a missile or an item.
fn draw_plain(
    drawn: &mut HashMap<u32, Drawn>,
    out: &mut BuiltScene,
    e: &EntDraw,
    model: String,
    handle: ModelHandle,
) {
    drawn.insert(
        e.num,
        Drawn {
            pos: e.pos,
            rot: e.rot,
            rig: Rig::Model(model),
        },
    );
    out.instances.push(DynamicModelInstance {
        model: handle,
        transform: e.transform,
        bones: None,
        light_origin: e.light_origin,
        shader_time: None,
        lod_scale: 0.0,
        white: false,
    });
}

/// A gunner on its gun, traced down, and a seated player at its seat.
fn place_entity(
    fr: &Frame,
    c: &mut Caches,
    mounts: &Mounts,
    (num, ent, etype): (u32, &EntityState, i32),
    visual: &EntityVisual,
    hidden: bool,
    (mut pos, mut rot): (Vec3, Quat),
) -> Placement {
    let Frame {
        render_time,
        latest_snapshot_ms,
        fs,
        trace,
        p,
        rules,
        anims,
        ..
    } = *fr;
    let Caches {
        clips,
        states,
        vehicle_rigs,
        ..
    } = c;
    // A gunner stands and turns where its gun puts it, traced down.
    let placed = match (&visual, anims) {
        (EntityVisual::Player(_), Some(anims)) if etype == ET_PLAYER => {
            let at = Times {
                clock_ms: render_time,
                snapshot_ms: latest_snapshot_ms,
            };
            let seconds = || {
                let clocks = states.get(&num).map(EntityAnim::clocks);
                gunner_legs_seconds(clocks.unwrap_or_default(), anims, rules, ent, p, at)
            };
            place_body(anims, ent, p, &mounts.guns, pos, seconds, clips, fs)
        }
        _ => None,
    };
    let placed = placed.map(|(g, gun_z)| {
        let traced = match trace {
            Some(world) if g.origin.is_finite() => trace_down(world, num, g.origin, gun_z),
            _ => g.origin,
        };
        GunnerPlacement {
            origin: traced,
            ..g
        }
    });
    if let Some(g) = placed.as_ref().filter(|g| g.origin.is_finite()) {
        // Yaw only, as every player draws; a stock gun stands level.
        pos = g.origin;
        rot = Quat::from_rotation_z(g.yaw().to_radians());
    }
    // A seated player draws at its seat as its vehicle is posed this frame (cgame 0x30032fe0), or
    // not at all: a hidden one is posed undrawn for its tags.
    let mut seat_hidden = false;
    // The seat the controllers and the seat blend read (0x30033a77
    // writes the tag's angles into the client info's `+0x3f4`).
    let mut rider = None;
    if etype == ET_PLAYER
        && p.et_events > ET_VEHICLE_CORPSE_V22
        && ent.get(p, EsField::EFlags) & EF_IN_VEHICLE_V22 != 0
        && let Some(v) = mounts
            .vehicles
            .get(&(ent.get(p, EsField::OtherEntityNum) as u32))
        && let Some(rig) = vehicle_rigs.get(&v.model).and_then(Option::as_ref)
    {
        let surf_type = ent.get(p, EsField::SurfType);
        // The view's own body comes here only when its seat hides it
        // (`play::seat::own_body_drawn`).
        seat_hidden =
            hidden || !vehiclepose::seat_drawn(v.pose.kind, vehiclepose::rider_seat(surf_type));
        if let Some((at, r, seat)) =
            rider_frame(&rig.skeleton, v, surf_type, ent.get(p, EsField::Weapon))
        {
            if !seat_hidden {
                pos = at;
                rot = r;
            }
            rider = Some(seat);
        }
    }
    Placement {
        pos,
        rot,
        placed,
        rider,
        seat_hidden,
    }
}

/// A player or corpse: its assembly, its anim clocks and the inputs of its pose, for
/// [`EntityScene::finish_bodies`] or, `hidden`, for its tags alone.
fn draw_player<'a>(
    fr: &Frame<'a>,
    c: &mut Caches,
    out: &mut BuiltScene,
    e: &EntDraw,
    mut models: BodyModels<'a>,
    placed: Option<GunnerPlacement>,
    rider: &Option<BodySeat>,
) {
    let Frame {
        weapons,
        fs,
        p,
        anims,
        ..
    } = *fr;
    let EntDraw {
        num,
        ent,
        etype,
        hidden,
        pos,
        rot,
        angles,
        transform,
        light_origin,
        ..
    } = *e;
    let Caches {
        assemblies,
        parts,
        warned_weapons,
        states,
        drawn,
        renderer,
        ..
    } = c;
    let _bodies = crate::frame_prof::span(crate::frame_prof::Stage::Bodies);
    // A gunner's weapon is not drawn (0x30004eb0 zeroes it on `eFlags & 0xc000`), nor a UO rider's
    // but in the seat that holds a weapon (0x300058f0).
    let weapon_index = if ent.get(p, EsField::EFlags) & turret::EF_MOUNTED != 0
        || seat_unarmed(ent.get(p, EsField::EFlags), ent.get(p, EsField::SurfType))
    {
        0
    } else {
        ent.get(p, EsField::Weapon)
    };
    models.weapon = usize::try_from(weapon_index)
        .ok()
        .and_then(|i| world_model(weapons, warned_weapons, i))
        .map(Cow::Borrowed);
    if states.get(&num).is_none_or(|st| st.models != models) {
        let models = models.into_owned();
        let Some(assembly) = resolve_assembly(assemblies, &models, fs, renderer, parts) else {
            return;
        };
        match states.get_mut(&num) {
            // The clocks hold only anim indices and times, so they carry across a loadout change;
            // only the pose buffer is skeleton-shaped.
            Some(st) => {
                st.pose = PoseBuffer::drawn(&assembly.skeleton);
                st.models = models;
                st.assembly = assembly;
            }
            None => {
                let client = ent.get(p, EsField::ClientNum);
                states.insert(num, EntityAnim::new(models, assembly, client, angles));
            }
        }
    }
    let st = states.get_mut(&num).expect("inserted above");
    let (legs_wire, torso_wire) = (
        ent.get(p, EsField::LegsAnim),
        ent.get(p, EsField::TorsoAnim),
    );

    let always = etype == ET_CORPSE || placed.is_some();
    if let Some(anims) = anims {
        step_player_pose(fr, anims, e, st, (legs_wire, torso_wire), placed, rider);
    }
    let live = etype == ET_PLAYER;
    st.stand = (live && !hidden).then(|| Stand {
        transform,
        stance: stance_point(ent, p),
    });

    drawn.insert(
        num,
        Drawn {
            pos,
            rot,
            rig: Rig::Player,
        },
    );
    if !hidden {
        out.bodies.push(Body {
            num,
            after: out.instances.len(),
            transform,
            light_origin,
            live,
            always,
        });
    }
}

/// A posed body's tags and models.
fn draw_body(st: &EntityAnim, body: &Body, out: &mut BuiltScene) {
    let Body {
        num,
        transform,
        light_origin,
        live,
        ..
    } = *body;
    let skel = &st.assembly.skeleton;
    // Composed once for the tags and every model's skin.
    let worlds = st.pose.bone_worlds(skel);
    if live && let Some(bone) = skel.bone_index("bip01 head") {
        let (local, _) = worlds[bone];
        out.heads.insert(num, transform.transform_point3(local));
    }
    // Tags point +X forward (docs/research/xmodel-v14-format.md,
    // "Model space and the view basis").
    let tag = |bone: usize| {
        let (local, turn) = worlds[bone];
        TagPose {
            origin: transform.transform_point3(local),
            axis: [Vec3::X, Vec3::Y, Vec3::Z].map(|v| transform.transform_vector3(turn * v)),
        }
    };
    if let Some(flash) = st.flash_bone().map(tag) {
        out.muzzles.insert(num, flash);
    } else if live && let Some(shot) = st.shot {
        // It flashes nothing and starts its tracers at the stance point (`CG_CalcMuzzlePoint`).
        out.shot_fallbacks.insert(num, shot.world);
    }
    if st.models.weapon.is_some()
        && let Some(brass) = skel.bone_index("tag_brass").map(tag)
    {
        out.brass.insert(num, (brass.origin, brass.axis[0]));
    }
    for (m, &handle) in st.assembly.handles.iter().enumerate() {
        out.instances.push(DynamicModelInstance {
            model: handle,
            transform,
            bones: Some(skel.skin_matrices(&worlds, m)),
            light_origin,
            shader_time: None,
            lod_scale: 0.0,
            white: true,
        });
    }
}

/// The player's anim clocks and controllers, held with what else the pose blends.
fn step_player_pose(
    fr: &Frame,
    anims: &PlayerAnims,
    e: &EntDraw,
    st: &mut EntityAnim,
    (legs_wire, torso_wire): (i32, i32),
    placed: Option<GunnerPlacement>,
    rider: &Option<BodySeat>,
) {
    let Frame {
        f,
        render_time,
        latest_snapshot_ms,
        frametime_ms,
        p,
        rules,
        swing_speed,
        ..
    } = *fr;
    let EntDraw {
        ent,
        cur,
        etype,
        angles,
        ..
    } = *e;
    let lerp_field = |name: EsField| {
        let (va, vb) = (cur.get_f32(p, name), ent.get_f32(p, name));
        va + (vb - va) * f
    };
    let pitch = lerp_field(EsField::FTorsoPitch);
    let waist_pitch = lerp_field(EsField::FWaistPitch);
    let lean = lerp_field(EsField::Leanf);
    let eflags = ent.get(p, EsField::EFlags);

    let at = Times {
        clock_ms: render_time,
        snapshot_ms: latest_snapshot_ms,
    };
    let tree = &mut st.tree;
    let clocks = (&mut tree.legs, &mut tree.torso, &mut st.stance_window_ms);
    let wires = (legs_wire, torso_wire);
    update_channels(clocks, anims, rules, wires, &seen(ent, p), at);
    st.stepped_ms = render_time;

    // A corpse's aim fields are stale and would twist the body forever. A gunner runs no
    // controllers (cgame 0x30004710).
    let controllers = if etype == ET_PLAYER {
        // `CG_PlayerAnimation` (0x30004e40) swings the legs, torso and torso pitch after the lerped
        // view every frame, then reads the legs anim's record.
        let surf_type = ent.get(p, EsField::SurfType);
        let input = BodyInput {
            view: angles.to_array(),
            movement_dir: ent.get_f32(p, EsField::Angles2_1),
            eflags,
            legs: anims.record(legs_wire),
            // UO's updater reads the seat off `surfType`; the seat yaw is the seat tag's this frame
            // (0x30033a77).
            seat_weapon: if rules == MoveRules::Uo {
                SeatWeapon::of(
                    surf_type >> 3 & 7,
                    vehiclepose::rider_seat(surf_type),
                    ent.get(p, EsField::Weapon),
                    rider.as_ref().map_or(0.0, |s| s.angles[1]),
                )
            } else {
                SeatWeapon::Barred
            },
        };
        st.body.step(&input, frametime_ms, swing_speed);
        st.body.update_conditions(&input);
        let slope = BodySlope {
            lean,
            torso_height: lerp_field(EsField::FTorsoHeight),
            torso_pitch: pitch,
            waist_pitch,
        };
        let target = body_controllers(rules, rider.as_ref(), &st.body, &input, &slope);
        match target {
            // The cgame's hook steps the controls over the
            // frame (coduo-vehicles.md 14, "The controllers").
            Some(t) if Controllers::eased(rules) => {
                let mut c = st.controls.unwrap_or_default();
                c.ease_toward(&t, frametime_ms);
                st.controls = Some(c);
                Some(c)
            }
            _ => target,
        }
    } else {
        None
    };

    // A gunner's legs are the placement's leaf blend (0x300279b0); an MG42 aim group descends by
    // the torso pitch with no yaw, which the wire does not carry.
    let goal = rider
        .as_ref()
        .and_then(|seat| seat_inputs(anims, legs_wire, seat));
    let (legs_layers, torso_layers) =
        vcod_common::animclock::body_layers(&tree.legs, &tree.torso, anims, render_time);
    tree.turret.next(placed.map(|g| (g.node, g.rows)));
    st.held = Some(HeldPose {
        assembly: st.assembly.clone(),
        legs: legs_wire,
        torso: torso_wire,
        legs_layers,
        torso_layers,
        nodes: tree.torso.node_weights(render_time),
        group_pitch: pitch,
        turret_leaves: tree.turret.goal.clone(),
        turret_left: tree.turret.left.clone(),
        seat_leaves: tree.seat.next(goal),
        controllers,
    });
}

fn draw_item(fr: &Frame, c: &mut Caches, out: &mut BuiltScene, e: &EntDraw, index: usize) {
    let Frame { weapons, fs, p, .. } = *fr;
    let Caches {
        model_cache,
        warned_weapons,
        drawn,
        renderer,
        ..
    } = c;
    let model = item_model(p, weapons, warned_weapons, index);
    if let Some(model) = model
        && let Some(handle) = resolve_model(model_cache, renderer, fs, model)
    {
        draw_plain(drawn, out, e, model.to_string(), handle);
    }
}

/// Its anim blend, its barrel, its flash and the eye of the player riding it.
fn draw_turret(
    fr: &Frame,
    c: &mut Caches,
    out: &mut BuiltScene,
    mounts: &Mounts,
    e: &EntDraw,
    model: String,
    weapon: usize,
) {
    let Frame {
        a,
        b,
        render_time,
        weapons,
        fs,
        p,
        uo,
        ridden,
        view,
        ..
    } = *fr;
    let EntDraw {
        num,
        ent,
        pos,
        rot,
        angles,
        transform,
        light_origin,
        ..
    } = *e;
    let Caches {
        parts,
        clips,
        turret_rigs,
        turret_anims,
        shake,
        drawn,
        renderer,
        ..
    } = c;
    let ps_int = |name: PsField| b.snap.ps.get(p, name);
    let (Some(rig), Some(gun)) = (
        resolve_turret_rig(turret_rigs, parts, renderer, fs, &model),
        mounts.guns.get(&num),
    ) else {
        return;
    };
    let def = weapons.get(weapon).and_then(Option::as_ref);
    let rides = ridden == Some(num);
    let movetype = if uo {
        ent.get(p, EsField::AnimMovetype)
    } else {
        0
    };
    let slot = turret::gun_anim(rides, ent.get(p, EsField::EFlags), movetype);
    let st = turret_anims.entry(num).or_insert_with(|| TurretAnim {
        clock: turret::GunClock::new(slot, render_time),
        last_seen_ms: render_time,
        worlds: Vec::new(),
    });
    st.last_seen_ms = render_time;
    st.clock.set(slot, render_time);
    let clip_of = |a: GunAnim| match a {
        GunAnim::Fire => def?.fire_anim.as_deref(),
        GunAnim::Idle => def?.idle_anim.as_deref(),
    };

    let mut pose = PoseBuffer::drawn(&rig.skeleton);
    for (a, start, w) in st.clock.layers(render_time, turret::ANIM_BLEND_MS) {
        let Some(name) = clip_of(a) else { continue };
        let Some(clip) = load_clip(clips, fs, name) else {
            continue;
        };
        let binding = rig
            .bindings
            .entry(name.to_string())
            .or_insert_with(|| rig.skeleton.bind(&clip));
        let t = (render_time - start).max(0) as f32 / 1000.0;
        pose.apply_weighted(&clip, binding, clip.frame_pos(t, clip.looping), w);
    }

    let barrel = gun.barrel;
    turret::apply_controller(&mut pose, &rig.skeleton, barrel);
    let worlds = pose.bone_worlds(&rig.skeleton);
    let tag = |name: &str| {
        let (lp, lr) = worlds[rig.skeleton.bone_index(name)?];
        Some((pos + rot * lp, rot * lr))
    };
    // The flash plays on the gun's own `tag_flash` (`CG_FireWeapon` 0x30038bdd).
    if let Some((at, r)) = tag("tag_flash") {
        out.muzzles.insert(
            num,
            TagPose {
                origin: at,
                axis: [Vec3::X, Vec3::Y, Vec3::Z].map(|v| r * v),
            },
        );
    }
    if rides
        && !uo
        && let Some((base, arcs)) = &gun.uo
        && let Some((eye, _)) = tag("tag_player")
    {
        // `viewlocked` 2 is a frame that fired (0x30034a18).
        let jitter = (ps_int(PsField::Viewlocked) == 2)
            .then(|| def.map_or([0.0; 2], |d| [d.vert_view_jitter, d.horiz_view_jitter]));
        let view = view.unwrap_or([base[0], base[1], 0.0]);
        out.turret_eye = Some(turret::v15_eye(eye, view, *base, arcs, jitter, shake));
    } else if rides
        && let Some((base, arcs)) = &gun.uo
        && let Some((eye, r)) = tag("tag_player")
    {
        // `cg.snap` fires and the gun is not overheated.
        let fires = crate::play::seat::gunner_shakes(
            a.snap.ps.get(p, PsField::EFlags),
            e.cur.get(p, EsField::AnimMovetype),
        );
        let view = view.unwrap_or([base[0], base[1], 0.0]);
        out.turret_eye = Some(turret::uo_eye(
            (eye, [r * Vec3::X, r * Vec3::Y, r * Vec3::Z]),
            view,
            *base,
            arcs,
            fires.then(|| crate::play::seat::shake_phase(render_time)),
            def.map_or([0.0; 2], |d| [d.vert_view_jitter, d.horiz_view_jitter]),
            shake,
        ));
    } else if rides && let Some((eye, _)) = tag("tag_player") {
        let [mut pitch, mut yaw, roll] = angles.to_array();
        pitch += barrel[0];
        yaw += barrel[1];
        // `viewlocked` 2 is a frame that fired.
        if ps_int(PsField::Viewlocked) == 2 {
            pitch += turret::rand_shake(shake);
            yaw += turret::rand_shake(shake);
        }
        out.turret_eye = Some(TurretEye {
            pos: eye,
            angles: [pitch, yaw, roll],
            axis: None,
            snap: None,
            kicks: true,
        });
    }
    out.instances.push(DynamicModelInstance {
        model: rig.handle,
        transform,
        bones: Some(pose.skin_matrices(&rig.skeleton, 0)),
        light_origin,
        shader_time: None,
        lod_scale: 0.0,
        white: false,
    });
    if let Some(st) = turret_anims.get_mut(&num) {
        st.worlds = worlds;
    }
    drawn.insert(
        num,
        Drawn {
            pos,
            rot,
            rig: Rig::Turret(model),
        },
    );
}

#[cfg(test)]
#[path = "entities_gunner_ab.rs"]
mod gunner_ab;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use vcod_common::net::Msec;

    fn body_anim(skeleton: Skeleton) -> EntityAnim {
        let assembly = Assembly {
            handles: Vec::new(),
            skeleton: Rc::new(skeleton),
            binds: Default::default(),
        };
        let models = BodyModels {
            body: "".into(),
            attachments: Vec::new(),
            weapon: None,
        };
        EntityAnim::new(models, Rc::new(assembly), 3, Vec3::ZERO)
    }

    /// A client still listed keeps them while his entity is out of view, and a corpse's own are
    /// left alone.
    #[test]
    fn a_client_leaving_the_snapshot_loses_his_lerp_frames() {
        let snap = |num: u32, clients: &[u32]| Snapshot {
            message_num: num,
            clients: clients
                .iter()
                .map(|&c| {
                    (
                        c,
                        ClientState::null(&vcod_common::net::protocol::PROTOCOL_V1),
                    )
                })
                .collect(),
            ..Snapshot::default()
        };
        let mut states: HashMap<u32, &str> =
            [(2, "a"), (5, "b"), (70, "corpse")].into_iter().collect();
        let mut prev = None;
        drop_departed(&mut states, &mut prev, &snap(10, &[2, 5]));
        assert_eq!(states.len(), 3);
        // Slot 5 empties; the same `cg.snap` drawn again changes nothing.
        drop_departed(&mut states, &mut prev, &snap(11, &[2]));
        drop_departed(&mut states, &mut prev, &snap(11, &[2]));
        assert_eq!(
            states.keys().copied().collect::<HashSet<_>>(),
            [2, 70].into()
        );
        // A new player in slot 5 starts from nothing.
        states.insert(5, "new");
        drop_departed(&mut states, &mut prev, &snap(12, &[2, 5]));
        assert_eq!(states.get(&5), Some(&"new"));
    }

    /// The table spells the `xmodel/` prefix, the item draw does not.
    #[test]
    fn static_item_models_load() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let p = vcod_common::net::protocol::install_protocol(&fs);
        let rows = vcod_common::weapon_table::static_items(p).len();
        for index in p.max_weapons + 1..p.max_weapons + 1 + rows {
            let model = static_item_model(p, index).expect("a static item row");
            model::load(&fs, model).unwrap_or_else(|e| panic!("{model}: {e:#}"));
        }
    }

    /// A node left two changes ago still fades on its own.
    #[test]
    fn a_seat_change_keeps_the_left_nodes_leaves() {
        let mut s = SeatLeaves::default();
        let gunner = (248, vec![(261, 1.0)]);
        assert_eq!(s.next(Some(gunner.clone())), vec![gunner.clone()]);
        assert_eq!(
            s.next(None),
            vec![gunner.clone()],
            "the driver's seat has none"
        );
        assert_eq!(s.next(None), vec![gunner.clone()]);
        let jeep = (273, vec![(276, 1.0)]);
        assert_eq!(
            s.next(Some(jeep.clone())),
            vec![jeep.clone(), gunner.clone()],
            "nothing clears the gunner's"
        );
        let steer = (273, vec![(276, 0.5), (277, 0.5)]);
        assert_eq!(
            s.next(Some(steer.clone())),
            vec![steer.clone(), gunner.clone()]
        );
        assert_eq!(
            s.next(Some(gunner.clone())),
            vec![gunner.clone(), steer.clone()],
            "the jeep's node keeps its last goals"
        );
        let idle = (280, vec![(282, 1.0)]);
        assert_eq!(
            s.next(Some(idle.clone())),
            vec![idle.clone(), gunner.clone(), steer.clone()]
        );
    }

    /// `ClientSim::set_gunner_blend`: a return to the left group takes it back.
    #[test]
    fn a_left_turret_group_keeps_its_rows() {
        let mut t = TurretLeaves::default();
        let aim = (40, vec![(1.0, vec![(41, 1.0)])]);
        let fire = (50, vec![(0.5, vec![(51, 1.0)])]);
        t.next(Some(aim.clone()));
        assert_eq!((t.goal.clone(), t.left.clone()), (Some(aim.clone()), None));
        t.next(Some(fire.clone()));
        assert_eq!(t.left, Some(aim.clone()), "aim to fire");
        t.next(Some(aim.clone()));
        assert_eq!(t.left, Some(fire.clone()), "back to aim");
        t.next(None);
        assert_eq!((t.goal.clone(), t.left.clone()), (None, Some(aim.clone())));
        t.next(None);
        assert_eq!(t.left, Some(aim.clone()), "off the gun it stays");
        t.next(Some(fire.clone()));
        assert_eq!(t.left, Some(aim.clone()), "a new mount on another group");
        t.next(None);
        t.next(Some(fire.clone()));
        assert_eq!(t.left, None, "remounted on the group it left");
    }

    /// 0x3002fc80, 0x3002f840: a snapshot a row, player 3, then his corpse 70.
    #[test]
    fn a_body_new_to_the_view_plays_from_its_start() {
        let clip = |anim: i32| BodyTree {
            legs: ChannelClock::started(anim, 0),
            ..BodyTree::default()
        };
        let bit = EF_TELEPORT_BIT;
        for p in [&PROTOCOL_V1, &PROTOCOL_V6, &PROTOCOL_V22] {
            let mut seen = BodiesSeen::default();
            let mut states = HashMap::new();
            let mut reset = |states: &mut _, msg: u32, view, bodies: &[(u32, i32)]| {
                let mut snap = Snapshot {
                    message_num: msg,
                    ps: PlayerState::null(p),
                    ..Snapshot::default()
                };
                snap.ps.set(p, PsField::ClientNum, view);
                for &(num, eflags) in bodies {
                    let mut e = EntityState::null(p);
                    e.number = num;
                    let live = num < MAX_CLIENTS;
                    e.set(p, EsField::EType, if live { ET_PLAYER } else { ET_CORPSE });
                    e.set(p, EsField::ClientNum, 3);
                    e.set(p, EsField::EFlags, eflags);
                    snap.entities.insert(num, e);
                }
                let (snap, own) = (&snap, None);
                let last_ms = msg as i32 * 50;
                reset_bodies(
                    states,
                    &mut seen,
                    SnapView { snap, own },
                    p,
                    (last_ms, last_ms + 50),
                    |_, _| Vec3::new(10.0, 90.0, 0.0),
                );
            };
            for (msg, view, bodies, starts, case) in [
                (1, 9, &[(3, 0)][..], true, "new"),
                (2, 9, &[(3, 0)], false, "still there"),
                (3, 9, &[], false, "out of the view"),
                (4, 9, &[(3, 0)], true, "back in it"),
                (5, 9, &[(3, bit)], true, "respawned"),
                (6, 9, &[(3, bit | EF_DEAD)], false, "dead"),
                (7, 9, &[(3, EF_DEAD)], false, "a dead one's teleport"),
                (8, 3, &[(3, 0)], true, "followed"),
                (9, 3, &[(3, 0)], false, "followed on"),
                (10, 9, &[(3, 0)], true, "left for another"),
            ] {
                let mut st = body_anim(Skeleton::build(&[]));
                st.tree = clip(77);
                states.insert(3, st);
                reset(&mut states, msg, view, bodies);
                let st = &states[&3];
                let started = (st.tree.legs.anim() == 0, st.body.legs_yaw == 90.0);
                assert_eq!(started, (starts, starts), "{case}: {:?}", st.body);
            }

            // His corpse takes his models, and his clips when it is fresh. A stale one's went on
            // from where it was seen last, which 1.1 forgets.
            let mut dead = body_anim(Skeleton::build(&[]));
            dead.models.body = "german".into();
            dead.tree = clip(77);
            states.insert(3, dead);
            let back = if p.is_v1() { (0, 0.0) } else { (153, 0.8) };
            for (msg, bodies, (anim, seconds), case) in [
                // The first at its number stands still for a picture.
                (11, &[(70, EF_CORPSE_FRESH)][..], (77, 0.55), "his death"),
                (12, &[(70, EF_CORPSE_FRESH)], (153, 0.65), "it falls on"),
                (13, &[(70, 0)], (153, 0.7), "it lies there"),
                (14, &[], (153, 0.75), "a killcam goes back before the death"),
                (
                    15,
                    &[(70, EF_CORPSE_FRESH)],
                    (77, 0.8),
                    "and plays it again",
                ),
                (16, &[], (153, 0.85), "out of the view"),
                (17, &[], (153, 0.9), "still out of it"),
                (18, &[(70, 0)], back, "back in it"),
                (
                    19,
                    &[(70, EF_CORPSE_FRESH | bit)],
                    (77, 1.0),
                    "his next corpse",
                ),
                (
                    21,
                    &[(70, EF_CORPSE_FRESH)],
                    (77, 1.0),
                    "one he left out of the view",
                ),
            ] {
                // He is drawn up to message 19.
                states.get_mut(&3).unwrap().stepped_ms = msg.min(19) as i32 * 50;
                reset(&mut states, msg, 9, bodies);
                let st = states.get_mut(&70).unwrap();
                let legs = st.tree.legs;
                let at = (legs.anim(), legs.seconds(msg as i32 * 50 + 50));
                assert_eq!(at.0, anim, "{case}");
                assert!((at.1 - seconds).abs() < 1e-5, "{case}: {}", at.1);
                assert_eq!(st.models.body, "german", "{case}");
                // The death clip, as the draw steps it.
                st.tree = clip(153);
                if !bodies.is_empty() {
                    st.stepped_ms = msg as i32 * 50;
                }
            }
            states.remove(&3);
            states.remove(&70);
            reset(&mut states, 22, 9, &[(70, 0)]);
            assert!(states.is_empty(), "nobody drew his client");
        }
    }

    /// To what is left of 400 ms, as the server's does.
    #[test]
    fn a_drawn_crouch_stretches_the_next_blend_off_1_1() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let anims = PlayerAnims::load(&fs).unwrap();
        let (stand, crouch) = (
            anims.wire_of("pb_stand_alert").unwrap(),
            anims.wire_of("pb_crouch_alert").unwrap(),
        );
        // The first `fireweapon` torso anim, which carries its own 30 ms.
        let block = anims.script.event("fireweapon").unwrap();
        let name = &block
            .clauses
            .iter()
            .flat_map(|c| &c.torso)
            .next()
            .unwrap()
            .name;
        let fire = anims.wire_of(name).unwrap();
        let seen = Seen {
            client_num: 0,
            tr_base: Vec3::ZERO,
            eflags: 0,
        };
        let torso_weight = |rules| {
            let (mut legs, mut torso, mut window) = Default::default();
            for (t, l, tr) in [(1000, stand, 0), (2000, crouch, 0), (2100, crouch, fire)] {
                let ch = (&mut legs, &mut torso, &mut window);
                update_channels(ch, &anims, rules, (l, tr), &seen, Times::end_frame(t));
            }
            torso.layers(2150).last().unwrap().weight
        };
        assert!((torso_weight(MoveRules::V1_1) - 1.0).abs() < 1e-6);
        assert!((torso_weight(MoveRules::V1_5) - 50.0 / 300.0).abs() < 1e-3);
    }

    #[test]
    fn constant_light_unpacks_intensity_and_colour_bytes() {
        assert!(constant_light(0, Vec3::ZERO).is_none());
        let l = constant_light(0x32ff_8000, Vec3::X).unwrap();
        assert_eq!(l.intensity, 200.0);
        assert_eq!(l.color, Vec3::new(0.0, 128.0 / 255.0, 1.0));
        assert_eq!(l.origin, Vec3::X);
    }
    use vcod_common::net::msg::{ClientState, EntityState};
    use vcod_common::net::protocol::{CS_LAYOUT_V1, PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};

    /// The live mp_cassino Sherman: `xmodel` 36, configstring 441. On 1.1 `eType` 12 is an event
    /// entity.
    #[test]
    fn a_uo_vehicle_draws_its_xmodel_lit_from_32_up() {
        let p = &PROTOCOL_V22;
        let mut cs = vec![String::new(); 2048];
        cs[441] = "xmodel/mp_vehicle_sherman".into();
        let mut tank = EntityState::null(p);
        let mut set = |name: &str, v: i32| {
            tank.fields[EntityState::field_index(p, name).unwrap()] = v;
        };
        set("eType", 12);
        set("xmodel", 36);
        let clients = BTreeMap::new();
        let want = EntityVisual::Vehicle("mp_vehicle_sherman".into());
        assert_eq!(resolve_visual(&tank, &clients, &cs, p), want);
        let mut wreck = tank.clone();
        wreck.fields[EntityState::field_index(p, "eType").unwrap()] = 13;
        assert_eq!(resolve_visual(&wreck, &clients, &cs, p), want);
        let at = Vec3::new(-274.0, -288.0, -7.875);
        for e in [&tank, &wreck] {
            let etype = e.get(p, EsField::EType);
            assert_eq!(light_origin(etype, e, p, at, at), at + Vec3::Z * 32.0);
        }

        let v1 = &PROTOCOL_V1;
        let mut event = EntityState::null(v1);
        event.fields[EntityState::field_index(v1, "eType").unwrap()] = 12;
        assert_eq!(
            resolve_visual(&event, &clients, &cs, v1),
            EntityVisual::None
        );
    }

    /// Without regard to case; an entity not drawn, or a tag the model lacks, has none.
    #[test]
    fn a_drawn_models_tag_rides_its_frame() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let model = model::load(&fs, "mg42_bipod").unwrap();
        let skel = Skeleton::build(&[&model]);
        let (lp, lr) =
            PoseBuffer::new(&skel).bone_world(&skel, skel.bone_index("tag_flash").unwrap());
        let mut scene = EntityScene::new();
        let (pos, rot) = (Vec3::new(100.0, -20.0, 8.0), angles_quat([10.0, 90.0, 0.0]));
        scene.drawn.insert(
            70,
            Drawn {
                pos,
                rot,
                rig: Rig::Model("mg42_bipod".into()),
            },
        );
        let tag = scene.tag_pose(&fs, 70, "TAG_FLASH").expect("tag_flash");
        assert!(tag.origin.abs_diff_eq(pos + rot * lp, 1e-4), "{tag:?}");
        let want = rot * lr;
        for (got, axis) in tag.axis.iter().zip([Vec3::X, Vec3::Y, Vec3::Z]) {
            assert!(got.abs_diff_eq(want * axis, 1e-5), "{tag:?}");
        }
        assert_eq!(scene.tag_pose(&fs, 70, "tag_nonesuch"), None);
        assert_eq!(scene.tag_pose(&fs, 71, "tag_flash"), None);
    }

    /// `CG_CalcMuzzlePoint`: his last tag in his current frame, the stance point without one, or,
    /// out of the snapshot, where his body last put them.
    #[test]
    fn an_undrawn_shooter_starts_his_rounds_where_his_body_last_did() {
        let anim = |shot| {
            let mut st = body_anim(Skeleton::build(&[]));
            st.shot = shot;
            st
        };
        let tag = |world| {
            Some(ShotPoint {
                tag: Some(Vec3::new(10.0, 0.0, 50.0)),
                world,
            })
        };
        let mut states = HashMap::new();
        states.insert(3, anim(tag(Vec3::new(1.0, 2.0, 3.0))));
        states.insert(
            4,
            anim(Some(ShotPoint {
                tag: None,
                world: Vec3::new(4.0, 5.0, 6.0),
            })),
        );
        states.insert(5, anim(tag(Vec3::new(7.0, 8.0, 9.0))));
        states.insert(6, anim(None));
        states.insert(7, anim(tag(Vec3::ZERO)));
        let run = |p: &'static Cod1Wire| {
            let ent = |num: u32| {
                let mut e = EntityState::null(p);
                e.number = num;
                e.fields[EntityState::field_index(p, "eType").unwrap()] = ET_PLAYER;
                let x = EntityState::field_index(p, "pos.trBase[0]").unwrap();
                e.fields[x] = 100.0f32.to_bits() as i32;
                e
            };
            let snap = Snapshot {
                entities: [3, 4, 7].map(|n| (n, ent(n))).into_iter().collect(),
                ..Snapshot::default()
            };
            let mut out = BuiltScene {
                entity_pos: HashMap::from([(3, Vec3::new(100.0, 0.0, 0.0))]),
                entity_angles: HashMap::from([(3, Vec3::new(0.0, 90.0, 0.0))]),
                ..BuiltScene::default()
            };
            let f = StaleShots {
                snap: &snap,
                p,
                skip_num: 7,
            };
            stale_shot_points(&states, &states.keys().copied().collect(), f, &mut out);
            out.shot_fallbacks
        };
        let f = run(&PROTOCOL_V1);
        assert!(
            (f[&3] - Vec3::new(100.0, 10.0, 50.0)).length() < 1e-4,
            "{f:?}"
        );
        assert_eq!(f[&4], Vec3::new(100.0, 0.0, 60.0));
        assert_eq!(f[&5], Vec3::new(7.0, 8.0, 9.0));
        assert_eq!(f.len(), 3);
        let f = run(&PROTOCOL_V22);
        assert!(!f.contains_key(&5) && f.len() == 2, "{f:?}");
    }

    #[test]
    fn a_snap_view_puts_the_own_body_in_its_place() {
        let p = &PROTOCOL_V1;
        let ent = |num: u32, etype: i32| {
            let mut e = EntityState::null(p);
            e.number = num;
            e.fields[EntityState::field_index(p, "eType").unwrap()] = etype;
            e
        };
        let snap = Snapshot {
            entities: [1, 5, 9].map(|n| (n, ent(n, 2))).into_iter().collect(),
            ..Snapshot::default()
        };
        let order = |v: SnapView| {
            v.entities()
                .map(|(n, e)| (n, e.field_i32(p, "eType")))
                .collect::<Vec<_>>()
        };
        let plain = SnapView {
            snap: &snap,
            own: None,
        };
        assert_eq!(order(plain), [(1, 2), (5, 2), (9, 2)]);
        let own = ent(5, ET_PLAYER);
        let over = SnapView {
            snap: &snap,
            own: Some(&own),
        };
        assert_eq!(order(over), [(1, 2), (5, ET_PLAYER), (9, 2)]);
        assert_eq!(
            over.entity(5).map(|e| e.field_i32(p, "eType")),
            Some(ET_PLAYER)
        );
        let own = ent(3, ET_PLAYER);
        let added = SnapView {
            snap: &snap,
            own: Some(&own),
        };
        assert_eq!(order(added), [(1, 2), (3, ET_PLAYER), (5, 2), (9, 2)]);
        assert!(
            added.entity(3).is_some() && added.entity(9).is_some() && added.entity(4).is_none()
        );
    }

    #[test]
    fn a_held_body_is_posed_for_what_reads_it() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let p = &PROTOCOL_V1;
        let anims = PlayerAnims::load(&fs).unwrap();
        let body = model::load(&fs, "playerbody_american_airborne").unwrap();
        let weapons = vcod_common::weapon_table::from_configstring(&fs, "kar98k_mp");
        let gun = weapons[1].as_ref().unwrap().world_model.as_deref().unwrap();
        let gun = model::load(&fs, gun).unwrap();
        let parts = [(&body, None), (&gun, Some("tag_weapon_right"))];
        let mut st = body_anim(Skeleton::build_grafted(&parts));
        st.models.weapon = Some("gun".into());
        let assembly = st.assembly.clone();
        let skel = &assembly.skeleton;
        let wire = anims.wire_of("pb_stand_alert").unwrap();
        let mut e = EntityState::null(p);
        e.fields[EntityState::field_index(p, "eType").unwrap()] = ET_PLAYER;
        let (mut legs, mut torso, mut window) = Default::default();
        for t in (1000..1500).step_by(16) {
            let at = Times {
                clock_ms: t,
                snapshot_ms: 1000,
            };
            let clocks = (&mut legs, &mut torso, &mut window);
            let wires = (wire, wire);
            update_channels(clocks, &anims, MoveRules::V1_1, wires, &seen(&e, p), at);
        }
        let bent = Controllers {
            origin_trans: Vec3::new(1.0, 2.0, 3.0),
            back_up: [20.0, -30.0, 5.0],
            ..Controllers::default()
        };
        let held = || HeldPose {
            assembly: assembly.clone(),
            legs: wire,
            torso: wire,
            legs_layers: legs.layers(1500),
            torso_layers: torso.layers(1500),
            nodes: torso.node_weights(1500),
            group_pitch: 0.0,
            turret_leaves: None,
            turret_left: None,
            seat_leaves: Vec::new(),
            controllers: Some(bent),
        };
        let bi = skel.bone_index("tag_weapon_right").unwrap();
        let mut clips = HashMap::new();
        let pose = held().pose(&anims, &mut clips, &fs);
        let inputs = PoseInputs {
            anims: &anims,
            legs: wire,
            torso: wire,
            legs_layers: legs.layers(1500),
            torso_layers: torso.layers(1500),
            nodes: torso.node_weights(1500),
            group_pitch: 0.0,
            turret_leaves: None,
            turret_left: None,
            seat_leaves: Vec::new(),
            controllers: Some(bent),
            leaf_times: Vec::new(),
            node_time: false,
            arith: vcod_common::patch::Arith::for_client(),
            binds: None,
        };
        let served = vcod_common::playerpose::pose_player(skel, &inputs, |n| clips[n].clone());
        assert_eq!(pose.records(), served.records(), "the server's sums");
        let want = pose.bone_world(skel, bi);
        let bind = PoseBuffer::drawn(skel).bone_world(skel, bi);
        assert!(want.0.distance(bind.0) > 1.0, "{want:?} {bind:?}");

        let mut scene = EntityScene::new();
        scene.anims = Some(Some(anims));
        st.held = Some(held());
        scene.states.insert(0, st);
        scene.drawn.insert(
            0,
            Drawn {
                pos: Vec3::ZERO,
                rot: Quat::IDENTITY,
                rig: Rig::Player,
            },
        );
        let tag = scene.tag_pose(&fs, 0, "tag_weapon_right").unwrap();
        assert!(tag.origin.abs_diff_eq(want.0, 1e-4), "{tag:?} {want:?}");
        assert!(scene.states[&0].held.is_none());

        let stands = |y: f32| Mat4::from_translation(Vec3::new(300.0, y, 8.0));
        let (flash, _) = pose.bone_world(skel, skel.bone_index("tag_flash").unwrap());
        let flash = |y: f32| Some(stands(y).transform_point3(flash));
        let (head, _) = pose.bone_world(skel, skel.bone_index("bip01 head").unwrap());
        let nobody = Snapshot::default();
        let mut finish = |yaw: f32, needed: &[u32], drawn: Option<f32>| {
            let mut out = BuiltScene::default();
            if let Some(transform) = drawn.map(stands) {
                let st = scene.states.get_mut(&0).unwrap();
                st.held = Some(held());
                st.stand = Some(Stand {
                    transform,
                    stance: Vec3::ZERO,
                });
                out.bodies.push(Body {
                    num: 0,
                    after: 0,
                    transform,
                    light_origin: Vec3::ZERO,
                    live: true,
                    always: false,
                });
            }
            let view = camera::view_proj_from(Vec3::ZERO, yaw, 0.0, 0.0, 80.0, 1.6);
            let frustum = Frustum::from_view_proj(view);
            let needed = needed.iter().copied().collect();
            scene.finish_bodies(&fs, p, (&nobody, -1), Some(&frustum), &needed, &mut out);
            (
                out.muzzles.get(&0).map(|tag| tag.origin),
                out.shot_fallbacks.get(&0).copied(),
                out.heads.get(&0).copied(),
            )
        };
        let behind = std::f32::consts::PI;
        let seen = finish(0.0, &[], Some(10.0));
        assert_eq!(seen.0, flash(10.0), "in view");
        let head = stands(10.0).transform_point3(head);
        assert_eq!(seen.2, Some(head), "the head its icon hangs over");
        let named = finish(behind, &[0], Some(20.0));
        assert_eq!(named.0, flash(20.0), "named, out of view");
        let unseen = finish(behind, &[], Some(30.0));
        assert_eq!(unseen, (None, None, None), "out of view");
        let left = finish(behind, &[0], None);
        assert_eq!(left.1, flash(30.0), "named the frame after he left");
    }

    #[test]
    fn an_entity_is_placed_between_its_two_snapshots() {
        let p = &PROTOCOL_V1;
        let ent = |fields: &[(&str, i32)]| {
            let mut e = EntityState::null(p);
            for &(name, v) in fields {
                e.fields[EntityState::field_index(p, name).unwrap()] = v;
            }
            e
        };
        let bits = |v: f32| v.to_bits() as i32;
        // Rising 40 u/s from z 0 since 1000.
        let mover = ent(&[
            ("eType", 8),
            ("pos.trType", TR_LINEAR_STOP),
            ("pos.trTime", 1000),
            ("pos.trDuration", 10_000),
            ("pos.trDelta[2]", bits(40.0)),
        ]);
        let item = |z: f32, ground: i32| {
            ent(&[
                ("eType", 3),
                ("pos.trBase[2]", bits(z)),
                ("groundEntityNum", ground),
            ])
        };
        // His last cmd ran at `cmd_ms`; 200 u/s along x, 100 degrees a second.
        let player = |x: f32, cmd_ms: i32, eflags: i32| {
            ent(&[
                ("eType", 1),
                ("eFlags", eflags),
                ("pos.trType", TR_LINEAR_STOP),
                ("pos.trTime", cmd_ms),
                ("pos.trDuration", 50),
                ("pos.trBase[0]", bits(x)),
                ("pos.trDelta[0]", bits(200.0)),
                ("apos.trType", TR_LINEAR_STOP),
                ("apos.trTime", cmd_ms),
                ("apos.trDuration", 50),
                ("apos.trDelta[1]", bits(100.0)),
            ])
        };
        let snap = |t: i32, ents: Vec<(u32, EntityState)>| Snapshot {
            server_time: Msec::from_raw(t),
            entities: ents.into_iter().collect(),
            ..Snapshot::default()
        };
        let a = snap(
            2000,
            vec![
                (100, mover.clone()),
                (101, item(40.0, 100)),
                (102, item(40.0, 1022)),
                (5, player(100.0, 1970, 0)),
                (6, player(100.0, 1900, 0)),
                (7, player(0.0, 1970, 0)),
                (8, player(0.0, 1970, EF_TELEPORT_BIT)),
                (9, player(-900.0, 1970, EF_TELEPORT_BIT)),
            ],
        );
        let b = snap(
            2050,
            vec![
                (100, mover),
                (101, item(42.0, 100)),
                (102, item(42.0, 1022)),
                (5, player(110.0, 2020, 0)),
                (6, player(110.0, 2020, 0)),
                (7, player(100.0, 2020, EF_TELEPORT_BIT)),
                (8, player(100.0, 2020, 0)),
                (9, player(100.0, 2020, EF_TELEPORT_BIT)),
                (10, player(100.0, 2020, 0)),
            ],
        );
        let from = LerpFrom {
            snap: SnapView {
                snap: &a,
                own: None,
            },
            movers: SnapshotMovers::from_entities(p, &a.entities),
            to_ms: b.server_time.raw(),
        };
        let at = |n: u32| lerp_pos_angles(n, &b.entities[&n], &from, 0.5, 2025, p);
        assert_eq!(at(101).0.z, 41.0, "40 plus the mover's 1 unit since 2000");
        assert_eq!(at(102).0.z, 40.0, "no mover under it: the older trBase");
        for (n, x, yaw, case) in [
            (5, 111.0, 3.0, "each state 30 ms past its cmd"),
            (6, 113.0, 4.0, "a late cmd carries 50 ms at most"),
            (7, 103.0, 1.5, "the teleport bit set: the newer state alone"),
            (8, 103.0, 1.5, "the teleport bit cleared"),
            (9, -394.0, 3.0, "a kept bit lerps 1000 units"),
            (10, 103.0, 1.5, "new in the snapshot"),
        ] {
            let (pos, angles) = at(n);
            assert!((pos.x - x).abs() < 1e-3, "{case}: {pos}");
            assert!((angles.y - yaw).abs() < 1e-3, "{case}: {angles}");
        }
    }

    /// The left axis is `-right`. A player only yaws.
    #[test]
    fn model_rotation_is_angles_to_axis() {
        for a in [[30.0, 0.0, 0.0], [-20.0, 135.0, 0.0], [715.0, 40.0, 370.0]] {
            let q = model_rotation(ET_CORPSE, Vec3::from(a));
            let axis = vcod_common::pmove::aim::angles_to_axis_msvc(a);
            for (v, want) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().zip(axis) {
                assert!(
                    (q * v).abs_diff_eq(Vec3::from(want), 1e-4),
                    "{a:?}: {:?}",
                    q * v
                );
            }
        }
        assert!((model_rotation(ET_CORPSE, Vec3::new(30.0, 0.0, 0.0)) * Vec3::X).z < 0.0);
        let q = model_rotation(ET_PLAYER, Vec3::new(30.0, 90.0, 10.0));
        assert!((q * Vec3::X).abs_diff_eq(Vec3::Y, 1e-5));
        assert!((q * Vec3::Z).abs_diff_eq(Vec3::Z, 1e-5));
    }

    fn cs_table() -> Vec<String> {
        let mut cs = vec![String::new(); 2048];
        cs[CS_LAYOUT_V1.models() + 5] = "xmodel/playerbody_american_airborne".into();
        cs[CS_LAYOUT_V1.models() + 6] = "xmodel/basehead2".into();
        cs[CS_LAYOUT_V1.models() + 7] = "xmodel/USAirborneHelmet".into();
        cs[CS_LAYOUT_V1.models() + 9] = "xmodel/crate_misc1".into();
        cs[CS_LAYOUT_V1.models() + 10] = "*2".into();
        cs[CS_LAYOUT_V1.tags() + 3] = "tag_helmet".into();
        cs
    }

    fn ent(etype: i32, client_num: i32, index: i32) -> EntityState {
        let p = &PROTOCOL_V1;
        let mut e = EntityState::null(p);
        let put = |e: &mut EntityState, n: &str, v: i32| {
            e.fields[EntityState::field_index(p, n).unwrap()] = v;
        };
        put(&mut e, "eType", etype);
        put(&mut e, "clientNum", client_num);
        put(&mut e, "index", index);
        e
    }

    fn client(modelindex: i32, attach: &[(i32, i32)]) -> ClientState {
        let p = &PROTOCOL_V1;
        let mut c = ClientState::null(p);
        let put = |c: &mut ClientState, n: &str, v: i32| {
            c.fields[ClientState::field_index(p, n).unwrap()] = v;
        };
        put(&mut c, "modelindex", modelindex);
        for (i, &(m, t)) in attach.iter().enumerate() {
            put(&mut c, &format!("attachModelIndex[{i}]"), m);
            put(&mut c, &format!("attachTagIndex[{i}]"), t);
        }
        c
    }

    #[test]
    fn player_resolves_body_and_attachments() {
        let p = &PROTOCOL_V1;
        let cs = cs_table();
        let mut clients = BTreeMap::new();
        clients.insert(4u32, client(5, &[(6, 0), (7, 3)]));
        let v = resolve_visual(&ent(ET_PLAYER, 4, 0), &clients, &cs, p);
        assert_eq!(
            v,
            EntityVisual::Player(BodyModels {
                body: "playerbody_american_airborne".into(),
                attachments: vec![
                    ("basehead2".into(), None),
                    ("USAirborneHelmet".into(), Some("tag_helmet".into())),
                ],
                weapon: None,
            })
        );
        // Corpses resolve through the same clientState.
        assert!(matches!(
            resolve_visual(&ent(ET_CORPSE, 4, 0), &clients, &cs, p),
            EntityVisual::Player(_)
        ));
        // Unknown client -> nothing (never a fallback body).
        assert_eq!(
            resolve_visual(&ent(ET_PLAYER, 9, 0), &clients, &cs, p),
            EntityVisual::None
        );
    }

    #[test]
    fn world_entities_route_by_etype() {
        let p = &PROTOCOL_V1;
        let cs = cs_table();
        let none = BTreeMap::new();
        // A missile draws its weapon's projectile, whatever `index` says.
        let mut grenade = ent(ET_MISSILE, 0, 0);
        grenade.fields[EntityState::field_index(p, "weapon").unwrap()] = 8;
        assert_eq!(
            resolve_visual(&grenade, &none, &cs, p),
            EntityVisual::Missile(8)
        );
        assert_eq!(
            resolve_visual(&ent(ET_MISSILE, 0, 9), &none, &cs, p),
            EntityVisual::None,
            "no weapon, no projectile"
        );
        assert_eq!(
            resolve_visual(&ent(ET_GENERAL, 0, 9), &none, &cs, p),
            EntityVisual::Model("crate_misc1".into())
        );
        assert_eq!(
            resolve_visual(&ent(ET_MOVER, 0, 10), &none, &cs, p),
            EntityVisual::Submodel(2)
        );
        for skip in [
            vcod_common::net::flags::ET_PORTAL,
            vcod_common::net::flags::ET_INVISIBLE,
            vcod_common::net::events::ET_EVENTS,
            vcod_common::net::events::ET_EVENTS + 5,
        ] {
            assert_eq!(
                resolve_visual(&ent(skip, 0, 9), &none, &cs, p),
                EntityVisual::None
            );
        }
        // index 0 = no model.
        assert_eq!(
            resolve_visual(&ent(ET_GENERAL, 0, 0), &none, &cs, p),
            EntityVisual::None
        );
    }

    #[test]
    fn turret_resolves_its_model_and_weapon_unless_nodraw() {
        let p = &PROTOCOL_V1;
        let cs = cs_table();
        let none = BTreeMap::new();
        let mut gun = ent(ET_TURRET, 0, 9);
        gun.fields[EntityState::field_index(p, "weapon").unwrap()] = 16;
        assert_eq!(
            resolve_visual(&gun, &none, &cs, p),
            EntityVisual::Turret {
                model: "crate_misc1".into(),
                weapon: 16
            }
        );
        gun.fields[EntityState::field_index(p, "eFlags").unwrap()] = EF_NODRAW;
        assert_eq!(resolve_visual(&gun, &none, &cs, p), EntityVisual::None);
    }

    /// docs/research/cod11-movers.md, section 14: `solid` 0xffffff.
    #[test]
    fn a_brush_model_resolves_to_its_inline_model_unless_nodraw() {
        let p = &PROTOCOL_V1;
        let cs = cs_table();
        let none = BTreeMap::new();
        let mut slab = ent(ET_SCRIPTMOVER, 0, 9);
        assert_eq!(
            resolve_visual(&slab, &none, &cs, p),
            EntityVisual::Model("crate_misc1".into())
        );
        slab.fields[EntityState::field_index(p, "solid").unwrap()] = SOLID_BMODEL;
        assert_eq!(
            resolve_visual(&slab, &none, &cs, p),
            EntityVisual::Submodel(9)
        );
        slab.fields[EntityState::field_index(p, "eFlags").unwrap()] = EF_NODRAW;
        assert_eq!(resolve_visual(&slab, &none, &cs, p), EntityVisual::None);
    }

    #[test]
    fn item_resolves_to_raw_index_not_cs_models() {
        let p = &PROTOCOL_V1;
        let cs = cs_table();
        let none = BTreeMap::new();
        assert_eq!(
            resolve_visual(&ent(ET_ITEM, 0, 9), &none, &cs, p),
            EntityVisual::Item(9)
        );
        // index 0 = no item.
        assert_eq!(
            resolve_visual(&ent(ET_ITEM, 0, 0), &none, &cs, p),
            EntityVisual::None
        );
        let mut hidden = ent(ET_ITEM, 0, 9);
        hidden.fields[EntityState::field_index(p, "eFlags").unwrap()] = 16 | EF_NODRAW;
        assert_eq!(resolve_visual(&hidden, &none, &cs, p), EntityVisual::None);
    }

    /// `handles` stays parallel to the skeleton's models.
    #[test]
    fn an_assembly_leaves_out_a_failed_attachment_and_needs_its_body() {
        let models = BodyModels {
            body: "body".into(),
            attachments: vec![("head".into(), None), ("helmet".into(), None)],
            weapon: Some("gun".into()),
        };
        let part = |slot| {
            Some((
                Rc::new(Model::rig("x", vec![])),
                ModelHandle::first_map(slot),
            ))
        };
        let mut parts: PartCache = [
            ("body", part(0)),
            ("head", None),
            ("helmet", part(2)),
            ("gun", part(3)),
        ]
        .map(|(name, part)| (name.to_string(), part))
        .into();
        let assembly = assemble(&models, &parts).expect("a failed head");
        assert_eq!(assembly.handles, [0, 2, 3].map(ModelHandle::first_map));
        parts.insert("body".into(), None);
        assert!(assemble(&models, &parts).is_none(), "a failed body");
    }

    /// 0x300058f0.
    #[test]
    fn a_rider_draws_a_weapon_in_the_passengers_seat_only() {
        let seated = EF_IN_VEHICLE_V22;
        assert!(seat_unarmed(seated, 1 << 3 | 1) && seat_unarmed(seated, 2 << 3 | 2));
        assert!(!seat_unarmed(seated, 1 << 3 | 3) && !seat_unarmed(0, 1 << 3 | 1));
    }

    /// cgame 0x30020b8b.
    #[test]
    fn the_own_driver_turns_his_wheel_four_times_the_steer() {
        let p = &PROTOCOL_V22;
        let mut ps = PlayerState::null(p);
        let mut set = |name: &str, v: i32| {
            let i = PlayerState::field_index(p, name).unwrap();
            ps.fields[i] = v;
        };
        set("eFlags", EF_IN_VEHICLE_V22);
        set("vehPos", 1);
        set("viewlocked_entNum", 90);
        assert_eq!(steering_ratio(&ps, 90, p), 4.0);
        assert_eq!(steering_ratio(&ps, 91, p), 0.75);
        let mut sighted = ps.clone();
        sighted.fields[PlayerState::field_index(p, "fWeaponPosFrac").unwrap()] =
            0.5f32.to_bits() as i32;
        assert_eq!(steering_ratio(&sighted, 90, p), 0.75);
        let mut gunner = ps.clone();
        gunner.fields[PlayerState::field_index(p, "vehPos").unwrap()] = 2;
        assert_eq!(steering_ratio(&gunner, 90, p), 0.75);
        // The own gunner's gun follows the view on his vehicle only.
        assert!(own_gunner(&gunner, 90, p) && !own_gunner(&gunner, 91, p));
        assert!(!own_gunner(&ps, 90, p), "the driver");
    }

    mod uo {
        use super::*;

        /// The flamethrower with its fuel tank, which its `worldModel` leaves out; a kar98k names
        /// no pickup model.
        #[test]
        fn an_item_lies_as_its_pickup_model() {
            let Some(fs) = vcod_common::testing::uo_fs() else {
                return;
            };
            let p = &vcod_common::net::protocol::PROTOCOL_V22;
            let names = "flamethrower_mp kar98k_mp";
            let weapons = vcod_common::weapon_table::from_configstring(&fs, names);
            let lies = [1, 2].map(|i| item_model(p, &weapons, &mut HashSet::new(), i).unwrap());
            let kar98k = weapons[2].as_ref().unwrap().world_model.as_deref();
            assert_eq!(lies, ["w_ge_prj_flamethrower_pickup", kar98k.unwrap()]);
        }

        /// The server's hull-only pose (`vehicle::seat::posed_as`) and `BodyPose` controllers, but
        /// for the cgame's steer scale.
        #[test]
        fn a_drawn_rider_is_posed_as_the_server_poses_him() {
            use vcod_common::animtree::PlayerAnims;
            use vcod_common::net::protocol::PROTOCOL_V22;
            use vcod_common::playerpose::{STEER_FULL_CGAME, seat_inputs};
            let Some(fs) = vcod_common::testing::uo_fs() else {
                return;
            };
            let anims = PlayerAnims::load(&fs).expect("the player anims");
            let p = &PROTOCOL_V22;
            let mut skels: HashMap<String, Skeleton> = HashMap::new();
            let mut seats = std::collections::BTreeMap::new();
            let mut worst_at = 0.0f32;
            for tag in ["-uo-jeep", "-uo-tank", "-uo-overheat"] {
                let gs =
                    vcod_common::testing::fixture_gamestate(p, &format!("net/gamestate{tag}.bin"));
                for frame in vcod_common::testing::fixture_frames(
                    p,
                    &format!("net/gamestate{tag}.bin"),
                    &format!("net/snapshots{tag}.bin"),
                ) {
                    let s = &frame.snapshot;
                    for e in s.entities.values() {
                        let eflags = e.field_i32(p, "eFlags");
                        if e.field_i32(p, "eType") != ET_PLAYER || eflags & EF_IN_VEHICLE_V22 == 0 {
                            continue;
                        }
                        let Some(ve) = s.entities.get(&(e.field_i32(p, "otherEntityNum") as u32))
                        else {
                            continue;
                        };
                        let EntityVisual::Vehicle(model) =
                            resolve_visual(ve, &BTreeMap::new(), &gs.configstrings, p)
                        else {
                            continue;
                        };
                        let skel = skels.entry(model.to_string()).or_insert_with(|| {
                            Skeleton::build(&[&model::load(&fs, &model).expect("the vehicle")])
                        });
                        let v3 = |k: &str| {
                            Vec3::new(
                                e.field_f32(p, &format!("{k}[0]")),
                                e.field_f32(p, &format!("{k}[1]")),
                                e.field_f32(p, &format!("{k}[2]")),
                            )
                        };
                        let vv3 = |k: &str| {
                            Vec3::new(
                                ve.field_f32(p, &format!("{k}[0]")),
                                ve.field_f32(p, &format!("{k}[1]")),
                                ve.field_f32(p, &format!("{k}[2]")),
                            )
                        };
                        let fields = VehicleFields::read(ve, p);
                        let v = VehicleFrame::posed(
                            skel,
                            model.into_owned(),
                            (vv3("pos.trBase"), vv3("apos.trBase")),
                            (&fields, &fields, 0.0),
                            |_| {},
                        );
                        let (surf, weapon) = (e.field_i32(p, "surfType"), e.field_i32(p, "weapon"));
                        let Some((at, _, drawn)) = rider_frame(skel, &v, surf, weapon) else {
                            continue;
                        };
                        let seat = vehiclepose::rider_seat(surf);
                        let mut hull = PoseBuffer::new(skel);
                        vehiclepose::apply_hull(&mut hull, skel, &v.pose);
                        let (served_at, r) = vehiclepose::seat_frame(
                            skel,
                            &hull.bone_worlds(skel),
                            (v.pos, v.rot),
                            v.pose.kind,
                            seat,
                        )
                        .expect("the server's seat");
                        let served = BodySeat::new(quat_angles(r), v.pose.kind, seat, fields.steer)
                            .armed(weapon);
                        assert!((at - served_at).length() < 1e-3, "{at} {served_at}");
                        for i in 0..3 {
                            assert!(
                                vcod_common::pmove::aim::angle_subtract(
                                    drawn.angles[i],
                                    served.angles[i]
                                )
                                .abs()
                                    < 1e-3,
                                "{:?} {:?}",
                                drawn.angles,
                                served.angles
                            );
                        }
                        // Retail truncates the origin off the controls the frame started from: a
                        // turning turret carries the gunner up to 5 units (coduo-vehicles.md 11.4).
                        worst_at = worst_at.max((at - v3("pos.trBase")).abs().max_element());

                        let legs = e.field_i32(p, "legsAnim");
                        let input = BodyInput {
                            view: v3("apos.trBase").to_array(),
                            movement_dir: e.field_f32(p, "angles2[1]"),
                            eflags,
                            legs: anims.record(legs),
                            seat_weapon: SeatWeapon::of(
                                v.pose.kind,
                                seat,
                                weapon,
                                served.angles[1],
                            ),
                        };
                        let slope = BodySlope {
                            lean: e.field_f32(p, "leanf"),
                            torso_height: e.field_f32(p, "fTorsoHeight"),
                            torso_pitch: e.field_f32(p, "fTorsoPitch"),
                            waist_pitch: e.field_f32(p, "fWaistPitch"),
                        };
                        let body = vcod_server::game::combat::BodyPose {
                            legs,
                            torso: e.field_i32(p, "torsoAnim"),
                            input,
                            slope,
                            seat: Some(BodySeat {
                                steer_full: STEER_FULL_CGAME,
                                ..served
                            }),
                            es: vcod_server::game::combat::HookEs {
                                seat: Some((v.pose.kind, seat)),
                                weapon,
                                eflags: None,
                            },
                            ci_seat_angles: served.angles,
                            ..Default::default()
                        };
                        let server = body.pose_inputs(&anims, s.server_time.raw());
                        let client = body_controllers(
                            MoveRules::Uo,
                            Some(&drawn),
                            &BodyAngles::default(),
                            &input,
                            &slope,
                        )
                        .expect("a rider's controllers");
                        let c = server.controllers.expect("the server's controllers");
                        let near = |a: [f32; 3], b: [f32; 3]| {
                            a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3)
                        };
                        for (a, b) in [
                            (client.origin, c.origin),
                            (client.pelvis, c.pelvis),
                            (client.back_low, c.back_low),
                            (client.back_mid, c.back_mid),
                            (client.back_up, c.back_up),
                            (client.neck, c.neck),
                            (client.head, c.head),
                        ] {
                            assert!(near(a, b), "{client:?} {c:?}");
                        }
                        let leaves = seat_inputs(&anims, legs, &drawn);
                        // The server's list carries the node a seat change left
                        // after this seat's.
                        match &leaves {
                            Some(l) => assert_eq!(server.seat_leaves.first(), Some(l)),
                            None => {
                                let node = anims.index.node_id(legs);
                                assert!(server.seat_leaves.iter().all(|l| Some(l.0) != node));
                            }
                        }
                        *seats
                            .entry((v.pose.kind, seat, leaves.is_some()))
                            .or_insert(0) += 1;
                    }
                }
            }
            println!(
                "riders by (kind, seat, blended): {seats:?}; origin off retail's by {worst_at}"
            );
            // The jeep's and the tank's gunners, each in his seat blend.
            assert!(seats.contains_key(&(1, 2, true)) && seats.contains_key(&(2, 2, true)));
            assert!(worst_at < 5.0, "{worst_at}");
        }
    }
}
