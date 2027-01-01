//! CoD4 players and corpses posed, renderer-free (docs/research/cod4-player-anims.md): each body's
//! rig built once, its legs and torso stepped and posed every frame by `vcod_cod2::player`'s body
//! under CoD4's controllers, the clips and models coming out of the zones through a [`BodySource`].

use glam::{Mat4, Quat, Vec3};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use vcod_cod2::player::{
    Character, PlayerAnimSet, PlayerBody, PlayerRig, PosedPlayer, RigParts, posed,
};
use vcod_cod4::anim::BodySource;
use vcod_cod4::ragdoll::{DObj, Dvars, Explosion, RagdollDef, Ragdolls, SlotId, State as RagState};
use vcod_common::playerpose::{Cod4Arith, LeanDvars};

use crate::cod4_fly::WeaponModels;
use crate::fx::sim::{TagBolt, TagPose};
use crate::fx::tags::Placed;
use crate::play::cod4::BodyView;
use crate::play::cod4_predict::{Solid, Solids};

/// `cg_weaponrightbone`'s default (`CG_AttachWeapon`).
const WEAPON_TAG: &str = "tag_weapon_right";

/// A corpse whose death anim still plays (`BG_RunLerpFrameRate`'s new-anim flag), the same `eFlags`
/// bit on CoD2 and CoD4.
const FRESH_CORPSE: i32 = vcod_cod2::player::eflags::FRESH_CORPSE;

/// A posed body's held weapon tags in the world (cod4-effects.md 10).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WeaponTags {
    pub flash: Option<(Vec3, Quat)>,
    pub brass: Option<(Vec3, Quat)>,
}

/// The gun a gunner rides, as the placement reads it: `tag_aim` and `tag_weapon` are the model's at
/// the bind.
#[derive(Clone, Debug)]
pub struct GunInfo {
    pub frame: vcod_cod2::player::GunFrame,
    pub tags: (Vec3, Vec3),
    /// `tag_weapon`'s source in 1.7's client (cod4-gsc.md 9.2.3.3); `None`
    /// when the zones lack the model's bones, which leaves the tag off the
    /// bind.
    pub skel: Option<vcod_cod4::gunner_place::GunSkel>,
    /// The locals the gun's tree gives its bones; empty for none.
    pub sampled: Vec<Option<vcod_cod4::skel::AnimMat>>,
    pub rotate_inc: f32,
}

struct Body {
    character: Character,
    body: PlayerBody,
    /// Its clips hold still while it is not drawn.
    seen_ms: i32,
    /// A corpse's client and its `eFlags` teleport bit when it was last reset.
    corpse: Option<(i32, i32)>,
    /// A corpse's ragdoll once its entity took a ragdoll type.
    ragdoll: Rag,
    /// The rig last drawn (`None` when it did not build).
    rig: Option<HeldRig>,
    /// The skins as last drawn and their key; a sleeping ragdoll draws them again
    /// (cod4-client-perf.md 38).
    rag_skins: Option<(RagSkinsKey, Skins)>,
}

type RagSkinsKey = (u64, usize, [u32; 16]);
/// Each rig model's name and skin matrices.
type Skins = Vec<(String, Vec<glam::Mat4>)>;

type HeldRig = (Option<String>, Option<(Rc<PlayerRig>, TagBones)>);
/// A rig's `tag_flash`, `j_head` and `tag_brass` bones.
type TagBones = [Option<usize>; 3];

/// A body stepped but not posed: what posing it later in the frame takes.
struct Held {
    frame: vcod_cod2::player::BodyFrame,
    rig: Rc<PlayerRig>,
    bones: TagBones,
}

/// A corpse's ragdoll. A refused one (no slot under `ragdoll_max_simulating`, a def bone missing,
/// the tunnel test) keeps its death anim.
#[derive(Default)]
enum Rag {
    #[default]
    None,
    On(SlotId),
    Refused,
}

#[derive(Clone)]
pub struct RagdollWorld {
    pub def: Arc<RagdollDef>,
    pub clip: Arc<vcod_cod4::collision::ClipMap>,
    pub dvars: Dvars,
}

/// `eFlags`' teleport bit, which `G_SpawnPlayerClone` flips on each reuse
/// of a body queue slot.
const TELEPORT: i32 = 0x2;

/// Its client's models, less any attachment on `J_Spine4` (cod4-player-anims.md 9).
fn corpse_character(c: &Character) -> Character {
    let mut c = c.clone();
    c.attachments.retain(|(_, tag)| {
        !tag.as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case("j_spine4"))
    });
    c
}

/// One session's bodies: the anim set, the rigs by character (weapon included) and one [`Body`] per
/// entity.
pub struct Cod4Players {
    /// `None` until first needed; `Some(None)` once the load failed.
    anims: Option<Option<PlayerAnimSet>>,
    rigs: HashMap<Character, Option<Rc<PlayerRig>>>,
    /// Shared across every weapon and head a body is seen with (cod4-client-perf.md 23).
    parts: RigParts,
    bodies: HashMap<u32, Body>,
    /// The numbers that have held a corpse on this map: each has a DObj from then on.
    corpses: HashSet<u32>,
    /// The server's lean dvars, set by the caller.
    pub lean: LeanDvars,
    /// The last frame's render time, for the next frame's step.
    last_ms: Option<i32>,
    /// The last [`Self::posed`]'s weapon tags by entity number, a held body's once [`Self::finish`]
    /// poses it.
    pub tags: HashMap<u32, WeaponTags>,
    /// The last [`Self::posed`]'s `j_head` in the world by entity number; a held body's as `tags`.
    pub heads: HashMap<u32, Vec3>,
    /// The last [`Self::posed`]'s bodies left unposed.
    held: HashMap<u32, Held>,
    /// The bodies the last [`Self::posed`] drew, and those posed since.
    placed: HashMap<u32, Placed<Rc<PlayerRig>>>,
    /// Set by the caller; without it corpses only play their death anims.
    pub ragdoll: Option<RagdollWorld>,
    /// The snapshot's solids, set by the caller: a placed gunner's trace
    /// meets them.
    pub solids: Vec<Solid>,
    /// The frame's view origin (`iw3mp.exe` 0x797648), set by the caller: a gunner's gun skeleton
    /// is built about it (cod4-gsc.md 9.2.3.3).
    pub view_origin: Vec3,
    /// The world the pool was made for, kept while its def and its clip map stay.
    ragdolls: Option<(RagdollWorld, Ragdolls)>,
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
            corpses: HashSet::new(),
            lean: LeanDvars::default(),
            last_ms: None,
            tags: HashMap::new(),
            heads: HashMap::new(),
            held: HashMap::new(),
            placed: HashMap::new(),
            ragdoll: None,
            solids: Vec::new(),
            view_origin: Vec3::ZERO,
            ragdolls: None,
            seed: Default::default(),
        }
    }
}

impl Cod4Players {
    /// How many wire indices the anim set's tree has, 0 when it failed to load.
    #[cfg(test)]
    pub fn anim_count(&mut self, src: &BodySource) -> usize {
        self.set(src).map_or(0, |s| s.anims.index.len())
    }

    /// The anim wire value `wire` plays, `None` past the tree.
    #[cfg(test)]
    pub fn anim_name(&mut self, src: &BodySource, wire: i32) -> Option<String> {
        Some(self.set(src)?.anims.name(wire)?.to_string())
    }

    /// By wire value, the toggle bit off ([`vcod_cod4::pmove::anim::movetype_mask`]); `None`
    /// without the anim set.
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

    /// The wire values of the legs anims a `fireweapon` clause puts on (the grenade throws');
    /// `None` without the anim set.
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

    /// `Ragdoll_ExplosionEvent` (cod4-player-anims.md 10.1) on every corpse whose ragdoll runs or
    /// sleeps; how many it reached.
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

    /// Body `n`'s rig, its pose at `render_time` and its controls, as [`Self::posed`] last stepped
    /// it, for the A/B against the server's arithmetic.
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
        let shared = body.body.pose(&rig, set, src, frame, render_time);
        let (pose, sampled) = drawn_locals(&body.body, &rig, set, src, frame, render_time);
        Some(BodyPose {
            rig,
            shared,
            pose,
            sampled,
            controls: *body.body.controls(),
        })
    }

    /// The legs' and the torso's tree of body `n`, as [`Self::posed`] last stepped it.
    #[cfg(test)]
    pub(crate) fn tree(
        &mut self,
        src: &BodySource,
        n: u32,
        frame: &vcod_cod2::player::BodyFrame,
        render_time: i32,
    ) -> Option<[(f32, Vec<vcod_common::playerpose::LeafTree>); 2]> {
        let set = self.anims.as_mut()?.as_mut()?;
        let body = &self.bodies.get(&n)?.body;
        body.leaves(set, src, frame, render_time, false)
    }

    /// The controls body `n`'s pose turns by.
    #[cfg(test)]
    pub(crate) fn controls(
        &self,
        n: u32,
        frame: &vcod_cod2::player::BodyFrame,
    ) -> Option<vcod_common::playerpose::Controllers> {
        self.bodies.get(&n)?.body.drawn_controls(frame)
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

    /// `Ragdoll_Update`, once a frame before the bodies pose. The pool is made anew when the def or
    /// the clip map changes. Without a world or `ragdoll_enable` every slot goes and the corpses
    /// keep their death anims.
    fn step_ragdolls(&mut self, frametime_ms: i32) {
        let Some(w) = self.ragdoll.as_ref().filter(|w| w.dvars.enable) else {
            if self.ragdolls.take().is_some() {
                for b in self.bodies.values_mut() {
                    b.ragdoll = Rag::None;
                }
            }
            return;
        };
        let same = |k: &RagdollWorld| Arc::ptr_eq(&k.def, &w.def) && Arc::ptr_eq(&k.clip, &w.clip);
        if !self.ragdolls.as_ref().is_some_and(|(k, _)| same(k)) {
            for b in self.bodies.values_mut() {
                b.ragdoll = Rag::None;
            }
            self.ragdolls = Some((w.clone(), Ragdolls::new(w.def.clone(), w.dvars)));
        }
        let (_, r) = self.ragdolls.as_mut().expect("made above");
        r.dvars = w.dvars;
        r.update(frametime_ms, &*w.clip);
    }

    /// Bodies a snapshot did not list since the last frame, ahead of [`Self::posed_where`]: in the
    /// next that did, `CG_SetNextSnap` (0x44d860) ran `CG_ResetEntity` on them.
    pub(crate) fn left(&mut self, gone: &[u32]) {
        for n in gone {
            if let Some(b) = self.bodies.get_mut(n) {
                b.body.teleport = None;
                if let Some((_, teleport)) = &mut b.corpse {
                    *teleport = -1;
                }
            }
        }
    }

    /// `CG_ResetEntity`'s corpse arm (cod4-player-anims.md 9): a new corpse copies its client's
    /// models and keeps them; a fresh one also takes over the client's live body.
    fn adopt_corpses(&mut self, bodies: &[(u32, &BodyView)], render_time: i32, frametime_ms: i32) {
        for (n, v) in bodies.iter().filter(|(_, v)| v.frame.corpse) {
            let client = v.frame.client_num;
            let teleport = v.frame.eflags & TELEPORT;
            let old = self.bodies.get(n);
            if old.is_some_and(|b| b.corpse.is_some_and(|(_, t)| t == teleport)) {
                continue;
            }
            // A number's first corpse has no DObj to step yet (cod4-player-anims.md 9).
            let still_ms = match self.corpses.insert(*n) {
                true => frametime_ms,
                false => 0,
            };
            let character = corpse_character(&v.character);
            let body = if v.frame.eflags & FRESH_CORPSE != 0 {
                let live = u32::try_from(client).ok().and_then(|c| self.bodies.get(&c));
                live.map(|b| (character, b.body.clone(), b.seen_ms.wrapping_sub(still_ms)))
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
    }

    /// `snapshot_ms` is the newest snapshot's time, the clock a body's anim rate reads. Each posed
    /// body comes back with its index in `bodies`; one whose rig does not build is left out. `guns`
    /// is parallel to `bodies`.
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

    /// [`Self::posed`], but a live body off a gun whose origin `seen` rejects is stepped and held
    /// until [`Self::finish`] is asked for its tags or head (cod4-client-perf.md 51).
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
        self.placed.clear();
        if self.set(src).is_none() {
            return Vec::new();
        }
        self.adopt_corpses(bodies, render_time, frametime_ms);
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
                body.rig = None;
            }
            let held = held_model(weapons, v);
            // The rig of the models and the weapon held last frame, else
            // the one the models armed with this weapon key.
            let rig = match &body.rig {
                Some((w, rig)) if w.as_ref() == held => rig.clone(),
                _ => {
                    let armed = body.character.clone();
                    let rig = armed_rig(&mut self.rigs, &mut self.parts, src, armed, held);
                    body.rig = Some((held.cloned(), rig.clone()));
                    rig
                }
            };
            let Some((rig, bones)) = rig else {
                continue;
            };
            body.body.cod4_lean = Some(self.lean);
            let Some(set) = self.anims.as_mut().and_then(|s| s.as_mut()) else {
                return out;
            };
            crate::cod2_players::step_body(
                &mut body.body,
                &mut body.seen_ms,
                &set.anims,
                (&v.frame, v.tr_base),
                render_time,
                frametime_ms,
                snapshot_ms,
            );
            let gun = guns.get(i).and_then(Option::as_ref);
            if !v.frame.corpse && gun.is_none() && !seen(v.frame.origin) {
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
                (self.ragdoll.as_ref(), &self.solids, *n),
                &mut body.body,
                &rig,
                &v.frame,
                gun,
                self.view_origin,
                render_time,
            );
            if v.frame.corpse {
                let rag = v
                    .ragdoll
                    .then_some(self.ragdolls.as_mut().map(|(_, r)| r))
                    .flatten();
                // The ragdoll's bones alone, the death anim's locals under them
                // (cod4-player-anims.md 10.7.2); a corpse fires no tag.
                let transform = frame.transform();
                if let Some((models, transform)) = ragdolled(body, rag, &rig, transform, &worlds) {
                    if let (Rag::On(id), Some((_, r))) = (&body.ragdoll, &self.ragdolls) {
                        let placed = Placed {
                            model: rig.clone(),
                            worlds: r.pose(*id).unwrap_or_default().to_vec(),
                            transform: Mat4::IDENTITY,
                        };
                        self.placed.insert(*n, placed);
                    }
                    out.push((i, rig.clone(), PosedPlayer { transform, models }));
                    continue;
                }
            }
            let drawn = posed(&rig, &worlds, &frame);
            let placed = Placed {
                model: rig.clone(),
                worlds,
                transform: drawn.transform,
            };
            put_tags((&mut self.tags, &mut self.heads), *n, bones, &placed);
            self.placed.insert(*n, placed);
            out.push((i, rig.clone(), drawn));
        }
        out
    }

    /// Poses the held bodies of `numbers`, for their tags and heads alone; returns whether it posed
    /// any.
    pub fn finish(&mut self, src: &BodySource, numbers: impl IntoIterator<Item = u32>) -> bool {
        let mut any = false;
        for n in numbers {
            let Some(h) = self.held.remove(&n) else {
                continue;
            };
            let (Some(body), Some(set), Some(render_time)) = (
                self.bodies.get_mut(&n),
                self.anims.as_mut().and_then(|s| s.as_mut()),
                self.last_ms,
            ) else {
                continue;
            };
            let (frame, worlds) = bone_worlds(
                set,
                src,
                (self.ragdoll.as_ref(), &self.solids, n),
                &mut body.body,
                &h.rig,
                &h.frame,
                None,
                self.view_origin,
                render_time,
            );
            let placed = Placed {
                model: h.rig,
                worlds,
                transform: frame.transform(),
            };
            put_tags((&mut self.tags, &mut self.heads), n, h.bones, &placed);
            self.placed.insert(n, placed);
            any = true;
        }
        any
    }

    /// Body `n`'s `tag_flash` in its own frame, as the last [`Self::posed_where`] left the anims.
    pub fn flash_in_body(&mut self, src: &BodySource, n: u32) -> Option<Vec3> {
        self.finish(src, [n]);
        let (_, [flash, ..]) = self.bodies.get(&n)?.rig.as_ref()?.1.as_ref()?;
        Some(self.placed.get(&n)?.worlds.get((*flash)?)?.0)
    }

    /// The bodies the last [`Self::posed_where`] held unposed.
    pub fn held(&self) -> impl Iterator<Item = u32> + '_ {
        self.held.keys().copied()
    }

    /// Poses body `n` for its tags alone, no anim on it.
    pub fn place_still(
        &mut self,
        src: &BodySource,
        weapons: &HashMap<String, WeaponModels>,
        n: u32,
        v: &BodyView,
    ) {
        let armed = v.character.clone();
        let held = held_model(weapons, v);
        let rig = armed_rig(&mut self.rigs, &mut self.parts, src, armed, held);
        let render_time = self.last_ms.unwrap_or_default();
        let (Some((rig, _)), Some(set)) = (rig, self.set(src)) else {
            return;
        };
        let (mut still, view) = (PlayerBody::default(), Vec3::ZERO);
        let (_, worlds) = bone_worlds(
            set,
            src,
            (None, &[], n),
            &mut still,
            &rig,
            &v.frame,
            None,
            view,
            render_time,
        );
        let turn = vcod_common::turretpose::angles_quat(v.frame.angles);
        let transform = Mat4::from_rotation_translation(turn, v.frame.origin);
        let placed = Placed {
            model: rig,
            worlds,
            transform,
        };
        self.placed.insert(n, placed);
    }

    /// Body `n`'s tag and where it is this frame, for an effect to ride; poses a held body.
    pub fn bolt(&mut self, src: &BodySource, n: u32, tag: &str) -> Option<(TagBolt, TagPose)> {
        self.finish(src, [n]);
        let p = self.placed.get(&n)?;
        p.bolt(n, &p.model.skeleton, tag)
    }

    /// Where the tag of a [`Self::bolt`] is this frame, `None` while its body is not posed.
    pub fn bolt_pose(&self, b: TagBolt) -> Option<TagPose> {
        self.placed.get(&b.entity)?.pose(b)
    }

    /// In the world; poses the body if it was held.
    pub fn head(&mut self, src: &BodySource, n: u32) -> Option<Vec3> {
        self.finish(src, [n]);
        self.heads.get(&n).copied()
    }
}

/// The model `v`'s weapon draws in hand: `worldModel[weaponModel]`, none for an empty slot
/// (`iw3mp.exe` 0x43f8c4..0x43f8dc).
fn held_model<'a>(weapons: &'a HashMap<String, WeaponModels>, v: &BodyView) -> Option<&'a String> {
    weapons
        .get(v.weapon.as_ref()?)?
        .worlds
        .get(v.weapon_model)?
        .as_ref()
}

/// The rig of `armed` with the weapon model `held` in hand.
fn armed_rig(
    rigs: &mut HashMap<Character, Option<Rc<PlayerRig>>>,
    parts: &mut RigParts,
    src: &BodySource,
    mut armed: Character,
    held: Option<&String>,
) -> Option<(Rc<PlayerRig>, TagBones)> {
    if let Some(model) = held {
        armed
            .attachments
            .insert(0, (model.clone(), Some(WEAPON_TAG.to_string())));
    }
    crate::cod2_players::rig_for(rigs, armed, "cod4", |c| {
        let mut rig = PlayerRig::assemble_with(src, c, parts)?;
        let models = rig.models.iter().map(|(m, _)| m.as_str());
        rig.base = src.base_quats(&rig.skeleton, models);
        Ok(rig)
    })
}

/// A body's frame and its bones in it. A gunner stands where his gun's placement puts him
/// (`CG_PlayerTurretPositionAndBlend`, cod4-gsc.md 9.2), traced through the world and its solids
/// past his own entity `n` (9.2.3), the gun's `tag_weapon` built about the view origin `view` (9.2.3.3).
fn bone_worlds(
    set: &mut PlayerAnimSet,
    src: &BodySource,
    (world, solids, n): (Option<&RagdollWorld>, &[Solid], u32),
    body: &mut PlayerBody,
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
    crate::cod2_players::place_gunner(&mut frame, body, placed);
    if let Some(place) = place {
        let fraction = world.map_or(1.0, |w| {
            let clip = &w.clip;
            let w = Solids { clip, solids };
            let (start, end) = place.trace;
            w.trace_client(
                start,
                end,
                Vec3::ZERO,
                Vec3::ZERO,
                n,
                vcod_cod4::pmove::MASK_PLAYERSOLID,
            )
            .fraction
        });
        frame.origin = place.traced(fraction);
        frame.angles = place.angles;
    }
    let (pose, sampled) = drawn_locals(body, rig, set, src, &frame, render_time);
    // `iw3mp.exe`'s `DObjCalcSkel` (0x57fbd0): the control bones turn in
    // `tag_origin`'s frame (cod4-player-anims.md 8).
    let controls = body.drawn_controls(&frame);
    let worlds = vcod_cod4::skel::worlds_of(&vcod_cod4::skel::player_mats_sampled(
        &rig.skeleton,
        &pose,
        &sampled,
        controls.as_ref(),
        Cod4Arith::Client,
    ));
    (frame, worlds)
}

fn put_tags(
    (tags, heads): (&mut HashMap<u32, WeaponTags>, &mut HashMap<u32, Vec3>),
    n: u32,
    [flash, head, brass]: TagBones,
    placed: &Placed<Rc<PlayerRig>>,
) {
    let (_, turn, at) = placed.transform.to_scale_rotation_translation();
    let tag = |b: Option<usize>| {
        let (p, q) = *placed.worlds.get(b?)?;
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

/// What a body, a sphere round its origin, must reach to be posed (cod4-client-perf.md 51): the
/// drawn view, the ground its sun shadow can fall on in view, or a spot light that can shadow.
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
    /// `basis` is forward, right, up; the view's sides lie within `tan` of forward both ways (any
    /// roll), its shadows cast along `to_sun`'s reverse.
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

/// The planes through the apex that bound the cone `rays` span: a plane through two rays bounds it
/// when every other lies on one side.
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

/// `CG_PlayerTurretPositionAndBlend` in the client's arithmetic
/// ([`vcod_cod4::gunner_place::place_client`]). `tag_weapon` comes off the gun's skeleton built
/// about the view origin `view`, else off its bind. `None` when the legs anim is no turret group.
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

/// What [`Cod4Players::body_pose`] hands a test.
#[cfg(test)]
pub(crate) struct BodyPose {
    pub rig: Rc<PlayerRig>,
    pub shared: vcod_common::skeleton::PoseBuffer,
    pub pose: vcod_common::skeleton::PoseBuffer,
    pub sampled: Vec<Option<vcod_cod4::skel::AnimMat>>,
    pub controls: vcod_common::playerpose::Controllers,
}

/// `iw3mp.exe`'s `DObjCalcAnim` (0x5875f0) in the client's arithmetic (cod4-player-anims.md 11). A
/// clip the zones lack keeps the shared sampler's pose.
pub(crate) fn drawn_locals(
    body: &PlayerBody,
    rig: &PlayerRig,
    set: &mut PlayerAnimSet,
    src: &BodySource,
    frame: &vcod_cod2::player::BodyFrame,
    render_time: i32,
) -> (
    vcod_common::skeleton::PoseBuffer,
    Vec<Option<vcod_cod4::skel::AnimMat>>,
) {
    let channels = body.leaves(set, src, frame, render_time, false);
    let sampled = channels.and_then(|channels| {
        let clip = |n: &str| {
            let remap = rig.binds.bind(&rig.skeleton, &set.clip(src, n)?);
            Some((src.parts(n)?, remap))
        };
        vcod_cod4::xanimcalc::player_locals(&rig.base, &channels, clip, Cod4Arith::Client)
    });
    match sampled {
        Some(s) => (vcod_common::skeleton::PoseBuffer::drawn(&rig.skeleton), s),
        None => (body.pose(rig, set, src, frame, render_time), Vec::new()),
    }
}

/// A corpse's ragdoll this frame: its skins and their transform once it draws, the entity's origin
/// moved to the ragdoll's root (0x5ba060, cod4-player-anims.md 10.7.2). `None` draws the death
/// anim's pose (`model_worlds`, the body's frame), which feeds the ragdoll every frame.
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

/// Kept while the pose, the rig and the entity's transform hold (cod4-client-perf.md 38).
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

/// The ragdoll push a fired event carries (`CG_EntityEvent`, iw3mp.exe 0x436b3e..0x437359,
/// cod4-player-anims.md 10.1). The script pushes carry the outer radius as the parm, the inner and
/// the magnitude (`physicsJolt`: the impulse) in `lerp.u`.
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
    let words = vcod_cod4::es_word!(crate::play::cod4::ET_EVENTS, 4 "lerp.u.anonymous.data");
    let word = |k: usize| {
        f.state
            .as_ref()
            .map_or(0.0, |e| crate::play::cod4::ent_f32(e, words[k]))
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
    use super::*;

    #[test]
    fn a_fresh_corpse_takes_the_live_body_at_any_time() {
        let mut players = Cod4Players::default();
        let mut v = BodyView {
            frame: Default::default(),
            tr_base: Vec3::ZERO,
            character: Character::default(),
            weapon: None,
            weapon_model: 0,
            ragdoll: false,
            gun: None,
        };
        (v.frame.corpse, v.frame.eflags) = (true, FRESH_CORPSE);
        players.bodies.insert(
            0,
            Body {
                character: Character::default(),
                body: PlayerBody::default(),
                seen_ms: i32::MIN,
                corpse: None,
                ragdoll: Rag::None,
                rig: None,
                rag_skins: None,
            },
        );
        players.corpses.insert(70);
        players.adopt_corpses(&[(70, &v)], i32::MIN + 16, 16);
        assert_eq!(players.bodies[&70].seen_ms, i32::MIN);
        players.adopt_corpses(&[(72, &v)], i32::MIN + 16, 16);
        assert_eq!(players.bodies[&72].seen_ms, i32::MAX - 15);
    }

    /// 0x44d860, 0x445700: both were missing in one of the snapshots of a long frame.
    #[test]
    fn a_body_gone_for_a_snapshot_starts_over() {
        let mut players = Cod4Players::default();
        let view = |corpse: bool| BodyView {
            frame: vcod_cod2::player::BodyFrame {
                corpse,
                eflags: if corpse { FRESH_CORPSE } else { 0 },
                ..Default::default()
            },
            tr_base: Vec3::ZERO,
            character: Character::default(),
            weapon: None,
            weapon_model: 0,
            ragdoll: false,
            gun: None,
        };
        let mut body = PlayerBody::default();
        body.cod4_lean = Some(Default::default());
        body.enter(&view(false).frame);
        body.turret = Some((1, Vec::new()));
        let live = Body {
            character: Character::default(),
            body,
            seen_ms: 1000,
            corpse: None,
            ragdoll: Rag::None,
            rig: None,
            rag_skins: None,
        };
        players.bodies.insert(0, live);
        let corpse = view(true);
        players.adopt_corpses(&[(70, &corpse)], 1000, 0);
        for (gone, kept, seen_ms) in [(&[][..], true, 1000), (&[0, 70], false, 2000)] {
            players.bodies.get_mut(&0).unwrap().seen_ms = 2000;
            players.left(gone);
            players.adopt_corpses(&[(70, &corpse)], 2000, 0);
            let b = players.bodies.get_mut(&0).unwrap();
            b.body.enter(&view(false).frame);
            assert_eq!(b.body.turret.is_some(), kept, "gone {gone:?}");
            assert_eq!(players.bodies[&70].seen_ms, seen_ms, "gone {gone:?}");
        }
    }

    /// A low sun behind the eye throws his shadow forward into the view.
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
