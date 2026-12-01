//! Rounds and blasts on the entities a script opened to damage
//! (`setCanDamage`, `GameHost::script_takedamage`): the stock maps'
//! destructible cars and barrels (`_destructible.gsc`), which break on the
//! `damage` notify `G_Damage`'s entity arm sends (cod4-combat.md 13).

use std::rc::Rc;

use glam::{Quat, Vec3};
use vcod_cod4::assets::model::XModelCollSurf;
use vcod_cod4::pmove::weapon::WeaponDef;
use vcod_common::x87::F80;
use vcod_gsc::{Cx, EntId, Host, Value};

use super::level::Cod4Level;
use super::missile;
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
    pub model: String,
    pub tag: String,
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
    pub model: String,
    pub tag: String,
    pub part: String,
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
    pub parts: Vec<ModelPart>,
}

impl DamageBox {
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
            part: p.bones.get(bone).cloned().unwrap_or_default(),
        })
    }

    /// Where `start` to `end` first meets the box, as a fraction, and the
    /// struck side's normal in the world. `None` past `limit` or a miss.
    pub(crate) fn trace(&self, start: Vec3, end: Vec3, limit: f32) -> Option<(f32, Vec3)> {
        let (a, b) = (self.local(start), self.local(end));
        let d = b - a;
        let (mut t0, mut t1, mut axis) = (0.0f32, limit, None);
        for i in 0..3 {
            if d[i].abs() < 1e-6 {
                if a[i] < self.mins[i] || a[i] > self.maxs[i] {
                    return None;
                }
                continue;
            }
            let (mut n, mut f) = ((self.mins[i] - a[i]) / d[i], (self.maxs[i] - a[i]) / d[i]);
            let mut sign = -1.0;
            if n > f {
                std::mem::swap(&mut n, &mut f);
                sign = 1.0;
            }
            if n > t0 {
                t0 = n;
                axis = Some((i, sign));
            }
            t1 = t1.min(f);
            if t0 > t1 {
                return None;
            }
        }
        let (i, sign) = axis?;
        Some((t0, self.axis[i] * sign))
    }
}

impl Cod4Level {
    /// What a round meets besides the world and the bodies
    /// ([`Self::shot_boxes`]), for the bots' sight
    /// (`bots::cod4`'s `enemy`).
    pub(crate) fn shot_blockers(&mut self) -> Vec<DamageBox> {
        self.shot_boxes()
    }

    /// Every entity open to damage that is not a client, with a model
    /// whose collision LOD has surfaces, in entity order: the script
    /// models a blast meets by their model's bounds.
    pub(super) fn damage_boxes(&mut self) -> Vec<DamageBox> {
        let ids: Vec<EntId> = self.rt.host.script_takedamage.iter().copied().collect();
        self.rt.with_host(|h, cx| boxes_of(h, cx, ids))
    }

    /// [`shot_boxes`] on this level.
    pub(super) fn shot_boxes(&mut self) -> Vec<DamageBox> {
        self.rt.with_host(shot_boxes)
    }
}

/// What a round meets past the world and the bodies: the entities open to
/// damage and [`script_model_boxes`] under the shot's mask, in entity order.
fn shot_boxes(host: &mut GameHost, cx: &mut Cx) -> Vec<DamageBox> {
    let mut ids: std::collections::BTreeSet<EntId> =
        host.script_takedamage.iter().copied().collect();
    ids.extend(script_models(host, super::combat::MASK_SHOT));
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
            model: String::new(),
            tag: String::new(),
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
        let Some((mins, maxs)) = bounds else {
            continue;
        };
        let b = DamageBox {
            id,
            origin,
            axis: vcod_common::x87::angles_to_axis(angles),
            mins,
            maxs,
            parts,
        };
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
            let attached: Vec<(String, String)> = attachments
                .iter()
                .map(|&(m, t)| (cx.resolve(m).to_string(), cx.resolve(t).to_string()))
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
                model: String::new(),
                tag: String::new(),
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
        let Some((mins, maxs)) = bounds else {
            continue;
        };
        out.push(DamageBox {
            id,
            origin,
            axis: vcod_common::x87::angles_to_axis(angles),
            mins,
            maxs,
            parts,
        });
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

    /// `G_Damage`'s entity arm (`cod4_lnxded` 0x80b18be..0x80b1a66): at
    /// least 1 off `health` (ent+0x1a0), then `damage` notified with
    /// (damage, attacker, direction, point, means of death, model, tag,
    /// part, damage flags), `names` the last three; once health is gone it
    /// is held at -999 at worst and `death` notified with the attacker.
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
        let damage = damage.max(1);
        let dead = self.rt.with_host(|h, cx| {
            let a = cx.intern_folded("health");
            let health = match h.get_field(cx, id, a) {
                Value::Int(n) => n,
                Value::Float(f) => f as i32,
                _ => 0,
            };
            let left = health - damage;
            let dead = left <= 0;
            let _ = h.set_field(cx, id, a, Value::Int(left.max(-999)));
            dead
        });
        let args = self.rt.with_host(|_, cx| {
            let [model, tag, part] = names.map(|n| Value::String(cx.intern_exact(n)));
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
            ]
        });
        self.rt.host.engine_notifies.push((id, "damage", args));
        if dead {
            self.rt.host.engine_notifies.push((id, "death", vec![who]));
        }
    }

    /// `G_RadiusDamage` (0x80b2f8c) over the entities open to damage but
    /// `ignore` and the inflictor (the bursting grenade, which
    /// `G_ExplodeMissile` passes as both, 0x8093cb3): one whose origin
    /// lies inside the radius takes the inner damage falling to the outer
    /// at the edge, whole when one of `CanDamage`'s five lines from the
    /// blast to its box's middle and four corners across it gets through
    /// ([`Self::entity_can_damage`]), radius flags (5), toward its origin
    /// 24 up, the blast's centre as the point. Entity order here, where
    /// retail walks its area list.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn radius_damage_entities(
        &mut self,
        origin: Vec3,
        inflictor: Option<EntId>,
        ignore: Option<u32>,
        attacker: usize,
        d: &WeaponDef,
        cone: f32,
        cone_dir: Vec3,
        mod_: &'static str,
    ) {
        let radius = (d.explosion_radius as f32).max(1.0);
        for b in self.blast_boxes(inflictor) {
            if Some(b.id.0) == ignore {
                continue;
            }
            let dist = b.origin.distance(origin);
            if dist >= radius {
                continue;
            }
            let pass = [Some(b.id.0), inflictor.map(|i| i.0)];
            let scale = self.entity_can_damage(&b, origin, cone, cone_dir, pass);
            if scale <= 0.0 {
                continue;
            }
            let mut dir = b.origin - origin;
            dir.z += 24.0;
            let damage = ((d.explosion_inner_damage - d.explosion_outer_damage) as f32
                * (1.0 - dist / radius)
                + d.explosion_outer_damage as f32)
                * scale;
            self.damage_entity(
                b.id,
                Some(attacker),
                damage as i32,
                5,
                mod_,
                dir,
                origin,
                ["", "", ""],
            );
        }
    }

    /// Every entity open to damage but the clients and `inflictor`, in
    /// entity order, with the box `CanDamage` reads (0x80b2659): a script
    /// model with a model its collision's bounds at its origin, unturned
    /// (`DObjPhysicsGetBounds`, 0x80b2e58); anything else `r.absmin` and
    /// `r.absmax`, `SV_LinkEntity`'s `origin + mins - 1` and
    /// `origin + maxs + 1` (0x817e60e..0x817e6ca): a grenade's `mins` and `maxs` are 1.5
    /// each way, 1 for an `offhandClass` 1 weapon (0x80942b1..0x8094443), a
    /// script model's without a model 0 (cod4-collision.md 3.4.1.5).
    fn blast_boxes(&mut self, inflictor: Option<EntId>) -> Vec<BlastBox> {
        let models = self.damage_boxes();
        let ids: Vec<EntId> = self.rt.host.script_takedamage.iter().copied().collect();
        let mut out = Vec::new();
        for id in ids.into_iter().filter(|&id| Some(id) != inflictor) {
            let grenade = self
                .rt
                .host
                .cod4()
                .missiles
                .iter()
                .find(|m| m.id == id && !m.rocket && m.free_at.is_none())
                .map(|m| (m.origin, if m.pickup { 1.0 } else { 1.5 }));
            if let Some((origin, half)) = grenade {
                out.push(BlastBox::linked(
                    id,
                    origin,
                    Vec3::splat(-half),
                    Vec3::splat(half),
                ));
            } else if let Some(b) = models.iter().find(|b| b.id == id) {
                let (lo, hi) = (b.origin + b.mins, b.origin + b.maxs);
                out.push(BlastBox {
                    id,
                    origin: b.origin,
                    lo,
                    hi,
                });
            } else if let Some(b) = self.rt.with_host(|h, cx| linked_box(h, cx, id)) {
                out.push(b);
            }
        }
        out
    }

    /// `CanDamage` on an entity (cod4-combat.md 13): whole when a line
    /// from `center` under 0x802011 reaches the middle of its box or one
    /// of the four points that middle pushed across the line from the
    /// blast, sideways and up, by as far as the box reaches along each;
    /// else nothing. `pass` is `blast_share`'s.
    fn entity_can_damage(
        &mut self,
        b: &BlastBox,
        center: Vec3,
        cone: f32,
        cone_dir: Vec3,
        pass: [Option<u32>; 2],
    ) -> f32 {
        // The sum kept, halved and stored once (0x80b26ae..0x80b26d5).
        let mid = ((b.lo.as_dvec3() + b.hi.as_dvec3()) * 0.5).as_vec3();
        let toward = (center - mid).normalize_or_zero();
        let side = Vec3::new(-toward.y, toward.x, 0.0).normalize_or_zero();
        let up = toward.cross(side);
        let half = b.hi - mid;
        let reach = |axis: Vec3| axis * half.dot(axis.abs());
        let points = missile::aim_points(mid, reach(side), reach(up), missile::BOX_CORNERS);
        self.blast_share(
            center,
            points,
            cone,
            cone_dir,
            missile::MASK_RADIUS_LOS,
            missile::LineScore::FirstClear,
            pass,
        )
    }
}

/// An entity a blast reaches past the clients: its number,
/// `r.currentOrigin` (what the radius is measured to) and the box
/// `CanDamage` aims at, in the world.
struct BlastBox {
    id: EntId,
    origin: Vec3,
    lo: Vec3,
    hi: Vec3,
}

impl BlastBox {
    /// A non-brush entity's `r.absmin` and `r.absmax` off its `mins` and
    /// `maxs`: each sum stored, then 1 off or on and stored
    /// (0x817e626..0x817e6ca).
    fn linked(id: EntId, origin: Vec3, mins: Vec3, maxs: Vec3) -> Self {
        BlastBox {
            id,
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
    Some(BlastBox::linked(id, Vec3::from(origin), mins, maxs))
}

/// [`shot_boxes`]' bounds of a model and its attachments, by the base
/// model's name and each attachment's model and tag.
pub(crate) type BoxBounds =
    std::collections::HashMap<(String, Vec<(String, String)>), Option<(Vec3, Vec3)>>;

/// The bounds a blast reads: the base model's surfaces, else the
/// attachments' placed. `None` for no surface.
fn parts_bounds(parts: &[ModelPart]) -> Option<(Vec3, Vec3)> {
    let mut corners = Vec::new();
    let base_only = parts.first().is_some_and(|p| p.model.is_empty());
    for p in parts.iter().filter(|p| !base_only || p.model.is_empty()) {
        for s in p.surfs.iter() {
            let (lo, hi) = (Vec3::from(s.mins), Vec3::from(s.maxs));
            for k in 0..8 {
                let c = Vec3::new(
                    if k & 1 == 0 { lo.x } else { hi.x },
                    if k & 2 == 0 { lo.y } else { hi.y },
                    if k & 4 == 0 { lo.z } else { hi.z },
                );
                corners.push(p.at + p.rot * c);
            }
        }
    }
    let &first = corners.first()?;
    Some(
        corners
            .iter()
            .fold((first, first), |(lo, hi), &c| (lo.min(c), hi.max(c))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A car-sized box turned a quarter: a line across it meets the near
    /// side, one past it or stopping short meets nothing.
    #[test]
    fn a_turned_box_stops_the_lines_through_it() {
        let b = DamageBox {
            id: EntId(1, 0),
            origin: Vec3::new(100.0, 0.0, 0.0),
            axis: vcod_common::x87::angles_to_axis(Vec3::new(0.0, 90.0, 0.0)),
            mins: Vec3::new(-100.0, -40.0, 0.0),
            maxs: Vec3::new(100.0, 40.0, 60.0),
            parts: Vec::new(),
        };
        let (t, n) = b
            .trace(Vec3::new(0.0, 0.0, 30.0), Vec3::new(200.0, 0.0, 30.0), 1.0)
            .unwrap();
        assert!((t - 0.3).abs() < 1e-4, "{t}");
        assert!(n.abs_diff_eq(-Vec3::X, 1e-4), "{n}");
        assert!(
            b.trace(Vec3::new(0.0, 0.0, 80.0), Vec3::new(200.0, 0.0, 80.0), 1.0)
                .is_none()
        );
        assert!(
            b.trace(Vec3::new(0.0, 0.0, 30.0), Vec3::new(50.0, 0.0, 30.0), 1.0)
                .is_none()
        );
    }
}
