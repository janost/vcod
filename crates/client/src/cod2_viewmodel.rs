//! The CoD2 view weapon's rig, clips and tags (docs/research/cod2-weapons.md, "The view weapon");
//! its place off the view is `play::cod2_gun`'s. Not modelled: the crossfade between main clips.

use std::collections::HashMap;
use std::sync::Arc;
use vcod_common::asset_source::AssetSource;
use vcod_common::fguard;

use glam::{Mat4, Quat, Vec3, Vec4};
use vcod_cod2::net::protocol::CS_WEAPONS;
use vcod_cod2::net::{ConfigStrings, Frame, PlayerView};
use vcod_cod2::ps;
use vcod_cod2::weapon::{self, WeaponDef, node};
use vcod_common::{model, skeleton, xanim};

use crate::renderer::VmDraw;
use crate::viewmodel::ViewModels;

/// `pm_flags`: the binoculars are up (`BG_GetViewmodelWeaponIndex`, Mac
/// 0x7b226).
const PMF_BINOCULARS: i32 = 0x20000;
use vcod_cod2::net::flags::PMF_OFFHAND;
/// `pm_flags`: the sight is up.
const PMF_SIGHT: i32 = 0x40;
/// On a turret, no view weapon (`CG_AddViewWeapon`, Mac 0x1da2f8).
use vcod_cod2::net::flags::EF_TURRET_STANCE as EF_TURRET;
/// The sight drops once a reload's `weaponTime` is past `adsReloadTransTime`.
const WEAPON_RELOADING: i32 = 5;
/// `pm_type` 4 (spectator) and 5 (intermission) draw no view weapon.
use vcod_cod2::pmove::pm_type::SPECTATOR as PM_SPECTATOR;

/// One weapon's hands and gun, its skeleton and its 22 clips by tree node.
pub struct Rig {
    pub models: ViewModels,
    pub skeleton: Arc<skeleton::Skeleton>,
    pub def: Arc<WeaponDef>,
    /// Indexed by node; 0 (the root) is `None`, as is a clip that failed.
    clips: Vec<Option<(Arc<xanim::XAnim>, skeleton::AnimBinding)>>,
    /// Each node's rate ([`WeaponDef::view_rate`]).
    rates: Vec<f32>,
}

impl Rig {
    fn clip(&self, n: usize) -> Option<&(Arc<xanim::XAnim>, skeleton::AnimBinding)> {
        self.clips.get(n)?.as_ref()
    }

    /// The node's clip has run its length: never for a looping clip.
    fn finished(&self, n: usize, t: f32) -> bool {
        self.clip(n)
            .is_none_or(|(c, _)| !c.looping && t >= c.duration())
    }
}

/// `CG_RegisterWeapon` (Mac 0x1d85cc): `hands` is an `xmodel/` name, else the file's `handModel`.
/// An empty anim key plays idle's clip. `Err` when the file, a model or idle is missing.
pub fn load_rig(fs: &dyn AssetSource, name: &str, hands: Option<&str>) -> anyhow::Result<Rig> {
    let def = weapon::load(fs, name)?.def;
    let gun = def.str("gunModel");
    anyhow::ensure!(!gun.is_empty(), "{name}: no gunModel");
    let hands = match hands {
        Some(h) => h.strip_prefix("xmodel/").unwrap_or(h).to_string(),
        None => def.str("handModel").to_string(),
    };
    anyhow::ensure!(!hands.is_empty(), "{name}: no hand model");
    anyhow::ensure!(!def.str("idleAnim").is_empty(), "{name}: no idle anim");
    let hands = model::load(fs, &hands)?;
    let gun = model::load(fs, gun)?;
    let skeleton = skeleton::Skeleton::build_grafted(&[(&hands, None), (&gun, Some("tag_weapon"))]);
    let mut loaded: HashMap<String, Option<Arc<xanim::XAnim>>> = HashMap::new();
    let mut clips = vec![None];
    let mut rates = vec![1.0];
    for n in 1..=weapon::VIEW_ANIM_KEYS.len() {
        let anim = def.view_anim(n);
        let clip = loaded
            .entry(anim.to_string())
            .or_insert_with(|| match xanim::load(fs, anim) {
                Ok(a) => Some(Arc::new(a)),
                Err(e) => {
                    log::warn!("{name}: xanim {anim}: {e:#}");
                    None
                }
            })
            .clone();
        let ms = clip.as_ref().map_or(0, |c| (c.duration() * 1000.0) as i32);
        rates.push(def.view_rate(n, ms));
        clips.push(clip.map(|c| {
            let b = skeleton.bind(&c);
            (c, b)
        }));
    }
    anyhow::ensure!(clips[node::IDLE].is_some(), "{name}: idle did not load");
    Ok(Rig {
        models: vec![hands, gun].into(),
        skeleton: Arc::new(skeleton),
        def: Arc::new(def),
        clips,
        rates,
    })
}

/// As `CG_WeaponRunXModelAnims` moves them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewAnim {
    pub node: usize,
    /// Seconds into the node's clip.
    pub t: f32,
    /// The `weapAnim` last acted on; `None` while a 0 waits for the running
    /// clip to finish.
    last: Option<i32>,
}

impl Default for ViewAnim {
    fn default() -> Self {
        ViewAnim {
            node: node::IDLE,
            t: 0.0,
            last: None,
        }
    }
}

impl ViewAnim {
    /// A changed number restarts its node; 0 waits for the running clip and then plays idle, or
    /// empty idle. Returns where the node's clock stood before: the start of the stretch its
    /// notetracks fire in.
    pub fn step(&mut self, rig: &Rig, weap_anim: i32, clip_empty: bool, dt: f32) -> f32 {
        if self.last != Some(weap_anim) {
            match weapon::view_node(weap_anim) {
                Some(n) => {
                    *self = ViewAnim {
                        node: n,
                        t: 0.0,
                        last: Some(weap_anim),
                    }
                }
                None if self.node < node::MAIN_END
                    && !matches!(self.node, node::IDLE | node::EMPTY_IDLE)
                    && !rig.finished(self.node, self.t) =>
                {
                    self.last = None;
                }
                None => {
                    let n = if clip_empty {
                        node::EMPTY_IDLE
                    } else {
                        node::IDLE
                    };
                    *self = ViewAnim {
                        node: n,
                        t: 0.0,
                        last: Some(weap_anim),
                    }
                }
            }
        }
        let from = self.t;
        self.t += dt * rig.rates.get(self.node).copied().unwrap_or(1.0);
        from
    }
}

/// In the order `CG_UpdateViewWeaponAnim` (Mac 0x1dd3fe) tests them.
const NOTE_SOUND_KEYS: [&str; 4] = [
    "noteTrackSoundA",
    "noteTrackSoundB",
    "noteTrackSoundC",
    "noteTrackSoundD",
];

/// `CG_UpdateViewWeaponAnim` over one frame's notetracks: a note named after a [`NOTE_SOUND_KEYS`]
/// key (any case) picks its alias, and every note from there on plays the pick again (cod2-sound.md
/// 7.8).
pub fn note_sounds(def: &WeaponDef, notes: &[&str]) -> Vec<String> {
    let mut alias: Option<&str> = None;
    let mut out = Vec::new();
    for note in notes {
        if let Some(k) = NOTE_SOUND_KEYS
            .iter()
            .find(|k| k.eq_ignore_ascii_case(note))
        {
            alias = Some(def.str(k)).filter(|a| !a.is_empty());
        }
        out.extend(alias.map(str::to_string));
    }
    out
}

/// `XAnimSetGoalWeightInternal` (Mac 0x3b59e) and `XAnimUpdateOldTime` (Mac 0x3b1b0).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Goal {
    weight: f32,
    goal: f32,
    /// Seconds left to the goal.
    left: f32,
}

impl Goal {
    /// A node at 0 starts at a thousandth of its goal. A fall to 0 takes the whole `time` (seconds)
    /// unless one already ends sooner; any other goal its share of the way left.
    fn set(&mut self, goal: f32, time: f32) {
        if time != 0.0 && self.weight == 0.0 {
            self.weight = goal * 0.001;
        }
        if goal == 0.0 {
            if self.goal != 0.0 || time < self.left {
                self.left = time;
                self.goal = 0.0;
            }
            return;
        }
        let w = self.weight;
        self.left = if goal < w {
            time * (w - goal) / w
        } else {
            time * (goal - w) / goal
        };
        self.goal = goal;
    }

    /// `dt` in seconds: the rest of the way over the time left; a weight under 1e-6 goes back to a
    /// thousandth of the goal.
    fn step(&mut self, dt: f32) {
        if self.left <= dt {
            self.weight = self.goal;
            self.left = 0.0;
            return;
        }
        self.weight += (self.goal - self.weight) * dt / self.left;
        if self.weight < 1e-6 {
            self.weight = self.goal * 0.001;
        }
        self.left -= dt;
    }
}

/// The sight layer's two nodes, ADS up (21) and ADS down (22): `CG_PlayADSAnim` (Mac 0x1d7bc0) sets
/// the goals every frame, over 0.5 s. A node no goal has touched stays untouched at a goal of 0, so
/// a fresh tree's first frame raises one node alone.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AdsBlend {
    nodes: [Option<Goal>; 2],
}

impl AdsBlend {
    /// One frame of `dt` seconds with the sight wanted up or down.
    pub fn step(&mut self, up: bool, dt: f32) {
        let goals = if up { [1.0, 0.0] } else { [0.0, 1.0] };
        for (n, goal) in self.nodes.iter_mut().zip(goals) {
            if n.is_none() && goal == 0.0 {
                continue;
            }
            let g = n.get_or_insert_with(Goal::default);
            g.set(goal, 0.5);
            g.step(dt);
        }
    }

    /// ADS up's and ADS down's weights.
    pub fn weights(&self) -> [f32; 2] {
        self.nodes.map(|n| n.map_or(0.0, |g| g.weight))
    }
}

/// A predicted playerstate's own, else lerped between the two snapshots
/// (`CG_InterpolatePlayerState`, Mac 0x1dd8b2, cod2-hud.md 18.1).
pub fn pos_frac(frame: &Frame, predicted: bool) -> f32 {
    let ps = &frame.snap.ps;
    match frame.prev {
        Some(p) if !predicted && p.ps.client_num == ps.client_num => {
            let a = p.ps.raw.f32_at(ps!("fWeaponPosFrac"));
            a + (ps.raw.f32_at(ps!("fWeaponPosFrac")) - a) * frame.frac
        }
        _ => ps.raw.f32_at(ps!("fWeaponPosFrac")),
    }
}

/// `CG_WeaponRunXModelAnims`: `pm_flags` 0x40 without the off hand, except while a reload's
/// `weaponTime` is still past `adsReloadTransTime`.
pub fn sight_up(ps: &PlayerView, def: &WeaponDef) -> bool {
    let reloading = ps.raw.i32_at(ps!("weaponstate")) == WEAPON_RELOADING
        && ps.raw.i32_at(ps!("weaponTime")) > def.int("adsReloadTransTime");
    !reloading && ps.pm_flags & PMF_SIGHT != 0 && ps.pm_flags & PMF_OFFHAND == 0
}

/// `BG_GetViewmodelWeaponIndex`: the binoculars under `pm_flags` 0x20000, the off hand's under
/// 0x10, else `ps.weapon`. `binoculars` is the first binoculars weapon's index, 0 for none.
pub fn view_weapon_index(ps: &PlayerView, binoculars: i32) -> i32 {
    if ps.pm_flags & PMF_BINOCULARS != 0 {
        binoculars
    } else if ps.pm_flags & PMF_OFFHAND != 0 {
        ps.raw.i32_at(ps!("offHandIndex"))
    } else {
        ps.weapon
    }
}

/// The sight layer for a weapon with `aimDownSight` (`adsUpAnim` at `frac`, `adsDownAnim` at `1 -
/// frac`, blended by `ads`), then the main node over it.
pub fn pose(rig: &Rig, pose: &mut skeleton::PoseBuffer, anim: &ViewAnim, ads: [f32; 2], frac: f32) {
    if rig.def.flag("aimDownSight") {
        let layers: Vec<skeleton::ClipAt> = [(node::ADS_UP, frac), (node::ADS_DOWN, 1.0 - frac)]
            .into_iter()
            .zip(ads)
            .filter(|&(_, w)| w > 0.0)
            .filter_map(|((n, t), w)| {
                let (c, b) = rig.clip(n)?;
                let t = fguard::clamp(t, 0.0, 1.0) * c.duration();
                Some((&**c, b, f64::from(c.frame_pos(t, false)), w))
            })
            .collect();
        match layers.as_slice() {
            [] => {}
            [(c, b, t, _)] => pose.apply(c, b, *t as f32),
            _ => pose.blend(&layers),
        }
    }
    let (c, b) = rig
        .clip(anim.node)
        .or_else(|| rig.clip(node::IDLE))
        .expect("a rig holds idle");
    pose.apply(c, b, c.frame_pos(anim.t, c.looping));
}

/// At rest in idle: what a fresh [`Cod2View::frame`] hands the renderer.
#[cfg(test)]
pub fn idle_draw(rig: &Rig, light_origin: Vec3) -> VmDraw {
    let mut p = skeleton::PoseBuffer::new(&rig.skeleton);
    pose(rig, &mut p, &ViewAnim::default(), [0.0, 1.0], 0.0);
    VmDraw {
        transform: view_axes(),
        light_origin,
        fov_x: 0.0,
        bone_sets: (0..rig.models.len())
            .map(|m| p.skin_matrices(&rig.skeleton, m))
            .collect(),
    }
}

/// X right, Y up, -Z forward.
pub fn view_axes() -> Mat4 {
    Mat4::from_cols(
        Vec4::new(0.0, 0.0, -1.0, 0.0),
        Vec4::new(-1.0, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 1.0, 0.0, 0.0),
        Vec4::W,
    )
}

/// A rig's weapon and hands names.
type RigKey = (String, Option<String>);

/// Every view model the level can draw, each once, for the renderer's preload at its gamestate
/// (`CG_RegisterWeapon`, Mac 0x1d85cc; cod2-client-perf.md, "The view weapon's first draw"). One
/// that does not load is left to the draw, which warns.
pub fn level_view_models(cs: &ConfigStrings, fs: &dyn AssetSource) -> Vec<model::Model> {
    let mut names: Vec<String> = Vec::new();
    for w in (1..).map_while(|i| cs.weapon_name(i)) {
        let Ok(def) = weapon::load(fs, w).map(|p| p.def) else {
            continue;
        };
        names.extend(
            [def.str("gunModel"), def.str("handModel")]
                .into_iter()
                .filter(|n| !n.is_empty())
                .map(str::to_string),
        );
    }
    names.extend(
        (1..256)
            .map_while(|i| cs.model(i))
            .filter_map(|n| n.strip_prefix("xmodel/"))
            .filter(|n| n.starts_with("viewmodel_"))
            .map(str::to_string),
    );
    let mut seen = std::collections::HashSet::new();
    names.retain(|n| seen.insert(n.to_ascii_lowercase()));
    names
        .iter()
        .filter_map(|n| model::load(fs, n).ok())
        .collect()
}

/// The loaded rigs and the drawn one's pose and clock.
#[derive(Default)]
pub struct Cod2View {
    rigs: HashMap<(String, Option<String>), Option<Arc<Rig>>>,
    /// The drawn rig's key, its pose and its clock.
    current: Option<(RigKey, skeleton::PoseBuffer, ViewAnim, AdsBlend)>,
    last_ms: Option<i32>,
    table: WeaponTable,
    /// The drawn rig's tags as the last frame posed them.
    tags: Option<ViewTags>,
    /// The notetrack sounds the last frame's clip crossed.
    sounds: Vec<String>,
}

/// The posed `tag_flash` and `tag_brass` in model space (position, rotation) and the CS 7 weapon
/// drawn (`CG_AddPlayerWeapon`, Mac 0x1d9c8e, `CG_EjectWeaponBrass`, Mac 0x1d80ba; cod2-weapons.md
/// 6, "Flash, brass and notetracks").
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewTags {
    pub weapon: i32,
    pub flash: Option<(Vec3, Quat)>,
    pub brass: Option<(Vec3, Quat)>,
}

/// The models when they changed since the last frame, and the draw, its fov left to the caller.
pub struct ViewFrame {
    pub models: Option<ViewModels>,
    pub draw: VmDraw,
}

impl Cod2View {
    /// The drawn view weapon's name.
    #[cfg(test)]
    pub(crate) fn drawn(&self) -> Option<&str> {
        self.current.as_ref().map(|((w, _), ..)| w.as_str())
    }

    /// Rigs loaded so far, misses included.
    #[cfg(test)]
    pub(crate) fn rigs_loaded(&self) -> usize {
        self.rigs.len()
    }

    /// As the last [`Self::frame`] posed them; `None` while no view weapon draws.
    pub fn tags(&self) -> Option<ViewTags> {
        self.tags
    }

    /// The notetrack sounds the last [`Self::frame`]'s clip crossed, once.
    pub fn take_sounds(&mut self) -> Vec<String> {
        std::mem::take(&mut self.sounds)
    }

    fn rig(&mut self, fs: &dyn AssetSource, key: &(String, Option<String>)) -> Option<Arc<Rig>> {
        self.rigs
            .entry(key.clone())
            .or_insert_with(|| match load_rig(fs, &key.0, key.1.as_deref()) {
                Ok(r) => Some(Arc::new(r)),
                Err(e) => {
                    log::warn!("cod2 viewmodel: {e:#}");
                    None
                }
            })
            .clone()
    }

    /// The weapon and hands `ps` draws, `None` when it draws none.
    fn key(
        ps: &PlayerView,
        cs: &ConfigStrings,
        binoculars: i32,
    ) -> Option<(String, Option<String>)> {
        if ps.pm_type >= PM_SPECTATOR || ps.eflags & EF_TURRET != 0 {
            return None;
        }
        let weapon = cs.weapon_name(view_weapon_index(ps, binoculars))?;
        let hands = cs
            .model(ps.raw.i32_at(ps!("viewmodelIndex")))
            .map(str::to_string);
        Some((weapon.to_string(), hands))
    }

    /// `predicted` when `frame`'s playerstate is the frame's prediction.
    pub fn frame(
        &mut self,
        frame: &Frame,
        fs: &dyn AssetSource,
        predicted: bool,
    ) -> Option<ViewFrame> {
        let dt = self
            .last_ms
            .map_or(0, |l| (frame.time_ms - l).clamp(0, 1000));
        self.last_ms = Some(frame.time_ms);
        self.tags = None;
        self.sounds.clear();
        let ps = &frame.snap.ps;
        self.table.sync(frame.configstrings, fs);
        let Some(key) = Self::key(ps, frame.configstrings, self.table.binoculars) else {
            self.current = None;
            return None;
        };
        let rig = self.rig(fs, &key)?;
        let mut models = None;
        if self.current.as_ref().is_none_or(|(k, ..)| *k != key) {
            let mut p = skeleton::PoseBuffer::new(&rig.skeleton);
            // Seeded with idle, so a first clip keying few bones holds arms.
            let (c, b) = rig.clip(node::IDLE).expect("a rig holds idle");
            p.apply(c, b, 0.0);
            self.current = Some((key, p, ViewAnim::default(), AdsBlend::default()));
            models = Some(rig.models.clone());
        }
        let (_, pose_buf, anim, ads) = self.current.as_mut().expect("set above");
        let weapon = view_weapon_index(ps, self.table.binoculars);
        let clip = usize::try_from(weapon)
            .ok()
            .and_then(|w| self.table.clips.get(w));
        let clip_empty = clip.is_some_and(|&c| ps.raw.ammoclip.get(c) == Some(&0));
        let from = anim.step(
            &rig,
            ps.raw.i32_at(ps!("weapAnim")),
            clip_empty,
            dt as f32 / 1000.0,
        );
        // The main clip's notes only: the sight layer's clips are set to
        // their times, not run through them.
        if let Some((c, _)) = rig.clip(anim.node) {
            let notes = crate::cod4_viewmodel::notes_crossed(c, from, anim.t);
            self.sounds = note_sounds(&rig.def, &notes);
        }
        let frac = pos_frac(frame, predicted);
        ads.step(sight_up(ps, &rig.def), dt as f32 / 1000.0);
        pose(&rig, pose_buf, anim, ads.weights(), frac);
        let tag = |name: &str| {
            let b = rig.skeleton.bone_index(name)?;
            Some(pose_buf.bone_world(&rig.skeleton, b))
        };
        self.tags = Some(ViewTags {
            weapon,
            flash: tag("tag_flash"),
            brass: tag("tag_brass"),
        });
        let bone_sets = (0..rig.models.len())
            .map(|m| pose_buf.skin_matrices(&rig.skeleton, m))
            .collect();
        Some(ViewFrame {
            models,
            draw: VmDraw {
                transform: view_axes(),
                light_origin: Vec3::from(frame.eye()),
                fov_x: 0.0,
                bone_sets,
            },
        })
    }
}

/// Configstring 7's weapons as the cgame's `bg_weaponDefs` index them; rebuilt when the string
/// changes.
#[derive(Default)]
struct WeaponTable {
    cs7: String,
    /// Index 0 is the default weapon's slot.
    clips: Vec<usize>,
    /// The first `weaponType` binoculars weapon, 0 for none.
    binoculars: i32,
}

impl WeaponTable {
    fn sync(&mut self, cs: &ConfigStrings, fs: &dyn AssetSource) {
        let cs7 = cs.get(CS_WEAPONS);
        if self.cs7 == cs7 && !self.clips.is_empty() {
            return;
        }
        let defs: Vec<Option<WeaponDef>> = (1..)
            .map_while(|i| cs.weapon_name(i))
            .map(|n| weapon::load(fs, n).ok().map(|p| p.def))
            .collect();
        let names = defs
            .iter()
            .map(|d| d.as_ref().map_or("", |d| d.str("clipName")));
        self.clips = std::iter::once(0)
            .chain(weapon::clip_indices(names))
            .collect();
        self.binoculars = defs
            .iter()
            .position(|d| {
                d.as_ref()
                    .is_some_and(|d| d.weap_type() == weapon::WEAPTYPE_BINOCULARS)
            })
            .map_or(0, |i| i as i32 + 1);
        self.cs7 = cs7.to_string();
    }
}

/// Degrees, lerped the short way between the two snapshots of the same client.
pub fn view_angles(frame: &Frame) -> [f32; 3] {
    let b = frame.snap.ps.viewangles;
    match frame.prev {
        Some(p) if p.ps.client_num == frame.snap.ps.client_num => {
            let a = p.ps.viewangles;
            [0, 1, 2].map(|i| {
                let d = (b[i] - a[i] + 180.0).rem_euclid(360.0) - 180.0;
                a[i] + d * frame.frac
            })
        }
        _ => b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::Msec;

    /// The misses included.
    #[test]
    fn a_reopened_search_path_drops_the_rigs() {
        let mut c = crate::cod2_client::Cod2Client::new(None);
        c.view.rigs.insert(("kar98k_mp".into(), None), None);
        assert_eq!(c.view.rigs_loaded(), 1);
        c.search_path_reopened();
        assert_eq!(c.view.rigs_loaded(), 0);
    }
    use vcod_common::pk3::Pk3Fs;
    use vcod_common::testing::cod2_fs;

    /// `snap + 0xe8` (ps+0xdc).
    #[test]
    fn the_sight_fraction_lerps_unless_predicted() {
        use vcod_cod2::net::delta::field_index;
        use vcod_cod2::net::fields::PLAYER_STATE_FIELDS;
        use vcod_cod2::net::{PlayerState2, SnapshotView};
        let snap = |pos: f32| {
            let mut raw = PlayerState2::default();
            raw.f[field_index(&PLAYER_STATE_FIELDS, "fWeaponPosFrac")] = pos.to_bits();
            SnapshotView {
                message_num: 0,
                server_time: Msec::ZERO,
                snap_flags: 0,
                ps: PlayerView::new(&raw, 0),
                entities: Vec::new(),
                clients: Vec::new(),
            }
        };
        let (prev, next) = (snap(0.2), snap(0.6));
        let cs = ConfigStrings::default();
        let f = Frame {
            snap: &next,
            prev: Some(&prev),
            time_ms: 0,
            frac: 0.25,
            configstrings: &cs,
        };
        assert!((pos_frac(&f, false) - 0.3).abs() < 1e-6);
        assert_eq!(pos_frac(&f, true), 0.6);
        let first = Frame { prev: None, ..f };
        assert_eq!(pos_frac(&first, false), 0.6);
    }

    /// A fresh tree raises the wanted node alone, from a thousandth.
    #[test]
    fn the_sight_clips_crossfade_over_half_a_second() {
        let close =
            |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 3e-3 && (a[1] - b[1]).abs() < 3e-3;
        let mut b = AdsBlend::default();
        b.step(false, 0.0);
        assert_eq!(b.weights(), [0.0, 0.001]);
        for _ in 0..50 {
            b.step(false, 0.01);
        }
        assert!(close(b.weights(), [0.0, 1.0]), "{:?}", b.weights());
        for _ in 0..25 {
            b.step(true, 0.01);
        }
        assert!(close(b.weights(), [0.5, 0.5]), "{:?}", b.weights());
        // Back down at the halfway mark: ADS down climbs the last half in
        // 0.25 s, ADS up falls from 0.5 over the whole 0.5 s.
        for _ in 0..25 {
            b.step(false, 0.01);
        }
        assert!(close(b.weights(), [0.25, 1.0]), "{:?}", b.weights());
        for _ in 0..26 {
            b.step(false, 0.01);
        }
        assert!(close(b.weights(), [0.0, 1.0]), "{:?}", b.weights());
    }

    fn fs() -> Option<Pk3Fs> {
        let fs = cod2_fs()?;
        vcod_cod2::model::register();
        Some(fs)
    }

    /// At rest every gun sits ahead of, right of and below the eye.
    #[test]
    fn every_stock_weapon_assembles_and_animates() {
        let Some(fs) = fs() else {
            return;
        };
        let mut built = 0;
        for path in fs.list_prefix("weapons/mp/") {
            let name = path.rsplit('/').next().unwrap();
            if name.is_empty() {
                continue;
            }
            let def = weapon::load(&fs, name).unwrap().def;
            if def.str("gunModel").is_empty() {
                continue;
            }
            let rig = load_rig(&fs, name, None).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            let hands = &rig.models[0];
            for m in rig.models.iter() {
                // every stock hands model carries 69 bones, past CoD1's 64
                let n = m.bones.len();
                assert!(n <= crate::renderer::VM_BONE_COUNT, "{name}: {n} bones");
            }
            let spread = hands
                .bones
                .iter()
                .map(|b| b.pos.length())
                .fold(0f32, f32::max);
            assert!(spread > 5.0, "{name}: the hands' bind stayed at the origin");
            let mut p = skeleton::PoseBuffer::new(&rig.skeleton);
            for n in 1..rig.clips.len() {
                let Some((c, b)) = rig.clip(n) else {
                    panic!("{name}: node {n} ({}) has no clip", def.view_anim(n));
                };
                for i in 0..=4 {
                    let t = c.duration() * i as f32 / 4.0;
                    p.apply(c, b, c.frame_pos(t, c.looping));
                    for (m, model) in rig.models.iter().enumerate() {
                        let mats = p.skin_matrices(&rig.skeleton, m);
                        assert_eq!(mats.len(), model.bones.len());
                        assert!(mats.iter().all(|m| m.is_finite()), "{name} node {n}");
                    }
                }
            }
            pose(&rig, &mut p, &ViewAnim::default(), [0.0, 1.0], 0.0);
            let bi = rig.skeleton.bone_index("tag_weapon").expect("tag_weapon");
            let at = p.bone_world(&rig.skeleton, bi).0;
            // A grenade's idle holds it low at the side; the placeholder
            // default weapon sits left.
            let held = def.weap_class() != 5 && name != "defaultweapon_mp";
            assert!(
                !held || (at.x > 2.0 && at.y < -1.0 && at.z < -2.0),
                "{name}: tag_weapon at rest {at}"
            );
            built += 1;
        }
        assert!(built >= 35, "only {built} stock weapons built a rig");
    }

    /// An empty key drops the pick.
    #[test]
    fn notetracks_pick_and_hold_the_weapon_sounds() {
        let text = b"WEAPONFILE\\noteTrackSoundA\\weap_a\\noteTrackSoundC\\weap_c";
        let def = weapon::parse("t", text, &[]).unwrap().def;
        assert!(note_sounds(&def, &["fire", "bolt"]).is_empty());
        assert_eq!(note_sounds(&def, &["NOTETRACKSOUNDA"]), ["weap_a"]);
        assert_eq!(
            note_sounds(&def, &["notetracksoundc", "bolt", "notetracksoundb", "x"]),
            ["weap_c", "weap_c"]
        );
    }

    /// One snapshot's frame of `weapon` (CS 7 index) under `weap_anim`.
    fn ps_frame(
        cs: &ConfigStrings,
        weapon: i32,
        weap_anim: i32,
        time_ms: i32,
        f: impl FnOnce(&Frame),
    ) {
        use vcod_cod2::net::delta::field_index;
        use vcod_cod2::net::fields::PLAYER_STATE_FIELDS;
        use vcod_cod2::net::{PlayerState2, SnapshotView};
        let mut raw = PlayerState2::default();
        raw.f[field_index(&PLAYER_STATE_FIELDS, "weapon")] = weapon as u32;
        raw.f[field_index(&PLAYER_STATE_FIELDS, "weapAnim")] = weap_anim as u32;
        raw.ammoclip = [5; 64];
        let snap = SnapshotView {
            message_num: 0,
            server_time: Msec::from_raw(time_ms),
            snap_flags: 0,
            ps: PlayerView::new(&raw, 0),
            entities: Vec::new(),
            clients: Vec::new(),
        };
        f(&Frame {
            snap: &snap,
            prev: None,
            time_ms,
            frac: 0.0,
            configstrings: cs,
        });
    }

    /// A fire clip carrying a `noteTrackSoundA` note.
    #[test]
    fn the_view_weapon_poses_its_tags_and_sounds_its_notetracks() {
        let Some(fs) = fs() else {
            return;
        };
        let gs = vcod_cod2::net::Gamestate2 {
            server_command_sequence: 0,
            configstrings: [(CS_WEAPONS as u16, "defaultweapon_mp kar98k_mp".to_string())].into(),
            baselines: Default::default(),
            client_num: 0,
            checksum_feed: 0,
        };
        let cs = ConfigStrings::from_gamestate(&gs);
        // kar98k's own file with a notetrack sound, and a note on its fire
        // clip's fourth frame.
        let text = vcod_common::text::latin1(&fs.read("weapons/mp/kar98k_mp").unwrap())
            .replace("\\noteTrackSoundA\\", "\\noteTrackSoundA\\weap_test_note");
        let types = weapon::player_anim_types(&vcod_common::text::latin1(
            &fs.read("mp/playeranimtypes.txt").unwrap(),
        ));
        let def = weapon::parse("kar98k_mp", text.as_bytes(), &types)
            .unwrap()
            .def;
        assert_eq!(def.str("noteTrackSoundA"), "weap_test_note");
        let mut rig = load_rig(&fs, "kar98k_mp", None).unwrap();
        rig.def = Arc::new(def);
        let (clip, _) = rig.clips[node::FIRE].take().unwrap();
        let mut clip = (*clip).clone();
        clip.notes.push(("noteTrackSoundA".into(), 3));
        let note_at = 3.0 / clip.framerate;
        assert!(clip.duration() > note_at, "{}", clip.duration());
        let binding = rig.skeleton.bind(&clip);
        rig.clips[node::FIRE] = Some((Arc::new(clip), binding));
        let mut view = Cod2View::default();
        view.rigs
            .insert(("kar98k_mp".into(), None), Some(Arc::new(rig)));

        ps_frame(&cs, 2, 0, 1000, |f| {
            view.frame(f, &fs, true).unwrap();
        });
        let tags = view.tags().expect("tags");
        assert_eq!(tags.weapon, 2);
        let (flash, brass) = (tags.flash.unwrap().0, tags.brass.unwrap().0);
        // The gun's model space: +X down the barrel.
        assert!(flash.x - brass.x > 10.0, "flash {flash} brass {brass}");
        assert!(view.take_sounds().is_empty());
        // The shot, then 10 ms frames past the note.
        let mut heard = Vec::new();
        for i in 0..20 {
            ps_frame(&cs, 2, 2, 1010 + i * 10, |f| {
                view.frame(f, &fs, true).unwrap();
            });
            for a in view.take_sounds() {
                heard.push((i, a));
            }
        }
        // The fire node starts at the shot's frame, 10 ms in.
        let due = ((note_at - 0.01) / 0.01).ceil() as i32;
        assert_eq!(heard, [(due, "weap_test_note".to_string())]);
        // No weapon, no tags.
        ps_frame(&cs, 0, 0, 1300, |f| {
            assert!(view.frame(f, &fs, true).is_none());
        });
        assert_eq!(view.tags(), None);
    }

    /// A reload's clip is stretched over `reloadTime`.
    #[test]
    fn weap_anim_drives_the_nodes() {
        let Some(fs) = fs() else {
            return;
        };
        let rig = load_rig(&fs, "kar98k_mp", None).unwrap();
        let mut a = ViewAnim::default();
        a.step(&rig, 0, false, 0.1);
        assert_eq!(a.node, node::IDLE);
        a.step(&rig, 2, false, 0.05);
        assert_eq!((a.node, a.t), (node::FIRE, 0.05));
        a.step(&rig, 0, false, 0.05);
        assert_eq!(a.node, node::FIRE, "fire runs out first");
        let fire = rig.clip(node::FIRE).unwrap().0.duration();
        for _ in 0..(fire / 0.05) as usize + 2 {
            a.step(&rig, 0, false, 0.05);
        }
        assert_eq!(a.node, node::IDLE);
        a.step(&rig, 0, true, 0.05);
        assert_eq!(a.node, node::IDLE, "a held 0 does not restart");
        a.step(&rig, 2 | weapon::ANIM_TOGGLEBIT, true, 0.0);
        a.step(&rig, 0, true, 10.0);
        a.step(&rig, 0, true, 0.0);
        assert_eq!(a.node, node::EMPTY_IDLE);
        a.step(&rig, 11, false, 0.5);
        let reload = rig.clip(node::RELOAD).unwrap().0.duration();
        let rate = reload * 1000.0 / rig.def.int("reloadTime") as f32;
        assert!((a.t - 0.5 * rate).abs() < 1e-3, "{} vs {}", a.t, 0.5 * rate);
    }
}
