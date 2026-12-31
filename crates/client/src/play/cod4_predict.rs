//! CoD4 1.7 client-side prediction (`CG_PredictPlayerState`, docs/research/cod4-client-view.md 5).
//!
//! The frame's own cmd goes on last and is not kept: a capture's client, and vcod live, send cmds
//! less often than a frame, so the next frame builds its own off the same cmds.
//!
//! `oldVelocity` is not on the wire: what the last replay reached at the snapshot's `commandTime`
//! is carried over. Item pickups are not predicted.

use crate::play::predict::{Correction, OldVelocity};
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use vcod_common::fguard;

use anyhow::Result;
use glam::Vec3;
use vcod_cod2::trajectory::Trajectory2;
use vcod_cod4::assets::Assets;
use vcod_cod4::assets::model::XModelCollSurf;
use vcod_cod4::collision::ClipMap;
use vcod_cod4::net::delta;
use vcod_cod4::net::parse::Gamestate;
use vcod_cod4::net::wire::PROTOCOL_17;
use vcod_cod4::pmove::weapon::{WeaponDef, WeaponDefs};
use vcod_cod4::pmove::{
    self, Bob, CONTENTS_BODY, Cmd, PlayerState, PmWorld, Pmove, Rules, Tr, WeaponMove,
};
use vcod_cod4::ps_word;
use vcod_common::net::snapshot::ViewOwner;
use vcod_common::playerpose::LeanDvars;

/// `cg_viewZSmoothingMin`, `Max` and `Time` (seconds) at their registered defaults.
const STEP_SMOOTH_MIN: f32 = 1.0;
const STEP_SMOOTH_MAX: f32 = 16.0;
const STEP_SMOOTH_MS: i32 = 100;
/// `CMD_BACKUP`: the cmds a client keeps.
pub const CMD_BACKUP: usize = 128;

/// The level's clip map and every weapon's move scales. The four weapon maps are keyed by
/// lower-case name.
pub struct Cod4World {
    pub clip: Arc<ClipMap>,
    pub weapons: HashMap<String, WeaponMove>,
    /// The weapons `weapnext` walks: `inventoryType` 0 (WeaponDef +316, cod4-gsc.md 7).
    pub primaries: HashSet<String>,
    /// By lower-case name, with the weapon's `ammoName`, `clipName` and `altWeapon`.
    pub defs: HashMap<String, (WeaponDef, [String; 3])>,
    /// The zones' `shock/<name>.shock` records by lower-case name.
    pub shocks: HashMap<String, vcod_cod4::shock::ShockParms>,
    /// Each weapon's recoil keys by name (`play::cod4_kick`).
    pub kicks: HashMap<String, crate::play::recoil::KickDef>,
    /// `ragdoll.cfg`'s def 1; `None` leaves corpses on their death anims.
    pub ragdoll: Option<Arc<vcod_cod4::ragdoll::RagdollDef>>,
    /// By lower-case name, the zones' first: what a script model's rounds meet
    /// (`CG_LocationalTraceDObj`).
    pub model_coll: HashMap<String, Arc<Vec<XModelCollSurf>>>,
    /// Each xmodel with a physics preset by lower-case name: what a `physicsLaunch`ed part flies
    /// as.
    pub parts: HashMap<String, Arc<vcod_cod4::ode::obj::PhysModel>>,
    /// The impact sound rows' alias prefixes (`ode::obj::Presets`).
    pub impact_prefixes: Vec<String>,
    /// By [`crate::cod4_fx::key`]: the effects whose physics model elements world 1 spawns.
    pub fx_phys: HashMap<String, Arc<vcod_cod4::fx_phys::PhysEffect>>,
    /// The map's dynamic entities' defs (`vcod_cod4::dynent`).
    pub dynents: Arc<Vec<vcod_cod4::dynent::DynDef>>,
    /// The mantle clips out of these zones, which prediction mantles along.
    pub mantle: Option<&'static vcod_cod4::pmove::mantle::MantleAnims>,
    /// The map's comworld lights, which an `ET_PRIMARY_LIGHT` rewrites.
    pub primary_lights: Arc<Vec<vcod_cod4::map::PrimaryLight>>,
}

impl Cod4World {
    /// `map` is a walked map zone; the models it only names, the weapons and the mantle clips come
    /// out of `zones`, the first naming one winning.
    pub fn from_assets(map: &Assets, zones: &[&Assets]) -> Result<Cod4World> {
        let clip = Arc::new(ClipMap::from_zones(map, zones)?);
        let mantle = vcod_cod4::pmove::mantle::install(zones);
        let mut weapons = HashMap::new();
        let mut primaries = HashSet::new();
        let mut defs = HashMap::new();
        let mut shocks = HashMap::new();
        let mut kicks = HashMap::new();
        for a in zones {
            for r in &a.raw_files {
                let name = r.name.to_ascii_lowercase();
                if let Some(n) = name
                    .strip_prefix("shock/")
                    .and_then(|n| n.strip_suffix(".shock"))
                {
                    shocks.entry(n.to_string()).or_insert_with(|| {
                        vcod_cod4::shock::ShockParms::from_text(&vcod_common::text::latin1(&r.data))
                    });
                }
            }
            for d in &a.weapons {
                let key = d.name.to_ascii_lowercase();
                if let Some(m) = WeaponMove::from_raw(&d.raw) {
                    weapons.entry(key.clone()).or_insert(m);
                }
                if d.raw.get(316..320) == Some(&[0; 4]) {
                    primaries.insert(key.clone());
                }
                kicks
                    .entry(key)
                    .or_insert_with(|| crate::play::cod4_kick::kick_def(&d.raw));
                if let Some(def) = WeaponDef::of(d) {
                    let s = |k: &str| d.strings.get(k).cloned().unwrap_or_default();
                    let names = [s("ammoName"), s("clipName"), s("altWeapon")];
                    defs.entry(def.name.clone()).or_insert((def, names));
                }
            }
        }
        let mut model_coll = HashMap::new();
        for a in std::iter::once(map).chain(zones.iter().copied()) {
            for x in a
                .xmodels
                .iter()
                .filter(|x| x.coll_lod >= 0 && !x.coll.is_empty())
            {
                model_coll
                    .entry(x.name.to_ascii_lowercase())
                    .or_insert_with(|| x.coll.clone());
            }
        }
        let all: Vec<&Assets> = std::iter::once(map).chain(zones.iter().copied()).collect();
        let presets = vcod_cod4::ode::obj::Presets::of(&all);
        Ok(Cod4World {
            clip,
            weapons,
            primaries,
            defs,
            shocks,
            kicks,
            ragdoll: None,
            model_coll,
            parts: vcod_cod4::ode::obj::part_models(&all, &presets),
            impact_prefixes: presets.prefixes,
            fx_phys: vcod_cod4::fx_phys::effects(&all)
                .into_iter()
                .map(|(n, e)| (crate::cod4_fx::key(&n), e))
                .collect(),
            dynents: Arc::new(vcod_cod4::dynent::defs(map, zones)),
            mantle,
            primary_lights: Arc::new(vcod_cod4::map::primary_lights(map)),
        })
    }

    /// `exec ragdoll.cfg` (iw3mp.exe's start-up, `iw_00.iwd` on a stock install) off `fs`. Returns
    /// whether it built a def.
    pub fn read_ragdoll(&mut self, fs: &vcod_common::pk3::Pk3Fs) -> bool {
        let def = fs
            .read("ragdoll.cfg")
            .map(|b| vcod_cod4::ragdoll::parse_cfg(&vcod_common::text::latin1(&b)))
            .map(|mut d| std::mem::take(&mut d[vcod_cod4::ragdoll::MP_DEF]))
            .filter(|d| !d.bones.is_empty());
        self.ragdoll = def.map(Arc::new);
        self.ragdoll.is_some()
    }

    /// Under a set `fs_game` the search path's weapon files (`BG_LoadWeaponDef`) replace the zones'
    /// structs (cod4-fastfile.md 13). A missing or broken file takes `defaultweapon_mp`'s under its
    /// own name; the zone's struct stays only when that fails too.
    pub fn overlay_weapon_files(&mut self, files: &[(String, vcod_cod4::weapon_file::TextWeapon)]) {
        for (name, t) in files {
            let name = name.clone();
            let w = &t.weapon;
            let Some(def) = WeaponDef::of(w) else {
                continue;
            };
            let s = |k: &str| w.strings.get(k).cloned().unwrap_or_default();
            let refs = [s("ammoName"), s("clipName"), s("altWeapon")];
            if let Some(m) = WeaponMove::from_raw(&w.raw) {
                self.weapons.insert(name.clone(), m);
            }
            self.kicks
                .insert(name.clone(), crate::play::cod4_kick::kick_def(&w.raw));
            if w.raw.get(316..320) == Some(&[0; 4]) {
                self.primaries.insert(name.clone());
            } else {
                self.primaries.remove(&name);
            }
            self.defs.insert(name, (def, refs));
        }
    }

    /// A weapon's move scales by its name in any case.
    pub fn weapon_move(&self, name: &str) -> Option<WeaponMove> {
        self.weapons.get(&name.to_ascii_lowercase()).copied()
    }

    /// Whether `weapnext` walks a weapon, by its name in any case.
    pub fn is_primary(&self, name: &str) -> bool {
        self.primaries.contains(&name.to_ascii_lowercase())
    }

    /// Its def and its ammo, clip and alt names, by its name in any case.
    pub fn def(&self, name: &str) -> Option<&(WeaponDef, [String; 3])> {
        self.defs.get(&name.to_ascii_lowercase())
    }

    /// A weapon's recoil keys by its name in any case.
    pub fn kick(&self, name: &str) -> Option<&crate::play::recoil::KickDef> {
        self.kicks.get(&name.to_ascii_lowercase())
    }

    /// Falls back to `shock/default.shock`, as `BG_LoadShellShockDvars` does.
    pub fn shock(&self, name: &str) -> Option<&vcod_cod4::shock::ShockParms> {
        let name = name.to_ascii_lowercase();
        self.shocks
            .get(&name)
            .or_else(|| self.shocks.get("default"))
    }

    /// `cs` reads a configstring; the shocks' are [`vcod_cod4::shock::CS_NAMES`], one a
    /// `shellshockIndex` from 1.
    fn shock_slows<'a>(&self, cs: impl Fn(u16) -> &'a [u8]) -> u16 {
        (1..)
            .zip(vcod_cod4::shock::CS_NAMES)
            .filter(|&(_, i)| {
                let name = vcod_common::text::latin1(cs(i));
                !name.is_empty() && self.shock(&name).is_some_and(|p| p.movement)
            })
            .fold(0, |bits, (k, _)| bits | 1u16 << k)
    }

    /// By number (0 the empty hand) off `CS_WEAPONS`, in registration order: each ammo and clip
    /// slot is the first earlier weapon's of its name, as the server registers them
    /// (`BG_SetupAmmoIndexes`). A name no zone holds is an empty def.
    pub fn level_defs(&self, list: &[String]) -> Vec<WeaponDef> {
        let (mut ammo, mut clips) = (vec![String::new()], vec![String::new()]);
        let slot = |v: &mut Vec<String>, n: &str| {
            v.iter().position(|x| x == n).unwrap_or_else(|| {
                v.push(n.to_string());
                v.len() - 1
            })
        };
        let mut alts = vec![String::new()];
        let mut defs = vec![WeaponDef::default()];
        for n in list {
            let (mut d, [a, c, alt]) = self
                .defs
                .get(&n.to_ascii_lowercase())
                .cloned()
                .unwrap_or_default();
            d.ammo_index = slot(&mut ammo, &a);
            d.clip_index = slot(&mut clips, &c);
            alts.push(alt.to_ascii_lowercase());
            defs.push(d);
        }
        for i in 1..defs.len() {
            if alts[i].is_empty() {
                continue;
            }
            if let Some(k) = (1..defs.len()).find(|&k| defs[k].name == alts[i]) {
                defs[i].alt_weapon = k as u32;
            }
        }
        defs
    }
}

/// What a client has fired of a playerstate's ring.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ring {
    pub owner: ViewOwner,
    pub sequence: i32,
    pub events: [u32; 4],
}

impl Ring {
    /// `spawns`: the spawn count, which the predicted state does not hold.
    pub fn of(ps: &PlayerState, spawns: i32) -> Ring {
        Ring {
            owner: ViewOwner::life(ps.client_num as i32, spawns),
            sequence: ps.event_sequence & 0xff,
            events: ps.events,
        }
    }

    pub fn of_wire(ps: &delta::PlayerState) -> Ring {
        Ring {
            owner: ps.view_owner(),
            sequence: (ps.word(ps_word!("eventSequence")) & 0xff) as i32,
            events: ps_word!(4 "events").map(|w| ps.word(w)),
        }
    }
}

/// `CG_CheckPlayerstateEvents` (`iw3mp.exe` 0x446170, client-view doc 5.4): the slots of `ps` to
/// fire against `old`, oldest first, a corrected one inside the last four included. Sequences are
/// the wire's 8 bits: an old one more than 64 past the new has wrapped.
pub fn new_events(ps: &Ring, old: &Ring) -> Vec<usize> {
    if ps.owner != old.owner {
        return Vec::new();
    }
    let wrapped = old.sequence > ps.sequence + 64;
    let seen = old.sequence - if wrapped { 256 } else { 0 };
    let ring = ps.sequence - 4..ps.sequence;
    let first_unseen = seen.clamp(ring.start, ring.end);
    let slot = |seq: i32| (seq & 3) as usize;
    let corrected = (ring.start.max(seen - 3)..first_unseen)
        .filter(move |&q| ps.events[slot(q)] != old.events[slot(q)]);
    corrected.chain(first_unseen..ring.end).map(slot).collect()
}

/// The rules 1.7's client reads off its own dvars, which a server's script sets with `setClientDvar`
/// (cod4-combat.md 2.4). They move the prediction and what is drawn; the hit is the server's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnRules {
    /// `perk_weapSpreadMultiplier` and `perk_weapRateMultiplier`.
    pub spread: f32,
    pub rate: f32,
    /// `player_meleeRange`.
    pub melee_range: f32,
}

impl Default for OwnRules {
    fn default() -> Self {
        let r = Rules::default();
        OwnRules {
            spread: r.perk_weap_spread_multiplier,
            rate: r.perk_weap_rate_multiplier,
            melee_range: vcod_cod4::pmove::charge::MELEE_RANGE,
        }
    }
}

impl OwnRules {
    pub fn read(shell: &crate::console::shell::Shell) -> OwnRules {
        OwnRules {
            spread: shell.cvar_f32("perk_weapSpreadMultiplier"),
            rate: shell.cvar_f32("perk_weapRateMultiplier"),
            melee_range: shell.cvar_f32("player_meleeRange"),
        }
    }
}

/// Read off the mirror once per [`Gamestate::mirror_version`].
#[derive(Clone, Copy, Debug)]
pub struct MirrorDvars {
    pub version: u32,
    pub rules: Rules,
    pub lean: LeanDvars,
}

impl MirrorDvars {
    pub fn read(gs: &Gamestate, world: Option<&Cod4World>) -> MirrorDvars {
        let cs = |i| gs.configstring(i);
        let (mut rules, lean) = from_mirror(cs);
        if let Some(w) = world {
            // The server's slowed walk under a concussion (cod4-combat.md
            // 10.8).
            rules.shock_slows = w.shock_slows(cs);
            rules.mantle_anims = w.mantle;
        }
        MirrorDvars {
            version: gs.mirror_version,
            rules,
            lean,
        }
    }
}

fn each_mirrored<'a>(cs: impl Fn(u16) -> &'a [u8], f: impl FnMut(&str, [f32; 2])) {
    super::mirror::each_float(&PROTOCOL_17.cs, |i| cs(i as u16), f);
}

/// A mirrored movement dvar is held to its domain (cod4-pmove.md 12), a lean dvar taken as it is
/// (cod4-player-anims.md 8); the rest are 1.7's defaults.
fn from_mirror<'a>(cs: impl Fn(u16) -> &'a [u8]) -> (Rules, LeanDvars) {
    let mut r = Rules::default();
    let mut lean = LeanDvars::default();
    each_mirrored(cs, |name, v| {
        let slot = match name {
            "player_lean_shift_left" => &mut lean.shift_left,
            "player_lean_shift_right" => &mut lean.shift_right,
            "player_lean_shift_crouch_left" => &mut lean.shift_crouch_left,
            "player_lean_shift_crouch_right" => &mut lean.shift_crouch_right,
            "player_lean_rotate_left" => &mut lean.rotate_left,
            "player_lean_rotate_right" => &mut lean.rotate_right,
            "player_lean_rotate_crouch_left" => &mut lean.rotate_crouch_left,
            "player_lean_rotate_crouch_right" => &mut lean.rotate_crouch_right,
            _ => {
                r.set(name, v);
                return;
            }
        };
        *slot = v[0];
    });
    (r, lean)
}

/// `es.solid` of a brush model.
pub const SOLID_BMODEL: u32 = 0xff_ffff;

/// A snapshot entity the prediction clips, where the frame draws it.
#[derive(Clone, Debug)]
pub struct Solid {
    pub number: u32,
    pub origin: Vec3,
    pub angles: Vec3,
    pub kind: SolidKind,
}

#[derive(Clone, Debug)]
pub enum SolidKind {
    /// `CM_TempBoxModel` of a packed `solid`: a capsule to a trace, as the server's bodies.
    Box {
        mins: Vec3,
        maxs: Vec3,
        contents: u32,
    },
    /// Inline brush model `*N`.
    Brush(usize),
    /// A script mover with no `solid`: rounds meet its collision surfaces, players never (contents
    /// 0x2080, cod4-combat.md 13.1). Its `partBits` hide parts.
    Model {
        surfs: Arc<Vec<XModelCollSurf>>,
        hidden: [u32; 4],
    },
}

impl Solid {
    /// `CG_ClipMoveToEntity`'s (iw3mp.exe 0x4593d0, cod4-client-view.md 5.1) box of a packed
    /// `solid`, a unit inside the server's body on every side, or its brush model. `None` for one
    /// that clips nothing.
    pub fn of(
        number: u32,
        player: bool,
        solid: u32,
        eflags: u32,
        index: u32,
        origin: Vec3,
        angles: Vec3,
    ) -> Option<Solid> {
        let kind = match solid {
            0 => return None,
            SOLID_BMODEL if eflags & 1 != 0 || index == 0 => return None,
            SOLID_BMODEL => SolidKind::Brush(index as usize),
            s => {
                let x = (s & 0xff) as f32;
                let zd = ((s >> 8) & 0xff) as f32 - 1.0;
                let zu = ((s >> 16) & 0xff) as f32 - 32.0;
                SolidKind::Box {
                    mins: Vec3::new(1.0 - x, 1.0 - x, 1.0 - zd),
                    maxs: Vec3::new(x - 1.0, x - 1.0, zu - 1.0),
                    contents: if player { CONTENTS_BODY } else { 1 },
                }
            }
        };
        Some(Solid {
            number,
            origin,
            angles,
            kind,
        })
    }
}

/// `CG_TraceCapsule`: the world, then each solid entity but `pass` that cuts the trace shorter
/// (`CG_ClipMoveToEntities`).
pub struct Solids<'a> {
    pub clip: &'a ClipMap,
    pub solids: &'a [Solid],
}

impl Solids<'_> {
    /// `CG_Trace` (iw3mp.exe 0x45a230) with the world in the client's arithmetic (cod4-gsc.md
    /// 9.2.3.2).
    pub fn trace_client(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        pass: u32,
        mask: u32,
    ) -> Tr {
        let t = pmove::world_tr(&self.clip.trace_client(start, end, mins, maxs, mask));
        self.fold(t, start, end, mins, maxs, pass, mask)
    }

    /// `CG_ClipMoveToEntities` on world trace `t`; none once it starts solid.
    fn fold(
        &self,
        mut t: Tr,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        pass: u32,
        mask: u32,
    ) -> Tr {
        if t.fraction == 0.0 {
            return t;
        }
        for s in self.solids.iter().filter(|s| s.number != pass) {
            match s.kind {
                // Players never meet a script model's 0x2080.
                SolidKind::Model { .. } => continue,
                SolidKind::Box {
                    mins: bmin,
                    maxs: bmax,
                    contents,
                } => {
                    if contents & mask == 0 {
                        continue;
                    }
                    let body = vcod_common::movetrace::Body {
                        entity: s.number,
                        origin: s.origin,
                        mins: bmin,
                        maxs: bmax,
                        contents,
                    };
                    t.fold_capsule(start, end, mins, maxs, &body);
                }
                SolidKind::Brush(model) => {
                    if model >= self.clip.submodels.len() {
                        continue;
                    }
                    let b = pmove::Brush {
                        entity: s.number,
                        model,
                        origin: s.origin,
                        angles: s.angles,
                    };
                    t.fold_brush(self.clip, &b, start, end, mins, maxs, mask);
                }
            }
            if t.fraction == 0.0 {
                break;
            }
        }
        t
    }
}

/// A solid a player's move can meet, as the replay's cache compares it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub number: u32,
    /// A temp box's; 0 for a brush model.
    pub contents: u32,
    /// The inline brush model; 0 for a temp box.
    pub model: usize,
    pub origin: Vec3,
    /// Zero for a temp box, whose trace does not turn.
    pub angles: Vec3,
    /// Its box in the world.
    pub mins: Vec3,
    pub maxs: Vec3,
}

impl Solids<'_> {
    /// Every solid but the script models, which no player meets.
    pub fn placed(&self) -> Vec<Placed> {
        let place = |s: &Solid| {
            let (contents, model, angles, mins, maxs) = match s.kind {
                SolidKind::Model { .. } => return None,
                SolidKind::Box {
                    mins,
                    maxs,
                    contents,
                } => (contents, 0, Vec3::ZERO, mins, maxs),
                SolidKind::Brush(model) => {
                    let m = self.clip.submodels.get(model)?;
                    let (lo, hi) = match s.angles == Vec3::ZERO {
                        true => (m.mins, m.maxs),
                        false => {
                            let r = Vec3::splat(m.mins.abs().max(m.maxs.abs()).length());
                            (-r, r)
                        }
                    };
                    (0, model, s.angles, lo, hi)
                }
            };
            Some(Placed {
                number: s.number,
                contents,
                model,
                origin: s.origin,
                angles,
                mins: s.origin + mins,
                maxs: s.origin + maxs,
            })
        };
        self.solids.iter().filter_map(place).collect()
    }
}

impl PmWorld for Solids<'_> {
    fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, pass: u32, mask: u32) -> Tr {
        let t = pmove::world_tr(&self.clip.trace(start, end, mins, maxs, mask));
        self.fold(t, start, end, mins, maxs, pass, mask)
    }
}

/// What `CG_AdjustPositionForMover` (iw3mp.exe 0x4337d0) reads: the script movers' paths off the
/// older snapshot, and the frame's times (cod4-client-view.md 5.5).
pub struct Movers {
    /// Each one's number, `pos` and `apos`.
    pub paths: Vec<(u32, Trajectory2, Trajectory2)>,
    /// `cg.physicsTime`, the predicted snapshot's.
    pub snap: i32,
    /// `cg.time`, where [`Solids`] has them.
    pub time: i32,
}

impl Movers {
    /// How far the entity a body stands on moves and turns between two times.
    fn ride(&self, ps: &PlayerState, from: i32, to: i32) -> (Vec3, Vec3) {
        let ground = (self.paths.iter()).find(|m| m.0 as i32 == ps.ground_entity_num);
        ground.map_or((Vec3::ZERO, Vec3::ZERO), |(_, pos, apos)| {
            let step = |t: &Trajectory2| t.evaluate_f32(to) - t.evaluate_f32(from);
            (step(pos), step(apos))
        })
    }
}

/// What a frame's prediction gives the view.
#[derive(Clone, Debug)]
pub struct Predicted {
    /// The replayed state at the frame's own cmd, its view yaw where a mover underfoot has it at
    /// the frame's time.
    pub ps: PlayerState,
    /// `ps.origin` with what is left of the correction and of the last step's ease.
    pub origin: Vec3,
    pub armed: bool,
    /// Per event ring slot, the time of the cmd that raised it: the seed of a fire event's spread,
    /// as the server draws it (cod4-effects.md 12.2).
    pub event_times: [i32; 4],
    /// Per event ring slot, what the cmd that raised it fired from.
    pub event_aims: [Option<ShotAim>; 4],
    /// The aim block's state past the frame's own cmd.
    pub aim: vcod_cod4::pmove::aim::AimState,
}

/// Where a cmd's rounds leave from and along (cod4-combat.md 3.2): the bobbed and leaned eye its
/// `Pmove` left, and the gun pitch and yaw worked out before it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShotAim {
    pub eye: Vec3,
    pub gun: [f32; 2],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PredictStats {
    pub frames: u64,
    pub cmds_run: u64,
    /// Snapshots whose replay moved last frame's prediction: at all, and past the 0.1 miss
    /// threshold.
    pub corrected: u64,
    pub missed: u64,
    /// The longest correction seen.
    pub max_correction: f32,
}

/// The box around every trace of the replayed cmds: a solid outside it changed none of them.
#[derive(Clone, Copy)]
struct Reach {
    mins: Vec3,
    maxs: Vec3,
}

/// A turned brush meets the player's box turned with it, which reaches up to the half diagonal of
/// the standing one (41) past the upright one.
const REACH_PAD: Vec3 = Vec3::splat(48.0);

impl Reach {
    const NONE: Reach = Reach {
        mins: Vec3::INFINITY,
        maxs: Vec3::NEG_INFINITY,
    };

    /// Those of `solids` a trace in here can have met.
    fn near(self, solids: &[Placed]) -> impl Iterator<Item = &Placed> {
        solids.iter().filter(move |s| {
            s.maxs.cmpge(self.mins - REACH_PAD).all() && s.mins.cmple(self.maxs + REACH_PAD).all()
        })
    }
}

/// `world` with its traces' [`Reach`] noted.
struct Reached<'a> {
    world: &'a dyn PmWorld,
    reach: Cell<Reach>,
}

impl PmWorld for Reached<'_> {
    fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, pass: u32, mask: u32) -> Tr {
        let r = self.reach.get();
        self.reach.set(Reach {
            mins: r.mins.min(start.min(end) + mins),
            maxs: r.maxs.max(start.max(end) + maxs),
        });
        self.world.trace(start, end, mins, maxs, pass, mask)
    }
}

/// The state after the newest kept cmd: a frame goes on from it while what the older cmds ran under
/// stands. vcod's own shortcut: retail replays every cmd every frame.
struct Replay {
    snap: delta::PlayerState,
    rules: Rules,
    reach: Reach,
    /// The solids in `reach`.
    near: Vec<Placed>,
    ps: PlayerState,
    old: Cmd,
    ran: bool,
    raised: Raised,
}

/// [`Predicted::event_times`] and [`Predicted::event_aims`].
#[derive(Clone, Copy)]
struct Raised {
    times: [i32; 4],
    aims: [Option<ShotAim>; 4],
}

impl Raised {
    /// The events `ps` raised from sequence `from` on, at the cmd stamped `t`.
    fn note(&mut self, ps: &PlayerState, bob: &Bob, from: i32, t: i32, gun: [f32; 2]) {
        for q in from..ps.event_sequence {
            self.times[(q & 3) as usize] = t;
            let eye = vcod_cod4::pmove::aim::view_origin(ps, bob, t);
            self.aims[(q & 3) as usize] = Some(ShotAim { eye, gun });
        }
    }
}

#[derive(Default)]
pub struct Cod4Predictor {
    pub stats: PredictStats,
    /// Last frame's newest `commandTime`, its origin, uncorrected, and `cg.time`.
    last: Option<(i32, Vec3, i32)>,
    /// The teleport bit, the view's client and `stats[4]` of the last snapshot predicted from: a
    /// change starts the view over.
    cut: Option<(u32, u32, i32)>,
    correction: Correction,
    /// The last frame's local ms (`cg.oldTime`).
    last_ms: Option<f64>,
    /// `oldVelocity` after each replayed cmd, oldest first.
    old_velocity: OldVelocity,
    /// Last frame's view: kept when no cmd runs past the snapshot.
    view: Option<[f32; 3]>,
    /// `viewChangeTime`'s start: the newest kept cmd whose step counted.
    view_change_time: i32,
    /// The frame cmd's step last frame, already eased.
    provisional: f32,
    /// `cg.stepViewChange` and `cg.stepViewStart` (cmd time).
    step_change: f32,
    step_start: i32,
    /// As of `aim_time`, the newest kept cmd it ran on: a replayed cmd's aim is the one worked out
    /// when it first ran.
    aim: vcod_cod4::pmove::aim::AimState,
    aim_time: i32,
    aims: VecDeque<(i32, [f32; 2])>,
    /// The view each kept cmd's step left, by its time: a snapshot's playerstate does not carry the
    /// server's view to the bit.
    views: VecDeque<(i32, [f32; 3])>,
    /// The newest snapshot's `damageEvent` and time, and the step between the last two snapshots'
    /// times.
    damage_event: Option<u32>,
    level_time: Option<i32>,
    frame_ms: i32,
    /// `None` after a frame on a mover, which carries and turns the state by the frame's own time.
    replay: Option<Replay>,
}

impl Cod4Predictor {
    /// The gun's pitch and yaw off the aim block before `cmd`'s step on `ps` (cod4-combat.md 3.2),
    /// committed when `keep` and the cmd is new. The gun spring takes no kick here: the server's
    /// kicks draw its own `rand()`.
    fn shot_aim(
        &mut self,
        ps: &PlayerState,
        bob: &Bob,
        cmd: &Cmd,
        defs: Option<&dyn WeaponDefs>,
        keep: bool,
        sent: i32,
    ) -> ([f32; 2], vcod_cod4::pmove::aim::AimState) {
        let t = cmd.server_time;
        if let Some(&(_, gun)) = self.aims.iter().find(|(at, _)| *at == t) {
            return (gun, self.aim);
        }
        let keys = |w: u32| {
            defs.and_then(|d| d.def(w))
                .map(|d| d.aim.clone())
                .unwrap_or_default()
        };
        let mut ps = ps.clone();
        if let Some(&(_, v)) = self.views.iter().find(|(at, _)| *at == ps.command_time) {
            ps.view_angles = v;
        }
        let ps = &ps;
        let msec = t.wrapping_sub(ps.command_time).min(200);
        let view = keys(vcod_cod4::pmove::aim::view_weapon(ps));
        let held = keys(ps.weapon);
        let mut state = self.aim;
        let level_time = self.level_at(sent.max(t)).unwrap_or(ps.command_time);
        let gun = state.fire_angles(ps, bob, &view, &held, level_time, msec);
        if keep && t > self.aim_time {
            self.aim = state;
            self.aim_time = t;
            self.aims.push_back((t, gun));
            while self.aims.len() > 64 {
                self.aims.pop_front();
            }
        }
        (gun, state)
    }

    /// Before [`Self::predict`]: a step of `damageEvent` is the server's `P_DamageFeedback`, whose
    /// kick its aim block eases into the next cmds' rounds (cod4-combat.md 3.2). The snapshot's
    /// time stands in for the `level.time` those cmds run at, and 1.7's `bg_viewKick*` for its own.
    pub fn note_damage(&mut self, snap: &delta::PlayerState, server_time: i32) {
        if let Some(last) = self.level_time.replace(server_time)
            && server_time > last
        {
            self.frame_ms = server_time.wrapping_sub(last);
        }
        let event = snap.word(ps_word!("damageEvent"));
        let last = self.damage_event.replace(event);
        if last.is_none_or(|e| e == event) {
            return;
        }
        let byte = |w: usize| snap.word(w);
        let from = match (byte(ps_word!("damagePitch")), byte(ps_word!("damageYaw"))) {
            (255, 255) => None,
            (p, y) => {
                let a = |b: u32| b as f32 * (360.0 / 256.0);
                Some(vcod_common::x87::angle_vectors(Vec3::new(a(p), a(y), 0.0))[0])
            }
        };
        let view = ps_word!(3 "viewangles").map(|w| snap.word_f32(w));
        let count = byte(ps_word!("damageCount")) as i32;
        self.aim.kick = vcod_cod4::pmove::aim::DamageKick::feedback(
            count,
            from,
            view,
            server_time,
            &Default::default(),
        );
    }

    /// The `level.time` the server runs a packet whose newest cmd is `t` at, as best the client
    /// knows it: the newest snapshot's, or a later frame's that `t` has reached.
    fn level_at(&self, t: i32) -> Option<i32> {
        let snap = self.level_time?;
        let frame = self.frame_ms.max(1);
        Some(snap.wrapping_add(t.wrapping_sub(snap).max(0) / frame * frame))
    }

    /// `cmds` are the kept ones, oldest first, `frame` the frame's own. A change of `cut` starts
    /// over and drops any correction in flight (`CG_TransitionPlayerState`). `placed` are the solids
    /// `world` clips. `defs` runs the weapon half, not for a spectator.
    pub fn predict(
        &mut self,
        snap: &delta::PlayerState,
        cut: (u32, u32, i32),
        cmds: &[Cmd],
        frame: Option<&Cmd>,
        world: &dyn PmWorld,
        placed: &[Placed],
        movers: &Movers,
        rules: Rules,
        weapon: &dyn Fn(u32) -> WeaponMove,
        defs: Option<&dyn WeaponDefs>,
        now_ms: f64,
    ) -> Predicted {
        let old_ms = self.last_ms.replace(now_ms);
        let mut ps = PlayerState::from_wire(snap);
        self.stats.frames += 1;
        if self.cut.is_some_and(|c| c != cut) {
            self.reset();
        }
        self.cut = Some(cut);
        let defs = defs.filter(|_| ps.pm_type != pmove::pm_type::SPECTATOR);
        let ct = ps.command_time;
        if let Some(v) = self.old_velocity.at(ct) {
            ps.old_velocity = v;
        }
        // `ClientThink`'s `oldcmd`, the cmd the server last ran: the first of the highest stamp at
        // or before the snapshot's.
        let last_run = cmds
            .iter()
            .map(|c| c.server_time)
            .filter(|&t| t <= ct)
            .max();
        let mut old = last_run
            .and_then(|t| cmds.iter().find(|c| c.server_time == t))
            .copied()
            .unwrap_or_default();
        // Ahead of the replay, whose traces meet the mover where it is at `cg.time` (0x447443).
        let (carried, turned) = movers.ride(&ps, movers.snap, movers.time);
        ps.origin += carried;
        // The drawn yaw over the replay's: the mover's at `cg.time`. Retail draws the replay's,
        // which steps once a snapshot (cod4-client-view.md 5.5).
        let mut yaw = turned.y;
        // The kept state takes the snapshot's place only after the snapshot's own ride.
        let mut ran = false;
        let mut raised = Raised {
            times: [ct; 4],
            aims: [None; 4],
        };
        let mut reach = Reach::NONE;
        let on_mover = |ps: &PlayerState| {
            let ground = ps.ground_entity_num;
            movers.paths.iter().any(|m| m.0 as i32 == ground)
        };
        let mut rode = on_mover(&ps);
        let replay = self.replay.take().filter(|r| {
            !rode && r.snap == *snap && r.rules == rules && r.reach.near(placed).eq(&r.near)
        });
        let snap = match replay {
            Some(r) => {
                (ps, old, ran) = (r.ps, r.old, r.ran);
                (raised, reach) = (r.raised, r.reach);
                r.snap
            }
            None => snap.clone(),
        };
        let last = self.last;
        // `commandTime == oldPlayerState.commandTime`: the origin compared goes back to last
        // frame's time, the yaw step stays (0x4474fb).
        let mut at_last = None;
        let mut cross = |ps: &mut PlayerState| {
            if let Some((_, _, old_time)) = last.filter(|l| l.0 == ps.command_time) {
                rode |= on_mover(ps);
                let (back, turn) = movers.ride(ps, movers.time, old_time);
                at_last = Some(ps.origin + back);
                ps.delta_angles[1] += turn.y;
                yaw -= turn.y;
            }
        };
        cross(&mut ps);
        self.old_velocity.keep_from(ct);
        // `pmove_t.viewChange`: the kept cmds' steps, each cmd's once
        // (`viewChangeTime`).
        let mut view_change = 0.0;
        // The newest cmd sent: the server runs a packet's cmds at the
        // frame its newest falls in.
        let sent = cmds.last().map_or(ct, |c| c.server_time);
        let reached = Reached {
            world,
            reach: Cell::new(reach),
        };
        for cmd in cmds {
            // The server thinks the first of equal stamps only (`SV_UserMove`
            // `jle` at 0x817281f, cod4-netfields.md 14.3.3).
            if cmd.server_time <= ps.command_time {
                continue;
            }
            let w = weapon(ps.weapon);
            let seq = ps.event_sequence;
            let (gun, _) = self.shot_aim(&ps, &rules.bob, cmd, defs, true, sent);
            let steps = step(&mut ps, cmd, &mut old, &reached, rules, w, defs);
            let t = cmd.server_time;
            if !self.views.iter().any(|(at, _)| *at == t) {
                self.views.push_back((t, ps.view_angles));
                while self.views.len() > 64 {
                    self.views.pop_front();
                }
            }
            raised.note(&ps, &rules.bob, seq, cmd.server_time, gun);
            for (t, dz) in steps {
                if self.view_change_time < t {
                    view_change += dz;
                    self.view_change_time = t;
                }
            }
            ran = true;
            self.stats.cmds_run += 1;
            let t = cmd.server_time;
            self.old_velocity.store(t, ps.old_velocity);
            cross(&mut ps);
        }
        // Last frame's prediction against this one's at the same cmd.
        if let (Some((_, before, _)), Some(after)) = (last, at_last) {
            let delta = before - after;
            let len = delta.length();
            self.stats.max_correction = self.stats.max_correction.max(len);
            if delta != Vec3::ZERO {
                self.stats.corrected += 1;
            }
            if self.correction.note(delta, now_ms, old_ms) {
                self.stats.missed += 1;
            }
        }
        self.last = Some((ps.command_time, ps.origin, movers.time));
        let reach = reached.reach.get();
        self.replay = (!rode).then(|| Replay {
            snap,
            rules,
            reach,
            near: reach.near(placed).copied().collect(),
            ps: ps.clone(),
            old,
            ran,
            raised,
        });
        let mut provisional = 0.0;
        let mut drawn_aim = self.aim;
        match frame.filter(|f| f.server_time > ps.command_time) {
            Some(f) => {
                let w = weapon(ps.weapon);
                let seq = ps.event_sequence;
                let (gun, state) = self.shot_aim(&ps, &rules.bob, f, defs, false, f.server_time);
                drawn_aim = state;
                let steps = step(&mut ps, f, &mut old, world, rules, w, defs);
                raised.note(&ps, &rules.bob, seq, f.server_time, gun);
                provisional = steps.iter().map(|s| s.1).sum();
            }
            // No cmd past the snapshot: the view stays last frame's.
            None if !ran => {
                if let Some(v) = self.view {
                    ps.view_angles = v;
                    yaw = 0.0;
                }
            }
            None => {}
        }
        if yaw != 0.0 {
            ps.view_angles[1] = vcod_common::x87::angle_normalize180_floor(ps.view_angles[1] + yaw);
        }
        self.view = Some(ps.view_angles);
        // The frame cmd steps again each frame, and a kept cmd later takes the step it took: only
        // what changed is new.
        let view_change = view_change + provisional - self.provisional;
        self.provisional = provisional;
        let time = ps.command_time;
        let smooth = matches!(
            ps.pm_type,
            pmove::pm_type::NORMAL | pmove::pm_type::NOCLIP | pmove::pm_type::UFO
        );
        self.smooth_steps(view_change, time, smooth);
        let mut origin = ps.origin + self.correction.drawn(now_ms);
        origin.z -= self.step_left(time);
        Predicted {
            ps,
            origin,
            armed: defs.is_some(),
            event_times: raised.times,
            event_aims: raised.aims,
            aim: drawn_aim,
        }
    }

    /// `CG_PredictPlayerState`'s tail: a `viewChange` of at least `cg_viewZSmoothingMin` restarts
    /// the ease at the frame's cmd time with what is left of the last one added.
    fn smooth_steps(&mut self, change: f32, time: i32, smooth: bool) {
        if !smooth || change.abs() < STEP_SMOOTH_MIN {
            if time.wrapping_sub(self.step_start) > STEP_SMOOTH_MS {
                self.step_change = 0.0;
            }
            return;
        }
        let left = self.step_left(time);
        self.step_change = fguard::clamp(change + left, -STEP_SMOOTH_MAX, STEP_SMOOTH_MAX);
        self.step_start = time;
    }

    /// `CG_SmoothCameraZ`: what is left of the step's ease at `time`.
    fn step_left(&self, time: i32) -> f32 {
        let since = time.wrapping_sub(self.step_start);
        if self.step_change == 0.0 || since < 0 {
            return 0.0;
        }
        let lerp = (since as f32 / STEP_SMOOTH_MS as f32).min(1.0);
        (1.0 - lerp) * self.step_change
    }

    /// Forgets the last frame and any correction in flight.
    pub fn reset(&mut self) {
        self.last = None;
        self.cut = None;
        self.correction.error = Vec3::ZERO;
        self.old_velocity.clear();
        self.view = None;
        self.replay = None;
        self.step_change = 0.0;
        self.provisional = 0.0;
        self.aim = Default::default();
        self.aim_time = 0;
        self.aims.clear();
        self.views.clear();
        self.damage_event = None;
        self.level_time = None;
        self.frame_ms = 0;
    }

    /// The next frame replays every cmd, as retail's does.
    #[cfg(test)]
    pub fn drop_replay(&mut self) {
        self.replay = None;
    }

    #[cfg(test)]
    pub fn drawn_error(&self, now_ms: f64) -> f32 {
        self.correction.drawn(now_ms).length()
    }
}

/// One cmd as the server's think runs it: the steps the eye took.
fn step(
    ps: &mut PlayerState,
    cmd: &Cmd,
    oldcmd: &mut Cmd,
    world: &dyn PmWorld,
    rules: Rules,
    weapon: WeaponMove,
    defs: Option<&dyn WeaponDefs>,
) -> Vec<(i32, f32)> {
    let mut pm = Pmove::new(ps, *cmd, *oldcmd, world, rules);
    pm.weapon = weapon;
    pm.defs = defs;
    pmove::pmove(&mut pm);
    *oldcmd = *cmd;
    pm.view_steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_cod4::hud::{CS_CODINFO, CS_CODINFO_VALUE};

    fn mirror(pairs: &[(&str, &str)]) -> impl Fn(u16) -> &'static [u8] {
        // Leaked so the closure can hand out the `&[u8]` the mirror readers take.
        let leak = |s: &str| -> &'static str { Box::leak(s.to_owned().into_boxed_str()) };
        let pairs: Vec<(&'static str, &'static str)> =
            pairs.iter().map(|(n, v)| (leak(n), leak(v))).collect();
        move |i| {
            let k = usize::from(i.wrapping_sub(CS_CODINFO));
            let v = usize::from(i.wrapping_sub(CS_CODINFO_VALUE));
            match (pairs.get(k), pairs.get(v)) {
                (Some((n, _)), _) if i < CS_CODINFO_VALUE => n.as_bytes(),
                (_, Some((_, v))) if i >= CS_CODINFO_VALUE => v.as_bytes(),
                _ => &[],
            }
        }
    }

    /// The `field: value` pairs of a derived `Debug` struct, by field.
    fn fields(debug: String) -> std::collections::BTreeMap<String, String> {
        let body = &debug[debug.find('{').unwrap() + 1..debug.rfind('}').unwrap()];
        body.split(", ")
            .filter_map(|f| f.trim().split_once(": "))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// The fields `got` holds apart from `base`.
    fn moved<T: std::fmt::Debug>(base: &T, got: &T) -> Vec<String> {
        let (a, b) = (fields(format!("{base:?}")), fields(format!("{got:?}")));
        b.into_iter()
            .filter(|(k, v)| a.get(k) != Some(v))
            .map(|(k, _)| k)
            .collect()
    }

    #[test]
    fn each_mirrored_lean_dvar_lands_in_its_own_field() {
        let base = LeanDvars::default();
        let mut seen = std::collections::BTreeSet::new();
        for side in ["left", "right", "crouch_left", "crouch_right"] {
            for kind in ["shift", "rotate"] {
                let name = format!("player_lean_{kind}_{side}");
                let (rules, got) = from_mirror(mirror(&[(&name, "3.25")]));
                assert_eq!(rules, Rules::default(), "{name}");
                let moved = moved(&base, &got);
                assert_eq!(moved.len(), 1, "{name} moved {moved:?}");
                assert!(seen.insert(moved[0].clone()), "{name}: {}", moved[0]);
            }
        }
    }

    /// Snapshot times wrap as retail's do.
    #[test]
    fn a_level_time_across_the_i32_wrap_does_not_overflow() {
        let mut p = Cod4Predictor {
            level_time: Some(i32::MIN + 5),
            frame_ms: 50,
            ..Cod4Predictor::default()
        };
        let _ = p.level_at(i32::MAX);
        p.level_time = Some(i32::MAX - 5);
        assert!(p.level_at(i32::MIN + 100).is_some());
    }

    /// A NaN or an infinity is dropped for the default.
    #[test]
    fn mirrored_dvars_keep_their_domain() {
        let pairs = [
            ("mantle_view_yawcap", "-5"),
            ("bg_prone_yawcap", "1e30"),
            ("friction", "nan"),
            ("stopspeed", "inf"),
            ("jump_height", "45"),
            ("bg_bobAmplitudeStanding", "0.05 7"),
            ("bg_bobAmplitudeDucked", "0.5"),
            ("bg_bobAmplitudeProne", "nan 0.1"),
            ("bg_bobAmplitudeSprinting", "0.1 0.1 0.1"),
        ];
        let (r, _) = from_mirror(mirror(&pairs));
        let d = Rules::default();
        assert_eq!(r.mantle_view_yawcap, 0.0);
        assert_eq!(r.prone_yawcap, 360.0);
        assert_eq!((r.friction, r.stopspeed), (d.friction, d.stopspeed));
        assert_eq!(r.jump_height, 45.0);
        let bob = Bob {
            standing: [0.05, 1.0],
            ducked: [0.5, 0.0],
            ..d.bob
        };
        assert_eq!(r.bob, bob, "two floats, one, a NaN, three");
    }

    /// The 8-bit wrap included.
    #[test]
    fn new_events_picks_new_and_corrected_slots() {
        let ring = |sequence, events| Ring {
            owner: ViewOwner::life(0, 1),
            sequence,
            events,
        };
        let cases = [
            (ring(10, [1, 2, 3, 4]), ring(10, [1, 2, 3, 4]), vec![]),
            (ring(12, [1, 2, 3, 4]), ring(10, [1, 2, 3, 4]), vec![2, 3]),
            (
                ring(12, [1, 2, 3, 4]),
                ring(4, [1, 2, 3, 4]),
                vec![0, 1, 2, 3],
            ),
            (ring(10, [1, 9, 3, 4]), ring(10, [1, 2, 3, 4]), vec![1]),
            (ring(10, [9, 2, 3, 4]), ring(9, [1, 2, 3, 4]), vec![0, 1]),
            (
                ring(11, [9, 2, 3, 9]),
                ring(10, [1, 2, 3, 4]),
                vec![3, 0, 2],
            ),
            (
                ring(2, [5, 6, 3, 4]),
                ring(254, [1, 2, 3, 4]),
                vec![2, 3, 0, 1],
            ),
            (
                ring(2, [5, 6, 3, 4]),
                ring(255, [5, 2, 3, 4]),
                vec![3, 0, 1],
            ),
            (ring(40, [1, 2, 3, 4]), ring(100, [1, 2, 3, 4]), vec![]),
            (ring(3, [1, 2, 3, 4]), ring(0, [1, 2, 3, 4]), vec![0, 1, 2]),
        ];
        for (ps, old, want) in cases {
            assert_eq!(new_events(&ps, &old), want, "{ps:?} against {old:?}");
        }
    }

    use vcod_cod4::pmove::testing::FLOOR;

    /// A frame with no mover.
    const STILL: Movers = Movers {
        paths: Vec::new(),
        snap: 0,
        time: 0,
    };

    /// Over a base whose class script set the move scale, as the server's does.
    fn wire_of(snap: &PlayerState) -> delta::PlayerState {
        let mut base = delta::PlayerState::default();
        let k = vcod_cod4::net::fields::PLAYER_STATE
            .iter()
            .find(|f| f.name == "moveSpeedScaleMultiplier")
            .unwrap()
            .word();
        base.words[k] = 1f32.to_bits();
        snap.to_wire(&base)
    }

    /// On a fresh predictor with a rifle's scales: the state and the cmds it ran.
    fn predict_once(snap: &PlayerState, cmds: &[Cmd]) -> (PlayerState, u64) {
        let mut p = Cod4Predictor::default();
        let w = |_| WeaponMove {
            move_speed_scale: 1.0,
            ads_move_speed_scale: 0.5,
            sprint_duration_scale: 1.0,
        };
        let (wire, rules) = (wire_of(snap), Rules::default());
        let got = p.predict(
            &wire,
            (0, 0, 0),
            cmds,
            None,
            &FLOOR,
            &[],
            &STILL,
            rules,
            &w,
            None,
            0.0,
        );
        (got.ps, p.stats.cmds_run)
    }

    /// cod4-netfields.md 14.3.3.
    #[test]
    fn a_repeated_stamp_runs_once() {
        let mut snap = PlayerState::spawn(Vec3::new(0.0, 0.0, 0.125), 0.0, 1000);
        snap.ground_entity_num = pmove::ENTITYNUM_WORLD;
        let jump = Cmd {
            server_time: 1016,
            forward_move: 127,
            buttons: pmove::button::JUMP,
            ..Cmd::default()
        };
        let (once, run_once) = predict_once(&snap, &[jump]);
        let (twice, run_twice) = predict_once(&snap, &[jump, jump]);
        assert_eq!((run_once, run_twice), (1, 1));
        assert_eq!(twice.event_sequence, once.event_sequence);
        assert_eq!(twice.origin, once.origin);
    }

    /// `update_prone_still` reads the push off `oldcmd`.
    #[test]
    fn the_old_cmd_is_the_first_of_its_stamp() {
        let mut snap = PlayerState::spawn(Vec3::new(0.0, 0.0, 0.125), 0.0, 1000);
        snap.ground_entity_num = pmove::ENTITYNUM_WORLD;
        snap.pm_flags |= pmove::pmf::PRONE | pmove::pmf::PRONE_STILL | pmove::pmf::SIGHT;
        let cmd = |t: i32, forward_move: i8| Cmd {
            server_time: t,
            forward_move,
            buttons: pmove::button::PRONE | pmove::button::ADS_MODE,
            ..Cmd::default()
        };
        let (still, pushed) = (cmd(1000, 0), cmd(1000, 127));
        let next = cmd(1016, 127);
        let (server, _) = predict_once(&snap, &[still, next]);
        let (sent, _) = predict_once(&snap, &[still, pushed, next]);
        let (other, _) = predict_once(&snap, &[pushed, next]);
        assert_ne!(
            server.pm_flags, other.pm_flags,
            "the push decides the flags"
        );
        assert_eq!(sent.pm_flags, server.pm_flags);
        // A stamp that ran back behind the last run one at a re-peg.
        let (ran_back, _) = predict_once(&snap, &[still, cmd(900, 127), next]);
        assert_eq!(ran_back.pm_flags, server.pm_flags);
    }

    #[test]
    fn a_correction_eases_out_over_the_decay() {
        let mut p = Cod4Predictor::default();
        let mut snap = PlayerState::spawn(Vec3::new(0.0, 0.0, 0.125), 0.0, 1000);
        snap.ground_entity_num = pmove::ENTITYNUM_WORLD;
        // `to_wire` writes what pmove owns; the class script's scale is the
        // server's.
        let mut base = delta::PlayerState::default();
        let k = vcod_cod4::net::fields::PLAYER_STATE
            .iter()
            .find(|f| f.name == "moveSpeedScaleMultiplier")
            .unwrap()
            .word();
        base.words[k] = 1f32.to_bits();
        let wire = snap.to_wire(&base);
        let run = |t: i32| Cmd {
            server_time: t,
            forward_move: 127,
            ..Cmd::default()
        };
        let cmds: Vec<Cmd> = (1..=6).map(|k| run(1000 + 16 * k)).collect();
        // A rifle's scales: weapon 0 moves nothing.
        let w = |_| WeaponMove {
            move_speed_scale: 1.0,
            ads_move_speed_scale: 0.5,
            sprint_duration_scale: 1.0,
        };
        let cut = (0, 0, 0);
        let rules = Rules::default();
        let a = p.predict(
            &wire,
            cut,
            &cmds,
            None,
            &FLOOR,
            &[],
            &STILL,
            rules,
            &w,
            None,
            0.0,
        );
        assert!(a.ps.origin.x > 1.0, "ran {:?}", a.ps.origin);
        // The same snapshot again: no correction.
        p.predict(
            &wire,
            cut,
            &cmds,
            None,
            &FLOOR,
            &[],
            &STILL,
            rules,
            &w,
            None,
            16.0,
        );
        assert_eq!(p.stats.missed, 0);
        // A snapshot that puts the body 5 units aside at the same cmds.
        let mut moved = snap.clone();
        moved.origin.y += 5.0;
        let wire2 = moved.to_wire(&base);
        let b = p.predict(
            &wire2,
            cut,
            &cmds,
            None,
            &FLOOR,
            &[],
            &STILL,
            rules,
            &w,
            None,
            32.0,
        );
        assert_eq!(p.stats.missed, 1);
        assert!((b.origin.y - b.ps.origin.y + 5.0 * (1.0 - 16.0 / 100.0)).abs() < 1e-3);
        assert!(p.drawn_error(16.0 + 100.0) == 0.0);
        // A cut drops it.
        p.predict(
            &wire2,
            (2, 0, 0),
            &cmds,
            None,
            &FLOOR,
            &[],
            &STILL,
            rules,
            &w,
            None,
            48.0,
        );
        assert_eq!(p.drawn_error(48.0), 0.0);
    }

    /// [`FLOOR`], mover 177 past `y` 35 with `wheel`, and what stands on it.
    struct Ground<'a> {
        solids: Solids<'a>,
        wheel: bool,
    }

    impl PmWorld for Ground<'_> {
        fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, p: u32, m: u32) -> Tr {
            let mut t = FLOOR.trace(start, end, mins, maxs, p, m);
            if self.wheel && start.y > 35.0 && t.entity_num == pmove::ENTITYNUM_WORLD as u32 {
                t.entity_num = 177;
            }
            self.solids.fold(t, start, end, mins, maxs, p, m)
        }
    }

    /// A run in circles over a snapshot each 50 ms, one of them 5 units off, beside a predictor
    /// that replays every cmd each frame. The server's bob changes at 1708.
    #[test]
    fn a_frame_runs_only_the_new_cmds_and_draws_a_full_replays_view() {
        let bounds = |r: f32| vcod_cod4::collision::Submodel {
            mins: Vec3::splat(-r),
            maxs: Vec3::splat(r),
            radius: r * 3f32.sqrt(),
            leaf: vcod_common::clipmap::CLeaf {
                first_aabb: 0,
                aabb_count: 0,
                brush_contents: 0,
                terrain_contents: 0,
                mins: Vec3::ZERO,
                maxs: Vec3::ZERO,
                brush_node: 0,
            },
        };
        let clip = open_clip(vec![bounds(0.0), bounds(300.0)]);
        let man = 15 | (1 << 8) | ((70 + 32) << 16);
        let wide = 255 | (1 << 8) | ((70 + 32) << 16);
        let body = |solid, at: Vec3, turn: f32| {
            Solid::of(9, true, solid, 0, 1, at, Vec3::Y * turn).unwrap()
        };
        type Stand<'a> = &'a dyn Fn(f32) -> Solid;
        // Whether the kept state outlives a frame: `None` on and off the wheel.
        let cases: [(&str, Option<bool>, Stand); 6] = [
            ("a turning wheel stepped on", None, &|k| {
                body(man, Vec3::new(1000.0 + k, 0.0, 0.0), 0.0)
            }),
            ("a runner far off", Some(true), &|k| {
                body(man, Vec3::new(1000.0 + k, 0.0, 0.0), 0.0)
            }),
            ("a man who turns beside", Some(true), &|k| {
                body(man, Vec3::new(0.0, 60.0, 0.0), k)
            }),
            ("a runner in the way", Some(false), &|k| {
                body(man, Vec3::new(60.0 - 0.03 * k, 40.0, 0.0), 0.0)
            }),
            ("a wide box whose middle is far", Some(false), &|k| {
                body(wide, Vec3::new(0.0, 300.0 - 0.01 * k, 0.0), 0.0)
            }),
            ("a turning brush whose middle is far", Some(false), &|k| {
                body(SOLID_BMODEL, Vec3::new(0.0, 400.0, 0.0), 45.0 + k)
            }),
        ];
        let w = |_| WeaponMove {
            move_speed_scale: 1.0,
            ads_move_speed_scale: 0.5,
            sprint_duration_scale: 1.0,
        };
        for (name, keeps, stand) in cases {
            let mut rules = Rules::default();
            let (mut p, mut full) = (Cod4Predictor::default(), Cod4Predictor::default());
            let mut server = PlayerState::spawn(Vec3::new(0.0, 0.0, 0.125), 0.0, 1000);
            server.ground_entity_num = pmove::ENTITYNUM_WORLD;
            let mut snap = wire_of(&server);
            let (mut cmds, mut acked, mut old) = (Vec::<Cmd>::new(), 0, Cmd::default());
            for t in (1004..2000).step_by(4) {
                let solids = [stand((t - 1000) as f32)];
                let solids = Solids {
                    clip: &clip,
                    solids: &solids,
                };
                let placed = solids.placed();
                let world = Ground {
                    solids,
                    wheel: keeps.is_none(),
                };
                let own = Cmd {
                    server_time: t,
                    angles: [0, ((t - 1000) * 60) as u16, 0],
                    forward_move: 127,
                    buttons: if t % 400 < 100 {
                        pmove::button::JUMP
                    } else {
                        0
                    },
                    ..Cmd::default()
                };
                let new_cmd = t % 8 == 0;
                if new_cmd {
                    cmds.push(own);
                }
                let new_rules = t == 1708;
                if new_rules {
                    rules.bob.standing = [0.05, 0.05];
                }
                let new_snap = t % 50 == 0;
                if new_snap {
                    while cmds.get(acked).is_some_and(|c| c.server_time <= t - 60) {
                        step(
                            &mut server,
                            &cmds[acked],
                            &mut old,
                            &world,
                            rules,
                            w(0),
                            None,
                        );
                        acked += 1;
                    }
                    if t == 1500 {
                        server.origin.x -= 5.0;
                    }
                    snap = wire_of(&server);
                }
                let spin = Trajectory2 {
                    tr_type: vcod_cod2::trajectory::TR_LINEAR,
                    tr_time: 1000,
                    tr_duration: 0,
                    base: Vec3::ZERO,
                    delta: Vec3::Y * 90.0,
                };
                let still = Trajectory2 {
                    delta: Vec3::ZERO,
                    ..spin
                };
                let movers = Movers {
                    paths: vec![(177, still, spin)],
                    snap: t / 50 * 50,
                    time: t,
                };
                full.drop_replay();
                let ran = [&mut p, &mut full].map(|p| {
                    let before = p.stats.cmds_run;
                    let v = p.predict(
                        &snap,
                        (0, 0, 0),
                        &cmds,
                        Some(&own),
                        &world,
                        &placed,
                        &movers,
                        rules,
                        &w,
                        None,
                        f64::from(t),
                    );
                    let st = PredictStats {
                        cmds_run: 0,
                        ..p.stats
                    };
                    (p.stats.cmds_run - before, format!("{v:?} {st:?}"))
                });
                assert_eq!(ran[0].1, ran[1].1, "{name} at {t}");
                let want = match keeps {
                    Some(true) if !new_snap && !new_rules => u64::from(new_cmd),
                    Some(_) => ran[1].0,
                    None => continue,
                };
                assert_eq!(ran[0].0, want, "{name} at {t}");
            }
            assert!(p.stats.missed > 0, "{name}: the snapshot off by 5");
        }
    }

    /// The slab as entity 177, its top at this height.
    struct Slab(f32);

    impl PmWorld for Slab {
        fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, p: u32, m: u32) -> Tr {
            let down = Vec3::Z * self.0;
            let mut t = FLOOR.trace(start - down, end - down, mins, maxs, p, m);
            if t.entity_num == pmove::ENTITYNUM_WORLD as u32 {
                t.entity_num = 177;
            }
            t
        }
    }

    /// `CG_AdjustPositionForMover` in `CG_PredictPlayerState` (iw3mp.exe 0x447443, 0x4474fb): a
    /// slab the server carries the player on, met where it is at the frame's time. The mouse turns
    /// him too.
    #[test]
    fn a_mover_carries_its_rider() {
        let w = |_| WeaponMove {
            move_speed_scale: 1.0,
            ads_move_speed_scale: 0.5,
            sprint_duration_scale: 1.0,
        };
        for (speed, spin) in [
            (Vec3::Z * 100.0, 0.0),
            (Vec3::Z * -100.0, 0.0),
            (Vec3::X * 100.0, 90.0),
        ] {
            let path = |delta: Vec3| Trajectory2 {
                tr_type: vcod_cod2::trajectory::TR_LINEAR,
                tr_time: 1000,
                tr_duration: 0,
                base: Vec3::ZERO,
                delta,
            };
            let at = |t: i32| (t - 1000) as f32 / 1000.0;
            let mut p = Cod4Predictor::default();
            let mut cmds = Vec::new();
            for t in (1100..1600).step_by(10) {
                let mouse = (t - 1100) as u16 * 50;
                cmds.push(Cmd {
                    server_time: t,
                    angles: [0, mouse, 0],
                    ..Cmd::default()
                });
                let to = t / 50 * 50 + 50;
                let spot = speed * at(to) + Vec3::Z * 0.125;
                let mut snap = PlayerState::spawn(spot, 0.0, to - 60);
                snap.ground_entity_num = 177;
                snap.delta_angles[1] = spin * at(to);
                let movers = Movers {
                    paths: vec![(177, path(speed), path(Vec3::Y * spin))],
                    snap: to,
                    time: t,
                };
                let (wire, world) = (wire_of(&snap), Slab(speed.z * at(t)));
                let (rules, now) = (Rules::default(), f64::from(t));
                let cut = (0, 0, 0);
                let v = p.predict(
                    &wire,
                    cut,
                    &cmds,
                    None,
                    &world,
                    &[],
                    &movers,
                    rules,
                    &w,
                    None,
                    now,
                );
                assert_eq!(v.ps.ground_entity_num, 177, "off the slab at {t}, {speed}");
                let off = v.origin - (speed * at(t) + Vec3::Z * 0.125);
                assert!(off.length() < 0.01, "{off} off at {t}, {speed}");
                // The cmd's angles over the `delta_angles` a server has at the cmd's time.
                let yaw = f32::from(mouse) * (360.0 / 65536.0) + spin * at(t);
                let off = vcod_common::x87::angle_normalize180_floor(v.ps.view_angles[1] - yaw);
                assert!(off.abs() < 0.01, "the view {off} off at {t}, {spin}");
            }
            assert_eq!(p.stats.missed, 0, "{speed}");
        }
    }

    /// A packed `solid`'s box is a unit inside the player's.
    #[test]
    fn a_packed_solid_is_a_unit_inside_its_box() {
        // `SV_LinkEntity`'s packing of (-15,-15,0)..(15,15,70).
        let solid = 15 | (1 << 8) | ((70 + 32) << 16);
        let s = Solid::of(3, true, solid, 0, 0, Vec3::new(64.0, 0.0, 0.0), Vec3::ZERO).unwrap();
        let SolidKind::Box { mins, maxs, .. } = s.kind else {
            panic!("a box");
        };
        assert_eq!(
            (mins, maxs),
            (Vec3::new(-14.0, -14.0, 1.0), Vec3::new(14.0, 14.0, 69.0))
        );
    }

    /// A world with nothing to meet but its `submodels`.
    fn open_clip(submodels: Vec<vcod_cod4::collision::Submodel>) -> ClipMap {
        use vcod_common::clipmap::{self, BrushNode, CLeaf, CNode, CPlane};
        let world = clipmap::ClipMap {
            planes: vec![CPlane {
                normal: Vec3::Z,
                dist: -1000.0,
                kind: 2,
                signbits: 0,
            }],
            nodes: vec![CNode {
                plane: 0,
                children: [-1, -1],
            }],
            leafs: vec![CLeaf {
                first_aabb: 0,
                aabb_count: 0,
                brush_contents: 0,
                terrain_contents: 0,
                mins: Vec3::splat(-1.0),
                maxs: Vec3::splat(1.0),
                brush_node: 0,
            }],
            brush_nodes: vec![BrushNode::Leaf {
                first: 0,
                count: 0,
                contents: 0,
            }],
            leaf_brush_list: Vec::new(),
            brushes: Vec::new(),
            materials: Vec::new(),
            verts: Vec::new(),
            edges: Vec::new(),
            tris: Vec::new(),
            borders: Vec::new(),
            partitions: Vec::new(),
            aabbs: Vec::new(),
            indexed: None,
            reach: Default::default(),
        };
        ClipMap::new("empty".into(), 0, world, submodels, Vec::new())
    }

    /// A placed gunner's point trace (`CG_Trace`).
    #[test]
    fn the_client_trace_meets_a_body_but_the_passed_one() {
        let clip = open_clip(Vec::new());
        let solid = 15 | (1 << 8) | ((70 + 32) << 16);
        let body = Solid::of(3, true, solid, 0, 0, Vec3::new(64.0, 0.0, 0.0), Vec3::ZERO).unwrap();
        let world = Solids {
            clip: &clip,
            solids: &[body],
        };
        let (start, end) = (Vec3::new(64.0, 0.0, 100.0), Vec3::new(64.0, 0.0, 0.0));
        let t = |pass| world.trace_client(start, end, Vec3::ZERO, Vec3::ZERO, pass, 0x281_0011);
        let met = t(1);
        assert_eq!((met.entity_num, met.contents), (3, CONTENTS_BODY));
        assert!((0.3..0.32).contains(&met.fraction), "{}", met.fraction);
        assert_eq!(t(3).fraction, 1.0);
    }
}

/// Needs `mods/ModWarfare`. A millisecond field may read one over the zone's (cod4-fastfile.md,
/// "Weapon files").
#[cfg(test)]
#[test]
fn cod4_weapon_files_replace_the_zone_defs_under_a_mod() {
    let Some(install) = vcod_cod4::testing::cod4_mod_install() else {
        return;
    };
    let g = Some("mods/ModWarfare");
    let mut world = crate::cod4_fly::load_world(install.home(), "mp_crash").unwrap();
    let zone = world.defs.clone();
    let fs = crate::cod4_fly::open_fs(install.home(), g, Some("mp_crash")).unwrap();
    let files = vcod_cod4::weapon_file::load_overlay(&fs, &fs, zone.keys().cloned());
    world.overlay_weapon_files(&files);
    let n = files.len();
    assert!(n >= zone.len(), "{n} of {} weapons", zone.len());
    // 0.065 s: 64 in the zone, 65 off the file and on retail under a mod.
    let fire = |defs: &HashMap<String, (WeaponDef, [String; 3])>| {
        defs.get("m16_mp").map(|(d, _)| d.fire_time)
    };
    assert_eq!(fire(&zone), Some(64));
    assert_eq!(fire(&world.defs), Some(65));
    // The HUD reads the same files: its defs and its ammo and clip slots
    // are prediction's (and the server's, `level_defs`).
    let hud = vcod_cod4::hud::HudAssets::load(&install.with_fs_game(g), "mp_crash").unwrap();
    assert_eq!(hud.weapon_hud["m16_mp"].def.fire_time, 65);
    let mut list: Vec<String> = world.defs.keys().cloned().collect();
    list.sort();
    let slots: Vec<(usize, usize)> = world.level_defs(&list)[1..]
        .iter()
        .map(|d| (d.ammo_index, d.clip_index))
        .collect();
    assert_eq!(vcod_cod4::hud::ammo_slots(&list, &hud.weapon_hud), slots);
}
