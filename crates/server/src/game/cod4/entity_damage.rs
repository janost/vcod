//! Rounds and blasts on the entities a script opened to damage
//! (`setCanDamage`, `GameHost::script_takedamage`): the stock maps'
//! destructible cars and barrels (`_destructible.gsc`), which break on the
//! `damage` notify `G_Damage`'s entity arm sends (cod4-combat.md 13).

use std::rc::Rc;

use glam::{Quat, Vec3};
use vcod_cod4::assets::model::XModelCollSurf;
use vcod_common::x87::F80;
use vcod_gsc::{Cx, EntId, Host, Value};

use super::corpse::ShotCorpse;
use super::level::Cod4Level;
use crate::game::combat::segment_meets_box;
use crate::game::host::GameHost;

/// One model of an entity's DObj as a round meets it: its collision
/// surfaces (model space), its bone names and the `partBits` `hidePart`
/// left (a hidden bone's surfaces never clip), and where its model space
/// sits in the entity's: the base model's at the origin, an `attach`ed
/// one's at the base model's tag it hangs on.
#[derive(Clone, Debug)]
pub(crate) struct ModelPart {
    pub surfs: Rc<Vec<XModelCollSurf>>,
    pub bones: Rc<Vec<String>>,
    pub hidden: [u32; 4],
    /// The attachment's model and tag, both empty for the base model.
    pub model: Rc<str>,
    pub tag: Rc<str>,
    pub at: Vec3,
    pub rot: Quat,
}

/// Where a round first meets an entity's models ([`DamageBox::trace_surfs`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModelHit {
    pub fraction: f32,
    /// The struck triangle's normal in the world.
    pub normal: Vec3,
    pub surface_flags: u32,
    /// `G_Damage`'s notify names: the attachment's model and tag (empty
    /// for the base model) and the struck surface's bone.
    pub model: Rc<str>,
    pub tag: Rc<str>,
    pub part: Rc<str>,
}

/// A script model as a round or a blast meets it: its models' collision
/// surfaces placed by its origin and angles, and their bounds in its
/// space (the base model's, else the attachments').
#[derive(Clone, Debug)]
pub(crate) struct DamageBox {
    pub id: EntId,
    pub origin: Vec3,
    pub axis: [Vec3; 3],
    pub mins: Vec3,
    pub maxs: Vec3,
    /// What every part's surfaces lie in, in the world, a unit wide of them.
    world: (Vec3, Vec3),
    pub parts: Vec<ModelPart>,
}

impl DamageBox {
    fn new(
        id: EntId,
        origin: Vec3,
        angles: Vec3,
        bounds: PartsBounds,
        parts: Vec<ModelPart>,
    ) -> Self {
        let axis = vcod_common::x87::angles_to_axis(angles);
        let (lo, hi) = bounds.all;
        let (mid, half) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
        let at = origin + axis[0] * mid.x + axis[1] * mid.y + axis[2] * mid.z;
        let reach = axis[0].abs() * half.x + axis[1].abs() * half.y + axis[2].abs() * half.z;
        let reach = reach + Vec3::ONE;
        DamageBox {
            id,
            origin,
            axis,
            mins: bounds.blast.0,
            maxs: bounds.blast.1,
            world: (at - reach, at + reach),
            parts,
        }
    }

    /// `p` in the entity's frame as `SV_PointTraceToEntity` moves the line
    /// (`cod4_lnxded` 0x819211a): `p - origin` kept, each dot on the stack,
    /// stored.
    fn local(&self, p: Vec3) -> Vec3 {
        let f = F80::from_f32;
        let d: [F80; 3] = std::array::from_fn(|i| f(p[i]) - f(self.origin[i]));
        let dot = |r: Vec3| ((d[0] * f(r.x) + d[1] * f(r.y)) + d[2] * f(r.z)).to_f32();
        Vec3::new(dot(self.axis[0]), dot(self.axis[1]), dot(self.axis[2]))
    }

    /// Where `start` to `end` first crosses one of the models' collision
    /// triangles under `mask` before `limit` (`DObjGeomTraceline` on the
    /// bind pose, every model of the DObj, an attachment's whatever its
    /// `ignoreCollision`: a hidden bone's surfaces skipped).
    pub(crate) fn trace_surfs(
        &self,
        start: Vec3,
        end: Vec3,
        limit: f32,
        mask: u32,
    ) -> Option<ModelHit> {
        let (lo, hi) = self.world;
        if !segment_meets_box(start, end, lo, hi, limit) {
            return None;
        }
        let mut tr = vcod_common::clipmap::ClipTrace::clear();
        tr.fraction = limit;
        let (a, b) = (self.local(start), self.local(end));
        let mut found = None;
        for (k, p) in self.parts.iter().enumerate() {
            let inv = p.rot.inverse();
            let (pa, pb) = (inv * (a - p.at), inv * (b - p.at));
            for s in p.surfs.iter() {
                let bone = s.bone.max(0) as usize;
                if bone < 128 && p.hidden[bone / 32] & (0x8000_0000 >> (bone % 32)) != 0 {
                    continue;
                }
                if vcod_cod4::collision::trace_line(std::slice::from_ref(s), pa, pb, mask, &mut tr)
                {
                    found = Some((k, bone, p.rot * tr.normal));
                }
            }
        }
        let (k, bone, n) = found?;
        let p = &self.parts[k];
        Some(ModelHit {
            fraction: tr.fraction,
            // Summed on the stack, one store a component (0x817e01b..0x817e075).
            normal: vcod_common::x87::out_of_frame_x87(n, &self.axis),
            surface_flags: tr.surface_flags,
            model: p.model.clone(),
            tag: p.tag.clone(),
            part: p.bones.get(bone).map_or("", String::as_str).into(),
        })
    }
}

/// What a round or a swing under one mask can meet besides the world, the
/// playing bodies, the brush entities and the helicopters; the grenades with
/// their throwers and contents. It holds until script runs.
pub(super) struct Targets {
    pub boxes: Vec<DamageBox>,
    pub bare: Vec<BarePoint>,
    pub grenades: Vec<(DamageBox, Option<u32>, u32)>,
    pub corpses: Vec<ShotCorpse>,
}

impl Targets {
    pub fn of(level: &mut Cod4Level, mask: u32) -> Self {
        let (boxes, bare) = (level.rt)
            .with_host(|h, cx| (entity_boxes(h, cx, mask), bare_script_models(h, cx, mask)));
        Targets {
            boxes,
            bare,
            grenades: grenade_boxes(&mut level.rt.host, mask),
            corpses: level.shot_corpses(),
        }
    }
}

impl Cod4Level {
    /// What a round meets besides the world and the bodies
    /// ([`Self::shot_boxes`]), for the bots' sight
    /// (`bots::cod4`'s `enemy`).
    pub(crate) fn shot_blockers(&mut self) -> Vec<DamageBox> {
        self.shot_boxes()
    }

    /// [`shot_boxes`] on this level.
    pub(super) fn shot_boxes(&mut self) -> Vec<DamageBox> {
        self.rt.with_host(shot_boxes)
    }
}

/// What a round meets past the world and the bodies: [`entity_boxes`]
/// under the shot's mask.
fn shot_boxes(host: &mut GameHost, cx: &mut Cx) -> Vec<DamageBox> {
    entity_boxes(host, cx, super::combat::MASK_SHOT)
}

/// The entities open to damage but the helicopters, which `heli_trace`
/// meets posed, and [`script_model_boxes`] under `mask`, by their models'
/// collision, in entity order.
pub(crate) fn entity_boxes(host: &mut GameHost, cx: &mut Cx, mask: u32) -> Vec<DamageBox> {
    let mut ids: std::collections::BTreeSet<EntId> =
        host.script_takedamage.iter().copied().collect();
    for h in &host.cod4().helis {
        ids.remove(&h.id);
    }
    ids.extend(script_models(host, mask));
    boxes_of(host, cx, ids.into_iter().collect())
}

/// Every linked script model whose contents (0x2080, `SP_script_model`
/// 0x809b964; `notSolid` 0) meet `mask`, open to damage or not, as a
/// locational trace meets it: `SV_PointTraceToEntity` traces a DObj entity
/// flagged 4 (0x809b95d) by its models' collision (0x817de77..0x817dea9),
/// in entity order.
pub(crate) fn script_model_boxes(host: &mut GameHost, cx: &mut Cx, mask: u32) -> Vec<DamageBox> {
    let ids = script_models(host, mask);
    boxes_of(host, cx, ids)
}

/// A model-less script model a trace meets: no DObj, so both clips take
/// the temp box arm (0x817dd6a, 0x817d744), a box of its `mins` and `maxs`,
/// both 0, at its origin (cod4-collision.md 3.4.1.6).
pub(crate) struct BarePoint {
    pub id: EntId,
    pub origin: Vec3,
    pub contents: u32,
}

impl BarePoint {
    /// `SV_PointTraceToEntity`'s box arm (0x817dd6a) on the point:
    /// `CM_TransformedBoxTrace` at its origin into `CM_Trace`'s temp box
    /// capsule of no size, met only on a line through it
    /// (cod4-collision.md 3.4.1.6). The contact, if nearer than `limit`.
    pub fn trace(
        &self,
        start: Vec3,
        end: Vec3,
        limit: f32,
    ) -> Option<vcod_common::collision::Trace> {
        let body = vcod_common::movetrace::Body {
            entity: self.id.0,
            origin: self.origin,
            mins: Vec3::ZERO,
            maxs: Vec3::ZERO,
            contents: self.contents,
        };
        let mut c = vcod_common::collision::Trace::clear(end);
        c.fraction = limit;
        vcod_common::movetrace::clip_body_kept(&mut c, start, end, Vec3::ZERO, Vec3::ZERO, &body);
        (c.fraction < limit).then_some(c)
    }
}

/// Every linked script model with no model or attachment whose contents
/// meet `mask`, in entity order.
pub(crate) fn bare_script_models(host: &mut GameHost, cx: &mut Cx, mask: u32) -> Vec<BarePoint> {
    let (model, origin) = (cx.intern_folded("model"), cx.intern_folded("origin"));
    let mut out = Vec::new();
    for id in script_models(host, mask) {
        let Some(e) = host.ents.get(id) else {
            continue;
        };
        if e.client.is_some() || !e.attachments.is_empty() {
            continue;
        }
        let contents = e.link.as_ref().map_or(0, |l| l.contents as u32);
        let bare = match host.get_field(cx, id, model) {
            Value::String(s) => cx.resolve(s).is_empty(),
            _ => true,
        };
        if let (true, Value::Vector(o)) = (bare, host.get_field(cx, id, origin)) {
            out.push(BarePoint {
                id,
                origin: Vec3::from(o),
                contents,
            });
        }
    }
    out
}

/// Every grenade whose contents meet `mask` and whose projectile model has
/// collision, as a locational trace meets it, with its `r.ownerNum` (the
/// thrower) and contents: `G_InitGrenadeEntity` gives it contents 0x2100, 0x202100 for
/// an `offhandClass` 1 weapon (0x809429e, 0x8094445), and `svFlags` 4
/// (0x8094374), so the trace takes the DObj arm (cod4-collision.md
/// 3.4.1.3). A rocket's contents are 0, and a burst's carrier is left out.
pub(crate) fn grenade_boxes(host: &mut GameHost, mask: u32) -> Vec<(DamageBox, Option<u32>, u32)> {
    let c4 = host.cod4();
    let mut found = Vec::new();
    for m in c4
        .missiles
        .iter()
        .filter(|m| !m.rocket && m.free_at.is_none())
    {
        let contents = if m.pickup { 0x20_2100 } else { 0x2100 };
        let def = c4.table.defs.get(m.weapon as usize);
        let Some(model) = def.and_then(|d| d.projectile_model.clone()) else {
            continue;
        };
        if contents & mask == 0 || host.ents.get(m.id).is_none() {
            continue;
        }
        let Some(surfs) = c4.model_coll.get(&model).filter(|s| !s.is_empty()) else {
            continue;
        };
        let part = ModelPart {
            surfs: surfs.clone(),
            bones: c4.model_bones.get(&model).cloned().unwrap_or_default(),
            hidden: [0; 4],
            model: "".into(),
            tag: "".into(),
            at: Vec3::ZERO,
            rot: Quat::IDENTITY,
        };
        let owner = m.owner.map(|s| s as u32);
        found.push((m.id, m.origin, m.angles, model, part, owner, contents));
    }
    let mut out = Vec::new();
    for (id, origin, angles, model, part, owner, contents) in found {
        let parts = vec![part];
        let bounds = *host
            .cod4_mut()
            .box_bounds
            .entry((model, Vec::new()))
            .or_insert_with(|| parts_bounds(&parts));
        let Some(bounds) = bounds else {
            continue;
        };
        let b = DamageBox::new(id, origin, angles, bounds, parts);
        out.push((b, owner, contents));
    }
    out
}

fn script_models(host: &GameHost, mask: u32) -> Vec<EntId> {
    use crate::game::entity::LinkKind;
    host.ents
        .iter_inuse()
        .filter_map(|(id, e)| {
            let l = e.link.as_ref()?;
            (l.kind == LinkKind::ScriptModel && l.contents as u32 & mask != 0 && !e.unlinked)
                .then_some(id)
        })
        .collect()
}

fn boxes_of(host: &mut GameHost, cx: &mut Cx, ids: Vec<EntId>) -> Vec<DamageBox> {
    let mut out = Vec::new();
    for id in ids {
        let Some(e) = host.ents.get(id) else {
            continue;
        };
        if e.client.is_some() {
            continue;
        }
        let attachments = e.attachments.clone();
        let (model, origin, angles, attached) = {
            let mut f = |n: &str| {
                let a = cx.intern_folded(n);
                host.get_field(cx, id, a)
            };
            let (model, origin, angles) = (f("model"), f("origin"), f("angles"));
            let model = match model {
                Value::String(s) => cx.resolve(s).to_ascii_lowercase(),
                _ => String::new(),
            };
            let v = |v: Value| match v {
                Value::Vector(v) => Vec3::from(v),
                _ => Vec3::ZERO,
            };
            let attached: Vec<(Rc<str>, Rc<str>)> = attachments
                .iter()
                .map(|&(m, t)| (cx.resolve(m).into(), cx.resolve(t).into()))
                .collect();
            (model, v(origin), v(angles), attached)
        };
        let c4 = host.cod4();
        let bones = |m: &str| c4.model_bones.get(m).cloned().unwrap_or_default();
        let mut parts = Vec::new();
        if let Some(surfs) = c4.model_coll.get(&model).filter(|s| !s.is_empty()) {
            parts.push(ModelPart {
                surfs: surfs.clone(),
                bones: bones(&model),
                hidden: c4
                    .part_bits
                    .get(&id.0)
                    .filter(|p| p.0 == id)
                    .map_or([0; 4], |p| p.1),
                model: "".into(),
                tag: "".into(),
                at: Vec3::ZERO,
                rot: Quat::IDENTITY,
            });
        }
        for (m, t) in attached {
            let key = m.to_ascii_lowercase();
            let Some(surfs) = c4.model_coll.get(&key).filter(|s| !s.is_empty()) else {
                continue;
            };
            // The attachment's root sits on the base model's tag at its
            // bind pose (`cod4_model_tag`'s placement); no tag, the root.
            let pose = if t.is_empty() {
                Some((Vec3::ZERO, Quat::IDENTITY))
            } else {
                c4.model_tags.get(&model).and_then(|tags| {
                    tags.iter()
                        .find(|(n, _, _)| n.eq_ignore_ascii_case(&t))
                        .map(|&(_, p, r)| (p, r))
                })
            };
            let Some((at, rot)) = pose else { continue };
            parts.push(ModelPart {
                surfs: surfs.clone(),
                bones: bones(&key),
                hidden: [0; 4],
                model: m,
                tag: t,
                at,
                rot,
            });
        }
        let key = (
            model,
            parts
                .iter()
                .map(|p| (p.model.clone(), p.tag.clone()))
                .collect(),
        );
        let bounds = *host
            .cod4_mut()
            .box_bounds
            .entry(key)
            .or_insert_with(|| parts_bounds(&parts));
        let Some(bounds) = bounds else {
            continue;
        };
        out.push(DamageBox::new(id, origin, angles, bounds, parts));
    }
    out
}

impl Cod4Level {
    /// Test-facing: the script models a round meets ([`Self::shot_boxes`]),
    /// `(number, origin, open to damage)`.
    #[cfg(any(test, feature = "testing"))]
    pub fn shot_models_for_test(&mut self) -> Vec<(u32, Vec3, bool)> {
        self.shot_boxes()
            .iter()
            .map(|b| (b.id.0, b.origin, self.takedamage_entity(b.id.0).is_some()))
            .collect()
    }

    /// Test-facing: where `start` to `end` first meets the clip map, a
    /// static model or a script model under the shot mask, and the script
    /// model's number when it is one.
    #[cfg(any(test, feature = "testing"))]
    pub fn shot_model_trace_for_test(&mut self, start: Vec3, end: Vec3) -> (Vec3, Option<u32>) {
        let mask = super::combat::MASK_SHOT;
        let mut fraction = self.clip.as_ref().map_or(1.0, |c| {
            let mut t = c.trace(start, end, Vec3::ZERO, Vec3::ZERO, mask);
            c.trace_static_models(start, end, mask, &mut t);
            t.fraction
        });
        let mut number = None;
        for b in self.shot_boxes() {
            if let Some(m) = b.trace_surfs(start, end, fraction, mask)
                && m.fraction < fraction
            {
                (fraction, number) = (m.fraction, Some(b.id.0));
            }
        }
        (vcod_common::x87::lerp_stored(start, end, fraction), number)
    }

    /// The script entity numbered `num` when it is open to damage.
    pub(super) fn takedamage_entity(&self, num: u32) -> Option<EntId> {
        self.rt
            .host
            .script_takedamage
            .iter()
            .copied()
            .find(|id| id.0 == num)
    }

    /// [`entity_damage`] with `attacker`'s client as the attacker, its
    /// notifies raised with the frame's.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn damage_entity(
        &mut self,
        id: EntId,
        attacker: Option<usize>,
        damage: i32,
        dflags: i32,
        mod_: &'static str,
        dir: Vec3,
        point: Vec3,
        names: [&str; 3],
    ) {
        let who = attacker
            .and_then(|a| self.rt.client_entity(a))
            .map_or(Value::Undefined, Value::Entity);
        let out = self.rt.with_host(|h, cx| {
            entity_damage(h, cx, id, who, damage, dflags, mod_, dir, point, names)
        });
        for (event, args) in out {
            self.rt.host.engine_notifies.push((id, event, args));
        }
    }
}

/// `G_Damage`'s entity arm (`cod4_lnxded` 0x80b18be..0x80b1a66): at least 1
/// off `health` (ent+0x1a0), then `damage` with (damage, attacker,
/// direction, point, means of death, model, tag, part, damage flags),
/// `names` the last three; once health is gone it is held at -999 at worst
/// and `death` follows with the attacker. The notifies, in order.
#[expect(clippy::too_many_arguments)]
pub(crate) fn entity_damage(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    who: Value,
    damage: i32,
    dflags: i32,
    mod_: &str,
    dir: Vec3,
    point: Vec3,
    names: [&str; 3],
) -> Vec<(&'static str, Vec<Value>)> {
    let damage = damage.max(1);
    let a = cx.intern_folded("health");
    let health = match host.get_field(cx, id, a) {
        Value::Int(n) => n,
        Value::Float(f) => f as i32,
        _ => 0,
    };
    let left = health - damage;
    let _ = host.set_field(cx, id, a, Value::Int(left.max(-999)));
    let [model, tag, part] = names.map(|n| Value::String(cx.intern_exact(n)));
    let mut out = vec![(
        "damage",
        vec![
            Value::Int(damage),
            who,
            Value::Vector(dir.to_array()),
            Value::Vector(point.to_array()),
            Value::String(cx.intern_exact(mod_)),
            model,
            tag,
            part,
            Value::Int(dflags),
        ],
    )];
    if left <= 0 {
        out.push(("death", vec![who]));
    }
    out
}

/// The box `CanDamage` aims at on an entity open to damage that is not a
/// client (0x80b2659): a script model with a model its collision's bounds
/// at its origin, unturned (`DObjPhysicsGetBounds`, 0x80b2e58); anything
/// else `r.absmin` and `r.absmax`, `SV_LinkEntity`'s `origin + mins - 1`
/// and `origin + maxs + 1` (0x817e60e..0x817e6ca): a grenade's `mins` and
/// `maxs` are 1.5 each way, 1 for an `offhandClass` 1 weapon
/// (0x80942b1..0x8094443), a script model's without a model 0
/// (cod4-collision.md 3.4.1.5).
pub(crate) fn blast_box(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Option<BlastBox> {
    let grenade = host
        .cod4()
        .missiles
        .iter()
        .find(|m| m.id == id && !m.rocket && m.free_at.is_none())
        .map(|m| (m.origin, if m.pickup { 1.0 } else { 1.5 }));
    if let Some((origin, half)) = grenade {
        return Some(BlastBox::linked(
            origin,
            Vec3::splat(-half),
            Vec3::splat(half),
        ));
    }
    if let Some(b) = boxes_of(host, cx, vec![id]).into_iter().next() {
        return Some(BlastBox {
            origin: b.origin,
            lo: b.origin + b.mins,
            hi: b.origin + b.maxs,
        });
    }
    linked_box(host, cx, id)
}

/// An entity a blast reaches past the clients: its `r.currentOrigin`
/// (what the radius is measured to) and the box `CanDamage` aims at, in
/// the world.
pub(crate) struct BlastBox {
    pub origin: Vec3,
    pub lo: Vec3,
    pub hi: Vec3,
}

impl BlastBox {
    /// A non-brush entity's `r.absmin` and `r.absmax` off its `mins` and
    /// `maxs`: each sum stored, then 1 off or on and stored
    /// (0x817e626..0x817e6ca).
    pub(crate) fn linked(origin: Vec3, mins: Vec3, maxs: Vec3) -> Self {
        BlastBox {
            origin,
            lo: (origin + mins) - Vec3::ONE,
            hi: (origin + maxs) + Vec3::ONE,
        }
    }
}

/// [`BlastBox::linked`] of a linked script model, the box a model-less one
/// is met by.
fn linked_box(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Option<BlastBox> {
    use crate::game::entity::LinkKind;
    let e = host.ents.get(id)?;
    let link = e
        .link
        .as_ref()
        .filter(|l| l.kind == LinkKind::ScriptModel)?;
    if e.unlinked || e.client.is_some() {
        return None;
    }
    let (mins, maxs) = (Vec3::from(link.mins), Vec3::from(link.maxs));
    let at = cx.intern_folded("origin");
    let Value::Vector(origin) = host.get_field(cx, id, at) else {
        return None;
    };
    Some(BlastBox::linked(Vec3::from(origin), mins, maxs))
}

/// The bounds of a model and its attachments, by the base model's name and
/// each attachment's model and tag.
pub(crate) type BoxBounds =
    std::collections::HashMap<(String, Vec<(Rc<str>, Rc<str>)>), Option<PartsBounds>>;

/// The bounds of an entity's models in its space.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PartsBounds {
    /// What a blast reads: the base model's surfaces, else the attachments'.
    blast: (Vec3, Vec3),
    /// Every model's surfaces.
    all: (Vec3, Vec3),
}

/// `parts`' bounds, each part placed. `None` for no surface.
fn parts_bounds(parts: &[ModelPart]) -> Option<PartsBounds> {
    let over = |parts: &mut dyn Iterator<Item = &ModelPart>| {
        let mut out: Option<(Vec3, Vec3)> = None;
        for p in parts {
            for s in p.surfs.iter() {
                let (lo, hi) = (Vec3::from(s.mins), Vec3::from(s.maxs));
                for k in 0..8 {
                    let c = Vec3::new(
                        if k & 1 == 0 { lo.x } else { hi.x },
                        if k & 2 == 0 { lo.y } else { hi.y },
                        if k & 4 == 0 { lo.z } else { hi.z },
                    );
                    let c = p.at + p.rot * c;
                    let (lo, hi) = out.unwrap_or((c, c));
                    out = Some((lo.min(c), hi.max(c)));
                }
            }
        }
        out
    };
    let all = over(&mut parts.iter())?;
    let base = over(&mut parts.iter().filter(|p| p.model.is_empty()));
    Some(PartsBounds {
        blast: base.unwrap_or(all),
        all,
    })
}

#[cfg(test)]
impl Cod4Level {
    /// A `script_model` spawned at `at` as a script does it.
    pub(crate) fn script_model_for_test(&mut self, at: Vec3, angles: Vec3, model: &str) -> EntId {
        use crate::game::builtins::entity::{set_model, spawn};
        self.rt.with_host(|h, cx| {
            let class = Value::String(cx.intern_exact("script_model"));
            let args = [class, Value::Vector(at.to_array())];
            let Ok(Value::Entity(id)) = spawn(h, cx, None, &args) else {
                panic!("no script model");
            };
            let field = cx.intern_folded("angles");
            h.set_field(cx, id, field, Value::Vector(angles.to_array()))
                .unwrap();
            let model = Value::String(cx.intern_exact(model));
            set_model(h, cx, Some(vcod_gsc::Target::Entity(id)), &[model]).unwrap();
            id
        })
    }

    pub(crate) fn open_to_damage_for_test(&mut self, id: EntId, health: i32) {
        self.rt.with_host(|h, cx| {
            h.script_takedamage.insert(id);
            let field = cx.intern_folded("health");
            h.set_field(cx, id, field, Value::Int(health)).unwrap();
        });
    }
}

/// mp_crash under the bullet pass probe, its two script models at z 1500
/// on y 126, and a model-less script model spawned at `at`, open to
/// damage; for the rounds' and the melee's tests. `None` without
/// `COD4_DIR`.
#[cfg(test)]
pub(crate) fn bare_point_level_for_test(at: Vec3) -> Option<(Cod4Level, EntId)> {
    static PROBE: vcod_common::manifest::ManifestPath =
        vcod_common::manifest_const!("/../cod4/tests/fixtures/gsc/bullet_trace_pass");
    let mut level = super::level::probe_level(std::path::Path::new(&*PROBE))?;
    let id = level.rt.with_host(|h, cx| {
        let name = Value::String(cx.intern_exact("script_model"));
        let args = [name, Value::Vector(at.to_array())];
        let Ok(Value::Entity(id)) = crate::game::builtins::entity::spawn(h, cx, None, &args) else {
            panic!("no script model");
        };
        h.script_takedamage.insert(id);
        id
    });
    Some((level, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line that starts inside a model's bounds meets the surfaces before
    /// it, as a round from a truck's bed does, and none behind it.
    #[test]
    fn a_line_from_inside_the_bounds_meets_the_surface_ahead() {
        // One wall across +X at 90, facing back at the start.
        let wall = XModelCollSurf {
            tris: vec![[
                -1.0, 0.0, 0.0, -90.0, 0.0, 0.005, 0.0, -0.5, 0.0, 0.0, 0.005, -0.5,
            ]],
            mins: [90.0, -100.0, -100.0],
            maxs: [90.0, 100.0, 100.0],
            bone: 0,
            contents: 1,
            surface_flags: 0,
        };
        let back = XModelCollSurf {
            tris: Vec::new(),
            mins: [-90.0, -100.0, -100.0],
            maxs: [-90.0, 100.0, 100.0],
            ..wall.clone()
        };
        let parts = vec![ModelPart {
            surfs: Rc::new(vec![wall, back]),
            bones: Default::default(),
            hidden: [0; 4],
            model: "".into(),
            tag: "".into(),
            at: Vec3::ZERO,
            rot: Quat::IDENTITY,
        }];
        let at = Vec3::new(1000.0, 0.0, 0.0);
        let turned = Vec3::new(0.0, 90.0, 0.0);
        let bounds = parts_bounds(&parts).unwrap();
        let b = DamageBox::new(EntId(1, 0), at, turned, bounds, parts);
        let ahead = |to: Vec3| b.trace_surfs(at, at + to, 1.0, 1).map(|h| h.fraction);
        let met = ahead(Vec3::Y * 180.0).unwrap();
        assert!((met - (90.0 - 0.125) / 180.0).abs() < 1e-5, "{met}");
        assert_eq!(ahead(Vec3::Y * 80.0), None);
        assert_eq!(ahead(Vec3::Y * -180.0), None);
    }
}
