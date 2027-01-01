//! The CoD4 view weapon, renderer-free (docs/research/cod4-client-view.md 4): the hands and gun the
//! drawn playerstate holds, their tree stepped, sampled and composed as `iw3mp.exe` does
//! (cod4-player-anims.md 12), and the gun's place off the view.
//!
//! [`ViewDef`] is what a zone gives a weapon (built at load, the zones dropped after); [`Cod4View`]
//! holds the rigs and the state the frames step.

use glam::{Mat3, Mat4, Quat, Vec3};
use std::collections::HashMap;
use std::sync::Arc;
use vcod_cod4::xanimcalc::Parts;
use vcod_cod4::xanimtree::{Clock, FlatTree};
use vcod_common::fguard::clamp;
use vcod_common::model::Model;
use vcod_common::net::snapshot::ViewOwner;
use vcod_common::playerpose::Cod4Arith;
use vcod_common::{skeleton, xanim::XAnim};

use crate::cod2_viewmodel::ViewFrame;
use crate::cod4_fly::WeaponModels;
use crate::play::cod4_players::WeaponTags;
use crate::play::cod4_predict::OwnRules;
use crate::renderer::VmDraw;
use crate::viewmodel::ViewModels;

use vcod_cod4::net::flags::{
    EF_CROUCH, EF_PRONE, EF_TURRET, PM_DEAD, PM_INTERMISSION, PM_SPECTATOR,
};
/// `pm_flags`: the sight is up.
pub(crate) const PMF_SIGHT: u32 = 0x10;
/// `weapFlags`: the off hand's weapon is out (`BG_GetViewmodelWeaponIndex`).
const WF_OFFHAND: u32 = 2;
/// The cgame's night vision states (25, 26) are left out: 1.7 MP never enters them (cod4-combat.md
/// 10.2.3.1).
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

/// `cg_fov`'s default (iw3mp.exe 0x43ad70). `cg_gun_x/y/z` default 0 (0x43beb7..).
pub const CG_FOV: f32 = 65.0;

/// `cg_fov`, `cg_fovScale` and `cg_fovMin`.
#[derive(Clone, Copy, Debug)]
pub struct FovDvars {
    pub fov: f32,
    pub scale: f32,
    pub least: f32,
}

impl Default for FovDvars {
    fn default() -> Self {
        Self {
            fov: CG_FOV,
            scale: 1.0,
            least: 10.0,
        }
    }
}

impl FovDvars {
    pub fn read(shell: &crate::console::shell::Shell) -> Self {
        Self {
            fov: shell.cvar_f32("cg_fov"),
            scale: shell.cvar_f32("cg_fovScale"),
            least: shell.cvar_f32("cg_fovMin"),
        }
    }
}

/// The newer snapshot's fields, `fWeaponPosFrac`, the velocity and `leanf` lerped as
/// `CG_InterpolatePlayerState` lerps them; the view angles are the scene's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewPs {
    pub client_num: u32,
    pub owner: ViewOwner,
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
    /// `aimSpreadScale` is 0..255.
    pub aim_spread_scale: f32,
    pub perks: u32,
    pub grenade_time_left: i32,
    pub spread_override: i32,
    pub spread_override_state: i32,
    /// The feet, and `otherFlags` (2 following, 4 our own view).
    pub origin: Vec3,
    pub other_flags: u32,
    /// `play::cod4_kick::Swayed`'s angles and lag of the gun.
    pub gun_angles: [f32; 3],
    pub gun_lag: [f32; 3],
    /// `landChange` and the ms since (cod4-client-view.md 14).
    pub land: (f32, i32),
    /// The turret a gunner is locked to (1023 none).
    pub viewlocked: u32,
    pub viewlocked_ent: u32,
    /// The gun's forward in the view's frame (forward, left, up) while a sight's lerp turns it off
    /// the view (`CalculateWeaponPosition_SaveOffsetAngles`); `None` when it points along the view.
    pub gun_dir: Option<[f32; 3]>,
    /// How long the crosshair has been on the player it names, as of its last sighting, ms.
    pub name_seen: i32,
}

impl Default for ViewPs {
    fn default() -> Self {
        ViewPs {
            client_num: 0,
            owner: ViewOwner::default(),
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
            gun_angles: [0.0; 3],
            gun_lag: [0.0; 3],
            land: (0.0, i32::MAX),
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

    /// `iw3mp.exe` 0x4548b0: a round in `ps.weapon`'s clip, or a reload past `reloadShowRocketTime`
    /// (cod4-client-view.md 4.7).
    fn shows_rocket(&self, n: &ViewNumbers, clip: Option<i32>) -> bool {
        let reloading = (WEAPON_RELOADING..=11).contains(&self.weaponstate);
        clip.is_some_and(|c| c != 0)
            || reloading && n.reload_time - self.weapon_time > n.reload_show_rocket_time
    }

    /// Not a spectator's, the intermission's or a turret gunner's (`CG_AddViewWeapon`).
    pub fn draws_gun(&self) -> bool {
        !matches!(self.pm_type, PM_SPECTATOR | PM_INTERMISSION) && self.eflags & EF_TURRET == 0
    }
}

/// `WeaponDef`'s fields the view weapon reads (cod4-client-view.md 4.1).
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
    pub position_reload_trans_time: i32,
    /// Stand, ducked, prone: the move offset, the stance offset (ducked
    /// and prone only), each move's min speed.
    pub move_ofs: [[f32; 3]; 3],
    pub stance_ofs: [[f32; 3]; 3],
    pub move_min_speed: [f32; 3],
    /// `posMoveRate`, `posProneMoveRate`.
    pub move_rate: [f32; 2],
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
            position_reload_trans_time: w.ads_reload_trans_time(),
            move_ofs: w.stance_moves(),
            stance_ofs: [[0.0; 3], ducked_ofs, prone_ofs],
            move_min_speed: w.move_min_speeds(),
            move_rate: w.pos_move_rates(),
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
    /// The xmodel's name, with `#` and the `hideTags` appended when it hides parts. A camo whose
    /// geometry is slot 0's draws slot 0's model, `swap` naming its materials.
    pub key: String,
    /// The slot's own xmodel name.
    pub model: String,
    /// (slot 0's material, this slot's) wherever they differ.
    pub swap: Vec<(String, String)>,
}

/// What a zone gives one weapon's view: models by name, the 33 clips by node and the numbers.
pub struct ViewDef {
    /// `gunModel[0..16]`, `None` where a slot is empty; slot 0 is set.
    pub guns: Vec<Option<ViewGun>>,
    /// The tags whose surfaces every slot's gun hides.
    pub hide_tags: Vec<String>,
    pub hands: Option<String>,
    /// `knifeModel`, grafted at `tag_knife_attach` while a melee plays.
    pub knife: Option<String>,
    /// `rocketModel`, grafted at `tag_clip` while the launcher holds a round.
    pub rocket: Option<String>,
    /// Node `n`'s clip; an empty view anim plays idle's
    /// (`CG_CreateWeaponViewModelXAnim`). `None` where no zone holds it.
    pub anims: Vec<Option<Arc<XAnim>>>,
    /// The same clips as 1.7's sampler reads them.
    pub parts: Vec<Option<Arc<Parts>>>,
    /// `WeaponDef` +0xd0, which a weapon with no sight still holds at its end.
    pub ads_down: bool,
    pub clip_name: String,
    pub numbers: ViewNumbers,
    /// `notetrackSoundMap` (`WeaponDef` +232 keys, +264 values): a view clip's notetrack, lower
    /// case, and the alias it plays (`iw3mp.exe` 0x454a70).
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

/// One weapon's hands and gun grafted at `tag_weapon` (the rocket at `tag_clip`, the knife at
/// `tag_knife_attach`), each node's clip bound to the skeleton and its rate.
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
                .map(|(m, _)| Arc::new((*m).clone()))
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

    /// The locals `DObjCalcAnim` (iw3mp.exe 0x5875f0) leaves off `tree`, composed in the client's
    /// arithmetic. A bone no leaf reaches keeps its bind local.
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
    /// Before the perks (`iw3mp.exe` 0x4539d0): the clip's length in whole ms over its
    /// `g_animRateOffsets` time, 0 for a time of 0, 1 for a node with no time.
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

/// `WeaponRunXModelAnims`' switch: the node a `weapAnim` (toggle bit off) starts; `None` for 0 and
/// 1, which wait for the running clip.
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
/// `perk_weapReloadMultiplier`'s default (iw3mp.exe 0x40dd4d).
const PERK_RELOAD_MULTIPLIER: f32 = 0.5;
const WEAPON_RECHAMBERING: u32 = 6;

/// `iw3mp.exe` 0x453a40 (cod4-client-view.md 4.7): Sleight of Hand in a reload state (7..=11),
/// Double Tap while rechambering (the client's own `perk_weapRateMultiplier`), else 1.
fn perk_divisor(ps: &ViewPs, own: &OwnRules) -> f32 {
    match ps.weaponstate {
        7..=11 if ps.perks & PERK_FAST_RELOAD != 0 => PERK_RELOAD_MULTIPLIER,
        WEAPON_RECHAMBERING if ps.perks & PERK_ROF != 0 => own.rate,
        _ => 1.0,
    }
}

/// One weapon's view tree as the cgame keeps it (`iw3mp.exe` 0x748658): its leaves' clocks and
/// weights, the `weapAnim` last acted on (`None` for the -1 a wait leaves), the main node last
/// started.
struct ViewTree {
    def: Arc<ViewDef>,
    tree: FlatTree,
    prev: Option<u32>,
    anim: ViewAnim,
    own: OwnRules,
}

impl ViewTree {
    /// `CG_RegisterWeapon` (0x4543ce..0x454498): idle at weight 1 and rate 1, ADS down at weight 1
    /// held at its end when the weapon names one.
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
            own: OwnRules::default(),
        }
    }

    /// 0x453a40: `node` restarts toward weight 1 over `crossfade` seconds; every other main node
    /// goes toward 0 at rate 1.
    fn start(&mut self, node: usize, crossfade: f32, ps: &ViewPs) {
        let divisor = perk_divisor(ps, &self.own);
        let mut rate = self.def.rate(node);
        if divisor != 1.0 {
            rate /= divisor;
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

    /// `PlayADSAnim` (0x453b30): neither clip runs on its own, up held at `frac`, down at `1 -
    /// frac`.
    fn play_ads(&mut self, frac: f32, up: bool) {
        let w = |on: bool| if on { 1.0 } else { 0.0 };
        self.tree.set_goal_weight(ADS_UP, w(up), 0.1, 0.0, false);
        self.tree.set_goal_weight(ADS_DOWN, w(!up), 0.1, 0.0, false);
        self.tree.set_time(ADS_UP, frac);
        self.tree.set_time(ADS_DOWN, (1.0 - f64::from(frac)) as f32);
    }

    /// `WeaponRunXModelAnims` (0x453c70), `last` the weapon it last ran for (0x79e6b0). A 0 or 1
    /// waits while any main node has not finished, a 1 cutting in over 0.5 s, then starts idle.
    /// Returns whether it acted (and `last` moves).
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

    /// The frame's step (0x583bf0): the main node's seconds before and after it.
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

/// The notetracks of `clip` in `[from, to)` seconds, a looping clip's in every cycle; `end` is the
/// clip's own, which `iw3mp.exe` 0x454ae0 skips.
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

/// The gun's place off the view as the frames carry it (cod4-client-view.md 4.3, which says what is
/// verified).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct GunState {
    /// Forward, left, up; `CG_Respawn` (0x445fa0) zeroes it.
    move_offset: [f32; 3],
    owner: ViewOwner,
    /// The sight-up flag: the sight is going up.
    to_ads: bool,
    /// `cg.oldTime`, 0 in a fresh cgame.
    last_ms: i32,
}

/// How much of the move offset shows: all on the hip, fading out over the sight's first half.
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

impl GunState {
    /// `cg.frametime` (0x4527df): a level's first frame is as long as the server time, so a demo
    /// opens with a crouched player's gun in its place.
    fn frametime(&mut self, now: i32) -> i32 {
        let last = std::mem::replace(&mut self.last_ms, now);
        now.wrapping_sub(last).max(0)
    }

    /// The offset (forward, left, up) off the eye (0x455340).
    fn place(&mut self, ps: &ViewPs, n: &ViewNumbers, frame_ms: i32) -> Vec3 {
        if std::mem::replace(&mut self.owner, ps.owner) != ps.owner {
            self.move_offset = [0.0; 3];
        }
        let slot = stance_slot(ps);
        let mut goal = ps
            .run_share(n.move_min_speed[slot])
            .map_or([0.0; 3], |s| n.move_ofs[slot].map(|v| v * s));
        let low = match ps.view_height_target {
            40 => Some(1),
            11 => Some(2),
            _ => None,
        };
        if let Some(low) = low {
            goal = std::array::from_fn(|k| goal[k] + n.stance_ofs[low][k]);
        }
        let rate = n.move_rate[usize::from(ps.view_height_current == 11.0)];
        let dt = frame_ms as f32 * 0.001;
        for (cur, goal) in self.move_offset.iter_mut().zip(goal) {
            *cur = vcod_cod4::pmove::aim::ease(*cur, goal, rate, dt);
        }
        let share = hip_share(ps.pos_frac);
        Vec3::from(sum3(&[
            lean_offset(ps),
            self.move_offset.map(|v| v * share),
            [0.0, -ps.gun_lag[1], ps.gun_lag[2]],
            landing_dip(ps),
        ]))
    }
}

/// Along the rolled view's right, gone as the sight comes up.
fn lean_offset(ps: &ViewPs) -> [f32; 3] {
    if ps.leanf == 0.0 || ps.pos_frac >= 1.0 {
        return [0.0; 3];
    }
    let lean = lean_curve(ps.leanf);
    let (s, c) = (-(lean + lean)).to_radians().sin_cos();
    let dist = (1.0 - ps.pos_frac) * lean * 1.6;
    [0.0 * dist, -c * dist, -s * dist]
}

/// On the world's up (iw3mp.exe 0x455500, cod4-client-view.md 14), turned into the view's frame.
fn landing_dip(ps: &ViewPs) -> [f32; 3] {
    let dip = crate::play::cod4_kick::gun_dip(ps.land);
    let (s, c) = ps.drawn_angles.x.to_radians().sin_cos();
    [-s * dip, 0.0 * dip, c * dip]
}

/// `CG_GetViewFov` (cod4-client-view.md 4.3): 90 at the intermission, 55 on a turret, times
/// `cg_fovScale`, at least `cg_fovMin`.
pub fn view_fov(ps: &ViewPs, n: Option<&ViewNumbers>, to_ads: bool, d: FovDvars) -> f32 {
    let mut fov = d.fov;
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
    (fov * d.scale).max(d.least)
}

/// At any sight fraction, either way the sight moves.
pub fn widest_view_fov(ps: &ViewPs, n: Option<&ViewNumbers>, d: FovDvars) -> f32 {
    let fov = match ps.pm_type == PM_INTERMISSION {
        true => 90.0,
        false => n
            .filter(|n| n.aim_down_sight)
            .map_or(d.fov, |n| n.ads_zoom_fov.max(d.fov)),
    };
    (fov * d.scale).max(d.least)
}

/// The weapon, the hands, the `gunModel[]` slot drawn, and whether the rocket and the knife are on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RigKey {
    weapon: String,
    hands: String,
    camo: usize,
    rocket: bool,
    knife: bool,
}

/// The gun's tags are in view space (X right, Y up, -Z forward).
pub struct Cod4ViewFrame {
    pub frame: Option<ViewFrame>,
    pub fov: f32,
    pub tags: WeaponTags,
    /// `tag_laser`, else `tag_flash` (0x43a940).
    pub laser: Option<(Vec3, Quat)>,
    /// The aliases the main clip's notetracks mapped this frame.
    pub sounds: Vec<String>,
    /// [`ViewPs::gun_dir`] for the crosshair.
    pub gun_dir: Option<[f32; 3]>,
    /// The hands' `tag_camera`, forward, left and up off the view of [`ViewPs::drawn_angles`]: the
    /// view the rest of this frame is relative to (cod4-client-view.md 17.1).
    pub camera: Mat4,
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
    pub fov: FovDvars,
    pub own_rules: OwnRules,
    last_ms: Option<i32>,
    /// The weapon list the clip slots were built for, and the slots.
    clip_slots: (Vec<String>, Vec<usize>),
    /// A new rig's models that came while the scope hid the gun, handed
    /// over with the next drawn frame.
    pending_models: Option<ViewModels>,
}

impl Cod4View {
    /// A frame the caller does not draw (third person): its models wait for the next drawn frame,
    /// as a scope's do.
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

    /// For a free spectator or a new renderer; a new map takes a new [`Cod4View`].
    pub fn clear(&mut self) {
        self.current = None;
        self.trees.clear();
        self.last_weapon = None;
    }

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

    /// `list` is the gamestate's weapon list, `hands_cs` names `CS_MODELS + viewmodelIndex`. The
    /// frame is `None` when no gun draws.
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
        let frametime = self.gun.frametime(time_ms);
        let name = crate::play::cod4::weapon_name(list, ps.view_weapon());
        let def = name.and_then(|w| weapons.get(w)?.view.clone());
        let mut out = Cod4ViewFrame {
            frame: None,
            fov: view_fov(
                ps,
                def.as_ref().map(|d| &d.numbers),
                self.gun.to_ads,
                self.fov,
            ),
            tags: WeaponTags::default(),
            laser: None,
            sounds: Vec::new(),
            gun_dir: None,
            camera: Mat4::IDENTITY,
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
        tree.own = self.own_rules;
        // The view is made before the gun steps, off the last frame's pose (0x451c92).
        if let Some(b) = rig.skeleton.bone_index("tag_camera") {
            let (p, q) = rig.worlds(&tree.tree)[b];
            out.camera = Mat4::from_rotation_translation(q, p);
        }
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
        // No gun while the sight's overlay is in (`iw3mp.exe` 0x457010, 0x45707b); the pose, the
        // tags and the notetracks still step.
        let hidden = reticle_zoom(ps.pos_frac, n, self.gun.to_ads).is_some();
        // `CalculateWeaponPostion_PositionToADS`.
        if frac == 1.0 {
            self.gun.to_ads = false;
        } else if frac == 0.0 {
            self.gun.to_ads = true;
        }
        let offset = self.gun.place(ps, n, frametime);
        // The gun turns off `ps.viewangles` (0x457256), its place off the
        // drawn view's axis (0x4551f0).
        let axes = |a: [f32; 3]| {
            Mat3::from_cols_array_2d(&vcod_common::pmove::aim::angles_to_axis_msvc(a))
        };
        let turned = axes(ps.drawn_angles.to_array()).transpose()
            * axes(ps.angles.to_array())
            * axes(ps.gun_angles);
        // `cg.gunPitch` and `gunYaw` leave the view only while a non-overlay sight is up or coming
        // up.
        let from_camera = out.camera.inverse();
        if n.aim_down_sight && ps.pos_frac != 0.0 && !n.overlay_reticle {
            let dir = from_camera.transform_vector3(turned.x_axis);
            out.gun_dir = Some(dir.to_array());
        }
        let transform = crate::play::view::axis_transform(Vec3::ZERO, [Vec3::X, Vec3::Y, Vec3::Z])
            * from_camera
            * Mat4::from_translation(offset)
            * Mat4::from_mat3(turned);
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
        out.laser = tag("tag_laser").or(out.tags.flash);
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

/// `CG_GetWeapReticleZoom` (`iw3mp.exe` 0x430120), off the sight's lerp past `1 - adsZoomInFrac`
/// (`adsZoomOutFrac` going down); `None` at 0.01 or less, or without an overlay.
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

/// `basis` is `camera::basis`' forward, right, up; view space is X right, Y up, -Z forward.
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

    /// mp_crash's models and weapon models for every weapon the tests here draw, loaded once.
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
                    crate::cod4_fly::load_bodies(install.home(), "mp_crash", &ents).unwrap();
                Some((models, weapons))
            })
            .as_ref()
    }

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
            laser: None,
            sounds: Vec::new(),
            gun_dir: None,
            camera: Mat4::IDENTITY,
        };
        let mut v = Cod4View::default();
        v.undrawn(out);
        assert!(v.pending_models.is_some());
    }

    /// It floors at `cg_fovMin`.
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
        let fov = |f, to_ads| view_fov(&ps(f), Some(&n), to_ads, FovDvars::default());
        assert_eq!(fov(0.0, true), CG_FOV);
        assert_eq!(fov(0.4, true), CG_FOV);
        assert!((fov(0.75, true) - 57.5).abs() < 1e-4);
        assert_eq!(fov(0.75, false), CG_FOV);
        assert_eq!(fov(1.0, false), 50.0);
        let turret = ViewPs {
            eflags: EF_TURRET,
            ..ps(0.0)
        };
        assert_eq!(view_fov(&turret, Some(&n), true, FovDvars::default()), 55.0);
        // as a server's script sets them, out of their bounds and in
        let mut shell = crate::console::shell::Shell::cod4();
        let mut hip = |name, value| {
            shell.server_set(name, value);
            let d = FovDvars::read(&shell);
            (
                view_fov(&ps(0.0), Some(&n), true, d),
                widest_view_fov(&ps(0.0), Some(&n), d),
            )
        };
        assert_eq!(hip("cg_fov", "95"), (65.0, 65.0), "cg_fov past 80");
        assert_eq!(hip("cg_fov", "80"), (80.0, 80.0), "cg_fov");
        assert_eq!(hip("cg_fovScale", "1.125"), (90.0, 90.0), "cg_fovScale");
        assert_eq!(hip("cg_fovMin", "100"), (100.0, 100.0), "cg_fovMin");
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

    /// Node 9, 2 s of `reloadTime`: frames 12 and 37 of its 60; twice as fast under Sleight of Hand
    /// (`perks` 4).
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

    #[test]
    fn the_perks_divide_the_rates_of_the_states_they_speed() {
        let mut shell = crate::console::shell::Shell::cod4();
        shell.server_set("perk_weapRateMultiplier", "0.25");
        let own = OwnRules::read(&shell);
        let divisor = |ps: &ViewPs| perk_divisor(ps, &own);
        let ps = |weaponstate, perks| ViewPs {
            weaponstate,
            perks,
            ..Default::default()
        };
        for state in 7..=11 {
            assert_eq!(divisor(&ps(state, PERK_FAST_RELOAD)), 0.5);
            assert_eq!(divisor(&ps(state, PERK_ROF)), 1.0);
        }
        assert_eq!(divisor(&ps(6, PERK_ROF)), 0.25);
        assert_eq!(divisor(&ps(6, PERK_FAST_RELOAD)), 1.0);
        assert_eq!(divisor(&ps(5, PERK_ROF | PERK_FAST_RELOAD)), 1.0);
        assert_eq!(divisor(&ps(7, 0)), 1.0);
    }

    /// `None` on a frame that hands none.
    fn gun_materials(f: &Cod4ViewFrame) -> Option<Vec<String>> {
        let m = f.frame.as_ref()?.models.as_ref()?;
        Some(m[1].lods[0].materials.clone())
    }

    /// The AK-47's gold (6) and Blue Tiger (3) draw slot 0's mesh; the MP5's camo keeps its
    /// `hideTags`; an empty slot draws slot 0.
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

    /// cod4-player-anims.md 12: ADS up eases in over 0.1 s as ADS down eases out.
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
        // The sight's clips key `tag_ads` alone, which no main clip keys: up its end carries the
        // rig about 5 units.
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

    /// A reload shows the rocket again at its `reloadShowRocketTime` (100 ms).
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

    /// cod4-client-view.md 4.6; the models are handed over with the next drawn frame. The M16's
    /// sight hides nothing.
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

    /// `hideTags` leave the MP5's sights out; a melee grafts the knife and drops it again.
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
        // A step past the clip's end holds it just short of 1, and only the frame after 1 reads it
        // finished: the switch runs before the step (0x456fd2).
        assert_eq!(view.anim().unwrap().1.node, 7);
        assert_eq!(drawn(&mut view, &ps, 1000), None);
        assert_eq!(drawn(&mut view, &ps, 1016), None);
        assert_eq!(view.anim().unwrap().1.node, 7);
        assert_eq!(drawn(&mut view, &ps, 1032), None);
        assert_eq!(view.anim().unwrap().1.node, IDLE);
    }

    /// Seen from the view before its turn the gun does not move; the clip starts and ends at rest.
    #[test]
    fn a_melees_tag_camera_turns_the_view_and_not_the_gun() {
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
        let mut turns = Vec::new();
        for ms in (0..2000).step_by(16) {
            ps.weap_anim = if ms == 160 { 8 | ANIM_TOGGLEBIT } else { 0 };
            let f = view.frame(&ps, &list, None, weapons, models, ms);
            let axes = crate::play::view::axis_transform(Vec3::ZERO, [Vec3::X, Vec3::Y, Vec3::Z]);
            let gun = axes * f.camera * axes.inverse() * f.frame.unwrap().draw.transform;
            assert!(gun.abs_diff_eq(axes, 1e-3), "{ms} ms: {gun}");
            turns.push(
                f.camera
                    .to_scale_rotation_translation()
                    .1
                    .angle_between(Quat::IDENTITY),
            );
        }
        let peak = turns.iter().copied().fold(0.0, f32::max).to_degrees();
        assert!(peak > 15.0, "the melee turned the view {peak} degrees");
        assert!(
            turns[10] < 1e-3 && turns[12] > 0.01,
            "off the last pose: {turns:?}"
        );
        assert!(turns[0] < 1e-3 && turns.last().is_some_and(|t| *t < 1e-3));
    }

    #[test]
    fn view_tags_land_along_the_view() {
        let basis = crate::camera::basis(0.7, -0.3);
        let eye = Vec3::new(100.0, -40.0, 60.0);
        let (p, q) = tag_to_world((Vec3::new(0.0, 0.0, -20.0), Quat::IDENTITY), eye, basis);
        assert!((p - (eye + basis.0 * 20.0)).length() < 1e-4, "{p}");
        // The view's -Z is the world's forward.
        assert!((q * Vec3::NEG_Z).dot(basis.0) > 0.9999);
    }

    #[test]
    fn running_moves_the_gun() {
        let n = ViewNumbers {
            move_ofs: [[-1.0, 2.0, -0.5]; 3],
            stance_ofs: [[0.0; 3], [0.0, 0.0, -1.0], [0.0; 3]],
            move_rate: [6.0; 2],
            ..ViewNumbers::default()
        };
        let mut g = GunState::default();
        let run = ViewPs {
            xyspeed: 190.0,
            gun_lag: [0.0, 0.25, 0.5],
            ..ViewPs::default()
        };
        let mut at =
            |ps: ViewPs, frames: i32| (0..frames).map(|_| g.place(&ps, &n, 16).to_array()).last();
        assert_eq!(at(run, 300), Some([-1.0, 1.75, 0.0]));
        let ps = ViewPs {
            pos_frac: 0.25,
            ..run
        };
        assert_eq!(at(ps, 1), Some([-0.5, 0.75, 0.25]), "a rising sight");
        let ps = ViewPs {
            pos_frac: 0.5,
            ..run
        };
        assert_eq!(at(ps, 1), Some([0.0, -0.25, 0.5]), "half way up the sight");
        let ps = ViewPs {
            weaponstate: WEAPON_RELOADING,
            eflags: EF_CROUCH,
            view_height_target: 40,
            ..run
        };
        assert_eq!(at(ps, 300), Some([0.0, -0.25, -0.5]), "a crouched reload");
        let mut g = GunState::default();
        let first = g.frametime(18_550);
        let opened = g.place(&ps, &n, first).to_array();
        assert_eq!(opened, [0.0, -0.25, -0.5], "a demo opens");
        let ps = ViewPs {
            owner: ViewOwner::life(3, 1),
            ..ps
        };
        let killcam = g.place(&ps, &n, 0).to_array();
        assert_eq!(killcam, [0.0, -0.25, 0.5], "another man's gun");
    }
}
