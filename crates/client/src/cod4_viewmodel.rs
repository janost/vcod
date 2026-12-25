//! The CoD4 view weapon, renderer-free: the hands and gun the drawn
//! playerstate holds, their tree's goal weights set off `weapAnim` and
//! `fWeaponPosFrac` as the 1.7 cgame's `WeaponRunXModelAnims` sets them,
//! the tree sampled and the skeleton composed as `iw3mp.exe` does
//! (cod4-player-anims.md 12), and the gun's place off the view (lean, the
//! move offsets, idle drift, bob and sway) as `CG_AddViewWeapon` computes
//! it. docs/research/cod4-client-view.md 4.
//!
//! [`ViewDef`] is what a zone gives a weapon (built at load, the zones
//! dropped after); [`Cod4View`] holds the rigs and the state the frames
//! step. The damage kick, the gun recoil and the landing dip come in on
//! [`ViewPs`] (`play::cod4_kick`). The gun is the `gunModel[]` slot
//! `weaponmodels[]` names (the camo), its `hideTags` surfaces left out;
//! the launcher's rocket and the melee's knife graft on, and Sleight of
//! Hand and Double Tap speed the clips they start (cod4-client-view.md
//! 4.7).

use glam::{Mat3, Quat, Vec3};
use std::collections::HashMap;
use std::sync::Arc;
use vcod_cod4::xanimcalc::Parts;
use vcod_cod4::xanimtree::{Clock, FlatTree};
use vcod_common::fguard::clamp;
use vcod_common::model::Model;
use vcod_common::playerpose::Cod4Arith;
use vcod_common::{skeleton, xanim::XAnim};

use crate::cod2_viewmodel::ViewFrame;
use crate::cod4_fly::WeaponModels;
use crate::play::cod4_players::WeaponTags;
use crate::renderer::VmDraw;
use crate::viewmodel::ViewModels;

// `pm_type`s: a spectator and the intermission draw no view weapon
// (`CG_AddViewWeapon`), from `PM_DEAD` on its anims reset
// (`CG_UpdateViewWeaponAnim`). On a turret (`EF_TURRET`) there is no view
// weapon.
use vcod_cod4::net::flags::{
    EF_CROUCH, EF_PRONE, EF_TURRET, PM_DEAD, PM_INTERMISSION, PM_SPECTATOR,
};
/// `pm_flags`: the sight is up; sprinting.
pub(crate) const PMF_SIGHT: u32 = 0x10;
const PMF_SPRINT: u32 = 0x8000;
/// `weapFlags`: the off hand's weapon is out (`BG_GetViewmodelWeaponIndex`).
const WF_OFFHAND: u32 = 2;
/// `weaponstate` reloading. The cgame's night vision states (25, 26) are
/// left out: 1.7 MP never enters them (cod4-combat.md 10.2.3.1).
const WEAPON_RELOADING: u32 = 7;
/// `weapAnim`'s restart toggle.
const ANIM_TOGGLEBIT: u32 = 0x200;
/// The view tree's main clips under its root (0); the sight's two follow
/// at 31 and 32 (`CG_CreateWeaponViewModelXAnim`, iw3mp.exe 0x4541d0).
const MAIN: std::ops::RangeInclusive<usize> = 1..=30;
const IDLE: usize = 1;
const EMPTY_IDLE: usize = 2;
const ADS_UP: usize = 31;
const ADS_DOWN: usize = 32;

/// `cg_fov`, `cg_fovScale` and `cg_fovMin`'s defaults (iw3mp.exe
/// 0x43ad70, 0x43adca, 0x43ae2c); `cg_gun_x/y/z` default 0 (0x43beb7..).
pub const CG_FOV: f32 = 65.0;
const CG_FOV_SCALE: f32 = 1.0;
const CG_FOV_MIN: f32 = 10.0;

/// `bg_bobAmplitude*`' defaults (iw3mp.exe 0x40a0bd-0x40a24c), horizontal
/// then vertical.
const BOB_STANDING: [f32; 2] = [0.007, 0.007];
const BOB_DUCKED: [f32; 2] = [0.0075, 0.0075];
const BOB_PRONE: [f32; 2] = [0.02, 0.005];
const BOB_SPRINTING: [f32; 2] = [0.02, 0.014];

/// The drawn playerstate's fields the view weapon reads: the newer
/// snapshot's, `fWeaponPosFrac`, the velocity and `leanf` lerped as
/// `CG_InterpolatePlayerState` lerps them, the view angles the scene's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewPs {
    pub client_num: u32,
    pub pm_type: u32,
    pub pm_flags: u32,
    pub eflags: u32,
    pub weap_flags: u32,
    pub weapon: u32,
    pub off_hand: u32,
    pub weap_anim: u32,
    pub weaponstate: u32,
    pub weapon_time: i32,
    pub pos_frac: f32,
    pub bob_cycle: u32,
    pub xyspeed: f32,
    pub speed: f32,
    pub view_height_target: i32,
    pub view_height_current: f32,
    pub leanf: f32,
    pub viewmodel_index: u32,
    /// `ps.viewangles`, which the gun hangs on: pitch, yaw, roll.
    pub angles: Vec3,
    /// The camera's, which it draws in (cod4-client-view.md 17).
    pub drawn_angles: Vec3,
    pub ammoclip: [i32; 128],
    /// `weaponmodels[]`: each weapon's `gunModel[]` slot, the camo
    /// `giveWeapon` gave it.
    pub weapon_models: [u8; 128],
    /// What the crosshair reads (`cod4_crosshair`): `aimSpreadScale`
    /// (0..255), `perks`, `grenadeTimeLeft`, `spreadOverride` and its
    /// state.
    pub aim_spread_scale: f32,
    pub perks: u32,
    pub grenade_time_left: i32,
    pub spread_override: i32,
    pub spread_override_state: i32,
    /// The feet (`ps.origin`) and `otherFlags` (2 following, 4 our own
    /// view): what the grenade indicator measures from (cod4-hud.md 21).
    pub origin: Vec3,
    pub other_flags: u32,
    /// The gun spring's pitch and yaw, the landing (`landChange`, ms
    /// since), and the damage kick with its ms since the hit
    /// (`play::cod4_kick`, cod4-client-view.md 14).
    pub gun_kick: [f32; 2],
    pub land: (f32, i32),
    pub damage: Option<(crate::play::cod4_kick::DamageKick, i32)>,
    /// `viewlocked` and `viewlocked_entNum`: the turret a gunner is
    /// locked to (1023 none).
    pub viewlocked: u32,
    pub viewlocked_ent: u32,
    /// The gun's forward in the view's frame (forward, left, up) while a
    /// sight's lerp turns it off the view, the frame's view weapon's
    /// (`CalculateWeaponPosition_SaveOffsetAngles`); `None`
    /// when `cg.gunPitch` and `gunYaw` are the view's.
    pub gun_dir: Option<[f32; 3]>,
    /// How long the crosshair has been on the player it names, as of its
    /// last sighting (`cod4_crosshair::CrosshairTarget::seen`), ms.
    pub name_seen: i32,
}

impl Default for ViewPs {
    fn default() -> Self {
        ViewPs {
            client_num: 0,
            pm_type: PM_SPECTATOR,
            pm_flags: 0,
            eflags: 0,
            weap_flags: 0,
            weapon: 0,
            off_hand: 0,
            weap_anim: 0,
            weaponstate: 0,
            weapon_time: 0,
            pos_frac: 0.0,
            bob_cycle: 0,
            xyspeed: 0.0,
            speed: 190.0,
            view_height_target: 60,
            view_height_current: 60.0,
            leanf: 0.0,
            viewmodel_index: 0,
            angles: Vec3::ZERO,
            drawn_angles: Vec3::ZERO,
            ammoclip: [0; 128],
            weapon_models: [0; 128],
            aim_spread_scale: 0.0,
            perks: 0,
            grenade_time_left: 0,
            spread_override: 0,
            spread_override_state: 0,
            origin: Vec3::ZERO,
            other_flags: 0,
            gun_kick: [0.0; 2],
            land: (0.0, i32::MAX),
            damage: None,
            viewlocked: 0,
            viewlocked_ent: 1023,
            gun_dir: None,
            name_seen: 0,
        }
    }
}

impl ViewPs {
    /// `BG_GetViewmodelWeaponIndex`: the off hand's weapon under
    /// `weapFlags` 2, else `ps.weapon`.
    pub fn view_weapon(&self) -> u32 {
        if self.weap_flags & WF_OFFHAND != 0 {
            self.off_hand
        } else {
            self.weapon
        }
    }

    /// The view weapon's `gunModel[]` slot (`iw3mp.exe` 0x456fa6).
    pub fn camo(&self) -> usize {
        let w = self.view_weapon() as usize;
        self.weapon_models.get(w).map_or(0, |&m| usize::from(m))
    }

    /// The rocket test (`iw3mp.exe` 0x4548b0) for a launcher with a
    /// `rocketModel`: a round in the clip (`clip`, `ps.weapon`'s), or a
    /// reload past `reloadShowRocketTime` (cod4-client-view.md 4.7).
    fn shows_rocket(&self, n: &ViewNumbers, clip: Option<i32>) -> bool {
        let reloading = (WEAPON_RELOADING..=11).contains(&self.weaponstate);
        clip.is_some_and(|c| c != 0)
            || reloading && n.reload_time - self.weapon_time > n.reload_show_rocket_time
    }

    /// `CG_AddViewWeapon`'s test: a body's own view, not a spectator's,
    /// the intermission's or a turret gunner's.
    pub fn draws_gun(&self) -> bool {
        !matches!(self.pm_type, PM_SPECTATOR | PM_INTERMISSION) && self.eflags & EF_TURRET == 0
    }
}

/// `WeaponDef`'s fields the view weapon reads (`Weapon`'s accessors,
/// cod4-client-view.md 4.1).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewNumbers {
    pub aim_down_sight: bool,
    pub overlay_reticle: bool,
    /// `adsOverlayShader` (+1072) set: with `overlay_reticle`, what makes
    /// `CG_GetWeapReticleZoom` look at the sight at all.
    pub overlay_material: bool,
    pub ads_zoom_fov: f32,
    pub ads_zoom_in_frac: f32,
    pub ads_zoom_out_frac: f32,
    pub ads_bob_factor: f32,
    pub ads_aim_pitch: f32,
    pub position_reload_trans_time: i32,
    /// Stand, ducked, prone: the move offset, the move turn, the stance
    /// offset (ducked and prone only), each move's and turn's min speed.
    pub move_ofs: [[f32; 3]; 3],
    pub move_rot: [[f32; 3]; 3],
    pub stance_ofs: [[f32; 3]; 3],
    pub move_min_speed: [f32; 3],
    pub rot_min_speed: [f32; 3],
    /// `posMoveRate`, `posProneMoveRate`, `posRotRate`,
    /// `posProneRotRate`.
    pub move_rate: [f32; 2],
    pub rot_rate: [f32; 2],
    /// Ads then hip idle amount and speed; the crouch and prone factors.
    pub idle_amount: [f32; 2],
    pub idle_speed: [f32; 2],
    pub idle_factor: [f32; 2],
    /// Hip then ads: max angle, lerp speed, pitch, yaw, horizontal and
    /// vertical scale.
    pub sway: [[f32; 6]; 2],
    /// `reloadTime` (+904) and `reloadShowRocketTime` (+908).
    pub reload_time: i32,
    pub reload_show_rocket_time: i32,
    /// `adsDofStart`, `adsDofEnd`: the view model's own depth of field
    /// up the sight (`crate::cod4_dof`).
    pub ads_dof: [f32; 2],
    /// Each node's time in ms its clip is stretched over
    /// (`g_animRateOffsets`), `None` for a node that plays at its own rate.
    pub anim_ms: Vec<Option<i32>>,
}

impl ViewNumbers {
    /// The fields off a zone's `WeaponDef`.
    pub fn from_weapon(w: &vcod_cod4::assets::weapon::Weapon) -> ViewNumbers {
        let [ducked_ofs, prone_ofs] = w.stance_ofs();
        let (ads_zoom_in_frac, ads_zoom_out_frac) = w.ads_zoom_fracs();
        let (reload_time, reload_show_rocket_time) = w.reload_times();
        ViewNumbers {
            aim_down_sight: w.aim_down_sight(),
            overlay_reticle: w.ads_overlay_reticle() != 0,
            overlay_material: w.has_ads_overlay_shader(),
            ads_zoom_fov: w.ads_zoom_fov(),
            ads_zoom_in_frac,
            ads_zoom_out_frac,
            ads_bob_factor: w.ads_bob_factor(),
            ads_aim_pitch: w.ads_aim_pitch(),
            position_reload_trans_time: w.ads_reload_trans_time(),
            move_ofs: w.stance_moves(),
            move_rot: w.stance_rots(),
            stance_ofs: [[0.0; 3], ducked_ofs, prone_ofs],
            move_min_speed: w.move_min_speeds(),
            rot_min_speed: w.rot_min_speeds(),
            move_rate: w.pos_move_rates(),
            rot_rate: w.pos_rot_rates(),
            idle_amount: w.idle_amounts(),
            idle_speed: w.idle_speeds(),
            idle_factor: w.idle_factors(),
            sway: w.sways(),
            reload_time,
            reload_show_rocket_time,
            ads_dof: w.ads_dof(),
            anim_ms: w.anim_rate_times().to_vec(),
        }
    }
}

/// One `gunModel[]` slot of a weapon's view (cod4-client-view.md 4.7).
#[derive(Clone, Debug, PartialEq)]
pub struct ViewGun {
    /// The key in the session's models: the xmodel's name, with `#` and
    /// the `hideTags` appended when it hides parts. A camo whose geometry
    /// is slot 0's draws slot 0's model, `swap` naming its materials.
    pub key: String,
    /// The slot's own xmodel name.
    pub model: String,
    /// (slot 0's material, this slot's) wherever they differ.
    pub swap: Vec<(String, String)>,
}

/// What a zone gives one weapon's view: the gun and hands models (in the
/// session's models by name), the 33 clips by node and the numbers.
pub struct ViewDef {
    /// `gunModel[0..16]`, `None` where a slot is empty; slot 0 is set.
    pub guns: Vec<Option<ViewGun>>,
    /// The tags whose surfaces every slot's gun hides.
    pub hide_tags: Vec<String>,
    pub hands: Option<String>,
    /// `knifeModel`, grafted at `tag_knife_attach` while a melee plays.
    pub knife: Option<String>,
    /// `rocketModel`, grafted at `tag_clip` while the launcher holds a
    /// round ([`ViewPs::shows_rocket`]).
    pub rocket: Option<String>,
    /// Node `n`'s clip; an empty view anim plays idle's
    /// (`CG_CreateWeaponViewModelXAnim`). `None` where no zone holds it.
    pub anims: Vec<Option<Arc<XAnim>>>,
    /// The same clips as 1.7's sampler reads them.
    pub parts: Vec<Option<Arc<Parts>>>,
    /// The weapon names an ADS down anim (`WeaponDef` +0xd0), which a
    /// weapon with no sight still holds at its end.
    pub ads_down: bool,
    pub clip_name: String,
    pub numbers: ViewNumbers,
    /// `notetrackSoundMap` (`WeaponDef` +232 keys, +264 values, 16 script
    /// strings each): a view clip's notetrack, lower case, and the alias
    /// it plays (the notetrack sound step, `iw3mp.exe` 0x454a70).
    pub note_sounds: Vec<(String, String)>,
}

impl ViewDef {
    /// The gun `gunModel[slot]` draws, slot 0's where that one is empty.
    pub fn gun(&self, slot: usize) -> (usize, &ViewGun) {
        match self.guns.get(slot) {
            Some(Some(g)) => (slot, g),
            _ => (
                0,
                self.guns[0].as_ref().expect("a view def has gunModel[0]"),
            ),
        }
    }
}

/// One weapon's hands and gun grafted at `tag_weapon` (the rocket at
/// `tag_clip` while loaded, the knife at `tag_knife_attach` during a
/// melee), each node's clip bound to the skeleton and its rate.
struct Rig {
    models: ViewModels,
    skeleton: skeleton::Skeleton,
    clips: Vec<Option<(Arc<XAnim>, skeleton::AnimBinding)>>,
    /// Each node's clip bone to the skeleton's.
    remaps: Vec<Option<Vec<Option<usize>>>>,
    bind: skeleton::PoseBuffer,
    def: Arc<ViewDef>,
}

impl Rig {
    /// The parts in the view DObj's order (`iw3mp.exe` 0x454740): hands,
    /// gun, rocket, knife.
    fn build(
        def: Arc<ViewDef>,
        hands: &Model,
        gun: &Model,
        rocket: Option<&Model>,
        knife: Option<&Model>,
    ) -> Rig {
        let mut parts = vec![(hands, None), (gun, Some("tag_weapon"))];
        parts.extend(rocket.map(|r| (r, Some("tag_clip"))));
        parts.extend(knife.map(|k| (k, Some("tag_knife_attach"))));
        let skeleton = skeleton::Skeleton::build_grafted(&parts);
        let clips: Vec<_> = def
            .anims
            .iter()
            .map(|c| c.clone().map(|c| (c.clone(), skeleton.bind(&c))))
            .collect();
        let remaps = def
            .parts
            .iter()
            .map(|p| {
                let p = p.as_ref()?;
                Some(p.bones.iter().map(|n| skeleton.bone_index(n)).collect())
            })
            .collect();
        let bind = skeleton::PoseBuffer::drawn(&skeleton);
        Rig {
            models: parts
                .iter()
                .map(|(m, _)| (*m).clone())
                .collect::<Vec<_>>()
                .into(),
            skeleton,
            clips,
            remaps,
            bind,
            def,
        }
    }

    fn clip(&self, n: usize) -> Option<&(Arc<XAnim>, skeleton::AnimBinding)> {
        self.clips.get(n)?.as_ref()
    }

    /// The locals `DObjCalcAnim` (iw3mp.exe 0x5875f0) leaves off `tree`,
    /// composed (`DObjCalcSkel`) into the bones' places and turns, all in
    /// the client's arithmetic. A bone no leaf reaches keeps its bind
    /// local.
    fn worlds(&self, tree: &FlatTree) -> Vec<(Vec3, Quat)> {
        let root = tree.tree(|n| {
            let parts = self.def.parts.get(n)?.as_deref()?;
            let remap = self.remaps.get(n)?.as_deref()?;
            Some((parts, remap))
        });
        let (mats, reached) =
            vcod_cod4::xanimcalc::calc(&root, self.skeleton.bones().len(), Cod4Arith::Client);
        let sampled: Vec<_> = mats
            .into_iter()
            .zip(reached)
            .map(|(m, r)| r.then_some(m))
            .collect();
        vcod_cod4::skel::worlds_of(&vcod_cod4::skel::player_mats_sampled(
            &self.skeleton,
            &self.bind,
            &sampled,
            None,
            Cod4Arith::Client,
        ))
    }
}

impl ViewDef {
    /// Node `n`'s rate before the perks (`iw3mp.exe` 0x4539d0): the clip's
    /// length in whole ms over its `g_animRateOffsets` time, 0 for a time of
    /// 0, 1 for a node with no time.
    fn rate(&self, n: usize) -> f32 {
        match self.numbers.anim_ms.get(n).copied().flatten() {
            None => 1.0,
            Some(0) => 0.0,
            Some(ms) => {
                let Some(p) = self.parts.get(n).and_then(|p| p.as_ref()) else {
                    return 1.0;
                };
                let length = (f64::from(p.num_frames) / f64::from(p.framerate)) as f32;
                let clip_ms = (f64::from(length) * 1000.0) as i32;
                (f64::from(clip_ms) / f64::from(ms)) as f32
            }
        }
    }

    /// Node `n`'s clock for the tree's step.
    fn clock(&self, n: usize) -> Clock {
        self.parts.get(n).and_then(|p| p.as_deref()).map_or(
            Clock {
                frequency: 0.0,
                looped: false,
            },
            Clock::of,
        )
    }
}

/// `WeaponRunXModelAnims`' switch:
/// the node a `weapAnim` (toggle bit off) starts; `None` for 0 and 1,
/// which wait for the running clip and then idle.
pub fn anim_node(weap_anim: u32) -> Option<usize> {
    Some(match weap_anim & !ANIM_TOGGLEBIT {
        0 | 1 => return None,
        2 => 3,
        3 => 5,
        4 => 6,
        5 => 28,
        6 => 29,
        7 => 30,
        8 => 7,
        9 => 8,
        10 => 15,
        11 => 13,
        12 => 14,
        13 => 9,
        14 => 10,
        15 => 11,
        16 => 12,
        17 => 17,
        18 => 16,
        19 => 19,
        20 => 18,
        21 => 21,
        22 => 20,
        23 => 22,
        24 => 23,
        25 => 24,
        26 => 4,
        27 => 25,
        28 => 26,
        29 => 27,
        _ => IDLE,
    })
}

/// The main node last started and its clock, for the replay gate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewAnim {
    pub node: usize,
    /// Seconds into the node's clip, its loops included.
    pub t: f32,
    /// How many times a node started.
    pub starts: usize,
    /// What the node's rate was divided by when it started
    /// ([`perk_divisor`]).
    pub divisor: f32,
}

impl Default for ViewAnim {
    fn default() -> Self {
        ViewAnim {
            node: IDLE,
            t: 0.0,
            starts: 0,
            divisor: 1.0,
        }
    }
}

/// `perks` bits: Sleight of Hand (`specialty_fastreload`), Double Tap
/// (`specialty_rof`).
const PERK_FAST_RELOAD: u32 = 0x4;
const PERK_ROF: u32 = 0x8;
/// `perk_weapReloadMultiplier` and `perk_weapRateMultiplier`'s defaults
/// (iw3mp.exe 0x40dd4d, 0x40dda9).
const PERK_RELOAD_MULTIPLIER: f32 = 0.5;
const PERK_RATE_MULTIPLIER: f32 = 0.75;
const WEAPON_RECHAMBERING: u32 = 6;

/// What the rate of a node starting now is divided by (`iw3mp.exe`
/// 0x453a40): `perk_weapReloadMultiplier` in a reload state (7..=11) under
/// Sleight of Hand, `perk_weapRateMultiplier` while rechambering under
/// Double Tap, else 1 (cod4-client-view.md 4.7).
fn perk_divisor(ps: &ViewPs) -> f32 {
    match ps.weaponstate {
        7..=11 if ps.perks & PERK_FAST_RELOAD != 0 => PERK_RELOAD_MULTIPLIER,
        WEAPON_RECHAMBERING if ps.perks & PERK_ROF != 0 => PERK_RATE_MULTIPLIER,
        _ => 1.0,
    }
}

/// One weapon's view tree as the cgame keeps it in the weapon's info
/// (`iw3mp.exe` 0x748658): its leaves' clocks and weights, the `weapAnim`
/// last acted on (info +0x28, `None` for the -1 a wait leaves), the main
/// node last started.
struct ViewTree {
    def: Arc<ViewDef>,
    tree: FlatTree,
    prev: Option<u32>,
    anim: ViewAnim,
}

impl ViewTree {
    /// `CG_RegisterWeapon`'s tree (0x4543ce..0x454498): idle at weight 1
    /// and rate 1, ADS down at weight 1 held at its end when the weapon
    /// names one; `prev` zeroed with the info.
    fn new(def: Arc<ViewDef>) -> ViewTree {
        let mut tree = FlatTree::default();
        tree.set_goal_weight(IDLE, 1.0, 0.0, 1.0, false);
        if def.ads_down {
            tree.set_goal_weight(ADS_DOWN, 1.0, 0.0, 0.0, false);
            tree.set_time(ADS_DOWN, 1.0);
        }
        ViewTree {
            def,
            tree,
            prev: Some(0),
            anim: ViewAnim::default(),
        }
    }

    /// The view node start (0x453a40): `node` toward weight 1 over
    /// `crossfade` seconds at its rate over the perks', restarted; every
    /// other main node toward 0 at rate 1.
    fn start(&mut self, node: usize, crossfade: f32, ps: &ViewPs) {
        let divisor = perk_divisor(ps);
        let mut rate = self.def.rate(node);
        if divisor != 1.0 {
            rate = (f64::from(rate) / f64::from(divisor)) as f32;
        }
        for n in MAIN {
            match n == node {
                true => self.tree.set_goal_weight(n, 1.0, crossfade, rate, true),
                false => self.tree.set_goal_weight(n, 0.0, crossfade, 1.0, false),
            }
        }
        self.anim = ViewAnim {
            node,
            t: 0.0,
            starts: self.anim.starts + 1,
            divisor,
        };
    }

    /// `PlayADSAnim` (0x453b30): ADS up (`up`) or down toward weight 1 over
    /// 0.1 s and the other toward 0, neither running on its own; up held at
    /// `frac`, down at `1 - frac`.
    fn play_ads(&mut self, frac: f32, up: bool) {
        let w = |on: bool| if on { 1.0 } else { 0.0 };
        self.tree.set_goal_weight(ADS_UP, w(up), 0.1, 0.0, false);
        self.tree.set_goal_weight(ADS_DOWN, w(!up), 0.1, 0.0, false);
        self.tree.set_time(ADS_UP, frac);
        self.tree.set_time(ADS_DOWN, (1.0 - f64::from(frac)) as f32);
    }

    /// `WeaponRunXModelAnims` (0x453c70) for `weapon`, `last` the weapon it
    /// last ran for (0x79e6b0): the sight's weights, then, once `weapAnim`
    /// or the weapon changed, the node its switch names. A 0 or 1 waits
    /// while any main node has not finished, a 1 cutting in over 0.5 s, then
    /// starts idle, or empty idle with the clip at 0. Returns whether it
    /// acted (and `last` moves).
    fn run(&mut self, ps: &ViewPs, clip_empty: bool, weapon: u32, last: Option<u32>) -> bool {
        let n = &self.def.numbers;
        if n.aim_down_sight {
            let reloading = ps.weaponstate == WEAPON_RELOADING
                && ps.weapon_time - n.position_reload_trans_time > 0;
            let up = !reloading && ps.pm_flags & PMF_SIGHT != 0 && ps.weap_flags & WF_OFFHAND == 0;
            self.play_ads(ps.pos_frac, up);
        } else if self.def.ads_down {
            self.play_ads(0.0, false);
        }
        if self.prev == Some(ps.weap_anim) && last == Some(weapon) {
            return false;
        }
        match anim_node(ps.weap_anim) {
            Some(node) => self.start(node, 0.0, ps),
            None => {
                let mut crossfade = 0.0;
                for node in MAIN {
                    if !self.tree.finished(node) {
                        self.prev = None;
                        if ps.weap_anim & 1 == 0 {
                            return false;
                        }
                        crossfade = 0.5;
                    }
                }
                self.start(if clip_empty { EMPTY_IDLE } else { IDLE }, crossfade, ps);
            }
        }
        self.prev = Some(ps.weap_anim);
        true
    }

    /// The frame's step (0x583bf0, `dt` the frame's ms times the float
    /// 0.001): the main node's seconds before and after it.
    fn step(&mut self, frame_ms: i32) -> (f32, f32) {
        let dt = (f64::from(frame_ms) * f64::from(0.001f32)) as f32;
        let def = self.def.clone();
        let seconds = |tree: &FlatTree, node: usize, old: bool| {
            let (Some(s), Some(c)) = (
                tree.state(node),
                def.anims.get(node).and_then(|c| c.as_ref()),
            ) else {
                return 0.0;
            };
            let (cycle, time) = match old {
                true => (s.old_cycle, s.old_time),
                false => (s.cycle, s.time),
            };
            (f32::from(cycle) + time) * c.duration()
        };
        self.tree.update(dt, |n| def.clock(n));
        let node = self.anim.node;
        let to = seconds(&self.tree, node, false);
        self.anim.t = to;
        (seconds(&self.tree, node, true), to)
    }
}

/// The notetracks of `clip` whose time falls in `[from, to)` seconds, in
/// order, a looping clip's in every cycle; `end` is the clip's own
/// (the notetrack step, `iw3mp.exe` 0x454ae0, skips it).
pub(crate) fn notes_crossed(clip: &XAnim, from: f32, to: f32) -> Vec<&str> {
    let period = clip.duration();
    if to <= from || clip.framerate <= 0.0 {
        return Vec::new();
    }
    let cycles = match clip.looping && period > 0.0 {
        true => (from / period).floor() as i32..=(to / period).floor() as i32,
        false => 0..=0,
    };
    let mut out = Vec::new();
    for c in cycles {
        for (name, frame) in &clip.notes {
            let at = c as f32 * period + f32::from(*frame) / clip.framerate;
            if (from..to).contains(&at) && !name.eq_ignore_ascii_case("end") {
                out.push(name.as_str());
            }
        }
    }
    out
}

/// The gun's place off the view as the frames carry it: the eased move
/// offset and turn, the idle drift's scale and clock, the sway
/// (cod4-client-view.md 4.3). The routine names on the placement code below
/// are 4.3's INFERRED ones with no iw3mp.exe address; only the bob's
/// constants are pinned (0x41b0d0), the others are unverified against it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct GunState {
    /// Forward, left, up.
    move_offset: [f32; 3],
    /// Pitch, yaw, roll.
    move_turn: [f32; 3],
    idle_scale: f32,
    /// `weapIdleTime`: ms scaled by the idle speed, truncated each frame.
    idle_clock: i32,
    sway: Sway,
    /// The sight-up flag: the sight is going up.
    to_ads: bool,
}

/// The gun's lag behind the view's turn: the view it last saw, the
/// left and up offset and the pitch and yaw it trails by.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sway {
    view: [f32; 3],
    lag: [f32; 2],
    tilt: [f32; 2],
}

/// The fastest the move offset and the move turn ease, per ms: 0.1 a
/// second for the offset, a hair under it for the turn. Unverified against
/// iw3mp.exe.
const OFFSET_MIN_PER_MS: f32 = 0.1 * 0.001;
const TURN_MIN_PER_MS: f32 = 0.0001;

/// `a` to `b` by `f`.
fn lerp(a: f32, b: f32, f: f32) -> f32 {
    (b - a) * f + a
}

/// `a - b` folded into one turn about 0.
fn angle_diff(a: f32, b: f32) -> f32 {
    let d = a - b;
    d - 360.0 * (d / 360.0).round()
}

/// `cur` moved `step` toward `goal`, never past it.
fn approach(cur: f32, goal: f32, step: f32) -> f32 {
    if goal < cur {
        (cur - step).max(goal)
    } else {
        (cur + step).min(goal)
    }
}

/// `DiffTrack`: `cur` closes `rate` of the gap a second, landing on
/// `goal` within 0.001 or when the step would overshoot. No address; the
/// 0.001 is unverified against iw3mp.exe.
fn track(goal: f32, cur: f32, rate: f32, dt: f32) -> f32 {
    let gap = goal - cur;
    let step = rate * gap * dt;
    if gap.abs() > 0.001 && step.abs() <= gap.abs() {
        cur + step
    } else {
        goal
    }
}

/// `DiffTrackAngle`: [`track`] the short way round, wrapped to -180..180.
fn track_angle(goal: f32, cur: f32, rate: f32, dt: f32) -> f32 {
    let mut near = vcod_common::fguard::near(goal, cur);
    while near - cur > 180.0 {
        near -= 360.0;
    }
    while near - cur < -180.0 {
        near += 360.0;
    }
    let turns = track(near, cur, rate, dt) / 360.0;
    (turns - (turns + 0.5).floor()) * 360.0
}

/// How much of the move offset and turn shows: all on the hip, fading
/// out over the sight's first half (the half is unverified against
/// iw3mp.exe).
fn hip_share(frac: f32) -> f32 {
    if frac == 0.0 {
        1.0
    } else if frac < 0.5 {
        1.0 - 2.0 * frac
    } else {
        0.0
    }
}

/// `leanf` eased toward its ends.
fn lean_curve(leanf: f32) -> f32 {
    (2.0 - leanf.abs()) * leanf
}

fn sum3(terms: &[[f32; 3]]) -> [f32; 3] {
    terms
        .iter()
        .fold([0.0; 3], |acc, t| std::array::from_fn(|k| acc[k] + t[k]))
}

/// The per-stance slot of [`ViewNumbers`]' arrays, off `eFlags`.
fn stance_slot(ps: &ViewPs) -> usize {
    match ps.eflags {
        f if f & EF_PRONE != 0 => 2,
        f if f & EF_CROUCH != 0 => 1,
        _ => 0,
    }
}

impl ViewPs {
    /// How far past `min_speed` toward full speed the body runs, 0..1;
    /// `None` below it or reloading.
    fn run_share(&self, min_speed: f32) -> Option<f32> {
        (self.weaponstate != WEAPON_RELOADING && self.xyspeed > min_speed).then(|| {
            clamp(
                (self.xyspeed - min_speed) / (self.speed - min_speed),
                0.0,
                1.0,
            )
        })
    }
}

/// The bob's (vertical, horizontal) at `phase` and `speed`: the stance's
/// `bg_bobAmplitude*` times the speed, at most 10 each
/// (`BG_GetVerticalBobFactor`, `BG_GetHorizontalBobFactor`).
fn bob_wave(ps: &ViewPs, phase: f32, speed: f32) -> (f32, f32) {
    let amp = if ps.view_height_target == 11 {
        BOB_PRONE
    } else if ps.view_height_target == 40 {
        BOB_DUCKED
    } else if ps.pm_flags & PMF_SPRINT != 0 {
        BOB_SPRINTING
    } else {
        BOB_STANDING
    };
    let [h, v] = amp.map(|a| (speed * a).min(10.0));
    let lift = (phase * 4.0 + std::f32::consts::FRAC_PI_2).sin() * 0.2 + (phase * 2.0).sin();
    (lift * 0.75 * v, phase.sin() * h)
}

/// The bob as (pitch, yaw, roll), cod4-client-view.md 4.3
/// (`BG_CalculateWeaponPosition_BobOffset`, iw3mp.exe 0x41b0d0): the
/// roll trails the cycle and runs at 1.5 times the speed, and only its
/// dips show.
fn bob_turn(ps: &ViewPs, n: &ViewNumbers) -> [f32; 3] {
    use std::f32::consts::{FRAC_PI_4, PI, TAU};
    let phase = ps.bob_cycle as f32 / 255.0 * PI * 2.0 + TAU + FRAC_PI_4;
    let speed = ps.xyspeed * 0.16;
    let (lift, swing) = bob_wave(ps, phase, speed);
    let (_, roll) = bob_wave(ps, phase - 0.471_238_94, speed * 1.5);
    let frac = ps.pos_frac;
    let mut out = [-lift, -swing, roll.min(0.0)];
    if frac != 0.0 {
        let sight = 1.0 - (1.0 - n.ads_bob_factor) * frac;
        out = out.map(|x| x * sight);
    }
    if n.overlay_reticle {
        out = out.map(|x| x * (1.0 - frac));
    }
    out
}

impl Sway {
    /// `BG_CalculateWeaponPosition_Sway`: the view's turn since the last
    /// frame, per 60th of a second and capped, tracked into the lag and
    /// the tilt. Frozen under a scope's overlay and on a 0 ms frame. No
    /// address; the per-60th scale is unverified against iw3mp.exe.
    fn step(&mut self, ps: &ViewPs, n: &ViewNumbers, frame_ms: i32) {
        let frac = ps.pos_frac;
        let scoped = n.aim_down_sight && n.overlay_reticle && frac > 0.0;
        if frame_ms == 0 || scoped {
            return;
        }
        let [hip, ads] = n.sway;
        let [cap, rate, pitch_k, yaw_k, left_k, up_k] = if n.aim_down_sight {
            std::array::from_fn(|k| lerp(hip[k], ads[k], frac))
        } else {
            hip
        };
        let dt = frame_ms as f32 * 0.001;
        let view = ps.angles.to_array();
        let [pitch, yaw] =
            [0, 1].map(|k| clamp(angle_diff(view[k], self.view[k]) / (dt * 60.0), -cap, cap));
        self.lag = [
            track(yaw * left_k, self.lag[0], rate, dt),
            track(pitch * up_k, self.lag[1], rate, dt),
        ];
        self.tilt = [
            track_angle(pitch * pitch_k, self.tilt[0], rate, dt),
            track_angle(yaw * yaw_k, self.tilt[1], rate, dt),
        ];
        self.view = view;
    }
}

impl GunState {
    /// One frame of the gun's place off the eye: the offset (forward,
    /// left, up) and the angles (pitch, yaw, roll), cod4-client-view.md
    /// 4.3 (the weapon position step, `BG_CalculateWeaponAngles`, INFERRED,
    /// no address). The lean roll's -2 is unverified against iw3mp.exe.
    fn place(&mut self, ps: &ViewPs, n: &ViewNumbers, frame_ms: i32) -> (Vec3, [f32; 3]) {
        self.sway.step(ps, n, frame_ms);
        let slot = stance_slot(ps);
        let prone_now = usize::from(ps.view_height_current == 11.0);

        let mut offset_goal = ps
            .run_share(n.move_min_speed[slot])
            .map_or([0.0; 3], |s| n.move_ofs[slot].map(|v| v * s));
        let low = match ps.view_height_target {
            40 => Some(1),
            11 => Some(2),
            _ => None,
        };
        if let Some(low) = low {
            offset_goal = std::array::from_fn(|k| offset_goal[k] + n.stance_ofs[low][k]);
        }
        let frac = ps.pos_frac;
        let turn_goal = ps
            .run_share(n.rot_min_speed[slot])
            .map_or([0.0; 3], |s| n.move_rot[slot].map(|v| v * s * (1.0 - frac)));
        ease3(
            &mut self.move_offset,
            offset_goal,
            n.move_rate[prone_now],
            OFFSET_MIN_PER_MS,
            frame_ms,
        );
        ease3(
            &mut self.move_turn,
            turn_goal,
            n.rot_rate[prone_now],
            TURN_MIN_PER_MS,
            frame_ms,
        );
        let share = hip_share(frac);

        let offset = sum3(&[
            lean_offset(ps),
            self.move_offset.map(|v| v * share),
            [0.0, -self.sway.lag[0], self.sway.lag[1]],
            landing_dip(ps),
        ]);

        let ads = n.aim_down_sight;
        let lean_roll = match ps.leanf {
            0.0 => [0.0; 3],
            f => [0.0, 0.0, -2.0 * lean_curve(f)],
        };
        let aim_pitch = [if ads { frac * n.ads_aim_pitch } else { 0.0 }, 0.0, 0.0];
        let idle = self.idle_drift(ps, n, slot, frame_ms);
        let hit = ps
            .damage
            .map_or([0.0; 3], |(d, t)| d.gun(t, frac, n.overlay_reticle));
        let spring = match ads {
            true => [ps.gun_kick[0], ps.gun_kick[1], 0.0],
            false => [0.0; 3],
        };
        let mut angles = sum3(&[
            lean_roll,
            aim_pitch,
            self.move_turn.map(|v| v * share),
            idle,
            bob_turn(ps, n),
            hit,
            spring,
        ]);
        for (a, tilt) in angles.iter_mut().zip(self.sway.tilt) {
            *a = angle_diff(*a, tilt);
        }
        (Vec3::from(offset), angles)
    }

    /// `BG_CalculateWeaponPosition_IdleAngles`: the slow drift as (pitch,
    /// yaw, roll), its size the hip's or lerped to the sight's, its scale
    /// easing to the stance's factor at 0.5 a second (held under a
    /// scope's overlay), its clock running at the idle speed. No address;
    /// the default size 80 and the three waves are unverified against
    /// iw3mp.exe.
    fn idle_drift(&mut self, ps: &ViewPs, n: &ViewNumbers, slot: usize, frame_ms: i32) -> [f32; 3] {
        let frac = ps.pos_frac;
        let [ads_amount, hip_amount] = n.idle_amount;
        let [ads_speed, hip_speed] = n.idle_speed;
        let (mut size, speed) = match (n.aim_down_sight, hip_amount) {
            (true, _) => (
                lerp(hip_amount, ads_amount, frac),
                lerp(hip_speed, ads_speed, frac),
            ),
            (false, 0.0) => (80.0, 1.0),
            (false, _) => (hip_amount, hip_speed),
        };
        let goal = [1.0, n.idle_factor[0], n.idle_factor[1]][slot];
        if !n.overlay_reticle || frac == 0.0 {
            self.idle_scale = approach(self.idle_scale, goal, frame_ms as f32 * 0.0005);
        }
        size *= self.idle_scale;
        if n.overlay_reticle {
            size *= 1.0 - frac;
        }
        self.idle_clock += (frame_ms as f32 * speed) as i32;
        let clock = self.idle_clock as f32;
        [0.001, 0.0007, 0.0005].map(|w| (clock * w).sin() * size * 0.01)
    }
}

/// Each of `cur` eased toward `goal`: `rate` of the gap a second, at
/// least `min_per_ms` a ms, never past it.
fn ease3(cur: &mut [f32; 3], goal: [f32; 3], rate: f32, min_per_ms: f32, frame_ms: i32) {
    let ms = frame_ms as f32;
    for (c, g) in cur.iter_mut().zip(goal) {
        let by_gap = rate * (g - *c) * ms * 0.001;
        *c = approach(*c, g, by_gap.abs().max(ms * min_per_ms));
    }
}

/// The lean's shift: along the rolled view's right, gone as the sight
/// comes up (cod4-client-view.md 4.3, INFERRED, the 1.6 included).
fn lean_offset(ps: &ViewPs) -> [f32; 3] {
    if ps.leanf == 0.0 || ps.pos_frac >= 1.0 {
        return [0.0; 3];
    }
    let lean = lean_curve(ps.leanf);
    let (s, c) = (-(lean + lean)).to_radians().sin_cos();
    let dist = (1.0 - ps.pos_frac) * lean * 1.6;
    [0.0 * dist, -c * dist, -s * dist]
}

/// The landing's dip on the world's up (iw3mp.exe 0x455500, cod4-client-view.md
/// 14), turned into the view's frame.
fn landing_dip(ps: &ViewPs) -> [f32; 3] {
    let dip = crate::play::cod4_kick::gun_dip(ps.land);
    let (s, c) = ps.drawn_angles.x.to_radians().sin_cos();
    [-s * dip, 0.0 * dip, c * dip]
}

/// `CG_GetViewFov`: `cg_fov`, the
/// sight's zoom eased in over the last `adsZoomInFrac` of the raise
/// (out over `adsZoomOutFrac` of the drop), 90 at the intermission, 55
/// on a turret, times `cg_fovScale`, at least `cg_fovMin`
/// (cod4-client-view.md 4.3, INFERRED, no address).
pub fn view_fov(ps: &ViewPs, n: Option<&ViewNumbers>, to_ads: bool) -> f32 {
    let mut fov = CG_FOV;
    if ps.pm_type == PM_INTERMISSION {
        fov = 90.0;
    } else if let Some(n) = n.filter(|n| n.aim_down_sight) {
        let f = ps.pos_frac;
        if f == 1.0 {
            fov = n.ads_zoom_fov;
        } else if f != 0.0 {
            let span = if to_ads {
                n.ads_zoom_in_frac
            } else {
                n.ads_zoom_out_frac
            };
            let mut z = f - (1.0 - span);
            if z > 0.0 {
                z /= span;
                fov -= (fov - n.ads_zoom_fov) * z;
            }
        }
    }
    if ps.eflags & EF_TURRET != 0 {
        fov = 55.0;
    }
    (fov * CG_FOV_SCALE).max(CG_FOV_MIN)
}

/// The widest fov [`view_fov`] gives `ps` and `n` at any sight fraction,
/// either way the sight moves.
pub fn widest_view_fov(ps: &ViewPs, n: Option<&ViewNumbers>) -> f32 {
    let fov = match ps.pm_type == PM_INTERMISSION {
        true => 90.0,
        false => n
            .filter(|n| n.aim_down_sight)
            .map_or(CG_FOV, |n| n.ads_zoom_fov.max(CG_FOV)),
    };
    (fov * CG_FOV_SCALE).max(CG_FOV_MIN)
}

/// A rig's key: the weapon, the hands, the `gunModel[]` slot drawn, and
/// whether the rocket and the knife are on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RigKey {
    weapon: String,
    hands: String,
    camo: usize,
    rocket: bool,
    knife: bool,
}

/// One frame's view weapon: the frame for the renderer, the fov, and the
/// gun's `tag_flash` and `tag_brass` in view space (X right, Y up, -Z
/// forward).
pub struct Cod4ViewFrame {
    pub frame: Option<ViewFrame>,
    pub fov: f32,
    pub tags: WeaponTags,
    /// The aliases the main clip's notetracks mapped this frame, played
    /// as client sounds.
    pub sounds: Vec<String>,
    /// [`ViewPs::gun_dir`] for the crosshair.
    pub gun_dir: Option<[f32; 3]>,
}

/// What a session's view weapon keeps across frames.
#[derive(Default)]
pub struct Cod4View {
    rigs: HashMap<RigKey, Option<Arc<Rig>>>,
    current: Option<RigKey>,
    /// Each weapon's tree by its index, kept while another is out.
    trees: HashMap<u32, ViewTree>,
    /// The weapon `WeaponRunXModelAnims` last acted for (0x79e6b0).
    last_weapon: Option<u32>,
    gun: GunState,
    last_ms: Option<i32>,
    /// The weapon list the clip slots were built for, and the slots.
    clip_slots: (Vec<String>, Vec<usize>),
    /// A new rig's models that came while the scope hid the gun, handed
    /// over with the next drawn frame.
    pending_models: Option<ViewModels>,
}

impl Cod4View {
    /// A frame the caller does not draw (third person): the models it
    /// handed over wait for the next drawn frame, as a scope's do.
    pub fn undrawn(&mut self, out: Cod4ViewFrame) {
        if let Some(m) = out.frame.and_then(|f| f.models) {
            self.pending_models = Some(m);
        }
    }

    /// The drawn main node and its clock, for the replay gate.
    #[cfg(test)]
    pub fn anim(&self) -> Option<(&str, ViewAnim)> {
        let k = self.current.as_ref()?;
        let w = self.last_weapon?;
        Some((k.weapon.as_str(), self.trees.get(&w)?.anim))
    }

    /// Drops the drawn rig and the trees (a free spectator, a new
    /// renderer); a new map takes a new [`Cod4View`].
    pub fn clear(&mut self) {
        self.current = None;
        self.trees.clear();
        self.last_weapon = None;
    }

    /// Keeps a gun whose model was missing, as a frame that asked for it
    /// does.
    #[cfg(test)]
    pub(crate) fn miss_for_test(&mut self) {
        let key = RigKey {
            weapon: "ak47_mp".into(),
            hands: String::new(),
            camo: 0,
            rocket: false,
            knife: false,
        };
        self.rigs.insert(key, None);
    }

    #[cfg(test)]
    pub(crate) fn rigs(&self) -> usize {
        self.rigs.len()
    }

    fn rig(
        &mut self,
        key: &RigKey,
        def: &Arc<ViewDef>,
        models: &HashMap<String, Model>,
    ) -> Option<Arc<Rig>> {
        self.rigs
            .entry(key.clone())
            .or_insert_with(|| {
                let w = &key.weapon;
                let part = |on: bool, name: Option<&String>| match name.filter(|_| on) {
                    Some(n) => match models.get(n) {
                        Some(m) => Ok(Some(m)),
                        None => {
                            log::warn!("cod4 viewmodel {w}: {n} not loaded");
                            Err(())
                        }
                    },
                    None => Ok(None),
                };
                let rocket = part(key.rocket, def.rocket.as_ref()).ok()?;
                let knife = part(key.knife, def.knife.as_ref()).ok()?;
                let (_, gun) = def.gun(key.camo);
                let (Some(h), Some(g)) = (models.get(&key.hands), models.get(&gun.key)) else {
                    log::warn!(
                        "cod4 viewmodel {w}: {} or {} not loaded",
                        key.hands,
                        gun.key
                    );
                    return None;
                };
                if def.anims.get(IDLE).is_none_or(Option::is_none) {
                    log::warn!("cod4 viewmodel {w}: no idle anim");
                    return None;
                }
                let g = swapped(g, &gun.swap);
                Some(Arc::new(Rig::build(def.clone(), h, &g, rocket, knife)))
            })
            .clone()
    }

    /// Steps and poses the view weapon `ps` holds at render time
    /// `time_ms`; `list` is the gamestate's weapon list, `hands_cs` names
    /// `CS_MODELS + viewmodelIndex`. The frame is `None` when no gun
    /// draws (a spectator, a turret, no weapon or no rig).
    pub fn frame(
        &mut self,
        ps: &ViewPs,
        list: &[String],
        hands_cs: Option<&str>,
        weapons: &HashMap<String, WeaponModels>,
        models: &HashMap<String, Model>,
        time_ms: i32,
    ) -> Cod4ViewFrame {
        let frame_ms = self
            .last_ms
            .map_or(0, |l| time_ms.wrapping_sub(l).clamp(0, 1000));
        self.last_ms = Some(time_ms);
        let name = crate::play::cod4::weapon_name(list, ps.view_weapon());
        let def = name.and_then(|w| weapons.get(w)?.view.clone());
        let mut out = Cod4ViewFrame {
            frame: None,
            fov: view_fov(ps, def.as_ref().map(|d| &d.numbers), self.gun.to_ads),
            tags: WeaponTags::default(),
            sounds: Vec::new(),
            gun_dir: None,
        };
        let dead = ps.pm_type >= PM_DEAD;
        if !ps.draws_gun() || dead {
            self.current = None;
        }
        if self.clip_slots.0 != list {
            let defs = list
                .iter()
                .map(|w| {
                    let clip = weapons
                        .get(w)
                        .and_then(|m| m.view.as_ref())
                        .map_or(String::new(), |d| d.clip_name.clone());
                    let hud = vcod_cod4::hud::WeaponHud {
                        clip_name: clip,
                        ..Default::default()
                    };
                    (w.clone(), hud)
                })
                .collect();
            let slots = vcod_cod4::hud::ammo_slots(list, &defs);
            self.clip_slots = (list.to_vec(), slots.iter().map(|s| s.1).collect());
            self.trees.clear();
            self.last_weapon = None;
        }
        let clip = |w: u32| {
            let s = self.clip_slots.1.get((w as usize).checked_sub(1)?)?;
            ps.ammoclip.get(*s).copied()
        };
        // From `PM_DEAD` on every weapon's tree goes back to idle
        // (0x454100), none stepping (0x456f69).
        if dead {
            for (w, t) in &mut self.trees {
                t.start(
                    if clip(*w) == Some(0) {
                        EMPTY_IDLE
                    } else {
                        IDLE
                    },
                    0.0,
                    ps,
                );
            }
            return out;
        }
        if !ps.draws_gun() {
            return out;
        }
        let (Some(name), Some(def)) = (name, def) else {
            self.current = None;
            return out;
        };
        // `CG_UpdateHandViewmodels`: the playerstate's hands over the file's.
        let hands = match hands_cs.filter(|h| models.contains_key(*h)) {
            Some(h) => h.to_string(),
            None => match &def.hands {
                Some(h) => h.clone(),
                None => return out,
            },
        };
        let weapon = ps.view_weapon();
        let clip_empty = clip(weapon) == Some(0);
        let key = RigKey {
            weapon: name.to_string(),
            hands,
            camo: def.gun(ps.camo()).0,
            rocket: def.rocket.is_some() && ps.shows_rocket(&def.numbers, clip(ps.weapon)),
            // The knife test: the melee's two anims.
            knife: def.knife.is_some() && matches!(ps.weap_anim & !ANIM_TOGGLEBIT, 8 | 9),
        };
        let Some(rig) = self.rig(&key, &def, models) else {
            self.current = None;
            return out;
        };
        let mut new_models = None;
        // A camo, the rocket or the knife coming or going rebuilds the
        // DObj over the same tree (0x4547ae).
        if self.current.as_ref() != Some(&key) {
            self.current = Some(key);
            new_models = Some(rig.models.clone());
        }
        let n = &rig.def.numbers;
        let tree = self
            .trees
            .entry(weapon)
            .or_insert_with(|| ViewTree::new(rig.def.clone()));
        if tree.run(ps, clip_empty, weapon, self.last_weapon) {
            self.last_weapon = Some(weapon);
        }
        let (from, to) = tree.step(frame_ms);
        if let Some((c, _)) = rig.clip(tree.anim.node) {
            for note in notes_crossed(c, from, to) {
                out.sounds.extend(
                    (rig.def.note_sounds.iter())
                        .filter(|(k, _)| k.eq_ignore_ascii_case(note))
                        .map(|(_, v)| v.clone()),
                );
            }
        }
        let worlds = rig.worlds(&tree.tree);
        let frac = clamp(ps.pos_frac, 0.0, 1.0);
        // `CG_AddViewWeapon` (`iw3mp.exe` 0x457010): no gun while the
        // sight's overlay is in (`CG_GetWeapReticleZoom`, 0x430120, called
        // at 0x45707b before the lerp's direction updates); the pose, the
        // tags and the notetracks still step.
        let hidden = reticle_zoom(ps.pos_frac, n, self.gun.to_ads).is_some();
        // `CalculateWeaponPostion_PositionToADS`.
        if frac == 1.0 {
            self.gun.to_ads = false;
        } else if frac == 0.0 {
            self.gun.to_ads = true;
        }
        let (offset, angles) = self.gun.place(ps, n, frame_ms);
        // The gun turns off `ps.viewangles` (0x457256), its place off the
        // drawn view's axis (0x4551f0).
        let axes = |a: [f32; 3]| {
            Mat3::from_cols_array_2d(&vcod_common::pmove::aim::angles_to_axis_msvc(a))
        };
        let turned = axes(ps.drawn_angles.to_array()).transpose()
            * axes(ps.angles.to_array())
            * axes(angles);
        // `CalculateWeaponPosition_SaveOffsetAngles`: the gun
        // axis's angles become `cg.gunPitch` and `gunYaw` only while a
        // non-overlay sight is up or coming up.
        if n.aim_down_sight && ps.pos_frac != 0.0 && !n.overlay_reticle {
            out.gun_dir = Some(turned.x_axis.to_array());
        }
        let transform = crate::play::view::axis_transform(
            crate::play::view::view_from_ful(offset),
            [turned.x_axis, turned.y_axis, turned.z_axis],
        );
        let tag = |name: &str| {
            let b = rig.skeleton.bone_index(name)?;
            let (p, q) = *worlds.get(b)?;
            let (_, turn, _) = transform.to_scale_rotation_translation();
            Some((transform.transform_point3(p), turn * q))
        };
        out.tags = WeaponTags {
            flash: tag("tag_flash"),
            brass: tag("tag_brass"),
        };
        if hidden {
            if new_models.is_some() {
                self.pending_models = new_models;
            }
            return out;
        }
        let pending = self.pending_models.take();
        let bone_sets = (0..rig.models.len())
            .map(|m| rig.skeleton.skin_matrices(&worlds, m))
            .collect();
        out.frame = Some(ViewFrame {
            models: new_models.or(pending),
            draw: VmDraw {
                transform,
                light_origin: Vec3::ZERO,
                fov_x: 0.0,
                bone_sets,
            },
        });
        out
    }
}

/// `gun` with each of `swap`'s materials (slot 0's, the camo's) renamed.
fn swapped(gun: &Model, swap: &[(String, String)]) -> Model {
    let mut g = gun.clone();
    for lod in &mut g.lods {
        for m in &mut lod.materials {
            if let Some((_, to)) = swap.iter().find(|(from, _)| from == m) {
                *m = to.clone();
            }
        }
    }
    g
}

/// `CG_GetWeapReticleZoom` (`iw3mp.exe` 0x430120): how far a weapon with
/// a sight overlay has zoomed in, off the sight's lerp past
/// `1 - adsZoomInFrac` (`adsZoomOutFrac` going down); `None` at 0.01
/// or less, or without an overlay.
pub fn reticle_zoom(pos_frac: f32, n: &ViewNumbers, to_ads: bool) -> Option<f32> {
    if (!n.overlay_material && !n.overlay_reticle) || pos_frac == 0.0 {
        return None;
    }
    let frac = if to_ads {
        n.ads_zoom_in_frac
    } else {
        n.ads_zoom_out_frac
    };
    let mut zoom = pos_frac - (1.0 - frac);
    if zoom > 0.0 {
        zoom /= frac;
    }
    (zoom > 0.01).then_some(zoom)
}

/// A view-space tag (X right, Y up, -Z forward) in the world, for an eye
/// at `eye` looking along `basis` (`camera::basis`: forward, right, up).
pub fn tag_to_world(
    (pos, q): (Vec3, Quat),
    eye: Vec3,
    (forward, right, up): (Vec3, Vec3, Vec3),
) -> (Vec3, Quat) {
    let world = glam::Mat3::from_cols(right, up, -forward);
    (eye + world * pos, Quat::from_mat3(&world) * q)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Bodies = (HashMap<String, Model>, HashMap<String, WeaponModels>);

    /// mp_crash's models and weapon models for every weapon the tests here
    /// draw, loaded once. `None` without an install.
    fn bodies() -> Option<&'static Bodies> {
        static BODIES: std::sync::OnceLock<Option<Bodies>> = std::sync::OnceLock::new();
        BODIES
            .get_or_init(|| {
                let install = vcod_cod4::testing::cod4_install()?;
                let ents = crate::cod4_fly::EntityAssets {
                    models: Vec::new(),
                    weapons: [
                        "m16_mp",
                        "ak47_mp",
                        "mp5_mp",
                        "mp5_acog_mp",
                        "rpg_mp",
                        "m40a3_mp",
                        "remington700_mp",
                        "dragunov_mp",
                        "barrett_mp",
                    ]
                    .map(String::from)
                    .to_vec(),
                };
                let (models, weapons, _) =
                    crate::cod4_fly::load_bodies(install.root(), "mp_crash", &ents).unwrap();
                Some((models, weapons))
            })
            .as_ref()
    }

    /// A third-person frame's new models wait for the first drawn frame,
    /// as a scope-hidden frame's do (BUG-118).
    #[test]
    fn an_undrawn_frames_models_wait_for_the_next_drawn_one() {
        let models: ViewModels = Arc::from(Vec::new());
        let out = Cod4ViewFrame {
            frame: Some(ViewFrame {
                models: Some(models),
                draw: crate::renderer::VmDraw {
                    transform: glam::Mat4::IDENTITY,
                    light_origin: Vec3::ZERO,
                    fov_x: 0.0,
                    bone_sets: Vec::new(),
                },
            }),
            fov: 65.0,
            tags: WeaponTags::default(),
            sounds: Vec::new(),
            gun_dir: None,
        };
        let mut v = Cod4View::default();
        v.undrawn(out);
        assert!(v.pending_models.is_some());
    }

    /// A weapon's negative or NaN `swayMaxAngle`, a huge sway scale and a
    /// view of 1e30 step the sway without a panic or a hang (SEC-019).
    #[test]
    fn hostile_sway_numbers_step() {
        let n = ViewNumbers {
            aim_down_sight: true,
            sway: [
                [-1.0, 6.0, 1e30, f32::INFINITY, 1.0, 1.0],
                [f32::NAN, 6.0, 1.0, 1.0, 1.0, 1.0],
            ],
            ..ViewNumbers::default()
        };
        for pos_frac in [0.0, 0.5, f32::NAN] {
            let mut sway = Sway::default();
            for angles in [
                Vec3::ZERO,
                Vec3::new(30.0, -60.0, 0.0),
                Vec3::new(1e30, -1e30, 0.0),
            ] {
                let ps = ViewPs {
                    pos_frac,
                    angles,
                    ..ViewPs::default()
                };
                sway.step(&ps, &n, 16);
            }
        }
    }

    /// The sight's fov eases in over the raise's last `adsZoomInFrac`,
    /// out over the drop's last `adsZoomOutFrac`, and floors at
    /// `cg_fovMin`.
    #[test]
    fn the_sight_zooms_over_its_last_fraction() {
        let n = ViewNumbers {
            aim_down_sight: true,
            ads_zoom_fov: 50.0,
            ads_zoom_in_frac: 0.5,
            ads_zoom_out_frac: 0.25,
            ..Default::default()
        };
        let ps = |f: f32| ViewPs {
            pm_type: 0,
            pos_frac: f,
            ..Default::default()
        };
        assert_eq!(view_fov(&ps(0.0), Some(&n), true), CG_FOV);
        assert_eq!(view_fov(&ps(0.4), Some(&n), true), CG_FOV);
        assert!((view_fov(&ps(0.75), Some(&n), true) - 57.5).abs() < 1e-4);
        assert_eq!(view_fov(&ps(0.75), Some(&n), false), CG_FOV);
        assert_eq!(view_fov(&ps(1.0), Some(&n), false), 50.0);
        let turret = ViewPs {
            eflags: EF_TURRET,
            ..ps(0.0)
        };
        assert_eq!(view_fov(&turret, Some(&n), true), 55.0);
    }

    /// The table off `WeaponRunXModelAnims`: a shot's fire, the last
    /// round's, the ADS fire, a reload, the raise; the toggle bit
    /// ignored, 0 and 1 waiting on the running clip.
    #[test]
    fn weap_anim_names_its_node() {
        assert_eq!(anim_node(0), None);
        assert_eq!(anim_node(1 | ANIM_TOGGLEBIT), None);
        assert_eq!(anim_node(2), Some(3));
        assert_eq!(anim_node(2 | ANIM_TOGGLEBIT), Some(3));
        assert_eq!(anim_node(3), Some(5));
        assert_eq!(anim_node(5), Some(28));
        assert_eq!(anim_node(13), Some(9));
        assert_eq!(anim_node(11), Some(13));
        assert_eq!(anim_node(99), Some(IDLE));
    }

    #[test]
    fn notetracks_fire_once_as_the_clip_crosses_them() {
        let clip = |looping| XAnim {
            name: "c".into(),
            frame_count: 31,
            framerate: 30.0,
            looping,
            tracks: Vec::new(),
            root: None,
            notes: vec![("a".into(), 0), ("b".into(), 15), ("end".into(), 30)],
        };
        let once = clip(false);
        assert_eq!(notes_crossed(&once, 0.0, 0.1), ["a"]);
        assert!(notes_crossed(&once, 0.1, 0.5).is_empty());
        assert_eq!(notes_crossed(&once, 0.5, 2.0), ["b"], "the end is left out");
        let looped = clip(true);
        assert_eq!(
            notes_crossed(&looped, 0.9, 1.6),
            ["a", "b"],
            "the next cycle's"
        );
    }

    /// The M16's reload (node 9, 2 s of `reloadTime`) sounds its clip out
    /// and in off its notetracks, frames 12 and 37 of its 60; under Sleight
    /// of Hand (`perks` 4) a reload started in a reload state runs twice as
    /// fast (`perk_weapReloadMultiplier` 0.5). Vacuous without `COD4_DIR`.
    #[test]
    fn an_m16_reload_sounds_its_clip_out_and_in_off_its_notetracks() {
        let Some((models, weapons)) = bodies() else {
            return;
        };
        let list: Vec<String> = vec!["m16_mp".into()];
        for (perks, k) in [(0, 1), (PERK_FAST_RELOAD, 2)] {
            let mut view = Cod4View::default();
            let mut ps = ViewPs {
                pm_type: 0,
                weapon: 1,
                ammoclip: [30; 128],
                perks,
                ..Default::default()
            };
            view.frame(&ps, &list, None, weapons, models, 0);
            // `weapAnim` 13, the reload, in `WEAPON_RELOADING`.
            ps.weap_anim = 13 | ANIM_TOGGLEBIT;
            ps.weaponstate = WEAPON_RELOADING;
            let mut heard = Vec::new();
            for ms in (16..2200).step_by(16) {
                for a in view.frame(&ps, &list, None, weapons, models, ms).sounds {
                    heard.push((a, ms - 16));
                }
            }
            let at = |a: &str| heard.iter().find(|h| h.0 == a).map(|h| h.1);
            let near = |t: Option<i32>, want: i32| t.is_some_and(|t| (t - want).abs() <= 20);
            assert!(
                near(at("weap_m16_clipout_plr"), 400 / k),
                "{perks}: {heard:?}"
            );
            assert!(
                near(at("weap_m16_clipin_plr"), 1250 / k),
                "{perks}: {heard:?}"
            );
            assert_eq!(heard.len(), 2, "{heard:?}");
        }
    }

    /// The perks' divisors: Sleight of Hand in each reload state, Double
    /// Tap while rechambering, neither elsewhere nor without the perk.
    #[test]
    fn the_perks_divide_the_rates_of_the_states_they_speed() {
        let ps = |weaponstate, perks| ViewPs {
            weaponstate,
            perks,
            ..Default::default()
        };
        for state in 7..=11 {
            assert_eq!(perk_divisor(&ps(state, PERK_FAST_RELOAD)), 0.5);
            assert_eq!(perk_divisor(&ps(state, PERK_ROF)), 1.0);
        }
        assert_eq!(perk_divisor(&ps(6, PERK_ROF)), 0.75);
        assert_eq!(perk_divisor(&ps(6, PERK_FAST_RELOAD)), 1.0);
        assert_eq!(perk_divisor(&ps(5, PERK_ROF | PERK_FAST_RELOAD)), 1.0);
        assert_eq!(perk_divisor(&ps(7, 0)), 1.0);
    }

    /// The gun materials of the frame's handed models, `None` on a frame
    /// that hands none.
    fn gun_materials(f: &Cod4ViewFrame) -> Option<Vec<String>> {
        let m = f.frame.as_ref()?.models.as_ref()?;
        Some(m[1].lods[0].materials.clone())
    }

    /// `weaponmodels[]` picks the `gunModel[]` slot: the AK-47's gold
    /// (6) and Blue Tiger (3) draw slot 0's mesh with their own
    /// materials, the reload running on through the change; the MP5's
    /// camo keeps its `hideTags` (no ACOG); an empty slot draws slot 0.
    /// Vacuous without `COD4_DIR`.
    #[test]
    fn a_camo_draws_its_slots_materials() {
        let Some((models, weapons)) = bodies() else {
            return;
        };
        let list: Vec<String> = ["ak47_mp", "mp5_mp"].map(String::from).to_vec();
        let ak = weapons["ak47_mp"].view.clone().unwrap();
        assert_eq!(ak.guns.iter().flatten().count(), 7);
        for g in ak.guns.iter().flatten().skip(1) {
            assert_eq!(g.key, ak.guns[0].as_ref().unwrap().key, "{g:?}");
            assert!(!g.swap.is_empty(), "{g:?}");
        }
        let mut view = Cod4View::default();
        let mut ps = ViewPs {
            pm_type: 0,
            weapon: 1,
            ammoclip: [30; 128],
            ..Default::default()
        };
        ps.weapon_models[1] = 6;
        let gold = gun_materials(&view.frame(&ps, &list, None, weapons, models, 0)).unwrap();
        assert!(
            gold.iter().any(|m| m == "mc/mtl_weapon_ak47_gold"),
            "{gold:?}"
        );
        assert!(!gold.iter().any(|m| m == "mc/mtl_weapon_ak47"), "{gold:?}");
        assert!(gold.iter().any(|m| m == "mc/mtl_weapon_ak47_misc_nocamo"));
        ps.weap_anim = 13 | ANIM_TOGGLEBIT;
        view.frame(&ps, &list, None, weapons, models, 16);
        ps.weapon_models[1] = 3;
        let f = view.frame(&ps, &list, None, weapons, models, 32);
        let tiger = gun_materials(&f).expect("the camo's models handed over");
        assert!(
            tiger.iter().any(|m| m == "mc/mtl_weapon_ak47_bwmrpt"),
            "{tiger:?}"
        );
        let (_, anim) = view.anim().unwrap();
        assert_eq!((anim.node, anim.starts), (9, 1), "the reload runs on");
        ps.weapon_models[1] = 9;
        let f = view.frame(&ps, &list, None, weapons, models, 48);
        let plain = gun_materials(&f).expect("slot 0's");
        assert!(plain.iter().any(|m| m == "mc/mtl_weapon_ak47"), "{plain:?}");

        let mut view = Cod4View::default();
        ps.weapon = 2;
        ps.weapon_models[2] = 2;
        let f = view.frame(&ps, &list, None, weapons, models, 0);
        let mp5 = gun_materials(&f).unwrap();
        assert!(
            mp5.iter().any(|m| m == "mc/mtl_weapon_mp5_bshdwl"),
            "{mp5:?}"
        );
        assert!(!mp5.iter().any(|m| m.contains("acog")), "{mp5:?}");
    }

    /// The M16's tree as the cgame steps it (cod4-player-anims.md 12): at
    /// the hip idle and ADS down both at weight 1, ADS down held at its end,
    /// and the drawn bones the walk over both; the sight going up eases
    /// ADS up in over 0.1 s as ADS down eases out, each held at the sight's
    /// fraction. Vacuous without `COD4_DIR`.
    #[test]
    fn the_m16s_tree_blends_its_main_clip_and_its_sight() {
        let Some((models, weapons)) = bodies() else {
            return;
        };
        let list: Vec<String> = vec!["m16_mp".into()];
        let mut view = Cod4View::default();
        let mut ps = ViewPs {
            pm_type: 0,
            weapon: 1,
            ammoclip: [30; 128],
            ..Default::default()
        };
        let f = view.frame(&ps, &list, None, weapons, models, 0);
        let rig = view.rigs[view.current.as_ref().unwrap()].clone().unwrap();
        let tree = &view.trees[&1].tree;
        let w = |tree: &FlatTree, n: usize| tree.state(n).map(|s| (s.weight, s.time));
        assert_eq!(w(tree, IDLE).map(|s| s.0), Some(1.0));
        assert_eq!(w(tree, ADS_DOWN), Some((1.0, 1.0)));
        assert_eq!(w(tree, ADS_UP), None);
        let both = rig.worlds(tree);
        let bones = f.frame.unwrap().draw.bone_sets;
        assert_eq!(bones[0], rig.skeleton.skin_matrices(&both, 0));
        // The sight's clips key `tag_ads` alone, which no main clip keys, so
        // the root's divide leaves each bone its own clip's: at the hip ADS
        // down's end holds `tag_ads` at rest, up its end carries the rig
        // about 5 units.
        let def = &rig.def;
        let keys = |n: usize| &def.parts[n].as_ref().unwrap().bones;
        assert_eq!(keys(ADS_UP), &["tag_ads"]);
        assert_eq!(keys(ADS_DOWN), &["tag_ads"]);
        assert!(!keys(IDLE).iter().any(|b| b == "tag_ads"));
        let off = |a: &[(Vec3, Quat)], b: &[(Vec3, Quat)]| {
            a.iter()
                .zip(b)
                .map(|(a, b)| a.0.distance(b.0))
                .fold(0.0f32, f32::max)
        };
        let mut idle = tree.clone();
        idle.set_goal_weight(ADS_DOWN, 0.0, 0.0, 0.0, false);
        let alone = rig.worlds(&idle);
        assert!(off(&both, &alone) < 1e-6, "{}", off(&both, &alone));
        let mut up = idle.clone();
        up.set_goal_weight(ADS_UP, 1.0, 0.0, 0.0, false);
        up.set_time(ADS_UP, 1.0);
        let raised = off(&rig.worlds(&up), &alone);
        assert!((4.9..5.0).contains(&raised), "{raised}");
        ps.pm_flags = PMF_SIGHT;
        ps.pos_frac = 0.25;
        view.frame(&ps, &list, None, weapons, models, 50);
        let tree = &view.trees[&1].tree;
        let (up, t) = w(tree, ADS_UP).unwrap();
        assert!((up - 0.5005).abs() < 1e-6, "{up}");
        assert_eq!(t, 0.25);
        assert_eq!(w(tree, ADS_DOWN), Some((0.5, 0.75)));
        ps.pos_frac = 1.0;
        view.frame(&ps, &list, None, weapons, models, 150);
        let tree = &view.trees[&1].tree;
        assert_eq!(w(tree, ADS_UP), Some((1.0, 1.0)));
        assert_eq!(w(tree, ADS_DOWN), None);
    }

    /// The RPG draws `viewmodel_rpg7_rocket` at the gun's `tag_clip` with
    /// a round in its clip, none once fired, and again a reload's
    /// `reloadShowRocketTime` (100 ms) in. Vacuous without `COD4_DIR`.
    #[test]
    fn the_launcher_draws_its_rocket_while_loaded() {
        let Some((models, weapons)) = bodies() else {
            return;
        };
        let list: Vec<String> = vec!["rpg_mp".into()];
        let def = weapons["rpg_mp"].view.clone().unwrap();
        assert_eq!(def.rocket.as_deref(), Some("viewmodel_rpg7_rocket"));
        let n = &def.numbers;
        assert_eq!((n.reload_time, n.reload_show_rocket_time), (3292, 100));
        let mut view = Cod4View::default();
        let mut ps = ViewPs {
            pm_type: 0,
            weapon: 1,
            ammoclip: [1; 128],
            ..Default::default()
        };
        let mut drawn = |ps: &ViewPs, ms: i32| {
            let f = view.frame(ps, &list, None, weapons, models, ms);
            f.frame.unwrap().models.map(|m| m.len())
        };
        assert_eq!(drawn(&ps, 0), Some(3), "loaded");
        ps.ammoclip = [0; 128];
        assert_eq!(drawn(&ps, 16), Some(2), "fired");
        ps.weaponstate = WEAPON_RELOADING;
        ps.weapon_time = 3292 - 50;
        assert_eq!(drawn(&ps, 32), None, "not yet");
        ps.weapon_time = 3292 - 101;
        assert_eq!(drawn(&ps, 48), Some(3), "the reload's round");
        // The graft point is the gun's own bone, not a new root.
        let gun = &models[&def.gun(0).1.key];
        assert!(gun.bones.iter().any(|b| b.name == "tag_clip"));
    }

    /// The sniper rifles' guns hide once their overlay zooms in past
    /// 0.01 (`CG_AddViewWeapon`, cod4-client-view.md 4.6), up the sight
    /// and down it, their models handed over with the next drawn frame;
    /// the M16's sight never hides it. Vacuous without `COD4_DIR`.
    #[test]
    fn a_scoped_rifle_hides_its_gun_under_the_overlay() {
        let Some((models, weapons)) = bodies() else {
            return;
        };
        let snipers = ["m40a3_mp", "remington700_mp", "dragunov_mp", "barrett_mp"];
        let list: Vec<String> = snipers
            .iter()
            .chain(&["m16_mp"])
            .map(|s| s.to_string())
            .collect();
        for (k, w) in list.iter().enumerate() {
            let n = weapons[w].view.as_ref().unwrap().numbers.clone();
            let scoped = k < snipers.len();
            assert_eq!(n.overlay_reticle && n.overlay_material, scoped, "{w}");
            let mut view = Cod4View::default();
            let mut ps = ViewPs {
                pm_type: 0,
                weapon: k as u32 + 1,
                ammoclip: [30; 128],
                ..Default::default()
            };
            // up the sight from the hip in 400 steps, then down it
            const N: i32 = 400;
            let at = |step: i32| match step <= N {
                true => (step as f32 / N as f32, true),
                false => ((2 * N - step) as f32 / N as f32, false),
            };
            let mut drawn = Vec::new();
            let mut models_at = Vec::new();
            for step in 0..=2 * N {
                let (frac, up) = at(step);
                ps.pos_frac = frac;
                ps.pm_flags = if up { PMF_SIGHT } else { 0 };
                let f = view.frame(&ps, &list, None, weapons, models, step * 16);
                if let Some(f) = &f.frame {
                    drawn.push(step);
                    if f.models.is_some() {
                        models_at.push(step);
                    }
                }
            }
            if !scoped {
                assert_eq!(drawn.len(), 2 * N as usize + 1, "{w}");
                continue;
            }
            assert_eq!(models_at, [0], "{w}");
            assert!(drawn.len() < 2 * N as usize - 20, "{w}: {}", drawn.len());
            for step in 0..=2 * N {
                let (frac, up) = at(step);
                let f = if up {
                    n.ads_zoom_in_frac
                } else {
                    n.ads_zoom_out_frac
                };
                // the zoom passes 0.01 at a lerp of `1 - f + 0.01 f`
                let edge = 1.0 - f + 0.01 * f;
                if (frac - edge).abs() < 1e-4 {
                    continue;
                }
                assert_eq!(
                    drawn.contains(&step),
                    frac < edge,
                    "{w}: step {step}, {n:?}"
                );
            }
        }
    }

    /// The plain MP5's gun hides the ACOG and reflex sight its model
    /// carries (its `hideTags`), and a melee's two anims graft the knife
    /// at `tag_knife_attach` and play the knife clips, the gun coming back
    /// once `weapAnim` does. Vacuous without `COD4_DIR`.
    #[test]
    fn hidden_tags_and_the_melee_knife() {
        let Some((models, weapons)) = bodies() else {
            return;
        };
        let list: Vec<String> = ["mp5_mp", "mp5_acog_mp"].map(String::from).to_vec();
        let def = |w: &str| weapons[w].view.clone().unwrap();
        let mats = |w: &str| models[&def(w).gun(0).1.key].lods[0].materials.join(" ");
        assert!(def("mp5_mp").gun(0).1.key.starts_with("viewmodel_mp5_mp#"));
        assert!(!mats("mp5_mp").contains("acog") && !mats("mp5_mp").contains("red_dot"));
        assert!(mats("mp5_acog_mp").contains("acog_lens"));
        let mut view = Cod4View::default();
        let mut ps = ViewPs {
            pm_type: 0,
            weapon: 1,
            ammoclip: [30; 128],
            ..Default::default()
        };
        let drawn = |view: &mut Cod4View, ps: &ViewPs, ms: i32| {
            let f = view.frame(ps, &list, None, weapons, models, ms);
            f.frame.unwrap().models.map(|m| m.len())
        };
        assert_eq!(drawn(&mut view, &ps, 0), Some(2));
        ps.weap_anim = 8 | ANIM_TOGGLEBIT;
        assert_eq!(drawn(&mut view, &ps, 50), Some(3), "the knife comes out");
        assert_eq!(view.anim().unwrap().1.node, 7);
        assert_eq!(drawn(&mut view, &ps, 100), None, "the same rig");
        ps.weap_anim = 0;
        assert_eq!(drawn(&mut view, &ps, 150), Some(2), "the knife goes");
        // The swing's clip keeps running until it ends: a step past its end
        // holds it just short of 1, the next at 1, and the frame after
        // that reads it finished and plays idle (the switch runs before
        // the step, 0x456fd2).
        assert_eq!(view.anim().unwrap().1.node, 7);
        assert_eq!(drawn(&mut view, &ps, 1000), None);
        assert_eq!(drawn(&mut view, &ps, 1016), None);
        assert_eq!(view.anim().unwrap().1.node, 7);
        assert_eq!(drawn(&mut view, &ps, 1032), None);
        assert_eq!(view.anim().unwrap().1.node, IDLE);
    }

    /// A tag straight ahead of the eye in view space lands ahead along
    /// the view in the world.
    #[test]
    fn view_tags_land_along_the_view() {
        let basis = crate::camera::basis(0.7, -0.3);
        let eye = Vec3::new(100.0, -40.0, 60.0);
        let (p, q) = tag_to_world((Vec3::new(0.0, 0.0, -20.0), Quat::IDENTITY), eye, basis);
        assert!((p - (eye + basis.0 * 20.0)).length() < 1e-4, "{p}");
        // The view's -Z is the world's forward.
        assert!((q * Vec3::NEG_Z).dot(basis.0) > 0.9999);
    }

    /// The gun's offset and angles over a scripted run: walking, turning,
    /// the sight up and down, a sprint, the crouch and prone offsets, a
    /// lean, a landing, a hit, the gun spring and a reload, on a hip
    /// rifle, a sighted rifle and a scoped one. Pinned bit for bit off the
    /// build that first drew the view weapon, repinned when the night
    /// vision states (frames 350..370) went.
    #[test]
    fn the_gun_place_holds_over_a_scripted_run() {
        let base = ViewNumbers {
            ads_bob_factor: 0.3,
            ads_aim_pitch: 1.5,
            move_ofs: [[-1.0, 0.5, -0.8], [-0.6, 0.4, -0.5], [-2.0, 0.0, 1.0]],
            move_rot: [[2.0, -1.5, 0.75], [1.0, -1.0, 0.5], [4.0, 3.0, -2.0]],
            stance_ofs: [[0.0; 3], [-0.5, 0.3, -1.2], [-1.5, 0.6, -2.5]],
            move_min_speed: [20.0, 10.0, 0.0],
            rot_min_speed: [30.0, 15.0, 5.0],
            move_rate: [6.0, 3.5],
            rot_rate: [8.0, 2.5],
            idle_amount: [10.0, 60.0],
            idle_speed: [0.5, 1.2],
            idle_factor: [0.6, 0.3],
            sway: [
                [8.0, 6.0, 0.4, 0.6, 0.2, 0.3],
                [4.0, 9.0, 0.1, 0.15, 0.05, 0.08],
            ],
            ..Default::default()
        };
        let guns = [
            ViewNumbers {
                idle_amount: [0.0, 0.0],
                ..base.clone()
            },
            ViewNumbers {
                aim_down_sight: true,
                ..base.clone()
            },
            ViewNumbers {
                aim_down_sight: true,
                overlay_reticle: true,
                ..base
            },
        ];
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        // each value to 1/1024 unit: libm's sin and cos differ in the last
        // bits between platforms (Windows' CRT against glibc)
        let mut eat = |x: f32| {
            for b in ((x * 1024.0).round() as i32).to_le_bytes() {
                hash = (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
            }
        };
        let mut dump = String::new();
        for n in &guns {
            let mut g = GunState::default();
            for i in 0..400i32 {
                let t = i as f32;
                let ms = [16, 17, 17, 0, 33, 50][(i % 6) as usize];
                let frac = match i {
                    60..80 => (i - 60) as f32 / 20.0,
                    80..120 => 1.0,
                    120..130 => 1.0 - (i - 120) as f32 / 10.0,
                    300..310 => 0.37,
                    _ => 0.0,
                };
                let angles = Vec3::new((t * 0.05).sin() * 30.0, t * 1.7 - 180.0, 0.0);
                let mut ps = ViewPs {
                    pm_type: 0,
                    pos_frac: frac,
                    bob_cycle: (i as u32 * 7) & 0xff,
                    xyspeed: (t * 0.9).min(190.0) * if (200..220).contains(&i) { 0.0 } else { 1.0 },
                    speed: 190.0,
                    angles,
                    drawn_angles: angles,
                    ..Default::default()
                };
                if (140..170).contains(&i) {
                    ps.pm_flags |= PMF_SPRINT;
                }
                match i {
                    170..200 => {
                        (ps.eflags, ps.view_height_target, ps.view_height_current) =
                            (EF_CROUCH, 40, 40.0)
                    }
                    200..240 => {
                        (ps.eflags, ps.view_height_target, ps.view_height_current) =
                            (EF_PRONE, 11, 11.0 + (240 - i).min(20) as f32)
                    }
                    _ => {}
                }
                if (240..280).contains(&i) {
                    ps.leanf = ((i - 240) as f32 / 40.0 * 6.0).sin() * 0.9;
                }
                if (100..115).contains(&i) {
                    ps.leanf = -0.5;
                }
                if (280..300).contains(&i) {
                    ps.land = (-12.0, (i - 280) * 25);
                }
                if (310..330).contains(&i) {
                    let d = crate::play::cod4_kick::DamageKick {
                        pitch: 4.0,
                        roll: -3.0,
                        time: 1,
                    };
                    ps.damage = Some((d, (i - 310) * 30));
                }
                if (85..100).contains(&i) {
                    ps.gun_kick = [0.8 - (i - 85) as f32 * 0.05, 0.2];
                }
                if (330..350).contains(&i) {
                    ps.weaponstate = WEAPON_RELOADING;
                }
                let (o, a) = g.place(&ps, n, ms);
                dump += &format!("{i} {o:?} {a:?}\n");
                o.to_array().into_iter().chain(a).for_each(&mut eat);
            }
        }
        if let Some(path) = std::env::var_os("GUN_PIN_DUMP") {
            std::fs::write(path, dump).unwrap();
        }
        assert_eq!(hash, 0xae3b_9249_87aa_11ca, "{hash:#x}");
    }
}
