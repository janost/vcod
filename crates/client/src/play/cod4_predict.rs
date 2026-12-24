//! CoD4 1.7 client-side prediction: `CG_PredictPlayerState`.
//! Every frame the drawn pair's newer
//! playerstate (`cg.nextSnap`) is rebuilt for `vcod_cod4::pmove`
//! ([`PlayerState::from_wire`]) and every cmd past its `commandTime` up to
//! the frame's is stepped on top through `player_step`, the server's own
//! move, over the level's `ClipMap` and the snapshot's solid entities
//! ([`Solids`]). The frame's own cmd, stamped at the frame's time, goes on
//! last; it is not kept (a capture's client, and vcod live, send cmds
//! less often than a frame, so the next frame builds its own off the same
//! cmds). What a new snapshot corrects eases out
//! over `cg_errordecay`, and a step up or down eases the eye over
//! `cg_viewZSmoothingTime` (`CG_SmoothCameraZ`; docs/research/cod4-client-view.md 5).
//!
//! `oldVelocity` is not on the wire: the predictor carries what its own
//! last replay reached at the snapshot's `commandTime`, as CoD2's does
//! (`play::cod2_predict`). The mantle runs in the replayed cmds as on
//! the server, its clips installed with the world ([`Cod4World`]). The
//! weapon half runs with the level's weapon defs ([`Cod4World::level_defs`]),
//! and the predicted ring's new events fire the frame the replay raises
//! them ([`new_events`], `CG_CheckPlayerstateEvents`). Item pickups are
//! not predicted.

use crate::play::predict::{Correction, OldVelocity};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use anyhow::Result;
use glam::Vec3;
use vcod_cod4::assets::Assets;
use vcod_cod4::assets::model::XModelCollSurf;
use vcod_cod4::collision::ClipMap;
use vcod_cod4::hud::{CS_CODINFO, CS_CODINFO_VALUE};
use vcod_cod4::net::delta;
use vcod_cod4::net::parse::Gamestate;
use vcod_cod4::pmove::weapon::{WeaponDef, WeaponDefs};
use vcod_cod4::pmove::{
    self, CONTENTS_BODY, Cmd, PlayerState, PmWorld, Pmove, Rules, Tr, WeaponMove,
};
use vcod_common::playerpose::LeanDvars;

/// `cg_errordecay`'s default: `Dvar_RegisterFloat` (iw3mp.exe 0x43c3d6)
/// of the name at 0x6ca2cc with the float 100.0 at 0x6f9e58
/// `cg_viewZSmoothingMin`, `Max` and `Time` (seconds) at their registered
/// defaults.
const STEP_SMOOTH_MIN: f32 = 1.0;
const STEP_SMOOTH_MAX: f32 = 16.0;
const STEP_SMOOTH_MS: i32 = 100;
/// `CMD_BACKUP`: the cmds a client keeps.
pub const CMD_BACKUP: usize = 128;

/// What prediction moves through: the level's clip map and every weapon's
/// move scales, by name. The four weapon maps are keyed by lower-case
/// name; look a weapon up through [`Cod4World::weapon_move`],
/// [`Cod4World::is_primary`], [`Cod4World::def`] and [`Cod4World::kick`].
pub struct Cod4World {
    pub clip: Arc<ClipMap>,
    pub weapons: HashMap<String, WeaponMove>,
    /// The weapons `weapnext` walks: `inventoryType` (WeaponDef +316,
    /// cod4-gsc.md 7) 0, a primary.
    pub primaries: HashSet<String>,
    /// Each weapon's def for the weapon half, by lower-case name, with its
    /// `ammoName`, `clipName` and `altWeapon`.
    pub defs: HashMap<String, (WeaponDef, [String; 3])>,
    /// The zones' shellshock records (`shock/<name>.shock` rawfiles) by
    /// lower-case name (`vcod_cod4::shock`).
    pub shocks: HashMap<String, vcod_cod4::shock::ShockParms>,
    /// Each weapon's recoil keys by name (`play::cod4_kick`).
    pub kicks: HashMap<String, crate::play::recoil::KickDef>,
    /// The corpses' ragdoll def, `ragdoll.cfg`'s def 1 off the search path
    /// ([`Cod4World::read_ragdoll`]); `None` leaves corpses on their death
    /// anims.
    pub ragdoll: Option<Arc<vcod_cod4::ragdoll::RagdollDef>>,
    /// Each xmodel's collision surfaces by lower-case name, the zones'
    /// first: what a script model's rounds meet (`CG_LocationalTraceDObj`).
    pub model_coll: HashMap<String, Arc<Vec<XModelCollSurf>>>,
    /// Each xmodel with a physics preset by lower-case name: what a
    /// `physicsLaunch`ed part flies as (`play::cod4_physics`).
    pub parts: HashMap<String, Arc<vcod_cod4::ode::obj::PhysModel>>,
    /// The impact sound rows' alias prefixes (`ode::obj::Presets`).
    pub impact_prefixes: Vec<String>,
    /// The effects with physics model elements by [`crate::cod4_fx::key`]
    /// (`vcod_cod4::fx_phys`), which world 1 spawns.
    pub fx_phys: HashMap<String, Arc<vcod_cod4::fx_phys::PhysEffect>>,
    /// The map's dynamic entities' defs (`vcod_cod4::dynent`).
    pub dynents: Arc<Vec<vcod_cod4::dynent::DynDef>>,
    /// The mantle clips out of these zones, which prediction mantles along.
    pub mantle: Option<&'static vcod_cod4::pmove::mantle::MantleAnims>,
    /// The map's comworld lights, what an `ET_PRIMARY_LIGHT` rewrites
    /// (`vcod_cod4::light_entity`).
    pub primary_lights: Arc<Vec<vcod_cod4::map::PrimaryLight>>,
}

impl Cod4World {
    /// The clip map of `map` (a walked map zone), the models it only names
    /// out of `zones`, and the weapons of `zones`, the first naming one
    /// winning; the mantle clips are read
    /// out of `zones` ([`vcod_cod4::pmove::mantle::install`]).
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
                        vcod_cod4::shock::ShockParms::from_text(&String::from_utf8_lossy(&r.data))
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
                    .or_insert_with(|| Arc::new(x.coll.clone()));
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

    /// `exec ragdoll.cfg` (iw3mp.exe's start-up, `iw_00.iwd` on a stock
    /// install) off `fs`: its MP def into [`Self::ragdoll`]. Returns
    /// whether it built one.
    pub fn read_ragdoll(&mut self, fs: &vcod_common::pk3::Pk3Fs) -> bool {
        let def = fs
            .read("ragdoll.cfg")
            .map(|b| vcod_cod4::ragdoll::parse_cfg(&String::from_utf8_lossy(&b)))
            .map(|mut d| std::mem::take(&mut d[vcod_cod4::ragdoll::MP_DEF]))
            .filter(|d| !d.bones.is_empty());
        self.ragdoll = def.map(Arc::new);
        self.ragdoll.is_some()
    }

    /// Under a set `fs_game` the weapons as `BG_LoadWeaponDef` reads them
    /// off the search path (`weapons/mp/<name>`, a mod's iwd over
    /// `main/`'s) in place of the zones' structs, the way vcod-server's
    /// `weapon_files_on_disk` does (cod4-fastfile.md 13): every weapon the
    /// zones carry and every file there; a missing or broken file takes
    /// `defaultweapon_mp`'s under its own name, and the zone's struct
    /// stays only when that fails too. Returns the files read, which the
    /// HUD takes too (`HudAssets::overlay_weapon_files`).
    pub fn overlay_weapon_files(
        &mut self,
        fs: &vcod_common::pk3::Pk3Fs,
    ) -> Vec<(String, vcod_cod4::weapon_file::TextWeapon)> {
        let files = vcod_cod4::weapon_file::load_overlay(fs, fs, self.defs.keys().cloned());
        for (name, t) in &files {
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
        files
    }

    /// A weapon's move scales by its name in any case.
    pub fn weapon_move(&self, name: &str) -> Option<WeaponMove> {
        self.weapons.get(&name.to_ascii_lowercase()).copied()
    }

    /// Whether `weapnext` walks a weapon, by its name in any case.
    pub fn is_primary(&self, name: &str) -> bool {
        self.primaries.contains(&name.to_ascii_lowercase())
    }

    /// A weapon's def and its ammo, clip and alt names, by its name in any
    /// case.
    pub fn def(&self, name: &str) -> Option<&(WeaponDef, [String; 3])> {
        self.defs.get(&name.to_ascii_lowercase())
    }

    /// A weapon's recoil keys by its name in any case.
    pub fn kick(&self, name: &str) -> Option<&crate::play::recoil::KickDef> {
        self.kicks.get(&name.to_ascii_lowercase())
    }

    /// The record a shellshock name loads: its own file, else
    /// `shock/default.shock`, as `BG_LoadShellShockDvars` falls back.
    pub fn shock(&self, name: &str) -> Option<&vcod_cod4::shock::ShockParms> {
        let name = name.to_ascii_lowercase();
        self.shocks
            .get(&name)
            .or_else(|| self.shocks.get("default"))
    }

    /// [`Rules::shock_slows`] for the shellshock configstrings `cs`
    /// ([`vcod_cod4::shock::CS_NAMES`], one a `shellshockIndex` from 1).
    fn shock_slows<'a>(&self, cs: impl Fn(u16) -> &'a [u8]) -> u16 {
        (1..)
            .zip(vcod_cod4::shock::CS_NAMES)
            .filter(|&(_, i)| {
                let name = String::from_utf8_lossy(cs(i));
                !name.is_empty() && self.shock(&name).is_some_and(|p| p.movement)
            })
            .fold(0, |bits, (k, _)| bits | 1u16 << k)
    }

    /// The level's weapon defs by number (0 the empty hand) off its weapon
    /// list (`CS_WEAPONS`, in registration order), each ammo and clip slot
    /// the first earlier weapon's of its name and the alt linked, as the
    /// server registers them (`BG_SetupAmmoIndexes`,
    /// `vcod_server::game::cod4::weapons`). A name no zone holds is an
    /// empty def.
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

/// What a client has fired of a playerstate's ring: whose it is, the
/// sequence and the four events (`transPlayerState_t`'s).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ring {
    /// `clientNum` and the spawn count (`stats[4]`).
    pub owner: (u32, i32),
    pub sequence: i32,
    pub events: [u32; 4],
}

impl Ring {
    /// `spawn`: the spawn count, which the predicted state does not hold.
    pub fn of(ps: &PlayerState, spawn: i32) -> Ring {
        Ring {
            owner: (ps.client_num, spawn),
            sequence: ps.event_sequence & 0xff,
            events: ps.events,
        }
    }

    pub fn of_wire(ps: &delta::PlayerState) -> Ring {
        Ring {
            owner: (ps.word(vcod_cod4::ps_word!("clientNum")), ps.stats[4]),
            sequence: (ps.word(vcod_cod4::ps_word!("eventSequence")) & 0xff) as i32,
            events: vcod_cod4::ps_word!(4 "events").map(|w| ps.word(w)),
        }
    }
}

/// `CG_CheckPlayerstateEvents` (`iw3mp.exe` 0x446170, client-view doc
/// 5.4): the ring slots of `ps` to fire against `old`, oldest first. Of
/// the newest four sequences, every one from `old`'s on, and before it
/// each of the three under it whose event differs from `old`'s (a
/// prediction the snapshot corrected). Sequences are the wire's 8 bits:
/// an old one more than 64 past the new has wrapped and reads 256 lower.
/// Another client's ring or another spawn's fires nothing.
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

/// The server's dvars the client moves and poses by, read off the mirror
/// once per [`Gamestate::mirror_version`].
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

/// Mirror slot `i`'s dvar name, folded into `buf`, and its value as a
/// finite float; `None` for an empty slot, a name longer than any dvar the
/// readers know, or a value that is no finite float. Allocates nothing.
fn mirror_slot<'a, 'b>(
    cs: &impl Fn(u16) -> &'a [u8],
    i: u16,
    buf: &'b mut [u8; 64],
) -> Option<(&'b str, f32)> {
    let name = cs(i);
    let dst = buf.get_mut(..name.len()).filter(|_| !name.is_empty())?;
    dst.copy_from_slice(name);
    dst.make_ascii_lowercase();
    let name = std::str::from_utf8(dst).ok()?;
    let value = std::str::from_utf8(cs(i + CS_CODINFO_VALUE - CS_CODINFO)).ok()?;
    let v = value.trim().parse::<f32>().ok().filter(|v| v.is_finite())?;
    Some((name, v))
}

/// The movement dvars and the lean dvars the body controllers read off the
/// server's mirror (`CS_CODINFO` names, the values 128 slots on): what a
/// name the mirror carries says, a movement one held to its domain
/// (cod4-pmove.md 12, cod4-player-anims.md 8), the rest 1.7's defaults.
fn from_mirror<'a>(cs: impl Fn(u16) -> &'a [u8]) -> (Rules, LeanDvars) {
    let mut r = Rules::default();
    let mut lean = LeanDvars::default();
    let mut buf = [0u8; 64];
    for i in CS_CODINFO..CS_CODINFO_VALUE {
        let Some((name, v)) = mirror_slot(&cs, i, &mut buf) else {
            continue;
        };
        const FREE: (f32, f32) = (f32::MIN, f32::MAX);
        let (slot, lo, hi) = match name {
            "player_lean_shift_left" => (&mut lean.shift_left, FREE.0, FREE.1),
            "player_lean_shift_right" => (&mut lean.shift_right, FREE.0, FREE.1),
            "player_lean_shift_crouch_left" => (&mut lean.shift_crouch_left, FREE.0, FREE.1),
            "player_lean_shift_crouch_right" => (&mut lean.shift_crouch_right, FREE.0, FREE.1),
            "player_lean_rotate_left" => (&mut lean.rotate_left, FREE.0, FREE.1),
            "player_lean_rotate_right" => (&mut lean.rotate_right, FREE.0, FREE.1),
            "player_lean_rotate_crouch_left" => (&mut lean.rotate_crouch_left, FREE.0, FREE.1),
            "player_lean_rotate_crouch_right" => (&mut lean.rotate_crouch_right, FREE.0, FREE.1),
            "friction" => (&mut r.friction, 0.0, 100.0),
            "stopspeed" => (&mut r.stopspeed, 0.0, 1000.0),
            "inertiamax" => (&mut r.inertia_max, 0.0, 1000.0),
            "inertiaangle" => (&mut r.inertia_angle, -1.0, 1.0),
            "jump_height" => (&mut r.jump_height, 0.0, 1000.0),
            "jump_stepsize" => (&mut r.jump_step_size, 0.0, 64.0),
            "jump_ladderpushvel" => (&mut r.jump_ladder_push_vel, 0.0, 1024.0),
            "jump_spreadadd" => (&mut r.jump_spread_add, 0.0, 512.0),
            "bg_ladder_yawcap" => (&mut r.ladder_yawcap, 0.0, 360.0),
            "bg_prone_yawcap" => (&mut r.prone_yawcap, 0.0, 360.0),
            "player_view_pitch_up" => (&mut r.view_pitch_up, 0.0, 90.0),
            "player_view_pitch_down" => (&mut r.view_pitch_down, 0.0, 90.0),
            "bg_falldamageminheight" => (&mut r.fall_damage_min_height, 1.0, f32::MAX),
            "bg_falldamagemaxheight" => (&mut r.fall_damage_max_height, 1.0, f32::MAX),
            "player_movethreshhold" => (&mut r.move_threshold, 1e-8, 20.0),
            "player_footstepsthreshhold" => (&mut r.footsteps_threshold, 0.0, 50000.0),
            "player_strafespeedscale" => (&mut r.strafe_speed_scale, 0.0, 20.0),
            "player_backspeedscale" => (&mut r.back_speed_scale, 0.0, 20.0),
            "player_spectatespeedscale" => (&mut r.spectate_speed_scale, 0.0, 20.0),
            "player_sprintspeedscale" => (&mut r.sprint_speed_scale, 0.0, 5.0),
            "player_sprinttime" => (&mut r.sprint_time, 0.0, 12.8),
            "player_sprintmintime" => (&mut r.sprint_min_time, 0.0, 12.8),
            "player_sprintrechargepause" => (&mut r.sprint_recharge_pause, 0.0, 9000.0),
            "player_sprintstrafespeedscale" => (&mut r.sprint_strafe_speed_scale, 0.0, 5000.0),
            "player_sprintcamerabob" => (&mut r.sprint_camera_bob, 0.0, 2.0),
            "player_dmgtimer_maxtime" => (&mut r.dmgtimer_max_time, 0.0, f32::MAX),
            "player_meleechargefriction" => (&mut r.melee_charge_friction, f32::MIN, f32::MAX),
            "player_dmgtimer_minscale" => (&mut r.dmgtimer_min_scale, 0.0, 1.0),
            "perk_sprintmultiplier" => (&mut r.perk_sprint_multiplier, 0.0, f32::MAX),
            "perk_weapreloadmultiplier" => (&mut r.perk_weap_reload_multiplier, 0.0, 1.0),
            "perk_weapratemultiplier" => (&mut r.perk_weap_rate_multiplier, 0.0, 1.0),
            "player_burstfirecooldown" => (&mut r.burst_fire_cooldown, 0.0, 60.0),
            "bg_aimspreadmovespeedthreshold" => {
                (&mut r.aim_spread_move_speed_threshold, 0.0, 300.0)
            }
            "mantle_check_range" => (&mut r.mantle_check_range, 0.0, 128.0),
            "mantle_check_radius" => (&mut r.mantle_check_radius, 0.0, 15.0),
            "mantle_check_angle" => (&mut r.mantle_check_angle, 0.0, 180.0),
            "mantle_view_yawcap" => (&mut r.mantle_view_yawcap, 0.0, 180.0),
            "mantle_enable" => {
                r.mantle_enable = v != 0.0;
                continue;
            }
            "jump_slowdownenable" => {
                r.jump_slowdown_enable = v != 0.0;
                continue;
            }
            "player_sprintforwardminimum" => {
                r.sprint_forward_minimum = v as i32;
                continue;
            }
            _ => continue,
        };
        *slot = v.clamp(lo, hi);
    }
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
    /// `CM_TempBoxModel` of a packed `solid`, its contents: a capsule to
    /// a trace, as the server's bodies.
    Box {
        mins: Vec3,
        maxs: Vec3,
        contents: u32,
    },
    /// Inline brush model `*N`.
    Brush(usize),
    /// A script mover with no `solid`: its model's collision surfaces,
    /// which rounds meet and players never (contents 0x2080,
    /// cod4-combat.md 13.1), its `partBits` hiding parts.
    Model {
        surfs: Arc<Vec<XModelCollSurf>>,
        hidden: [u32; 4],
    },
}

impl Solid {
    /// `CG_ClipMoveToEntity`'s (iw3mp.exe 0x4593d0) box of entity
    /// `number`'s `solid` (0x4590e0: a unit inside the packed box on every
    /// side, so a unit inside the server's body; 0x459080: a player is
    /// `CONTENTS_BODY`, the rest solid), or its brush model. `None` for one
    /// that clips nothing (no `solid`, or a brush model flagged non-solid,
    /// `eFlags` 1). cod4-client-view.md 5.1.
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

/// `CG_TraceCapsule`: the world, then each solid entity but `pass` that
/// cuts the trace shorter (`CG_ClipMoveToEntities`), a packed `solid` as
/// its temp capsule.
pub struct Solids<'a> {
    pub clip: &'a ClipMap,
    pub solids: &'a [Solid],
}

impl Solids<'_> {
    /// `CG_Trace` (iw3mp.exe 0x45a230) with the world in the client's
    /// arithmetic ([`ClipMap::trace_client`]); the solids fold as the
    /// prediction's do (cod4-gsc.md 9.2.3.2).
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

    /// `CG_ClipMoveToEntities` on world trace `t`: each solid but `pass`
    /// that cuts it shorter, none once it starts solid.
    #[allow(clippy::too_many_arguments)]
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

impl PmWorld for Solids<'_> {
    fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, pass: u32, mask: u32) -> Tr {
        let t = pmove::world_tr(&self.clip.trace(start, end, mins, maxs, mask));
        self.fold(t, start, end, mins, maxs, pass, mask)
    }
}

/// What a frame's prediction gives the view.
#[derive(Clone, Debug)]
pub struct Predicted {
    /// The replayed state at the frame's own cmd.
    pub ps: PlayerState,
    /// `ps.origin` with what is left of the correction and of the last
    /// step's ease (`CG_SmoothCameraZ`).
    pub origin: Vec3,
    /// The weapon half ran (the level's defs were handed in).
    pub armed: bool,
    /// Per event ring slot, the time of the cmd whose step raised it: the
    /// seed a fire event's spread draws from, as the server's shot of that
    /// cmd draws it (cod4-effects.md 12.2).
    pub event_times: [i32; 4],
    /// Per event ring slot, the eye and the gun's pitch and yaw the cmd
    /// that raised it fired from (`ShotAim`).
    pub event_aims: [Option<ShotAim>; 4],
}

/// Where a cmd's rounds leave from and along, as the server's think works
/// it out before the cmd's `Pmove` (`vcod_cod4::pmove::aim`,
/// cod4-combat.md 3.2): the bobbed and leaned eye and the gun pitch
/// and yaw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShotAim {
    pub eye: Vec3,
    pub gun: [f32; 2],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PredictStats {
    pub frames: u64,
    pub cmds_run: u64,
    /// Snapshots whose replay moved last frame's prediction at all, and
    /// past the 0.1 miss threshold.
    pub corrected: u64,
    pub missed: u64,
    /// The longest correction seen.
    pub max_correction: f32,
}

#[derive(Default)]
pub struct Cod4Predictor {
    pub stats: PredictStats,
    /// Last frame's newest `commandTime` and origin, uncorrected.
    last: Option<(i32, Vec3)>,
    /// What starts the view over when it changes (the teleport bit, the
    /// view's client, `stats[4]`), as of the last snapshot predicted from.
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
    /// The aim block's state as of `aim_time`, the newest kept cmd it ran
    /// on: a replayed cmd's aim is the one worked out when it first ran.
    aim: vcod_cod4::pmove::aim::AimState,
    aim_time: i32,
    aims: VecDeque<(i32, ShotAim)>,
    /// The view each kept cmd's step left, by its time: a snapshot's
    /// playerstate does not carry the server's view to the bit, and the
    /// aim block reads the view the last cmd left.
    views: VecDeque<(i32, [f32; 3])>,
    /// The newest snapshot's `damageEvent` and time, and the step between
    /// the last two snapshots' times ([`Self::note_damage`]).
    damage_event: Option<u32>,
    level_time: Option<i32>,
    frame_ms: i32,
}

impl Cod4Predictor {
    /// The aim block before `cmd`'s step on `ps` (`ClientThink_real`'s,
    /// cod4-combat.md 3.2), committed to the kept state when `keep` and
    /// the cmd is new. The gun spring takes no kick here: the server's
    /// kicks draw its own `rand()`.
    fn shot_aim(
        &mut self,
        ps: &PlayerState,
        cmd: &Cmd,
        defs: Option<&dyn WeaponDefs>,
        keep: bool,
        sent: i32,
    ) -> ShotAim {
        let t = cmd.server_time;
        if let Some(&(_, a)) = self.aims.iter().find(|(at, _)| *at == t) {
            return a;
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
        let gun = state.fire_angles(ps, &view, &held, level_time, msec);
        let a = ShotAim {
            eye: vcod_cod4::pmove::aim::view_origin(ps, ps.command_time),
            gun,
        };
        if keep && t > self.aim_time {
            self.aim = state;
            self.aim_time = t;
            self.aims.push_back((t, a));
            while self.aims.len() > 64 {
                self.aims.pop_front();
            }
        }
        a
    }

    /// The newest snapshot, before [`Self::predict`]: a step of its
    /// `damageEvent` is the server's `P_DamageFeedback` at `server_time`,
    /// whose damage kick the server's aim block eases into the next cmds'
    /// rounds (cod4-combat.md 3.2). The kick is worked out as the server
    /// did, off the snapshot's view, `damageCount` and direction bytes
    /// (in 256ths, as the server packed them), and the snapshot's time
    /// stands in for the `level.time` the next cmds run at.
    pub fn note_damage(&mut self, snap: &delta::PlayerState, server_time: i32) {
        if let Some(last) = self.level_time.replace(server_time)
            && server_time > last
        {
            self.frame_ms = server_time.wrapping_sub(last);
        }
        let event = snap.get("damageEvent").unwrap_or(0);
        let last = self.damage_event.replace(event);
        if last.is_none_or(|e| e == event) {
            return;
        }
        let byte = |n: &str| snap.get(n).unwrap_or(0);
        let from = match (byte("damagePitch"), byte("damageYaw")) {
            (255, 255) => None,
            (p, y) => {
                let a = |b: u32| b as f32 * (360.0 / 256.0);
                Some(vcod_common::x87::angle_vectors(Vec3::new(a(p), a(y), 0.0))[0])
            }
        };
        let view =
            std::array::from_fn(|k| snap.get_f32(&format!("viewangles[{k}]")).unwrap_or(0.0));
        let count = byte("damageCount") as i32;
        self.aim.kick = vcod_cod4::pmove::aim::DamageKick::feedback(count, from, view, server_time);
    }

    /// The `level.time` the server runs a packet whose newest cmd is `t`
    /// at, as best the client knows it: the newest snapshot's, or a later
    /// frame's that `t` has reached (the packet arrives after that frame
    /// ran). Every cmd of the packet runs at it.
    fn level_at(&self, t: i32) -> Option<i32> {
        let snap = self.level_time?;
        let frame = self.frame_ms.max(1);
        Some(snap.wrapping_add(t.wrapping_sub(snap).max(0) / frame * frame))
    }

    /// Predicts off `snap` (`cg.nextSnap`'s playerstate) with `cmds`, the
    /// cmds kept, oldest first, then `frame`, the frame's own. `cut` is the
    /// snapshot's teleport bit, view client and `stats[4]`: a change starts
    /// over and drops any correction in flight (`CG_TransitionPlayerState`).
    /// `defs`, the level's weapon defs, runs the weapon half
    /// (not for a spectator, as the server's think leaves it out).
    #[expect(clippy::too_many_arguments)]
    pub fn predict(
        &mut self,
        snap: &delta::PlayerState,
        cut: (u32, u32, i32),
        cmds: &[Cmd],
        frame: Option<&Cmd>,
        world: &dyn PmWorld,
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
        // `ClientThink`'s `oldcmd`: the cmd the server last ran, the first of
        // the highest stamp at or before the snapshot's (it skips the rest,
        // and any that ran back behind it at a re-peg).
        let last_run = cmds
            .iter()
            .map(|c| c.server_time)
            .filter(|&t| t <= ct)
            .max();
        let mut old = last_run
            .and_then(|t| cmds.iter().find(|c| c.server_time == t))
            .copied()
            .unwrap_or_default();
        let last = self.last;
        let mut at_last = last.filter(|&(t, _)| t == ct).map(|_| ps.origin);
        self.old_velocity.keep_from(ct);
        // `pmove_t.viewChange`: the kept cmds' steps, each cmd's once
        // (`viewChangeTime`).
        let mut view_change = 0.0;
        let mut ran = false;
        let mut event_times = [ct; 4];
        let mut event_aims = [None; 4];
        let mut raised = |ps: &PlayerState, from: i32, t: i32, a: ShotAim| {
            for q in from..ps.event_sequence {
                event_times[(q & 3) as usize] = t;
                event_aims[(q & 3) as usize] = Some(a);
            }
        };
        // The newest cmd sent: the server runs a packet's cmds at the
        // frame its newest falls in.
        let sent = cmds.last().map_or(ct, |c| c.server_time);
        for cmd in cmds {
            // The server thinks the first of equal stamps only (`SV_UserMove`
            // `jle` at 0x817281f, cod4-netfields.md 14.3.3).
            if cmd.server_time <= ps.command_time {
                continue;
            }
            let w = weapon(ps.weapon);
            let seq = ps.event_sequence;
            let aim = self.shot_aim(&ps, cmd, defs, true, sent);
            let steps = step(&mut ps, cmd, &mut old, world, rules, w, defs);
            let t = cmd.server_time;
            if !self.views.iter().any(|(at, _)| *at == t) {
                self.views.push_back((t, ps.view_angles));
                while self.views.len() > 64 {
                    self.views.pop_front();
                }
            }
            raised(&ps, seq, cmd.server_time, aim);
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
            if last.is_some_and(|(lt, _)| lt == t) {
                at_last = Some(ps.origin);
            }
        }
        // Last frame's prediction against this one's at the same cmd.
        if let (Some((_, before)), Some(after)) = (last, at_last) {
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
        self.last = Some((ps.command_time, ps.origin));
        let mut provisional = 0.0;
        match frame.filter(|f| f.server_time > ps.command_time) {
            Some(f) => {
                let w = weapon(ps.weapon);
                let seq = ps.event_sequence;
                let aim = self.shot_aim(&ps, f, defs, false, f.server_time);
                let steps = step(&mut ps, f, &mut old, world, rules, w, defs);
                raised(&ps, seq, f.server_time, aim);
                provisional = steps.iter().map(|s| s.1).sum();
            }
            // No cmd past the snapshot: the view stays last frame's.
            None if !ran => {
                if let Some(v) = self.view {
                    ps.view_angles = v;
                }
            }
            None => {}
        }
        self.view = Some(ps.view_angles);
        // The frame cmd steps again each frame off the same kept cmds, and
        // a kept cmd later takes the step it took: only what changed is new.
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
            event_times,
            event_aims,
        }
    }

    /// `CG_PredictPlayerState`'s tail: a `viewChange` of at least
    /// `cg_viewZSmoothingMin` restarts the ease at the frame's cmd time
    /// with what is left of the last one added, capped at
    /// `cg_viewZSmoothingMax`; otherwise an ease past its time is dropped;
    /// retail starts the ease at the stepping cmd's time, which
    /// is the frame's own.
    fn smooth_steps(&mut self, change: f32, time: i32, smooth: bool) {
        if !smooth || change.abs() < STEP_SMOOTH_MIN {
            if time.wrapping_sub(self.step_start) > STEP_SMOOTH_MS {
                self.step_change = 0.0;
            }
            return;
        }
        let left = self.step_left(time);
        self.step_change = (change + left).clamp(-STEP_SMOOTH_MAX, STEP_SMOOTH_MAX);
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

    /// The correction still drawn at `now_ms`.
    #[cfg(test)]
    pub fn drawn_error(&self, now_ms: f64) -> f32 {
        self.correction.drawn(now_ms).length()
    }
}

/// One cmd as the server's think runs it (`pmove::player_step_viewed`,
/// or `player_step_armed` with `defs`): the steps the eye took.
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

/// The flat speed `BG_GetSpeed` reads off a predicted state: on a ladder
/// the climb's, else the horizontal velocity's.
pub fn xyspeed(ps: &PlayerState) -> f32 {
    if ps.pm_flags & pmove::pmf::LADDER != 0 {
        ps.velocity.z.abs()
    } else {
        ps.velocity.truncate().length()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mirror's configstrings for `pairs` of dvar name and value.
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

    /// Each mirrored movement dvar, by its 1.7 name (cod4-pmove.md 12)
    /// in the server's case, moves one field of [`Rules`] and no two move
    /// the same one; the values sit inside every domain and off every
    /// default.
    #[test]
    fn each_mirrored_movement_dvar_lands_in_its_own_field() {
        let names = [
            "friction",
            "stopspeed",
            "inertiaMax",
            "inertiaAngle",
            "jump_height",
            "jump_stepSize",
            "jump_ladderPushVel",
            "jump_spreadAdd",
            "bg_ladder_yawcap",
            "bg_prone_yawcap",
            "player_view_pitch_up",
            "player_view_pitch_down",
            "bg_fallDamageMinHeight",
            "bg_fallDamageMaxHeight",
            "player_moveThreshhold",
            "player_footstepsThreshhold",
            "player_strafeSpeedScale",
            "player_backSpeedScale",
            "player_spectateSpeedScale",
            "player_sprintSpeedScale",
            "player_sprintTime",
            "player_sprintMinTime",
            "player_sprintRechargePause",
            "player_sprintStrafeSpeedScale",
            "player_sprintCameraBob",
            "player_dmgtimer_maxTime",
            "player_meleeChargeFriction",
            "player_dmgtimer_minScale",
            "perk_sprintMultiplier",
            "perk_weapReloadMultiplier",
            "perk_weapRateMultiplier",
            "player_burstFireCooldown",
            "bg_aimSpreadMoveSpeedThreshold",
            "mantle_check_range",
            "mantle_check_radius",
            "mantle_check_angle",
            "mantle_view_yawcap",
            "mantle_enable",
            "jump_slowdownEnable",
            "player_sprintForwardMinimum",
        ];
        let base = Rules::default();
        let mut owner: std::collections::BTreeMap<String, &str> = Default::default();
        for name in names {
            // 0.4375 is inside every domain and no default; the flags
            // flip off their default either way.
            let value = match name {
                "mantle_enable" => {
                    if base.mantle_enable {
                        "0"
                    } else {
                        "1"
                    }
                }
                "jump_slowdownEnable" => {
                    if base.jump_slowdown_enable {
                        "0"
                    } else {
                        "1"
                    }
                }
                "player_sprintForwardMinimum" => "7",
                _ => "0.4375",
            };
            let (got, lean) = from_mirror(mirror(&[(name, value)]));
            assert_eq!(lean, LeanDvars::default(), "{name}");
            let moved = moved(&base, &got);
            assert_eq!(moved.len(), 1, "{name} moved {moved:?}");
            if let Some(other) = owner.insert(moved[0].clone(), name) {
                panic!("{name} and {other} both set {}", moved[0]);
            }
        }
    }

    /// The eight lean dvars each land in their own field.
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

    /// Snapshot times at the ends of an i32 wrap as retail's do: the
    /// packet's level time reads without an overflow (BUG-122).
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

    /// A mirrored dvar outside 1.7's domain is held to it, a NaN or an
    /// infinity is dropped for the default (SEC-046).
    #[test]
    fn mirrored_dvars_keep_their_domain() {
        let pairs = [
            ("mantle_view_yawcap", "-5"),
            ("bg_prone_yawcap", "1e30"),
            ("friction", "nan"),
            ("stopspeed", "inf"),
            ("jump_height", "45"),
        ];
        let (r, _) = from_mirror(|i| {
            let k = usize::from(i.wrapping_sub(CS_CODINFO));
            let v = usize::from(i.wrapping_sub(CS_CODINFO_VALUE));
            match (pairs.get(k), pairs.get(v)) {
                (Some((name, _)), _) if i < CS_CODINFO_VALUE => name.as_bytes(),
                (_, Some((_, value))) if i >= CS_CODINFO_VALUE => value.as_bytes(),
                _ => &[],
            }
        });
        let d = Rules::default();
        assert_eq!(r.mantle_view_yawcap, 0.0);
        assert_eq!(r.prone_yawcap, 360.0);
        assert_eq!((r.friction, r.stopspeed), (d.friction, d.stopspeed));
        assert_eq!(r.jump_height, 45.0);
    }

    /// `new_events` on hand-built rings: the slots past the old sequence,
    /// a corrected slot inside the last four, the 8-bit wrap, and nothing
    /// for an equal ring.
    #[test]
    fn new_events_picks_new_and_corrected_slots() {
        let ring = |sequence, events| Ring {
            owner: (0, 1),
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

    /// `snap` on the wire, over a base whose class script set the move
    /// scale, as the server's does.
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

    /// [`Cod4Predictor::predict`] of `snap` over `cmds` on a fresh
    /// predictor, a rifle's scales: the state and the cmds it ran.
    fn predict_once(snap: &PlayerState, cmds: &[Cmd]) -> (PlayerState, u64) {
        let mut p = Cod4Predictor::default();
        let w = |_| WeaponMove {
            move_speed_scale: 1.0,
            ads_move_speed_scale: 0.5,
            sprint_duration_scale: 1.0,
        };
        let (wire, rules) = (wire_of(snap), Rules::default());
        let got = p.predict(&wire, (0, 0, 0), cmds, None, &FLOOR, rules, &w, None, 0.0);
        (got.ps, p.stats.cmds_run)
    }

    /// The server thinks the first cmd of a stamp and skips the rest
    /// (cod4-netfields.md 14.3.3): a stamp sent twice runs once, its
    /// jump's event raised once.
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

    /// `oldcmd` is the first cmd of the snapshot's stamp, the one the server
    /// ran: a key pushed in a later cmd of that stamp is still news to the
    /// next cmd (`update_prone_still` reads the push off `oldcmd`).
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

    /// A correction past 0.1 is drawn whole on the frame that finds it
    /// less a frame's decay, and is gone `cg_errordecay` ms later.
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
        let a = p.predict(&wire, cut, &cmds, None, &FLOOR, rules, &w, None, 0.0);
        assert!(a.ps.origin.x > 1.0, "ran {:?}", a.ps.origin);
        // The same snapshot again: no correction.
        p.predict(&wire, cut, &cmds, None, &FLOOR, rules, &w, None, 16.0);
        assert_eq!(p.stats.missed, 0);
        // A snapshot that puts the body 5 units aside at the same cmds.
        let mut moved = snap.clone();
        moved.origin.y += 5.0;
        let wire2 = moved.to_wire(&base);
        let b = p.predict(&wire2, cut, &cmds, None, &FLOOR, rules, &w, None, 32.0);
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
            rules,
            &w,
            None,
            48.0,
        );
        assert_eq!(p.drawn_error(48.0), 0.0);
    }

    /// A packed player `solid` reads as the box a unit inside it, the
    /// bounds of its capsule.
    #[test]
    fn a_body_blocks_the_replay() {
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

    /// A placed gunner's point trace (`CG_Trace`) stops on another body's
    /// capsule and passes his own.
    #[test]
    fn the_client_trace_meets_a_body_but_the_passed_one() {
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
        let clip = ClipMap::new("empty".into(), 0, world, Vec::new(), Vec::new());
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

/// The weapon files under a mod (`COD4_DIR` with `mods/ModWarfare`; passes
/// vacuously without): every stock weapon is read off `main/`'s iwds in
/// place of the zone's struct, a millisecond field as the runtime parses
/// it, which may read one over the zone's (cod4-fastfile.md, "Weapon
/// files").
#[cfg(test)]
#[test]
fn cod4_weapon_files_replace_the_zone_defs_under_a_mod() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let g = Some("mods/ModWarfare");
    if install.clone().with_fs_game(g).mod_zone().is_none() {
        return;
    }
    let mut world = crate::cod4_fly::load_world(install.root(), "mp_crash").unwrap();
    let zone = world.defs.clone();
    let fs = crate::cod4_fly::open_fs(install.root(), g, Some("mp_crash")).unwrap();
    let n = world.overlay_weapon_files(&fs).len();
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
