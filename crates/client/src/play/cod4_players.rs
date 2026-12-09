//! CoD4 players and corpses posed, renderer-free: each body's rig (its
//! client's body, head and held weapon, grafted) built once, its legs and
//! torso stepped and posed every frame by `vcod_cod2::player`'s body over
//! the shared pose code under CoD4's controllers (`Controllers::cod4`,
//! the lean off the server's dvars), the clips and models coming out of the zones
//! through a [`BodySource`]. `cod4_client` draws what this returns; the
//! replay gate counts it. docs/research/cod4-player-anims.md.

use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use vcod_cod2::player::{Character, PlayerAnimSet, PlayerBody, PlayerRig, PosedPlayer, RigParts};
use vcod_cod4::anim::BodySource;
use vcod_cod4::ragdoll::{DObj, Dvars, Explosion, RagdollDef, Ragdolls, SlotId, State as RagState};
use vcod_common::playerpose::{BG_SWING_SPEED, Cod4Arith, LeanDvars};

use crate::cod4_fly::WeaponModels;
use crate::play::cod4::BodyView;
use crate::play::cod4_predict::Solids;

/// The bone a held weapon hangs off: `cg_weaponrightbone`'s default, as
/// `CG_AttachWeapon` attaches it.
const WEAPON_TAG: &str = "tag_weapon_right";

/// `eFlags` bit of a corpse whose death anim still plays
/// (`BG_RunLerpFrameRate`'s new-anim flag), the same bit on CoD2 and CoD4.
const FRESH_CORPSE: i32 = vcod_cod2::player::eflags::FRESH_CORPSE;

/// A posed body's held weapon tags in the world: `tag_flash`, where its
/// muzzle flash plays, and `tag_brass`, where its shells eject
/// (`CG_FireWeapon`, `CG_EjectWeaponBrass`, cod4-effects.md 10).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WeaponTags {
    pub flash: Option<(Vec3, Quat)>,
    pub brass: Option<(Vec3, Quat)>,
}

/// The gun a gunner rides, as the placement reads it: its frame, its
/// model's `tag_aim` and `tag_weapon` at the bind, its skeleton and its
/// tree's locals, and its weapon's `animHorRotateInc`.
#[derive(Clone, Debug)]
pub struct GunInfo {
    pub frame: vcod_cod2::player::GunFrame,
    pub tags: (Vec3, Vec3),
    /// `tag_weapon`'s source in 1.7's client (cod4-gsc.md 9.2.3.3); `None`
    /// when the zones lack the model's bones, which leaves the tag off the
    /// bind.
    pub skel: Option<vcod_cod4::gunner_place::GunSkel>,
    /// The locals the gun's tree gives its bones
    /// (`vcod_cod4::gunner_place::GunTree::sampled`); empty for none.
    pub sampled: Vec<Option<vcod_cod4::skel::AnimMat>>,
    pub rotate_inc: f32,
}

struct Body {
    character: Character,
    body: PlayerBody,
    /// The render time it was last drawn; its clips hold still while away.
    seen_ms: i32,
    /// A corpse's client and its `eFlags` teleport bit when it was last
    /// reset, which a body queue slot's reuse flips.
    corpse: Option<(i32, i32)>,
    /// A corpse's ragdoll once its entity took a ragdoll type.
    ragdoll: Rag,
    /// The rig last drawn: its held weapon's world model, the rig (`None`
    /// when it did not build) and its `tag_flash` and `tag_brass` bones.
    rig: Option<HeldRig>,
    /// The ragdoll's skins as last drawn and what they were drawn from:
    /// its version, the rig's address and the entity's transform. A
    /// ragdoll steps once in several frames at a high frame rate and an
    /// asleep one never, so most frames draw these again
    /// (cod4-client-perf.md 38).
    rag_skins: Option<(RagSkinsKey, Skins)>,
}

type RagSkinsKey = (u64, usize, [u32; 16]);
/// The def's and the clip map's addresses a pool was made for.
type RagKey = (usize, usize);
/// Each rig model's name and skin matrices.
type Skins = Vec<(String, Vec<glam::Mat4>)>;

type HeldRig = (Option<String>, Option<(Rc<PlayerRig>, TagBones)>);
/// A rig's `tag_flash`, `j_head` and `tag_brass` bones.
type TagBones = [Option<usize>; 3];

/// A body [`Cod4Players::posed_where`] stepped but did not pose: what
/// posing it later in the frame takes.
struct Held {
    frame: vcod_cod2::player::BodyFrame,
    rig: Rc<PlayerRig>,
    bones: TagBones,
}

/// A corpse's ragdoll: not started, its slot in [`Ragdolls`], or refused
/// (no slot under `ragdoll_max_simulating`, a def bone missing, the
/// tunnel test), whose corpse then keeps its death anim.
#[derive(Default)]
enum Rag {
    #[default]
    None,
    On(SlotId),
    Refused,
}

/// What a corpse's ragdoll needs: the def `ragdoll.cfg` built, the
/// level's clip map and the dvars.
#[derive(Clone)]
pub struct RagdollWorld {
    pub def: Arc<RagdollDef>,
    pub clip: Arc<vcod_cod4::collision::ClipMap>,
    pub dvars: Dvars,
}

/// `eFlags`' teleport bit, which `G_SpawnPlayerClone` flips on each reuse
/// of a body queue slot.
const TELEPORT: i32 = 0x2;

/// A fresh corpse's models: its client's, less any attachment on
/// `J_Spine4` (cod4-player-anims.md 9; INFERRED, not yet confirmed on 1.7).
fn corpse_character(c: &Character) -> Character {
    let mut c = c.clone();
    c.attachments.retain(|(_, tag)| {
        !tag.as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case("j_spine4"))
    });
    c
}

/// One session's bodies: the anim set, the rigs by character (weapon
/// included) and one [`Body`] per entity.
pub struct Cod4Players {
    /// `None` until first needed; `Some(None)` once the load failed.
    anims: Option<Option<PlayerAnimSet>>,
    rigs: HashMap<Character, Option<Rc<PlayerRig>>>,
    /// The rigs' meshes by part, shared across every weapon and head a
    /// body is seen with (cod4-client-perf.md 23).
    parts: RigParts,
    bodies: HashMap<u32, Body>,
    pub swing_speed: f32,
    /// The server's lean dvars, which CoD4's controllers read, and the
    /// gamestate they were read off (its count, command sequence and
    /// checksum feed).
    pub lean: LeanDvars,
    pub lean_gamestate: Option<(u32, i32, i32)>,
    /// The last frame's render time, for the next frame's step.
    last_ms: Option<i32>,
    /// The last [`Self::posed`]'s weapon tags by entity number, a held
    /// body's once [`Self::finish`] poses it.
    pub tags: HashMap<u32, WeaponTags>,
    /// The last [`Self::posed`]'s `j_head` in the world by entity number,
    /// where a name draws over (`cod4_names`); a held body's as `tags`.
    pub heads: HashMap<u32, Vec3>,
    /// The last [`Self::posed`]'s bodies stepped and left unposed, which
    /// [`Self::finish`] poses for their tags and head.
    held: HashMap<u32, Held>,
    /// Set by the caller; without it corpses only play their death anims.
    pub ragdoll: Option<RagdollWorld>,
    /// The snapshot's solids, set by the caller: a placed gunner's trace
    /// meets them.
    pub solids: Vec<crate::play::cod4_predict::Solid>,
    /// The frame's view origin (`iw3mp.exe` 0x797648), set by the caller: a
    /// gunner's gun skeleton is built about it (cod4-gsc.md 9.2.3.3).
    pub view_origin: Vec3,
    /// The ragdolls' pool and world 2, kept while the def and the clip
    /// map stay (a map load is `Phys_Init`'s new world).
    ragdolls: Option<(RagKey, Ragdolls)>,
    /// The blasts' jitter draws.
    seed: vcod_common::rng::MsvcRand,
}

impl Default for Cod4Players {
    fn default() -> Self {
        Cod4Players {
            anims: None,
            rigs: HashMap::new(),
            parts: RigParts::new(),
            bodies: HashMap::new(),
            swing_speed: BG_SWING_SPEED,
            lean: LeanDvars::default(),
            lean_gamestate: None,
            last_ms: None,
            tags: HashMap::new(),
            heads: HashMap::new(),
            held: HashMap::new(),
            ragdoll: None,
            solids: Vec::new(),
            view_origin: Vec3::ZERO,
            ragdolls: None,
            seed: Default::default(),
        }
    }
}

impl Cod4Players {
    /// The anim set loaded off `src`: how many wire indices the tree has
    /// (0 when it failed to load).
    #[cfg(test)]
    pub fn anim_count(&mut self, src: &BodySource) -> usize {
        self.set(src).map_or(0, |s| s.anims.index.len())
    }

    /// The anim wire value `wire` plays, `None` past the tree.
    #[cfg(test)]
    pub fn anim_name(&mut self, src: &BodySource, wire: i32) -> Option<String> {
        Some(self.set(src)?.anims.name(wire)?.to_string())
    }

    /// Each legs anim wire value's movetype bits
    /// ([`vcod_cod4::pmove::anim::movetype_mask`]), the toggle bit off;
    /// `None` without the anim set.
    pub fn legs_movetypes(&mut self, src: &BodySource) -> Option<std::sync::Arc<[u64]>> {
        let a = &self.set(src)?.anims;
        Some(
            (0..a.index.len())
                .map(|w| {
                    a.name(w as i32)
                        .map_or(0, |n| vcod_cod4::pmove::anim::movetype_mask(&a.script, n))
                })
                .collect(),
        )
    }

    /// The wire value of each legs anim a `fireweapon` clause's `both` or
    /// `legs` line puts on (the grenade throws'); `None` without the anim
    /// set.
    #[cfg(test)]
    pub fn fire_event_legs(&mut self, src: &BodySource) -> Option<Vec<u32>> {
        let a = &self.set(src)?.anims;
        let block = a.script.event("fireweapon")?;
        Some(
            block
                .clauses
                .iter()
                .flat_map(|c| &c.legs)
                .filter_map(|r| Some(a.wire_of(&r.name)? as u32))
                .collect(),
        )
    }

    /// `Ragdoll_ExplosionEvent` (cod4-player-anims.md 10.1): `e` pushes
    /// every corpse whose ragdoll runs or sleeps; how many it reached.
    pub fn explode(&mut self, e: &Explosion) -> usize {
        let seed = &mut self.seed;
        // `flrand(-1, 1)` over the MSVC `rand()` 1.7 draws from.
        let mut rand = || {
            // Over 32767, not the 32768 of `unit`.
            seed.next() as f32 / 32767.0 * 2.0 - 1.0
        };
        self.ragdolls
            .as_mut()
            .map_or(0, |(_, r)| r.explode(e, &mut rand))
    }

    /// Body `n`'s ragdoll and the pool it runs in, once it has a slot.
    #[cfg(test)]
    pub fn ragdoll_of(&self, n: u32) -> Option<(&Ragdolls, SlotId)> {
        match &self.bodies.get(&n)?.ragdoll {
            Rag::On(id) => Some((&self.ragdolls.as_ref()?.1, *id)),
            _ => None,
        }
    }

    /// Whether body `n`'s ragdoll was refused.
    #[cfg(test)]
    pub fn ragdoll_refused(&self, n: u32) -> bool {
        self.bodies
            .get(&n)
            .is_some_and(|b| matches!(b.ragdoll, Rag::Refused))
    }

    /// The models body `n` is posed with.
    #[cfg(test)]
    pub fn character(&self, n: u32) -> Option<&Character> {
        self.bodies.get(&n).map(|b| &b.character)
    }

    fn set(&mut self, src: &BodySource) -> Option<&mut PlayerAnimSet> {
        self.anims
            .get_or_insert_with(|| {
                PlayerAnimSet::load(src)
                    .inspect_err(|e| log::warn!("cod4 player anims: {e:#}, players stay unposed"))
                    .ok()
            })
            .as_mut()
    }

    /// Body `n`'s rig, its pose at `render_time` under `frame` and its
    /// controls, as [`Self::posed`] last stepped it: what a test sets the
    /// server's arithmetic against.
    #[cfg(test)]
    pub(crate) fn body_pose(
        &mut self,
        src: &BodySource,
        n: u32,
        frame: &vcod_cod2::player::BodyFrame,
        render_time: i32,
    ) -> Option<BodyPose> {
        let body = self.bodies.get(&n)?;
        let (_, Some((rig, _))) = body.rig.clone()? else {
            return None;
        };
        let set = self.anims.as_mut()?.as_mut()?;
        let shared = body.body.pose(&rig, set, src, frame, render_time, None);
        let (pose, sampled) = drawn_locals(&body.body, &rig, set, src, frame, render_time, None);
        Some(BodyPose {
            rig,
            shared,
            pose,
            sampled,
            controls: *body.body.controls(),
        })
    }

    /// The bodies world 2 holds.
    pub fn ragdoll_bodies(&self) -> usize {
        self.ragdolls.as_ref().map_or(0, |(_, r)| r.body_count())
    }

    /// `CG_MapRestart`'s `Phys_Init` for world 2: its bodies and slots go,
    /// and every corpse asks for a ragdoll again.
    pub fn restart_ragdolls(&mut self) {
        if let Some((_, r)) = &mut self.ragdolls {
            r.restart_world();
        }
        for b in self.bodies.values_mut() {
            b.ragdoll = Rag::None;
        }
    }

    /// The bodies worlds 0 and 1 hold, which world 2's share of the one
    /// body pool counts.
    pub fn set_ragdoll_others(&mut self, n: usize) {
        if let Some((_, r)) = &mut self.ragdolls {
            r.set_others(n);
        }
    }

    /// `Ragdoll_Update` once a frame, before the bodies pose: the pool made
    /// for the level's def and clip map (anew when either changes) and run
    /// `frametime_ms` on. With no world or `ragdoll_enable` off every slot
    /// goes and the corpses keep their death anims.
    fn step_ragdolls(&mut self, frametime_ms: i32) {
        let Some(w) = self.ragdoll.as_ref().filter(|w| w.dvars.enable) else {
            if self.ragdolls.take().is_some() {
                for b in self.bodies.values_mut() {
                    b.ragdoll = Rag::None;
                }
            }
            return;
        };
        let key = (Arc::as_ptr(&w.def) as usize, Arc::as_ptr(&w.clip) as usize);
        if self.ragdolls.as_ref().is_none_or(|(k, _)| *k != key) {
            for b in self.bodies.values_mut() {
                b.ragdoll = Rag::None;
            }
            self.ragdolls = Some((key, Ragdolls::new(w.def.clone(), w.dvars)));
        }
        let (_, r) = self.ragdolls.as_mut().expect("made above");
        r.dvars = w.dvars;
        r.update(frametime_ms, &*w.clip);
    }

    /// Steps and poses `bodies` (entity number, its view) at
    /// `render_time`; `snapshot_ms` is the newest snapshot's time, the
    /// clock a body's anim rate reads. Each posed body comes back with its
    /// index in `bodies`; one whose rig does not build is left out. Bodies
    /// not in `bodies` are forgotten. A gunner's gun in `guns` (parallel
    /// to `bodies`) puts his body on it.
    #[cfg(test)]
    pub fn posed(
        &mut self,
        src: &BodySource,
        weapons: &HashMap<String, WeaponModels>,
        bodies: &[(u32, &BodyView)],
        guns: &[Option<GunInfo>],
        render_time: i32,
        snapshot_ms: i32,
    ) -> Vec<(usize, Rc<PlayerRig>, PosedPlayer)> {
        self.posed_where(
            src,
            weapons,
            bodies,
            guns,
            (render_time, snapshot_ms),
            &|_| true,
        )
    }

    /// [`Self::posed`], but a live body off a gun whose origin `seen`
    /// rejects is stepped and held, not posed: it neither draws nor
    /// casts, and [`Self::finish`] poses it when its tags or head are
    /// asked for (cod4-client-perf.md 51).
    pub fn posed_where(
        &mut self,
        src: &BodySource,
        weapons: &HashMap<String, WeaponModels>,
        bodies: &[(u32, &BodyView)],
        guns: &[Option<GunInfo>],
        (render_time, snapshot_ms): (i32, i32),
        seen: &dyn Fn(Vec3) -> bool,
    ) -> Vec<(usize, Rc<PlayerRig>, PosedPlayer)> {
        let frametime_ms = self
            .last_ms
            .map_or(0, |t| render_time.wrapping_sub(t).clamp(0, 1000));
        self.last_ms = Some(render_time);
        self.tags.clear();
        self.heads.clear();
        self.held.clear();
        let swing_speed = self.swing_speed;
        if self.set(src).is_none() {
            return Vec::new();
        }
        // `CG_ResetEntity`'s corpse arm (cod4-player-anims.md 9): a corpse
        // new to the snapshot, or whose slot was reused, copies its
        // client's models then and keeps them; a fresh one also takes over
        // the client's live body, its death anim playing on from there.
        for (n, v) in bodies.iter().filter(|(_, v)| v.corpse) {
            let client = v.frame.client_num;
            let teleport = v.frame.eflags & TELEPORT;
            let old = self.bodies.get(n);
            if old.is_some_and(|b| b.corpse.is_some_and(|(_, t)| t == teleport)) {
                continue;
            }
            let character = corpse_character(&v.character);
            let body = if v.frame.eflags & FRESH_CORPSE != 0 {
                let live = u32::try_from(client).ok().and_then(|c| self.bodies.get(&c));
                live.map(|b| (character, b.body.clone(), b.seen_ms))
            } else {
                old.map(|b| {
                    let same = b.corpse.is_some_and(|(c, _)| c == client);
                    let character = if same { b.character.clone() } else { character };
                    (character, b.body.clone(), b.seen_ms)
                })
            };
            let (character, body, seen_ms) = body.unwrap_or_else(|| {
                (
                    corpse_character(&v.character),
                    PlayerBody::default(),
                    render_time,
                )
            });
            if let Some(Body {
                ragdoll: Rag::On(id),
                ..
            }) = self.bodies.get(n)
                && let Some((_, r)) = &mut self.ragdolls
            {
                r.release(*id);
            }
            self.bodies.insert(
                *n,
                Body {
                    character,
                    body,
                    seen_ms,
                    corpse: Some((client, teleport)),
                    ragdoll: Rag::None,
                    rig: None,
                    rag_skins: None,
                },
            );
        }
        let ragdolls = &mut self.ragdolls;
        self.bodies.retain(|n, b| {
            let keep = bodies.iter().any(|(k, _)| k == n);
            if !keep && let (Rag::On(id), Some((_, r))) = (&b.ragdoll, ragdolls.as_mut()) {
                r.release(*id);
            }
            keep
        });
        self.step_ragdolls(frametime_ms);
        let mut out = Vec::new();
        for (i, (n, v)) in bodies.iter().enumerate() {
            let body = self.bodies.entry(*n).or_insert_with(|| Body {
                character: v.character.clone(),
                body: PlayerBody::default(),
                seen_ms: render_time,
                corpse: None,
                ragdoll: Rag::None,
                rig: None,
                rag_skins: None,
            });
            // A corpse keeps the models it was copied with; a live body
            // follows its client state.
            if body.corpse.is_none() && body.character != v.character {
                body.character = v.character.clone();
                body.body = PlayerBody::default();
                body.rig = None;
            }
            // `worldModel[weaponModel]`, no gun on an empty slot
            // (`iw3mp.exe` 0x43f8c4..0x43f8dc).
            let held = v
                .weapon
                .as_ref()
                .and_then(|w| weapons.get(w)?.worlds.get(v.weapon_model)?.as_ref());
            // The rig of the models and the weapon held last frame, else
            // the one the models armed with this weapon key.
            let rig = match &body.rig {
                Some((w, rig)) if w.as_ref() == held => rig.clone(),
                _ => {
                    let mut armed = body.character.clone();
                    if let Some(model) = held {
                        armed
                            .attachments
                            .insert(0, (model.clone(), Some(WEAPON_TAG.to_string())));
                    }
                    let rig = crate::cod2_players::rig_for(
                        &mut self.rigs,
                        &mut self.parts,
                        src,
                        armed,
                        "cod4",
                    );
                    body.rig = Some((held.cloned(), rig.clone()));
                    rig
                }
            };
            let Some((rig, bones)) = rig else {
                continue;
            };
            let body = self.bodies.get_mut(n).expect("inserted above");
            body.body.cod4_lean = Some(self.lean);
            let Some(set) = self.anims.as_mut().and_then(|s| s.as_mut()) else {
                return out;
            };
            crate::cod2_players::step_body(
                &mut body.body,
                &mut body.seen_ms,
                &set.anims,
                &v.frame,
                render_time,
                frametime_ms,
                snapshot_ms,
                swing_speed,
            );
            let gun = guns.get(i).and_then(Option::as_ref);
            if !v.corpse && gun.is_none() && !seen(v.frame.origin) {
                self.held.insert(
                    *n,
                    Held {
                        frame: v.frame,
                        rig,
                        bones,
                    },
                );
                continue;
            }
            let (frame, worlds) = bone_worlds(
                set,
                src,
                self.ragdoll.as_ref().map(|w| {
                    let world = Solids {
                        clip: &w.clip,
                        solids: &self.solids,
                    };
                    (world, *n)
                }),
                &body.body,
                &rig,
                &v.frame,
                gun,
                self.view_origin,
                render_time,
            );
            if v.corpse {
                let body = self.bodies.get_mut(n).expect("inserted above");
                let rag = v
                    .ragdoll
                    .then_some(self.ragdolls.as_mut().map(|(_, r)| r))
                    .flatten();
                // A corpse whose ragdoll draws skins the ragdoll's bones
                // alone, the death anim's locals under them (10.7.2): the
                // death anim's own skins are never drawn (cod4-client-perf.md
                // 31), and a corpse fires no tag.
                let transform = frame.transform();
                if let Some((models, transform)) = ragdolled(body, rag, &rig, transform, &worlds) {
                    out.push((i, rig.clone(), PosedPlayer { transform, models }));
                    continue;
                }
            }
            let drawn = posed_worlds(&rig, &worlds, &frame);
            put_tags(
                (&mut self.tags, &mut self.heads),
                *n,
                bones,
                &worlds,
                drawn.transform,
            );
            out.push((i, rig.clone(), drawn));
        }
        out
    }

    /// Poses the bodies of `numbers` the last [`Self::posed_where`] held, for
    /// their tags and heads alone, as it would have posed them; returns
    /// whether it posed any.
    pub fn finish(&mut self, src: &BodySource, numbers: impl IntoIterator<Item = u32>) -> bool {
        let mut any = false;
        for n in numbers {
            let Some(h) = self.held.remove(&n) else {
                continue;
            };
            let (Some(body), Some(set), Some(render_time)) = (
                self.bodies.get(&n),
                self.anims.as_mut().and_then(|s| s.as_mut()),
                self.last_ms,
            ) else {
                continue;
            };
            let (frame, worlds) = bone_worlds(
                set,
                src,
                self.ragdoll.as_ref().map(|w| {
                    let world = Solids {
                        clip: &w.clip,
                        solids: &self.solids,
                    };
                    (world, n)
                }),
                &body.body,
                &h.rig,
                &h.frame,
                None,
                self.view_origin,
                render_time,
            );
            put_tags(
                (&mut self.tags, &mut self.heads),
                n,
                h.bones,
                &worlds,
                frame.transform(),
            );
            any = true;
        }
        any
    }

    /// The bodies the last [`Self::posed_where`] held unposed.
    pub fn held(&self) -> impl Iterator<Item = u32> + '_ {
        self.held.keys().copied()
    }

    /// Body `n`'s `j_head` in the world, posing it if it was held.
    pub fn head(&mut self, src: &BodySource, n: u32) -> Option<Vec3> {
        self.finish(src, [n]);
        self.heads.get(&n).copied()
    }
}

/// A body's frame as drawn and its bones in it at `render_time`.
/// `CG_PlayerTurretPositionAndBlend`: a gunner stands where his gun's
/// placement puts him, turned with it, the group's leaves weighted as the
/// server's (cod4-gsc.md 9.2); origin and angles in 1.7's client
/// arithmetic, traced through `world` past the body's own entity (9.2.3),
/// its gun's `tag_weapon` built about the view origin `view` (9.2.3.3).
#[allow(clippy::too_many_arguments)]
fn bone_worlds(
    set: &mut PlayerAnimSet,
    src: &BodySource,
    world: Option<(Solids, u32)>,
    body: &PlayerBody,
    rig: &PlayerRig,
    at: &vcod_cod2::player::BodyFrame,
    gun: Option<&GunInfo>,
    view: Vec3,
    render_time: i32,
) -> (vcod_cod2::player::BodyFrame, Vec<(Vec3, Quat)>) {
    let mut frame = *at;
    let placed = gun.and_then(|g| {
        vcod_cod2::player::gunner_placement(
            vcod_common::turretpose::GunnerRule::Iw3,
            set,
            src,
            at,
            &g.frame,
            g.tags,
            g.rotate_inc,
        )
    });
    let place = placed
        .as_ref()
        .and(gun)
        .and_then(|g| client_place(set, src, at, g, view));
    let turret = crate::cod2_players::place_gunner(&mut frame, placed.as_ref());
    if let Some(place) = place {
        let fraction = world.map_or(1.0, |(w, n)| {
            let (start, end) = place.trace;
            w.trace_client(start, end, Vec3::ZERO, Vec3::ZERO, n, PLACE_MASK)
                .fraction
        });
        frame.origin = place.traced(fraction);
        frame.angles = place.angles;
    }
    let (pose, sampled) = drawn_locals(body, rig, set, src, &frame, render_time, turret);
    // `iw3mp.exe`'s `DObjCalcSkel` (0x57fbd0): the control bones turn in
    // `tag_origin`'s frame (cod4-player-anims.md 8); a gunner's take none.
    let controls = turret.is_none().then(|| *body.controls());
    let worlds = vcod_cod4::skel::worlds_of(&vcod_cod4::skel::player_mats_sampled(
        &rig.skeleton,
        &pose,
        &sampled,
        controls.as_ref(),
        Cod4Arith::Client,
    ));
    (frame, worlds)
}

/// Body `n`'s weapon tags and `j_head` in the world, its bones at
/// `worlds` under `transform`.
fn put_tags(
    (tags, heads): (&mut HashMap<u32, WeaponTags>, &mut HashMap<u32, Vec3>),
    n: u32,
    [flash, head, brass]: TagBones,
    worlds: &[(Vec3, Quat)],
    transform: Mat4,
) {
    let (_, turn, at) = transform.to_scale_rotation_translation();
    let tag = |b: Option<usize>| {
        let (p, q) = *worlds.get(b?)?;
        Some((turn * p + at, turn * q))
    };
    tags.insert(
        n,
        WeaponTags {
            flash: tag(flash),
            brass: tag(brass),
        },
    );
    if let Some((p, _)) = tag(head) {
        heads.insert(n, p);
    }
}

/// What a body must reach to be posed (cod4-client-perf.md 51): the drawn
/// view, the ground its sun shadow can fall on in view, or a spot light
/// that can shadow. A body is a sphere round its origin.
pub struct Reach {
    eye: Vec3,
    /// Inward normals of the planes through the eye whose half-spaces
    /// meet in the view's frustum swept toward the sun.
    planes: Vec<Vec3>,
    /// The shadowing spot lights whose spheres meet the view: origins and
    /// radii.
    spots: Vec<(Vec3, f32)>,
}

/// A body's sphere: up from its origin, and a radius over a prone body
/// and its weapon, a lean or a pain anim.
const BODY_MID: f32 = 36.0;
const BODY_RADIUS: f32 = 112.0;

impl Reach {
    /// The view from `eye` along `basis` (forward, right, up) whose sides
    /// lie within `tan` of forward both ways (any roll), its shadows cast
    /// along `to_sun`'s reverse and by the spot lights in `spots`.
    pub fn new(
        eye: Vec3,
        (fwd, right, up): (Vec3, Vec3, Vec3),
        tan: f32,
        to_sun: Option<Vec3>,
        spots: Vec<(Vec3, f32)>,
    ) -> Reach {
        let corners: Vec<Vec3> = [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)]
            .iter()
            .map(|(x, y)| fwd + right * (x * tan) + up * (y * tan))
            .collect();
        let sun = to_sun
            .map(|s| s.normalize_or_zero())
            .filter(|s| *s != Vec3::ZERO);
        let planes = cone_planes(&[&corners[..], sun.as_slice()].concat());
        // A spot light shadows only what it lights in view.
        let view = cone_planes(&corners);
        let spots = spots
            .into_iter()
            .filter(|(o, r)| view.iter().all(|n| n.dot(*o - eye) >= -r))
            .collect();
        Reach { eye, planes, spots }
    }

    /// Whether a body at `origin` can draw in view or cast into it.
    pub fn reaches(&self, origin: Vec3) -> bool {
        let c = origin + Vec3::Z * BODY_MID;
        self.planes
            .iter()
            .all(|n| n.dot(c - self.eye) >= -BODY_RADIUS)
            || self
                .spots
                .iter()
                .any(|(o, r)| c.distance_squared(*o) <= (r + BODY_RADIUS) * (r + BODY_RADIUS))
    }
}

/// The inward normals of the planes through the apex that bound the cone
/// `rays` span: a plane through two of them bounds it when every other
/// lies on one side.
fn cone_planes(rays: &[Vec3]) -> Vec<Vec3> {
    let mut planes = Vec::new();
    for a in 0..rays.len() {
        for b in a + 1..rays.len() {
            let n = rays[a].cross(rays[b]).normalize_or_zero();
            if n == Vec3::ZERO {
                continue;
            }
            let others = || {
                (0..rays.len())
                    .filter(|&k| k != a && k != b)
                    .map(|k| n.dot(rays[k]))
            };
            if others().all(|d| d >= -1e-4) {
                planes.push(n);
            } else if others().all(|d| d <= 1e-4) {
                planes.push(-n);
            }
        }
    }
    planes
}

/// The point trace's mask under a placed gunner (`iw3mp.exe` 0x4452a9).
const PLACE_MASK: u32 = 0x281_0011;

/// `CG_PlayerTurretPositionAndBlend` in the client's arithmetic
/// ([`vcod_cod4::gunner_place::place_client`]) for a body on gun `g`:
/// `tag_weapon` off the gun's skeleton built about the view origin `view`
/// ([`vcod_cod4::gunner_place::tag_weapon_world`]), else posed off its
/// bind and taken to the world by the gun's angles and origin; the gun's
/// `animHorRotateInc` and the legs' turret rows. `None` when the legs anim
/// is no turret group.
fn client_place(
    set: &mut vcod_cod2::player::PlayerAnimSet,
    src: &BodySource,
    f: &vcod_cod2::player::BodyFrame,
    g: &GunInfo,
    view: Vec3,
) -> Option<vcod_cod4::gunner_place::ClientPlaced> {
    use vcod_common::turretpose::{angles_quat, tag_weapon_local};
    let anims = set.anims.clone();
    let rows = vcod_cod4::gunner_place::turret_rows(&anims, |n| set.clip(src, n), f.legs_anim)?;
    let gun = &g.frame;
    let (tag, axis0) = match &g.skel {
        Some(skel) => {
            let (tag, axis) = vcod_cod4::gunner_place::tag_weapon_world(
                skel, gun.origin, gun.angles, gun.barrel, view, &g.sampled,
            );
            (tag, [axis[0][0], axis[0][1]])
        }
        None => {
            let (local, local_rot) = tag_weapon_local(g.tags.0, g.tags.1, gun.barrel);
            let turn = angles_quat(gun.angles);
            let axis0 = (turn * local_rot) * Vec3::X;
            (gun.origin + turn * local, [axis0.x, axis0.y])
        }
    };
    vcod_cod4::gunner_place::place_client(
        tag,
        axis0,
        g.frame.origin,
        g.frame.angles,
        f.origin,
        &rows,
        g.rotate_inc,
    )
}

/// What [`Cod4Players::body_pose`] hands a test: the rig, the shared
/// sampler's pose, the drawn locals ([`drawn_locals`]) and the controls.
#[cfg(test)]
pub(crate) struct BodyPose {
    pub rig: Rc<PlayerRig>,
    pub shared: vcod_common::skeleton::PoseBuffer,
    pub pose: vcod_common::skeleton::PoseBuffer,
    pub sampled: Vec<Option<vcod_cod4::skel::AnimMat>>,
    pub controls: vcod_common::playerpose::Controllers,
}

/// A drawn body's locals at `render_time`: `iw3mp.exe`'s `DObjCalcAnim`
/// (0x5875f0) over its tree, each clip off its seconds, in the client's
/// arithmetic (`vcod_cod4::xanimcalc::player_locals`, cod4-player-anims.md
/// 11), over the bind pose. A gunner's legs, whose turret rows that tree
/// does not carry, or a clip the zones lack keep the shared sampler's
/// pose.
pub(crate) fn drawn_locals(
    body: &PlayerBody,
    rig: &PlayerRig,
    set: &mut PlayerAnimSet,
    src: &BodySource,
    frame: &vcod_cod2::player::BodyFrame,
    render_time: i32,
    turret: Option<(usize, &[vcod_common::turretpose::TurretRow])>,
) -> (
    vcod_common::skeleton::PoseBuffer,
    Vec<Option<vcod_cod4::skel::AnimMat>>,
) {
    let sampled = turret.is_none().then(|| {
        let channels = body.leaves(set, src, frame, render_time, false)?;
        let models: Vec<&str> = rig.models.iter().map(|(m, _)| m.as_str()).collect();
        vcod_cod4::xanimcalc::player_locals(
            src,
            &rig.skeleton,
            &models,
            &channels,
            Cod4Arith::Client,
        )
    });
    match sampled.flatten() {
        Some(s) => (vcod_common::skeleton::PoseBuffer::drawn(&rig.skeleton), s),
        None => (
            body.pose(rig, set, src, frame, render_time, turret),
            Vec::new(),
        ),
    }
}

/// The skin matrices of every model of `rig` with its bones at `worlds`
/// (the body's frame), under `f`'s transform.
fn posed_worlds(
    rig: &PlayerRig,
    worlds: &[(Vec3, Quat)],
    f: &vcod_cod2::player::BodyFrame,
) -> PosedPlayer {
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

/// A corpse's ragdoll on this frame: its slot taken the first frame its
/// entity reads a ragdoll type with `ragdoll_enable` on, fed the death
/// anim's pose (`model_worlds`, the body's frame) every frame, let go once
/// its entity takes another type. Its skins and the transform they are
/// under once it draws, the entity's origin moved to the ragdoll's root as
/// 0x5ba060 moves it (cod4-player-anims.md 10.7.2); `None` draws the death
/// anim's pose.
fn ragdolled(
    body: &mut Body,
    rag: Option<&mut Ragdolls>,
    rig: &PlayerRig,
    transform: Mat4,
    model_worlds: &[(Vec3, Quat)],
) -> Option<(Skins, Mat4)> {
    let Some(r) = rag else {
        body.ragdoll = Rag::None;
        return None;
    };
    if matches!(body.ragdoll, Rag::None) {
        body.rag_skins = None;
        body.ragdoll = r.create().map_or(Rag::Refused, Rag::On);
    }
    let Rag::On(id) = body.ragdoll else {
        return None;
    };
    if r.state(id).is_none_or(|s| s == RagState::Free) {
        r.release(id);
        body.ragdoll = Rag::Refused;
        return None;
    }
    let (_, turn, at) = transform.to_scale_rotation_translation();
    let world: Vec<(Vec3, Quat)> = model_worlds
        .iter()
        .map(|&(p, q)| (turn * p + at, turn * q))
        .collect();
    let mut base = vec![(Vec3::ZERO, Quat::IDENTITY); rig.skeleton.bone_count()];
    if let Some((_, m)) = rig.models.first() {
        for (b, &k) in m.bones.iter().zip(rig.skeleton.model_map(0)) {
            base[k] = (b.pos, b.rot);
        }
    }
    r.feed(
        id,
        &DObj {
            skel: &rig.skeleton,
            base: &base,
            origin: r.root(id).unwrap_or(at),
            turn,
            world: &world,
        },
    );
    r.pose(id)?;
    let mut moved = transform;
    if let Some(root) = r.root(id) {
        moved.w_axis = root.extend(1.0);
    }
    Some((ragdoll_skins(body, r, id, rig, moved), moved))
}

/// The skins of a corpse at its ragdoll's pose, kept while the pose, the
/// rig and the entity's transform hold (cod4-client-perf.md 38).
fn ragdoll_skins(
    body: &mut Body,
    r: &Ragdolls,
    id: SlotId,
    rig: &PlayerRig,
    transform: Mat4,
) -> Skins {
    let key = (
        r.version(id),
        std::ptr::from_ref(rig) as usize,
        transform.to_cols_array().map(f32::to_bits),
    );
    if let Some((k, skins)) = &body.rag_skins
        && *k == key
    {
        return skins.clone();
    }
    let (_, turn, at) = transform.to_scale_rotation_translation();
    let inv = turn.inverse();
    let local: Vec<(Vec3, Quat)> = r
        .pose(id)
        .unwrap_or_default()
        .iter()
        .map(|&(p, q)| (inv * (p - at), inv * q))
        .collect();
    let skins: Skins = rig
        .models
        .iter()
        .enumerate()
        .map(|(i, (name, _))| (name.clone(), rig.skeleton.skin_matrices(&local, i)))
        .collect();
    body.rag_skins = Some((key, skins.clone()));
    skins
}

/// The ragdoll push a fired event carries (`CG_EntityEvent`'s
/// `Ragdoll_ExplosionEvent` calls, iw3mp.exe 0x436b3e..0x437359,
/// cod4-player-anims.md 10.1): a grenade's explode reaches its weapon's
/// `explosionRadius` falling off from the middle, a rocket's or a
/// custom one's the whole radius at full force; the script
/// `physicsExplosionSphere` and `..Cylinder` carry the outer radius as
/// the parm and the inner and the magnitude in `lerp.u`, `physicsJolt`
/// the inner and the impulse there.
pub fn explosion_of(
    f: &crate::play::cod4::Fired,
    weapons: &[String],
    defs: &HashMap<String, crate::cod4_audio::WeaponAv>,
) -> Option<Explosion> {
    let radius = crate::play::cod4::weapon_name(weapons, f.weapon)
        .and_then(|w| defs.get(w))
        .map(|w| w.explosion_radius);
    explosion_at(f, radius)
}

/// [`explosion_of`] with the fired weapon's `explosionRadius` given.
pub fn explosion_at(f: &crate::play::cod4::Fired, radius: Option<f32>) -> Option<Explosion> {
    let word = |k: usize| {
        f.state.as_ref().map_or(0.0, |e| {
            crate::play::cod4::ent_f32(e, &format!("lerp.u.anonymous.data[{k}]"))
        })
    };
    let radius = || radius.filter(|r| *r > 0.0);
    let mut e = Explosion {
        origin: f.origin,
        inner: 0.0,
        outer: 0.0,
        cylinder: false,
        impulse: Vec3::ZERO,
        scale: 1.0,
    };
    match f.name {
        "EV_GRENADE_EXPLODE" => e.outer = radius()?,
        "EV_ROCKET_EXPLODE"
        | "EV_ROCKET_EXPLODE_NOMARKS"
        | "EV_CUSTOM_EXPLODE"
        | "EV_CUSTOM_EXPLODE_NOMARKS" => {
            e.outer = radius()?;
            e.inner = e.outer;
        }
        "EV_PHYS_EXPLOSION_SPHERE" | "EV_PHYS_EXPLOSION_CYLINDER" => {
            e.outer = f.parm as i32 as f32;
            e.inner = word(0);
            e.scale = word(1);
            e.cylinder = f.name == "EV_PHYS_EXPLOSION_CYLINDER";
        }
        "EV_PHYS_EXPLOSION_JOLT" => {
            e.outer = f.parm as i32 as f32;
            e.inner = word(0);
            e.impulse = Vec3::new(word(1), word(2), word(3));
            e.cylinder = true;
        }
        _ => return None,
    }
    (e.outer > 0.0).then_some(e)
}

#[cfg(test)]
mod tests {
    use super::Reach;
    use glam::Vec3;

    /// A body behind and below the eye is out of the view, and out of its
    /// shadows unless a low sun behind the eye throws his shadow forward
    /// into it or a shadowing spot light that lights the view holds him.
    #[test]
    fn a_body_behind_the_view_reaches_it_only_by_a_shadow() {
        let basis = (Vec3::X, Vec3::NEG_Y, Vec3::Z);
        let reach = |sun: Option<Vec3>, spots| Reach::new(Vec3::ZERO, basis, 1.0, sun, spots);
        let (ahead, behind) = (Vec3::new(400.0, 0.0, -60.0), Vec3::new(-400.0, 0.0, -60.0));
        assert!(reach(None, Vec::new()).reaches(ahead));
        assert!(!reach(None, Vec::new()).reaches(behind));
        assert!(reach(Some(Vec3::new(-2.0, 0.0, 1.0)), Vec::new()).reaches(behind));
        // A high sun behind drops it under the view's lower edge.
        assert!(!reach(Some(Vec3::new(-1.0, 0.0, 1.0)), Vec::new()).reaches(behind));
        assert!(!reach(Some(Vec3::new(2.0, 0.0, 1.0)), Vec::new()).reaches(behind));
        let spot = |at: f32, r: f32| vec![(Vec3::new(at, 0.0, 0.0), r)];
        assert!(reach(None, spot(-100.0, 400.0)).reaches(behind));
        assert!(!reach(None, spot(-900.0, 400.0)).reaches(behind));
        // Looking at the sun, the sweep adds nothing behind.
        assert!(!reach(Some(Vec3::X), Vec::new()).reaches(behind));
    }
}
