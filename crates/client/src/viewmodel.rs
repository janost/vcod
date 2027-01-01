//! The first-person weapon rig: loading the hands, gun and clips, and the
//! walk bob and mouse sway. No rendering or windowing types.

use std::collections::HashMap;
use std::sync::Arc;
use vcod_common::asset_source::AssetSource;
use vcod_common::fguard;
use vcod_common::turretpose::{GoalWeight, set_goal, step_goal};
use vcod_common::{model, skeleton, weapon, xanim, xmodel};

/// A weapon's clips, each bound to the rig's skeleton.
pub type ViewAnims = HashMap<weapon::WeaponAnim, (Arc<xanim::XAnim>, skeleton::AnimBinding)>;

/// The skeleton and clips are shared with [`RigCache`]'s copy; the pose is
/// this rig's own.
pub struct ViewWeapon {
    pub skeleton: Arc<skeleton::Skeleton>,
    pub pose: skeleton::PoseBuffer,
    pub def: weapon::WeaponDef,
    /// Missing entries fall back to Idle's clip.
    pub anims: Arc<ViewAnims>,
}

/// Every rig loaded this session, by weapon file and hands override. A failed
/// load is remembered too.
#[derive(Default)]
pub struct RigCache {
    /// Keyed by (weapon file, hands override).
    rigs: HashMap<(String, Option<String>), Option<CachedRig>>,
    parts: Parts,
}

/// Parsed files by name, shared across rigs. A failed read or parse is
/// remembered as `None`.
#[derive(Default)]
pub(crate) struct Parts {
    weapons: HashMap<String, Option<Arc<xmodel::WeaponKeys>>>,
    models: HashMap<String, Option<Arc<model::Model>>>,
    anims: HashMap<String, Option<Arc<xanim::XAnim>>>,
}

impl Parts {
    fn weapon(&mut self, fs: &dyn AssetSource, name: &str) -> Option<Arc<xmodel::WeaponKeys>> {
        self.weapons
            .entry(name.to_string())
            .or_insert_with(|| {
                let text = fs.read(&format!("weapons/mp/{name}"))?;
                Some(Arc::new(xmodel::parse_weapon(&vcod_common::text::latin1(
                    &text,
                ))))
            })
            .clone()
    }

    pub fn model(&mut self, fs: &dyn AssetSource, name: &str) -> Option<Arc<model::Model>> {
        let held = (self.models.values().flatten())
            .map(|m| m.mesh_bytes())
            .sum();
        self.models
            .entry(name.to_ascii_lowercase())
            .or_insert_with(|| match model::load_within(fs, name, held) {
                Ok(m) => Some(Arc::new(m)),
                Err(e) => {
                    log::warn!("viewmodel {name}: {e:#}");
                    None
                }
            })
            .clone()
    }

    pub fn anim(
        &mut self,
        fs: &dyn AssetSource,
        name: &str,
        key: &str,
    ) -> Option<Arc<xanim::XAnim>> {
        self.anims
            .entry(name.to_string())
            .or_insert_with(|| match xanim::load(fs, name) {
                Ok(a) => Some(Arc::new(a)),
                Err(e) => {
                    log::warn!("xanim {name} ({key}): {e:#}");
                    None
                }
            })
            .clone()
    }
}

/// Hands then gun, shared between the cache and whoever draws them.
pub type ViewModels = Arc<[Arc<model::Model>]>;

struct CachedRig {
    models: ViewModels,
    rig: Option<ViewWeapon>,
}

impl RigCache {
    /// [`load_with`] through the cache; a hit hands back the
    /// same models and a fresh rig (pose seeded with idle).
    pub fn load(
        &mut self,
        fs: &dyn AssetSource,
        name: &str,
        hands_model: Option<&str>,
    ) -> Option<(ViewModels, Option<Box<ViewWeapon>>)> {
        let key = (name.to_string(), hands_model.map(str::to_string));
        let entry = self.rigs.entry(key).or_insert_with(|| {
            load_with(&mut self.parts, fs, name, hands_model).map(|(models, rig)| CachedRig {
                models,
                rig: rig.map(|r| *r),
            })
        });
        let cached = entry.as_ref()?;
        Some((
            cached.models.clone(),
            cached.rig.as_ref().map(|r| Box::new(r.fresh())),
        ))
    }

    /// A download reopened the search path; a pak may replace a model or a
    /// clip under the same name.
    pub fn clear(&mut self) {
        self.rigs.clear();
        self.parts = Parts::default();
    }
}

/// [`load_with`] off empty parts.
#[cfg(test)]
pub fn load_view_weapon(
    fs: &dyn AssetSource,
    name: &str,
    hands_model: Option<&str>,
) -> Option<(ViewModels, Option<Box<ViewWeapon>>)> {
    load_with(&mut Parts::default(), fs, name, hands_model)
}

/// `None` if a model is missing; the inner `None` means only the anims are. `hands_model`
/// replaces the file's `handModel`, as `ps.viewmodelIndex` names the hands
/// (cod11-gsc-object-model.md, "`setViewmodel` reaches `ps.viewmodelIndex`").
fn load_with(
    parts: &mut Parts,
    fs: &dyn AssetSource,
    name: &str,
    hands_model: Option<&str>,
) -> Option<(ViewModels, Option<Box<ViewWeapon>>)> {
    let weapon = parts.weapon(fs, name)?;
    let hands = match hands_model {
        Some(h) => h.strip_prefix("xmodel/").unwrap_or(h),
        None => weapon.get("handModel")?,
    };
    let mut hands = (*parts.model(fs, hands)?).clone();
    xmodel::apply_viewhands_placeholder_override(&mut hands);
    let gun = parts.model(fs, weapon.get("gunModel")?)?;
    let models: ViewModels = [Arc::new(hands), gun].into();
    let animated = load_anims(parts, fs, &weapon, &models).map(Box::new);
    Some((models, animated))
}

/// A clip that is unnamed or fails to load plays idle. Without idle the rig is
/// dropped and the viewmodel draws in bind pose.
fn load_anims(
    parts: &mut Parts,
    fs: &dyn AssetSource,
    weapon: &xmodel::WeaponKeys,
    models: &[Arc<model::Model>],
) -> Option<ViewWeapon> {
    let [hands, gun] = models else {
        return None;
    };
    // Same order as set_viewmodel, so bone_sets[i] matches model i. The gun
    // hangs off `tag_weapon` whatever its root: the carbine's is `tag_origin`.
    let skeleton = skeleton::Skeleton::build_grafted(&[(hands, None), (gun, Some("tag_weapon"))]);

    let mut anims = ViewAnims::new();
    for which in weapon::WeaponAnim::ALL {
        let key = which.key();
        let named = |key| weapon.get(key).map(|n| n.trim()).filter(|n| !n.is_empty());
        let Some(name) = named(key).or_else(|| named(which.alias()?)) else {
            log::debug!("weapon: no {key}, that state will play idle");
            continue;
        };
        if let Some(anim) = parts.anim(fs, name, key) {
            let binding = skeleton.bind(&anim);
            anims.insert(which, (anim, binding));
        }
    }
    if !anims.contains_key(&weapon::WeaponAnim::Idle) {
        log::warn!("no idle anim loaded; drawing the viewmodel statically");
        return None;
    }

    Some(ViewWeapon::new(
        Arc::new(skeleton),
        Arc::new(anims),
        weapon::WeaponDef::from_map(weapon),
    ))
}

impl ViewWeapon {
    /// `anims` must hold Idle.
    fn new(
        skeleton: Arc<skeleton::Skeleton>,
        anims: Arc<ViewAnims>,
        def: weapon::WeaponDef,
    ) -> ViewWeapon {
        // Seeded with idle: a first clip that keys only `tag_torso` (a sight
        // already rising at the spawn) would leave the arms at the zeroed bind.
        let mut pose = skeleton::PoseBuffer::new(&skeleton);
        let (idle, binding) = &anims[&weapon::WeaponAnim::Idle];
        pose.apply(idle, binding, 0.0);
        ViewWeapon {
            pose,
            skeleton,
            def,
            anims,
        }
    }

    /// The same weapon at rest: shared skeleton and clips, new pose.
    pub fn fresh(&self) -> ViewWeapon {
        ViewWeapon::new(self.skeleton.clone(), self.anims.clone(), self.def.clone())
    }

    /// The sight layer (xanim-v14-format.md, "The sight layer"), `AdsUp` at `frac` and `AdsDown` at
    /// `1 - frac` by their weights `sight`, and the main clip at weight 1. A weapon without a sight
    /// and a UO bipod weapon have no such layer (UO cgame 0x30042da7).
    pub fn pose(&mut self, frac: f32, sight: [f32; 2], main: weapon::WeaponAnim, main_pos: f32) {
        use weapon::WeaponAnim;
        let anims = self.anims.clone();
        let layered = self.def.aim_down_sight && !self.def.deploys();
        let times = [(WeaponAnim::AdsUp, frac), (WeaponAnim::AdsDown, 1.0 - frac)];
        let sight: Vec<_> = times
            .iter()
            .zip(sight)
            .filter(|&(_, weight)| layered && weight > 0.0)
            .filter_map(|((which, t), weight)| {
                let (clip, binding) = anims.get(which)?;
                let t = fguard::clamp(*t, 0.0, 1.0) * clip.duration();
                let at = (&**clip, binding, f64::from(clip.frame_pos(t, false)), 1.0);
                Some((at, weight))
            })
            .collect();
        let (main, main_pos) = match main {
            WeaponAnim::AdsUp | WeaponAnim::AdsDown => (WeaponAnim::Idle, 0.0),
            m => (m, main_pos),
        };
        let (clip, binding) = anims.get(&main).unwrap_or(&anims[&WeaponAnim::Idle]);
        let main = [(&**clip, binding, f64::from(main_pos), 1.0)];
        let mut nodes: Vec<_> = (sight.iter())
            .map(|(at, weight)| (std::slice::from_ref(at), *weight))
            .collect();
        nodes.push((&main, 1.0));
        self.pose.blend_nodes(&nodes);
    }
}

/// The weights of a weapon's `adsUpAnim` and `adsDownAnim` nodes.
#[derive(Default)]
pub struct SightWeights([Option<GoalWeight>; 2]);

impl SightWeights {
    /// A frame of `dt` seconds with the clip `up` names on its way to 1 and the other to 0, each
    /// over 0.5 s (cgame 0x30034240, 1.5 0x30035b00, UO 0x30042b50; the tree's step 0x30036e61).
    pub fn step(&mut self, up: bool, dt: f32) -> [f32; 2] {
        for (node, on) in self.0.iter_mut().zip([up, !up]) {
            set_goal(node, f32::from(u8::from(on)), 0.5);
            if let Some(n) = node {
                step_goal(n, dt);
            }
        }
        self.0.map(|n| n.map_or(0.0, |n| n.weight))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_kar98k_animates_through_a_fire_and_ads_cycle() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let (models, view_weapon) =
            load_view_weapon(&fs, "kar98k_mp", None).expect("kar98k viewmodel");
        assert_eq!(models.len(), 2);
        let mut w = view_weapon.expect("kar98k anim rig");
        assert!(
            w.anims.contains_key(&weapon::WeaponAnim::Idle),
            "the rig only exists when idle loaded"
        );

        use weapon::WeaponAnim::{AdsFire, Fire, Idle, Rechamber};
        for (which, frac) in [(Idle, 0.0), (Fire, 0.0), (Rechamber, 0.0), (AdsFire, 1.0)] {
            let clip = w.anims[&which].0.clone();
            let mut poses = Vec::new();
            for step in 0..=20 {
                let frame = clip.frame_pos(clip.duration() * step as f32 / 20.0, false);
                w.pose(frac, [frac, 1.0 - frac], which, frame);
                for (i, model) in models.iter().enumerate() {
                    let mats = w.pose.skin_matrices(&w.skeleton, i);
                    assert_eq!(mats.len(), model.bones.len(), "model {i} bone count");
                    assert!(mats.iter().all(|m| m.is_finite()), "{which:?} step {step}");
                }
                poses.push(w.pose.skin_matrices(&w.skeleton, 1));
            }
            // a static rig would be a silent failure
            assert!(
                which == Idle || poses.iter().any(|p| p != &poses[0]),
                "{which:?} never moved the gun"
            );
        }
    }

    /// Model-space `tag_flash` (X forward, Y left, Z up) after the sight layer
    /// at `frac` and the idle clip on top, as a frame at rest draws it.
    fn rest_flash(w: &mut ViewWeapon, frac: f32) -> glam::Vec3 {
        w.pose(frac, [frac, 1.0 - frac], weapon::WeaponAnim::Idle, 0.0);
        let bi = w.skeleton.bone_index("tag_flash").expect("tag_flash");
        w.pose.bone_world(&w.skeleton, bi).0
    }

    /// The carbine's gun root is `tag_origin`, so it moves only through the
    /// `tag_weapon` graft.
    #[test]
    fn hip_holds_the_gun_low_right_and_the_sight_centres_it() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        for name in ["kar98k_mp", "m1carbine_mp"] {
            let (_, rig) = load_view_weapon(&fs, name, None).expect("viewmodel");
            let mut w = rig.expect("anim rig");
            let hip = rest_flash(&mut w, 0.0);
            assert!(hip.y < -2.0 && hip.z < -2.0, "{name} hip {hip}");
            let sight = rest_flash(&mut w, 1.0);
            assert!(
                sight.y.abs() < 0.5 && sight.z.abs() < 1.0,
                "{name} sight {sight}"
            );
        }
    }

    /// A rig that leaves `tag_torso` at its zeroed bind puts `tag_weapon`
    /// behind the eye (docs/research/xanim-v14-format.md, "The sight layer").
    #[test]
    fn every_stock_weapon_rests_ahead_right_and_below() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            return;
        };
        let mut checked = 0;
        for path in fs.list_prefix("weapons/mp/") {
            let name = path.rsplit('/').next().unwrap();
            let Some((_, Some(mut w))) = load_view_weapon(&fs, name, None) else {
                continue;
            };
            w.pose(0.0, [0.0, 1.0], weapon::WeaponAnim::Idle, 0.0);
            let bi = w.skeleton.bone_index("tag_weapon").expect("tag_weapon");
            let p = w.pose.bone_world(&w.skeleton, bi).0;
            assert!(
                p.x > 2.0 && p.y < -1.0 && p.z < -2.0,
                "{name}: tag_weapon at rest {p}"
            );
            checked += 1;
        }
        assert!(checked >= 20, "only {checked} stock weapons had a rig");
    }

    /// The MP44's raise is cut before its pullout clip ends, with `tag_weapon`
    /// still turned, and its idle keys no rotation on it.
    #[test]
    fn idle_after_a_cut_raise_puts_the_gun_back_in_the_hands() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let (_, rig) = load_view_weapon(&fs, "mp44_mp", None).expect("mp44 viewmodel");
        let mut w = rig.expect("anim rig");
        let gun = |w: &ViewWeapon| {
            let bi = w.skeleton.bone_index("tag_flash").expect("tag_flash");
            w.pose.bone_world(&w.skeleton, bi).0
        };
        let anims = w.anims.clone();
        let (idle, idle_b) = &anims[&weapon::WeaponAnim::Idle];
        w.pose.apply(idle, idle_b, 0.0);
        let rest = gun(&w);
        let (raise, raise_b) = &anims[&weapon::WeaponAnim::Raise];
        w.pose
            .apply(raise, raise_b, raise.frame_pos(w.def.raise_time, false));
        w.pose.apply(idle, idle_b, 0.0);
        let after = gun(&w);
        assert!(
            after.distance(rest) < 0.01,
            "muzzle {after} after the raise, {rest} at rest"
        );
    }

    #[test]
    fn rig_cache_shares_the_load_and_hands_out_fresh_rigs() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let mut cache = RigCache::default();
        let (m1, r1) = cache.load(&fs, "kar98k_mp", None).expect("kar98k");
        let r1 = r1.expect("rig");
        let (m2, r2) = cache.load(&fs, "kar98k_mp", None).expect("cached kar98k");
        let r2 = r2.expect("rig");
        assert!(Arc::ptr_eq(&m1, &m2), "the models come from the cache");
        assert!(Arc::ptr_eq(&r1.anims, &r2.anims), "the clips are shared");
        assert!(Arc::ptr_eq(&r1.skeleton, &r2.skeleton));

        let (us, _) = cache
            .load(&fs, "kar98k_mp", Some("xmodel/viewmodel_hands_us"))
            .expect("kar98k with US hands");
        assert!(!Arc::ptr_eq(&m1, &us), "other hands are another entry");
        assert!(cache.load(&fs, "no_such_weapon_mp", None).is_none());
        assert!(cache.load(&fs, "no_such_weapon_mp", None).is_none());
    }

    #[test]
    fn rigs_share_parsed_parts_by_name() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let mut cache = RigCache::default();
        let us = Some("xmodel/viewmodel_hands_us");
        let ru = Some("xmodel/viewmodel_hands_russian");
        let (_, a) = cache.load(&fs, "kar98k_mp", us).expect("kar98k, us");
        let (_, b) = cache.load(&fs, "kar98k_mp", ru).expect("kar98k, russian");
        let idle = |r: &Option<Box<ViewWeapon>>| {
            r.as_ref().expect("rig").anims[&weapon::WeaponAnim::Idle]
                .0
                .clone()
        };
        assert!(Arc::ptr_eq(&idle(&a), &idle(&b)), "one parse of the clip");
        cache.load(&fs, "m1carbine_mp", us).expect("carbine, us");
        assert_eq!(cache.parts.models.len(), 4, "two hands, two guns");
        assert_eq!(cache.parts.weapons.len(), 2);
    }

    /// Such a sight keys only `tag_torso`.
    #[test]
    fn a_fresh_rig_holds_the_idle_arms() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let (_, rig) = load_view_weapon(&fs, "m1carbine_mp", None).expect("carbine viewmodel");
        let mut w = rig.expect("anim rig");
        w.pose(0.5, [1.0, 0.0], weapon::WeaponAnim::AdsUp, 0.0);
        let at = |w: &ViewWeapon, bone: &str| {
            let bi = w.skeleton.bone_index(bone).expect(bone);
            w.pose.bone_world(&w.skeleton, bi).0
        };
        let reach = at(&w, "bip01 l hand").distance(at(&w, "tag_torso"));
        assert!(
            reach > 5.0,
            "the left hand collapsed onto tag_torso: {reach}"
        );
    }

    #[test]
    fn hands_override_replaces_the_file_hand_model() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let (own, _) = load_view_weapon(&fs, "m1carbine_mp", None).expect("carbine viewmodel");
        let (us, rig) = load_view_weapon(&fs, "m1carbine_mp", Some("xmodel/viewmodel_hands_us"))
            .expect("carbine with the US hands");
        assert_eq!(us.len(), 2);
        // The hand files share one mesh and differ in their sleeve skins.
        assert_ne!(
            us[0].materials(),
            own[0].materials(),
            "hands must come from the override"
        );
        assert!(us[0].materials().iter().any(|m| m == "viewsleeves_new.tga"));
        assert_eq!(us[1].name, own[1].name, "the gun stays the file's");
        assert!(rig.is_some_and(|w| w.anims.contains_key(&weapon::WeaponAnim::Idle)));
    }

    mod uo {
        use super::*;

        /// They key `tag_torso` in every clip: `adsUpAnim` alone ends 3 units
        /// left of the eye and 2 up.
        #[test]
        fn uo_rigs_centre_the_sight_in_the_blend_with_idle() {
            let Some(fs) = vcod_common::testing::uo_fs() else {
                return;
            };
            for name in ["gewehr43_mp", "svt40_mp"] {
                let (_, rig) = load_view_weapon(&fs, name, None).expect("viewmodel");
                let mut w = rig.expect("anim rig");
                let hip = rest_flash(&mut w, 0.0);
                assert!(hip.y < -1.0 && hip.z < -2.0, "{name} hip {hip}");
                let sight = rest_flash(&mut w, 1.0);
                assert!(
                    sight.y.abs() < 1.0 && sight.z.abs() < 2.5,
                    "{name} sight {sight}"
                );
            }
        }

        /// The dp28 names its deploy clip as `adsUpAnim` too.
        #[test]
        fn a_uo_bipod_weapon_takes_no_sight_layer() {
            let Some(fs) = vcod_common::testing::uo_fs() else {
                return;
            };
            // the binoculars' keys are `adsDeployAnim` and the like
            for name in ["dp28_mp", "binoculars_mp", "binoculars_artillery_mp"] {
                let (_, rig) = load_view_weapon(&fs, name, None).expect("viewmodel");
                let rig = rig.expect("anim rig");
                use weapon::WeaponAnim::{LmgBreakdown, LmgDeploy, LmgDeployed};
                for which in [LmgDeployed, LmgDeploy, LmgBreakdown] {
                    assert!(rig.anims.contains_key(&which), "{name}: {which:?}");
                }
            }
            let (_, rig) = load_view_weapon(&fs, "dp28_mp", None).expect("viewmodel");
            let mut w = rig.expect("anim rig");
            assert!(w.anims.contains_key(&weapon::WeaponAnim::AdsUp));
            assert_eq!(rest_flash(&mut w, 1.0), rest_flash(&mut w, 0.0));
        }
    }
}
