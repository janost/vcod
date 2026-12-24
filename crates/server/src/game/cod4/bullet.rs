//! One CoD4 1.7 round after its end is drawn: `Bullet_FirePenetrate`
//! through walls and bodies by `info/bullet_penetration_mp`'s depths, or
//! `Bullet_FireExtended` with penetration off
//! (docs/research/cod4-combat.md 3.1), and under `sv_clientSideBullets` 0
//! the impacts it raises (cod4-effects.md 12.4). 1.7's calls are at
//! `cod4_lnxded` 0x808a9aa..0x808aefa.

use crate::game::combat::Parties;
use std::collections::HashMap;
use std::rc::Rc;

use glam::Vec3;
use vcod_cod4::pmove::weapon::WeaponDef;

use super::combat::{BULLET_PRIORITY, MASK_SHOT, RIFLE_PRIORITY, bullet_damage, segment_meets_box};
use super::entity_damage::Targets;
use super::level::Cod4Level;

/// `penetrationDepthTable`: a depth per `penetrateType` (none, small,
/// medium, large) and surface type; row 0 and surface 0 stay 0.
pub type PenTable = [[f32; 29]; 4];

/// `perks` bit 5, `specialty_bulletpenetration` (Deep Impact).
pub const PERK_BULLET_PENETRATION: u32 = 0x20;
/// `iDFlags` 8, `level.iDFLAGS_PENETRATION`: a hit past a first surface.
pub const DFLAG_PENETRATION: i32 = 8;
/// The hit's surface flags for a body (flesh, 7).
use vcod_common::clipmap::CONTENTS_BODY;
const SURF_FLESH: u32 = 0x70_0000;
/// `SURF_NOPENETRATE`: such a surface stops a round.
const SURF_NOPENETRATE: u32 = 0x100;
/// A round into the sky raises no impact.
use vcod_common::clipmap::SURF_SKY;
/// `bullet_penetrationMinFxDist`'s default.
const PENETRATION_MIN_FX_DIST: f32 = 30.0;
/// Glass's contents bit: an extended round shoots on through it
/// (`cod4_lnxded` 0x808a8f4, cod4-combat.md 13.2).
const CONTENTS_GLASS: u32 = 0x10;
/// How far past a world surface the next leg starts, along the round
/// (0x3e0a3d71, read at 0x808a901), and how far short of its far side
/// the trace back for a surface's exit begins.
const PAST_SURFACE: f32 = 0.135;
const SHORT_OF_EXIT: f32 = 0.01;
/// The cosine under which a round glancing off a world surface ends.
const GRAZE_COS: f32 = 0.125;
/// The extended round's legs (0x808a893) and the surfaces a penetrating
/// round goes through past its first (0x808acfc), cod4-combat.md 3.1.
const EXTENDED_LEGS: usize = 12;
const SURFACES_PAST_FIRST: usize = 5;

/// A surface's type, bits 20..24 of its flags (`vcod_cod4::sound::SURFACES`
/// by number; 7 is flesh, [`SURF_FLESH`]).
fn surface_type(flags: u32) -> usize {
    ((flags >> 20) & 0x1f) as usize
}

/// `BG_ParsePenetrationDepthTable` over the `BULLET_PEN_TABLE` info
/// string: `small_bark\20\...` for the three types and the 28 named
/// surfaces (`vcod_cod4::sound::SURFACES`). `None` off the wrong header.
pub fn parse_pen_table(text: &str) -> Option<PenTable> {
    let mut parts = text.split('\\');
    if parts.next()?.trim() != "BULLET_PEN_TABLE" {
        return None;
    }
    let mut keys = HashMap::new();
    while let (Some(k), Some(v)) = (parts.next(), parts.next()) {
        keys.insert(k.trim().to_ascii_lowercase(), v.trim());
    }
    let mut t = [[0.0; 29]; 4];
    for (row, kind) in ["small", "medium", "large"].iter().enumerate() {
        for (surf, name) in vcod_cod4::sound::SURFACES.iter().enumerate().skip(1) {
            if let Some(v) = keys.get(&format!("{kind}_{name}")) {
                t[row + 1][surf] = v.parse().unwrap_or(0.0);
            }
        }
    }
    Some(t)
}

/// One leg of a bullet: what passes, where the leg runs and the damage left.
#[derive(Clone, Copy, Debug)]
struct Params {
    /// The entity the next trace passes (a client's is its slot); `None` the world, which passes nothing.
    ignore: Option<u32>,
    orig_start: Vec3,
    start: Vec3,
    end: Vec3,
    dir: Vec3,
    mult: f32,
    shooter: Shooter,
}

/// Who fires a round (`Bullet_Fire`'s first and fourth arguments).
#[derive(Clone, Copy, Debug)]
pub(super) struct Shooter {
    /// The client the damage is charged to: a helicopter's owner.
    pub attacker: usize,
    /// The client whose own body takes nothing from the round and whose
    /// perks and team count; `None` for a helicopter, whose owner is hit
    /// (0x808a007..0x808a00d).
    pub body: Option<usize>,
    /// The entity the server's impacts name: the client's, the turret it
    /// mans (0x808a127..0x808a12c) or the helicopter.
    pub entity: u32,
    /// The inflictor the damage callback is told, a helicopter.
    pub inflictor: Option<vcod_gsc::EntId>,
}

impl Shooter {
    /// `slot`'s own round, or one of the turret `entity` it mans.
    pub fn player(slot: usize, entity: u32) -> Self {
        Shooter {
            attacker: slot,
            body: Some(slot),
            entity,
            inflictor: None,
        }
    }

    /// The helicopter `id`'s round, called in by `owner`.
    pub fn heli(owner: usize, id: vcod_gsc::EntId) -> Self {
        Shooter {
            attacker: owner,
            body: None,
            entity: id.0,
            inflictor: Some(id),
        }
    }

    /// The entity the first leg passes.
    fn pass(&self) -> u32 {
        self.body.map_or(self.entity, |s| s as u32)
    }
}

/// What a leg's trace met.
#[derive(Clone, Debug, Default)]
struct Hit {
    pos: Vec3,
    normal: Vec3,
    surface_flags: u32,
    contents: u32,
    startsolid: bool,
    allsolid: bool,
    client: Option<usize>,
    /// A damageable entity the round met (`entity_damage`).
    entity: Option<vcod_gsc::EntId>,
    /// A helicopter the round met.
    heli: Option<vcod_gsc::EntId>,
    /// The number of whatever entity it met, `None` the world
    /// (`Trace_GetEntityHitId`).
    number: Option<u32>,
    /// On a script model, `G_Damage`'s notify names: the struck
    /// attachment's model and tag (empty for the base model) and the
    /// surface's bone (`partName`); empty elsewhere.
    names: [Rc<str>; 3],
    hitloc: u8,
    depth_surface: usize,
    /// How far along the leg it stopped.
    fraction: f32,
}

impl Cod4Level {
    /// `BG_GetSurfacePenetrationDepth` for `d`, Deep Impact's
    /// `perk_bulletPenetrationMultiplier` on the shooter's perks (a client's
    /// alone, 0x808aa02).
    fn pen_depth(&mut self, by: Shooter, d: &WeaponDef, surface: usize) -> f32 {
        let table = self
            .combat
            .penetration
            .get_or_insert_with(|| {
                let text = self
                    .rt
                    .host
                    .assets
                    .as_ref()?
                    .read("info/bullet_penetration_mp")?;
                let t = parse_pen_table(&String::from_utf8_lossy(&text));
                if t.is_none() {
                    log::warn!("cod4: info/bullet_penetration_mp is no BULLET_PEN_TABLE");
                }
                t.map(Rc::new)
            })
            .clone();
        let depth = match (&table, surface) {
            (Some(t), 1..=28) => t
                .get(d.penetrate_type as usize)
                .map_or(0.0, |row| row[surface]),
            _ => 0.0,
        };
        let perks = by.body.map_or(0, |s| self.rt.host.cod4().clients[s].perks);
        if perks & PERK_BULLET_PENETRATION != 0 {
            let m = crate::game::builtins::cvar::atof(
                self.rt.host.cvars.get("perk_bulletPenetrationMultiplier"),
            );
            depth * if m == 0.0 { 2.0 } else { m }
        } else {
            depth
        }
    }

    /// `Bullet_Trace`: the clip map and the static models under the shot
    /// mask, then every playing body's hit boxes but the passed one's
    /// before the world, the corpses, script models (a model-less one a
    /// point), grenades, brush entities and helicopters; a body reads flesh. `last` fills a surface of
    /// type 0. `ease` steps the bodies' controls (the round's first leg).
    fn bullet_trace(
        &mut self,
        bp: &Params,
        d: &WeaponDef,
        last: usize,
        origins: &HashMap<usize, Vec3>,
        targets: &Targets,
        ease: bool,
    ) -> Option<Hit> {
        let priority = if d.rifle_bullet {
            &RIFLE_PRIORITY
        } else {
            &BULLET_PRIORITY
        };
        let (start, end) = (bp.start, bp.end);
        let mut t = vcod_common::clipmap::ClipTrace::clear();
        if let Some(c) = &self.clip {
            t = c.trace(
                start,
                end,
                Vec3::ZERO,
                Vec3::ZERO,
                MASK_SHOT & !vcod_cod4::pmove::CONTENTS_BODY,
            );
            c.trace_static_models(start, end, MASK_SHOT, &mut t);
        }
        let mut fraction = t.fraction;
        let mut hit = Hit {
            normal: t.normal,
            surface_flags: t.surface_flags,
            contents: t.contents,
            startsolid: t.startsolid,
            allsolid: t.allsolid,
            ..Default::default()
        };
        let mut found = fraction < 1.0 || t.startsolid;
        // The pass entity's owner: its record puts that entity out and
        // whatever shares it (a struck grenade's thrower and his other
        // grenades); 0x80b3fb2 clears the owned-by test, so a shooter's
        // rounds meet his own grenades (cod4-collision.md 3.4.1.4).
        let pass_owner = bp
            .ignore
            .and_then(|n| crate::game::builtins::cod4_trace::owner_num(&self.rt.host, n));
        for slot in 0..self.players.len() {
            if Some(slot as u32) == bp.ignore
                || Some(slot as u32) == pass_owner
                || !self.playing(slot)
            {
                continue;
            }
            let Some(ps) = self.pm_state(slot) else {
                continue;
            };
            let origin = origins.get(&slot).copied().unwrap_or(ps.origin);
            let lo = origin + super::combat::HIT_BROAD_MINS;
            let hi = origin + super::combat::HIT_BROAD_MAXS;
            if !segment_meets_box(start, end, lo, hi, fraction) {
                continue;
            }
            if let Some(h) =
                self.body_trace_eased(slot, origin, start, end, priority, fraction, ease)
                && h.fraction < fraction
            {
                fraction = h.fraction;
                hit = Hit {
                    normal: super::combat::entity_normal(ps.view_angles[1], h.normal),
                    surface_flags: SURF_FLESH,
                    contents: CONTENTS_BODY,
                    // `SV_ClipMoveToEntities` keeps the world's start in
                    // solid.
                    startsolid: t.startsolid || h.start_solid,
                    client: Some(slot),
                    number: Some(slot as u32),
                    hitloc: h.hit_location,
                    ..Default::default()
                };
                found = true;
            }
        }
        // The fresh corpses, by their hit boxes as their anims pose them,
        // flesh as a body is (0x808a04c); none takes damage.
        for c in &targets.corpses {
            if Some(c.number) == bp.ignore {
                continue;
            }
            if let Some(h) = self.corpse_trace(c, start, end, priority, fraction)
                && h.fraction < fraction
            {
                fraction = h.fraction;
                hit = Hit {
                    normal: h.normal,
                    surface_flags: SURF_FLESH,
                    contents: super::combat::CONTENTS_CORPSE_FRESH,
                    startsolid: t.startsolid || h.startsolid,
                    number: Some(c.number),
                    hitloc: h.hitloc,
                    ..Default::default()
                };
                found = true;
            }
        }
        // The script models, open to damage or not, by their models'
        // collision surfaces (`DObjGeomTraceline` on the bind pose), and
        // the brush entities (`CM_TransformedBoxTrace`), each with its
        // surface flags (cod4-combat.md 13.1).
        for b in &targets.boxes {
            if Some(b.id.0) == bp.ignore {
                continue;
            }
            if let Some(m) = b.trace_surfs(start, end, fraction, MASK_SHOT)
                && m.fraction < fraction
            {
                fraction = m.fraction;
                hit = Hit {
                    normal: m.normal,
                    surface_flags: m.surface_flags,
                    // The bit of a script model's 0x2080 the shot mask meets
                    // (cod4-combat.md 13.1).
                    contents: 0x2000,
                    entity: self.takedamage_entity(b.id.0),
                    number: Some(b.id.0),
                    names: [m.model, m.tag, m.part],
                    ..Default::default()
                };
                found = true;
            }
        }
        // A model-less script model, the box arm's point: met only on a
        // line through its origin (cod4-collision.md 3.4.1.6).
        for p in targets.bare.iter().filter(|p| Some(p.id.0) != bp.ignore) {
            if let Some(c) = p.trace(start, end, fraction) {
                fraction = c.fraction;
                hit = Hit {
                    normal: c.normal,
                    contents: p.contents,
                    entity: self.takedamage_entity(p.id.0),
                    number: Some(p.id.0),
                    ..Default::default()
                };
                found = true;
            }
        }
        // The grenades, by their projectile model's collision as the
        // script trace meets them (`entity_damage::grenade_boxes`); a C4
        // `_weapons.gsc` opened to damage takes the round.
        for (b, owner, _) in &targets.grenades {
            if Some(b.id.0) == bp.ignore || owner.is_some_and(|o| Some(o) == pass_owner) {
                continue;
            }
            if let Some(m) = b.trace_surfs(start, end, fraction, MASK_SHOT)
                && m.fraction < fraction
            {
                fraction = m.fraction;
                hit = Hit {
                    normal: m.normal,
                    surface_flags: m.surface_flags,
                    // The bit of a grenade's 0x2100 the shot mask meets.
                    contents: 0x2000,
                    entity: self.takedamage_entity(b.id.0),
                    number: Some(b.id.0),
                    names: [m.model, m.tag, m.part],
                    ..Default::default()
                };
                found = true;
            }
        }
        if let Some(c) = &self.clip {
            for b in self.brushes.iter().filter(|b| Some(b.entity) != bp.ignore) {
                if b.model == 0 || b.model >= c.submodels.len() {
                    continue;
                }
                let q = vcod_common::turretpose::angles_quat(b.angles.to_array());
                let local = |p: Vec3| q.inverse() * (p - b.origin);
                let t = c.trace_model(
                    b.model,
                    local(start),
                    local(end),
                    Vec3::ZERO,
                    Vec3::ZERO,
                    MASK_SHOT,
                );
                if t.fraction < fraction {
                    fraction = t.fraction;
                    hit = Hit {
                        normal: q * t.normal,
                        surface_flags: t.surface_flags,
                        contents: t.contents,
                        startsolid: t.startsolid,
                        allsolid: t.allsolid,
                        entity: self.takedamage_entity(b.entity),
                        number: Some(b.entity),
                        ..Default::default()
                    };
                    found = true;
                }
            }
        }
        // The helicopters, by their posed model's collision (contents 0x2080,
        // cod4-gsc.md 3.2).
        let skip = bp.ignore.and_then(|n| self.rt.host.ents.handle(n));
        if let Some(h) = self.heli_trace(start, end, fraction, skip, MASK_SHOT) {
            fraction = h.fraction;
            hit = Hit {
                normal: h.normal,
                surface_flags: h.surface_flags,
                contents: 0x2000,
                heli: Some(h.id),
                number: Some(h.id.0),
                ..Default::default()
            };
            found = true;
        }
        if !found {
            return None;
        }
        // `start + (end - start) fraction`, rounded once (0x8089fc2..0x8089ff2).
        hit.pos = vcod_common::x87::lerp_stored(start, end, fraction);
        hit.fraction = fraction;
        hit.depth_surface = if hit.surface_flags & SURF_NOPENETRATE != 0 {
            0
        } else {
            match surface_type(hit.surface_flags) {
                0 => last,
                s => s,
            }
        };
        Some(hit)
    }

    /// `Bullet_Process` (0x808a136): the impact when `impact` asks for it
    /// ([`Self::impact_event`], before the damage), then a body hit takes
    /// `Bullet_GetDamage` (the range falloff off the round's first start)
    /// times what is left of the round, truncated; the shooter's own body
    /// takes nothing. Whether the damage callback ran, so that what the round
    /// can meet may have changed.
    fn bullet_process(
        &mut self,
        d: &WeaponDef,
        bp: &Params,
        h: &Hit,
        dflags: i32,
        game_time: i32,
        impact: bool,
    ) -> bool {
        let by = bp.shooter;
        if impact {
            self.impact_event(bp.shooter.entity, d, h, h.normal, 0);
        }
        let damage = bullet_damage(d, h.pos.distance(bp.orig_start));
        let damage = (f64::from(damage) * f64::from(bp.mult)) as i32;
        if h.entity.is_some() || h.heli.is_some() {
            let mod_ = if d.rifle_bullet {
                "MOD_RIFLE_BULLET"
            } else {
                "MOD_PISTOL_BULLET"
            };
            let dflags = dflags | if d.armor_piercing { 2 } else { 0 };
            if let Some(id) = h.heli {
                self.damage_heli(
                    id,
                    Some(by.attacker),
                    d,
                    damage,
                    dflags,
                    mod_,
                    bp.dir,
                    h.pos,
                );
            }
            if let Some(id) = h.entity {
                let names = h.names.each_ref().map(|n| &**n);
                self.damage_entity(
                    id,
                    Some(by.attacker),
                    damage,
                    dflags,
                    mod_,
                    bp.dir,
                    h.pos,
                    names,
                );
            }
            return false;
        }
        let Some(victim) = h.client.filter(|&v| Some(v) != by.body) else {
            return false;
        };
        let who = Parties {
            victim,
            attacker: by.attacker,
        };
        self.damage_client(
            who,
            by.inflictor,
            d,
            damage,
            dflags,
            bp.dir,
            h.pos,
            h.hitloc,
            game_time,
        );
        true
    }

    /// `EV_BULLET_HIT` at `h` under `sv_clientSideBullets` 0 (0x808a05c):
    /// for a leg that stopped short, not on the sky and not on a client,
    /// its position truncated, `dir`'s byte as the parm, `flags` in
    /// `un1`, the surface's type, the shooter and his weapon
    /// (cod4-effects.md 12.4). Under 1 nothing: the clients draw their own.
    /// `shooter` is the round's entity: the client's, or a turret's.
    fn impact_event(&mut self, shooter: u32, d: &WeaponDef, h: &Hit, dir: Vec3, flags: i32) {
        let client_side =
            crate::game::builtins::cvar::atoi(self.rt.host.cvars.get("sv_clientSideBullets")) != 0;
        if client_side || h.fraction >= 1.0 || h.surface_flags & SURF_SKY != 0 || h.client.is_some()
        {
            return;
        }
        let weapon = self.combat.defs.iter().position(|w| w.name == d.name);
        let event = crate::game::temp_entity::TempEntity {
            event: super::combat::ev::BULLET_HIT,
            parm: vcod_common::net::events::dir_to_byte(dir.to_array()),
            surf_type: surface_type(h.surface_flags) as i32,
            other: shooter,
            attacker: 0,
            weapon: weapon.map_or(0, |w| w as i32),
            client_num: 0,
            scale: flags,
            origin: h.pos.to_array(),
            scope: crate::game::temp_entity::Scope::Broadcast,
            quake: None,
            origin2: None,
        };
        self.rt.with_host(|h, cx| h.add_temp_entity(cx, event));
    }

    /// `bullet_penetrationMinFxDist` squared: a contact this close to the
    /// last raises no impact (0x808ac86, 0x808adb4).
    fn min_fx_dist_sq(&self) -> f32 {
        let v = self.rt.host.cvars.get("bullet_penetrationMinFxDist");
        let d = if v.is_empty() {
            PENETRATION_MIN_FX_DIST
        } else {
            crate::game::builtins::cvar::atof(v)
        };
        d * d
    }

    /// One round from `start` toward `end`: `Bullet_FirePenetrate` while
    /// `bullet_penetrationEnabled` and the weapon has a `penetrateType`,
    /// else `Bullet_FireExtended`.
    pub(super) fn bullet_fire_round(
        &mut self,
        shooter: Shooter,
        d: &WeaponDef,
        start: Vec3,
        end: Vec3,
        game_time: i32,
        origins: &HashMap<usize, Vec3>,
    ) {
        let mut bp = Params {
            ignore: Some(shooter.pass()),
            orig_start: start,
            start,
            end,
            dir: round_dir(start, end),
            mult: 1.0,
            shooter,
        };
        let enabled = self.rt.host.cvars.get("bullet_penetrationEnabled") != "0";
        if enabled && d.penetrate_type != 0 {
            self.fire_penetrate(d, &mut bp, game_time, origins);
        } else {
            self.fire_extended(d, &mut bp, game_time, origins);
        }
    }

    /// `Bullet_FireExtended` (penetration off, or a weapon of no
    /// `penetrateType`): each leg damages what it meets; glass lets the
    /// round on past it, and a rifle round goes on through an enemy at
    /// half strength (a teammate stops it without friendly fire). The
    /// shooter's own body passes the round untouched. Anything else ends
    /// it (cod4-combat.md 3.1, 13.2).
    fn fire_extended(
        &mut self,
        d: &WeaponDef,
        bp: &mut Params,
        game_time: i32,
        origins: &HashMap<usize, Vec3>,
    ) {
        let mut targets = Targets::of(self, MASK_SHOT);
        for leg in 0..EXTENDED_LEGS {
            let Some(hit) = self.bullet_trace(bp, d, 0, origins, &targets, leg == 0) else {
                break;
            };
            let stale = self.bullet_process(d, bp, &hit, 0, game_time, true);
            let goes_on = if hit.contents & CONTENTS_GLASS != 0 {
                advance(bp, &hit, PAST_SURFACE)
            } else {
                match hit.client {
                    Some(body) if bp.shooter.body == Some(body) => advance(bp, &hit, 0.0),
                    Some(body) if self.rifle_round_passes(bp.shooter, body, d) => {
                        bp.mult *= 0.5;
                        advance(bp, &hit, 0.0)
                    }
                    _ => false,
                }
            };
            if !goes_on {
                break;
            }
            if stale {
                targets = Targets::of(self, MASK_SHOT);
            }
        }
    }

    /// Whether an extended round of `d` carries on through `body`: rifle
    /// rounds only, and never through a teammate without
    /// `scr_friendlyfire`. A helicopter is on no team (0x80c8c88).
    fn rifle_round_passes(&mut self, by: Shooter, body: usize, d: &WeaponDef) -> bool {
        if !d.rifle_bullet {
            return false;
        }
        let friendly_fire =
            crate::game::builtins::cvar::atoi(self.rt.host.cvars.get("scr_friendlyfire")) != 0;
        friendly_fire || !by.body.is_some_and(|s| self.same_team(s, body))
    }

    /// `OnSameTeam`: both on one team that is not `free`.
    fn same_team(&mut self, a: usize, b: usize) -> bool {
        let ta = self.rt.client_field(a, "sessionteam");
        let tb = self.rt.client_field(b, "sessionteam");
        ta.is_some() && ta.as_deref() != Some("free") && ta == tb
    }

    /// `Bullet_FirePenetrate`: the round damages its first contact, then
    /// goes through up to five more surfaces. Each one costs the round its
    /// thickness over the lesser of the entry's and the exit's depths
    /// (`pen_depth`); a surface of no depth, a glancing hit or a spent
    /// round ends it, and whatever it reaches past a surface takes
    /// `iDFLAGS_PENETRATION` (cod4-combat.md 3.1). An entity the round
    /// struck is passed by the next leg and by the trace back, so a body
    /// or a script model costs only its surface's depth check (13.1).
    fn fire_penetrate(
        &mut self,
        d: &WeaponDef,
        bp: &mut Params,
        game_time: i32,
        origins: &HashMap<usize, Vec3>,
    ) {
        let mut targets = Targets::of(self, MASK_SHOT);
        let Some(mut entry) = self.bullet_trace(bp, d, 0, origins, &targets, true) else {
            return;
        };
        let mut stale = self.bullet_process(d, bp, &entry, 0, game_time, true);
        let near = self.min_fx_dist_sq();
        for _ in 0..SURFACES_PAST_FIRST {
            let entry_depth = self.pen_depth(bp.shooter, d, entry.depth_surface);
            if entry_depth <= 0.0 {
                return;
            }
            let entered_at = entry.pos;
            if !advance(bp, &entry, PAST_SURFACE) {
                return;
            }
            if std::mem::take(&mut stale) {
                targets = Targets::of(self, MASK_SHOT);
            }
            let beyond = self.bullet_trace(bp, d, entry.depth_surface, origins, &targets, false);
            // Where the leg ended: the next contact, or the round's end.
            let next_pos = beyond.as_ref().map_or(bp.end, |n| n.pos);
            // Through the wall when no exit is found, else only if the
            // round is left with something and the wall was not all solid.
            // Each impact past the first needs `near` between it and the
            // last one played: the next contact from the exit (0x808ac86),
            // or with no exit from the entry (0x808adb4).
            let (reaches_beyond, spaced) =
                match self.find_exit(bp, d, entered_at, beyond.as_ref(), origins, &targets) {
                    None => (true, entered_at.distance_squared(next_pos) > near),
                    Some(exit) => {
                        let depth = entry_depth.min(self.pen_depth(bp.shooter, d, exit.surface));
                        if depth <= 0.0 {
                            return;
                        }
                        bp.mult -= exit.thickness / depth;
                        if bp.mult <= 0.0 {
                            return;
                        }
                        let spaced = exit.hit.pos.distance_squared(next_pos) > near;
                        // The exit's impact, `un1` 4, along the round's own
                        // direction (`ebp-0x2c`, 0x808a7b0, 0x808ad29),
                        // unless the round goes on into the sky (0x808acba).
                        let into_sky = beyond
                            .as_ref()
                            .is_some_and(|n| n.surface_flags & SURF_SKY != 0);
                        if !exit.solid && spaced && !into_sky {
                            self.impact_event(bp.shooter.entity, d, &exit.hit, bp.dir, 4);
                        }
                        (!exit.solid, spaced)
                    }
                };
            let Some(next) = beyond else {
                return;
            };
            if reaches_beyond {
                stale = self.bullet_process(d, bp, &next, DFLAG_PENETRATION, game_time, spaced);
            }
            entry = next;
        }
    }

    /// The far side of the surface the round entered at `entered_at`: a
    /// trace back toward the entry, from just short of the next contact
    /// (`beyond`) or from the round's end, stopping 0.01 short of the
    /// entry. `None` when the trace back meets nothing.
    fn find_exit(
        &mut self,
        bp: &Params,
        d: &WeaponDef,
        entered_at: Vec3,
        beyond: Option<&Hit>,
        origins: &HashMap<usize, Vec3>,
        targets: &Targets,
    ) -> Option<Exit> {
        let back = -bp.dir;
        let mut ray = Params {
            dir: back,
            end: entered_at + back * SHORT_OF_EXIT,
            ..*bp
        };
        if let Some(next) = beyond {
            ray.ignore = next.number;
            ray.start = start_past(next.pos, -next.normal, next.number, back, SHORT_OF_EXIT).0;
        } else {
            ray.start = bp.end;
        }
        let last = beyond.map_or(0, |n| n.depth_surface);
        let hit = self.bullet_trace(&ray, d, last, origins, targets, false)?;
        let solid = hit.allsolid || (beyond.is_some_and(|n| n.startsolid) && hit.startsolid);
        let thickness = if solid {
            ray.end.distance(ray.start)
        } else {
            entered_at.distance(hit.pos)
        };
        Some(Exit {
            thickness: thickness.max(1.0),
            surface: hit.depth_surface,
            solid,
            hit,
        })
    }
}

/// A penetrated surface's far side ([`Cod4Level::find_exit`]): how thick
/// it was along the round (at least 1), the exit's depth surface, and
/// whether the trace back ran all in solid (the round does not reach what
/// lies past it).
struct Exit {
    thickness: f32,
    surface: usize,
    solid: bool,
    /// The trace back's contact: the far face.
    hit: Hit,
}

#[cfg(test)]
impl Cod4Level {
    /// One round of the weapon named `weapon` from `start` toward `end`,
    /// fired by `slot` at the level's time with the bodies where they
    /// stand; for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn fire_round_for_test(&mut self, slot: usize, weapon: &str, start: Vec3, end: Vec3) {
        self.sync_defs();
        let d = self
            .combat
            .defs
            .iter()
            .find(|d| d.name == weapon)
            .cloned()
            .unwrap_or_else(|| panic!("no weapon {weapon}"));
        let now = self.level_time();
        let by = Shooter::player(slot, slot as u32);
        self.bullet_fire_round(by, &d, start, end, now, &HashMap::new());
    }

    /// One `Bullet_Trace` leg of `weapon` from `start` to `end` that passes
    /// entity `ignore`, with the bodies where they stand: the fraction and
    /// the number of what it met (`None` the world), `None` for no
    /// contact; for tests. `first` is the round's first leg.
    pub fn round_leg_for_test(
        &mut self,
        weapon: &str,
        (start, end): (Vec3, Vec3),
        ignore: Option<u32>,
        first: bool,
    ) -> Option<(f32, Option<u32>)> {
        self.sync_defs();
        let d = self
            .combat
            .defs
            .iter()
            .find(|d| d.name == weapon)
            .cloned()?;
        let bp = Params {
            ignore,
            orig_start: start,
            start,
            end,
            dir: round_dir(start, end),
            mult: 1.0,
            shooter: Shooter::player(0, 0),
        };
        let targets = Targets::of(self, MASK_SHOT);
        let h = self.bullet_trace(&bp, &d, 0, &HashMap::new(), &targets, first)?;
        Some((h.fraction, h.number))
    }
}

impl Cod4Level {
    /// The clip map alone under the shot mask, for the tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn shot_trace_for_test(&self, start: Vec3, end: Vec3) -> vcod_common::clipmap::ClipTrace {
        let mut t = vcod_common::clipmap::ClipTrace::clear();
        if let Some(c) = &self.clip {
            t = c.trace(
                start,
                end,
                Vec3::ZERO,
                Vec3::ZERO,
                MASK_SHOT & !vcod_cod4::pmove::CONTENTS_BODY,
            );
            c.trace_static_models(start, end, MASK_SHOT, &mut t);
        }
        t
    }
}

/// `Bullet_Endpos`'s direction (`cod4_lnxded` 0x808a654..0x808a6c1): the
/// end less the start, each stored, scaled by one over the length the
/// x87 stack keeps unstored; a zero length leaves it. 1.7 takes the x
/// difference off the end it still holds unstored, which `end` no longer
/// carries.
fn round_dir(start: Vec3, end: Vec3) -> Vec3 {
    let d = (end.as_dvec3() - start.as_dvec3()).as_vec3();
    let len = (end.as_dvec3() - start.as_dvec3()).length();
    let inv = if len > 0.0 { 1.0 / len } else { 1.0 };
    (d.as_dvec3() * inv).as_vec3()
}

/// `BG_AdvanceTrace` (`cod4_lnxded` 0x8060e44): the next leg passes
/// what `h` struck and starts past it ([`start_past`]). False when the
/// round glanced off and ends.
fn advance(bp: &mut Params, h: &Hit, dist: f32) -> bool {
    let (start, goes_on) = start_past(h.pos, h.normal, h.number, bp.dir, dist);
    bp.ignore = h.number;
    bp.start = start;
    goes_on
}

/// Where a leg along `dir` starts after a contact at `at` whose face
/// points along `normal`: off an entity (`struck` names one) at the
/// contact itself, off the world `dist` along `dir` stretched by the
/// cosine to the face. Under [`GRAZE_COS`] the stretch is capped and the
/// round ends (cod4-combat.md 13.1).
fn start_past(at: Vec3, normal: Vec3, struck: Option<u32>, dir: Vec3, dist: f32) -> (Vec3, bool) {
    if struck.is_some() || dist <= 0.0 {
        return (at, true);
    }
    let cos = -normal.dot(dir);
    let grazed = cos < GRAZE_COS;
    let along = if grazed { GRAZE_COS } else { cos };
    (at + dir * (dist / along), !grazed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_reads_its_three_rows() {
        let t = parse_pen_table(
            "BULLET_PEN_TABLE\\small_bark\\20\\medium_brick\\20\\large_paintedmetal\\12",
        )
        .unwrap();
        assert_eq!(t[1][1], 20.0);
        assert_eq!(t[2][2], 20.0);
        assert_eq!(t[3][28], 12.0);
        assert_eq!(t[0][1], 0.0);
    }

    #[test]
    fn a_grazing_hit_ends_the_round() {
        let mut bp = Params {
            ignore: Some(0),
            orig_start: Vec3::ZERO,
            start: Vec3::ZERO,
            end: Vec3::X * 100.0,
            dir: Vec3::X,
            mult: 1.0,
            shooter: Shooter::player(0, 0),
        };
        let h = Hit {
            pos: Vec3::X * 10.0,
            normal: Vec3::new(-0.1, 0.995, 0.0).normalize(),
            ..Default::default()
        };
        assert!(!advance(&mut bp, &h, 0.135));
        let h = Hit {
            normal: -Vec3::X,
            ..h
        };
        assert!(advance(&mut bp, &h, 0.135));
        assert!((bp.start.x - 10.135).abs() < 1e-4);
        assert_eq!(bp.ignore, None);
    }

    /// A round meets a model-less script model as `SV_PointTraceToEntity`'s
    /// box arm does (0x817dd6a): a point at its origin, met on a line
    /// through it, backed off 0.125, and passed 0.5 aside
    /// (cod4-collision.md 3.4.1.6).
    #[test]
    fn a_round_meets_a_bare_script_model_only_through_its_origin() {
        // Open air over the map's middle, clear of the probe's models.
        let start = Vec3::new(429.0, 326.0, 1540.0);
        let end = start + Vec3::new(200.0, 0.0, 0.0);
        for (aside, met) in [(0.0, true), (0.5, false)] {
            let at = start + Vec3::new(100.0, aside, 0.0);
            let Some((mut level, id)) =
                crate::game::cod4::entity_damage::bare_point_level_for_test(at)
            else {
                return;
            };
            let bp = Params {
                ignore: None,
                orig_start: start,
                start,
                end,
                dir: Vec3::X,
                mult: 1.0,
                shooter: Shooter::player(0, 0),
            };
            let targets = Targets::of(&mut level, MASK_SHOT);
            let d = WeaponDef::default();
            let hit = level.bullet_trace(&bp, &d, 0, &HashMap::new(), &targets, false);
            assert_eq!(
                hit.as_ref().and_then(|h| h.number),
                met.then_some(id.0),
                "{aside}"
            );
            if let Some(h) = hit {
                assert_eq!(h.fraction, (100.0 - 0.125) / 200.0);
                assert_eq!(h.entity, Some(id));
            }
        }
    }
}
