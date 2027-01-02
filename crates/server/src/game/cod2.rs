//! CoD2's game module: [`Cod2Level`] owns the [`ScriptRuntime`] and one [`vcod_cod2::pmove`] state
//! per client, and takes the engine's calls in retail's order (connect, begin, menu responses, one
//! `client_think` per cmd, one `run_frame` per `SV_Frame`). The netchan, the gamestate and the
//! snapshot writers are the engine's (`crate::cod2`).

use std::rc::Rc;
use vcod_common::fguard;

use glam::Vec3;
use vcod_cod2::net::UserCmd2;
use vcod_cod2::pmove::anim::Conditions;
use vcod_cod2::pmove::{PlayerState, Rules, ef, pm_type, pmf};
use vcod_common::asset_source::Asset;
use vcod_common::movetrace::CONTENTS_BODY;
use vcod_common::pk3::Pk3Fs;
use vcod_common::pmove::{MoveRules, ProneCone};

use crate::follow::SessionState;
use crate::game::host::{ClientEvent, GameHost, SimOp, SpawnMode};
use crate::game::scoreboard::RosterSlot;
use crate::game::script::{MenuRef, PakScripts, PassStop, ScriptRuntime};
use crate::push::Rider;

/// What CoD2's builtins read of a client that the shared host has no field
/// for, by slot (`Cod2HostState::clients`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cod2ClientState {
    /// `ps.offHandIndex` (ps+0xd0): the offhand weapon the client's cmds
    /// select, `getCurrentOffhand`'s answer.
    pub offhand: u8,
    /// `ps.fWeaponPosFrac` after the client's last think, `playerADS`' answer.
    pub ads: f32,
    /// `ps.viewangles`, `getPlayerAngles`' answer (`PlayerCmd_getAngles`
    /// 0x80fa9ec reads ps+0xe8).
    pub view_angles: [f32; 3],
    /// `gclient+0x289c`, the time the client last saw the world at, which
    /// `SV_ClientThink` (0x8090dac) moves to each cmd's `serverTime`
    /// through 0x80f5614 ([`lag_time`]).
    pub lag_time: i32,
    /// The body's anim conditions as its last cmd left them, which a kill picks the death anim by;
    /// `None` before the first.
    pub anim_conditions: Option<Conditions>,
    /// The death anim the kill drew, the dead body's `legsAnim` and
    /// `torsoAnim` (0 for none).
    pub death_anim: i32,
    /// `ps.stats[5]`: the spawns since connect, which `ClientSpawn`
    /// (0x80f910e) counts across its memset.
    pub spawn_count: i32,
    /// `ent->flags` (gentity+0x174): god, demigod, notarget
    /// (`game::cod2_cmds::FL_*`).
    pub flags: u32,
    /// `gclient+0x27ac` and `+0x27b0`, the `noclip` and `ufo` toggles.
    pub noclip: bool,
    pub ufo: bool,
    /// The body a blast measures while the client plays, as its last think
    /// or end frame left it (`radiusDamage`, `game::cod2_blast`).
    pub body: Option<crate::game::cod2_blast::BlastBody>,
    /// `ps.stats[3]` and `stats[4]`: the client under the crosshair the
    /// last frame's scan found and his health (`game::identify`).
    pub identify: Option<(u8, i32)>,
    /// `gclient+0x2808`, `lastVoiceTime`: the level time `G_BroadcastVoice`
    /// last relayed a frame of the client's (cod2-voice.md 3).
    pub last_voice_time: Option<i32>,
}

/// The cmd half of `SV_ClientThink` (0x80f5614): at most 1000 ms behind `level_time`, and the
/// stored time moves only forward, or to a time at or past `level_time`.
pub fn lag_time(stored: i32, cmd_time: i32, level_time: i32) -> i32 {
    // Retail's 32-bit arithmetic: a hostile cmd time wraps, it never traps.
    let t = if level_time.wrapping_sub(cmd_time) > 1000 {
        level_time.wrapping_sub(1000)
    } else {
        cmd_time
    };
    if stored <= t || level_time <= t {
        t
    } else {
        stored
    }
}

/// The notify CoD2's `ClientEvents` (0x80f52da) raises for events 168..172 (cod2-gsc-diff.md 4.2).
pub fn binocular_notify(event: i32) -> Option<&'static str> {
    use vcod_cod2::net::events::*;
    Some(match event {
        EV_BINOCULAR_ENTER => "binocular_enter",
        EV_BINOCULAR_EXIT => "binocular_exit",
        EV_BINOCULAR_FIRE => "binocular_fire",
        EV_BINOCULAR_RELEASE => "binocular_release",
        EV_BINOCULAR_DROP => "binocular_drop",
        _ => return None,
    })
}

/// The events and parms a cmd raised since `old`, oldest first, as
/// `ClientEvents` (lnxded 0x80f52da) walks them: from `eventSequence - 4` at
/// the earliest, so the 4-slot ring is never read past a lap.
pub fn cmd_events(ps: &PlayerState, old: i32) -> Vec<(i32, i32)> {
    (old.max(ps.event_sequence - 4)..ps.event_sequence)
        .map(|i| {
            (
                ps.events[(i & 3) as usize],
                ps.event_parms[(i & 3) as usize],
            )
        })
        .collect()
}

/// A CoD2 map's server world: its collision, its PVS, the spawn spots the bots' graph floods from
/// and the hazards it keeps out of. No rubble or cover list: those are CoD1's.
pub fn level_world(
    map: &vcod_common::mapworld::MapWorld,
    clip: std::sync::Arc<vcod_cod2::collision::ClipMap>,
    statics: &vcod_common::collision::StaticModels,
    spots: &MapSpots,
) -> crate::world::World {
    crate::world::World {
        collision: crate::nav::cod2::collision(map, clip, statics),
        vis: map.visibility(),
        spawn: spots.spawn,
        spawn_points: spots.spawn_points.clone(),
        spawns: spots.spawns.clone(),
        hazards: spots.hazards.clone(),
        rubble: Vec::new(),
        nav_cover: Vec::new(),
        nav_goals: Vec::new(),
        level: None,
    }
}

/// The latched dvars a level load registers again, which takes the waiting value. `com_hunkMegs`
/// and the `loc_*` ones register only at startup and keep theirs waiting (cod2-protocol.md
/// 15.4.1.2).
pub const LATCHED_AT_LOAD: &[&str] = &["sv_maxclients", "g_gametype"];

/// `G_InitGame`'s registrations (`builtins::cvar::COD2_DVARS`) over
/// `cvars`: a command-line value is clamped into its dvar's domain, or
/// reset to the default on a cheat-protected one (`Cvars::constrain`).
pub fn register_game_dvars(cvars: &mut crate::cvars::Cvars) {
    for &(name, default, domain, flags) in crate::game::builtins::cvar::COD2_DVARS {
        cvars.register_domain(name, default, domain, flags);
    }
}

/// `codescripts/struct::InitStructs`, then one `CreateStruct` per `script_struct` block in lump
/// order (cod2-gsc-diff.md 2.4). A key keeps its Radiant type, any other is a string (retail's
/// typing is not read).
pub fn create_structs(vm: &mut vcod_gsc::Vm, host: &mut GameHost) {
    let blocks = std::mem::take(host.script_structs_mut());
    if blocks.is_empty() && !host.profile.init_structs_always {
        return;
    }
    let init = vm.func_ref("codescripts/struct", "InitStructs");
    let create = vm.func_ref("codescripts/struct", "CreateStruct");
    if !vm.has_function(init) || !vm.has_function(create) {
        log::warn!("gsc: codescripts/struct is not loaded; script_struct dropped");
        return;
    }
    if let Err(e) = vm.call_now(host, init, None, vec![]) {
        log::warn!("gsc: InitStructs: {e:?}");
        return;
    }
    for block in blocks {
        let s = match vm.call_now(host, create, None, vec![]) {
            Ok(vcod_gsc::Value::Struct(s)) => s,
            other => {
                log::warn!("gsc: CreateStruct returned {other:?}");
                return;
            }
        };
        vm.with_cx(|cx| {
            for (k, v) in &block {
                let folded = k.to_ascii_lowercase();
                let ty = host
                    .radiant_keys
                    .get(&folded)
                    .copied()
                    .unwrap_or(crate::game::fields::FieldType::CString);
                if let Some(value) = crate::game::spawn::convert(cx, ty, v) {
                    let atom = cx.intern_folded(&folded);
                    cx.set_field(s, atom, value);
                }
            }
        });
    }
}

/// One client's CoD2 movement state: the playerstate pmove steps, the
/// weapon half beside it, and the cmd before the next.
pub struct Cod2Player {
    pub ps: PlayerState,
    pub oldcmd: UserCmd2,
    pub ws: vcod_cod2::pmove::weapon::WeaponState,
    /// `gclient+0x27d8`: the pitch and yaw the last cmd's shots leave
    /// along, the view before its move (`ClientThink_real`).
    pub fire_angles: [f32; 2],
    /// `gclient+0x2840..+0x289c`: the aim block's state across cmds.
    pub aim: vcod_cod2::pmove::aim::AimState,
    /// `gclient+0x2810`: `aimSpreadScale / 255` as the last `ClientEndFrame`
    /// left it, which the shot's spread reads.
    pub spread_scale: f32,
    /// `stats[1]`, the yaw `player_die` faces the dead toward.
    pub dead_yaw: i32,
    pub died_at: i32,
    /// What each `finishPlayerDamage` since the last end frame left for `P_DamageFeedback`
    /// (`gclient+0x27e0`): the damage, the direction it came along (or the body's origin) and
    /// whether there was none.
    pub damage_blood: i32,
    pub damage_from: Vec3,
    pub damage_from_world: bool,
    /// `damageEvent`, `damageYaw`, `damagePitch` (ps+0x11c .. ps+0x124) as
    /// `P_DamageFeedback` left them.
    pub damage_event: i32,
    pub damage_yaw: i32,
    pub damage_pitch: i32,
    /// The last other client whose `finishPlayerDamage` hurt this one,
    /// and the level time it did: vcod's own, for the bots
    /// (`bots::cod2`), which read the hit's direction off the feedback.
    pub last_attacker: Option<(usize, i32)>,
    /// The follow the last end frame landed (`pm_flags` 0x400000).
    pub follow: Option<crate::game::cod2_cmds::FollowView>,
    /// The archived record that follow copies, its times shifted
    /// (`SV_GetArchivedClientInfo`); `None` for a live copy.
    pub follow_copy: Option<Box<vcod_cod2::net::PlayerState2>>,
    /// The use key's and the turret's per-client state.
    pub gunner: crate::game::cod2_turret::Gunner,
    /// The body entity's own event ring, fed from the playerstate's.
    pub body_events: BodyEvents,
    /// The last cmd's buttons (`gclient+0x27bc`) and the presses latched since the last
    /// `ClientEndFrame` (`+0x27c8`). `useButtonPressed` reads their OR (cod2-killcam.md 1.1).
    pub buttons: i32,
    pub latched_buttons: i32,
    /// `r.contents` (ent+0x11c): `G_SetClientContents`' 0x2000000 for a
    /// playing client, 0 otherwise, 0x4000000 from his death to his end frame and for the frame
    /// after a `StuckInClient` push. Other players' moves clip a 0x2000000 body.
    pub contents: u32,
    /// `es.solid`, packed by the last link ([`Cod2Level::link_body`]).
    pub solid: i32,
    pub link_to: Option<super::link::ClientLink>,
    /// `ps.iCompassFriendInfo`, and the client it last named (`gclient+0x2838`).
    pub compass_friend: i32,
    pub last_friend: u32,
}

/// The events a player's body never carries (0x815486c; cod2-protocol.md 16):
/// `EV_STANCE_FORCE_STAND`, `_CROUCH`, `_PRONE`, `EV_STEP_VIEW`, `EV_BULLET_HIT_CLIENT_SMALL`,
/// `_LARGE`.
pub const PS_ONLY_EVENTS: [i32; 6] = [140, 141, 142, 143, 185, 186];

/// A player entity's `eventSequence`, `events` and `eventParms`, and the
/// playerstate word (ps+0xc8) that marks how far its ring was copied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BodyEvents {
    pub sequence: i32,
    pub events: [i32; 4],
    pub parms: [i32; 4],
    pub copied: i32,
}

impl BodyEvents {
    /// `ClientEndFrame`'s copy (0x80f56f8): a mark ahead of the ring (a
    /// spawn's memset) comes back to it, then every event past the mark
    /// not in [`PS_ONLY_EVENTS`] goes onto the entity's ring.
    pub fn copy_from(&mut self, ps: &PlayerState) {
        let seq = ps.event_sequence;
        if self.copied != seq && self.copied.wrapping_sub(seq) >= 0 {
            self.copied = seq;
        }
        while self.copied != seq {
            let k = (self.copied & 3) as usize;
            let event = ps.events[k] & 0xff;
            if !PS_ONLY_EVENTS.contains(&event) {
                let slot = (self.sequence & 3) as usize;
                self.events[slot] = event;
                self.parms[slot] = ps.event_parms[k] & 0xff;
                self.sequence = self.sequence.wrapping_add(1);
            }
            self.copied = self.copied.wrapping_add(1);
        }
    }
}

impl Cod2Player {
    fn new(ps: PlayerState, oldcmd: UserCmd2) -> Cod2Player {
        Cod2Player {
            ps,
            oldcmd,
            ws: Default::default(),
            fire_angles: [0.0; 2],
            aim: Default::default(),
            spread_scale: 0.0,
            dead_yaw: 0,
            died_at: 0,
            damage_blood: 0,
            damage_from: Vec3::ZERO,
            damage_from_world: false,
            damage_event: 0,
            damage_yaw: 0,
            damage_pitch: 0,
            last_attacker: None,
            follow: None,
            follow_copy: None,
            gunner: Default::default(),
            body_events: BodyEvents::default(),
            buttons: 0,
            latched_buttons: 0,
            contents: 0,
            solid: 0,
            link_to: None,
            compass_friend: 0,
            last_friend: 0,
        }
    }

    /// The direction of the last blow, from the attacker toward the body. Not from
    /// `damageYaw`/`damagePitch`: a real direction can pack as their 255 none (cod2-combat.md 9.2).
    pub fn damage_dir(&self) -> Option<Vec3> {
        (!self.damage_from_world && self.damage_from != Vec3::ZERO).then_some(self.damage_from)
    }
}

/// What a CoD2 level starts with past its map: a gametype script off disk (`--gametype-script`),
/// the last level's carry, and on a `fast_restart` the kept configstring table (cod2-map-cycle.md
/// 1).
#[derive(Default)]
pub struct Cod2Init {
    pub overlay: Option<(String, String)>,
    pub carry: crate::game::script::Carry,
    pub configstrings: Option<Vec<String>>,
    /// The hit rigs the last level assembled over the same paks. A rig loads on a body's first
    /// trace, after the load's iwd lists are taken, so its reads flag nothing a client is sent.
    pub rigs: Option<crate::game::cod2_combat::RigCache>,
    /// The last level's [`MapParts`], taken when they are this map's over
    /// the same paks.
    pub parts: Option<Rc<MapParts>>,
    /// This map's parts, read before the last level ended.
    pub read: Option<PartsSource>,
    /// The cvars' `g_gametype` stands over the script's gametype: a
    /// `fast_restart` keeps the running script while the dvar reads what
    /// `SV_SetGametype` set (cod2-protocol.md 15.4.1.3).
    pub keep_gametype_dvar: bool,
}

/// What a load builds off the paks alone, for every map over them.
pub struct PakParts {
    fs: std::rc::Weak<Pk3Fs>,
    hitloc_mult: [f32; 19],
    hit_anims: Option<vcod_cod2::player::PlayerAnimSet>,
    anims: Option<Rc<vcod_cod2::pmove::AnimTable>>,
    /// As [`MapParts::reads`].
    reads: Vec<String>,
}

impl PakParts {
    fn load(fs: &Rc<Pk3Fs>) -> PakParts {
        let reads = vcod_common::pk3::ReadLog::default();
        let ((hitloc_mult, hit_anims), anims) = reads.record(|| {
            let anims = vcod_cod2::pmove::AnimTable::load(&**fs)
                .map_err(|e| log::warn!("cod2: no player anim script: {e:#}"))
                .ok()
                .map(Rc::new);
            (crate::game::cod2_combat::Combat::tables(Some(&**fs)), anims)
        });
        PakParts {
            fs: Rc::downgrade(fs),
            hitloc_mult,
            hit_anims,
            anims,
            reads: reads.paths(),
        }
    }
}

/// What a load builds off the map and the paks alone. A restart or a `map` of the same map takes
/// the last level's and touches the paths their reads flagged, so the referenced iwds come out as a
/// fresh read's (cod4-server-frame.md 9, "The restart's load").
pub struct MapParts {
    map: String,
    pub paks: Rc<PakParts>,
    pub world: Rc<vcod_common::mapworld::MapWorld>,
    pub clip: std::sync::Arc<vcod_cod2::collision::ClipMap>,
    /// `CM_LoadStaticModels` off the `misc_model` blocks, and the props that only hide a man
    /// (`Placed::unclipped_models`).
    statics: Rc<[vcod_common::collision::StaticModels; 2]>,
    spots: Rc<MapSpots>,
    /// The paths whose reads marked a pak referenced while these were built.
    reads: Vec<String>,
}

/// What a level reads off the map's entity lump past its spawn: the world's
/// spawn spot, points and hazards ([`level_world`]) and the intermission view,
/// parsed once per [`MapParts`].
pub struct MapSpots {
    spawn: ([f32; 3], f32),
    spawn_points: Vec<[f32; 3]>,
    spawns: Vec<crate::nav::Spawn>,
    hazards: Vec<crate::game::hulls::BrushHull>,
    /// `mp_global_intermission`'s origin and angles (`crate::cod2`'s).
    pub intermission: (glam::Vec3, [f32; 3]),
}

impl MapSpots {
    fn of(map: &vcod_common::mapworld::MapWorld) -> MapSpots {
        let blocks: Vec<_> = vcod_common::bsp::entity_blocks(&map.entities).collect();
        MapSpots {
            spawn: vcod_common::bsp::find_spawn(&map.entities).unwrap_or(([0.0, 0.0, 64.0], 0.0)),
            spawn_points: crate::nav::spawn_points(&blocks),
            spawns: crate::nav::spawns(&blocks),
            hazards: crate::world::hazards(map, &blocks),
            intermission: crate::cod2::intermission_spot(map, &blocks),
        }
    }
}

/// A load's map: the last level's parts, or the world and clip just read
/// with the log of what their reads flagged.
pub enum PartsSource {
    Carried(Rc<MapParts>),
    Fresh {
        map: String,
        world: Rc<vcod_common::mapworld::MapWorld>,
        clip: std::sync::Arc<vcod_cod2::collision::ClipMap>,
        spots: Rc<MapSpots>,
        reads: vcod_common::pk3::ReadLog,
        /// Another map's level's, over the same paks.
        paks: Option<Rc<PakParts>>,
    },
}

impl PartsSource {
    /// Flags the paks the parts' reads flagged, for a load that cleared the
    /// flags after them.
    pub fn touch(&self, fs: &Pk3Fs) {
        let touch = |paths: &[String]| paths.iter().for_each(|p| fs.touch(p));
        let paks = match self {
            PartsSource::Carried(p) => {
                touch(&p.reads);
                Some(&p.paks)
            }
            PartsSource::Fresh { reads, paks, .. } => {
                touch(&reads.paths());
                paks.as_ref()
            }
        };
        if let Some(p) = paks {
            touch(&p.reads);
        }
    }

    pub fn world(&self) -> &vcod_common::mapworld::MapWorld {
        match self {
            PartsSource::Carried(p) => &p.world,
            PartsSource::Fresh { world, .. } => world,
        }
    }

    pub fn spots(&self) -> &MapSpots {
        match self {
            PartsSource::Carried(p) => &p.spots,
            PartsSource::Fresh { spots, .. } => spots,
        }
    }
}

/// A CoD2 level's game module (see the module header).
pub struct Cod2Level {
    pub rt: ScriptRuntime,
    pub world: Rc<crate::world::World>,
    pub players: Vec<Option<Cod2Player>>,
    pub rules: Rules,
    pub combat: crate::game::cod2_combat::Combat,
    pub turrets: crate::game::cod2_turret::Turrets,
    /// What this level's load built off the map and paks, for the next.
    parts: Rc<MapParts>,
    /// The anim script pmove picks the legs and torso anims off; `None`
    /// without paks, which leaves them 0.
    pub anims: Option<Rc<vcod_cod2::pmove::AnimTable>>,
    /// The frames a killcam replays, kept while `setarchive` is on.
    pub archive: crate::game::cod2_archive::Cod2Archive,
    /// The slots of clients that are no bot, a bit each, all until the engine
    /// says: whose killcams show the archive's entities (`FrameRing::lookup`)
    /// and whose crosshair reads the bones.
    pub readers: u64,
    /// Each mantle's block entity, the level time its think frees it
    /// (lnxded 0x80f5c34) and the box other players' moves clip.
    mantle_blocks: crate::game::mantle_block::MantleBlocks<vcod_common::movetrace::ClipBox>,
    /// `addTestClient`'s slots given a `Cod2Player`, each with its bot
    /// port and name, for the engine to give a client.
    test_clients: Vec<(usize, u16, String)>,
    level_time: i32,
    /// `level.frametime`: the last frame's time minus the one before.
    frametime_ms: i32,
}

impl Cod2Level {
    /// `G_InitGame` for `map` under `gametype` off the mounted paks: the
    /// world, the collision, and the script bootstrap.
    pub fn load(
        fs: Rc<Pk3Fs>,
        map: &str,
        gametype: &str,
        cvars: crate::cvars::Cvars,
        now_ms: i32,
    ) -> anyhow::Result<Cod2Level> {
        Self::load_with(fs, map, gametype, cvars, now_ms, Cod2Init::default())
    }

    /// [`Self::load`] with `overlay`, a script (canonical path, text) read
    /// in place of the paks' copy: a gametype off disk.
    pub fn load_with_script(
        fs: Rc<Pk3Fs>,
        map: &str,
        gametype: &str,
        overlay: (String, String),
        cvars: crate::cvars::Cvars,
        now_ms: i32,
    ) -> anyhow::Result<Cod2Level> {
        let init = Cod2Init {
            overlay: Some(overlay),
            ..Default::default()
        };
        Self::load_with(fs, map, gametype, cvars, now_ms, init)
    }

    /// [`Self::load`] with what a level boundary hands on ([`Cod2Init`]):
    /// the map's parts are its own when they are this map's over these
    /// paks, else read and built here.
    pub fn load_with(
        fs: Rc<Pk3Fs>,
        map: &str,
        gametype: &str,
        cvars: crate::cvars::Cvars,
        now_ms: i32,
        mut init: Cod2Init,
    ) -> anyhow::Result<Cod2Level> {
        let parts = Self::map_parts(&fs, map, init.parts.take())?;
        Self::load_level(fs, parts, map, gametype, cvars, now_ms, init)
    }

    /// The map's world and clip for a load: `carried` when it is `map`'s over `fs`, else read and
    /// parsed. The rest of [`MapParts`] fills in during [`Self::load_level`].
    pub fn map_parts(
        fs: &Rc<Pk3Fs>,
        map: &str,
        carried: Option<Rc<MapParts>>,
    ) -> anyhow::Result<PartsSource> {
        let carried = carried.filter(|p| std::ptr::eq(p.paks.fs.as_ptr(), Rc::as_ptr(fs)));
        let paks = match carried {
            Some(p) if p.map.eq_ignore_ascii_case(map) => {
                let parts = PartsSource::Carried(p);
                parts.touch(fs);
                return Ok(parts);
            }
            p => p.map(|p| p.paks.clone()),
        };
        let reads = vcod_common::pk3::ReadLog::default();
        let loaded = reads.record(|| -> anyhow::Result<_> {
            let p = crate::tick_profile::phase("load/read and parse");
            let file = vcod_cod2::map::MapFile::find(&**fs, map)?;
            drop(p);
            let _p = crate::tick_profile::phase("load/world and clip");
            let loaded = file.load()?;
            // `CM_LoadMap`'s pass drops the load (0x80584f0, xmodel-v14-format.md 5.3.2.3).
            let game = vcod_common::game::Game::Cod2;
            match vcod_common::props::static_model_error(&loaded.world.entities, game, false) {
                Some(e) => Err(anyhow::Error::msg(e)),
                None => Ok(loaded),
            }
        })?;
        let parts = PartsSource::Fresh {
            map: map.to_string(),
            spots: Rc::new(MapSpots::of(&loaded.world)),
            world: Rc::new(loaded.world),
            clip: loaded.clip,
            reads,
            paks,
        };
        parts.touch(fs);
        Ok(parts)
    }

    /// The level over the map's parts, which the engine's collision and the
    /// combat's traces share.
    pub fn load_level(
        fs: Rc<Pk3Fs>,
        parts: PartsSource,
        map: &str,
        gametype: &str,
        mut cvars: crate::cvars::Cvars,
        now_ms: i32,
        init: Cod2Init,
    ) -> anyhow::Result<Cod2Level> {
        // The v20 xmodels (a turret's bones, the hit rigs) load through
        // vcod-common's format registry.
        vcod_cod2::model::register();
        let mut laps = vcod_common::laps::Laps::new(format!("cod2 level {map} parts"));
        let carried_rigs = init.rigs;
        let (map_world, clip) = match &parts {
            PartsSource::Carried(p) => (p.world.clone(), p.clip.clone()),
            PartsSource::Fresh { world, clip, .. } => (world.clone(), clip.clone()),
        };
        let p = crate::tick_profile::phase("load/static models");
        let statics = match &parts {
            PartsSource::Carried(p) => p.statics.clone(),
            PartsSource::Fresh { reads, .. } => reads.record(|| {
                let placed = vcod_common::props::Placed::load(&*fs, &map_world.entities);
                let cut = |skin: &str| vcod_cod2::materials::cut(&*fs, skin);
                Rc::new([placed.static_models(), placed.unclipped_models(&cut)])
            }),
        };
        drop(p);
        laps.lap("static models");
        let p = crate::tick_profile::phase("load/collision world");
        let mut world = level_world(&map_world, clip.clone(), &statics[0], parts.spots());
        world.collision.set_unclipped(&statics[1]);
        world
            .collision
            .set_source(fs.map_checksum(map).unwrap_or(0));
        let world = Rc::new(world);
        drop(p);
        laps.lap("collision world");
        let p = crate::tick_profile::phase("load/mantle anims");
        let rules = Rules {
            mantle_anims: vcod_cod2::pmove::mantle::anims(&*fs),
            ..Rules::default()
        };
        drop(p);
        if !init.keep_gametype_dvar {
            cvars.set("g_gametype", gametype);
        }
        // `G_InitGame`'s registrations take a latched value; on a
        // `fast_restart` the running gametype stays.
        cvars.apply_latched_of(LATCHED_AT_LOAD);
        cvars.set("mapname", map);
        register_game_dvars(&mut cvars);
        let configstrings = init
            .configstrings
            .unwrap_or_else(|| vec![String::new(); vcod_cod2::net::ops::MAX_CONFIGSTRINGS]);
        let mut rt = ScriptRuntime::load_cod2_carry(
            Box::new(PakScripts::new(fs.clone(), init.overlay)),
            fs.clone(),
            &map_world,
            Some(world.clone()),
            map,
            gametype,
            configstrings,
            cvars,
            now_ms,
            init.carry,
        )?;
        laps.lap("script");
        let p = crate::tick_profile::phase("load/combat and anims");
        let parts = match parts {
            PartsSource::Carried(p) => p,
            PartsSource::Fresh {
                map,
                world,
                clip,
                spots,
                reads,
                paks,
            } => Rc::new(MapParts {
                map,
                paks: paks.unwrap_or_else(|| Rc::new(PakParts::load(&fs))),
                world,
                clip,
                statics,
                spots,
                reads: reads.paths(),
            }),
        };
        rt.host.cod2_mut().clip = Some(clip.clone());
        let mut combat = crate::game::cod2_combat::Combat::with_parts(
            Some(clip),
            parts.paks.hitloc_mult,
            parts.paks.hit_anims.clone(),
        );
        if let Some(rigs) = carried_rigs {
            combat.set_rigs(rigs);
        }
        combat.rand = rt.host.cod2().rand.clone();
        rt.host.cod2_mut().hitloc_none = parts.paks.hitloc_mult[0];
        let anims = parts.paks.anims.clone();
        rt.host.cod2_mut().anims = anims.clone();
        drop(p);
        laps.lap("combat and anims");
        laps.finish();
        let mut level = Cod2Level {
            rt,
            world,
            players: (0..crate::server::MAX_CLIENTS).map(|_| None).collect(),
            rules,
            combat,
            turrets: Default::default(),
            parts,
            anims,
            archive: Default::default(),
            readers: u64::MAX,
            mantle_blocks: Default::default(),
            test_clients: Vec::new(),
            level_time: now_ms,
            frametime_ms: 50,
        };
        level.sync_rules();
        Ok(level)
    }

    /// The movement dvars as the scripts and the console left them, which
    /// the clients read off the mirror.
    fn sync_rules(&mut self) {
        let cvars = &self.rt.host.cvars;
        let mut rules = Rules {
            mantle_anims: self.rules.mantle_anims,
            ..Rules::default()
        };
        for name in Rules::names() {
            let v = cvars.get(name);
            if !v.is_empty() {
                rules.set(name, crate::game::builtins::cvar::atof(v));
            }
        }
        self.rules = rules;
    }

    /// `ClientConnect`: the entity and `CodeCallback_PlayerConnect` on the
    /// next frame's packet pass, and a playerstate floating at the map's
    /// spawn as a spectator until the script spawns it.
    pub fn connect(&mut self, slot: usize, name: &str) {
        let (origin, yaw) = self.world.spawn;
        self.connect_at(slot, name, Vec3::from(origin), [0.0, yaw, 0.0]);
    }

    /// [`Self::connect`] with the spectator placed at `origin`, looking
    /// along `angles` until the script spawns it.
    pub fn connect_at(&mut self, slot: usize, name: &str, origin: Vec3, angles: [f32; 3]) {
        self.rt.push_client_event(ClientEvent::Connect {
            slot,
            name: name.to_string(),
        });
        let mut ps = PlayerState::spawn(origin, angles[1], self.level_time);
        ps.view_angles = angles;
        ps.delta_angles = angles.map(angle_to_short);
        ps.client_num = slot as u32;
        set_spectator(&mut ps);
        self.players[slot] = Some(Cod2Player::new(
            ps,
            UserCmd2 {
                server_time: self.level_time,
                ..Default::default()
            },
        ));
        self.rt.host.cod2_mut().clients[slot] = Cod2ClientState::default();
        // `pers.connected` CON_CONNECTING (gclient+0x26c4 = 1) until
        // `ClientBegin`; the scoreboard and the chat recipients read it.
        self.rt.host.clients[slot].roster = Some(RosterSlot {
            connecting: true,
            ..Default::default()
        });
        self.combat.reset_body(slot);
    }

    /// The slots `addTestClient` connected (the script side ran inside
    /// the call), each given its spectator `Cod2Player` here, before the
    /// frame's spawns read it.
    fn install_test_clients(&mut self) {
        let added = std::mem::take(&mut self.rt.host.test_clients.added);
        for (slot, port, name) in added {
            let mut ps = PlayerState::spawn(Vec3::ZERO, 0.0, self.level_time);
            ps.client_num = slot as u32;
            set_spectator(&mut ps);
            self.players[slot] = Some(Cod2Player::new(
                ps,
                UserCmd2 {
                    server_time: self.level_time,
                    ..Default::default()
                },
            ));
            self.combat.reset_body(slot);
            self.test_clients.push((slot, port, name));
        }
    }

    /// The test clients connected since the last call: slot, bot port and
    /// name, for the engine's client list.
    pub fn take_test_clients(&mut self) -> Vec<(usize, u16, String)> {
        self.install_test_clients();
        std::mem::take(&mut self.test_clients)
    }

    /// A test client's cmd for the bots' pass (0x809676c), off `G_random` in retail's draw order;
    /// none while it watches a killcam. The cmd's time is 0, which [`Self::client_think`] lifts to
    /// a second behind `level.time`.
    pub fn test_client_cmd(&mut self, slot: usize) -> Option<UserCmd2> {
        let weapon = self.players.get(slot)?.as_ref()?.ws.weapon;
        if self.rt.client_archive_ms(slot) != 0 {
            return None;
        }
        let r = |l: &Self| l.combat.g_random();
        let mut cmd = UserCmd2 {
            server_time: 0,
            weapon,
            ..Default::default()
        };
        if r(self) < 0.5 {
            cmd.buttons |= 1;
        }
        if r(self) < 0.5 {
            cmd.buttons |= 0x28;
        }
        let axis = || {
            if r(self) < f64::from(0.33f32) {
                127
            } else if r(self) < 0.5 {
                -127
            } else {
                0
            }
        };
        cmd.forward_move = axis();
        cmd.right_move = axis();
        for a in &mut cmd.angles {
            if r(self) < f64::from(0.33f32) {
                *a = (360.0 * (2.0 * r(self) - 1.0)) as i32;
            }
        }
        Some(cmd)
    }

    /// `ClientBegin`: `pers.connected` CON_CONNECTED (2).
    pub fn begin(&mut self, slot: usize) {
        if let Some(r) = self.rt.host.clients[slot].roster.as_mut() {
            r.connecting = false;
            r.active = true;
        }
        self.rt.push_client_event(ClientEvent::Begin(slot));
    }

    /// Marks `slot` as one of vcod's own bots (`--bots`, `addbot`), which
    /// `numVotingClients` leaves out (`game::vote`); retail has no such
    /// clients, and its `addTestClient` ones still count.
    pub fn mark_bot(&mut self, slot: usize) {
        if let Some(r) = self.rt.host.clients[slot].roster.as_mut() {
            r.bot = true;
        }
    }

    /// `Cmd_Kill_f`: nothing unless `sessionstate` is playing, then the
    /// death the `suicide` builtin gives.
    pub fn kill(&mut self, slot: usize) {
        if self.playing(slot) {
            self.rt.kill_client(slot);
        }
    }

    /// The buttons `useButtonPressed` (0x28), `attackButtonPressed` (0x1) and `meleeButtonPressed`
    /// (0x4) read, the last cmd's OR the latched presses (Mac 0x1bff00, 0x1bff98, lnxded 0x80faba8),
    /// onto the host in CoD1's bits.
    fn mirror_buttons(&mut self, slot: usize) {
        let Some(p) = self.players.get(slot).and_then(Option::as_ref) else {
            return;
        };
        let b = p.buttons | p.latched_buttons;
        let mut buttons = 0u8;
        if b & 0x28 != 0 {
            buttons |= vcod_common::net::msg::BUTTON_USE;
        }
        if b & 1 != 0 {
            buttons |= vcod_common::net::msg::BUTTON_ATTACK;
        }
        if b & 4 != 0 {
            buttons |= vcod_common::net::msg::BUTTON_MELEE;
        }
        self.rt.host.clients[slot].buttons = buttons;
    }

    /// `Cmd_Score_f`: the `b` scoreboard for the asking client
    /// (`DeathmatchScoreboardMessage`, cod2-protocol.md 3.4).
    pub fn scoreboard(&mut self) -> String {
        self.rt.scoreboard()
    }

    /// `ClientDisconnect`: the `menuresponse` ("-1", "disconnect") notify,
    /// the disconnect callback and the entity's free.
    pub fn disconnect(&mut self, slot: usize) {
        for follower in self.rt.followers_of(slot) {
            self.stop_following(follower);
        }
        // The script's lines go out ahead of the drop's `J` (cod2-protocol.md 15.5).
        self.rt.client_disconnect(slot);
        self.rt.host.clients[slot].roster = None;
        self.rt.host.cod2_mut().clients[slot].body = None;
        self.players[slot] = None;
        // `G_FreeEntity`'s reference sweep: no missile keeps the slot as
        // its thrower (cod2-combat.md 2.6).
        for m in &mut self.combat.missiles {
            if m.owner == Some(slot) {
                m.owner = None;
            }
        }
    }

    /// The `mr` client command.
    pub fn menu_response(&mut self, slot: usize, menu: &MenuRef, response: &str) {
        self.rt.menu_response(slot, menu, response);
    }

    /// `SV_ClientThink`, `ClientThink_real` and `ClientEvents` for one cmd. What the script reads
    /// of the move is written back onto the host before the events run. A slot with no client is
    /// ignored.
    pub fn client_think(&mut self, slot: usize, cmd: &UserCmd2) {
        crate::tick_trace::step!("ClientThink slot {slot} cmd {}", cmd.server_time);
        let level_time = self.level_time;
        // `SV_ClientThink` (0x8090dac) takes the lag time off the cmd as sent.
        if self.players.get(slot).is_some_and(Option::is_some) {
            let state = &mut self.rt.host.cod2_mut().clients[slot];
            state.lag_time = lag_time(state.lag_time, cmd.server_time, level_time);
        }
        // `ClientThink_real` (0x80f5d2e) holds the cmd's clock within [-1000, +200] ms of
        // `level.time` (cod2-movement.md 21).
        let cmd = &UserCmd2 {
            server_time: super::hold_cmd_time(cmd.server_time, level_time),
            ..*cmd
        };
        if let Some(p) = self.players.get_mut(slot).and_then(Option::as_mut)
            && cmd.server_time - p.ps.command_time < 1
            && p.follow.is_none()
        {
            // `ClientThink` already rotated it into `pers.oldcmd`'s place.
            p.oldcmd = *cmd;
            return;
        }
        // Before any arm, as each of `ClientThink_real`'s stores them (Mac
        // 0x1a3d00): a killcam's follower skips it on use.
        if let Some(p) = self.players.get_mut(slot).and_then(Option::as_mut) {
            p.latched_buttons |= cmd.buttons & !p.buttons;
            p.buttons = cmd.buttons;
            let frozen = self.rt.host.clients[slot].life.frozen;
            set_bit(&mut p.ps.pm_flags, vcod_cod2::pmove::pmf::FROZEN, frozen);
        }
        self.mirror_buttons(slot);
        // `ClientThink_real` leaves at the intermission with the buttons alone (0x80f5e1b).
        if let Some(p) = self.players.get_mut(slot).and_then(Option::as_mut)
            && p.ps.pm_type == pm_type::INTERMISSION
        {
            p.oldcmd = *cmd;
            return;
        }
        // `SpectatorThink` (Mac 0x1a2a08): the follow buttons, and no move
        // while the view rides another client.
        let spectator = self
            .players
            .get(slot)
            .and_then(Option::as_ref)
            .map(|p| (p.ps.pm_type == pm_type::SPECTATOR, p.oldcmd.buttons));
        if let Some((true, old)) = spectator
            && !self.spectator_buttons(slot, cmd.buttons, old)
        {
            if let Some(p) = self.players[slot].as_mut() {
                p.oldcmd = *cmd;
                p.ps.command_time = cmd.server_time;
            }
            return;
        }
        self.combat.sync_weapons(&self.rt.host);
        let blocks: Vec<_> = self.mantle_blocks.boxes().collect();
        let bodies = self.move_bodies();
        let Some(p) = self.players.get_mut(slot).and_then(Option::as_mut) else {
            return;
        };
        let seq = p.ps.event_sequence;
        sync_weapons_in(&self.rt.host, slot, &mut p.ws);
        let defs = &self.combat.weapons;
        let msec = (cmd.server_time - p.ps.command_time).clamp(0, 200);
        let oldcmd = p.oldcmd;
        // The aim block runs before `Pmove`, on the cmd's ms (lnxded
        // 0x80f5d2e; cod2-combat.md 9.6).
        p.fire_angles = p.aim.fire_angles(&vcod_cod2::pmove::aim::AimInput {
            ps: &p.ps,
            ws: &p.ws,
            defs,
            level_time,
            msec,
            bob: &self.rules.bob,
        });
        // `pm.tracemask` meets the mantle blocks' 0x10000; a block lets its
        // own climber through (cod2-movement.md 9).
        let world = vcod_common::movetrace::MoveWorld {
            pass: slot as u32,
            bodies: &bodies,
            ..vcod_common::movetrace::MoveWorld::bare(&self.world.collision)
        }
        .with_clip_boxes(&blocks);
        // `BG_AnimScriptEvent` draws `rand() % n` for every clause with a command, one command or
        // more (0x80d96ee; cod2-combat.md 9.6).
        let rand = &self.combat.rand;
        let pick = |n: usize| rand.rand() as usize % n;
        let hooks = step_hooks(self.anims.as_deref(), &pick);
        let mantling = p.ps.pm_flags & vcod_cod2::pmove::pmf::MANTLE != 0;
        let (ps, ws) = (&mut p.ps, &mut p.ws);
        let rules = self.rules;
        let touched = vcod_cod2::pmove::weapon::armed_step_with(
            ps,
            ws,
            cmd,
            &mut p.oldcmd,
            world,
            rules,
            defs,
            hooks,
        );
        let started = !mantling && p.ps.pm_flags & vcod_cod2::pmove::pmf::MANTLE != 0;
        let mantle = started
            .then_some(self.rules.mantle_anims)
            .flatten()
            .map(|a| vcod_cod2::pmove::mantle::end_and_duration(a, &p.ps));
        sync_weapons_out(&mut self.rt.host, slot, &p.ws);
        let events = cmd_events(&p.ps, seq);
        let fired = events.iter().map(|&(e, _)| e);
        self.combat.fire_recoil(&mut p.aim, &p.ps, &p.ws, fired);
        if let Some((end, duration)) = mantle {
            let (mins, maxs) = (p.ps.mins, p.ps.maxs);
            self.spawn_mantle_block(slot, end, (mins, maxs), duration, level_time);
        }
        let Some(p) = self.players.get_mut(slot).and_then(Option::as_mut) else {
            return;
        };
        let ps = &p.ps;
        let (pm, on_ground, playing) =
            (ps.pm_type, ps.on_ground(), ps.pm_type < pm_type::SPECTATOR);
        let state = &mut self.rt.host.cod2_mut().clients[slot];
        state.view_angles = ps.view_angles;
        state.ads = p.ws.pos_frac;
        state.body = playing.then(|| crate::game::cod2_blast::BlastBody::of(ps));
        let origin = ps.origin.to_array();
        let eye = [origin[0], origin[1], origin[2] + ps.view_height_current];
        let aim = [ps.view_angles[0], ps.view_angles[1]];
        let cone = prone_cone(ps);
        let (height, linked) = (ps.stance_box().1.z, ps.origin.trunc().to_array());
        let c = &mut self.rt.host.clients[slot];
        c.height = height;
        c.pm_type = pm;
        c.on_ground = on_ground;
        c.prone_cone = cone;
        c.aim = (eye, aim, false);
        self.rt.set_client_origin(slot, origin);
        // `r.currentAngles` after `Pmove`: what a corpse and a drop take (cod2-protocol.md 15.7).
        self.rt.set_client_angles(slot, [0.0, aim[1], 0.0]);
        self.keep_anim_conditions(slot);
        let body = self.body_entity(slot);
        self.rt.host.clients[slot].entity_state = body;
        for &(e, _) in &events {
            if let Some(n) = binocular_notify(e) {
                self.rt.notify_client(slot, n, &[]);
            }
        }
        self.client_events(slot, &events);
        match pm {
            pm_type::INTERMISSION => {}
            // `SpectatorThink` unlinks (0x80f4eb2).
            pm_type::SPECTATOR => self.rt.host.area.unlink(slot as u32),
            _ => self.link_body(slot, linked, false),
        }
        if playing {
            self.rt.touch_triggers(slot, level_time);
        }
        // `ClientImpacts` (0x80f65c0), which `SpectatorThink`'s move skips.
        if pm != pm_type::SPECTATOR {
            self.rt.host.client_impacts(slot, &touched);
        }
        self.update_activate(slot, cmd, &oldcmd);
    }

    /// `r.contents`: what the last end frame or his death left.
    fn contents(&self, slot: usize, p: &Cod2Player) -> u32 {
        let host = &self.rt.host;
        if host.clients[slot].vitals.dead {
            host.area.contents(slot as u32) as u32
        } else {
            p.contents
        }
    }

    /// `SV_LinkEntity` (0x809c63a) on `slot`'s body at `at`, with the contents the last end frame or
    /// his death left; `unlink` first where retail's caller does (cod2-combat.md 7.1).
    pub(crate) fn link_body(&mut self, slot: usize, at: [f32; 3], unlink: bool) {
        let Some(p) = self.players.get(slot).and_then(Option::as_ref) else {
            return;
        };
        let contents = self.contents(slot, p);
        let solid = super::cod2_wire::pack_solid(&p.ps, contents);
        self.players[slot].as_mut().unwrap().solid = solid;
        let host = &mut self.rt.host;
        let dead = host.clients[slot].vitals.dead;
        if unlink {
            host.area.unlink(slot as u32);
        }
        host.link_client(slot, at, host.client_box(slot), contents as i32, !dead);
    }

    /// What the `death` event reads of `slot` as its last step left it: `finishPlayerDamage` draws
    /// an anim before the playerstate takes it.
    fn keep_anim_conditions(&mut self, slot: usize) {
        let (Some(table), Some(p)) = (self.anims.as_deref(), self.players[slot].as_ref()) else {
            return;
        };
        let held = self.combat.weapons.get(usize::from(p.ws.weapon));
        let held = held.and_then(Option::as_ref);
        let input = vcod_cod2::pmove::AnimInput {
            table,
            player_anim_type: held.map_or(0, |w| w.player_anim_type),
            weapon_class: held.map_or(0, |w| w.weap_class),
            pick: None,
        };
        self.rt.host.cod2_mut().clients[slot].anim_conditions =
            Some(Conditions::of(&p.ps, 0, &input));
    }

    /// One `G_RunFrame` at `now_ms`: the script threads and the entity
    /// pass, then the spawns the threads asked for land on the
    /// playerstates (`ClientSpawn`), so the next cmd moves the new body.
    pub fn run_frame(&mut self, now_ms: i32) {
        // A cmd's drops pose their dropper under its packet's stamp.
        let mut _p = crate::tick_profile::phase("frame/drops");
        self.place_drops();
        // `SV_RunFrame` resets the skeleton cache (lnxded 0x8096752).
        self.combat.new_stamp();
        self.frametime_ms = now_ms - self.level_time;
        self.level_time = now_ms;
        crate::tick_trace::step!("Scr_RunThreads");
        _p = crate::tick_profile::phase("frame/scripts");
        self.rt.run_threads(now_ms);
        self.rt.clear_removed();
        self.sync_rules();
        _p = crate::tick_profile::phase("frame/drops");
        self.place_drops();
        _p = crate::tick_profile::phase("frame/test clients");
        self.install_test_clients();
        crate::game::builtins::cod2::write_weapon_configstrings(&mut self.rt.host);
        self.combat.sync_weapons(&self.rt.host);
        self.apply_script_writes();
        crate::tick_trace::step!("G_RunFrame entities");
        _p = crate::tick_profile::phase("frame/entities");
        self.run_entities(now_ms);
        self.mantle_blocks.run(&mut self.rt, self.level_time);
        _p = crate::tick_profile::phase("frame/missiles");
        self.run_missiles();
        _p = crate::tick_profile::phase("frame/corpses");
        self.run_corpses();
        // What the callbacks of the pass' damage wrote.
        self.apply_script_writes();
        // The ammo arrays the weapon builtins write are the host's own
        // (`HostClient::ammo`), which the playerstate is built from.
        self.rt.host.client_weapon_ops.clear();
        // CoD1's bots hear the blasts off this list; CoD2's read the level.
        self.rt.take_blast_noises();
        _p = crate::tick_profile::phase("frame/end frames");
        self.end_frame();
        crate::tick_trace::step!("ClientEndFrame compass");
        self.pack_compass_friends();
        crate::tick_trace::step!("identify_clients");
        _p = crate::tick_profile::phase("frame/identify");
        self.identify_clients();
        // `CheckVote` (Mac 0x1aeb2a) last: its line queues with the frame's commands, ahead of the
        // configstring 15 it clears.
        crate::tick_trace::step!("CheckVote");
        _p = crate::tick_profile::phase("frame/vote");
        self.rt.check_vote(now_ms);
    }

    /// `G_RunFrame`'s entity loop but the missiles and the corpses: each mover's push and each
    /// linked client's `G_RunClient` on its turn.
    fn run_entities(&mut self, now_ms: i32) {
        let links = (self.players.iter().enumerate())
            .filter_map(|(slot, p)| Some((slot, p.as_ref()?.link_to.as_ref()?.parent)))
            .collect();
        self.pose_linked_tags();
        let mut pass = self.rt.begin_entity_pass(links);
        let world = self.world.clone();
        let collision = Some(&world.collision);
        while let Some(stop) = self.rt.run_entity_pass(&mut pass, collision, &[], now_ms) {
            match stop {
                PassStop::Push(step) => self.push_mover(&step),
                PassStop::Client(slot) => self.run_client_link(slot),
                PassStop::Team(..) => unreachable!("CoD2 chains no team"),
                PassStop::Blast(_) => unreachable!("CoD2's missiles are its own"),
            }
        }
    }

    /// `G_MoverTeam` (0x810fb0a) over the players (cod2-movement.md 23).
    fn push_mover(&mut self, step: &crate::game::mover::Step) {
        let rider = |(slot, p): (usize, &Option<Cod2Player>)| {
            let p = p.as_ref()?;
            let (mins, maxs) = p.ps.stance_box();
            Some(Rider {
                slot,
                origin: p.ps.origin,
                linked_at: p.ps.origin,
                mins,
                maxs,
                contents: self.contents(slot, p),
                ground: p.ps.ground_entity_num as u32,
                delta_yaw: p.ps.delta_angles[1] as f32,
                owner: None,
                pushable: true,
            })
        };
        let before: Vec<Rider> = (self.players.iter().enumerate())
            .filter_map(rider)
            .collect();
        let mut riders = before.clone();
        let world = self.world.clone();
        self.rt.push_mover(step, &mut riders, &world.collision);
        for (r, was) in riders.iter().zip(&before) {
            if let Some(p) = self.players[r.slot].as_mut() {
                p.ps.delta_angles[1] = r.delta_yaw as i32;
            }
            if r.origin != was.origin {
                self.move_client(r.slot, r.origin);
            }
        }
    }

    /// `G_RunClient` (0x80f66c8) on a linked client: at his offset in the parent's frame.
    fn run_client_link(&mut self, slot: usize) {
        let Some(p) = self.players[slot].as_mut() else {
            return;
        };
        let Some(link) = p.link_to.clone() else {
            return;
        };
        match self.rt.linked_spot(&link) {
            Some(at) => {
                self.move_client(slot, at);
                self.link_body(slot, at.to_array(), false);
            }
            None => {
                p.link_to = None;
                if p.ps.pm_type == pm_type::NORMAL_LINKED {
                    p.ps.pm_type = pm_type::NORMAL;
                }
            }
        }
    }

    /// The engine's write of a client's origin, onto the playerstate and what the scripts and the
    /// blasts read.
    fn move_client(&mut self, slot: usize, at: Vec3) {
        let Some(p) = self.players[slot].as_mut() else {
            return;
        };
        p.ps.origin = at;
        let body = crate::game::cod2_blast::BlastBody::of(&p.ps);
        if let Some(b) = &mut self.rt.host.cod2_mut().clients[slot].body {
            *b = body;
        }
        self.rt.set_client_origin(slot, at.to_array());
    }

    /// The spawns, the playerstate writes and the links the scripts asked for since the last call.
    fn apply_script_writes(&mut self) {
        let mut _p = crate::tick_profile::phase("frame/spawns");
        for s in std::mem::take(&mut self.rt.host.client_spawns) {
            crate::tick_trace::step!("ClientSpawn slot {}", s.slot);
            let pm = match s.mode {
                SpawnMode::Player => pm_type::NORMAL,
                SpawnMode::Spectator => pm_type::SPECTATOR,
                SpawnMode::Intermission => pm_type::INTERMISSION,
            };
            // `MoveClientToIntermission` (0x80f6818): the team scores into configstrings 5 (axis)
            // and 6 (allies) (cod2-map-cycle.md 2).
            if pm == pm_type::INTERMISSION {
                let [axis, allies] = self.rt.host.team_scores;
                self.rt.host.configstrings.set(5, axis.to_string());
                self.rt.host.configstrings.set(6, allies.to_string());
            }
            self.client_spawn(s.slot, Vec3::from(s.origin), s.angles, pm);
            // `ClientSpawn` runs `ClientEndFrame` (0x80f947b), which steps the swings off the
            // spawn's view (cod2-combat.md 9.7.2).
            if pm == pm_type::NORMAL {
                self.animate_body(s.slot, self.frametime_ms);
            }
        }
        _p = crate::tick_profile::phase("frame/script ops");
        self.apply_sim_ops();
        self.apply_link_ops();
    }

    /// `ClientThink_real`'s mantle block (0x80f5c34; cod2-movement.md 9): the body's box at the
    /// mantle's end, freed `mantleDuration + g_mantleBlockTimeBuffer` ms on. Every other player's
    /// pmove clips it.
    fn spawn_mantle_block(
        &mut self,
        slot: usize,
        end: glam::Vec3,
        (mins, maxs): (glam::Vec3, glam::Vec3),
        duration: i32,
        now: i32,
    ) {
        self.mantle_blocks
            .spawn(&mut self.rt, now, duration, |entity| {
                vcod_common::movetrace::ClipBox {
                    entity,
                    owner: slot as u32,
                    mins: end + mins,
                    maxs: end + maxs,
                    contents: 0x10000,
                }
            });
    }

    /// `linkTo` and `unlink` onto the playerstate: `pm_type` 1 while linked, back to 0.
    fn apply_link_ops(&mut self) {
        use crate::game::host::LinkOp;
        for (slot, op) in std::mem::take(&mut self.rt.host.client_link_ops) {
            let Some(p) = self.players.get_mut(slot).and_then(Option::as_mut) else {
                continue;
            };
            match (op, p.ps.pm_type) {
                (LinkOp::Link(link), pm_type::NORMAL | pm_type::NORMAL_LINKED) => {
                    p.ps.pm_type = pm_type::NORMAL_LINKED;
                    p.link_to = Some(link);
                }
                (LinkOp::Link(_), _) => {}
                (LinkOp::Unlink, pm) => {
                    p.link_to = None;
                    if pm == pm_type::NORMAL_LINKED {
                        p.ps.pm_type = pm_type::NORMAL;
                    }
                }
            }
        }
    }

    /// What the scripts did to each playerstate, in call order.
    fn apply_sim_ops(&mut self) {
        for (slot, op) in std::mem::take(&mut self.rt.host.client_sim_ops) {
            let Some(p) = self.players.get_mut(slot).and_then(Option::as_mut) else {
                continue;
            };
            match op {
                SimOp::SetOrigin { origin } => {
                    p.ps.origin = Vec3::from(origin);
                    p.ps.e_flags ^= EF_TELEPORT_BIT;
                }
                SimOp::SetViewAngles { angles } => set_view_angles(&mut p.ps, &p.oldcmd, angles),
                SimOp::Damaged { .. } => {
                    self.rt.host.client_sim_ops.push((slot, op));
                    self.apply_damage_ops();
                }
                // The shared builtins raise 1.1's numbers: a pickup's
                // (`Touch_Item`, Mac 0x1b1bea), `playFxOnTag`'s.
                SimOp::Event { event, parm } => {
                    if let Some(event) = super::cod2_wire::event_to_cod2(event) {
                        p.ps.add_event(event, parm);
                    }
                }
                SimOp::WeaponDisabled(on) => {
                    let bit = vcod_cod2::pmove::weapon::wpf::DISABLED;
                    set_bit(&mut p.ps.pm_flags, bit, on);
                }
                SimOp::ShellshockAnim => self.shellshock_anim(slot),
                SimOp::ViewKick => p.damage_blood = 0,
                // UO's vehicles and CoD1's guns (`cod2_turret` has CoD2's).
                SimOp::Mount { .. }
                | SimOp::VehiclePain { .. }
                | SimOp::Cloned { .. }
                | SimOp::Fatigue(_) => {}
            }
        }
    }

    /// `shellShock`'s `BG_AnimScriptEvent(ps, ANIM_ET_SHELLSHOCK, 0, 1)`
    /// (lnxded 0x81163fc): the clause's torso anim, one `rand()` for the
    /// pick (cod2-player-anims.md 9).
    fn shellshock_anim(&mut self, slot: usize) {
        let (Some(table), Some(p)) = (self.anims.as_deref(), self.players[slot].as_mut()) else {
            return;
        };
        let held = self.combat.weapons.get(usize::from(p.ws.weapon));
        let held = held.and_then(Option::as_ref);
        let input = vcod_cod2::pmove::AnimInput {
            table,
            player_anim_type: held.map_or(0, |w| w.player_anim_type),
            weapon_class: held.map_or(0, |w| w.weap_class),
            pick: None,
        };
        let pick = |n: usize| self.combat.rand.rand() as usize % n;
        let flags = (false, true);
        let buttons = p.oldcmd.buttons;
        vcod_cod2::pmove::anim::script_event(&mut p.ps, buttons, &input, "shellshock", pick, flags);
    }

    /// The other players a cmd's move clips, each at its last link. Retail clips a client as a
    /// capsule (`SV_ClipMoveToEntities`); vcod's movetrace capsule is 1.1's.
    fn move_bodies(&self) -> Vec<vcod_common::movetrace::Body> {
        self.players
            .iter()
            .enumerate()
            .filter_map(|(slot, p)| {
                let p = p.as_ref().filter(|p| p.contents != 0)?;
                let (mins, maxs) = p.ps.stance_box();
                Some(vcod_common::movetrace::Body {
                    entity: slot as u32,
                    origin: p.ps.origin,
                    mins,
                    maxs,
                    contents: p.contents,
                    capsule: true,
                })
            })
            .collect()
    }

    /// `StuckInClient`'s CoD2 form (0x80f6e9e): both players of the first overlapping pair take the
    /// push as x/y velocity; `slot` turns to contents 0x4000000. `sessions` is each slot's
    /// `sessionstate`.
    fn stuck_in_client(&mut self, slot: usize, eject: f32, sessions: &[Option<SessionState>]) {
        use crate::game::stuck::{StuckRules, StuckView, stuck_in_client};
        let views: Vec<Option<StuckView>> = (0..self.players.len())
            .map(|i| {
                let p = self.players[i].as_ref()?;
                let (mins, maxs) = p.ps.stance_box();
                Some(StuckView {
                    own_view: p.ps.pm_flags & PMF_PLAYING != 0,
                    playing: sessions[i] == Some(SessionState::Playing),
                    health: self.rt.client_vitals(i).health,
                    contents: p.contents,
                    origin: p.ps.origin,
                    mins,
                    maxs,
                    vel_xy: p.ps.velocity.truncate(),
                    speed: p.ps.speed as f32,
                    seated: false,
                })
            })
            .collect();
        let rand = &self.combat.rand;
        let rules = StuckRules::Cod2 { eject };
        let Some(push) = stuck_in_client(slot, &views, rules, || rand.rand()) else {
            return;
        };
        for (i, v) in [(push.other, push.other_vel), (slot, push.self_vel)] {
            if let Some(p) = self.players[i].as_mut() {
                p.ps.velocity.x = v.x;
                p.ps.velocity.y = v.y;
                p.ps.pm_time = 300;
                p.ps.pm_flags |= vcod_cod2::pmove::pmf::TIME_LAND;
                if let Some(b) = &mut self.rt.host.cod2_mut().clients[i].body {
                    b.velocity = p.ps.velocity;
                }
            }
        }
        let contents = vcod_common::movetrace::CONTENTS_CORPSE;
        if let Some(p) = self.players[slot].as_mut() {
            p.contents = contents;
        }
        (self.rt.host.area).set_contents(slot as u32, contents as i32);
    }

    /// `ClientEndFrame`'s playerstate half (0x80f7516): a playing client gets `pm_flags` 0x800000
    /// with 0x3000000 cleared; a spectator keeps the fields a retail one is sent (cod2-protocol.md
    /// 9).
    fn end_frame(&mut self) {
        // `G_RunFrame`'s objective pass (0x8109ce0): a record off or another team's keeps the
        // client's copy but for its state 0.
        for slot in 0..self.players.len() {
            if self.players[slot].is_some() {
                let team = self.rt.client_team(slot).wire();
                self.rt.host.objectives_for(slot, team);
            }
        }
        let host = &self.rt.host;
        let cvar = |name: &str, default: i32| match host.cvars.get(name) {
            "" => default,
            v => crate::game::builtins::cvar::atof(v) as i32,
        };
        let (speed, gravity) = (cvar("g_speed", 190), cvar("g_gravity", 800));
        let eject = cvar("g_playerCollisionEjectSpeed", 25) as f32;
        let now = self.level_time;
        let mut spectators = Vec::new();
        // Each client's session, read once: nothing in the end frame writes
        // one, and every slot's push test reads them all.
        let sessions: Vec<Option<SessionState>> = (0..self.players.len())
            .map(|i| {
                self.players[i].as_ref()?;
                self.rt.client_session(i).map(|s| s.state)
            })
            .collect();
        for slot in 0..self.players.len() {
            if self.players[slot].is_none() {
                continue;
            }
            crate::tick_trace::step!("ClientEndFrame slot {slot}");
            // The attachments' tags take their configstrings here, so the `d` leads the first
            // snapshot whose client state names one (0x80f72f8; cod2-player-anims.md 1).
            self.rt.client_attachments(slot);
            let session = sessions[slot];
            // `ClientEndFrame` (Mac 0x1a47a8) takes its arm off the session: out of "spectator" a
            // follow copy is `ClientSpawn`ed (cod2-killcam.md 3, 5).
            if session != Some(SessionState::Spectator) {
                self.spawn_at_follow_copy(slot, session == Some(SessionState::Dead));
            }
            let Some(p) = self.players[slot].as_mut() else {
                continue;
            };
            if session == Some(SessionState::Spectator) && p.ps.pm_type != pm_type::SPECTATOR {
                set_spectator(&mut p.ps);
            }
            // `ClientEndFrame` (Mac 0x1a47a8): a client the script made
            // dead gets `pm_type` 6, a playing one 0, linked or not.
            if p.ps.pm_type < pm_type::SPECTATOR || p.ps.pm_type >= pm_type::DEAD {
                let linked = matches!(p.ps.pm_type, pm_type::NORMAL_LINKED | pm_type::DEAD_LINKED);
                // `noclip` and `ufo` win over the session (`pm_type` 2, 3).
                let state = self.rt.host.cod2().clients[slot];
                match session {
                    _ if state.noclip => p.ps.pm_type = pm_type::NOCLIP,
                    _ if state.ufo => p.ps.pm_type = pm_type::UFO,
                    Some(SessionState::Dead) => {
                        p.ps.pm_type = if linked {
                            pm_type::DEAD_LINKED
                        } else {
                            pm_type::DEAD
                        };
                    }
                    Some(SessionState::Playing)
                        if p.ps.pm_type >= pm_type::DEAD
                            || matches!(p.ps.pm_type, pm_type::NOCLIP | pm_type::UFO) =>
                    {
                        p.ps.pm_type = if linked {
                            pm_type::NORMAL_LINKED
                        } else {
                            pm_type::NORMAL
                        };
                    }
                    _ => {}
                }
            }
            // A dead client keeps `pm_flags` 0x800000: the archive and a follow still answer for it
            // (cod2-killcam.md 5).
            if !matches!(p.ps.pm_type, pm_type::SPECTATOR | pm_type::INTERMISSION) {
                p.ps.pm_flags = (p.ps.pm_flags | PMF_PLAYING) & !0x300_0000;
                p.ps.speed = speed;
                p.ps.gravity = gravity;
                p.spread_scale = p.ps.aim_spread_scale / 255.0;
                // `pingPlayer`'s flash, off once its time is up (0x80f76d3).
                let pinged = self.rt.host.clients[slot].life.ping_until > now;
                set_bit(
                    &mut p.ps.e_flags,
                    vcod_cod2::net::flags::EF_PING as u32,
                    pinged,
                );
                let max_health = self.rt.client_vitals(slot).max_health;
                damage_feedback(p, max_health, now);
                // `G_SetClientContents` (lnxded 0x80f5682): no body under
                // noclip or ufo or while dead.
                let state = self.rt.host.cod2().clients[slot];
                let solid = !state.noclip && !state.ufo && session != Some(SessionState::Dead);
                p.contents = if solid { CONTENTS_BODY } else { 0 };
            } else {
                p.contents = 0;
            }
            // No link: the body keeps its place in the tree.
            (self.rt.host.area).set_contents(slot as u32, p.contents as i32);
            if p.ps.pm_type == pm_type::SPECTATOR {
                set_spectator(&mut p.ps);
                spectators.push(slot);
            }
            self.rt.host.cod2_mut().clients[slot].body = (p.ps.pm_type < pm_type::SPECTATOR)
                .then(|| crate::game::cod2_blast::BlastBody::of(&p.ps));
            // `Player_UpdateLookAtEntity` (0x812200a) before the anims step: a lower slot's trace
            // meets a higher one's body as its last end frame left it (cod2-combat.md 9.7).
            if !matches!(p.ps.pm_type, pm_type::SPECTATOR | pm_type::INTERMISSION) {
                let _p = crate::tick_profile::phase("end frames/look at");
                self.look_at_flags(slot);
            }
            let Some(p) = self.players[slot].as_mut() else {
                continue;
            };
            if p.ps.pm_type < pm_type::SPECTATOR || p.ps.pm_type >= pm_type::DEAD {
                let _p = crate::tick_profile::phase("end frames/animate");
                self.combat.mark_dobj(slot);
                self.animate_body(slot, self.frametime_ms);
            }
            // A client with health that overlaps another drops to 0x4000000 for the frame
            // (0x80f78dc; cod2-turrets.md 14.2).
            if self.rt.client_vitals(slot).health > 0 {
                self.stuck_in_client(slot, eject, &sessions);
            }
        }
        let p = crate::tick_profile::phase("end frames/spectators and turrets");
        for slot in spectators {
            self.spectator_end_frame(slot);
        }
        self.turret_end_frame();
        drop(p);
        // Every arm of `ClientEndFrame` ends zeroing `gclient+0x27c8`
        // (Mac 0x1a47a8).
        for slot in 0..self.players.len() {
            if let Some(p) = self.players[slot].as_mut() {
                p.latched_buttons = 0;
                self.mirror_buttons(slot);
            }
        }
        let _p = crate::tick_profile::phase("end frames/entity states");
        for slot in 0..self.players.len() {
            if let Some(p) = self.players[slot].as_mut() {
                p.body_events.copy_from(&p.ps);
                let body = self.body_entity(slot);
                self.rt.host.clients[slot].entity_state = body;
            }
        }
    }

    /// `ClientEndFrame`'s last arm (Mac 0x1a47a8; cod2-killcam.md 5): a client out of "spectator"
    /// whose playerstate holds a follow copy is `ClientSpawn`ed at the copy's origin and yaw.
    fn spawn_at_follow_copy(&mut self, slot: usize, dead: bool) {
        let Some(p) = self.players[slot].as_mut() else {
            return;
        };
        let Some(f) = p.follow.take() else {
            return;
        };
        let (origin, yaw, e_flags) = match p.follow_copy.take() {
            Some(w) => (
                Vec3::from(w.origin()),
                w.f32("viewangles[1]"),
                w.i32("eFlags") as u32,
            ),
            None => match self.players.get(f.target).and_then(Option::as_ref) {
                Some(t) => (t.ps.origin, t.ps.view_angles[1], t.ps.e_flags),
                None => return,
            },
        };
        self.players[slot].as_mut().unwrap().ps.e_flags = e_flags;
        self.rt.engine_client_spawn(slot, origin.to_array(), yaw);
        let pm = if dead { pm_type::DEAD } else { pm_type::NORMAL };
        self.client_spawn(slot, origin, [0.0, yaw, 0.0], pm);
    }

    /// `ClientSpawn` (0x80f910e; cod2-combat.md 9.2) onto the `pm_type` `pm`: what it keeps of the
    /// client is named here, the rest starts fresh.
    fn client_spawn(&mut self, slot: usize, origin: Vec3, angles: [f32; 3], pm: i32) {
        // Before the body is placed, so the release's teleport lands under the spawn's.
        if let Some(id) = self.manned_gun(slot) {
            self.stop_using_turret(id);
        }
        let now = self.level_time;
        let Some(p) = self.players.get_mut(slot).and_then(Option::as_mut) else {
            return;
        };
        let mut ps = PlayerState::spawn(origin, angles[1], now);
        ps.client_num = slot as u32;
        ps.pm_type = pm;
        if pm == pm_type::SPECTATOR {
            set_spectator(&mut ps);
        }
        // Only the playing arms of the end frame and the think write these (cod2-protocol.md 15.6).
        if pm == pm_type::INTERMISSION {
            (ps.gravity, ps.ground_entity_num) = (0, 0);
        }
        // The spawn's angles go into `delta_angles`, pitch included, so the view starts on them
        // (`SetClientViewAngle` 0x80f940e).
        set_view_angles(&mut ps, &p.oldcmd, angles);
        ps.e_flags = spawn_e_flags(p.ps.e_flags);
        // The trigger is held off until it is let go (cod2-turrets.md 14).
        ps.pm_flags |= vcod_cod2::pmove::pmf::RESPAWNED;
        // The weapon state starts empty too: the held weapons and rounds are the host's.
        *p = Cod2Player {
            // Both are the entity's; `copied` is the playerstate's mark.
            body_events: BodyEvents {
                copied: 0,
                ..p.body_events
            },
            contents: p.contents,
            buttons: p.oldcmd.buttons,
            ..Cod2Player::new(ps, p.oldcmd)
        };
        self.rt.host.set_following(slot, None);
        // `ClientSpawn` ends in `ClientThink_real` on the last cmd, `commandTime` 100 ms back
        // (0x80f9492): a spectator's eye at 0, a dead one's on its way down, none at the intermission.
        if pm != pm_type::INTERMISSION {
            let cmd = UserCmd2 {
                server_time: now,
                ..p.oldcmd
            };
            let mut old = p.oldcmd;
            p.ps.command_time = now - 100;
            // Its aim block too: 100 ms of idle clock and stance factor
            // on the empty hands, and the spawn's view for the sway.
            p.fire_angles = p.aim.fire_angles(&vcod_cod2::pmove::aim::AimInput {
                ps: &p.ps,
                ws: &p.ws,
                defs: &self.combat.weapons,
                level_time: now,
                msec: 100,
                bob: &self.rules.bob,
            });
            let rand = &self.combat.rand;
            let pick = |n: usize| rand.rand() as usize % n;
            // The breath's scale comes out of it at 0.519216, tracked up
            // from 0 on the empty hands (cod2-protocol.md 15.7).
            let touched = vcod_cod2::pmove::weapon::armed_step_with(
                &mut p.ps,
                &mut p.ws,
                &cmd,
                &mut old,
                vcod_common::movetrace::MoveWorld::bare(&self.world.collision),
                self.rules,
                &self.combat.weapons,
                step_hooks(self.anims.as_deref(), &pick),
            );
            self.rt.host.client_impacts(slot, &touched);
        }
        // That think links him; the `spawn` call filed him in the tree.
        if pm == pm_type::NORMAL {
            p.solid = super::cod2_wire::pack_solid(&p.ps, CONTENTS_BODY);
        }
        let at = p.ps.origin.to_array();
        let state = &mut self.rt.host.cod2_mut().clients[slot];
        *state = Cod2ClientState {
            spawn_count: state.spawn_count + 1,
            // Written since the `spawn` call, by it or by the script after it.
            flags: state.flags,
            offhand: state.offhand,
            // The last think's, until the next one.
            view_angles: state.view_angles,
            anim_conditions: state.anim_conditions,
            ..Default::default()
        };
        self.rt.set_client_origin(slot, at);
    }

    /// Whether `slot` is a client playing in the world: not a spectator, at
    /// the intermission or dead (`pm_type` below `SPECTATOR`).
    pub fn playing(&self, slot: usize) -> bool {
        self.players
            .get(slot)
            .and_then(Option::as_ref)
            .is_some_and(|p| p.ps.pm_type < pm_type::SPECTATOR)
    }

    /// The level clock the last frame ran at.
    pub fn level_time(&self) -> i32 {
        self.level_time
    }

    pub fn frametime_ms(&self) -> i32 {
        self.frametime_ms
    }

    /// `SV_PacketEvent`'s skeleton cache reset, before a client packet's
    /// cmds (lnxded 0x80960e2): the next trace through any body builds its
    /// skeleton anew.
    pub fn packet(&mut self) {
        self.combat.new_stamp();
    }

    /// `G_GetSavePersist`: whether the level's `map_restart` or
    /// `exitLevel` asked to keep `game[]` and `pers[]`.
    pub fn save_persist(&self) -> bool {
        self.rt.host.save_persist
    }

    /// The hit rigs for the next level over `fs` ([`Cod2Init::rigs`]),
    /// when it is this level's.
    pub fn carried_rigs(
        &self,
        fs: Option<&Rc<Pk3Fs>>,
    ) -> Option<crate::game::cod2_combat::RigCache> {
        let same = matches!((self.rt.host.fs.as_ref(), fs), (Some(a), Some(b)) if Rc::ptr_eq(a, b));
        same.then(|| self.combat.rigs().clone())
    }

    /// The map's parts for the next level ([`Cod2Init::parts`]); it keeps
    /// them only for the same map over the same paks.
    pub fn carried_parts(&self) -> Rc<MapParts> {
        self.parts.clone()
    }

    /// What the next level keeps of this one: `game[]` and every `pers[]`
    /// under `savePersist`, and on a restart of the same map the compiled
    /// closures (`restart`).
    pub fn take_carry(&self, restart: bool) -> crate::game::script::Carry {
        let all = self.rt.take_carry();
        let keep = self.save_persist();
        crate::game::script::Carry {
            game: all.game.filter(|_| keep),
            pers: if keep { all.pers } else { Vec::new() },
            scripts: all.scripts.filter(|_| restart),
            gametype: all.gametype,
            // A restart keeps the paks' referenced flags; any other load touches each entry's reads
            // on its first use.
            models: match restart {
                true => all.models,
                false => all
                    .models
                    .and_then(|m| m.for_reload(self.rt.host.fs.as_ref())),
            },
            weapon_files: all.weapon_files,
            ..Default::default()
        }
    }
}

/// `P_DamageFeedback` (Mac 0x1a3366; cod2-combat.md 9.2), once `aimSpreadScale` has been read for
/// the next shots: the damage in per cent of max health, 127 at most, adds to it. The two angle
/// bytes are 255 for no direction.
fn damage_feedback(p: &mut Cod2Player, max_health: i32, level_time: i32) {
    if p.ps.pm_type > pm_type::INTERMISSION {
        return;
    }
    p.ps.damage_count = 0;
    if p.damage_blood < 1 || max_health < 1 {
        return;
    }
    let count = (p.damage_blood * 100 / max_health).min(127);
    p.ps.aim_spread_scale = (p.ps.aim_spread_scale + count as f32).min(255.0);
    // The view's damage kick (0x80f481c), pitched and rolled by the blow's direction against the
    // view; the aim block eases it out.
    let d = f64::from;
    let kick = fguard::clamp((d(0.2f32) * d(count as f32)) as f32, 5.0, 90.0);
    if p.damage_from_world {
        (p.damage_pitch, p.damage_yaw) = (255, 255);
        p.aim.kick_roll = 0.0;
        p.aim.kick_pitch = -kick;
    } else {
        let a = vcod_cod2::pmove::aim::vectoangles(p.damage_from.to_array());
        let axis = vcod_common::x87::angles_to_axis(Vec3::from_array(p.ps.view_angles));
        let dot = |v: Vec3| vcod_common::x87::dot(p.damage_from, v);
        p.aim.kick_roll = (dot(axis[1]) * -d(kick)) as f32;
        p.aim.kick_pitch = (d(kick) * dot(axis[0])) as f32;
        let byte = |deg: f32| (f64::from(deg) / 360.0 * 256.0) as i32;
        (p.damage_pitch, p.damage_yaw) = (byte(a[0]), byte(a[1]));
    }
    p.aim.kick_time = level_time - 20;
    p.damage_event += 1;
    p.ps.damage_count = count;
    p.damage_blood = 0;
}

/// The script's tables into the weapon state before a cmd: the held
/// weapons, the weapon in hand, the offhand, the rounds. They are the
/// truth between cmds, which the weapon builtins write.
fn sync_weapons_in(host: &GameHost, slot: usize, ws: &mut vcod_cod2::pmove::weapon::WeaponState) {
    let w = host
        .clients
        .get(slot)
        .map(|c| c.weapons)
        .unwrap_or_default();
    ws.held = w.held;
    ws.weapon = w.current;
    ws.offhand = host.cod2().clients[slot].offhand;
    if let Some(a) = host.clients.get(slot).map(|c| &c.ammo) {
        for i in 0..a.ammo.len() {
            ws.ammo[i] = i32::from(a.ammo[i]);
            ws.clip[i] = i32::from(a.clip[i]);
        }
    }
}

/// The weapon state's cmd back into the script's tables.
fn sync_weapons_out(host: &mut GameHost, slot: usize, ws: &vcod_cod2::pmove::weapon::WeaponState) {
    if let Some(w) = host.clients.get_mut(slot).map(|c| &mut c.weapons) {
        w.current = ws.weapon;
        w.held &= ws.held;
    }
    host.cod2_mut().clients[slot].offhand = ws.offhand;
    if let Some(a) = host.clients.get_mut(slot).map(|c| &mut c.ammo) {
        for i in 0..a.ammo.len() {
            a.ammo[i] = ws.ammo[i].clamp(i16::MIN.into(), i16::MAX.into()) as i16;
            a.clip[i] = ws.clip[i].clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        }
    }
}

/// The server's step: the anim script with its picks off `pick`, and the
/// events left to `ClientEvents`.
fn step_hooks<'a>(
    table: Option<&'a vcod_cod2::pmove::AnimTable>,
    pick: &'a dyn Fn(usize) -> usize,
) -> vcod_cod2::pmove::weapon::StepHooks<'a> {
    vcod_cod2::pmove::weapon::StepHooks {
        anims: table.map(|table| vcod_cod2::pmove::weapon::WeaponAnims { table, pick }),
        client_events: true,
    }
}

/// `pm_flags` 0x800000, which `ClientEndFrame` sets on every playing
/// client and `BG_PlayerStateToEntityState` reads as a visible body
/// (cod2-protocol.md 14.1).
pub const PMF_PLAYING: u32 = vcod_cod2::net::flags::PMF_CMD_STANCE as u32;
/// `pm_flags` and `eFlags` a retail spectator carries (cod2-protocol.md 9).
pub const PMF_SPECTATOR: u32 = vcod_cod2::net::flags::PMF_SPECTATOR_SEEN as u32;
const EF_TELEPORT_BIT: u32 = vcod_cod2::net::flags::EF_TELEPORT_BIT as u32;

/// `ClientSpawn`'s `eFlags` (Mac 0x1930a6; cod2-killcam.md 5): the vote and teleport bits kept, the
/// teleport bit flipped so no client lerps the body from where it was.
fn spawn_e_flags(old: u32) -> u32 {
    (old & (super::cod2_cmds::EF_VOTED | EF_TELEPORT_BIT)) ^ EF_TELEPORT_BIT
}

pub(super) fn set_bit(flags: &mut u32, bit: u32, on: bool) {
    *flags = if on { *flags | bit } else { *flags & !bit };
}

/// The spectator's `speed`, `gravity` and `pm_flags` as a retail
/// spectator's playerstate reads (cod2-protocol.md 9); its teleport bit
/// is whatever its spawns left.
fn set_spectator(ps: &mut PlayerState) {
    ps.pm_type = pm_type::SPECTATOR;
    ps.speed = 400;
    ps.gravity = 0;
    ps.pm_flags = PMF_SPECTATOR;
    // No ground trace runs for a spectator: the live spectator's
    // `groundEntityNum` reads 0 (cod2-protocol.md 15.6).
    ps.ground_entity_num = 0;
}

/// What `SetClientViewAngle` (0x80f85d8) holds a prone player's view in: 1.5's cone, folds
/// included.
fn prone_cone(ps: &PlayerState) -> Option<ProneCone> {
    let prone = ps.pm_flags & pmf::PRONE != 0 && ps.e_flags & ef::TURRET == 0;
    prone.then_some(ProneCone {
        direction: ps.prone_direction,
        torso_pitch: ps.prone_torso_pitch,
        rules: MoveRules::V1_5,
    })
}

/// `SetClientViewAngle`: the view at `angles`, the cmd's own angles kept
/// out through `delta_angles`.
pub(crate) fn set_view_angles(ps: &mut PlayerState, cmd: &UserCmd2, angles: [f32; 3]) {
    let angles = prone_cone(ps).map_or(angles, |cone| cone.hold(angles));
    for (i, a) in angles.into_iter().enumerate() {
        ps.delta_angles[i] = (angle_to_short(a) - cmd.angles[i]) & 0xffff;
    }
    ps.view_angles = angles;
}

/// `ANGLE2SHORT`.
fn angle_to_short(deg: f32) -> i32 {
    ((deg * 65536.0 / 360.0) as i32) & 0xffff
}

#[cfg(test)]
mod tests {
    use super::*;

    /// cod2-protocol.md 16: retail's client logs each one that reaches another client.
    #[test]
    fn a_body_never_carries_the_playerstate_only_events() {
        use vcod_cod2::net::events as ev;
        let mut ps = PlayerState::default();
        let mut body = BodyEvents::default();
        ps.add_event(ev::EV_STEP_VIEW, 3);
        ps.add_event(ev::EV_FOOTSTEP_RUN, 0);
        ps.add_event(ev::EV_BULLET_HIT_CLIENT_SMALL, 7);
        ps.add_event(ev::EV_FIRE_WEAPON, 9);
        body.copy_from(&ps);
        assert_eq!(body.sequence, 2);
        assert_eq!(body.copied, 4);
        assert_eq!(
            &body.events[..2],
            &[ev::EV_FOOTSTEP_RUN, ev::EV_FIRE_WEAPON]
        );
        assert_eq!(&body.parms[..2], &[0, 9]);
        // Nothing new: the ring stands.
        body.copy_from(&ps);
        assert_eq!(body.sequence, 2);
        // A spawn's memset puts the ring and the mark back to 0; the
        // entity's own count runs on.
        let mut ps = PlayerState::default();
        body.copied = 0;
        ps.add_event(ev::EV_FIRE_WEAPON, 1);
        body.copy_from(&ps);
        assert_eq!((body.sequence, body.copied), (3, 1));
        assert_eq!(body.events[2], ev::EV_FIRE_WEAPON);
    }

    #[test]
    fn a_cmd_s_event_walk_stops_at_the_ring_s_four() {
        let mut ps = PlayerState::default();
        let old = ps.event_sequence;
        for parm in 1..=6 {
            ps.add_event(100 + parm, parm);
        }
        assert_eq!(
            cmd_events(&ps, old),
            vec![(103, 3), (104, 4), (105, 5), (106, 6)]
        );
        assert_eq!(cmd_events(&ps, old + 5), vec![(106, 6)]);
    }

    #[test]
    fn the_lag_time_moves_forward_and_trails_by_a_second_at_most() {
        assert_eq!(lag_time(0, 950, 1000), 950);
        assert_eq!(lag_time(950, 900, 1000), 950);
        assert_eq!(lag_time(950, 1000, 1000), 1000);
        assert_eq!(lag_time(950, 100, 5000), 4000);
        assert_eq!(lag_time(950, i32::MIN, 1000), 950);
    }

    #[test]
    fn script_structs_land_in_level_struct() {
        use vcod_gsc::{ArrayKey, Target, Value, Vm};
        let src = "InitStructs() { level.struct = []; }\n\
                   CreateStruct() { struct = spawnstruct(); \
                   level.struct[level.struct.size] = struct; return struct; }\n";
        let mut vm = Vm::new();
        let ast = vcod_gsc::parse::parse_file(src).unwrap();
        let fns =
            vcod_gsc::compile::compile_file(&ast, "codescripts/struct", vm.interner_mut()).unwrap();
        vm.install(fns).unwrap();
        let mut host = GameHost::new(&crate::game::profile::COD2, vec![String::new(); 2048]);
        host.radiant_keys = crate::game::fields::parse_radiant_keys("vector origin\nint count\n");
        let block = |o: &str, n: &str| {
            [("origin", o), ("count", "3"), ("targetname", n)]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        host.cod2_mut().script_structs = vec![block("1 2 3", "a"), block("4 5 6", "b")];
        create_structs(&mut vm, &mut host);
        vm.with_cx(|cx| {
            let Target::Struct(level) = cx.level() else {
                panic!("level is a struct");
            };
            let structs = cx.intern_folded("struct");
            let Value::Array(arr) = cx.get_field(level, structs) else {
                panic!("level.struct is an array");
            };
            assert_eq!(cx.array_len(arr), 2);
            let Value::Struct(second) = cx.get_index(arr, ArrayKey::Int(1)) else {
                panic!("an entry is a struct");
            };
            let (origin, count, name) = (
                cx.intern_folded("origin"),
                cx.intern_folded("count"),
                cx.intern_folded("targetname"),
            );
            assert_eq!(cx.get_field(second, origin), Value::Vector([4.0, 5.0, 6.0]));
            assert_eq!(cx.get_field(second, count), Value::Int(3));
            let Value::String(n) = cx.get_field(second, name) else {
                panic!("targetname is a string");
            };
            assert_eq!(cx.resolve(n), "b");
        });
    }

    /// The bots' sight lines on mp_farmhouse, across a hedge wall and past it.
    #[test]
    fn a_hedge_wall_stops_a_look_and_no_round() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let level = Cod2Level::load(Rc::new(fs), "mp_farmhouse", "tdm", Default::default(), 0);
        let level = level.unwrap();
        let world = &level.world.collision;
        let across = [[-1725.1, 88.5, 35.5], [-2023.7, 20.3, 21.3]].map(Vec3::from_array);
        let past = [[-1694.6, 69.8, 36.7], [-1928.5, -83.5, 49.4]].map(Vec3::from_array);
        for ([eye, chest], seen) in [(across, false), (past, true)] {
            assert!(world.line_clear(eye, chest), "a round, {eye} to {chest}");
            assert_eq!(world.sight_clear(eye, chest), seen, "{eye} to {chest}");
        }
    }

    /// cod2-movement.md 9.
    #[test]
    fn a_mantle_block_stops_every_move_but_its_climbers() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let gsc = std::fs::read_to_string(vcod_common::manifest_path!(
            "/../cod2/tests/fixtures/turret/probe_turret.gsc"
        ))
        .unwrap();
        let mut cvars = crate::cvars::Cvars::new();
        for (k, v) in [
            ("probe_x", "-299"),
            ("probe_y", "1080"),
            ("probe_z", "43"),
            ("probe_yaw", "90"),
            ("probe_gun", "mg42_bipod_prone_mp"),
            ("probe_back", "56"),
        ] {
            cvars.set(k, v);
        }
        let script = ("maps/mp/gametypes/probe_turret".to_string(), gsc);
        let mut level = Cod2Level::load_with_script(
            Rc::new(fs),
            "mp_toujane",
            "probe_turret",
            script,
            cvars,
            0,
        )
        .unwrap();
        level.connect(0, "walker");
        let mut now = 0;
        let mut frame = |level: &mut Cod2Level, walk: bool| {
            for step in 1..=4 {
                let cmd = UserCmd2 {
                    server_time: now + step * 12,
                    forward_move: if walk { 127 } else { 0 },
                    ..Default::default()
                };
                level.client_think(0, &cmd);
            }
            now += 50;
            level.run_frame(now);
        };
        frame(&mut level, false);
        level.begin(0);
        for _ in 0..20 {
            frame(&mut level, false);
        }
        let start = level.players[0].as_ref().unwrap().ps.clone();
        let mut strafe = |level: &mut Cod2Level| {
            let at = level.level_time;
            let p = level.players[0].as_mut().unwrap();
            p.ps = start.clone();
            p.ps.command_time = at;
            for _ in 0..20 {
                frame(level, true);
            }
            let ps = &level.players[0].as_ref().unwrap().ps;
            (ps.origin - start.origin).truncate()
        };
        let free = strafe(&mut level);
        assert!(free.length() > 100.0, "the walk is clear: {free}");
        let dir = free.normalize().extend(0.0);
        let (mins, maxs) = (start.mins, start.maxs);
        let end = start.origin + dir * 60.0;
        let at = level.level_time;
        level.spawn_mantle_block(1, end, (mins, maxs), 60_000, at);
        let blocked = strafe(&mut level);
        assert!(
            blocked.length() < 31.0 && blocked.length() > 25.0,
            "stopped at the block: {blocked}"
        );
        level.mantle_blocks.list[0].2.owner = 0;
        let own = strafe(&mut level);
        assert!((own - free).length() < 1.0, "{own} vs {free}");
    }

    /// 32 cmds a frame, stamped a second apart from a second ahead.
    #[test]
    fn cmds_stamped_ahead_run_no_further_than_level_time_allows() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let gsc = std::fs::read_to_string(vcod_common::manifest_path!(
            "/../cod2/tests/fixtures/moves/probe_moves.gsc"
        ))
        .unwrap();
        let mut cvars = crate::cvars::Cvars::new();
        for (k, v) in [
            ("probe_x", "-299"),
            ("probe_y", "997"),
            ("probe_z", "43"),
            ("probe_yaw", "90"),
        ] {
            cvars.set(k, v);
        }
        let script = ("maps/mp/gametypes/probe_moves".to_string(), gsc);
        let mut level =
            Cod2Level::load_with_script(Rc::new(fs), "mp_toujane", "probe_moves", script, cvars, 0)
                .unwrap();
        level.connect(0, "runner");
        let mut now = 0;
        let mut frame = |level: &mut Cod2Level, times: &dyn Fn(i32) -> Vec<i32>, walk: bool| {
            for server_time in times(now) {
                let cmd = UserCmd2 {
                    server_time,
                    forward_move: if walk { 127 } else { 0 },
                    ..Default::default()
                };
                level.client_think(0, &cmd);
            }
            now += 50;
            level.run_frame(now);
        };
        let honest = |now: i32| (1..=4).map(|k| now + 12 * k).collect();
        let ahead = |now: i32| (1..=32).map(|k| now + 1000 * k).collect();
        frame(&mut level, &honest, false);
        level.begin(0);
        for _ in 0..20 {
            frame(&mut level, &honest, false);
        }
        let start = level.players[0].as_ref().unwrap().ps.clone();
        assert_eq!(start.pm_type, pm_type::NORMAL);
        let mut run = |level: &mut Cod2Level, times: &dyn Fn(i32) -> Vec<i32>| {
            let at = level.level_time;
            let p = level.players[0].as_mut().unwrap();
            p.ps = start.clone();
            p.ps.command_time = at;
            for _ in 0..20 {
                frame(level, times, true);
                let ps = &level.players[0].as_ref().unwrap().ps;
                assert!(ps.command_time <= level.level_time + 200);
            }
            let ps = &level.players[0].as_ref().unwrap().ps;
            (ps.origin - start.origin).truncate().length()
        };
        let walked = run(&mut level, &honest);
        let flood = run(&mut level, &ahead);
        assert!(walked > 100.0, "the walk is clear: {walked}");
        let allowed = walked + start.speed as f32 * 0.25;
        assert!(flood <= allowed, "flood {flood}, walk {walked}");
    }

    /// Yaw -1.2 from 0.7 degrees below packs as 255 both.
    #[test]
    fn a_direction_that_packs_as_none_keeps_its_direction() {
        let mut p = Cod2Player::new(PlayerState::default(), UserCmd2::default());
        let dir = Vec3::new(0.9997134, -0.02088902, 0.01170162);
        p.damage_blood = 40;
        p.damage_from = dir;
        damage_feedback(&mut p, 100, 0);
        assert_eq!((p.damage_pitch, p.damage_yaw), (255, 255));
        assert_eq!(p.damage_dir(), Some(dir));
        p.damage_from_world = true;
        assert_eq!(p.damage_dir(), None);
    }

    /// `G_FreeEntity`'s sweep (0x811eb3e).
    #[test]
    fn a_thrower_who_left_is_not_his_successor() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let gsc = std::fs::read_to_string(vcod_common::manifest_path!(
            "/../cod2/tests/fixtures/moves/probe_moves.gsc"
        ))
        .unwrap();
        let script = ("maps/mp/gametypes/probe_moves".to_string(), gsc);
        let mut level = Cod2Level::load_with_script(
            Rc::new(fs),
            "mp_toujane",
            "probe_moves",
            script,
            crate::cvars::Cvars::new(),
            0,
        )
        .unwrap();
        level.connect(0, "thrower");
        level.connect(1, "bystander");
        let at = Vec3::new(0.0, 1000.0, 100.0);
        let mine = level
            .fire_grenade(Some(0), 1, at, Vec3::ZERO, 3000)
            .unwrap();
        let theirs = level
            .fire_grenade(Some(1), 1, at, Vec3::ZERO, 3000)
            .unwrap();
        level.disconnect(0);
        level.connect(0, "successor");
        assert_eq!(level.combat.missiles[mine].owner, None);
        assert_eq!(level.combat.missiles[theirs].owner, Some(1));
        // Nothing reads the blast list on CoD2: a frame drops it.
        level.rt.host.blast_noises.push(([0.0; 3], None));
        level.run_frame(50);
        assert!(level.rt.host.blast_noises.is_empty());
    }
}
