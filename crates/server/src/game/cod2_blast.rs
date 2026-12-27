//! CoD2's `G_RadiusDamage` (lnxded 0x81022a0, Mac 0x1c45b8) and
//! `CanDamage` (Mac 0x1c3f18) over any clip, and the `radiusDamage`
//! builtin's walk over the host (`GScr_RadiusDamage`, Mac 0x19947a).
//! docs/research/cod2-combat.md 7.
//!
//! The missiles' blast (`Cod2Level::radius_damage`) and the builtin share
//! the measure ([`victim_damage`]); each brings its own clear-test and
//! hands the result to its own `G_Damage`.

use glam::Vec3;
use vcod_cod2::collision::MASK_BLAST;
use vcod_cod2::pmove::PlayerState;
use vcod_gsc::{Cx, EntId, Value};

use super::blast_walk::Notifies;
use super::host::GameHost;

/// The mask of the tenth's capsule trace (`G_TraceCapsule(.., 0x811)`).
pub const TENTH_MASK: u32 = 0x811;

/// Which of `G_RadiusDamage`'s traces a clear-test runs: one of
/// `CanDamage`'s probes (`G_LocationalTracePassed` under [`MASK_BLAST`])
/// or the tenth's capsule trace ([`TENTH_MASK`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    Blast,
    Tenth,
}

/// A trace that meets nothing: `clear(from, to, probe)`.
pub type Clear<'a> = dyn FnMut(Vec3, Vec3, Probe) -> bool + 'a;

/// What a CoD2 level's blast traces clip besides the entities: the world's
/// clip map and the static models' collision (`CM_LoadStaticModels`),
/// handed to the host at load so the builtin's walk sees them too.
#[derive(Clone, Default)]
pub struct Blockers {
    pub clip: Option<std::sync::Arc<vcod_cod2::collision::ClipMap>>,
    pub statics: Option<std::rc::Rc<vcod_common::collision::CollisionWorld>>,
}

/// The clear-test both walks take, passing `ignore`, the victim (cod2-combat.md 7). A `CanDamage`
/// probe is [`trace_passed`]; the tenth's capsule trace meets the world's clip alone.
pub fn passed(
    host: &mut GameHost,
    cx: &mut Cx,
    a: Vec3,
    b: Vec3,
    probe: Probe,
    ignore: Option<EntId>,
) -> bool {
    if probe == Probe::Blast {
        return trace_passed(host, cx, a, b, MASK_BLAST, ignore);
    }
    let clip = host.cod2().blockers.clip.as_ref();
    clip.is_none_or(|c| c.trace(a, b, Vec3::ZERO, Vec3::ZERO, TENTH_MASK).fraction >= 1.0)
}

/// `G_LocationalTracePassed` (0x810a622) under a `mask` without bodies. Every trace passes on a
/// host with no clip map.
pub fn trace_passed(
    host: &mut GameHost,
    cx: &mut Cx,
    a: Vec3,
    b: Vec3,
    mask: u32,
    ignore: Option<EntId>,
) -> bool {
    let Blockers { clip, statics } = &host.cod2().blockers;
    let Some(clip) = clip else {
        return true;
    };
    let mut _p = crate::tick_profile::phase("bullet/world");
    let stopped = !clip.sees(a, b, mask)
        || (statics.as_ref()).is_some_and(|s| s.static_trace(a, b, mask, 1.0).is_some());
    _p = crate::tick_profile::phase("bullet/models");
    if stopped {
        host.touch_shot_models(cx);
        return false;
    }
    super::cod2_combat::entity_hit(host, cx, a, b, mask, 1.0, ignore).is_none()
}

/// `CanDamage`'s side offset (rodata 0x3264c4, 0x326534: 15 and -15).
const SIDE: f32 = 15.0;

/// A playing client as `CanDamage` measures it: the box, and the eye
/// `G_GetPlayerViewOrigin` gives.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlastBody {
    /// `r.currentOrigin`, which a shot's antilag rewind moves
    /// (cod2-combat.md 2.3.2).
    pub origin: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
    pub eye: Vec3,
    /// `ps.origin`, which the rewind leaves alone: `cloneplayer`'s.
    pub ps_origin: Vec3,
}

impl BlastBody {
    /// The body as a blast's victim, measured from `origin`.
    pub fn victim(self) -> Victim {
        Victim {
            origin: self.origin,
            absmin: self.origin + self.mins,
            absmax: self.origin + self.maxs,
            brush: false,
            client: Some(self),
        }
    }
}

impl BlastBody {
    pub fn of(ps: &PlayerState) -> BlastBody {
        BlastBody {
            origin: ps.origin,
            mins: ps.mins,
            maxs: ps.maxs,
            eye: super::cod2::Cod2Level::view_origin(ps),
            ps_origin: ps.origin,
        }
    }
}

/// One candidate of the walk: where `G_RadiusDamage` measures it from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Victim {
    pub origin: Vec3,
    pub absmin: Vec3,
    pub absmax: Vec3,
    /// `r.bmodel`: measured by its box, not its origin.
    pub brush: bool,
    /// A client's body, for `CanDamage`'s client arm.
    pub client: Option<BlastBody>,
}

/// `G_RadiusDamage`'s query box about `at`: `radius` (at least 1) times
/// `sqrt 2` each way (rodata 0x326570, 0x326188).
pub fn search_box(at: Vec3, radius: f32) -> (Vec3, Vec3) {
    let half = radius.max(1.0) * std::f32::consts::SQRT_2;
    (at - Vec3::splat(half), at + Vec3::splat(half))
}

/// `VectorLength` as `G_RadiusDamage` (lnxded 0x8102a12) and
/// `Bullet_Fire_Extended` (0x8120ff6) run it: the squared length summed on
/// the stack and stored as a float, then `sqrt` of that, stored.
pub fn stored_length(v: Vec3) -> f32 {
    let d = v.as_dvec3();
    let sq = (d.x * d.x + d.y * d.y + d.z * d.z) as f32;
    f64::from(sq).sqrt() as f32
}

/// `G_RadiusDamage`'s damage at `dist` (0x8102553): the falloff kept on the x87 stack and stored as
/// a float, times `mult` (`CanDamage`'s share, or the tenth), truncated.
pub fn blast_damage(inner: f32, outer: f32, radius: f32, dist: f32, mult: f32) -> i32 {
    let f = 1.0 - f64::from(dist) / f64::from(radius);
    let damage = ((f64::from(inner) - f64::from(outer)) * f + f64::from(outer)) as f32;
    (f64::from(damage) * f64::from(mult)) as i32
}

/// What one victim takes: the damage and the direction, the victim's origin less the blast raised
/// 24. `None` past the radius, or shielded with no tenth.
pub fn victim_damage(
    clear: &mut Clear,
    v: &Victim,
    at: Vec3,
    inner: f32,
    outer: f32,
    radius: f32,
) -> Option<(i32, Vec3)> {
    let radius = radius.max(1.0);
    let d = if v.brush {
        Vec3::from_array(std::array::from_fn(|k| {
            if at[k] < v.absmin[k] {
                v.absmin[k] - at[k]
            } else if at[k] > v.absmax[k] {
                at[k] - v.absmax[k]
            } else {
                0.0
            }
        }))
    } else {
        v.origin - at
    };
    let dist = stored_length(d);
    if dist >= radius {
        return None;
    }
    let share = match &v.client {
        Some(b) => client_share(clear, b, at),
        None => entity_share(clear, v, at),
    };
    let mult = if share > 0.0 {
        share
    } else {
        // A shielded victim takes a tenth when the capsule trace to its box's centre is cut short
        // and that centre is within a fifth of the radius.
        let centre = match &v.client {
            Some(b) => b.origin + (b.mins + b.maxs) * 0.5,
            None => (v.absmin + v.absmax) * 0.5,
        };
        if clear(at, centre, Probe::Tenth) || centre.distance(at) >= 0.2 * radius {
            return None;
        }
        0.1
    };
    let damage = blast_damage(inner, outer, radius, dist, mult);
    let mut dir = v.origin - at;
    dir.z += 24.0;
    Some((damage, dir))
}

/// `CanDamage`'s client arm: the middle of eye and feet and four points 15 either side across the
/// line to the blast, half the eye's height up and down. One to three clear give `n / 3`, four or
/// five 1.
pub fn client_share(clear: &mut Clear, b: &BlastBody, at: Vec3) -> f32 {
    let centre = (b.eye + b.origin) * 0.5;
    let half = (b.eye.z - b.origin.z) * 0.5;
    let mut d = at - b.origin;
    d.z = 0.0;
    let d = d.normalize_or_zero();
    let side = Vec3::new(-d.y, d.x, 0.0);
    let probes = [
        centre,
        centre + side * SIDE + Vec3::Z * half,
        centre + side * SIDE - Vec3::Z * half,
        centre - side * SIDE + Vec3::Z * half,
        centre - side * SIDE - Vec3::Z * half,
    ];
    match probes
        .iter()
        .filter(|&&p| clear(at, p, Probe::Blast))
        .count()
    {
        0 => 0.0,
        n @ 1..=3 => n as f32 / 3.0,
        _ => 1.0,
    }
}

/// `CanDamage`'s arm for an entity with no client: its link's centre, then
/// the four corners 15 out on x and y at the centre's height, each traced
/// to the blast; 1 on the first that passes, else 0.
pub fn entity_share(clear: &mut Clear, v: &Victim, at: Vec3) -> f32 {
    let c = (v.absmin + v.absmax) * 0.5;
    let probes = [
        c,
        c + Vec3::new(SIDE, SIDE, 0.0),
        c + Vec3::new(SIDE, -SIDE, 0.0),
        c + Vec3::new(-SIDE, SIDE, 0.0),
        c + Vec3::new(-SIDE, -SIDE, 0.0),
    ];
    if probes.iter().any(|&p| clear(p, at, Probe::Blast)) {
        1.0
    } else {
        0.0
    }
}

/// The entities with no client in the box of a blast at `at`, in the area tree's order.
fn entities_near(host: &GameHost, at: Vec3, radius: f32) -> Vec<EntId> {
    let (lo, hi) = search_box(at, radius);
    let found = host.area.entities_in_box(lo.into(), hi.into(), -1);
    let mut ids: Vec<EntId> = (found.into_iter())
        .filter_map(|n| host.ents.handle(n))
        .collect();
    ids.retain(|&id| host.ents.get(id).is_some_and(|e| e.client.is_none()));
    ids
}

/// Entity `id` with its link, `None` without `takedamage`.
fn entity_victim(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Option<Victim> {
    use vcod_gsc::Host;
    let brush = host.ents.get(id)?.brush_model.is_some();
    if !host.entity_takes_damage(id) {
        return None;
    }
    let link = host.area.last_link(id.0)?;
    let (absmin, absmax) = (Vec3::from(link.absmin), Vec3::from(link.absmax));
    let origin = cx.intern_folded("origin");
    let origin = match host.get_field(cx, id, origin) {
        Value::Vector(v) => Vec3::from(v),
        _ => (absmin + absmax) * 0.5,
    };
    Some(Victim {
        origin,
        absmin,
        absmax,
        brush,
        client: None,
    })
}

/// `G_Damage` on every entity with no client a missile's blast at `at` reaches but `ignore`. No
/// `attacker` is the world. The notifies go to `GameHost::engine_notifies`: load-time `with_cx`
/// takes none.
pub fn damage_entities(
    host: &mut GameHost,
    cx: &mut Cx,
    blast: ScriptBlast2,
    attacker: Option<EntId>,
    inflictor: Option<EntId>,
    ignore: Option<EntId>,
    mod_: &str,
) {
    for id in entities_near(host, blast.at, blast.radius) {
        if Some(id) != ignore {
            for (event, args) in blast.damage_entity(host, cx, id, attacker, inflictor, mod_) {
                host.engine_notifies.push((id, event, args));
            }
        }
    }
}

/// One blast's point and reach.
#[derive(Clone, Copy)]
pub struct ScriptBlast2 {
    pub at: Vec3,
    pub inner: f32,
    pub outer: f32,
    pub radius: f32,
}

/// `radiusDamage(origin, range, maxDamage, minDamage)` on CoD2 (Mac 0x19947a; cod2-combat.md 7).
/// The clients walk in slot order ahead of the entities: CoD2's are not in the area tree.
pub fn radius_damage(host: &mut GameHost, cx: &mut Cx, blast: ScriptBlast2) {
    use super::blast_walk::{self, Blast, Victim};
    let clients = 0..host.cod2().clients.len();
    let entities = entities_near(host, blast.at, blast.radius);
    let victims = (clients.map(Victim::Client))
        .chain(entities.into_iter().map(Victim::Entity))
        .collect();
    blast_walk::start(host, cx, blast.at.into(), None, victims, Blast::Cod2(blast));
}

impl ScriptBlast2 {
    /// The damage callback's arguments for client `slot`, `None` when the blast misses him: his
    /// body as the last think, end frame or `setOrigin` left it.
    pub fn client(
        &self,
        host: &mut GameHost,
        cx: &mut Cx,
        slot: usize,
        id: EntId,
    ) -> Option<Vec<Value>> {
        let body = host.cod2().clients[slot].body?;
        let mut clear = |a, b, probe| passed(host, cx, a, b, probe, Some(id));
        let (damage, dir) = victim_damage(
            &mut clear,
            &body.victim(),
            self.at,
            self.inner,
            self.outer,
            self.radius,
        )?;
        let damage = (host.cod2().hitloc_none * damage as f32) as i32;
        if damage <= 0 {
            return None;
        }
        host.cod2_mut().callback = Default::default();
        let (mod_, none) = (cx.intern_exact("MOD_EXPLOSIVE"), cx.intern_exact("none"));
        Some(vec![
            Value::Undefined,
            Value::Entity(host.ents.world(cx)),
            Value::Int(damage),
            Value::Int(super::cod2_combat::DFLAG_RADIUS),
            Value::String(mod_),
            Value::String(none),
            Value::Vector(self.at.to_array()),
            Value::Vector(dir.to_array()),
            Value::String(none),
        ])
    }

    /// An entity's turn.
    pub fn entity(&self, host: &mut GameHost, cx: &mut Cx, id: EntId) -> Notifies {
        self.damage_entity(host, cx, id, None, None, "MOD_EXPLOSIVE")
    }

    /// What entity `id` takes, and the notifies its `G_Damage` raises.
    fn damage_entity(
        &self,
        host: &mut GameHost,
        cx: &mut Cx,
        id: EntId,
        attacker: Option<EntId>,
        inflictor: Option<EntId>,
        mod_: &str,
    ) -> Notifies {
        let Some(v) = entity_victim(host, cx, id) else {
            return Vec::new();
        };
        let mut clear = |a, b, probe| passed(host, cx, a, b, probe, Some(id));
        let reached = victim_damage(&mut clear, &v, self.at, self.inner, self.outer, self.radius);
        let Some((damage, dir)) = reached else {
            return Vec::new();
        };
        let attacker = attacker.unwrap_or_else(|| host.ents.world(cx));
        let hit = crate::game::host::EntityHit {
            inflictor: inflictor.unwrap_or(attacker),
            mod_: mod_.to_string(),
            dir: dir.to_array(),
            point: self.at.to_array(),
        };
        host.damage_nonclient(cx, id, damage, attacker, &hit)
    }
}

impl super::cod2::Cod2Level {
    /// `G_Damage` on an entity with no client (Mac 0x1c4272): at least 1 off its `health`; a
    /// `trigger_damage` fires off it. `attacker` is a client slot.
    pub fn entity_damage(
        &mut self,
        id: EntId,
        attacker: usize,
        inflictor: Option<EntId>,
        damage: i32,
        dflags: i32,
        mod_: &'static str,
        point: Vec3,
        dir: Vec3,
    ) {
        if !self.rt.host.entity_takes_damage(id) {
            return;
        }
        self.rt.deliver_entity_hit(&super::combat::EntityHit {
            target: id,
            attacker: super::combat::Attacker::of_slot(attacker),
            inflictor,
            damage,
            dflags,
            mod_,
            point: point.to_array(),
            dir: dir.to_array(),
        });
    }

    /// `G_RunMissile`'s impact on an entity with no client: the missile's
    /// weapon `damage` as `MOD_PROJECTILE`, the missile the inflictor
    /// (Mac 0x1ca0e4, `ent+0x19c`).
    pub fn impact_entity(&mut self, i: usize, id: EntId, at: Vec3) {
        let m = self.combat.missiles[i].clone();
        let damage = self
            .combat
            .weapons
            .get(usize::from(m.weapon))
            .and_then(Option::as_ref)
            .map_or(0, |w| w.damage);
        if damage == 0 {
            return;
        }
        let dir = m.delta.normalize_or(Vec3::Z);
        let owner = m
            .owner
            .unwrap_or(crate::game::host::ENTITYNUM_NONE as usize);
        self.entity_damage(id, owner, Some(m.id), damage, 0, "MOD_PROJECTILE", at, dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(_: Vec3, _: Vec3, _: Probe) -> bool {
        true
    }

    fn shut(_: Vec3, _: Vec3, _: Probe) -> bool {
        false
    }

    fn standing(at: Vec3) -> Victim {
        let b = BlastBody {
            origin: at,
            mins: Vec3::new(-15.0, -15.0, 0.0),
            maxs: Vec3::new(15.0, 15.0, 70.0),
            eye: at + Vec3::Z * 60.0,
            ps_origin: at,
        };
        b.victim()
    }

    #[test]
    fn the_blast_falls_off_and_stops_at_the_radius() {
        let at = Vec3::ZERO;
        let v = standing(Vec3::new(100.0, 0.0, 0.0));
        let (dmg, dir) = victim_damage(&mut open, &v, at, 200.0, 50.0, 200.0).unwrap();
        assert_eq!(dmg, 125);
        assert_eq!(dir, Vec3::new(100.0, 0.0, 24.0));
        assert!(
            victim_damage(
                &mut open,
                &standing(Vec3::X * 200.0),
                at,
                200.0,
                50.0,
                200.0
            )
            .is_none()
        );
    }

    #[test]
    fn a_shielded_body_takes_a_tenth_up_close() {
        let at = Vec3::ZERO;
        let close = standing(Vec3::new(20.0, 0.0, -35.0));
        let (dmg, _) = victim_damage(&mut shut, &close, at, 300.0, 100.0, 300.0).unwrap();
        // 1 - 40.31 / 300 of the way from 100 to 300, a tenth.
        assert_eq!(
            dmg,
            (0.1f32 * (100.0 + (1.0 - 40.31129 / 300.0) * 200.0)).round() as i32
        );
        let far = standing(Vec3::new(150.0, 0.0, -35.0));
        assert!(victim_damage(&mut shut, &far, at, 300.0, 100.0, 300.0).is_none());
    }

    #[test]
    fn a_brush_is_measured_by_its_box() {
        let v = Victim {
            origin: Vec3::new(500.0, 0.0, 0.0),
            absmin: Vec3::new(50.0, -10.0, -10.0),
            absmax: Vec3::new(60.0, 10.0, 10.0),
            brush: true,
            client: None,
        };
        let (dmg, _) = victim_damage(&mut open, &v, Vec3::ZERO, 100.0, 0.0, 100.0).unwrap();
        assert_eq!(dmg, 50);
    }

    #[test]
    fn the_client_share_counts_its_probes() {
        let b = standing(Vec3::new(100.0, 0.0, 0.0)).client.unwrap();
        assert_eq!(client_share(&mut open, &b, Vec3::ZERO), 1.0);
        assert_eq!(client_share(&mut shut, &b, Vec3::ZERO), 0.0);
        // Only the middle probe passes: a third.
        let mut middle = |_: Vec3, p: Vec3, _: Probe| p.y == 0.0;
        assert_eq!(client_share(&mut middle, &b, Vec3::ZERO), 1.0 / 3.0);
    }
}
