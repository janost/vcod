//! CoD2 players on the renderer's dynamic model path (docs/research/cod2-player-anims.md): each
//! client's character assembled and uploaded once, its body stepped and posed every frame by
//! `vcod_cod2::player`.

use crate::fx::sim::TagPose;
use crate::fx::tags::{Placed, bone_named, tag_pose};
use crate::play::cod2_fx::BodyTags;
use crate::play::cod2_weapons::LevelWeapons;
use crate::renderer::{CookieEntity, DynamicModelInstance, ModelHandle, Renderer};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::rc::Rc;
use vcod_cod2::net::SnapshotView;
use vcod_cod2::net::events::{ET_CORPSE, ET_PLAYER};
use vcod_cod2::net::flags::{EF_TELEPORT_BIT, PMF_FIRST_PERSON};
use vcod_cod2::player::{
    BodyFrame, Character, GunFrame, PlayerAnimSet, PlayerBody, PlayerRig, PosedPlayer, RigParts,
    gunner_placement, posed,
};
use vcod_common::animclock::Times;
use vcod_common::asset_source::AssetSource;
use vcod_common::pk3::Pk3Fs;
use vcod_common::playerpose::BG_SWING_SPEED;
use vcod_common::skeleton::PoseBuffer;
use vcod_common::turretpose::angles_quat;

#[derive(Clone)]
pub struct Cod2PlayerView {
    /// Entity number: the body's state is kept under it.
    pub number: u32,
    /// Interpolated by the caller ([`BodyFrame::from_entity`] per snapshot).
    pub frame: BodyFrame,
    /// The newest state's `pos.trBase`, which the clips' rate is measured on.
    pub tr_base: Vec3,
    /// [`Character::from_client_state`]; `None` draws the team's default.
    pub character: Option<Character>,
    /// The client state's `team`, for the default.
    pub team: i32,
    /// Its `worldModel` hangs off `tag_weapon_right` (`CG_CreateDObj`, Mac 0x14420c); `None` empty
    /// handed or on a gun.
    pub weapon: Option<String>,
    /// The gun a gunner rides (`eFlags & 0x300`, `otherEntityNum`).
    pub gun: Option<GunFrame>,
}

/// `cg_weaponrightbone`. The left (`cg_weaponleftbone`) follows an `anim_gunhand = "left"` note,
/// which vcod does not read.
const WEAPON_TAG: &str = "tag_weapon_right";

/// A corpse just made off a live body (`PlayerCmd_ClonePlayer` sets 0xa0000): `CG_ResetEntity`
/// clones that client's anim tree into it.
const FRESH_CORPSE: i32 = vcod_cod2::player::eflags::FRESH_CORPSE;

struct Body {
    character: Character,
    body: PlayerBody,
    /// Its clips hold still while it is not drawn.
    seen_ms: i32,
}

type HeldRig = (
    Character,
    Option<String>,
    Option<(Rc<PlayerRig>, [Option<usize>; 3])>,
);

#[derive(Default)]
pub struct Cod2Players {
    /// `None` until first needed; `Some(None)` once the load failed, so it
    /// warns once and nothing poses.
    anims: Option<Option<PlayerAnimSet>>,
    /// `None` is a character whose body failed to load.
    rigs: HashMap<Character, Option<Rc<PlayerRig>>>,
    /// The rigs' meshes by part, shared across every weapon a body holds.
    parts: RigParts,
    defaults: HashMap<i32, Option<Character>>,
    handles: HashMap<String, Option<ModelHandle>>,
    bodies: HashMap<u32, Body>,
    /// The bodies of the last snapshot and the one the view was in, with their teleport bits.
    listed: HashMap<u32, i32>,
    /// A gun model's `tag_aim` and `tag_weapon`.
    gun_tags: HashMap<String, Option<(Vec3, Vec3)>>,
    /// Each entity's rig as last drawn (`None` when it did not build), its key and its `tag_flash`,
    /// `j_head` and `tag_brass` bones.
    held: HashMap<u32, HeldRig>,
    /// The last [`Self::posed`]'s, in the world: where a body's tracers start
    /// (`CG_CalcMuzzlePoint`, Mac 0x1d7f72).
    pub muzzles: HashMap<u32, Vec3>,
    /// The last [`Self::posed`]'s, in the world: where a head icon floats (`CG_PlayerFloatSprite`,
    /// Mac 0x1e64c6).
    pub heads: HashMap<u32, Vec3>,
    /// The last [`Self::posed`]'s, in the world: where the world flash and brass play.
    pub tags: HashMap<u32, BodyTags>,
    /// Each body where it last stood: a DObj outlives its entity's snapshots (cod2-efx.md 6.9).
    pub(crate) placed: HashMap<u32, Placed<Rc<PlayerRig>>>,
}

impl Cod2Players {
    /// The parsed rigs and anims stay.
    pub fn next_map(&mut self) {
        self.handles.clear();
        self.bodies.clear();
        self.listed.clear();
        self.held.clear();
        self.muzzles.clear();
        self.tags.clear();
        self.placed.clear();
    }

    /// Each snapshot `cg.nextSnap` went through: a body the last one did not list, or with another
    /// teleport bit, is reset (cod2-protocol.md 18.5), which the next [`Self::posed`] does.
    pub fn pass(&mut self, snap: &SnapshotView) {
        let ps = &snap.ps;
        let view =
            (ps.pm_flags & PMF_FIRST_PERSON != 0).then_some((ps.client_num as u32, ps.eflags));
        let now = (snap.entities.iter())
            .filter(|e| matches!(e.etype, ET_PLAYER | ET_CORPSE))
            .map(|e| (e.number, e.eflags))
            .chain(view)
            .map(|(n, eflags)| (n, eflags & EF_TELEPORT_BIT))
            .collect();
        let was = std::mem::replace(&mut self.listed, now);
        for (n, bit) in &self.listed {
            if was.get(n) != Some(bit)
                && let Some(b) = self.bodies.get_mut(n)
            {
                b.body.teleport = None;
            }
        }
    }

    /// `snapshot_ms` is the newest snapshot's `serverTime`, the clock a body's anim rate is
    /// measured on. Each drawn player comes back with its index in `players`; one with no loadable
    /// body is left out.
    pub fn posed(
        &mut self,
        weapons: &LevelWeapons,
        fs: &dyn AssetSource,
        players: &[Cod2PlayerView],
        render_time: i32,
        frametime_ms: i32,
        snapshot_ms: i32,
    ) -> Vec<(usize, Rc<PlayerRig>, PosedPlayer)> {
        let anims = self.anims.get_or_insert_with(|| {
            vcod_cod2::model::register();
            PlayerAnimSet::load(fs)
                .inspect_err(|e| log::warn!("cod2 player anims: {e:#}, players stay unposed"))
                .ok()
        });
        let Some(set) = anims else {
            return Vec::new();
        };
        // A fresh corpse takes over its client's live body, the clips mid-play, before the body is
        // forgotten: one new to the snapshot or whose number the server gave to another death.
        for p in players {
            let bit = p.frame.eflags & EF_TELEPORT_BIT;
            let old = self.bodies.get(&p.number);
            if p.frame.eflags & FRESH_CORPSE == 0
                || old.is_some_and(|b| b.body.teleport == Some(bit))
            {
                continue;
            }
            // A number's first corpse has no DObj to step yet (cod11-movers.md 15.8.5).
            let still_ms = match self.placed.contains_key(&p.number) {
                true => 0,
                false => frametime_ms,
            };
            let live = u32::try_from(p.frame.client_num)
                .ok()
                .and_then(|n| self.bodies.get(&n))
                .map(|b| {
                    (
                        b.character.clone(),
                        b.body.clone(),
                        b.seen_ms.wrapping_sub(still_ms),
                    )
                });
            if let Some((character, body, seen_ms)) = live {
                self.bodies.insert(
                    p.number,
                    Body {
                        character,
                        body,
                        seen_ms,
                    },
                );
            }
        }
        self.bodies
            .retain(|n, _| players.iter().any(|p| p.number == *n));
        self.held
            .retain(|n, _| players.iter().any(|p| p.number == *n));
        let mut out = Vec::new();
        self.muzzles.clear();
        self.heads.clear();
        self.tags.clear();
        for (i, p) in players.iter().enumerate() {
            let character = match &p.character {
                Some(c) => c,
                None => {
                    let default = self.defaults.entry(p.team).or_insert_with(|| {
                        Character::default_for_team(fs, p.team)
                            .inspect_err(|e| log::warn!("cod2 default character: {e:#}"))
                            .ok()
                    });
                    match default {
                        Some(c) => &*c,
                        None => continue,
                    }
                }
            };
            // The rig drawn last frame for the same character and weapon,
            // else the one they key.
            let rig = match self.held.get(&p.number) {
                Some((c, w, rig)) if c == character && *w == p.weapon => rig.clone(),
                _ => {
                    // The rig carries the weapon; the body's state is the
                    // character's alone, so a switch keeps the clips.
                    let rigs = (&mut self.rigs, &mut self.parts);
                    let rig = armed_rig(rigs, weapons, fs, character, p.weapon.as_deref());
                    self.held
                        .insert(p.number, (character.clone(), p.weapon.clone(), rig.clone()));
                    rig
                }
            };
            let Some((rig, [flash, head, brass])) = rig else {
                continue;
            };
            let body = self.bodies.entry(p.number).or_insert_with(|| Body {
                character: character.clone(),
                body: PlayerBody::default(),
                seen_ms: render_time,
            });
            if body.character != *character {
                body.character = character.clone();
            }
            step_body(
                &mut body.body,
                &mut body.seen_ms,
                &set.anims,
                (&p.frame, p.tr_base),
                render_time,
                frametime_ms,
                snapshot_ms,
            );
            let mut frame = p.frame;
            let placed = p.gun.as_ref().and_then(|gun| {
                let tags = *self.gun_tags.entry(gun.model.clone()).or_insert_with(|| {
                    let path = format!("xmodel/{}", gun.model);
                    let bones = vcod_common::model::load_bones(fs, &gun.model);
                    let bones = vcod_common::asset_source::warn_broken(fs, &path, bones)?;
                    let tag = |n: &str| bones.iter().find(|b| b.name == n).map(|b| b.pos);
                    Some((tag("tag_aim")?, tag("tag_weapon")?))
                });
                let inc = weapons
                    .named(&gun.weapon)
                    .map_or(0.0, |w| w.def.float("animHorRotateInc"));
                gunner_placement(
                    vcod_common::turretpose::GunnerRule::Cod1,
                    set,
                    fs,
                    &p.frame,
                    gun,
                    tags?,
                    inc,
                )
            });
            place_gunner(&mut frame, &mut body.body, placed);
            let pose = body.body.pose(&rig, set, fs, &frame, render_time);
            let worlds = pose.bone_worlds(&rig.skeleton);
            let drawn = posed(&rig, &worlds, &frame);
            let tag = |b: Option<usize>| Some(tag_pose(drawn.transform, worlds[b?]));
            let tags = BodyTags {
                flash: tag(flash),
                brass: tag(brass),
            };
            if let Some(t) = tags.flash {
                self.muzzles.insert(p.number, t.origin);
            }
            if let Some(t) = tag(head) {
                self.heads.insert(p.number, t.origin);
            }
            self.tags.insert(p.number, tags);
            let placed = Placed {
                model: rig.clone(),
                transform: drawn.transform,
                worlds,
            };
            self.placed.insert(p.number, placed);
            out.push((i, rig, drawn));
        }
        out
    }

    /// Stands `p` at the bind for its tags alone, turned by all three angles.
    pub fn place_still(
        &mut self,
        weapons: &LevelWeapons,
        fs: &dyn AssetSource,
        p: &Cod2PlayerView,
    ) {
        let rigs = (&mut self.rigs, &mut self.parts);
        let rig = (p.character.as_ref())
            .and_then(|c| armed_rig(rigs, weapons, fs, c, p.weapon.as_deref()));
        let Some((rig, _)) = rig else {
            return;
        };
        let turn = angles_quat(p.frame.angles);
        let placed = Placed {
            worlds: PoseBuffer::new(&rig.skeleton).bone_worlds(&rig.skeleton),
            transform: Mat4::from_rotation_translation(turn, p.frame.origin),
            model: rig,
        };
        self.placed.insert(p.number, placed);
    }

    /// The posed turrets' `tag_flash` poses by entity, beside the bodies' muzzles and tags.
    pub fn add_guns(&mut self, guns: &[(u32, TagPose)]) {
        for &(n, flash) in guns {
            self.muzzles.insert(n, flash.origin);
            self.tags.insert(
                n,
                BodyTags {
                    flash: Some(flash),
                    brass: None,
                },
            );
        }
    }

    /// [`Self::posed`] as dynamic model instances, each part uploaded on first use, and each body
    /// as a shadow cookie caster over its parts (`CG_Player` adds one refEntity at the body's
    /// origin).
    pub fn build_instances(
        &mut self,
        renderer: &mut Renderer,
        weapons: &LevelWeapons,
        fs: &Pk3Fs,
        players: &[Cod2PlayerView],
        (render_time, frametime_ms, snapshot_ms): (i32, i32, i32),
    ) -> (Vec<DynamicModelInstance>, Vec<CookieEntity>) {
        let posed = self.posed(weapons, fs, players, render_time, frametime_ms, snapshot_ms);
        let mut out = Vec::new();
        let mut casters = Vec::new();
        for (i, rig, drawn) in posed {
            let first = out.len();
            let light_origin = players[i].frame.light_origin();
            for ((name, model), (_, skins)) in rig.models.iter().zip(drawn.models) {
                let handle = *self.handles.entry(name.clone()).or_insert_with(|| {
                    let h = renderer.upload_dynamic_model(fs, model);
                    if h.is_none() {
                        log::warn!("cod2 player part '{name}' uploaded no geometry");
                    }
                    h
                });
                let Some(model) = handle else {
                    continue;
                };
                out.push(DynamicModelInstance {
                    model,
                    transform: drawn.transform,
                    bones: Some(skins),
                    light_origin,
                    shader_time: None,
                    lod_scale: 0.0,
                    white: false,
                });
            }
            casters.push(CookieEntity {
                origin: players[i].frame.origin,
                parts: first..out.len(),
            });
        }
        (out, casters)
    }
}

/// A rig and its [`rig_tags`].
pub(crate) type TaggedRig = (Rc<PlayerRig>, [Option<usize>; 3]);

/// Put together by `assemble` the first time it is asked for; `None` when that fails. `game` names
/// the warning.
pub(crate) fn rig_for(
    rigs: &mut HashMap<Character, Option<Rc<PlayerRig>>>,
    armed: Character,
    game: &str,
    assemble: impl FnOnce(&Character) -> anyhow::Result<PlayerRig>,
) -> Option<TaggedRig> {
    let rig = rigs
        .entry(armed)
        .or_insert_with_key(|armed| {
            assemble(armed)
                .inspect_err(|e| log::warn!("{game} player {}: {e:#}", armed.body))
                .ok()
                .map(Rc::new)
        })
        .clone()?;
    let tags = rig_tags(&rig.skeleton);
    Some((rig, tags))
}

/// `character` with the `worldModel` of `weapon` in hand.
fn armed_rig(
    (rigs, parts): (
        &mut HashMap<Character, Option<Rc<PlayerRig>>>,
        &mut RigParts,
    ),
    weapons: &LevelWeapons,
    fs: &dyn AssetSource,
    character: &Character,
    weapon: Option<&str>,
) -> Option<TaggedRig> {
    let mut armed = character.clone();
    let weapon = weapon.and_then(|w| weapons.named(w));
    if let Some(m) = weapon.and_then(|w| w.model("worldModel")) {
        let tag = Some(WEAPON_TAG.to_string());
        armed.attachments.push((m.to_string(), tag));
    }
    rig_for(rigs, armed, "cod2", |c| {
        PlayerRig::assemble_with(fs, c, parts)
    })
}

/// The time the body went undrawn since `seen_ms` is paused out of its clips first.
pub(crate) fn step_body(
    body: &mut PlayerBody,
    seen_ms: &mut i32,
    anims: &vcod_common::animtree::PlayerAnims,
    (frame, tr_base): (&BodyFrame, Vec3),
    render_time: i32,
    frametime_ms: i32,
    snapshot_ms: i32,
) {
    let unseen = render_time
        .wrapping_sub(frametime_ms)
        .wrapping_sub(*seen_ms);
    if unseen > 0 {
        body.pause(unseen);
    }
    *seen_ms = render_time;
    let at = Times {
        clock_ms: render_time,
        snapshot_ms,
    };
    body.enter(frame);
    body.advance(anims, frame, tr_base, at, frametime_ms, BG_SWING_SPEED);
}

/// The height stays the server's trace. `body` takes the rows its pose blends.
pub(crate) fn place_gunner(
    frame: &mut BodyFrame,
    body: &mut PlayerBody,
    placed: Option<vcod_common::turretpose::GunnerPlacement>,
) {
    let Some(g) = placed else { return };
    if g.origin.is_finite() {
        frame.origin = Vec3::new(g.origin.x, g.origin.y, frame.origin.z);
        frame.angles = [0.0, g.yaw(), 0.0];
    }
    body.place_turret(g.node, g.rows);
}

/// `tag_flash`, `j_head` and `tag_brass`, in that order.
pub(crate) fn rig_tags(skeleton: &vcod_common::skeleton::Skeleton) -> [Option<usize>; 3] {
    ["tag_flash", "j_head", "tag_brass"].map(|name| bone_named(skeleton, name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::play::cod2_weapons::tests::cs_weapons;
    use vcod_common::playerpose::LeafTree;

    /// The retail turret capture (cod2-turrets.md 10): the gunner's origin off the gun's barrel and
    /// the body's height a snapshot before.
    #[test]
    fn a_remote_gunner_stands_where_retail_placed_him() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let text = include_str!("../../cod2/tests/fixtures/turret/carentan-mg42.txt");
        let hex = |v: &str| f32::from_bits(u32::from_str_radix(v, 16).unwrap());
        // (eFlags, legsAnim, origin, barrel) per snapshot.
        let mut rows: Vec<(i32, i32, Vec3, [f32; 3])> = Vec::new();
        let (mut ef, mut legs, mut o, mut b) = (0, 0, Vec3::ZERO, [0.0; 3]);
        for line in text.lines() {
            let mut w = line.split_whitespace();
            let tag = w.next();
            let gun = tag == Some("e") && w.next() == Some("295");
            if tag != Some("s") && !gun {
                continue;
            }
            for kv in w {
                let Some((k, v)) = kv.split_once('=') else {
                    continue;
                };
                match (gun, k) {
                    (false, "eFlags") => ef = i32::from_str_radix(v, 16).unwrap(),
                    (false, "legsAnim") => legs = i32::from_str_radix(v, 16).unwrap(),
                    (false, "origin[0]") => o.x = hex(v),
                    (false, "origin[1]") => o.y = hex(v),
                    (false, "origin[2]") => o.z = hex(v),
                    (true, "angles2[0]") => b[0] = hex(v),
                    (true, "angles2[1]") => b[1] = hex(v),
                    _ => {}
                }
            }
            match gun {
                false => rows.push((ef, legs, o, b)),
                true => rows.last_mut().unwrap().3 = b,
            }
        }
        let cs = cs_weapons("mg42_bipod_stand_mp");
        let weapons = LevelWeapons::read(&fs, &cs);
        let mut players = Cod2Players::default();
        let (mut checked, mut moved, mut fades) = (0, 0, 0);
        for (pair, now) in rows.windows(2).zip((1000..).step_by(50)) {
            let (before, (ef, legs, at, _)) = (pair[0], pair[1]);
            if ef & 0x300 == 0 || before.0 & 0x300 == 0 {
                continue;
            }
            let view = Cod2PlayerView {
                number: 3,
                frame: BodyFrame {
                    legs_anim: legs,
                    eflags: ef,
                    origin: before.2,
                    ..Default::default()
                },
                tr_base: Vec3::ZERO,
                character: None,
                team: 1,
                weapon: None,
                gun: Some(GunFrame {
                    model: "weapon_mg42".into(),
                    weapon: "mg42_bipod_stand_mp".into(),
                    origin: Vec3::new(1718.0, 1824.0, 5.0),
                    angles: [0.0, -126.9, 0.0],
                    barrel: before.3,
                }),
            };
            let frame = view.frame;
            let posed = players.posed(&weapons, &fs, &[view], now, 50, now);
            let drawn = posed[0].2.transform.w_axis.truncate();
            let off = (drawn - at).truncate().length();
            assert!(off < 0.05, "{drawn} vs retail {at}, off {off}");
            checked += 1;
            moved += usize::from((before.2 - at).truncate().length() > 0.5);
            // Aiming and firing play a group each, both blended by rows while one fades out.
            let set = players.anims.as_ref().unwrap().as_ref().unwrap();
            let body = &players.bodies[&3].body;
            let legs = &body.leaves(set, &fs, &frame, now, false).unwrap()[0].1;
            let bare = |t: &LeafTree| matches!(t, LeafTree::Leaf(l) if l.clip.contains("gunner"));
            assert!(!legs.iter().any(bare), "one clip for a group at {now}");
            let groups = legs.iter().filter(|t| matches!(t, LeafTree::Node(..)));
            fades += usize::from(groups.count() == 2);
        }
        assert!(checked > 100 && moved >= 3, "{checked} {moved}");
        assert!(fades >= 10, "{fades} pictures of a fade");
    }

    #[test]
    fn an_armed_body_reports_its_muzzle() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let weapons = LevelWeapons::read(&fs, &cs_weapons("kar98k_mp"));
        let mut scene = Cod2Players::default();
        let view = |yaw: f32| Cod2PlayerView {
            number: 4,
            frame: BodyFrame {
                legs_anim: 127,
                origin: Vec3::new(100.0, 200.0, 0.0),
                angles: [0.0, yaw, 0.0],
                ..Default::default()
            },
            tr_base: Vec3::ZERO,
            character: None,
            team: 1,
            weapon: Some("kar98k_mp".into()),
            gun: None,
        };
        for (t, yaw) in [(0, 0.0), (1, 90.0)] {
            let now = 1000 + t * 50;
            scene.posed(&weapons, &fs, &[view(yaw)], now, 50, now);
            let m = scene.muzzles[&4] - Vec3::new(100.0, 200.0, 0.0);
            println!("yaw {yaw}: muzzle {m}");
            assert!((20.0..70.0).contains(&m.z), "{m}");
            let ahead = if yaw == 0.0 { m.x } else { m.y };
            assert!(ahead > 10.0, "{m}");
        }
        scene.posed(&weapons, &fs, &[], 1200, 50, 1200);
        assert!(scene.muzzles.is_empty());
        assert!(scene.tags.is_empty());
    }

    /// The stock world flash played on that pose draws at the muzzle.
    #[test]
    fn an_armed_body_poses_its_flash_and_brass_tags() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let cs = cs_weapons("kar98k_mp mp40_mp bar_mp");
        let weapons = LevelWeapons::read(&fs, &cs);
        let mut scene = Cod2Players::default();
        for (weapon, yaw) in [("kar98k_mp", 0.0f32), ("mp40_mp", 90.0), ("bar_mp", 200.0)] {
            let view = Cod2PlayerView {
                number: 4,
                frame: BodyFrame {
                    legs_anim: 127,
                    origin: Vec3::new(100.0, 200.0, 0.0),
                    angles: [0.0, yaw, 0.0],
                    ..Default::default()
                },
                tr_base: Vec3::ZERO,
                character: None,
                team: 1,
                weapon: Some(weapon.into()),
                gun: None,
            };
            scene.posed(&weapons, &fs, &[view], 1000, 50, 1000);
            let t = scene.tags[&4];
            let (flash, brass) = (t.flash.unwrap(), t.brass.expect(weapon));
            assert_eq!(flash.origin, scene.muzzles[&4]);
            let ahead = Vec3::new(yaw.to_radians().cos(), yaw.to_radians().sin(), 0.0);
            assert!(flash.axis[0].dot(ahead) > 0.7, "{weapon}: {:?}", flash.axis);
            let back = (flash.origin - brass.origin).dot(ahead);
            assert!((5.0..40.0).contains(&back), "{weapon}: brass {back} behind");
            let mut fx = crate::fx::sim::FxSystem::new();
            let path = (weapons.named(weapon).unwrap().def)
                .str("worldFlashEffect")
                .to_string();
            let bolt = crate::fx::sim::TagBolt {
                entity: 4,
                slot: -1,
            };
            let on = crate::fx::sim::On::Tag(bolt, flash);
            fx.play(&fs, &crate::fx::sim::Play::new(&path, on), 0.0);
            fx.step(0.01, 0.01, None);
            let quads = fx.build_quads(Vec3::new(0.0, 0.0, 60.0), Vec3::X, Vec3::Z, 0.01);
            assert!(!quads.is_empty(), "{weapon}: {path} drew nothing");
            for q in &quads {
                for v in q.verts {
                    let d = Vec3::from(v).distance(flash.origin);
                    assert!(d < 40.0, "{weapon}: {path} vertex {d} from the muzzle");
                }
            }
        }
    }

    /// The team's default draws for a state that names no model.
    #[test]
    fn players_pose_with_and_without_a_named_character() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let none = LevelWeapons::default();
        let mut scene = Cod2Players::default();
        let frame = |legs| BodyFrame {
            legs_anim: legs,
            ..Default::default()
        };
        let named = Character::load(&fs, "mp_russian_coat").unwrap();
        let players = [
            Cod2PlayerView {
                number: 0,
                frame: frame(127),
                tr_base: Vec3::ZERO,
                character: Some(named),
                team: 2,
                weapon: None,
                gun: None,
            },
            Cod2PlayerView {
                number: 3,
                frame: frame(153),
                tr_base: Vec3::ZERO,
                character: None,
                team: 1,
                weapon: None,
                gun: None,
            },
        ];
        for t in 0..5 {
            let posed = scene.posed(&none, &fs, &players, 1000 + t * 50, 50, 1000 + t * 50);
            assert_eq!(posed.iter().map(|p| p.0).collect::<Vec<_>>(), [0, 1]);
            for (_, _, p) in &posed {
                assert!(
                    p.models
                        .iter()
                        .all(|(_, m)| m.iter().all(|m| m.is_finite()))
                );
            }
        }
        assert_eq!(scene.bodies.len(), 2);
        scene.posed(&none, &fs, &players[..1], 1300, 50, 1300);
        assert_eq!(scene.bodies.len(), 1);

        // The legs' yaw off the view, a frame each.
        let mut watched = players[1].clone();
        // His teleport bit in each snapshot the frame went through, `None` without him.
        let snap = |bit: Option<u32>| {
            let him = bit.map(|bit| {
                let mut e = vcod_cod2::net::EntityState2::null(3);
                e.f[vcod_cod2::es!("eType")] = ET_PLAYER as u32;
                e.f[vcod_cod2::es!("eFlags")] = bit;
                vcod_cod2::net::EntityView::new(&e)
            });
            SnapshotView {
                message_num: 0,
                server_time: vcod_common::net::Msec::ZERO,
                snap_flags: 0,
                ps: vcod_cod2::net::PlayerView::new(&Default::default(), 0),
                entities: him.into_iter().collect(),
                clients: Vec::new(),
            }
        };
        for (t, yaw, passed, turned, case) in [
            (1350, 200.0, &[Some(0)][..], false, "back in the view"),
            (1400, 90.0, &[Some(0)], true, "turning in it"),
            (1450, 0.0, &[Some(2)], false, "teleported"),
            (1500, 0.0, &[], false, "standing there"),
            (
                1510,
                90.0,
                &[None, Some(2)],
                false,
                "gone and back in one frame",
            ),
            (1520, 180.0, &[Some(2)], true, "turning again"),
            (
                1530,
                90.0,
                &[Some(0), Some(2)],
                false,
                "teleported twice in one",
            ),
        ] {
            passed.iter().for_each(|&bit| scene.pass(&snap(bit)));
            let bit = passed.last().map_or(2, |b| b.unwrap() as i32);
            watched.frame.angles = [0.0, yaw, 0.0];
            watched.frame.eflags = bit;
            scene.posed(&none, &fs, std::slice::from_ref(&watched), t, 50, t);
            let legs = scene.bodies[&3].body.controls().origin[1];
            assert_eq!(legs.abs() > 1.0, turned, "{case}: {legs}");
        }
        // His clip changes: how far he is off a body that never played the last one.
        for (t, clip, eflags, near, case) in [
            (1550, 127, 2, false, "blending out of the old clip"),
            (1600, 153, 0, true, "teleported"),
            (1650, 564, 0x300, false, "taking a gun"),
            (1700, 564, 0x302, true, "off it, its clip still set"),
            (1750, 153, 2, true, "standing beside it"),
        ] {
            watched.frame.legs_anim = clip;
            watched.frame.eflags = eflags;
            let him = std::slice::from_ref(&watched);
            let [a, b] = [&mut scene, &mut Cod2Players::default()]
                .map(|s| s.posed(&none, &fs, him, t, 50, t).remove(0).2.models);
            let off = (a.iter().zip(&b))
                .flat_map(|((_, a), (_, b))| a.iter().zip(b))
                .map(|(a, b)| a.w_axis.distance(b.w_axis))
                .fold(0.0, f32::max);
            assert_eq!(off < 0.1, near, "{case}: {off}");
        }

        // His run goes by his newest place, wherever he is drawn, and his model's change leaves
        // his clip where it is.
        let ran = |by: f32, dressed_at: usize, wire: i32| {
            let mut scene = Cod2Players::default();
            let mut last = Vec::new();
            for k in 0..12 {
                let mut him = players[1].clone();
                him.frame.legs_anim = wire;
                him.tr_base = Vec3::X * by * k as f32;
                if k >= dressed_at {
                    him.character = players[0].character.clone();
                }
                let t = 3000 + 50 * k as i32;
                last = scene.posed(&none, &fs, &[him], t, 50, t).remove(0).2.models;
            }
            last[0].1.clone()
        };
        let off = |a: Vec<glam::Mat4>, b: Vec<glam::Mat4>| {
            (a.iter().zip(&b))
                .map(|(a, b)| a.w_axis.distance(b.w_axis))
                .fold(0.0, f32::max)
        };
        assert!(off(ran(12.0, 0, 127), ran(0.0, 0, 127)) > 1.0, "a run");
        assert!(
            off(ran(12.0, 11, 127), ran(12.0, 0, 127)) < 0.1,
            "his model"
        );
    }

    /// `CG_ResetEntity`'s tree clone; one whose client has no body drawn starts cold.
    #[test]
    fn fresh_corpse_takes_over_its_clients_body() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let fresh = vcod_cod2::player::eflags::FRESH_CORPSE | vcod_cod2::player::eflags::DEAD;
        let view = |number, legs_anim, eflags, client_num| Cod2PlayerView {
            number,
            frame: BodyFrame {
                legs_anim,
                eflags,
                client_num,
                ..Default::default()
            },
            tr_base: Vec3::ZERO,
            character: None,
            team: 1,
            weapon: None,
            gun: None,
        };
        let none = LevelWeapons::default();
        let mut scene = Cod2Players::default();
        for t in 0..4 {
            let now = 1000 + t * 50;
            scene.posed(&none, &fs, &[view(2, 127, 0, 2)], now, 50, now);
        }
        // The client's body leaves as its corpse arrives; a second corpse
        // names a client nobody draws.
        let bones = |posed: &[(usize, Rc<PlayerRig>, PosedPlayer)], i: usize| {
            posed.iter().find(|p| p.0 == i).unwrap().2.models[0]
                .1
                .clone()
        };
        let posed = scene.posed(
            &none,
            &fs,
            &[view(70, 153, fresh, 2), view(71, 153, fresh, 5)],
            1200,
            50,
            1200,
        );
        assert_eq!(scene.bodies.len(), 2);
        assert_ne!(bones(&posed, 0), bones(&posed, 1));
        let mut cold = Cod2Players::default();
        let alone = cold.posed(&none, &fs, &[view(71, 153, fresh, 5)], 1200, 50, 1200);
        assert_eq!(bones(&alone, 0), bones(&posed, 1));

        // Retail: cod11-movers.md 15.8.5. The second death takes the number while the first still
        // lies there.
        let mut scene = Cod2Players::default();
        let mut now = 1000;
        let man = view(2, 127, 0, 2);
        for (lying, bit, still, case) in [
            (None, 0, true, "the first"),
            (
                Some(view(70, 153, fresh, 2)),
                EF_TELEPORT_BIT,
                false,
                "the next",
            ),
        ] {
            let corpse = view(70, 127, fresh | bit, 2);
            let mut at = Vec::new();
            for dies in [false, false, true] {
                now += 10;
                let mut views: Vec<_> = lying.iter().cloned().collect();
                views.push(man.clone());
                if dies {
                    views = vec![corpse.clone()];
                }
                scene.posed(&none, &fs, &views, now, 10, now);
                let v = views.last().unwrap();
                let set = scene.anims.as_ref().unwrap().as_ref().unwrap();
                let body = &scene.bodies[&v.number].body;
                let legs = &body.leaves(set, &fs, &v.frame, now, false).unwrap()[0].1;
                let mut leaves = legs.iter().flat_map(LeafTree::leaves);
                let clip = set.anims.name(127).unwrap();
                at.push(leaves.find(|l| l.clip == clip).unwrap().time);
            }
            assert!(at[1] > at[0], "he plays no clip: {at:?}");
            assert_eq!(at[2] == at[1], still, "{case}: {at:?}");
            assert!(
                at[2] - at[1] < 1.5 * (at[1] - at[0]) && at[2] >= at[1],
                "{case}: {at:?}"
            );
        }

        // The entity's yaw turns the model alone (`CG_DObjCalcPose`, Mac 0x16403c).
        let fallen = |yaw: f32| {
            let mut scene = Cod2Players::default();
            let turned = |mut v: Cod2PlayerView, corpse| {
                v.frame.angles = [0.0, yaw, 0.0];
                v.frame.corpse = corpse;
                v
            };
            for now in [1000, 1050, 1100] {
                scene.posed(
                    &none,
                    &fs,
                    &[turned(view(2, 127, 0, 2), false)],
                    now,
                    50,
                    now,
                );
            }
            let mut out = Vec::new();
            for now in (1150..1600).step_by(50) {
                // 71 comes into the view as it lies.
                let dead = vcod_cod2::player::eflags::DEAD;
                let lying = [view(70, 153, fresh, 2), view(71, 153, dead, 5)];
                let posed = scene.posed(&none, &fs, &lying.map(|v| turned(v, true)), now, 50, now);
                out.push([0, 1].map(|i| bones(&posed, i)));
            }
            out
        };
        for (k, (at, ahead)) in fallen(120.0).iter().zip(fallen(0.0)).enumerate() {
            assert!(at[0] == ahead[0], "a fresh corpse turned, frame {k}");
            assert!(
                at[1] == ahead[1],
                "one that came into view turned, frame {k}"
            );
        }
        // A server clock at its lowest, the corpse's clips a frame behind it.
        let mut scene = Cod2Players::default();
        let low = i32::MIN;
        scene.posed(&none, &fs, &[view(2, 127, 0, 2)], low, 50, low);
        scene.posed(&none, &fs, &[view(70, 153, fresh, 2)], low, 50, low);
        assert!(scene.bodies.contains_key(&70));
    }
}
