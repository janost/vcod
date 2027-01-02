//! `linkTo` on everything that is not a client: the link record, the re-anchor of each frame and
//! the release (cod11-movers.md 15, 16). A client's own link pins its playerstate and lives on the
//! sim (`crate::spectate::Link`).

use crate::game::host::GameHost;
use crate::game::slot::ClientSlot;
use crate::game::spawn::axis_to_angles;
use glam::{Quat, Vec3};
use std::collections::{BTreeMap, HashSet};
use vcod_common::x87::angles_to_axis;
use vcod_gsc::{Cx, EntId, Host, Value};

/// A placement: `AnglesToAxis`' forward, left and up, and an origin. Retail
/// keeps the same thing as a 4x3 matrix (`record+0x10`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub axis: [Vec3; 3],
    pub origin: Vec3,
}

impl Frame {
    pub fn from_pose(origin: [f32; 3], angles: [f32; 3]) -> Frame {
        Frame {
            axis: angles_to_axis(angles.into()),
            origin: origin.into(),
        }
    }

    fn from_quat(origin: Vec3, rot: Quat) -> Frame {
        Frame {
            axis: [rot * Vec3::X, rot * Vec3::Y, rot * Vec3::Z],
            origin,
        }
    }

    /// `MatrixMultiply43(self, parent)`: `self`, held in `parent`'s frame,
    /// placed in the world.
    pub fn within(&self, parent: &Frame) -> Frame {
        let to_world = |v: Vec3| parent.axis[0] * v.x + parent.axis[1] * v.y + parent.axis[2] * v.z;
        Frame {
            axis: self.axis.map(to_world),
            origin: parent.origin + to_world(self.origin),
        }
    }

    /// [`Frame::within`] as CoD1's `MatrixMultiply43` rounds it (1.1d
    /// 0x3b96c): each element's sum of products rounded once.
    pub fn within_stored(&self, parent: &Frame) -> Frame {
        let [p0, p1, p2] = parent.axis.map(|a| a.as_dvec3());
        let to_world = |v: Vec3| {
            let v = v.as_dvec3();
            (p0 * v.x + p1 * v.y) + p2 * v.z
        };
        Frame {
            axis: self.axis.map(|a| to_world(a).as_vec3()),
            origin: (to_world(self.origin) + parent.origin.as_dvec3()).as_vec3(),
        }
    }

    /// `self` in `parent`'s frame, the inverse of [`Frame::within`], with
    /// each product rounded: the other games' link. CoD1's takes
    /// [`Frame::relative_to_stored`] on all three builds.
    pub fn relative_to(&self, parent: &Frame) -> Frame {
        let local = |v: Vec3| {
            Vec3::new(
                v.dot(parent.axis[0]),
                v.dot(parent.axis[1]),
                v.dot(parent.axis[2]),
            )
        };
        Frame {
            axis: self.axis.map(local),
            origin: local(self.origin - parent.origin),
        }
    }

    /// [`Frame::relative_to`] as CoD1's `G_CalcTagAxis` rounds it (1.1d 0x663d4, UO 0x78982, 1.5b
    /// 0x6c27f; movers doc 16): the child's origin comes back a hair off zero, so a gun linked at
    /// its own origin rides an ulp off it.
    pub fn relative_to_stored(&self, parent: &Frame) -> Frame {
        let [a0, a1, a2] = parent.axis.map(|a| a.as_dvec3());
        let axis = [0, 1, 2].map(|k| Vec3::new(a0[k] as f32, a1[k] as f32, a2[k] as f32));
        let n = (-parent.origin).as_dvec3();
        let origin = Vec3::new(
            ((n.x * a0.x + n.y * a0.y) + n.z * a0.z) as f32,
            ((n.x * a1.x + n.y * a1.y) + n.z * a1.z) as f32,
            ((n.x * a2.x + n.y * a2.y) + n.z * a2.z) as f32,
        );
        self.within_stored(&Frame { axis, origin })
    }

    /// `AxisToAngles`, the way the link writes `r.currentAngles`.
    pub fn angles(&self) -> [f32; 3] {
        axis_to_angles(self.axis.map(|v| v.to_array()))
    }

    /// [`Frame::angles`] as 1.5b's and UO's `AxisToAngles` runs it (UO 0x3e350, 1.5b 0x37100;
    /// movers doc 16.5): each angle's radians, `fsincos` and component stored.
    pub fn angles_stored(&self) -> [f32; 3] {
        let st = |x: f64| x as f32;
        let [fwd, left, _] = self.axis;
        let [pitch, yaw, _] = crate::game::builtins::math::vectoangles(fwd.to_array());
        let sin_cos = |a: f32| {
            let r = f64::from(st(f64::from(-a) * std::f64::consts::PI / 180.0));
            (f64::from(st(r.sin())), f64::from(st(r.cos())))
        };
        let (s, c) = sin_cos(yaw);
        let (lx, ly, lz) = (f64::from(left.x), f64::from(left.y), f64::from(left.z));
        let x1 = f64::from(st(c * lx - s * ly));
        let y1 = st(s * lx + c * ly);
        let (s, c) = sin_cos(pitch);
        let x2 = f64::from(st(s * lz + c * x1));
        let z2 = f64::from(st(c * lz - s * x1));
        let y1d = f64::from(y1);
        let r = if y1 == 0.0 && x2 == 0.0 {
            if z2 > 0.0 { -90.0 } else { 90.0 }
        } else {
            let len = f64::from(st((x2 * x2 + y1d * y1d).sqrt()));
            st(z2.atan2(len) * -180.0 / std::f64::consts::PI)
        };
        let roll = if y1 < 0.0 {
            if r < 0.0 {
                st(f64::from(r) + 180.0)
            } else {
                st(f64::from(r) - 180.0)
            }
        } else {
            -r
        };
        [pitch, yaw, roll]
    }
}

/// One link record (`gentity_t+0x2e4`, 0x70 bytes): the parent, the bone the
/// tag named (`None` for the entity's own frame), and the child's placement
/// in that frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub parent: EntId,
    pub tag: Option<String>,
    pub rel: Frame,
    /// `rel` is still in the parent's own frame: a CoD2 player's body is posed by the level, which
    /// moves it into the tag's ([`Links::pose`]).
    pub unposed: bool,
}

/// A client's link: `G_RunClient` puts him at `offset` in the frame of the parent or of its tag,
/// and leaves his angles alone (`G_SetFixedLink` 2; object model doc 23.2).
#[derive(Clone, Debug, PartialEq)]
pub struct ClientLink {
    pub parent: EntId,
    pub tag: Option<String>,
    pub offset: [f32; 3],
}

/// Every linked entity that is not a client, by child, and the entities
/// `enableLinkTo` opened to `linkTo`.
#[derive(Default)]
pub struct Links {
    rows: BTreeMap<EntId, Link>,
    enabled: HashSet<EntId>,
}

impl Links {
    pub fn get(&self, child: EntId) -> Option<&Link> {
        self.rows.get(&child)
    }

    pub fn contains(&self, child: EntId) -> bool {
        self.rows.contains_key(&child)
    }

    pub fn insert(&mut self, child: EntId, link: Link) {
        self.rows.insert(child, link);
    }

    /// `G_EntUnlink`: the child keeps the pose it has. Whether there was a
    /// record to drop.
    pub fn unlink(&mut self, child: EntId) -> bool {
        self.rows.remove(&child).is_some()
    }

    /// `G_FreeEntity`: the record and the `enableLinkTo` bit both go with
    /// the slot.
    pub fn forget(&mut self, id: EntId) {
        self.rows.remove(&id);
        self.enabled.remove(&id);
    }

    /// Whether `enableLinkTo` set the receiver's link bit.
    pub fn is_enabled(&self, id: EntId) -> bool {
        self.enabled.contains(&id)
    }

    pub fn enable(&mut self, id: EntId) {
        self.enabled.insert(id);
    }

    /// Every link to a tag: the parent and the tag.
    pub fn tagged(&self) -> impl Iterator<Item = (EntId, &str)> {
        (self.rows.values()).filter_map(|l| Some((l.parent, l.tag.as_deref()?)))
    }

    /// `parent`'s `tag` stands at `at` in the parent's own frame: the links made on it since the
    /// last pose take their place on it.
    pub fn pose(&mut self, parent: EntId, tag: &str, at: (Vec3, Quat)) {
        let at = Frame::from_quat(at.0, at.1);
        for l in self.rows.values_mut() {
            if l.unposed && l.parent == parent && l.tag.as_deref() == Some(tag) {
                l.rel = l.rel.relative_to(&at);
                l.unposed = false;
            }
        }
    }

    /// The children linked to `parent` with a tag, and their tags.
    pub fn tagged_children(&self, parent: EntId) -> Vec<(EntId, String)> {
        self.rows
            .iter()
            .filter(|(_, l)| l.parent == parent)
            .filter_map(|(c, l)| l.tag.clone().map(|t| (*c, t)))
            .collect()
    }

    /// Whether linking `child` to `parent` would close a loop: the helper
    /// behind `G_EntLinkTo` (0x662e0) refuses `parent == child` and a parent
    /// whose chain of parents reaches the child (0x66335..0x66353).
    pub fn would_cycle(&self, child: EntId, parent: EntId) -> bool {
        let mut at = Some(parent);
        while let Some(p) = at {
            if p == child {
                return true;
            }
            at = self.rows.get(&p).map(|l| l.parent);
        }
        false
    }
}

/// The client slot behind `id`, when it is a client's entity.
fn client_slot(host: &GameHost, id: EntId) -> Option<usize> {
    ClientSlot::of_entity(&host.ents, id).map(ClientSlot::index)
}

fn vector(host: &mut GameHost, cx: &mut Cx, id: EntId, name: &str) -> [f32; 3] {
    host.vec_field(cx, id, name).to_array()
}

/// A bone of the client's posed body in the body's own frame: the model turns by its
/// `r.currentAngles` about the feet, and `tag_origin`'s local tag turns the body from there by the
/// legs' yaw off the view (combat doc 16.4).
pub fn client_bone(host: &mut GameHost, slot: usize, tag: &str) -> Option<(Vec3, Quat)> {
    let body = host.clients.get(slot).map(|c| &c.dobj)?.clone()?;
    let anims = host.anims.clone()?;
    let fs = host.fs.clone()?;
    let skel = host.hit_rigs.rig(&*fs, &body.pose.assembly)?;
    let bone = host.hit_rigs.bone(&*fs, &body.pose.assembly, &skel, tag)?;
    // The bone and its parents, each at the time and with the controls the
    // frame first posed it.
    let mut chain = vec![bone];
    while let Ok(p) = usize::try_from(skel.bones()[*chain.last()?].parent) {
        chain.push(p);
    }
    let pose = chain_pose(host, slot, &body, &anims, &*fs, &skel, &chain)?;
    let (mut local, mut rot) = (Vec3::ZERO, Quat::IDENTITY);
    for &b in chain.iter().rev() {
        let (lp, lr) = pose.local(b);
        (local, rot) = (local + rot * lp, rot * lr);
    }
    let frame = host.dobj_posed[slot].frame();
    Some((frame * local, frame * rot))
}

/// `chain`'s bones of the client's body, each at the time and with the
/// controls the frame first posed it ([`crate::game::combat::stamped_bones`]).
fn chain_pose(
    host: &mut GameHost,
    slot: usize,
    body: &crate::game::combat::HitBody,
    anims: &vcod_common::animtree::PlayerAnims,
    fs: &dyn vcod_common::asset_source::AssetSource,
    skel: &vcod_common::skeleton::Skeleton,
    chain: &[usize],
) -> Option<vcod_common::skeleton::PoseBuffer> {
    let now = host.dobj_time_ms;
    let posed = host.dobj_posed.get_mut(slot)?;
    Some(crate::game::combat::stamped_bones(
        skel,
        &body.pose,
        anims,
        &mut host.hit_rigs,
        fs,
        posed,
        chain,
        now,
    ))
}

/// [`client_bone`] in the model's own frame as the engine's skeleton build leaves it, 1.5b's and
/// UO's when `stored`, else 1.1d's: each bone of the chain from the build that first posed it.
/// `None` where the pose kept no engine records.
fn client_bone_built(
    host: &mut GameHost,
    slot: usize,
    tag: &str,
    stored: bool,
) -> Option<(Vec3, [Vec3; 3])> {
    let body = host.clients.get(slot).map(|c| &c.dobj)?.clone()?;
    let anims = host.anims.clone()?;
    let fs = host.fs.clone()?;
    let skel = host.hit_rigs.rig(&*fs, &body.pose.assembly)?;
    let bone = host.hit_rigs.bone(&*fs, &body.pose.assembly, &skel, tag)?;
    let mut chain = vec![bone];
    while let Ok(p) = usize::try_from(skel.bones()[*chain.last()?].parent) {
        chain.push(p);
    }
    let pose = chain_pose(host, slot, &body, &anims, &*fs, &skel, &chain)?;
    let b = match stored {
        true => pose.stored_worlds(&skel)?,
        false => pose.kept_worlds(&skel)?,
    }[bone];
    Some((b.origin, b.axes))
}

/// `G_DObjGetWorldTagMatrix` (1.1d 0x6746c, 1.5b 0x6c973, UO 0x791a0) on a CoD1 client: `tag`
/// placed at the entity's `origin` and `angles` fields. `None` off CoD1, for a non-client, or where
/// the pose kept no engine records.
pub fn world_tag_origin(host: &mut GameHost, cx: &mut Cx, id: EntId, tag: &str) -> Option<Vec3> {
    if !cod1(host) {
        return None;
    }
    let slot = client_slot(host, id)?;
    let stored = stored_arith(host);
    let (origin, axis) = client_bone_built(host, slot, tag, stored)?;
    let bone = Frame { axis, origin };
    let entity = field_frame(host, cx, id);
    Some(
        match stored {
            true => bone.within_stored(&entity),
            false => bone.within(&entity),
        }
        .origin,
    )
}

/// [`client_bone`] in the model's own frame, before the body's turn: what
/// a link holds in the parent entity's `angles` (`G_CalcTagParentAxis`
/// multiplies the tag's model-space matrix by the parent's axis).
fn client_bone_local(host: &mut GameHost, slot: usize, tag: &str) -> Option<(Vec3, Quat)> {
    host.clients.get(slot).map(|c| &c.dobj)?.as_ref()?;
    let frame = host.dobj_posed.get(slot)?.frame().inverse();
    let (o, r) = client_bone(host, slot, tag)?;
    Some((frame * o, frame * r))
}

/// Whether the client's body has `tag`, without posing it.
fn client_has_bone(host: &mut GameHost, slot: usize, tag: &str) -> bool {
    let Some(body) = host.clients.get(slot).map(|c| &c.dobj).cloned().flatten() else {
        return false;
    };
    let Some(fs) = host.fs.clone() else {
        return false;
    };
    let Some(skel) = host.hit_rigs.rig(&*fs, &body.pose.assembly) else {
        return false;
    };
    host.hit_rigs
        .bone(&*fs, &body.pose.assembly, &skel, tag)
        .is_some()
}

/// The models a non-client entity's DObj holds: its `model`, then each
/// `attach`ed one on its tag. `None` with no model.
fn entity_assembly(
    host: &GameHost,
    cx: &mut Cx,
    model: &str,
    id: EntId,
) -> Option<crate::game::hitrig::Assembly> {
    use crate::game::hitrig::{Assembly, model_name};
    if model.is_empty() {
        return None;
    }
    let attachments = host
        .ents
        .get(id)
        .map(|e| {
            e.attachments
                .iter()
                .map(|&(m, t)| {
                    let tag = cx.resolve(t);
                    let tag = (!tag.is_empty()).then(|| tag.to_string());
                    (model_name(cx.resolve(m)).to_string(), tag)
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Assembly {
        body: model_name(model).to_string(),
        attachments,
        ignore_collision: 0,
    })
}

/// A bone of a non-client entity's model, attachments included, at its
/// bind pose in model space. A script model plays no animation in MP, so
/// the bind pose is the pose.
fn model_bone(
    host: &mut GameHost,
    cx: &mut Cx,
    model: &str,
    id: EntId,
    tag: &str,
) -> Option<(Vec3, Quat)> {
    if matches!(host.ext, crate::game::host::HostExt::Cod4(_)) {
        return cod4_model_tag(host, cx, model, id, tag);
    }
    let fs = host.fs.clone()?;
    let assembly = entity_assembly(host, cx, model, id)?;
    let skel = host.hit_rigs.rig(&*fs, &assembly)?;
    let bone = host.hit_rigs.bone(&*fs, &assembly, &skel, tag)?;
    Some(vcod_common::skeleton::PoseBuffer::new(&skel).bone_world(&skel, bone))
}

/// [`model_bone`] as 1.5b's and UO's skeleton build leaves it: its origin and its matrix's axes in
/// model space. 1.1d's tags match it to the print too (movers doc 16.5).
fn model_bone_stored(
    host: &mut GameHost,
    cx: &mut Cx,
    model: &str,
    id: EntId,
    tag: &str,
) -> Option<(Vec3, [Vec3; 3])> {
    let fs = host.fs.clone()?;
    let assembly = entity_assembly(host, cx, model, id)?;
    let skel = host.hit_rigs.rig(&*fs, &assembly)?;
    let bone = host.hit_rigs.bone(&*fs, &assembly, &skel, tag)?;
    let b = vcod_common::skeleton::PoseBuffer::new(&skel).stored_worlds(&skel)?[bone];
    Some((b.origin, b.axes))
}

/// [`model_bone`] on CoD4 (cod4-gsc.md 9.4): the zones' bind-pose tags, the body's first, then each
/// `attach`ed model's placed at the body tag it hangs on. The pk3 rigs know no CoD4 model.
pub(crate) fn cod4_model_tag(
    host: &GameHost,
    cx: &mut Cx,
    model: &str,
    id: EntId,
    tag: &str,
) -> Option<(Vec3, Quat)> {
    use crate::game::hitrig::model_name;
    let tags = &host.as_cod4()?.model_tags;
    let find = |model: &str, name: &str| {
        let t = tags.get(&model_name(model).to_ascii_lowercase())?;
        t.iter()
            .find(|(n, _, _)| n.eq_ignore_ascii_case(name))
            .map(|&(_, p, r)| (p, r))
    };
    if let Some(t) = find(model, tag) {
        return Some(t);
    }
    let attachments = host.ents.get(id).map(|e| e.attachments.clone())?;
    attachments.iter().find_map(|&(m, t)| {
        let (bone_pos, bone_rot) = find(cx.resolve(m), tag)?;
        let graft = cx.resolve(t);
        let (gp, gr) = if graft.is_empty() {
            (Vec3::ZERO, Quat::IDENTITY)
        } else {
            find(model, graft)?
        };
        Some((gp + gr * bone_pos, gr * bone_rot))
    })
}

/// Why `linkTo` refused, as retail words it (strings at 0x76bc0..0x76ca0).
#[derive(Clone, Debug, PartialEq)]
pub enum LinkError {
    NoModel,
    NoTag { tag: String, model: String },
    Cycle,
}

impl LinkError {
    pub fn message(&self) -> String {
        match self {
            LinkError::NoModel => "failed to link entity since parent has no model".into(),
            LinkError::NoTag { tag, model } => format!(
                "failed to link entity since tag '{tag}' does not exist in parent model '{model}'"
            ),
            LinkError::Cycle => "failed to link entity due to link cycle".into(),
        }
    }
}

/// The frame `parent` (or its `tag`) has, given the entity's own `base`.
pub(crate) fn tag_frame(
    host: &mut GameHost,
    cx: &mut Cx,
    parent: EntId,
    base: Frame,
    tag: Option<&str>,
    pose: bool,
) -> Result<Frame, LinkError> {
    let Some(tag) = tag else {
        return Ok(base);
    };
    let client = client_slot(host, parent);
    if let Some(slot) = client.filter(|_| cod1(host)) {
        // The four-argument form only looks the bone up (0x6631b); posing it
        // would fix the frame's skeleton early.
        let stored = pose && stored_arith(host);
        let found = if stored && let Some((o, axis)) = client_bone_built(host, slot, tag, true) {
            // `G_CalcTagParentAxis`: the tag's matrix times the parent's
            // stored axis, each element rounded once.
            let angles = vector(host, cx, parent, "angles");
            let base = Frame {
                axis: angles_to_axis(angles.into()),
                origin: base.origin,
            };
            Some(Frame { axis, origin: o }.within_stored(&base))
        } else if pose && let Some((o, axis)) = client_bone_built(host, slot, tag, false) {
            // 1.1d's sampler lerps each clip's keys unnormalized into the
            // sum (cod11-movers.md 15.8.1), which a two-clip blend shows.
            Some(Frame { axis, origin: o }.within(&base))
        } else if pose {
            client_bone_local(host, slot, tag).map(|(o, r)| Frame::from_quat(o, r).within(&base))
        } else {
            client_has_bone(host, slot, tag).then_some(base)
        };
        return found.ok_or_else(|| LinkError::NoTag {
            tag: tag.to_string(),
            model: model_of(host, cx, parent),
        });
    }
    let model = model_of(host, cx, parent);
    if model.is_empty() {
        return Err(LinkError::NoModel);
    }
    let no_tag = || LinkError::NoTag {
        tag: tag.to_string(),
        model: model.clone(),
    };
    if !cod1(host) {
        if let Some(slot) = client.filter(|_| pose)
            && let Some(f) = body_tag(host, parent, slot, tag, &base)
        {
            return Ok(f);
        }
        let (o, r) = model_bone(host, cx, &model, parent, tag).ok_or_else(no_tag)?;
        return Ok(Frame::from_quat(o, r).within(&base));
    }
    // CoD1's DObj with no anim tree holds its bind records; 1.1d's tag
    // reads them too (cod11-movers.md 16.5).
    let (o, axis) = model_bone_stored(host, cx, &model, parent, tag).ok_or_else(no_tag)?;
    if !cod1_stored(host) {
        return Ok(Frame { axis, origin: o }.within(&base));
    }
    let angles = vector(host, cx, parent, "angles");
    let base = Frame {
        axis: angles_to_axis(angles.into()),
        origin: base.origin,
    };
    Ok(Frame { axis, origin: o }.within_stored(&base))
}

/// `tag` of a CoD2 or CoD4 player as the last frame posed his body: retail multiplies the DObj's
/// bone by the entity's axis (CoD2 `G_CalcTagParentAxis` 0x811dfca).
fn body_tag(
    host: &mut GameHost,
    parent: EntId,
    slot: usize,
    tag: &str,
    base: &Frame,
) -> Option<Frame> {
    if let Some(c2) = host.as_cod2() {
        let &(o, r) = c2.linked_tags.get(&(slot, tag.to_string()))?;
        return Some(Frame::from_quat(o, r).within(base));
    }
    let (origin, axis) = crate::game::builtins::cod4_script::posed_body_tag(host, parent.0, tag)?;
    Some(Frame { axis, origin })
}

/// Whether the server's build rounds as 1.5b's and UO's -O0 engines do
/// (`Arith::Stored`).
fn stored_arith(host: &GameHost) -> bool {
    vcod_common::patch::Arith::for_protocol(host.defs.proto) == vcod_common::patch::Arith::Stored
}

/// A CoD1 host, whose `G_CalcTagAxis` and `MatrixMultiply43` round each
/// element's sum once on all three builds (game.mp 0x3e1a4, 0x3b96c;
/// cod11-movers.md 16).
fn cod1(host: &GameHost) -> bool {
    matches!(host.ext, crate::game::host::HostExt::Cod1)
}

/// [`stored_arith`] on a CoD1 host: 1.5b's or UO's game module.
fn cod1_stored(host: &GameHost) -> bool {
    cod1(host) && stored_arith(host)
}

/// Whether `id`'s model carries `tag`, the `DObjGetBoneIndex` test
/// `playFxOnTag` makes (game.mp 0x5b338), without posing it.
pub fn tag_check(host: &mut GameHost, cx: &mut Cx, id: EntId, tag: &str) -> Result<(), LinkError> {
    tag_frame(
        host,
        cx,
        id,
        Frame::from_pose([0.0; 3], [0.0; 3]),
        Some(tag),
        false,
    )
    .map(|_| ())
}

pub(crate) fn model_of(host: &mut GameHost, cx: &mut Cx, id: EntId) -> String {
    let atom = cx.intern_folded("model");
    match host.get_field(cx, id, atom) {
        Value::String(s) => cx.resolve(s).to_string(),
        _ => String::new(),
    }
}

/// The entity's own frame off its fields: `r.currentOrigin` and
/// `r.currentAngles`. A client's angles read zero but on the frame of a
/// `setPlayerAngles`, which is what retail's link reads too.
fn field_frame(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Frame {
    Frame::from_pose(
        vector(host, cx, id, "origin"),
        vector(host, cx, id, "angles"),
    )
}

/// `self linkTo(parent [, tag [, originOffset, anglesOffset]])` (`G_EntLinkTo` 0x68034,
/// `G_EntLinkToWithOffset` 0x68074). Without `offset` the child keeps the pose it has. A failed
/// link leaves the child unlinked: the `G_EntUnlink` comes first.
pub fn link(
    host: &mut GameHost,
    cx: &mut Cx,
    child: EntId,
    parent: EntId,
    tag: Option<&str>,
    offset: Option<([f32; 3], [f32; 3])>,
) -> Result<(), LinkError> {
    unlink(host, child);
    let (tag, rel, unposed) = place(host, cx, child, parent, tag, offset)?;
    host.links.insert(
        child,
        Link {
            parent,
            tag,
            rel,
            unposed,
        },
    );
    // A verb's plan does not survive the link, so its notify never comes (0x57616; movers doc 15).
    host.movers.forget(child);
    if let Some(i) = host.ents.get_mut(child).and_then(|e| e.item.as_mut()) {
        i.pos = None;
        i.apos = None;
    }
    Ok(())
}

/// [`link`] on a client, whose level keeps the record.
pub fn link_client(
    host: &mut GameHost,
    cx: &mut Cx,
    child: EntId,
    parent: EntId,
    tag: Option<&str>,
    offset: Option<([f32; 3], [f32; 3])>,
) -> Result<ClientLink, LinkError> {
    let (tag, rel, _) = place(host, cx, child, parent, tag, offset)?;
    Ok(ClientLink {
        parent,
        tag,
        offset: rel.origin.into(),
    })
}

/// The tag a link takes, the child's place in its frame, and [`Link::unposed`].
fn place(
    host: &mut GameHost,
    cx: &mut Cx,
    child: EntId,
    parent: EntId,
    tag: Option<&str>,
    offset: Option<([f32; 3], [f32; 3])>,
) -> Result<(Option<String>, Frame, bool), LinkError> {
    let tag = tag.filter(|t| !t.is_empty());
    let unposed = tag.is_some()
        && client_slot(host, child).is_none()
        && offset.is_none()
        && host.as_cod2().is_some()
        && client_slot(host, parent).is_some();
    let base = field_frame(host, cx, parent);
    let frame = tag_frame(host, cx, parent, base, tag, offset.is_none());
    if host.links.would_cycle(child, parent) {
        // The builtin's error branch tests the parent's model before it
        // names the cycle (0x59dfd..0x59ea8).
        return Err(match frame {
            Err(e) => e,
            Ok(_)
                if client_slot(host, parent).is_none() && model_of(host, cx, parent).is_empty() =>
            {
                LinkError::NoModel
            }
            Ok(_) => LinkError::Cycle,
        });
    }
    let frame = if unposed { frame.and(Ok(base)) } else { frame }?;
    let rel = match offset {
        Some((origin, angles)) => Frame::from_pose(origin, angles),
        None if cod1(host) => field_frame(host, cx, child).relative_to_stored(&frame),
        None => field_frame(host, cx, child).relative_to(&frame),
    };
    Ok((tag.map(str::to_string), rel, unposed))
}

/// `G_EntUnlink` (0x680d4): the record goes and the child stays where it
/// is. Its `G_SetAngle` leaves a turret's `apos` stationary for good
/// (movers doc 16).
pub fn unlink(host: &mut GameHost, child: EntId) {
    if host.links.unlink(child) {
        angle_set(host, child);
    }
}

/// `G_EntUnlink` on a client: CoD2's `SetClientViewAngle` (0x811de41) leaves his `angles` at the
/// whole view, which his next cmd levels; CoD4 levels them at once, CoD1 makes no such call.
pub fn release_client(host: &mut GameHost, cx: &mut Cx, slot: usize) {
    let linked = host.clients[slot].life.linked_to.take().is_some();
    let view = host.as_cod2().map(|c| c.clients[slot].view_angles);
    if let (true, Some([pitch, yaw, _]), Some(id)) = (linked, view, host.ents.handle(slot as u32)) {
        let angles = cx.intern_folded("angles");
        let _ = host.write_field(cx, id, angles, Value::Vector([pitch, yaw, 0.0]));
    }
}

fn angle_set(host: &mut GameHost, id: EntId) {
    if let Some(r) = host.turrets.get_mut(&id) {
        r.angle_set = true;
    }
}

/// `G_UpdateTagInfoOfChildren` (0x68294): a child on a tag the parent's new models lack is unlinked
/// where it stands; one on the entity's own frame keeps its link. On a client only UO runs
/// `G_UpdateClientInfo` (0x77df9), which `GameHost::dobj_updates` queues.
pub fn model_changed(host: &mut GameHost, cx: &mut Cx, parent: EntId) {
    if let Some(slot) = client_slot(host, parent) {
        if host.profile.model_change_updates_client
            && let Some(now) = crate::game::script::wear(host, cx, parent)
        {
            host.dobj_updates.push((slot, now));
        }
        return;
    }
    let model = model_of(host, cx, parent);
    for (child, tag) in host.links.tagged_children(parent) {
        if model_bone(host, cx, &model, parent, &tag).is_none() {
            unlink(host, child);
        }
    }
}

/// `self enableLinkTo()` (0x5d5d0): opens a trigger, or any other plain
/// entity with no think, to `linkTo`, with `Think_GeneralLink` as its think
/// (object-model doc 23.2). Errors as retail words them.
pub fn enable(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Result<(), String> {
    let classname = classname(host, cx, id);
    if has_link_bit(host, id, &classname) {
        return Err("entity already has linkTo enabled".into());
    }
    // `eType` and `physicsObject` both 0: none of ours is, past the
    // receivers the bit test above already took, but a missile or a body.
    let thinks = host
        .ents
        .get(id)
        .is_some_and(|e| e.think.is_some() || e.nextthink != 0);
    let general = host.ents.get(id).is_some_and(|e| e.hud.is_none());
    if !general || (thinks && !classname.eq_ignore_ascii_case("trigger_multiple")) {
        return Err(format!(
            "entity (classname: '{classname}') does not currently support enableLinkTo"
        ));
    }
    host.links.enable(id);
    Ok(())
}

/// `ent+0x17d` bit 0x20, which `linkTo` gates its receiver on: set by
/// `G_SpawnItem`, `G_SpawnTurret`, `InitScriptMover`, `ClientSpawn` and
/// `enableLinkTo` (object-model doc 23.2).
pub fn has_link_bit(host: &GameHost, id: EntId, classname: &str) -> bool {
    let Some(e) = host.ents.get(id) else {
        return false;
    };
    e.client.is_some()
        || e.item.is_some()
        || host.turrets.contains_key(&id)
        || host.links.is_enabled(id)
        || matches!(
            classname,
            "script_model" | "script_origin" | "script_brushmodel"
        )
}

/// Whether `id`'s parent has had its turn in the entity pass under way, the `fresh` of
/// [`run_linked`]. The pass runs a child's parent first but not the parent's parent, so such a
/// chain lags a frame per level (0x50939; movers doc 15).
pub fn fresh(host: &GameHost, ran: &HashSet<EntId>, id: EntId) -> bool {
    host.links.get(id).is_some_and(|l| ran.contains(&l.parent))
}

/// The link arm of `ScriptRuntime::run_entity_pass` alone, for tests with no `ScriptRuntime`.
#[cfg(test)]
pub fn run(host: &mut GameHost, cx: &mut Cx) {
    prune(host);
    let mut ran: HashSet<EntId> = HashSet::new();
    for n in 0..host.ents.num_entities() {
        let Some(id) = host.ents.handle(n) else {
            continue;
        };
        if let Some(parent) = host.links.get(id).map(|l| l.parent)
            && ran.insert(parent)
        {
            let f = fresh(host, &ran, parent);
            run_linked(host, cx, parent, f);
        }
        if ran.insert(id) {
            let f = fresh(host, &ran, id);
            run_linked(host, cx, id, f);
        }
    }
}

/// Drops the rows of freed children, and unlinks where they stand the
/// children of a freed parent (`G_FreeEntity` 0x669f1..0x66a9e). The entity
/// pass runs this once ahead of its loop.
pub fn prune(host: &mut GameHost) {
    let mut links = std::mem::take(&mut host.links);
    links.rows.retain(|id, _| host.ents.get(*id).is_some());
    let orphans: Vec<EntId> = links
        .rows
        .iter()
        .filter(|(_, l)| host.ents.get(l.parent).is_none())
        .map(|(c, _)| *c)
        .collect();
    for child in orphans {
        links.rows.remove(&child);
        angle_set(host, child);
    }
    host.links = links;
}

/// `G_RunEntity`'s link arm for one entity (0x50385, and `G_RunMover`'s
/// 0x57616): [`run_one`] when `id` is linked. `fresh` as there. Returns
/// whether it ran.
pub fn run_linked(host: &mut GameHost, cx: &mut Cx, id: EntId, fresh: bool) -> bool {
    if !host.links.contains(id) {
        return false;
    }
    let level_ms = host.level_time_ms;
    let links = std::mem::take(&mut host.links);
    run_one(host, cx, &links, id, fresh, level_ms);
    host.links = links;
    true
}

/// One `G_GeneralLink` (0x68530): both trajectories `TR_INTERPOLATE`, and a relink. A mover parent
/// that has run (`fresh`) is on its trajectory at the level time; one that has not is still where
/// script reads it.
fn run_one(host: &mut GameHost, cx: &mut Cx, links: &Links, id: EntId, fresh: bool, level_ms: i32) {
    let Some(link) = links.rows.get(&id) else {
        return;
    };
    let parent = link.parent;
    let mut base = field_frame(host, cx, parent);
    if fresh
        && !links.contains(parent)
        && let Some((Some(p), _)) = host.movers.pose_at(parent, level_ms)
    {
        // The angles stay the field's, `r.currentAngles`, which can sit a
        // quantization off `apos` (movers doc 12.1).
        base.origin = p;
    }
    let tag = link.tag.as_deref().filter(|_| !link.unposed);
    let frame = tag_frame(host, cx, parent, base, tag, true).unwrap_or(base);
    // `G_SetFixedLink`'s mode 0 (UO 0x78a69): `MatrixMultiply43` then
    // `AxisToAngles`.
    let (origin, angles) = if cod1_stored(host) {
        let placed = link.rel.within_stored(&frame);
        (placed.origin.to_array(), placed.angles_stored())
    } else if cod1(host) {
        let placed = link.rel.within_stored(&frame);
        (placed.origin.to_array(), placed.angles())
    } else {
        let placed = link.rel.within(&frame);
        (placed.origin.to_array(), placed.angles())
    };
    for (name, v) in [("origin", origin), ("angles", angles)] {
        let atom = cx.intern_folded(name);
        let _ = host.write_field(cx, id, atom, Value::Vector(v));
    }
    host.movers.forget(id);
    host.link_entity_at(cx, id, Some((origin, angles)));
    // A brush model's clip goes where the link puts it, with no push.
    if let (Some(model), Some(world)) = (
        host.ents
            .get(id)
            .and_then(|e| e.brush_model)
            .filter(|&n| n > 0),
        host.world.clone(),
    ) {
        world.collision.set_model_pose(
            model as usize,
            Vec3::from(origin),
            (host.profile.link_snap)(Vec3::from(angles)),
        );
    }
}

/// The entity's `classname`, `""` when it has none.
pub fn classname(host: &mut GameHost, cx: &mut Cx, id: EntId) -> String {
    let atom = cx.intern_folded("classname");
    match host.get_field(cx, id, atom) {
        Value::String(s) => cx.resolve(s).to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::builtins::entity::{link_to, unlink};
    use crate::game::testing::fixture;
    use vcod_gsc::{Target, Vm};

    fn origin(host: &mut GameHost, cx: &mut Cx, id: EntId) -> [f32; 3] {
        vector(host, cx, id, "origin")
    }

    fn spawn(
        host: &mut GameHost,
        cx: &mut Cx,
        class: &str,
        at: [f32; 3],
        angles: [f32; 3],
    ) -> EntId {
        let id = host.ents.spawn(cx).unwrap();
        let c = cx.intern_exact(class);
        for (name, v) in [
            ("classname", Value::String(c)),
            ("origin", Value::Vector(at)),
            ("angles", Value::Vector(angles)),
        ] {
            let atom = cx.intern_folded(name);
            host.set_field(cx, id, atom, v).unwrap();
        }
        id
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-3)
    }

    #[test]
    fn a_child_rides_its_parents_frame_until_unlinked() {
        let (mut vm, mut host): (Vm, GameHost) = fixture();
        vm.with_cx(|cx| {
            let parent = spawn(&mut host, cx, "script_origin", [100.0, 0.0, 0.0], [0.0; 3]);
            let child = spawn(
                &mut host,
                cx,
                "script_model",
                [132.0, 0.0, 8.0],
                [0.0, 30.0, 0.0],
            );
            link_to(
                &mut host,
                cx,
                Some(Target::Entity(child)),
                &[Value::Entity(parent)],
            )
            .unwrap();
            run(&mut host, cx);
            assert!(
                close(origin(&mut host, cx, child), [132.0, 0.0, 8.0]),
                "the link moves nothing"
            );

            let o = cx.intern_folded("origin");
            let a = cx.intern_folded("angles");
            host.set_field(cx, parent, o, Value::Vector([0.0, 0.0, 0.0]))
                .unwrap();
            host.set_field(cx, parent, a, Value::Vector([0.0, 90.0, 0.0]))
                .unwrap();
            run(&mut host, cx);
            assert!(close(origin(&mut host, cx, child), [0.0, 32.0, 8.0]));
            let angles = vector(&mut host, cx, child, "angles");
            assert!((angles[1] - 120.0).abs() < 1e-3, "{angles:?}");

            unlink(&mut host, cx, Some(Target::Entity(child)), &[]).unwrap();
            host.set_field(cx, parent, o, Value::Vector([500.0, 0.0, 0.0]))
                .unwrap();
            run(&mut host, cx);
            assert!(
                close(origin(&mut host, cx, child), [0.0, 32.0, 8.0]),
                "unlinked"
            );
        });
    }

    #[test]
    fn link_refuses_what_retail_refuses() {
        let (mut vm, mut host): (Vm, GameHost) = fixture();
        vm.with_cx(|cx| {
            let x = spawn(&mut host, cx, "script_origin", [0.0; 3], [0.0; 3]);
            let y = spawn(&mut host, cx, "script_origin", [32.0, 0.0, 0.0], [0.0; 3]);
            let t = spawn(&mut host, cx, "trigger_radius", [0.0; 3], [0.0; 3]);
            let err = |r: Result<Value, vcod_gsc::ErrorKind>| match r {
                Err(vcod_gsc::ErrorKind::Custom(m)) => m,
                other => panic!("{other:?}"),
            };
            assert_eq!(
                err(link_to(
                    &mut host,
                    cx,
                    Some(Target::Entity(t)),
                    &[Value::Entity(x)]
                )),
                "entity (classname: 'trigger_radius') does not currently support linkTo"
            );
            link_to(&mut host, cx, Some(Target::Entity(x)), &[Value::Entity(y)]).unwrap();
            assert_eq!(
                err(link_to(
                    &mut host,
                    cx,
                    Some(Target::Entity(y)),
                    &[Value::Entity(x)]
                )),
                "failed to link entity since parent has no model"
            );
            assert!(!host.links.contains(y), "the failed link left y unlinked");
        });
    }

    #[test]
    fn enable_link_to_opens_a_trigger_once() {
        let (mut vm, mut host): (Vm, GameHost) = fixture();
        vm.with_cx(|cx| {
            let p = spawn(&mut host, cx, "script_origin", [0.0; 3], [0.0; 3]);
            let t = spawn(
                &mut host,
                cx,
                "trigger_multiple",
                [16.0, 0.0, 0.0],
                [0.0; 3],
            );
            let u = spawn(&mut host, cx, "trigger_use", [0.0; 3], [0.0; 3]);
            let msg = |r: Result<(), String>| r.unwrap_err();
            assert_eq!(
                msg(enable(&mut host, cx, p)),
                "entity already has linkTo enabled"
            );
            host.ents.get_mut(t).unwrap().think = Some(crate::game::entity::ThinkFn::Free);
            host.ents.get_mut(u).unwrap().think = Some(crate::game::entity::ThinkFn::Free);
            assert_eq!(
                msg(enable(&mut host, cx, u)),
                "entity (classname: 'trigger_use') does not currently support enableLinkTo"
            );
            // A `trigger_multiple` passes with a think (its wait's).
            enable(&mut host, cx, t).unwrap();
            assert_eq!(
                msg(enable(&mut host, cx, t)),
                "entity already has linkTo enabled"
            );
            link_to(&mut host, cx, Some(Target::Entity(t)), &[Value::Entity(p)]).unwrap();
            let o = cx.intern_folded("origin");
            host.set_field(cx, p, o, Value::Vector([0.0, 0.0, 32.0]))
                .unwrap();
            run(&mut host, cx);
            assert!(close(origin(&mut host, cx, t), [16.0, 0.0, 32.0]));
        });
    }

    /// Movers doc 15.
    #[test]
    fn a_chain_lags_a_frame_where_the_grandparent_numbers_high() {
        use crate::game::mover::Ramp;
        let (mut vm, mut host): (Vm, GameHost) = fixture();
        vm.with_cx(|cx| {
            // Forward: the mover lowest, each child above its parent.
            let f0 = spawn(&mut host, cx, "script_origin", [0.0; 3], [0.0; 3]);
            let f1 = spawn(&mut host, cx, "script_origin", [32.0, 0.0, 0.0], [0.0; 3]);
            let f2 = spawn(&mut host, cx, "script_origin", [64.0, 0.0, 0.0], [0.0; 3]);
            // Reversed: the mover highest.
            let r2 = spawn(&mut host, cx, "script_origin", [64.0, 0.0, 0.0], [0.0; 3]);
            let r1 = spawn(&mut host, cx, "script_origin", [32.0, 0.0, 0.0], [0.0; 3]);
            let r0 = spawn(&mut host, cx, "script_origin", [0.0; 3], [0.0; 3]);
            for (c, p) in [(f1, f0), (f2, f1), (r2, r1), (r1, r0)] {
                link_to(&mut host, cx, Some(Target::Entity(c)), &[Value::Entity(p)]).unwrap();
            }
            host.level_time_ms = 1000;
            for m in [f0, r0] {
                host.movers.move_to(
                    m,
                    1000,
                    Vec3::ZERO,
                    Vec3::new(0.0, 0.0, 100.0),
                    Ramp::new(1.0, 0.0, 0.0),
                );
            }
            host.level_time_ms = 1050;
            // f0, numbered below its chain, has had its turn; r0, numbered
            // above, has not, and still reads 0.
            crate::game::mover::run_one(&mut host, cx, f0);
            run(&mut host, cx);
            assert!(close(origin(&mut host, cx, f1), [32.0, 0.0, 5.0]));
            assert!(close(origin(&mut host, cx, f2), [64.0, 0.0, 5.0]));
            assert!(
                close(origin(&mut host, cx, r1), [32.0, 0.0, 0.0]),
                "r1 read r0 before it ran"
            );
            assert!(close(origin(&mut host, cx, r2), [64.0, 0.0, 0.0]));
        });
    }

    /// The destructible sedans link a sound to `tag_glass_back_d` on the body;
    /// `tag_glass_left_front` is on a door attached at `tag_door_left_front`.
    #[test]
    fn a_cod4_link_finds_the_zone_tags_of_the_body_and_its_attachments() {
        let mut host = GameHost::new(&crate::game::profile::COD4, vec![String::new(); 2048]);
        let mut vm = Vm::new();
        let q = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let tags = |t: &[(&str, Vec3, Quat)]| {
            std::rc::Rc::new(t.iter().map(|&(n, p, r)| (n.to_string(), p, r)).collect())
        };
        let c4 = host.as_cod4_mut().unwrap();
        c4.model_tags.insert(
            "car".into(),
            tags(&[
                (
                    "tag_glass_back_d",
                    Vec3::new(10.0, 0.0, 5.0),
                    Quat::IDENTITY,
                ),
                ("tag_door_left_front", Vec3::new(0.0, 20.0, 0.0), q),
            ]),
        );
        c4.model_tags.insert(
            "door".into(),
            tags(&[(
                "tag_glass_left_front",
                Vec3::new(4.0, 0.0, 0.0),
                Quat::IDENTITY,
            )]),
        );
        vm.with_cx(|cx| {
            let car = spawn(&mut host, cx, "script_model", [100.0, 0.0, 0.0], [0.0; 3]);
            let m = cx.intern_folded("model");
            let car_name = cx.intern_exact("car");
            host.set_field(cx, car, m, Value::String(car_name)).unwrap();
            let (door, at) = (
                cx.intern_exact("door"),
                cx.intern_exact("tag_door_left_front"),
            );
            host.ents.get_mut(car).unwrap().attachments.push((door, at));
            let glass = spawn(&mut host, cx, "script_origin", [0.0; 3], [0.0; 3]);
            let side = spawn(&mut host, cx, "script_origin", [0.0; 3], [0.0; 3]);
            let none = Some(([0.0; 3], [0.0; 3]));
            link(&mut host, cx, glass, car, Some("TAG_GLASS_BACK_D"), none).unwrap();
            link(&mut host, cx, side, car, Some("tag_glass_left_front"), none).unwrap();
            assert_eq!(
                link(&mut host, cx, side, car, Some("tag_nothing"), none),
                Err(LinkError::NoTag {
                    tag: "tag_nothing".into(),
                    model: "car".into()
                })
            );
            link(&mut host, cx, side, car, Some("tag_glass_left_front"), none).unwrap();
            run(&mut host, cx);
            assert!(close(origin(&mut host, cx, glass), [110.0, 0.0, 5.0]));
            // The door turned a quarter at its tag: its +x is the car's +y.
            assert!(close(origin(&mut host, cx, side), [100.0, 24.0, 0.0]));
        });
    }
}
