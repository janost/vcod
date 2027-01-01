//! A CoD2 player's drawn body: its models ([`character`]), the skeleton they
//! graft into, and the pose its `legsAnim`/`torsoAnim` and angles give it,
//! through vcod-common's CoD1 pose code (`animtree`, `animclock`,
//! `playerpose`, `skeleton`) under CoD2's rules.
//! docs/research/cod2-player-anims.md.

pub mod character;
pub mod dobj;

use crate::model::BaseQuats;
use crate::net::EntityState2;
use anyhow::Result;
use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use vcod_common::animclock::{ChannelClock, Flavour, Seen, Times, update_body};
use vcod_common::animtree::PlayerAnims;
use vcod_common::asset_source::AssetSource;
use vcod_common::model::{self, Model};
use vcod_common::net::flags::{
    EF_CROUCH, EF_DEAD, EF_FIRING, EF_MOUNTED_DUCK, EF_MOUNTED_PRONE, EF_MOUNTED_STAND, EF_PRONE,
};
use vcod_common::playerpose::{
    self, BodyAngles, BodyInput, BodySlope, Cod4Arith, Controllers, EF_ADS, LeanDvars, Mantle,
    PoseInputs, Updater,
};
use vcod_common::pmove::MIN_WALK_NORMAL;
use vcod_common::skeleton::{PoseBuffer, SkelBone, Skeleton};
use vcod_common::xanim::{self, XAnim};

pub use character::Character;

/// CoD2's `eFlags` bits the body reads (cod2-player-anims.md 4).
pub mod eflags {
    pub const CROUCH: i32 = 0x4;
    pub const PRONE: i32 = 0x8;
    pub const FIRING: i32 = 0x40;
    /// A gunner's stance: 0x100 prone, 0x200 crouched, both standing.
    pub const MOUNTED: i32 = 0x300;
    pub const MANTLE: i32 = 0x4000;
    pub const DEAD: i32 = 0x20000;
    pub const ADS: i32 = 0x40000;
    /// A corpse whose death anim still plays rather than jumping to its end
    /// (`BG_RunLerpFrameRate`'s `eFlags >> 19 & 1`).
    pub const FRESH_CORPSE: i32 = 0x80000;
}

/// 1.1's fresh-corpse bit, which `animclock` reads (`EF_FRESH_CORPSE`).
const EF_FRESH_CORPSE_V1: i32 = 0x800;

/// CoD2's `eFlags` in 1.1's numbering, the one the shared pose code reads,
/// and the mantle, which 1.1 has no bit for.
pub fn body_flags(e: i32) -> (i32, Mantle) {
    let mut out = 0;
    for (cod2, v1) in [
        (eflags::DEAD, EF_DEAD),
        (eflags::CROUCH, EF_CROUCH),
        (eflags::PRONE, EF_PRONE),
        (eflags::FIRING, EF_FIRING),
        (eflags::ADS, EF_ADS),
        (eflags::FRESH_CORPSE, EF_FRESH_CORPSE_V1),
    ] {
        if e & cod2 != 0 {
            out |= v1;
        }
    }
    out |= match e & eflags::MOUNTED {
        0x100 => EF_MOUNTED_PRONE,
        0x200 => EF_MOUNTED_DUCK,
        0x300 => EF_MOUNTED_STAND,
        _ => 0,
    };
    let mantle = Mantle {
        on: e & eflags::MANTLE != 0,
        alone: e == eflags::MANTLE,
    };
    (out, mantle)
}

/// What a body's pose reads off its entity, already interpolated by the
/// caller: the integration's own input struct, filled from an
/// [`EntityState2`] by [`BodyFrame::from_entity`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BodyFrame {
    pub origin: Vec3,
    /// `apos.trBase`: the view, engine degrees.
    pub angles: [f32; 3],
    /// Wire values, restart toggle (512) included.
    pub legs_anim: i32,
    pub torso_anim: i32,
    /// CoD2's numbering ([`eflags`]).
    pub eflags: i32,
    /// `angles2[1]`, `ps.movementDir` (`BG_PlayerStateToEntityState`).
    pub movement_dir: f32,
    pub lean: f32,
    pub torso_height: f32,
    pub torso_pitch: f32,
    pub waist_pitch: f32,
    /// `clientNum`: a body's clock phase.
    pub client_num: i32,
    /// A drawn body's `eType` 2 ([`PlayerBody::drawn_controls`]).
    pub corpse: bool,
}

impl BodyFrame {
    pub fn from_entity(e: &EntityState2) -> BodyFrame {
        use crate::net::fields::ENTITY_STATE_FIELDS as F;
        BodyFrame {
            origin: Vec3::from(e.origin()),
            angles: e.vec3_at(crate::field!(F, 3 "apos.trBase")),
            legs_anim: e.i32_at(crate::field!(F, "legsAnim")),
            torso_anim: e.i32_at(crate::field!(F, "torsoAnim")),
            eflags: e.i32_at(crate::field!(F, "eFlags")),
            movement_dir: e.f32_at(crate::field!(F, "angles2[1]")),
            lean: e.f32_at(crate::field!(F, "leanf")),
            torso_height: e.f32_at(crate::field!(F, "fTorsoHeight")),
            torso_pitch: e.f32_at(crate::field!(F, "fTorsoPitch")),
            waist_pitch: e.f32_at(crate::field!(F, "fWaistPitch")),
            client_num: e.i32_at(crate::field!(F, "clientNum")),
            corpse: e.i32_at(crate::field!(F, "eType")) == crate::net::events::ET_CORPSE,
        }
    }

    /// Where the body samples the light grid: the origin raised by `fTorsoHeight` and 32 standing,
    /// 20 crouched, 12 prone (`CG_Player`, Mac 0x1e6834; `CG_Corpse`, 0x1e78ea;
    /// cod2-materials.md 9.2).
    pub fn light_origin(&self) -> Vec3 {
        let stance = if self.eflags & eflags::PRONE != 0 {
            12.0
        } else if self.eflags & eflags::CROUCH != 0 {
            20.0
        } else {
            32.0
        };
        self.origin + Vec3::Z * (self.torso_height + stance)
    }

    /// The model's frame: the origin and the view's yaw alone; the legs'
    /// turn off it rides `tag_origin`'s control (cod2-player-anims.md 6).
    /// A corpse lies on its floor by all three angles (cod2-protocol.md 12.5).
    pub fn transform(&self) -> Mat4 {
        let whole = vcod_common::turretpose::angles_quat(self.angles);
        let turn = if self.corpse && (whole * Vec3::Z).z >= MIN_WALK_NORMAL {
            whole
        } else {
            Quat::from_rotation_z(self.angles[1].to_radians())
        };
        Mat4::from_rotation_translation(turn, self.origin)
    }
}

/// The player animtree and script (`animtrees/multiplayer.atr`,
/// `mp/playeranim.script`) and the clips loaded so far, which a pose on any
/// thread loads into. A clone shares the tree and script.
pub struct PlayerAnimSet {
    pub anims: Arc<PlayerAnims>,
    clips: RwLock<Clips>,
}

type Clips = HashMap<String, Option<Arc<XAnim>>>;

impl Clone for PlayerAnimSet {
    fn clone(&self) -> PlayerAnimSet {
        PlayerAnimSet {
            anims: self.anims.clone(),
            clips: RwLock::new(self.clips.read().unwrap_or_else(|e| e.into_inner()).clone()),
        }
    }
}

/// The gun a gunner's body rides, as [`gunner_placement`] reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct GunFrame {
    /// The gun's model (no `xmodel/`) and CS 7 weapon.
    pub model: String,
    pub weapon: String,
    pub origin: Vec3,
    /// Engine degrees.
    pub angles: [f32; 3],
    /// The barrel's `angles2`.
    pub barrel: [f32; 3],
}

/// `CG_Player`'s turret arm (Mac 0x1e6834): the server's `turretpose::place_gunner` for a drawn
/// body, without the client's trace down after it. `rule` is the game's walk of the anim group.
/// `None` when the gun's model, tags or weapon do not load.
pub fn gunner_placement(
    rule: vcod_common::turretpose::GunnerRule,
    set: &PlayerAnimSet,
    fs: &dyn AssetSource,
    f: &BodyFrame,
    gun: &GunFrame,
    tags: (Vec3, Vec3),
    rotate_inc: f32,
) -> Option<vcod_common::turretpose::GunnerPlacement> {
    if f.eflags & eflags::MOUNTED == 0 {
        return None;
    }
    vcod_common::turretpose::place_gunner(
        &set.anims,
        |n| set.clip(fs, n),
        &vcod_common::turretpose::Mount {
            rule,
            legs_anim: f.legs_anim,
            tag_weapon: vcod_common::turretpose::tag_weapon_local(tags.0, tags.1, gun.barrel),
            turret: (gun.origin, vcod_common::turretpose::angles_quat(gun.angles)),
            player_origin: f.origin,
            rotate_inc,
            seconds: 0.0,
        },
    )
}

impl PlayerAnimSet {
    /// The wire's anim array is 1.1's walk over CoD2's tree and script
    /// (cod2-player-anims.md 3).
    pub fn load(fs: &dyn AssetSource) -> Result<PlayerAnimSet> {
        Ok(PlayerAnimSet {
            anims: Arc::new(PlayerAnims::load(fs)?),
            clips: Default::default(),
        })
    }

    /// `xanim/<name>`, loaded once; `None` (warned once) where the paks
    /// carry no such clip.
    pub fn clip(&self, fs: &dyn AssetSource, name: &str) -> Option<Arc<XAnim>> {
        // A poisoned map still holds whole entries.
        let held = self.clips.read().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = held.get(name) {
            return c.clone();
        }
        drop(held);
        let mut clips = self.clips.write().unwrap_or_else(|e| e.into_inner());
        load_clip(&mut clips, fs, name)
    }
}

fn load_clip(cache: &mut Clips, fs: &dyn AssetSource, name: &str) -> Option<Arc<XAnim>> {
    xanim::load_cached(cache, fs, name, "cod2 player anim")
}

/// The parts the rigs have loaded, by model name and whether its hit boxes were dropped
/// (`ignoreCollision`).
pub type RigParts = HashMap<(String, bool), RigPart>;

#[derive(Clone)]
pub struct RigPart {
    model: Arc<Model>,
    /// By the model's bone, [`PlayerRig::base`]'s quat; empty on a drawn part.
    base: Arc<BaseQuats>,
}

/// A character's models and the skeleton they graft into: the body, then
/// each attachment on its tag or, untagged, its root bone's namesake
/// (a head's `j_spine4`, a helmet's `j_head`).
pub struct PlayerRig {
    /// Parallel to the skeleton's models: index 0 the body. An attachment
    /// that failed to load is left out.
    pub models: Vec<(String, Arc<Model>)>,
    pub skeleton: Skeleton,
    /// The skeleton's clip bindings, kept from pose to pose.
    pub binds: vcod_common::skeleton::BindCache,
    /// Each bone's local as `DObjCalcAnim` gives one no clip reaches
    /// ([`dobj::Mat::base`]): `None` a root, else its model's quat shorts
    /// times 1/32767 (the first model holding the bone). Empty on a drawn
    /// CoD2 rig; a CoD4 rig's builder puts its zones' own here.
    pub base: BaseQuats,
    /// The bones a trace reads: each with a hit box, and its parents.
    /// Empty on a drawn rig.
    pub traced: Vec<bool>,
}

impl PlayerRig {
    /// Fails only on the body; a missing attachment is warned and skipped,
    /// one attached with `ignoreCollision` keeps no hit box.
    /// Needs [`crate::model::register`] to have run.
    pub fn assemble(fs: &dyn AssetSource, c: &Character) -> Result<PlayerRig> {
        Self::assemble_with(fs, c, &mut RigParts::new())
    }

    /// [`Self::assemble`] taking each part from `parts` when an earlier
    /// rig loaded it, so the rigs of one body under many weapons share
    /// its meshes instead of each baking its own.
    pub fn assemble_with(
        fs: &dyn AssetSource,
        c: &Character,
        parts: &mut RigParts,
    ) -> Result<PlayerRig> {
        Self::assemble_from(fs, c, parts, false)
    }

    /// [`Self::assemble_with`] over each model's bones alone ([`model::load_bones`]), what the hit
    /// traces read: no `xmodelsurfs`, as the dedicated server reads none (cod2-protocol.md 11.3),
    /// no LOD and no collision mesh.
    pub fn assemble_bones_with(
        fs: &dyn AssetSource,
        c: &Character,
        parts: &mut RigParts,
    ) -> Result<PlayerRig> {
        Self::assemble_from(fs, c, parts, true)
    }

    fn assemble_from(
        fs: &dyn AssetSource,
        c: &Character,
        parts: &mut RigParts,
        bones_only: bool,
    ) -> Result<PlayerRig> {
        let mut part = |name: &str, no_hits: bool| -> Result<RigPart> {
            if let Some(p) = parts.get(&(name.to_string(), no_hits)) {
                return Ok(p.clone());
            }
            let (mut m, base) = if bones_only {
                let (bones, base) = bones_and_base(fs, name)?;
                let m = Model {
                    name: name.to_string(),
                    bones,
                    lods: Vec::new(),
                    collision: Vec::new(),
                };
                (m, base)
            } else {
                let held = parts.values().map(|p| p.model.mesh_bytes()).sum();
                (model::load_within(fs, name, held)?, Vec::new())
            };
            if no_hits {
                for b in &mut m.bones {
                    b.hit_mins = glam::Vec3::ZERO;
                    b.hit_maxs = glam::Vec3::ZERO;
                }
            }
            let p = RigPart {
                model: Arc::new(m),
                base: Arc::new(base),
            };
            parts.insert((name.to_string(), no_hits), p.clone());
            Ok(p)
        };
        let body = part(&c.body, false)?;
        let mut models = vec![(c.body.clone(), body.model)];
        let mut bases = vec![body.base];
        let mut tags = vec![None];
        for (i, (name, tag)) in c.attachments.iter().enumerate() {
            match part(name, c.ignore_collision >> i & 1 != 0) {
                Ok(p) => {
                    models.push((name.clone(), p.model));
                    bases.push(p.base);
                    tags.push(tag.clone());
                }
                Err(e) => log::warn!("cod2 player part '{name}': {e:#}, drawing without it"),
            }
        }
        let refs: Vec<(&Model, Option<&str>)> = models
            .iter()
            .zip(&tags)
            .map(|((_, m), t)| (m.as_ref(), t.as_deref()))
            .collect();
        let skeleton = Skeleton::build_grafted(&refs);
        let (base, traced) = match bones_only {
            true => (merged_base(&bases, &skeleton), traced(skeleton.bones())),
            false => Default::default(),
        };
        Ok(PlayerRig {
            models,
            skeleton,
            binds: Default::default(),
            base,
            traced,
        })
    }
}

/// `name`'s bones, and by bone its quat for [`PlayerRig::base`]: a model without v20 parts (a
/// decoded one, a v14) gives its unit bind quats.
fn bones_and_base(fs: &dyn AssetSource, name: &str) -> Result<(Vec<model::Bone>, BaseQuats)> {
    crate::model::bones_and_quats(fs, name).or_else(|_| {
        let bones = model::load_bones(fs, name)?;
        let quat = |b: &model::Bone| (b.parent >= 0).then(|| b.local_rot.to_array());
        let base = bones.iter().map(quat).collect();
        Ok((bones, base))
    })
}

/// [`PlayerRig::base`] off each model's.
fn merged_base(bases: &[Arc<BaseQuats>], skel: &Skeleton) -> BaseQuats {
    let mut out: Vec<Option<Option<[f32; 4]>>> = vec![None; skel.bones().len()];
    for (m, base) in bases.iter().enumerate() {
        for (&si, q) in skel.model_map(m).iter().zip(base.iter()) {
            out[si].get_or_insert(*q);
        }
    }
    out.into_iter().map(Option::flatten).collect()
}

/// [`PlayerRig::traced`].
fn traced(bones: &[SkelBone]) -> Vec<bool> {
    let mut traced = vec![false; bones.len()];
    for (i, _) in bones.iter().enumerate().filter(|(_, b)| b.has_hit_box()) {
        let mut j = i as i32;
        while let Ok(p) = usize::try_from(j) {
            traced[p] = true;
            j = bones[p].parent;
        }
    }
    traced
}

/// One body's state across frames: the cgame's two lerp frames, the
/// swung angles and the eased controls (`clientInfo_t`).
#[derive(Clone, Default)]
pub struct PlayerBody {
    legs: ChannelClock,
    torso: ChannelClock,
    /// The stance-change window (`ci+0x4ac`, 400 ms; Mac 0x183492).
    window_ms: i32,
    angles: BodyAngles,
    /// The `eFlags` teleport bit [`Self::enter`] last saw.
    pub teleport: Option<i32>,
    controls: Controllers,
    /// The turret group a gunner's placement last weighted and its rows, which stay with the clips
    /// they blend: a release fades out on them (cod4-player-anims.md 6.2).
    pub turret: Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
    /// The group he played before [`Self::turret`]'s, which fades out on its own rows.
    pub turret_left: Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
    /// A CoD4 body's lean dvars: its controls are CoD4's
    /// ([`Controllers::cod4`]); `None` poses CoD2's.
    pub cod4_lean: Option<LeanDvars>,
    /// Whose 1.7 arithmetic a CoD4 body's folds and eases follow: the
    /// server's hit poses take `cod4_lnxded`'s, the drawn bodies
    /// `iw3mp.exe`'s.
    pub cod4_arith: Cod4Arith,
}

impl PlayerBody {
    /// `CG_ResetPlayerEntity` (Mac 0x1e62e4, 1.7 0x445700) on a player's first drawn frame, and on
    /// CoD2 where his teleport bit flips (cod4-player-anims.md 6.1); a dead one is left alone.
    pub fn enter(&mut self, f: &BodyFrame) {
        let bit = f.eflags & crate::net::flags::EF_TELEPORT_BIT;
        let last = self.teleport.replace(bit);
        let resets = last.is_none() || self.cod4_lean.is_none() && last != Some(bit);
        if resets && f.eflags & eflags::DEAD == 0 && !f.corpse {
            self.legs = ChannelClock::default();
            self.torso = ChannelClock::default();
            (self.turret, self.turret_left) = (None, None);
            self.angles.face(f.angles);
        }
    }

    /// A placement's group and its rows. It clears and sets the children of this group alone
    /// (`CG_Player`, cod2-turrets.md 15), so the one he leaves keeps its own.
    pub fn place_turret(&mut self, node: usize, rows: Vec<vcod_common::turretpose::TurretRow>) {
        let old = self.turret.replace((node, rows)).filter(|t| t.0 != node);
        if old.is_some() {
            self.turret_left = old;
        }
    }

    /// Steps the body one frame to `at.clock_ms`, `frametime_ms` after the last, in
    /// `BG_PlayerAnimation`'s order (Mac 0x183ef2; the controls `BG_Player_DoControllers`,
    /// 0x182b82). `f` is lerped to that time, `tr_base` the newest state's `pos.trBase`.
    pub fn advance(
        &mut self,
        anims: &PlayerAnims,
        f: &BodyFrame,
        tr_base: Vec3,
        at: Times,
        frametime_ms: i32,
        swing_speed: f32,
    ) {
        self.animate_at(anims, f, tr_base, at, frametime_ms, swing_speed);
        self.ease_controls(anims, f, frametime_ms);
    }

    /// [`Self::advance`] without the controls: what the server's `ClientEndFrame` runs each frame
    /// (lnxded 0x80dbdbc). Its controls ease only when a trace builds the skeleton
    /// ([`Self::ease_controls`]).
    pub fn animate(
        &mut self,
        anims: &PlayerAnims,
        f: &BodyFrame,
        at: Times,
        frametime_ms: i32,
        swing_speed: f32,
    ) {
        self.animate_at(anims, f, f.origin, at, frametime_ms, swing_speed);
    }

    fn animate_at(
        &mut self,
        anims: &PlayerAnims,
        f: &BodyFrame,
        tr_base: Vec3,
        at: Times,
        frametime_ms: i32,
        swing_speed: f32,
    ) {
        let (flags, _) = body_flags(f.eflags);
        let seen = Seen {
            client_num: f.client_num,
            tr_base,
            eflags: flags,
        };
        let flavour = match self.cod4_lean {
            Some(_) => Flavour::Cod4,
            None => Flavour::Cod2,
        };
        update_body(
            (&mut self.legs, &mut self.torso),
            anims,
            (f.legs_anim, f.torso_anim),
            &seen,
            at,
            flavour,
            &mut self.window_ms,
        );
        let input = Self::input(anims, f);
        let (_, mantle) = body_flags(f.eflags);
        let updater = match self.cod4_lean {
            Some(_) => Updater::Cod4 {
                mantle,
                arith: self.cod4_arith,
            },
            None => Updater::Cod2(mantle),
        };
        self.angles
            .step_by(updater, &input, frametime_ms, swing_speed);
        self.angles.update_conditions(&input);
    }

    /// The `MOVETYPE` pmove's anim script wrote (`BG_AnimScriptAnimation`, lnxded 0x80d958f), off
    /// the legs record. Call it ahead of `animate`: the end frame finds it before its angle updater
    /// (0x80daa7a, 0x80dab05) and its own write (0x80db296; cod2-player-anims.md 5).
    pub fn script_movetype(&mut self, anims: &PlayerAnims, f: &BodyFrame) {
        let legs = anims.record(f.legs_anim);
        if legs.movetypes != 0 {
            self.angles.movetype = legs.movetypes;
        }
    }

    /// `BG_Player_DoControllers` (lnxded 0x80dbc70): the controls eased
    /// `frametime_ms` toward the targets the swung angles and `f` give.
    pub fn ease_controls(&mut self, anims: &PlayerAnims, f: &BodyFrame, frametime_ms: i32) {
        let input = Self::input(anims, f);
        let slope = BodySlope {
            lean: f.lean,
            torso_height: f.torso_height,
            torso_pitch: f.torso_pitch,
            waist_pitch: f.waist_pitch,
        };
        let target = match &self.cod4_lean {
            Some(lean) => Controllers::cod4(&self.angles, &input, &slope, lean, self.cod4_arith),
            None => Controllers::cod2(&self.angles, &input, &slope),
        };
        // `cod4_lnxded` eases on the x87 stack; `iw3mp.exe` (0x407288)
        // stores its step as a float, as 1.5 and UO do.
        match (self.cod4_lean, self.cod4_arith) {
            (Some(_), Cod4Arith::Server) => self.controls.ease_toward_cod4(&target, frametime_ms),
            _ => self.controls.ease_toward(&target, frametime_ms),
        }
    }

    fn input(anims: &PlayerAnims, f: &BodyFrame) -> BodyInput {
        BodyInput {
            view: f.angles,
            movement_dir: f.movement_dir,
            eflags: body_flags(f.eflags).0,
            legs: anims.record(f.legs_anim),
            seat_weapon: Default::default(),
        }
    }

    /// Holds the clips still over `ms` the body was out of the snapshot.
    pub fn pause(&mut self, ms: i32) {
        self.legs.pause(ms);
        self.torso.pause(ms);
    }

    pub fn controls(&self) -> &Controllers {
        &self.controls
    }

    /// The controls that turn the pose. The cgame runs none for a corpse (`CG_DObjCalcPose`, Mac
    /// 0x16403c; `iw3mp.exe` 0x446d40; cod2-player-anims.md 6).
    pub fn drawn_controls(&self, f: &BodyFrame) -> Option<Controllers> {
        (!f.corpse).then_some(self.controls)
    }

    /// Reads both channels' weights `ms` ahead of their node times
    /// ([`ChannelClock::set_weight_lead`]): 1.7's server bodies.
    pub fn set_weight_lead(&mut self, ms: i32) {
        self.legs.set_weight_lead(ms);
        self.torso.set_weight_lead(ms);
    }

    /// Takes the controls an ease of a copy of this body left.
    pub fn set_controls(&mut self, controls: Controllers) {
        self.controls = controls;
    }

    /// The drawn pose at `now_ms`. It keeps no 1.5/UO engine records.
    pub fn pose(
        &self,
        rig: &PlayerRig,
        set: &PlayerAnimSet,
        fs: &dyn AssetSource,
        f: &BodyFrame,
        now_ms: i32,
    ) -> PoseBuffer {
        self.pose_in(rig, set, fs, f, now_ms, false)
    }

    /// [`Self::pose`], each clip sampled at its node time when `node_time`
    /// (the server's tree, stepped a frame at a time: `G_RunFrame`'s
    /// lnxded 0x80920d0 over every entity's DObj).
    pub fn pose_in(
        &self,
        rig: &PlayerRig,
        set: &PlayerAnimSet,
        fs: &dyn AssetSource,
        f: &BodyFrame,
        now_ms: i32,
        node_time: bool,
    ) -> PoseBuffer {
        let inputs = PoseInputs {
            anims: &set.anims,
            legs: f.legs_anim,
            torso: f.torso_anim,
            legs_layers: self.legs.layers(now_ms),
            torso_layers: self.torso.layers(now_ms),
            nodes: self.torso.node_weights(now_ms),
            group_pitch: f.torso_pitch,
            turret_leaves: self.turret.as_ref().map(|(n, rows)| (*n, rows.as_slice())),
            turret_left: (self.turret_left.as_ref()).map(|(n, rows)| (*n, rows.as_slice())),
            seat_leaves: Vec::new(),
            controllers: self.drawn_controls(f),
            leaf_times: Vec::new(),
            node_time,
            arith: vcod_common::patch::Arith::Stored,
            binds: Some(&rig.binds),
        };
        playerpose::pose_player_drawn(&rig.skeleton, &inputs, |name| set.clip(fs, name))
    }

    /// The tree [`Self::pose_in`] blends at `now_ms`, unsampled: each clip at its node time when
    /// `node_time` (the server's), else off its seconds (a drawn body's, stepped by the frame).
    pub fn leaves(
        &self,
        set: &PlayerAnimSet,
        fs: &dyn AssetSource,
        f: &BodyFrame,
        now_ms: i32,
        node_time: bool,
    ) -> Option<[(f32, Vec<playerpose::LeafTree>); 2]> {
        let inputs = PoseInputs {
            anims: &set.anims,
            legs: f.legs_anim,
            torso: f.torso_anim,
            legs_layers: self.legs.layers(now_ms),
            torso_layers: self.torso.layers(now_ms),
            nodes: self.torso.node_weights(now_ms),
            group_pitch: f.torso_pitch,
            turret_leaves: self.turret.as_ref().map(|(n, rows)| (*n, rows.as_slice())),
            turret_left: (self.turret_left.as_ref()).map(|(n, rows)| (*n, rows.as_slice())),
            seat_leaves: Vec::new(),
            controllers: None,
            leaf_times: Vec::new(),
            node_time,
            arith: vcod_common::patch::Arith::Stored,
            binds: None,
        };
        playerpose::player_leaves(&inputs, |name| set.clip(fs, name))
    }

    /// The bones as `cod2_lnxded` builds them for traces and tags (`G_DObjCalcPose`, 0x811e3c0;
    /// [`dobj`]). With `traced`, only [`PlayerRig::traced`]'s bones, the rest zero: a bone's words
    /// do not depend on the ones it does not descend from. `None` where a clip is missing.
    pub fn dobj_mats(
        &self,
        rig: &PlayerRig,
        set: &PlayerAnimSet,
        fs: &dyn AssetSource,
        f: &BodyFrame,
        now_ms: i32,
        traced: bool,
    ) -> Option<Vec<dobj::Mat>> {
        let need = traced.then_some(rig.traced.as_slice());
        let channels = self.leaves(set, fs, f, now_ms, true)?;
        let skel = &rig.skeleton;
        let mut held = Vec::new();
        for (_, nodes) in &channels {
            for l in nodes.iter().flat_map(playerpose::LeafTree::leaves) {
                let clip = set.clip(fs, &l.clip)?;
                let remap = rig.binds.bind(skel, &clip);
                held.push((clip, remap));
            }
        }
        let mut held = held.iter();
        let nodes = channels
            .iter()
            .map(|(weight, nodes)| dobj::Tree::Node {
                weight: *weight,
                children: nodes
                    .iter()
                    .map(|n| {
                        n.map(&mut |l| {
                            let (clip, remap) = held.next().expect("a clip a leaf");
                            dobj::Tree::Leaf {
                                clip,
                                remap: remap.slots(),
                                time: l.time,
                                weight: l.weight,
                            }
                        })
                    })
                    .collect(),
            })
            .collect();
        let root = dobj::Tree::Node {
            weight: 1.0,
            children: vec![dobj::Tree::Node {
                weight: 1.0,
                children: nodes,
            }],
        };
        let n = skel.bones().len();
        let (mats, reached) = dobj::calc(&root, n, need);
        let mut locals: Vec<dobj::Mat> = mats
            .into_iter()
            .zip(reached)
            .zip(&rig.base)
            .map(|((m, r), b)| if r { m } else { dobj::Mat::base(*b) })
            .collect();
        let mut control = vec![false; n];
        // `BG_Player_DoControllers` (lnxded 0x80dbc70): `clientInfo_t` +0x3fc in the table's order
        // (0x8184ca8), then `tag_origin`'s local tag.
        let c = &self.controls;
        for (name, angles) in [
            ("back_low", c.back_low),
            ("back_mid", c.back_mid),
            ("back_up", c.back_up),
            ("neck", c.neck),
            ("head", c.head),
            ("pelvis", c.pelvis),
        ] {
            if let Some(b) = skel.bone_index(name) {
                locals[b] = dobj::tag(angles, [0.0; 3]);
                control[b] = true;
            }
        }
        if let Some(b) = skel.bone_index("tag_origin") {
            locals[b] = dobj::tag(c.origin, c.origin_trans.to_array());
        }
        Some(dobj::build(skel, &locals, &control, need))
    }
}

/// One drawn player: each model of its rig with its skin matrices
/// (`PoseBuffer::skin_matrices`), under one model-to-world transform. What
/// the renderer's dynamic model path takes, model by model.
pub struct PosedPlayer {
    pub transform: Mat4,
    /// Model name (no `xmodel/`) and its bones' skin matrices.
    pub models: Vec<(String, Vec<Mat4>)>,
}

/// `worlds` are the bones in the body's frame, under `f`'s transform.
pub fn posed(rig: &PlayerRig, worlds: &[(Vec3, Quat)], f: &BodyFrame) -> PosedPlayer {
    PosedPlayer {
        transform: f.transform(),
        models: rig
            .models
            .iter()
            .enumerate()
            .map(|(i, (name, _))| (name.clone(), rig.skeleton.skin_matrices(worlds, i)))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reset_ends_the_clips_a_player_had() {
        use crate::net::flags::EF_TELEPORT_BIT as BIT;
        let cod4 = PlayerBody {
            cod4_lean: Some(LeanDvars::default()),
            ..PlayerBody::default()
        };
        let mut bodies = [PlayerBody::default(), cod4];
        for (k, eflags, corpse, reset, case) in [
            (0, 0, false, true, "first drawn"),
            (0, 0, false, false, "still there"),
            (0, BIT, false, true, "teleported"),
            (0, eflags::DEAD, false, false, "dead"),
            (0, BIT, true, false, "a corpse, which took his clips over"),
            (1, 0, false, true, "first drawn on CoD4"),
            (1, BIT, false, false, "teleported on CoD4"),
        ] {
            let body = &mut bodies[k];
            body.legs = ChannelClock::started(77, 0);
            body.torso = ChannelClock::started(78, 0);
            body.angles = BodyAngles::default();
            body.turret = Some((53, vec![(1.0, vec![(207, 1.0)])]));
            body.enter(&BodyFrame {
                eflags,
                corpse,
                angles: [0.0, 90.0, 0.0],
                ..Default::default()
            });
            let left = (body.legs.anim(), body.torso.anim(), body.angles.legs_yaw);
            let want = if reset { (0, 0, 90.0) } else { (77, 78, 0.0) };
            assert_eq!(left, want, "{case}");
            assert_eq!(body.turret.is_none(), reset, "a gunner's rows, {case}");
        }
    }

    #[test]
    fn cod2_flags_map_onto_the_shared_numbering() {
        let (f, m) = body_flags(eflags::CROUCH | eflags::FIRING | eflags::ADS);
        assert_eq!(f, EF_CROUCH | EF_FIRING | EF_ADS);
        assert_eq!(m, Mantle::default());
        let (f, _) = body_flags(eflags::DEAD | eflags::FRESH_CORPSE | eflags::PRONE);
        assert_eq!(f, EF_DEAD | EF_FRESH_CORPSE_V1 | EF_PRONE);
        assert_eq!(body_flags(0x100).0, EF_MOUNTED_PRONE);
        assert_eq!(body_flags(0x200).0, EF_MOUNTED_DUCK);
        assert_eq!(body_flags(0x300).0, EF_MOUNTED_STAND);
        assert_eq!(
            body_flags(eflags::MANTLE).1,
            Mantle {
                on: true,
                alone: true
            }
        );
        assert_eq!(
            body_flags(eflags::MANTLE | eflags::CROUCH).1,
            Mantle {
                on: true,
                alone: false
            }
        );
    }
}
