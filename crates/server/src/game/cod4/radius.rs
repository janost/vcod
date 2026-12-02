//! `G_RadiusDamage` (`cod4_lnxded` 0x80b2f8c) and `CanDamage` (0x80b1f60),
//! what a grenade's or rocket's burst (`missile`) and the script's
//! `radiusDamage` (0x80bdab0) both run (cod4-combat.md 10.3, 10.10, 13).
//! The measures read the host alone, so the script's walk, which runs
//! inside the gsc call, takes the same ones as the level's.

use glam::Vec3;
use vcod_cod4::pmove::{PlayerState, PmWorld};
use vcod_gsc::{Cx, EntId, ErrorKind, Host, Target, Value};

use super::clip::{Brush4, Cod4Clip};
use super::entity_damage::{self, BlastBox};
use crate::game::host::{GameHost, SimOp};

/// `G_RadiusDamage`'s line mask (0x80b3187).
pub(crate) const MASK_RADIUS_LOS: u32 = 0x80_2011;
/// A blast's damage flags, the radius flags 5 (0x80b3248).
pub(crate) const RADIUS_DFLAGS: i32 = 5;
/// The cone cosine of a blast that reaches all round.
pub(crate) const NO_CONE: f32 = -1.0;
/// How far to either side of a body's middle `CanDamage` aims.
const BODY_SIDE: f32 = 15.0;
/// The order `CanDamage` takes its four corners in, as (side, height)
/// signs: a body's flips the height first, an entity's box the side.
const BODY_CORNERS: [(f32, f32); 4] = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)];
const BOX_CORNERS: [(f32, f32); 4] = [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)];
const NONE: u32 = 1023;

/// One blast: its centre, the inflictor `CanDamage` passes (the bursting
/// missile, the script method's entity), the damage at the centre and at
/// the edge, the reach, at least 1 (0x80b2fa6..0x80b2fb1, 0x80b333c), and
/// the cone, [`NO_CONE`] for none.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Blast4 {
    pub origin: Vec3,
    pub inflictor: Option<EntId>,
    pub inner: f32,
    pub outer: f32,
    pub radius: f32,
    pub cone: f32,
    pub cone_dir: Vec3,
}

impl Blast4 {
    /// Weapon `d`'s burst at `origin`, missile `inflictor`'s: the
    /// explosion's inner and outer damage over `explosionRadius`, at least 1.
    pub(crate) fn of(
        d: &vcod_cod4::pmove::weapon::WeaponDef,
        origin: Vec3,
        inflictor: EntId,
        cone: f32,
        cone_dir: Vec3,
    ) -> Self {
        Blast4 {
            origin,
            inflictor: Some(inflictor),
            inner: d.explosion_inner_damage as f32,
            outer: d.explosion_outer_damage as f32,
            radius: (d.explosion_radius as f32).max(1.0),
            cone,
            cone_dir,
        }
    }

    /// How far `at` lies from the centre, inside the reach: each
    /// difference stored, the squares summed on the x87 stack and held
    /// under the stored square of the radius, the root stored
    /// (0x80b313e..0x80b3171).
    fn reach(&self, at: Vec3) -> Option<f32> {
        let off = at - self.origin;
        let dist2 = off.as_dvec3().length_squared();
        let radius2 = self.radius * self.radius;
        (dist2 < f64::from(radius2)).then(|| dist2.sqrt() as f32)
    }

    /// `(inner - outer) (1 - dist / radius) + outer` times `share`: the
    /// quotient stored, the rest on the x87 stack, the product stored and
    /// truncated (0x80b3250..0x80b3286).
    pub(crate) fn damage(&self, dist: f32, share: f32) -> i32 {
        let q = f64::from(dist / self.radius);
        let (inner, outer) = (f64::from(self.inner), f64::from(self.outer));
        (((inner - outer) * (1.0 - q) + outer) * f64::from(share)) as f32 as i32
    }

    /// The push toward `at`: `at - origin` with 24 on z, each component
    /// summed on the stack and stored (0x80b31e7..0x80b3217).
    fn push(&self, at: Vec3) -> Vec3 {
        let d = at.as_dvec3() - self.origin.as_dvec3();
        Vec3::new(d.x as f32, d.y as f32, (d.z + 24.0) as f32)
    }
}

/// How `CanDamage` scores its lines. A client takes a third a clear
/// line, all from three on (0x80b23a4..0x80b23c4); any other entity all
/// on its first clear line and nothing without one (0x80b2f46, the five
/// tries from 0x80b2bfa).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LineScore {
    Thirds,
    FirstClear,
}

impl LineScore {
    /// The scale for the lines' outcomes in order, `true` for a clear one;
    /// `FirstClear` stops at the first.
    pub(crate) fn of(self, mut clear: impl Iterator<Item = bool>) -> f32 {
        match self {
            Self::Thirds => clear.filter(|&c| c).count().min(3) as f32 / 3.0,
            Self::FirstClear => f32::from(u8::from(clear.any(|c| c))),
        }
    }
}

/// `CanDamage`'s five points: `mid`, then `mid` pushed by `side` and
/// `up` with each pair of `corners`' signs.
fn aim_points(mid: Vec3, side: Vec3, up: Vec3, corners: [(f32, f32); 4]) -> [Vec3; 5] {
    let mut points = [mid; 5];
    for (p, (s, u)) in points[1..].iter_mut().zip(corners) {
        *p = mid + side * s + up * u;
    }
    points
}

/// One entity a blast may reach, in the walk's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Victim {
    Client(usize),
    Heli(EntId),
    Entity(EntId),
}

/// The entities a blast walks, in `CM_AreaEntities`' order (0x811f386):
/// the world sector tree's walk over the blast's centre less and plus the
/// radius times √2, contents -1 (0x80b2fc4..0x80b3032), all but `ignore`
/// and the inflictor; a client is one playing, any other entity one open
/// to damage. Each is measured when its turn comes. The helicopters, which
/// vcod files in no tree, follow by number (cod4-collision.md 3.4.1.5.1).
pub(crate) fn victims(host: &GameHost, blast: &Blast4, ignore: Option<u32>) -> Vec<Victim> {
    let inflictor = blast.inflictor;
    let out_of_walk = |n: u32| Some(n) == ignore || inflictor.is_some_and(|i| i.0 == n);
    // `radius * √2` stays unstored; each side is stored (0x80b2fc4..0x80b3008).
    let reach = f64::from(blast.radius) * f64::from(std::f32::consts::SQRT_2);
    let o = blast.origin.to_array();
    let mins = o.map(|v| (f64::from(v) - reach) as f32);
    let maxs = o.map(|v| (f64::from(v) + reach) as f32);
    let helis: Vec<EntId> = host.cod4().helis.iter().map(|h| h.id).collect();
    let mut out: Vec<Victim> = host
        .area
        .entities_in_box(mins, maxs, -1)
        .into_iter()
        .filter(|&n| !out_of_walk(n))
        .filter_map(|n| {
            let id = host.ents.handle(n)?;
            let e = host.ents.get(id)?;
            if e.client.is_some() {
                Some(Victim::Client(n as usize))
            } else if host.script_takedamage.contains(&id) && !helis.contains(&id) {
                Some(Victim::Entity(id))
            } else {
                None
            }
        })
        .collect();
    let mut rest: Vec<EntId> = helis.into_iter().filter(|h| !out_of_walk(h.0)).collect();
    rest.sort_by_key(|h| h.0);
    out.extend(rest.into_iter().map(Victim::Heli));
    out
}

/// A client's share of a blast and the push toward him: playing, open to
/// damage, within the reach of his origin, at least one of
/// [`body_share`]'s lines under `mask` clear. `None` when he takes
/// nothing.
pub(crate) fn client_reach(
    host: &mut GameHost,
    cx: &mut Cx,
    brushes: &[Brush4],
    blast: &Blast4,
    slot: usize,
    ps: &PlayerState,
    now: i32,
    mask: u32,
) -> Option<(i32, Vec3)> {
    if !host.clients.get(slot)?.vitals.takedamage
        || ps.pm_type >= vcod_cod4::pmove::pm_type::SPECTATOR
    {
        return None;
    }
    let dist = blast.reach(ps.origin)?;
    let pass = [Some(slot as u32), blast.inflictor.map(|i| i.0)];
    let share = body_share(host, cx, brushes, ps, now, blast, mask, pass);
    (share > 0.0).then(|| (blast.damage(dist, share), blast.push(ps.origin)))
}

/// A helicopter's damage and push: one inside the reach, measured to its
/// box (its collision surfaces' bounds at its origin, unturned), takes
/// the falloff whole when a world line from the blast to the box's middle
/// under [`MASK_RADIUS_LOS`] is clear, toward the middle. INFERRED:
/// `CanDamage`'s corner lines and the turned box are left out.
pub(crate) fn heli_reach(
    host: &GameHost,
    brushes: &[Brush4],
    blast: &Blast4,
    id: EntId,
) -> Option<(i32, Vec3)> {
    let c4 = host.cod4();
    let h = c4.helis.iter().find(|h| h.id == id)?;
    let surfs = c4.model_coll.get(&h.model.to_ascii_lowercase())?;
    let (lo, hi) = surfs.iter().fold(
        (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
        |(lo, hi), s| (lo.min(Vec3::from(s.mins)), hi.max(Vec3::from(s.maxs))),
    );
    let (lo, hi) = (h.origin + lo, h.origin + hi);
    let dist = (blast.origin.clamp(lo, hi) - blast.origin).length();
    if dist >= blast.radius {
        return None;
    }
    let mid = (lo + hi) * 0.5;
    if !world_clear(host, brushes, blast.origin, mid, MASK_RADIUS_LOS) {
        return None;
    }
    let damage = (blast.inner - blast.outer) * (1.0 - dist / blast.radius) + blast.outer;
    Some((damage as i32, mid - blast.origin))
}

/// An entity's damage and push (cod4-combat.md 13): inside the reach of
/// its `r.currentOrigin`, the falloff whole when one of `CanDamage`'s
/// five lines to its box ([`entity_damage::blast_box`]) is clear
/// ([`LineScore::FirstClear`]).
pub(crate) fn entity_reach(
    host: &mut GameHost,
    cx: &mut Cx,
    brushes: &[Brush4],
    blast: &Blast4,
    id: EntId,
) -> Option<(i32, Vec3)> {
    let b = entity_damage::blast_box(host, cx, id)?;
    let dist = blast.reach(b.origin)?;
    let pass = [Some(id.0), blast.inflictor.map(|i| i.0)];
    let share = entity_share(host, cx, brushes, &b, blast, pass);
    (share > 0.0).then(|| (blast.damage(dist, share), blast.push(b.origin)))
}

/// `CanDamage` on a client (cod4-combat.md 10.3): the share of lines
/// from the blast under `mask` that reach the middle of his body (half way
/// from the feet to the eye) and the four points 15 to either side of it
/// across the line from the blast, raised and lowered by half the eye's
/// height. `pass` is [`blast_share`]'s.
pub(crate) fn body_share(
    host: &mut GameHost,
    cx: &mut Cx,
    brushes: &[Brush4],
    ps: &PlayerState,
    now: i32,
    blast: &Blast4,
    mask: u32,
    pass: [Option<u32>; 2],
) -> f32 {
    let feet = ps.origin;
    let eye = super::combat::view_origin(ps, now);
    let toward = (blast.origin - feet).with_z(0.0).normalize_or_zero();
    let side = Vec3::new(-toward.y, toward.x, 0.0) * BODY_SIDE;
    let lift = Vec3::Z * ((eye.z - feet.z) * 0.5);
    let points = aim_points((eye + feet) * 0.5, side, lift, BODY_CORNERS);
    blast_share(
        host,
        cx,
        brushes,
        blast,
        points,
        mask,
        LineScore::Thirds,
        pass,
    )
}

/// `CanDamage` on an entity (cod4-combat.md 13): whole when a line from
/// the blast under [`MASK_RADIUS_LOS`] reaches the middle of its box or
/// one of the four points that middle pushed across the line from the
/// blast, sideways and up, by as far as the box reaches along each; else
/// nothing.
fn entity_share(
    host: &mut GameHost,
    cx: &mut Cx,
    brushes: &[Brush4],
    b: &BlastBox,
    blast: &Blast4,
    pass: [Option<u32>; 2],
) -> f32 {
    // The sum kept, halved and stored once (0x80b26ae..0x80b26d5).
    let mid = ((b.lo.as_dvec3() + b.hi.as_dvec3()) * 0.5).as_vec3();
    let toward = (blast.origin - mid).normalize_or_zero();
    let side = Vec3::new(-toward.y, toward.x, 0.0).normalize_or_zero();
    let up = toward.cross(side);
    let half = b.hi - mid;
    let reach = |axis: Vec3| axis * half.dot(axis.abs());
    let points = aim_points(mid, reach(side), reach(up), BOX_CORNERS);
    let score = LineScore::FirstClear;
    blast_share(
        host,
        cx,
        brushes,
        blast,
        points,
        MASK_RADIUS_LOS,
        score,
        pass,
    )
}

/// `CanDamage` (0x80b1f60) over five points: the lines from the blast
/// under `mask` that reach them unblocked, a point outside the cone left
/// untried, scored by `score`. Each line is `SV_TracePassed` with the
/// locational flag (0x80b21f9 into 0x80b3f06): the clip map, the brush
/// entities and the static models, then, by their model's collision, the
/// script models (contents 0x2080), the grenades (0x2100) and the
/// helicopters (0x2080) the mask meets, all but the two `pass` entities
/// (the target and the inflictor, 0x80b21dc..0x80b21ef) and what each
/// threw (cod4-collision.md 3.4.1.5); a model-less script model through
/// the sight test, which stops a line aimed at its origin (3.4.1.6).
pub(crate) fn blast_share(
    host: &mut GameHost,
    cx: &mut Cx,
    brushes: &[Brush4],
    blast: &Blast4,
    points: [Vec3; 5],
    mask: u32,
    score: LineScore,
    pass: [Option<u32>; 2],
) -> f32 {
    let center = blast.origin;
    let in_cone = |p: Vec3| {
        blast.cone == NO_CONE || (p - center).normalize_or_zero().dot(blast.cone_dir) >= blast.cone
    };
    let passed = |n: u32| pass.contains(&Some(n));
    let mut models: Vec<_> = entity_damage::script_model_boxes(host, cx, mask)
        .into_iter()
        .filter(|b| !passed(b.id.0))
        .collect();
    models.extend(
        entity_damage::grenade_boxes(host, mask)
            .into_iter()
            .filter(|(b, owner, _)| !passed(b.id.0) && !owner.is_some_and(passed))
            .map(|(b, _, _)| b),
    );
    let bare: Vec<Vec3> = entity_damage::bare_script_models(host, cx, mask)
        .into_iter()
        .filter(|b| !passed(b.id.0))
        .map(|b| b.origin)
        .collect();
    let skip: Vec<EntId> = pass
        .iter()
        .flatten()
        .filter_map(|&n| host.ents.handle(n))
        .collect();
    let host = &*host;
    let clear = points.into_iter().filter(|&p| in_cone(p)).map(|p| {
        world_clear(host, brushes, center, p, mask)
            && models
                .iter()
                .all(|b| b.trace_surfs(center, p, 1.0, mask).is_none())
            && !bare
                .iter()
                .any(|&at| vcod_cod4::collision::sight_meets_point(center, p, at))
            && super::vehicle::heli_trace(host, center, p, 1.0, &skip, mask).is_none()
    });
    score.of(clear)
}

/// Nothing of the clip map, `brushes` or the static models between `start`
/// and `end` under `mask` (bodies aside), a start in solid blocked:
/// `G_MissileTrace`'s world (`missile::Cod4Level::missile_trace`).
pub(crate) fn world_clear(
    host: &GameHost,
    brushes: &[Brush4],
    start: Vec3,
    end: Vec3,
    mask: u32,
) -> bool {
    let Some(clip) = host.cod4().clip.as_deref() else {
        return true;
    };
    let world = Cod4Clip {
        clip,
        bodies: &[],
        brushes,
    };
    let mask = mask & !vcod_cod4::pmove::CONTENTS_BODY;
    let t = PmWorld::trace(&world, start, end, Vec3::ZERO, Vec3::ZERO, NONE, mask);
    if t.fraction < 1.0 || t.startsolid {
        return false;
    }
    // A point trace meets the static models too (cod4-collision.md 4).
    let mut ct = vcod_common::clipmap::ClipTrace::clear();
    !(clip
        .trace_static_models(start, end, mask, &mut ct)
        .is_some()
        && ct.fraction < 1.0)
}

/// The script's `radiusDamage` walk (cod4-combat.md 10.10): the blast,
/// the victims whose turn has not come, the attacker, the means of death
/// and the weapon (`None` for -1).
#[derive(Clone, Debug)]
pub struct ScriptBlast4 {
    blast: Blast4,
    victims: Vec<Victim>,
    attacker: EntId,
    mod_: String,
    weapon: Option<usize>,
}

/// The `spawn_then` token of a script blast's `CodeCallback_PlayerDamage`.
pub const BLAST4_TOKEN: u32 = u32::MAX - 2;

/// `radiusDamage(origin, range, maxDamage, minDamage [, attacker, meansOfDeath,
/// weapon])`, function and method (0x80bdc12, 0x80c5e32, both into
/// 0x80bdab0): `G_RadiusDamage` with the method's entity as inflictor and
/// `ignore`, the attacker the world unless given, `MOD_EXPLOSIVE` and
/// weapon -1 unless given, no cone, and `setPlayerIgnoreRadiusDamage`'s
/// flag copied into the word the walk reads and zeroed when it ends
/// (0x80bdb34..0x80bdb82). A client's `CodeCallback_PlayerDamage` runs to
/// its first `wait` before the next victim is measured ([`step`]); an
/// entity's notifies wake their waiters once the call returns.
pub(crate) fn radius_damage(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let [Value::Vector(origin), range, max, min, rest @ ..] = args else {
        return Err(ErrorKind::BadType(
            "radiusDamage takes an origin, a range, a max damage and a min damage",
        ));
    };
    let float = |v: &Value| match *v {
        Value::Float(f) => Ok(f),
        Value::Int(i) => Ok(i as f32),
        _ => Err(ErrorKind::BadType("expected a number")),
    };
    let attacker = match rest.first() {
        Some(Value::Entity(e)) => *e,
        Some(Value::Undefined) | None => host.ents.world(cx),
        Some(_) => return Err(ErrorKind::BadType("not an entity")),
    };
    let mod_ = match rest.get(1) {
        Some(Value::String(s)) => cx.resolve(*s).to_string(),
        _ => "MOD_EXPLOSIVE".to_string(),
    };
    // `G_GetWeaponIndexForName` (0x80a2182): 0 for a name not registered.
    let weapon = match rest.get(2) {
        Some(Value::String(s)) => Some(host.cod4().table.index(cx.resolve(*s)).unwrap_or(0)),
        _ => None,
    };
    let inflictor = match recv {
        Some(Target::Entity(e)) => Some(e),
        _ => None,
    };
    let blast = Blast4 {
        origin: Vec3::from(*origin),
        inflictor,
        inner: float(max)?,
        outer: float(min)?,
        radius: float(range)?.max(1.0),
        cone: NO_CONE,
        cone_dir: Vec3::ZERO,
    };
    let by = crate::game::slot::ClientSlot::of_entity(&host.ents, attacker);
    host.blast_noises
        .push((*origin, by.map(crate::game::slot::ClientSlot::index)));
    host.radius_ignore_active = host.ignore_radius_damage;
    let victims = victims(host, &blast, inflictor.map(|i| i.0));
    host.cod4_mut().script_blasts.push(ScriptBlast4 {
        blast,
        victims,
        attacker,
        mod_,
        weapon,
    });
    step(host, cx);
    Ok(Value::Undefined)
}

/// The innermost script walk's next turns, up to the first client the
/// blast reaches, whose damage callback is queued to run before the walk
/// goes on; or, with no victim left, the walk's end.
pub fn step(host: &mut GameHost, cx: &mut Cx) {
    loop {
        let Some(walk) = host.cod4_mut().script_blasts.last_mut() else {
            return;
        };
        if walk.victims.is_empty() {
            host.cod4_mut().script_blasts.pop();
            host.radius_ignore_active = false;
            return;
        }
        let victim = walk.victims.remove(0);
        let walk = walk.clone();
        let brushes = host.cod4().trace_brushes.clone();
        let now = host.level_time_ms;
        let attacker = Value::Entity(walk.attacker);
        match victim {
            Victim::Client(slot) => {
                if host.radius_ignore_active {
                    continue;
                }
                let Some(id) = host.ents.handle(slot as u32) else {
                    continue;
                };
                if !playing(host, cx, id) {
                    continue;
                }
                let Some(ps) = script_state(host, slot) else {
                    continue;
                };
                let b = &walk.blast;
                let Some((damage, push)) =
                    client_reach(host, cx, &brushes, b, slot, &ps, now, MASK_RADIUS_LOS)
                else {
                    continue;
                };
                let args = client_damage_args(host, cx, &walk, damage, push);
                let callback = cx.func_ref(
                    crate::game::script::CALLBACK_SETUP,
                    "CodeCallback_PlayerDamage",
                );
                let args = host.callback_args("CodeCallback_PlayerDamage", args);
                cx.spawn_then(callback, Some(Target::Entity(id)), args, BLAST4_TOKEN);
                return;
            }
            Victim::Heli(id) => {
                let Some((damage, push)) = heli_reach(host, &brushes, &walk.blast, id) else {
                    continue;
                };
                let heavy = walk
                    .weapon
                    .and_then(|w| weapon_def(host, w))
                    .is_some_and(|d| d.proj_explosion == super::vehicle::PROJEXP_HEAVY);
                let point = walk.blast.origin;
                let out = super::vehicle::heli_damage(
                    host,
                    cx,
                    id,
                    attacker,
                    damage,
                    RADIUS_DFLAGS,
                    &walk.mod_,
                    heavy,
                    push,
                    point,
                );
                raise(cx, id, out);
            }
            Victim::Entity(id) => {
                if !host.script_takedamage.contains(&id) {
                    continue;
                }
                let Some((damage, push)) = entity_reach(host, cx, &brushes, &walk.blast, id) else {
                    continue;
                };
                let point = walk.blast.origin;
                let out = entity_damage::entity_damage(
                    host,
                    cx,
                    id,
                    attacker,
                    damage,
                    RADIUS_DFLAGS,
                    &walk.mod_,
                    push,
                    point,
                    ["", "", ""],
                );
                raise(cx, id, out);
            }
        }
    }
}

/// Registered weapon `w`'s def, as its file gives it; none for 0.
fn weapon_def(host: &GameHost, w: usize) -> Option<vcod_cod4::pmove::weapon::WeaponDef> {
    let c4 = host.cod4();
    let d = c4.table.defs.get(w).filter(|_| w != 0)?;
    c4.weapon_files.get(&d.name)?.pm.clone()
}

/// Raises `G_Damage`'s notifies on `id`, in order.
fn raise(cx: &mut Cx, id: EntId, out: Vec<(&'static str, Vec<Value>)>) {
    for (event, args) in out {
        let event = cx.intern_folded(event);
        cx.notify(Target::Entity(id), event, args);
    }
}

/// A client `G_DamageClient` would take: in the game (`sessionstate`
/// "playing").
fn playing(host: &mut GameHost, cx: &mut Cx, id: EntId) -> bool {
    let field = cx.intern_folded("sessionstate");
    match host.get_field(cx, id, field) {
        Value::String(s) => cx.resolve(s) == "playing",
        _ => false,
    }
}

/// A client's playerstate as the script sees it: the level's after his
/// last cmd, at the origin a `setOrigin` this frame moved him to.
fn script_state(host: &GameHost, slot: usize) -> Option<PlayerState> {
    let mut ps = host.cod4().states.get(slot)?.clone()?;
    let moved = host
        .client_sim_ops
        .iter()
        .rev()
        .find_map(|(s, op)| match op {
            SimOp::SetOrigin { origin } if *s == slot => Some(*origin),
            _ => None,
        });
    if let Some(o) = moved {
        ps.origin = Vec3::from(o);
    }
    Some(ps)
}

/// `CodeCallback_PlayerDamage`'s nine arguments for a script blast's
/// victim (`G_DamageClient`, 0x80b14f8): the inflictor (undefined for
/// none), the attacker, the damage times the location multiplier of
/// hitloc `none` (at least 1), the radius flags, the means of death, the
/// weapon, the blast's centre and the push. With weapon -1 the weapon is
/// the inflictor's, else the attacker's: a client's held weapon, any other
/// entity's `s.weapon` (0x80b1625..0x80b16b8).
fn client_damage_args(
    host: &mut GameHost,
    cx: &mut Cx,
    walk: &ScriptBlast4,
    damage: i32,
    push: Vec3,
) -> Vec<Value> {
    let weapon_of = |host: &GameHost, e: EntId| -> usize {
        if let Some(s) = crate::game::slot::ClientSlot::of_entity(&host.ents, e) {
            return host.cod4().clients[s.index()].loadout.weapon;
        }
        let c4 = host.cod4();
        c4.missiles
            .iter()
            .find(|m| m.id == e)
            .map_or(0, |m| m.weapon as usize)
    };
    let weapon = walk
        .weapon
        .unwrap_or_else(|| weapon_of(host, walk.blast.inflictor.unwrap_or(walk.attacker)));
    let def = weapon_def(host, weapon);
    // A bullet weapon's own table, else `mp_lochit_dmgtable`'s 1 for `none`.
    let mult = def
        .as_ref()
        .filter(|d| d.weap_type == 0 && d.weap_class != super::weapons::WEAPCLASS_TURRET)
        .and_then(|d| d.location_damage.first().copied())
        .unwrap_or(1.0);
    let damage = ((f64::from(mult) * f64::from(damage)) as i32).max(1);
    let name = def.map_or_else(|| "none".to_string(), |d| d.name.clone());
    vec![
        walk.blast.inflictor.map_or(Value::Undefined, Value::Entity),
        Value::Entity(walk.attacker),
        Value::Int(damage),
        Value::Int(RADIUS_DFLAGS),
        Value::String(cx.intern_exact(&walk.mod_)),
        Value::String(cx.intern_exact(&name)),
        Value::Vector(walk.blast.origin.to_array()),
        Value::Vector(push.normalize_or_zero().to_array()),
        Value::String(cx.intern_exact("none")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    static PROBE: vcod_common::manifest::ManifestPath =
        vcod_common::manifest_const!("/../cod4/tests/fixtures/gsc/radius_damage");

    /// The `radius_damage` probe's lines as retail 1.7 logged them on
    /// mp_crash (cod4-combat.md 10.10.1).
    const RETAIL: &str = "PROBE radius trace 0 0
PROBE radius phase line
PROBE radius damage line aside 80 worldspawn MOD_EXPLOSIVE 429 6 1530 dir 0 -240 24 names || flags 5
PROBE radius phase car
PROBE radius damage car aside 80 worldspawn MOD_EXPLOSIVE 429 6 1530 dir 0 -240 24 names || flags 5
PROBE radius damage car car 138 worldspawn MOD_EXPLOSIVE 429 6 1530 dir 0 120 -6 names || flags 5
PROBE radius phase method
PROBE radius damage method aside 80 worldspawn MOD_EXPLOSIVE 429 6 1530 dir 0 -240 24 names || flags 5
PROBE radius damage method behind 80 worldspawn MOD_EXPLOSIVE 429 6 1530 dir 0 240 24 names || flags 5
PROBE radius phase args
PROBE radius damage args aside 80 script_model MOD_GRENADE_SPLASH 429 6 1530 dir 0 -240 24 names || flags 5
PROBE radius damage args car 138 script_model MOD_GRENADE_SPLASH 429 6 1530 dir 0 120 -6 names || flags 5
PROBE radius phase order
PROBE radius damage order o2 150 worldspawn MOD_EXPLOSIVE 429 126 1500 dir -100 0 24 names || flags 5
PROBE radius damage order o3 150 worldspawn MOD_EXPLOSIVE 429 126 1500 dir 0 100 24 names || flags 5
PROBE radius damage order o1 150 worldspawn MOD_EXPLOSIVE 429 126 1500 dir 100 0 24 names || flags 5
PROBE radius phase moved
PROBE radius damage moved o2 150 worldspawn MOD_EXPLOSIVE 429 126 1500 dir -100 0 24 names || flags 5
PROBE radius damage moved o1 150 worldspawn MOD_EXPLOSIVE 429 126 1500 dir 0 -100 24 names || flags 5
PROBE radius damage moved o3 150 worldspawn MOD_EXPLOSIVE 429 126 1500 dir 0 100 24 names || flags 5
PROBE radius phase pass
PROBE radius pass past 0 0 0 0 0.499583 1
PROBE radius pass past 0.01 0 0 1 1 0
PROBE radius pass past 0.1 0 0 1 1 0
PROBE radius pass past 0.5 0 0 1 1 0
PROBE radius pass past 0.99 0 0 1 1 0
PROBE radius pass past 1.5 0 0 1 1 0
PROBE radius pass past 0 0 0.5 1 1 0
PROBE radius pass past 0 0 -0.5 1 1 0
PROBE radius pass past -0.5 0 0 1 1 0
PROBE radius pass end 0 0 0 0 0.999167 1
PROBE radius pass end 0 -0.1 0 0 0.999833 1
PROBE radius pass end 0 -0.2 0 0 1 0
PROBE radius pass end 0 -0.5 0 0 1 0
PROBE radius pass end 0.5 0 0 1 1 0
PROBE radius pass end 0 -0.9 0 0 1 0
PROBE radius pass end 0 -0.99 0 0 1 0
PROBE radius pass end 0 -1.01 0 1 1 0
PROBE radius pass end 0 -1.5 0 1 1 0
PROBE radius pass end 0.01 -0.5 0 1 1 0
PROBE radius pass x -0.5 0 1 0
PROBE radius pass z -0.5 0 1 0
PROBE radius pass z+ 0.5 0 1 0
PROBE radius pass diag 0 0.499639 1
PROBE radius pass diag -0.3 0 1 0
PROBE radius pass start 0.5 1 1 0
PROBE radius pass start -0.5 0 0.00249169 1
PROBE radius phase shield
PROBE radius damage shield far 87 worldspawn MOD_EXPLOSIVE 429 -24 1540 dir 0 300 24 names || flags 5
PROBE radius done";

    /// Each phase's lines as the probe's threads print them: the area
    /// list's walk, the last notified resumed first.
    fn by_phase(lines: &[&str]) -> Vec<Vec<String>> {
        let mut out: Vec<Vec<String>> = vec![Vec::new()];
        for l in lines {
            if !l.starts_with("PROBE radius damage") {
                out.push(Vec::new());
            }
            out.last_mut().unwrap().push(l.to_string());
        }
        out
    }

    /// The script's `radiusDamage` on mp_crash as retail ran it: a sedan
    /// script model stops every line to a target past it, and takes the
    /// blast by its physics bounds once open to damage; the method's entity
    /// is passed and not damaged; the world, `MOD_EXPLOSIVE` and the
    /// radius flags unless the call names others; `G_Damage`'s nine
    /// notify arguments with the push unnormalized; the script traces meet a
    /// model-less script model as a point, `bulletTracePassed` along any
    /// line aimed at it (cod4-collision.md 3.4.1.6).
    #[test]
    fn script_radius_damage_reaches_what_retails_reaches() {
        let Some(mut level) = crate::game::cod4::level::probe_level(std::path::Path::new(&*PROBE))
        else {
            return;
        };
        for _ in 0..32 {
            let t = level.level_time();
            level.run_frame(t + 50);
        }
        let ours: Vec<&str> = level
            .rt
            .host
            .game_log
            .iter()
            .filter(|(_, l)| l.starts_with("PROBE radius"))
            .map(|(_, l)| l.trim_end())
            .collect();
        let retail: Vec<&str> = RETAIL.lines().collect();
        assert_eq!(by_phase(&ours), by_phase(&retail), "{}", ours.join("\n"));
    }

    #[test]
    fn a_client_takes_thirds_and_an_entity_its_first_clear_line() {
        let lines = [false, true, false, false, false];
        assert_eq!(LineScore::Thirds.of(lines.into_iter()), 1.0 / 3.0);
        assert_eq!(LineScore::FirstClear.of(lines.into_iter()), 1.0);
        assert_eq!(LineScore::Thirds.of([true; 5].into_iter()), 1.0);
        assert_eq!(LineScore::FirstClear.of([false; 5].into_iter()), 0.0);
        assert_eq!(LineScore::Thirds.of([false; 5].into_iter()), 0.0);
    }
}
