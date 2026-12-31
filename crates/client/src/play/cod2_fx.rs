//! The effects a CoD2 connection plays: `play::cod2_events::EventTracker`'s events as
//! `CG_EntityEvent` plays them, `ET_FX` entities on their timers, and the weapons' muzzle flashes
//! and brass on their tags (docs/research/cod2-efx.md 6).

use crate::fx::cod2_tracer;
use crate::fx::registry::{csv_cells, effect_path, fx_tag};
use crate::fx::sim::{FxSystem, Rng, SpawnAt, TagBolt, TagPose};
use crate::play::cod2_events::Event2;
use crate::play::cod2_sound::{PMF_FIRST_PERSON, muzzle_point};
use crate::play::cod2_weapons::LevelWeapons;
use glam::Vec3;
use std::collections::{HashMap, HashSet};
use vcod_cod2::net::events::{self as ev, ET_EVENTS, ET_FX, ET_PLAYER, ET_TURRET};
use vcod_cod2::net::flags::{EF_EXPLOSION_RUNS, EF_TURRET_STANCE};
use vcod_cod2::net::protocol::CS_LAYOUT_118;
use vcod_cod2::net::{ConfigStrings, EntityView, Frame, SnapshotView};
use vcod_cod2::{es, ps};
use vcod_common::asset_source::{Asset, AssetSource};
use vcod_common::clipmap::SURFACE_NAMES;

#[derive(Clone, Debug)]
pub struct FxPlay {
    pub play: Play,
    /// The event or entity that played it, for logs and tests.
    pub why: String,
    /// Off a snapshot's event, which `CG_ProcessSnapshots` plays before `FX_AdjustTime` gives
    /// the effects the frame's time (Mac 0x1d4a50): it starts on the last frame's.
    pub raised: bool,
}

#[derive(Clone, Debug)]
pub enum Play {
    /// `fx/...`, as the effect configstring or table names it.
    Effect { path: String, at: SpawnAt },
    /// `CG_SpawnTracer`, its chance already rolled; `back_ms` its back-date.
    Tracer {
        muzzle: Vec3,
        hit: Vec3,
        back_ms: i32,
    },
    /// `FX_PlayEntityEffect` (Mac 0x60d14): spawned on the tag's pose, its `relative` elements ride
    /// the tag after.
    OnTag {
        path: String,
        bolt: TagBolt,
        pose: TagPose,
    },
    /// `playFxOnTag`: the client finds `tag` on the entity it drew. `from` is what the ranges
    /// measure from.
    OnEntity {
        path: String,
        entity: u32,
        tag: String,
        from: Vec3,
    },
    /// On the view weapon's tag (`weapon` its CS 7 index): the client spawns it once the frame has
    /// placed the gun.
    View {
        path: String,
        tag: ViewTag,
        weapon: i32,
    },
    /// The predicted player entity's flash (`cent + 0x1e2` of `cg + 0x2826c`), held until the
    /// client next places the view weapon.
    ViewFlash,
    /// `CG_PlaySmokeGrenadesAtTime` (Mac 0x1445de): every effect ends, then the smoke grenades
    /// that burn play up to now: each one's place and its age in ms, the oldest first.
    Smokes(Vec<(Vec3, i32)>),
}

/// The effect of every smoke grenade that [`Play::Smokes`] plays (`cgs + 0x22a40`).
const SMOKE_GRENADE: &str = "fx/props/american_smoke_grenade.efx";
/// Its `FX_GetEffectLength` plus one, in ms: one lit longer ago plays no more.
const SMOKE_GRENADE_MS: i32 = 60_001;

/// The weapon tag an effect plays on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewTag {
    /// `tag_flash` (`_s_barrelTags[0]`).
    Flash,
    /// `tag_brass`.
    Brass,
}

impl ViewTag {
    /// The [`TagBolt`] slot a body's or the view weapon's tag rides as:
    /// below the configstring slots `playFxOnTag` names.
    pub fn slot(self) -> i32 {
        match self {
            ViewTag::Flash => -1,
            ViewTag::Brass => -2,
        }
    }
}

/// The bolt entity of the view weapon's DObj, `0x400 + weapon`
/// (`CG_RegisterWeapon`, Mac 0x1d85cc): past every entity number.
pub fn view_bolt(weapon: i32) -> u32 {
    0x400 + weapon.max(0) as u32
}

/// A drawn body's `tag_flash` and `tag_brass` in the world (`FX_GetBoneOrientation`, Mac 0x59230).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BodyTags {
    pub flash: Option<TagPose>,
    pub brass: Option<TagPose>,
}

/// What the frame's draw and dvars hand the effects.
#[derive(Clone, Copy)]
pub struct FxScene<'a> {
    /// Each drawn body's and gun's world `tag_flash`.
    pub muzzles: &'a HashMap<u32, Vec3>,
    pub tags: &'a HashMap<u32, BodyTags>,
    /// `cg_brass`: off, `CG_EjectWeaponBrass` (Mac 0x1d80ba) returns at once.
    pub brass: bool,
}

impl FxPlay {
    fn effect(path: impl Into<String>, at: SpawnAt, why: impl Into<String>) -> FxPlay {
        FxPlay {
            play: Play::Effect {
                path: path.into(),
                at,
            },
            why: why.into(),
            raised: false,
        }
    }

    /// The effect's path; `None` for a tracer.
    #[cfg(test)]
    pub fn path(&self) -> Option<&str> {
        match &self.play {
            Play::Effect { path, .. }
            | Play::OnTag { path, .. }
            | Play::OnEntity { path, .. }
            | Play::View { path, .. } => Some(path),
            Play::Tracer { .. } | Play::ViewFlash | Play::Smokes(_) => None,
        }
    }

    /// When it starts in the frame at `now` that took `dt` seconds.
    pub fn start(&self, now: f64, dt: f32) -> f64 {
        if self.raised {
            now - f64::from(dt)
        } else {
            now
        }
    }

    pub fn spawn(&self, fx: &mut FxSystem, fs: &dyn AssetSource, now: f64, dt: f32) {
        let start = self.start(now, dt);
        match &self.play {
            Play::Effect { path, at } => {
                log::debug!("cod2 fx {path} ({})", self.why);
                fx.spawn(fs, path, *at, start);
            }
            &Play::Tracer {
                muzzle,
                hit,
                back_ms,
            } => fx.spawn_local_tracer(crate::fx::cod2_tracer::COD2, muzzle, hit, now, back_ms),
            Play::OnTag { path, bolt, pose } => {
                log::debug!("cod2 fx {path} on {bolt:?} ({})", self.why);
                fx.spawn_on_tag(fs, path, *bolt, *pose, start);
            }
            Play::Smokes(burning) => {
                fx.clear();
                let mut at = now;
                for &(pos, age) in burning {
                    let lit = now - f64::from(age) / 1000.0;
                    fx.warp(fs, at, lit);
                    fx.spawn(
                        fs,
                        SMOKE_GRENADE,
                        SpawnAt::Directed { pos, dir: Vec3::Z },
                        lit,
                    );
                    at = lit;
                }
                fx.warp(fs, at, now);
            }
            // The client's to place (`Cod2Client::effects`, `Cod2Client::view`).
            Play::OnEntity { .. } | Play::View { .. } | Play::ViewFlash => {}
        }
    }
}

/// `g_TypeName`'s eleven impact kinds (Mac 0x36e7e0), the rows of the
/// impact table.
const IMPACT_KINDS: [&str; 11] = [
    "bullet_small_normal",
    "bullet_small_reflect",
    "bullet_large_normal",
    "bullet_large_reflect",
    "shotgun_normal",
    "shotgun_reflect",
    "bullet_ap_normal",
    "bullet_ap_reflect",
    "grenade_bounce",
    "grenade_explode",
    "rocket_explode",
];
const SMALL: usize = 0;
const LARGE: usize = 2;
const SHOTGUN: usize = 4;
const GRENADE_BOUNCE: usize = 8;
const GRENADE_EXPLODE: usize = 9;
const ROCKET_EXPLODE: usize = 10;

/// The effect per impact kind and surface, `None` for a blank cell (`CG_RegisterImpactEffects`, Mac
/// 0x1e7dde).
#[derive(Clone, Debug, Default)]
pub struct ImpactTable {
    rows: Vec<[Option<String>; 23]>,
}

/// Every `.csv` directly in `fx/`, then in `fx/maps/<map>/`, by name, a later row overriding an
/// earlier (`CG_RegisterImpactEffectsForDir`, Mac 0x1e7a9e). Built through [`Asset::find`],
/// uncached: [`Cod2Fx`] keeps the table.
impl Asset for ImpactTable {
    fn find(src: &dyn AssetSource, map: &str) -> anyhow::Result<Self> {
        let mut t = ImpactTable {
            rows: vec![Default::default(); IMPACT_KINDS.len()],
        };
        let csvs = src.list("fx", ".csv");
        let mut dirs = vec!["fx/".to_string()];
        if !map.is_empty() {
            dirs.push(format!("fx/maps/{map}/"));
        }
        for dir in dirs {
            let mut files: Vec<&String> = csvs
                .iter()
                .filter(|n| n.strip_prefix(&dir).is_some_and(|rest| !rest.contains('/')))
                .collect();
            files.sort();
            for f in files {
                if let Some(b) = src.read(f) {
                    t.read_csv(&vcod_common::text::latin1(&b));
                }
            }
        }
        Ok(t)
    }
}

impl ImpactTable {
    pub fn load(fs: &dyn AssetSource, map: Option<&str>) -> ImpactTable {
        ImpactTable::find(fs, map.unwrap_or("")).unwrap_or_default()
    }

    /// Rows are `kind,surface,effect`; `#` lines and unknown names are skipped.
    pub fn read_csv(&mut self, text: &str) {
        for line in text.lines() {
            let mut cols = csv_cells(line);
            let (Some(kind), Some(surf)) = (cols.next(), cols.next()) else {
                continue;
            };
            let effect = cols.next().unwrap_or("");
            let (Some(k), Some(s)) = (
                IMPACT_KINDS
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(kind)),
                SURFACE_NAMES
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(surf)),
            ) else {
                continue;
            };
            self.rows[k][s] = (!effect.is_empty()).then(|| effect.to_string());
        }
    }

    pub fn get(&self, kind: usize, surface: i32) -> Option<&str> {
        let s = usize::try_from(surface)
            .ok()
            .filter(|&s| s < SURFACE_NAMES.len())?;
        self.rows.get(kind)?[s].as_deref()
    }
}

/// `ByteToDir`: the same 162 normals as CoD1's.
fn byte_to_dir(b: i32) -> Vec3 {
    Vec3::from_array(vcod_common::net::events::byte_to_dir(b))
}

/// `CG_RegisterWeapon`'s (Mac 0x1d85cc) `cg_weapons` slots +0xc0, +0xc4, +0x15c, +0x160 and +0x164.
#[derive(Clone, Debug, Default)]
pub(crate) struct WeaponFx {
    /// `viewFlashEffect`, what a held view flash plays on the gun placed.
    pub(crate) view_flash: Option<String>,
    world_flash: Option<String>,
    shell_eject: Option<String>,
    /// `lastShotEjectEffect`, else the shell eject.
    last_shot_eject: Option<String>,
    explosion: Option<String>,
    trail: Option<String>,
    /// `boltAction`: the brass leaves at `EV_EJECT_BRASS`, not the shot.
    bolt_action: bool,
}

impl WeaponFx {
    pub(crate) fn of(d: &vcod_cod2::weapon::WeaponDef) -> WeaponFx {
        let s = |k: &str| Some(d.str(k).to_string()).filter(|s| !s.is_empty());
        let shell_eject = s("shellEjectEffect");
        WeaponFx {
            view_flash: s("viewFlashEffect"),
            world_flash: s("worldFlashEffect"),
            last_shot_eject: s("lastShotEjectEffect").or_else(|| shell_eject.clone()),
            shell_eject,
            explosion: s("projExplosionEffect"),
            trail: s("projTrailEffect"),
            bolt_action: d.flag("boltAction"),
        }
    }
}

/// Weapon `index`'s effects; none where its file did not load.
fn fx_of(weapons: &LevelWeapons, index: i32) -> WeaponFx {
    weapons
        .get(index)
        .map_or_else(WeaponFx::default, |w| w.fx.clone())
}

/// The `ET_FX` timers and the impact table. A new gamestate starts them over.
#[derive(Default)]
pub struct Cod2Fx {
    /// `cent + 0x210`: the last play of each `ET_FX` entity.
    loops: HashMap<u32, i32>,
    impacts: Option<ImpactTable>,
    /// Bad effect ids already logged.
    warned: HashSet<i32>,
    /// The tracers' `rand()`.
    rng: Option<Rng>,
    /// The last frame's render time, for `cg.frametime`.
    last_ms: Option<i32>,
    /// Entities whose shot flagged a flash no draw has played yet (`cent + 0x1e2`, set by
    /// `CG_FireWeapon`, Mac 0x1d823c).
    flashes: HashSet<u32>,
    /// `cg + 0x2cd14`, as the last frame had it; `None` before the first.
    killcam: Option<bool>,
}

impl Cod2Fx {
    /// `events` are the current snapshot's; the `ET_FX` entities due at the render time are culled
    /// from `view`. Without `fs` the table-driven events play nothing.
    pub fn frame(
        &mut self,
        frame: &Frame,
        events: &[Event2],
        view: Vec3,
        fs: Option<&dyn AssetSource>,
        weapons: &LevelWeapons,
        scene: FxScene,
    ) -> Vec<FxPlay> {
        let cs = frame.configstrings;
        if let Some(fs) = fs
            && self.impacts.is_none()
        {
            self.impacts = Some(ImpactTable::load(fs, cs.map_name()));
        }
        let frametime = self
            .last_ms
            .map_or(0, |l| frame.time_ms.wrapping_sub(l).max(0));
        self.last_ms = Some(frame.time_ms);
        let mut out = Vec::new();
        // `CG_SetNextSnap` (Mac 0x1dee08), `CG_SetInitialSnapshot` (0x1df69e).
        let killcam = frame.snap.ps.in_killcam();
        let smokes = (self.killcam.replace(killcam) != Some(killcam)).then(|| burning(frame));
        for e in events {
            // The replay below has this one's cloud.
            if e.event == ev::EV_CUSTOM_EXPLODE
                && smokes.iter().flatten().any(|(n, ..)| *n == e.entity)
            {
                continue;
            }
            self.event(e, cs, weapons, &mut out);
            self.weapon_fx(e, frame.snap, weapons, scene, &mut out);
            self.tracer(e, frame.snap, scene.muzzles, frametime, &mut out);
        }
        for p in &mut out {
            p.raised = true;
        }
        if let Some(smokes) = smokes {
            let burning = smokes.iter().map(|&(_, pos, age)| (pos, age)).collect();
            out.insert(
                0,
                FxPlay {
                    play: Play::Smokes(burning),
                    why: "the killcam".into(),
                    raised: false,
                },
            );
        }
        // The events run before the frame adds its bodies, so a drawn
        // shooter flashes in his event's frame.
        self.held_flashes(frame.snap, weapons, scene, &mut out);
        for e in &frame.snap.entities {
            if e.etype == ET_FX {
                self.looped(e, frame, view, &mut out);
            }
        }
        out
    }

    /// Every effect a level registers at its gamestate, in order: `CG_RegisterGraphics` (Mac
    /// 0x14374a) with `CG_RegisterWeapon` (0x1d85cc) for each CS 7 weapon, then the configstring
    /// effects up to the first empty one, then the impact tables.
    pub fn level_effects(
        &mut self,
        cs: &ConfigStrings,
        weapons: &LevelWeapons,
        fs: &dyn AssetSource,
    ) -> Vec<String> {
        let mut out = vec!["fx/misc/missing_fx.efx".to_string()];
        for index in 1.. {
            if cs.weapon_name(index).is_none() {
                break;
            }
            let Some(w) = weapons.get(index).map(|w| &w.fx) else {
                continue;
            };
            out.extend(
                [
                    &w.view_flash,
                    &w.world_flash,
                    &w.shell_eject,
                    &w.last_shot_eject,
                    &w.explosion,
                    &w.trail,
                ]
                .into_iter()
                .flatten()
                .cloned(),
            );
        }
        out.extend((1..64).map_while(|id| cs.effect(id)).map(str::to_string));
        out.push(SMOKE_GRENADE.into());
        let impacts = self
            .impacts
            .get_or_insert_with(|| ImpactTable::load(fs, cs.map_name()));
        out.extend(impacts.rows.iter().flatten().flatten().cloned());
        out.push("fx/impacts/flesh_hit_noblood.efx".into());
        out
    }

    /// `CG_FireWeapon` (Mac 0x1d823c, cod2-efx.md 6.8) flags the shooter's flash, which plays when
    /// the gun is next added; a turret's plays at once. Brass follows unless the weapon is
    /// `boltAction`.
    fn weapon_fx(
        &mut self,
        e: &Event2,
        snap: &SnapshotView,
        weapons: &LevelWeapons,
        scene: FxScene,
        out: &mut Vec<FxPlay>,
    ) {
        let calls = match e.event {
            ev::EV_FIRE_WEAPON
            | ev::EV_FIRE_WEAPONB
            | ev::EV_FIRE_WEAPON_LASTSHOT
            | ev::EV_FIRE_WEAPON_MG42 => 1,
            ev::EV_FIRE_QUADBARREL_1 | ev::EV_FIRE_QUADBARREL_2 => 2,
            ev::EV_EJECT_BRASS => {
                self.brass(e, snap, weapons, scene, out);
                return;
            }
            _ => return,
        };
        if e.weapon == 0 {
            return;
        }
        let why = ev::event_name(e.event).unwrap_or("?");
        if e.etype == ET_TURRET {
            let w = fx_of(weapons, e.weapon);
            let manned = snap.ps.eflags & EF_TURRET_STANCE != 0
                && snap.ps.raw.i32_at(ps!("viewlocked_entNum")) == e.entity as i32;
            let path = if manned { w.view_flash } else { w.world_flash };
            if let Some(path) = path
                && let Some(pose) = scene.tags.get(&e.entity).and_then(|t| t.flash)
            {
                out.push(FxPlay {
                    play: Play::OnTag {
                        path,
                        bolt: TagBolt {
                            entity: e.entity,
                            slot: ViewTag::Flash.slot(),
                        },
                        pose,
                    },
                    why: why.into(),
                    raised: false,
                });
            }
        } else if e.etype == ET_PLAYER {
            if e.from_ps {
                out.push(FxPlay {
                    play: Play::ViewFlash,
                    why: why.into(),
                    raised: false,
                });
            } else {
                self.flashes.insert(e.entity);
            }
        }
        if !fx_of(weapons, e.weapon).bolt_action {
            for _ in 0..calls {
                self.brass(e, snap, weapons, scene, out);
            }
        }
    }

    /// `CG_AddPlayerWeapon`'s world arm (Mac 0x1d9c8e): a body drawn armed plays its held flash on
    /// its `tag_flash`. One not drawn holds it to its next draw, a gunner to his dismount.
    fn held_flashes(
        &mut self,
        snap: &SnapshotView,
        weapons: &LevelWeapons,
        scene: FxScene,
        out: &mut Vec<FxPlay>,
    ) {
        let mut due: Vec<(u32, i32)> = self
            .flashes
            .iter()
            .filter_map(|&n| {
                let e = snap.entity(n)?;
                let drawn =
                    e.etype == ET_PLAYER && scene.tags.contains_key(&n) && !first_person(snap, n);
                (drawn && e.weapon > 0 && e.eflags & EF_TURRET_STANCE == 0).then_some((n, e.weapon))
            })
            .collect();
        due.sort_unstable();
        for (n, weapon) in due {
            self.flashes.remove(&n);
            let pose = scene.tags.get(&n).and_then(|t| t.flash);
            if let (Some(path), Some(pose)) = (fx_of(weapons, weapon).world_flash, pose) {
                out.push(FxPlay {
                    play: Play::OnTag {
                        path,
                        bolt: TagBolt {
                            entity: n,
                            slot: ViewTag::Flash.slot(),
                        },
                        pose,
                    },
                    why: format!("entity {n}'s flash flag"),
                    raised: false,
                });
            }
        }
    }

    /// `CG_EjectWeaponBrass` (Mac 0x1d80ba), under `cg_brass`: the last-shot eject on
    /// `EV_FIRE_WEAPON_LASTSHOT`, else the shell eject. A temp event ejects none.
    fn brass(
        &mut self,
        e: &Event2,
        snap: &SnapshotView,
        weapons: &LevelWeapons,
        scene: FxScene,
        out: &mut Vec<FxPlay>,
    ) {
        if !scene.brass || e.etype >= ET_EVENTS || e.weapon == 0 {
            return;
        }
        let w = fx_of(weapons, e.weapon);
        let path = match e.event {
            ev::EV_FIRE_WEAPON_LASTSHOT => w.last_shot_eject,
            _ => w.shell_eject,
        };
        let Some(path) = path else {
            return;
        };
        let why = ev::event_name(e.event).unwrap_or("?").to_string();
        let play = if first_person(snap, e.entity) {
            Play::View {
                path,
                tag: ViewTag::Brass,
                weapon: e.weapon,
            }
        } else {
            let Some(pose) = scene.tags.get(&e.entity).and_then(|t| t.brass) else {
                return;
            };
            Play::OnTag {
                path,
                bolt: TagBolt {
                    entity: e.entity,
                    slot: ViewTag::Brass.slot(),
                },
                pose,
            }
        };
        out.push(FxPlay {
            play,
            why,
            raised: false,
        });
    }

    /// `CG_EntityEvent`'s effect arms (Mac 0x1e4650).
    fn event(
        &mut self,
        e: &Event2,
        cs: &ConfigStrings,
        weapons: &LevelWeapons,
        out: &mut Vec<FxPlay>,
    ) {
        let surf = e.surf;
        let why = ev::event_name(e.event).unwrap_or("?").to_string();
        let mut play = |path: &str, at: SpawnAt| out.push(FxPlay::effect(path, at, why.clone()));
        let pos = e.pos;
        let normal = byte_to_dir(e.parm);
        let impacts = self.impacts.as_ref();
        let row = |kind: usize| impacts.and_then(|t| t.get(kind, surf).map(String::from));
        match e.event {
            // The normal effect along the surface normal, the reflect
            // effect along `es.scale`'s direction (cod2-efx.md 6.2).
            ev::EV_SHOTGUN_HIT | ev::EV_BULLET_HIT_SMALL | ev::EV_BULLET_HIT_LARGE => {
                let kind = match e.event {
                    ev::EV_BULLET_HIT_SMALL => SMALL,
                    ev::EV_BULLET_HIT_LARGE => LARGE,
                    _ => SHOTGUN,
                };
                let reflect = byte_to_dir(e.scale);
                if let Some(p) = row(kind) {
                    play(&p, SpawnAt::Directed { pos, dir: normal });
                }
                if let Some(p) = row(kind + 1) {
                    play(&p, SpawnAt::Directed { pos, dir: reflect });
                }
            }
            ev::EV_GRENADE_BOUNCE => {
                if let Some(p) = row(GRENADE_BOUNCE) {
                    play(&p, SpawnAt::Directed { pos, dir: normal });
                }
            }
            ev::EV_GRENADE_EXPLODE
            | ev::EV_ROCKET_EXPLODE
            | ev::EV_ROCKET_EXPLODE_NOMARKS
            | ev::EV_CUSTOM_EXPLODE => {
                let kind = match e.event {
                    ev::EV_GRENADE_EXPLODE => Some(GRENADE_EXPLODE),
                    ev::EV_CUSTOM_EXPLODE => None,
                    _ => Some(ROCKET_EXPLODE),
                };
                if let Some(p) = kind.and_then(row) {
                    play(&p, SpawnAt::Directed { pos, dir: normal });
                }
                // The weapon's own explosion on top.
                let w = fx_of(weapons, e.weapon);
                if let Some(p) = w.explosion {
                    out.push(FxPlay::effect(
                        p,
                        SpawnAt::Directed { pos, dir: normal },
                        ev::event_name(e.event).unwrap_or("?"),
                    ));
                }
            }
            // The default surface's grenade explosion, straight up.
            ev::EV_GRENADE_SUICIDE => {
                if let Some(p) = impacts.and_then(|t| t.get(GRENADE_EXPLODE, 0)) {
                    play(p, SpawnAt::Directed { pos, dir: Vec3::Z });
                }
            }
            // `es.eventParm` is the effect id, the entity's angles its
            // forward and up.
            ev::EV_PLAY_FX => match cs.effect(e.parm) {
                Some(p) if (1..64).contains(&e.parm) => {
                    let (fwd, _, up) = angle_vectors(e.angles);
                    play(p, facing(pos, fwd, up));
                }
                _ => self.bad_id(e.parm),
            },
            ev::EV_PLAY_FX_ON_TAG => {
                let named = fx_tag(cs.all(), &CS_LAYOUT_118, e.parm)
                    .and_then(|(id, tag)| Some((effect_path(cs.all(), &CS_LAYOUT_118, id)?, tag)));
                if let Some((path, tag)) = named {
                    let play = Play::OnEntity {
                        path: path.into(),
                        entity: e.entity,
                        tag: tag.into(),
                        from: pos,
                    };
                    out.push(FxPlay {
                        play,
                        why,
                        raised: false,
                    });
                }
            }
            _ => {}
        }
    }

    /// `CG_BulletHitEvent` (Mac 0x1db1f4) and `CG_BulletHitClientEvent` (0x1d9b78): from the
    /// shooter's muzzle to the hit with `cg_tracerchance`, never for the first-person body's own
    /// rounds (cod2-efx.md 6.7).
    fn tracer(
        &mut self,
        e: &Event2,
        snap: &SnapshotView,
        muzzles: &HashMap<u32, Vec3>,
        frametime: i32,
        out: &mut Vec<FxPlay>,
    ) {
        if !matches!(
            e.event,
            ev::EV_SHOTGUN_HIT
                | ev::EV_BULLET_HIT_SMALL
                | ev::EV_BULLET_HIT_LARGE
                | ev::EV_BULLET_HIT_CLIENT_SMALL
                | ev::EV_BULLET_HIT_CLIENT_LARGE
        ) || cod2_tracer::CHANCE <= 0.0
        {
            return;
        }
        let shooter = e.other_entity;
        // A turret round's world impact names the gun, so its tracer leaves the barrel and the
        // gunner sees his own (cod2-turrets.md 12).
        let muzzle = u32::try_from(shooter)
            .ok()
            .and_then(|n| muzzles.get(&n).copied())
            .or_else(|| muzzle_point(snap, shooter, Vec3::ZERO));
        let Some(muzzle) = muzzle else {
            return;
        };
        if snap.ps.pm_flags & PMF_FIRST_PERSON != 0 && shooter == snap.ps.client_num {
            return;
        }
        let rng = self.rng.get_or_insert_with(|| Rng::new(0x7261_6365));
        if rng.next_f32() >= cod2_tracer::CHANCE {
            return;
        }
        // `(rand() % cg.frametime) / 2`.
        let back_ms = match frametime {
            0 => 0,
            ft => (rng.next_u64() % ft as u64) as i32 / 2,
        };
        out.push(FxPlay {
            play: Play::Tracer {
                muzzle,
                hit: e.pos,
                back_ms,
            },
            why: ev::event_name(e.event).unwrap_or("?").into(),
            raised: false,
        });
    }

    fn bad_id(&mut self, id: i32) {
        if self.warned.insert(id) {
            log::warn!("cod2: CG_PlayFx called with invalid effect id {id}");
        }
    }

    /// `CG_ProcessEntity`'s `ET_FX` arm (Mac 0x164bd4).
    fn looped(&mut self, e: &EntityView, frame: &Frame, view: Vec3, out: &mut Vec<FxPlay>) {
        let raw = &e.raw;
        let time = frame.time_ms;
        let period = raw.f32_at(es!(3 "angles2")[1]) as i32;
        let last = self.loops.entry(e.number).or_insert(0);
        if time < *last {
            *last = time;
        } else {
            let since = time.wrapping_sub(*last);
            if since < period {
                return;
            }
            if period > 0 {
                *last += since / period * period;
            } else {
                *last = time;
            }
        }
        let origin = frame.entity_origin(e);
        let cull = raw.f32_at(es!(3 "angles2")[0]);
        if cull != 0.0 && origin.distance_squared(view) >= cull * cull {
            return;
        }
        let id = raw.i32_at(es!("scale"));
        let Some(path) = cs_effect(frame.configstrings, id) else {
            self.bad_id(id);
            return;
        };
        let fwd = Vec3::new(
            raw.f32_at(es!(3 "origin2")[0]),
            raw.f32_at(es!(3 "origin2")[1]),
            raw.f32_at(es!(3 "origin2")[2]),
        );
        let up = raw.i32_at(es!("eventParm"));
        let at = if fwd.length_squared() == 0.0 {
            SpawnAt::Point { pos: origin }
        } else if up == 0 {
            SpawnAt::Directed {
                pos: origin,
                dir: fwd,
            }
        } else {
            // The up made square to the forward.
            let u = byte_to_dir(up);
            let u = (u - fwd * u.dot(fwd)).normalize_or_zero();
            facing(origin, fwd, u)
        };
        out.push(FxPlay::effect(path, at, format!("ET_FX {}", e.number)));
    }
}

/// The entities whose [`EF_EXPLOSION_RUNS`] cloud stands: the number, place and age in ms, the
/// oldest first.
fn burning(frame: &Frame) -> Vec<(u32, Vec3, i32)> {
    let now = frame.time_ms;
    let mut out: Vec<_> = (frame.snap.entities.iter())
        .filter(|e| e.eflags & EF_EXPLOSION_RUNS != 0)
        .map(|e| {
            let age = now.wrapping_sub(e.raw.i32_at(es!("time")));
            (e.number, e.pos.base, age)
        })
        .filter(|(_, _, age)| (0..=SMOKE_GRENADE_MS).contains(age))
        .collect();
    out.sort_by_key(|&(_, _, age)| std::cmp::Reverse(age));
    out
}

/// `FxScheduler::PlayEffect` with a forward and an up (Mac 0x6178e, `CoD2MP_s.exe` 0x4995c0): the
/// second axis points right.
fn facing(pos: Vec3, fwd: Vec3, up: Vec3) -> SpawnAt {
    let axis = [fwd, fwd.cross(up), up];
    SpawnAt::Oriented { pos, axis }
}

/// The playerstate's first-person body (`pm_flags` 0xc00000), whose gun is the view weapon.
pub(crate) fn first_person(snap: &SnapshotView, entity: u32) -> bool {
    snap.ps.pm_flags & PMF_FIRST_PERSON != 0 && entity == snap.ps.client_num as u32
}

fn cs_effect(cs: &ConfigStrings, id: i32) -> Option<&str> {
    (1..64).contains(&id).then(|| cs.effect(id)).flatten()
}

/// `AngleVectors`: forward, right, up of (pitch, yaw, roll) degrees.
fn angle_vectors(a: Vec3) -> (Vec3, Vec3, Vec3) {
    let (sp, cp) = a.x.to_radians().sin_cos();
    let (sy, cy) = a.y.to_radians().sin_cos();
    let (sr, cr) = a.z.to_radians().sin_cos();
    let fwd = Vec3::new(cp * cy, cp * sy, -sp);
    let right = Vec3::new(-sr * sp * cy + cr * sy, -sr * sp * sy - cr * cy, -sr * cp);
    let up = Vec3::new(cr * sp * cy + sr * sy, cr * sp * sy - sr * cy, cr * cp);
    (fwd, right, up)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::play::cod2_events::EventTracker;
    use crate::play::cod2_weapons::tests::{cs_weapons, level};
    use std::collections::BTreeMap;
    use vcod_cod2::net::capture::{Capture, Dir};
    use vcod_cod2::net::oob::{self, Reply};
    use vcod_cod2::net::{Client, NetView};
    use vcod_common::net::Msec;
    use vcod_common::pk3::Pk3Fs;

    const FIXTURE: &[u8] = include_bytes!("../../../cod2/tests/fixtures/mp_toujane-spectate.bin");

    /// `CG_RegisterGraphics` (Mac 0x14374a): the order CoD2's effects draw by.
    #[test]
    fn a_level_registers_its_weapons_then_the_scripts_then_the_impacts() {
        let mut fs = Pk3Fs::empty();
        let mut file = |name: &str, keys: &str| {
            let text = format!("Particle\n{{\n\tlife 100\n{keys}\n}}\n");
            fs.overlay(&format!("fx/{name}.efx"), text.into_bytes());
        };
        let shader = |s: &str| format!("\tshaders\n\t[\n\t\t{s}\n\t]");
        let chain = format!("{}\n\temitfx\n\t[\n\t\tfx/chained\n\t]", shader("flash"));
        file("flash", &chain);
        for name in ["chained", "script", "impact"] {
            file(name, &shader(name));
        }
        fs.overlay("fx/a.csv", b"grenade_explode,dirt,fx/impact.efx\n".to_vec());
        let weapons = level(&[("a_mp", "\\viewFlashEffect\\fx/flash.efx")]);
        let mut cs = cs_weapons("a_mp");
        cs.apply_command(b"d 847 fx/script.efx");
        let paths = Cod2Fx::default().level_effects(&cs, &weapons, &fs);
        let built = crate::fx::sim::FxSystem::new().preload(&fs, paths.iter().map(String::as_str));
        assert_eq!(built.order, ["flash", "chained", "script", "impact"]);
    }

    /// The retail spectator session (crates/cod2/tests/replay.rs): every effect played and every
    /// event raised.
    fn replay() -> (Vec<FxPlay>, Vec<Event2>) {
        let cap = Capture::decode(FIXTURE).unwrap();
        let (mut challenge, mut client) = (None, None);
        let mut view = NetView::default();
        let mut tracker = EventTracker::default();
        let mut fx = Cod2Fx::default();
        let mut plays = Vec::new();
        let mut events = Vec::new();
        for (dir, p) in &cap.packets {
            if let Some(pl) = oob::payload(p) {
                match (dir, oob::parse_reply(pl)) {
                    (Dir::FromServer, Reply::Challenge(c)) => challenge = Some(c),
                    (Dir::ToServer, _) => {
                        let text = vcod_common::text::latin1(pl);
                        if let Some(q) = text.strip_prefix("connect \"").and_then(|ui| {
                            oob::info_value_for_key(ui.trim_end_matches('"'), "qport")
                        }) {
                            client = Some(Client::new(q.parse().unwrap(), challenge.unwrap()));
                        }
                    }
                    _ => {}
                }
                continue;
            }
            let (Dir::FromServer, Some(c)) = (dir, client.as_mut()) else {
                continue;
            };
            let Some(parsed) = c.receive(p).unwrap() else {
                continue;
            };
            view.update(&c.parser, &parsed);
            if parsed.snapshot.is_none() {
                continue;
            }
            let Some(snap) = &view.snap else {
                continue;
            };
            // The cgame's current snapshot is the older of the two.
            let cur = view.prev.as_ref().unwrap_or(snap);
            let new = tracker.transition(cur);
            let f = view.frame(snap.server_time.raw()).unwrap();
            let eye = Vec3::from(f.eye());
            let none = HashMap::new();
            let scene = FxScene {
                muzzles: &none,
                tags: &HashMap::new(),
                brass: true,
            };
            plays.extend(fx.frame(&f, &new, eye, None, &LevelWeapons::default(), scene));
            events.extend(new);
        }
        (plays, events)
    }

    #[test]
    fn the_spectate_capture_plays_its_looped_effects() {
        let (plays, events) = replay();
        // The capture's one event is no effect's.
        let names: Vec<_> = events.iter().map(|e| (e.entity, e.event)).collect();
        assert_eq!(names, [(0, ev::EV_FOOTSTEP_RUN + 6)]);
        let mut by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for p in plays.iter().filter(|p| p.path().is_some()) {
            by.entry(p.why.as_str())
                .or_default()
                .push(p.path().unwrap());
        }
        for (why, paths) in &by {
            println!("{why}: {paths:?}");
        }
        // mp_toujane's 19 `playLoopedFx` entities each play on first sight.
        let loops: Vec<_> = by.keys().filter(|w| w.starts_with("ET_FX ")).collect();
        assert_eq!(loops.len(), 19, "{loops:?}");
        // And again on their periods across the 23 snapshots.
        assert!(loops.iter().all(|w| by[*w].len() >= 2));
        let mut paths = plays.iter().filter_map(FxPlay::path);
        assert!(paths.all(|p| p.starts_with("fx/")));
    }

    #[test]
    fn a_looped_effect_stands_a_clock_that_jumps() {
        let mut e = vcod_cod2::net::EntityState2::null(70);
        e.f[es!(3 "angles2")[1]] = 100.0f32.to_bits();
        let e = EntityView::new(&e);
        let snap = SnapshotView {
            server_time: Msec::ZERO,
            message_num: 1,
            snap_flags: 0,
            ps: vcod_cod2::net::PlayerView::new(&Default::default(), 0),
            entities: Vec::new(),
            clients: Vec::new(),
        };
        let mut fx = Cod2Fx::default();
        let mut last = |time_ms: i32| {
            let f = Frame {
                snap: &snap,
                prev: None,
                time_ms,
                frac: 0.0,
                configstrings: &ConfigStrings::default(),
            };
            fx.looped(&e, &f, Vec3::ZERO, &mut Vec::new());
            fx.loops[&70]
        };
        assert_eq!([-60, i32::MAX, 40].map(&mut last), [-60, -60, 40]);
    }

    /// `CG_SetNextSnap` (Mac 0x1dee08): the first snapshot, the killcam's start and its end leave
    /// of all effects a burning smoke grenade's, as far along as it is.
    #[test]
    fn the_killcam_ends_every_effect_but_a_burning_smoke_grenades() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let smoke_at = Vec3::new(300.0, 0.0, 0.0);
        let snap = |t: i32, back: i32, smoke: bool| {
            let mut ps = vcod_cod2::net::PlayerState2::default();
            ps.f[ps!("deltaTime")] = back as u32;
            let mut e = vcod_cod2::net::EntityState2::null(70);
            e.f[es!("eFlags")] = EF_EXPLOSION_RUNS as u32;
            e.f[es!("time")] = 2000;
            e.f[es!("time2")] = 62_001;
            e.f[es!("eventSequence")] = 1;
            e.f[es!(4 "events")[0]] = ev::EV_CUSTOM_EXPLODE as u32;
            e.f[es!(3 "pos.trBase")[0]] = smoke_at.x.to_bits();
            SnapshotView {
                server_time: Msec::from_raw(t),
                message_num: t,
                snap_flags: 0,
                ps: vcod_cod2::net::PlayerView::new(&ps, 0),
                entities: smoke.then(|| EntityView::new(&e)).into_iter().collect(),
                clients: Vec::new(),
            }
        };
        let cs = ConfigStrings::default();
        let (mut tracker, mut cod2_fx) = (EventTracker::default(), Cod2Fx::default());
        let mut fx = FxSystem::new();
        let none = HashMap::new();
        let scene = FxScene {
            muzzles: &none,
            tags: &HashMap::new(),
            brass: true,
        };
        let mut frame = |fx: &mut FxSystem, t: i32, back: i32, smoke: bool| {
            let snap = snap(t, back, smoke);
            let f = Frame {
                snap: &snap,
                prev: None,
                time_ms: t,
                frac: 0.0,
                configstrings: &cs,
            };
            let events = tracker.transition(&snap);
            let weapons = LevelWeapons::default();
            let plays = cod2_fx.frame(&f, &events, Vec3::ZERO, Some(&fs), &weapons, scene);
            for p in &plays {
                p.spawn(fx, &fs, f64::from(t) / 1000.0, 0.05);
            }
            plays.len()
        };
        let plume = "fx/smoke/smoke_plumeBG_toujane.efx";
        assert_eq!(frame(&mut fx, 11_000, 0, false), 1, "the first snapshot");
        for t in 0..20 {
            let now = 11.0 + f64::from(t) * 0.05;
            fx.spawn(&fs, plume, SpawnAt::Point { pos: Vec3::ZERO }, now);
            fx.step(0.05, now, None);
        }
        assert_eq!(frame(&mut fx, 12_000, 0, false), 0, "no killcam");
        assert_eq!(fx.counts().0, 20, "the plume stands");
        // 40 of the mist, 45 of the fill, 7 to 12 of the core and the grenade itself
        for (what, t, back) in [("start", 13_000, 9000), ("end", 20_000, 0)] {
            assert_eq!(frame(&mut fx, t, back, true), 1, "{what}: one play");
            let left = fx.counts().0;
            assert!((93..=98).contains(&left), "{what}: {left} elements");
            let at: Vec<Vec3> = fx
                .models(f64::from(t) / 1000.0)
                .iter()
                .map(|m| m.origin)
                .collect();
            assert_eq!(at, [smoke_at], "{what}");
        }
        assert_eq!(frame(&mut fx, 63_000, 9000, true), 1);
        assert_eq!(fx.counts().0, 0, "burnt out");
        // a server's `es.time` ages the cloud no further
        assert_eq!(frame(&mut fx, i32::MAX, 0, true), 1);
        assert_eq!(fx.counts().0, 0, "lit 24 days ago");
    }

    #[test]
    fn a_bullet_hit_plays_its_table_row() {
        let mut fx = Cod2Fx::default();
        let mut t = ImpactTable {
            rows: vec![Default::default(); IMPACT_KINDS.len()],
        };
        t.read_csv(
            "# a comment,,\nbullet_small_normal,concrete,fx/impacts/small_concrete.efx\n\
             bullet_small_reflect,concrete,\nbullet_large_normal,concrete,fx/impacts/large.efx\n",
        );
        fx.impacts = Some(t);
        let e = Event2 {
            entity: 70,
            event: ev::EV_BULLET_HIT_SMALL,
            parm: 5,
            etype: ev::ET_EVENTS + ev::EV_BULLET_HIT_SMALL,
            eflags: 0,
            weapon: 0,
            surf: 5,
            other_entity: 0,
            time: 0,
            scale: 0,
            angles2: [0.0; 2],
            pos: Vec3::new(1.0, 2.0, 3.0),
            angles: Vec3::ZERO,
            from_ps: false,
        };
        let cs = ConfigStrings::default();
        let mut out = Vec::new();
        fx.event(&e, &cs, &LevelWeapons::default(), &mut out);
        // The reflect cell is blank: one play.
        assert_eq!(out.len(), 1);
        match &out[0].play {
            Play::Effect {
                path,
                at: SpawnAt::Directed { pos, dir },
            } => {
                assert_eq!(path, "fx/impacts/small_concrete.efx");
                let (pos, dir) = (*pos, *dir);
                assert_eq!(pos, Vec3::new(1.0, 2.0, 3.0));
                assert_eq!(dir, byte_to_dir(5));
            }
            other => panic!("{other:?}"),
        }
        // 183 is the large row.
        let large = Event2 {
            event: ev::EV_BULLET_HIT_LARGE,
            ..e
        };
        out.clear();
        fx.event(&large, &cs, &LevelWeapons::default(), &mut out);
        assert_eq!(out[0].path(), Some("fx/impacts/large.efx"));
    }

    /// `playfx` without a forward, on the angles the server sends for it (cod2-efx.md 6.6).
    #[test]
    fn a_script_effect_has_its_second_axis_to_the_right() {
        let mut cs = cs_weapons("");
        cs.apply_command(b"d 847 fx/script.efx");
        let e = Event2 {
            entity: 70,
            event: ev::EV_PLAY_FX,
            parm: 1,
            etype: ev::ET_EVENTS + ev::EV_PLAY_FX,
            eflags: 0,
            weapon: 0,
            surf: 0,
            other_entity: 0,
            time: 0,
            scale: 0,
            angles2: [0.0; 2],
            pos: Vec3::ZERO,
            angles: Vec3::new(-90.0, 0.0, 0.0),
            from_ps: false,
        };
        let mut out = Vec::new();
        Cod2Fx::default().event(&e, &cs, &LevelWeapons::default(), &mut out);
        let Play::Effect {
            at: SpawnAt::Oriented { axis, .. },
            ..
        } = &out[0].play
        else {
            panic!("{:?}", out[0]);
        };
        for (got, want) in axis.iter().zip([Vec3::Z, Vec3::NEG_Y, Vec3::NEG_X]) {
            assert!(got.distance(want) < 1e-6, "{axis:?}");
        }
    }

    /// Back-dated under half a frame.
    #[test]
    fn bullet_hits_spawn_tracers_at_retails_rate() {
        use vcod_cod2::net::{EntityView, PlayerView};
        let mut ps = PlayerView::new(&Default::default(), 0);
        ps.pm_flags = PMF_FIRST_PERSON;
        ps.client_num = 0;
        let shooter = vcod_cod2::net::EntityState2::null(3);
        let snap = SnapshotView {
            message_num: 1,
            server_time: Msec::from_raw(1000),
            snap_flags: 0,
            ps,
            entities: vec![EntityView::new(&shooter)],
            clients: Vec::new(),
        };
        let tag = Vec3::new(10.0, 20.0, 50.0);
        let muzzles = HashMap::from([(3u32, tag)]);
        let hit = |other: i32, event: i32| Event2 {
            entity: 80,
            event,
            parm: 0,
            etype: ev::ET_EVENTS + event,
            eflags: 0,
            weapon: 0,
            surf: 5,
            other_entity: other,
            time: 0,
            scale: 0,
            angles2: [0.0; 2],
            pos: Vec3::new(2000.0, 20.0, 50.0),
            angles: Vec3::ZERO,
            from_ps: false,
        };
        let mut fx = Cod2Fx::default();
        let n = 20_000;
        let mut drawn = 0;
        for i in 0..n {
            let event = [
                ev::EV_BULLET_HIT_SMALL,
                ev::EV_BULLET_HIT_LARGE,
                ev::EV_SHOTGUN_HIT,
                ev::EV_BULLET_HIT_CLIENT_SMALL,
                ev::EV_BULLET_HIT_CLIENT_LARGE,
            ][i % 5];
            let mut out = Vec::new();
            fx.tracer(&hit(3, event), &snap, &muzzles, 16, &mut out);
            for p in out {
                let Play::Tracer {
                    muzzle,
                    hit,
                    back_ms,
                } = p.play
                else {
                    panic!("{p:?}");
                };
                assert_eq!((muzzle, hit), (tag, Vec3::new(2000.0, 20.0, 50.0)));
                assert!((0..8).contains(&back_ms), "{back_ms}");
                drawn += 1;
            }
        }
        let rate = drawn as f32 / n as f32;
        assert!((rate - cod2_tracer::CHANCE).abs() < 0.015, "{rate}");
        // The view's own rounds, a shooter in no snapshot, and an event
        // that is no bullet hit spawn nothing.
        for e in [
            hit(0, ev::EV_BULLET_HIT_SMALL),
            hit(9, ev::EV_BULLET_HIT_SMALL),
            hit(3, ev::EV_GRENADE_BOUNCE),
        ] {
            let mut out = Vec::new();
            for _ in 0..50 {
                fx.tracer(&e, &snap, &HashMap::new(), 16, &mut out);
            }
            assert!(out.is_empty(), "{:?}", e.other_entity);
        }
        // Without a drawn body the stance height stands in: 60 standing.
        let mut out = Vec::new();
        while out.is_empty() {
            fx.tracer(
                &hit(3, ev::EV_BULLET_HIT_SMALL),
                &snap,
                &HashMap::new(),
                0,
                &mut out,
            );
        }
        assert!(matches!(
            out[0].play,
            Play::Tracer { muzzle, back_ms: 0, .. } if muzzle == Vec3::new(0.0, 0.0, 60.0)
        ));
        // Spawned, it flies at 4500 u/s with the stock material.
        let mut sys = FxSystem::new();
        out[0].spawn(&mut sys, &Pk3Fs::empty(), 0.0, 0.0);
        let q = sys.build_quads(Vec3::new(0.0, -500.0, 0.0), Vec3::X, Vec3::Z, 0.1);
        assert_eq!(q.len(), 1);
        assert_eq!(&*q[0].shader, cod2_tracer::MATERIAL);
        let xs: Vec<f32> = q[0].verts.iter().map(|v| v[0]).collect();
        assert!(
            (xs[2] - 450.0).abs() < 0.5 && (xs[0] - 610.0).abs() < 0.5,
            "{xs:?}"
        );
    }

    /// `EV_FIRE_WEAPON_LASTSHOT` ejects the last shot's shell; a bolt action ejects at
    /// `EV_EJECT_BRASS` instead.
    #[test]
    fn shots_flash_and_eject_brass_on_their_tags() {
        use vcod_cod2::net::{EntityState2, EntityView, PlayerView};
        let mut ps = PlayerView::new(&Default::default(), 0);
        ps.pm_flags = PMF_FIRST_PERSON;
        ps.client_num = 0;
        ps.weapon = 1;
        let body = |n: u32, weapon: i32| EntityView {
            etype: ET_PLAYER,
            weapon,
            ..EntityView::new(&EntityState2::null(n))
        };
        let snap = SnapshotView {
            message_num: 1,
            server_time: Msec::from_raw(1000),
            snap_flags: 0,
            ps,
            entities: vec![body(0, 1), body(3, 1)],
            clients: Vec::new(),
        };
        let pose = |x: f32| TagPose {
            origin: Vec3::new(x, 0.0, 50.0),
            axis: [Vec3::X, Vec3::Y, Vec3::Z],
        };
        let tags = HashMap::from([(
            3u32,
            BodyTags {
                flash: Some(pose(30.0)),
                brass: Some(pose(10.0)),
            },
        )]);
        let muzzles = HashMap::new();
        let scene = FxScene {
            muzzles: &muzzles,
            tags: &tags,
            brass: true,
        };
        let mut fx = Cod2Fx::default();
        let file = "\\viewFlashEffect\\fx/view.efx\\worldFlashEffect\\fx/world.efx\
                    \\shellEjectEffect\\fx/shell.efx\\lastShotEjectEffect\\fx/last.efx";
        let weapons = level(&[("a_mp", file), ("b_mp", &format!("{file}\\boltAction\\1"))]);
        let ev = |entity: u32, event: i32, weapon: i32| Event2 {
            entity,
            event,
            parm: 0,
            etype: ET_PLAYER,
            eflags: 0,
            weapon,
            surf: 0,
            other_entity: 0,
            time: 0,
            scale: 0,
            angles2: [0.0; 2],
            pos: Vec3::ZERO,
            angles: Vec3::ZERO,
            from_ps: false,
        };
        let mut run = |e: Event2, scene: FxScene| {
            let mut out = Vec::new();
            fx.weapon_fx(&e, &snap, &weapons, scene, &mut out);
            fx.held_flashes(&snap, &weapons, scene, &mut out);
            out.into_iter()
                .map(|p| match p.play {
                    Play::OnTag { path, bolt, pose } => {
                        format!(
                            "{path} on {} {} at {}",
                            bolt.entity, bolt.slot, pose.origin.x
                        )
                    }
                    Play::View { path, tag, weapon } => format!("{path} on view {tag:?} {weapon}"),
                    Play::ViewFlash => "view flash".to_string(),
                    other => panic!("{other:?}"),
                })
                .collect::<Vec<_>>()
        };
        let (world, shell) = ("fx/world.efx on 3 -1 at 30", "fx/shell.efx on 3 -2 at 10");
        assert_eq!(run(ev(3, ev::EV_FIRE_WEAPON, 1), scene), [shell, world]);
        assert_eq!(
            run(ev(3, ev::EV_FIRE_WEAPON_LASTSHOT, 1), scene),
            ["fx/last.efx on 3 -2 at 10", world]
        );
        assert_eq!(
            run(ev(3, ev::EV_FIRE_QUADBARREL_1, 1), scene),
            [shell, shell, world]
        );
        assert_eq!(run(ev(3, ev::EV_FIRE_WEAPON, 2), scene), [world]);
        assert_eq!(run(ev(3, ev::EV_EJECT_BRASS, 2), scene), [shell]);
        let own = Event2 {
            from_ps: true,
            ..ev(0, ev::EV_FIRE_WEAPON, 1)
        };
        assert_eq!(
            run(own, scene),
            ["view flash", "fx/shell.efx on view Brass 1"]
        );
        assert_eq!(
            run(ev(0, ev::EV_FIRE_WEAPON, 1), scene),
            ["fx/shell.efx on view Brass 1"]
        );
        let no_brass = FxScene {
            brass: false,
            ..scene
        };
        assert_eq!(run(ev(3, ev::EV_FIRE_WEAPON, 1), no_brass), [world]);
        let temp = Event2 {
            etype: ET_EVENTS + ev::EV_EJECT_BRASS,
            ..ev(3, ev::EV_EJECT_BRASS, 1)
        };
        assert!(run(temp, scene).is_empty());
        assert!(run(ev(3, ev::EV_FIRE_WEAPON, 0), scene).is_empty());
        // A turret's shot flashes its own tag, the view's flash for the
        // gun the view is locked on.
        let turret = Event2 {
            etype: ev::ET_TURRET,
            ..ev(3, ev::EV_FIRE_WEAPON_MG42, 1)
        };
        assert_eq!(run(turret, scene), [world, shell]);
        let mut raw = vcod_cod2::net::PlayerState2::default();
        let field =
            |n| vcod_cod2::net::delta::field_index(&vcod_cod2::net::fields::PLAYER_STATE_FIELDS, n);
        raw.f[field("viewlocked_entNum")] = 3;
        raw.f[field("eFlags")] = EF_TURRET_STANCE as u32;
        let gunner = SnapshotView {
            ps: PlayerView::new(&raw, 0),
            ..snap.clone()
        };
        let mut out = Vec::new();
        fx.weapon_fx(&turret, &gunner, &weapons, scene, &mut out);
        assert_eq!(out[0].path(), Some("fx/view.efx"));
        // The event's brass is a frame old at the draw, the body's flash starts with it.
        let cs = ConfigStrings::default();
        let frame = Frame {
            snap: &snap,
            prev: None,
            time_ms: 1000,
            frac: 0.0,
            configstrings: &cs,
        };
        let shot = [ev(3, ev::EV_FIRE_WEAPON, 1)];
        let out = fx.frame(&frame, &shot, Vec3::ZERO, None, &weapons, scene);
        let starts: Vec<_> = out
            .iter()
            .filter_map(|p| Some((p.path()?, p.start(1.0, 0.25))))
            .collect();
        assert_eq!(starts, [("fx/shell.efx", 0.75), ("fx/world.efx", 1.0)]);
    }

    /// It flashes with the weapon it then holds (cod2-efx.md 6.8).
    #[test]
    fn a_shots_flash_waits_for_the_bodys_next_draw() {
        use vcod_cod2::net::{EntityState2, EntityView, PlayerView};
        let mut ps = PlayerView::new(&Default::default(), 0);
        ps.pm_flags = PMF_FIRST_PERSON;
        ps.client_num = 0;
        let body = |n: u32, weapon: i32, eflags: i32| EntityView {
            etype: ET_PLAYER,
            weapon,
            eflags,
            ..EntityView::new(&EntityState2::null(n))
        };
        let snap = |entities| SnapshotView {
            message_num: 1,
            server_time: Msec::from_raw(1000),
            snap_flags: 0,
            ps: ps.clone(),
            entities,
            clients: Vec::new(),
        };
        let pose = TagPose {
            origin: Vec3::new(30.0, 0.0, 50.0),
            axis: [Vec3::X, Vec3::Y, Vec3::Z],
        };
        let drawn: HashMap<u32, BodyTags> = [0u32, 3, 4]
            .into_iter()
            .map(|n| {
                let t = BodyTags {
                    flash: Some(pose),
                    brass: None,
                };
                (n, t)
            })
            .collect();
        let none = HashMap::new();
        let muzzles = HashMap::new();
        let scene = |tags| FxScene {
            muzzles: &muzzles,
            tags,
            brass: false,
        };
        let mut fx = Cod2Fx::default();
        let weapons = level(&[
            ("one_mp", "\\worldFlashEffect\\fx/one.efx"),
            ("two_mp", "\\worldFlashEffect\\fx/two.efx"),
        ]);
        let fire = |entity: u32| Event2 {
            entity,
            event: ev::EV_FIRE_WEAPON,
            parm: 0,
            etype: ET_PLAYER,
            eflags: 0,
            weapon: 1,
            surf: 0,
            other_entity: 0,
            time: 0,
            scale: 0,
            angles2: [0.0; 2],
            pos: Vec3::ZERO,
            angles: Vec3::ZERO,
            from_ps: false,
        };
        let mut frame = |events: &[Event2], snap: &SnapshotView, tags| {
            let mut out = Vec::new();
            for e in events {
                fx.weapon_fx(e, snap, &weapons, scene(tags), &mut out);
            }
            fx.held_flashes(snap, &weapons, scene(tags), &mut out);
            out.iter()
                .filter_map(|p| match &p.play {
                    Play::OnTag { path, bolt, .. } => Some(format!("{path} on {}", bolt.entity)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // Fired out of sight, drawn two frames on with another gun.
        let armed = snap(vec![body(3, 1, 0)]);
        assert!(frame(&[fire(3)], &armed, &none).is_empty());
        assert!(frame(&[], &armed, &none).is_empty());
        let switched = snap(vec![body(3, 2, 0)]);
        assert_eq!(frame(&[], &switched, &drawn), ["fx/two.efx on 3"]);
        assert!(frame(&[], &switched, &drawn).is_empty());
        // A gunner's flag waits out the mount, then plays once.
        let mounted = snap(vec![body(4, 1, EF_TURRET_STANCE)]);
        assert!(frame(&[fire(4)], &mounted, &drawn).is_empty());
        assert!(frame(&[], &mounted, &drawn).is_empty());
        let off = snap(vec![body(4, 1, 0)]);
        assert_eq!(frame(&[], &off, &drawn), ["fx/one.efx on 4"]);
        // An empty hand holds it too.
        let unarmed = snap(vec![body(3, 0, 0)]);
        assert!(frame(&[fire(3)], &unarmed, &drawn).is_empty());
        assert_eq!(frame(&[], &armed, &drawn), ["fx/one.efx on 3"]);
        // The first-person body's own entity.
        let own = snap(vec![body(0, 1, 0)]);
        assert!(frame(&[fire(0)], &own, &drawn).is_empty());
        assert!(frame(&[], &own, &drawn).is_empty());
    }

    #[test]
    fn the_stock_impact_table_loads() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let t = ImpactTable::load(&fs, Some("mp_toujane"));
        assert_eq!(t.get(SMALL, 5), Some("fx/impacts/small_concrete.efx"));
        let mut filled = 0;
        for (k, row) in t.rows.iter().enumerate() {
            for (s, cell) in row.iter().enumerate() {
                if let Some(p) = cell {
                    filled += 1;
                    let loaded = crate::fx::cod2::load(&fs, p);
                    assert!(
                        loaded.is_ok(),
                        "{} {}: {p}: {:?}",
                        IMPACT_KINDS[k],
                        SURFACE_NAMES[s],
                        loaded.err()
                    );
                }
            }
        }
        println!("{filled} impact cells");
        // 139 filled rows in iw_impacts.csv, one bullet_ap_normal surface twice.
        assert_eq!(filled, 138);
    }
}
