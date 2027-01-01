//! CoD4 1.7 sound in the client (docs/research/cod4-sound.md): the zones' aliases as an
//! [`AliasTable`], their loaded sounds as `.wav` files on the search path's overlay, and
//! `CG_EntityEvent`'s sound arms.

use glam::Vec3;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use vcod_cod4::assets::Assets;
use vcod_cod4::assets::weapon::Weapon;
use vcod_cod4::es_word;
use vcod_cod4::map::stub_name;
use vcod_cod4::sound::{Alias, ChannelDef, SURFACES, SoundSet};
use vcod_cod4::weapon_file::TextWeapon;

use crate::audio::alias::{AliasRow, AliasTable, ChannelRow, MAX_PROBABILITY, MasterSlave};
use crate::audio::cod2::{PROBABILITY_SCALE, VfCurve};
use crate::audio::cues::{self, Cue, Source};
use crate::play::cod4::{ET_EVENTS, ET_GENERAL, Fired};

/// `ENTITYNUM_WORLD`, which retail plays positional one-shots on.
const ENTITYNUM_WORLD: u32 = 1022;
/// `CS_SOUNDALIASES`: an entity's `loopSound` and `EV_SOUND_ALIAS`'s parm
/// index the alias names from here (cod4-sound.md 4).
pub const CS_SOUND_ALIASES: u16 = 1342;

/// On the world entity at `pos`.
pub(crate) fn at_point(alias: impl Into<String>, pos: Vec3) -> Cue {
    Cue::on(alias, ENTITYNUM_WORLD, pos)
}

/// The weapon fields the event arms read, by weapon name.
#[derive(Clone, Debug, Default)]
pub struct WeaponAv {
    /// `SndAliasCustom` slots by field name (`fireSound`).
    pub sounds: HashMap<&'static str, String>,
    /// `bounceSound`, per surface type.
    pub bounce: Vec<Option<String>>,
    /// `impactType` (`WeaponDef` +312): 1 small bullet, 2 large, 3 AP,
    /// 4 shotgun, 5 grenade bounce, 6 grenade explode, 7 rocket explode,
    /// 8 dud.
    pub impact_type: u32,
    /// `FxEffectDef` slots by field name (`worldFlashEffect`).
    pub effects: HashMap<&'static str, String>,
    /// `clipOnly` (+1280) or `cancelAutoHolsterWhenEmpty` (+1288): EV_NOAMMO
    /// plays no dry fire (`iw3mp.exe` 0x43633b).
    pub quiet_empty: bool,
    /// The depth a round passes per surface type, all 0 for none: `penetrateType`'s (`WeaponDef`
    /// +308) row of `info/bullet_penetration_mp` (`iw3mp.exe` 0x455c1c..0x455c65).
    pub penetration: [f32; 29],
    /// `WeaponDef` +1364: an explode event's ragdoll push reaches this far (`iw3mp.exe` 0x436b2e,
    /// cod4-player-anims.md 10.1).
    pub explosion_radius: f32,
    /// The wear and the remove anim are named: the view's own events leave the item sound to their
    /// notetracks (cod4-sound.md 4.3).
    pub night_vision_anims: [bool; 2],
}

impl WeaponAv {
    /// `table` holds the penetration depths by `penetrateType`.
    fn of(w: &Weapon, table: &[[f32; 29]], effects: HashMap<&'static str, String>) -> WeaponAv {
        let word = |at: usize| {
            w.raw
                .get(at..at + 4)
                .map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()))
        };
        WeaponAv {
            sounds: w.sounds.clone(),
            bounce: w.bounce_sounds.clone(),
            impact_type: word(IMPACT_TYPE),
            effects,
            quiet_empty: [1280, 1288].iter().any(|&o| word(o) != 0),
            penetration: table
                .get(word(PENETRATE_TYPE) as usize)
                .copied()
                .unwrap_or_default(),
            explosion_radius: word(EXPLOSION_RADIUS) as i32 as f32,
            night_vision_anims: NIGHT_VISION_ANIMS.map(|k| {
                w.xanims
                    .get(k)
                    .and_then(Option::as_deref)
                    .is_some_and(|a| !a.is_empty())
            }),
        }
    }

    fn sound(&self, field: &str) -> Option<&str> {
        self.sounds
            .get(field)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }
}

/// `WeaponDef.impactType`'s offset (cod4-sound.md 4).
const IMPACT_TYPE: usize = 312;

/// `WeaponDef.explosionRadius`'s offset (`weapon_file`'s field table).
const EXPLOSION_RADIUS: usize = 1364;

/// `WeaponDef.penetrateType`'s offset (`weapon_file`'s field table).
const PENETRATE_TYPE: usize = 308;

/// `nightVisionWearAnim` (+184) and `nightVisionRemoveAnim` (+188) in
/// `Weapon::xanims`, which starts at +80.
const NIGHT_VISION_ANIMS: [usize; 2] = [26, 27];

/// `BG_ParsePenetrationDepthTable`: a row per `penetrateType` (none, small, medium, large) of
/// depths per surface type, row 0 and surface 0 left 0. `None` off the wrong header.
pub fn penetration_table(text: &str) -> Option<[[f32; 29]; 4]> {
    let mut parts = text.split('\\');
    if parts.next()?.trim() != "BULLET_PEN_TABLE" {
        return None;
    }
    let mut keys = HashMap::new();
    while let (Some(k), Some(v)) = (parts.next(), parts.next()) {
        keys.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
    }
    let mut t = [[0.0; 29]; 4];
    for (row, kind) in ["small", "medium", "large"].iter().enumerate() {
        for (surf, name) in SURFACES.iter().enumerate().skip(1) {
            if let Some(v) = keys.get(&format!("{kind}_{name}")) {
                t[row + 1][surf] = v.parse().unwrap_or(0.0);
            }
        }
    }
    Some(t)
}

/// The first zone holding a weapon wins, then `files` (`weapon_file::load_overlay`'s).
pub fn weapons_from(
    zones: &[&Assets],
    files: &[(String, TextWeapon)],
) -> HashMap<String, WeaponAv> {
    let table = zones
        .iter()
        .flat_map(|a| &a.raw_files)
        .find(|r| r.name.eq_ignore_ascii_case("info/bullet_penetration_mp"))
        .and_then(|r| penetration_table(&vcod_common::text::latin1(&r.data)))
        .unwrap_or_default();
    let mut out = HashMap::new();
    for a in zones {
        for w in &a.weapons {
            if w.name.starts_with(',') || out.contains_key(&w.name) {
                continue;
            }
            let effects = w
                .effects
                .iter()
                .map(|(k, id)| (*k, stub_name(&a.fx[id.index()].name).to_string()))
                .collect();
            out.insert(w.name.clone(), WeaponAv::of(w, &table, effects));
        }
    }
    let spelled: HashMap<String, String> = out
        .keys()
        .map(|n| (n.to_ascii_lowercase(), n.clone()))
        .collect();
    for (name, t) in files {
        let name = spelled.get(name).unwrap_or(name).clone();
        out.insert(name, WeaponAv::of(&t.weapon, &table, t.effects.clone()));
    }
    out
}

/// A 2D row's stereo level (`SND_ApplyChannelMap`, cod4-sound.md 2): the map's stereo source row
/// against the default map's 1; `amb_rear` plays at half. The LFE and centre sends reach a
/// multichannel output only.
pub fn stereo_speaker_gain(map: Option<&vcod_cod4::assets::sound::SpeakerMap>) -> f32 {
    let Some(m) = map else {
        return 1.0;
    };
    let rows = &m.maps[1][0];
    let level = |speaker: u32| {
        rows.iter()
            .find(|s| s.speaker == speaker)
            .map_or(1.0, |s| s.levels[0].max(s.levels[1]))
    };
    (level(0) + level(1)) / 2.0
}

fn row(a: &Alias, channels: &[ChannelDef]) -> AliasRow {
    let (dist_min, dist_max) = a.dist;
    let c = channels.get(a.channel());
    let gain = if c.is_some_and(|c| !c.is3d) {
        stereo_speaker_gain(a.speaker_map.as_deref())
    } else {
        1.0
    };
    AliasRow {
        name: a.name.clone(),
        file: a.file.path().to_string(),
        sequence: i64::from(a.sequence),
        vol: (a.vol.0 * gain, a.vol.1 * gain),
        pitch: a.pitch,
        dist: (dist_min, dist_max.max(dist_min)),
        // A row the file lacks is heard from its place and stacks.
        channel: ChannelRow {
            index: a.channel() as u8,
            spatial: c.is_none_or(|c| c.is3d),
            restricted: c.is_some_and(|c| c.restricted),
            priority: c.map_or(0, |c| c.priority),
            max_voices: c.map_or(u8::MAX, |c| c.max_voices),
        },
        streamed: a.streamed(),
        looping: a.looping(),
        probability: ((a.probability * PROBABILITY_SCALE) as u32).clamp(1, MAX_PROBABILITY),
        master_slave: if a.master() {
            MasterSlave::Master
        } else if a.slave() {
            MasterSlave::Slave(a.slave_percentage)
        } else {
            MasterSlave::None
        },
        lod: (-1.0, -1.0),
        loadspec: String::new(),
        curve: a.curve.as_ref().map(|knots| {
            Arc::new(VfCurve {
                name: String::new(),
                knots: knots.clone(),
            })
        }),
        secondary: a.secondary.clone(),
        start_delay_ms: a.start_delay_ms.max(0) as u32,
        csv: String::new(),
        order: 0,
        subtitle: None,
    }
}

/// The aliases of a set of zones as the audio system's table.
pub fn table(set: &SoundSet) -> AliasTable {
    let mut t = AliasTable {
        skipped: set.skipped,
        ..AliasTable::default()
    };
    for (name, rows) in &set.aliases {
        let rows: Vec<AliasRow> = rows.iter().map(|a| row(a, &set.channels)).collect();
        if !rows.is_empty() {
            t.rows.insert(name.clone(), rows);
        }
    }
    t
}

/// As `.wav` files at the `sound/` path an alias row's file reads; those that do not convert are
/// logged and left out.
pub fn overlay_files(set: &SoundSet) -> crate::cod4_fly::OverlayFiles {
    set.loaded
        .iter()
        .filter_map(|(name, l)| match vcod_cod4::sound::wav(l) {
            Ok(w) => Some((format!("sound/{name}"), w)),
            Err(e) => {
                log::warn!("cod4: {e:#}");
                None
            }
        })
        .collect()
}

pub(crate) struct Cod4Sounds {
    table: Option<AliasTable>,
    names: HashSet<String>,
    pub(crate) weapons: Arc<HashMap<String, WeaponAv>>,
    /// Cues the events asked for whose alias the table has, and the names of those it does not.
    pub(crate) started: usize,
    pub(crate) missing: HashSet<String>,
}

impl Cod4Sounds {
    pub(crate) fn new(set: &SoundSet, weapons: Arc<HashMap<String, WeaponAv>>) -> Cod4Sounds {
        Cod4Sounds {
            table: Some(table(set)),
            names: set.aliases.keys().cloned().collect(),
            weapons,
            started: 0,
            missing: HashSet::new(),
        }
    }

    /// The table, once: the audio system takes it on the first frame.
    pub(crate) fn take_table(&mut self) -> Option<AliasTable> {
        self.table.take()
    }

    /// [`bullet_cues`] through [`Self::keep_known`].
    pub(crate) fn bullet_cues(
        &mut self,
        f: &Fired,
        weapons: &[String],
        hit: &crate::cod4_fx::BulletHit,
        eye: Option<Vec3>,
    ) -> Vec<Cue> {
        let cues = bullet_cues(f, weapons, &self.weapons, hit, eye);
        self.keep_known(cues)
    }

    /// Those the table has, counted into [`Self::started`]; the others go to [`Self::missing`].
    fn keep_known(&mut self, mut cues: Vec<Cue>) -> Vec<Cue> {
        cues.retain(|c| {
            let known = self.has(&c.alias);
            if !known {
                self.missing.insert(c.alias.clone());
            }
            known
        });
        self.started += cues.len();
        cues
    }

    pub(crate) fn has(&self, alias: &str) -> bool {
        self.names.contains(&alias.to_ascii_lowercase())
    }

    /// [`event_cues`] through [`Self::keep_known`]; `weapons` is the gamestate's weapon list.
    pub(crate) fn cues(
        &mut self,
        f: &Fired,
        weapons: &[String],
        configstring: &dyn Fn(u16) -> String,
    ) -> Vec<Cue> {
        let cues = event_cues(f, weapons, &self.weapons, configstring);
        self.keep_known(cues)
    }
}

/// The drawn playerstate's client, whose own ring's sounds play on its entity, and a shooter's
/// drawn `tag_flash` (`None` the playerstate's view, else the entity).
pub(crate) struct Placement<'a> {
    pub own: Option<u32>,
    pub flash: &'a dyn Fn(Option<u32>) -> Option<Vec3>,
}

/// One thing a fired event asks of the audio system.
#[derive(Debug, PartialEq)]
pub(crate) enum SoundOp {
    Play(Cue),
    /// `EV_SOUND_ALIAS_AS_MASTER`'s `SND_PlaySoundAliasAsMaster`.
    PlayAsMaster(Cue),
    /// `EV_STOPSOUNDS`'s `SND_StopSoundsOnEnt`.
    StopEntity(u32),
}

/// `f`'s cues placed as retail places them (cod4-sound.md 4): our own ring's on our entity, a shot
/// at the shooter's `tag_flash`, the master and stop arms as their own ops.
pub(crate) fn place(f: &Fired, cues: Vec<Cue>, at: &Placement) -> Vec<SoundOp> {
    if f.name == "EV_STOPSOUNDS" {
        return f
            .entity
            .or(at.own)
            .map(SoundOp::StopEntity)
            .into_iter()
            .collect();
    }
    let shot = matches!(
        f.name,
        "EV_FIRE_WEAPON" | "EV_FIRE_WEAPON_LASTSHOT" | "EV_FIRE_WEAPON_MG42" | "EV_USE_OFFHAND"
    );
    let flash = shot.then(|| (at.flash)(f.entity)).flatten();
    cues.into_iter()
        .map(|mut c| {
            if let Source::Entity { num, pos } = c.source
                && f.entity.is_none()
                && num == 0
                && let Some(own) = at.own
            {
                c.source = Source::Entity { num: own, pos };
            }
            if let (Some(flash), Source::Entity { num, .. }) = (flash, c.source) {
                c.source = Source::Tag { num, pos: flash };
            }
            if f.name == "EV_SOUND_ALIAS_AS_MASTER" {
                SoundOp::PlayAsMaster(c)
            } else {
                SoundOp::Play(c)
            }
        })
        .collect()
}

/// Runs one of [`place`]'s ops on `audio`: the voice a play started.
pub(crate) fn play_op(
    audio: &mut crate::audio::AudioSystem,
    fs: &dyn vcod_common::asset_source::AssetSource,
    op: SoundOp,
) -> Option<crate::audio::voices::VoiceId> {
    match op {
        SoundOp::Play(c) => audio.play(fs, c),
        SoundOp::PlayAsMaster(c) => audio.play_as_master(fs, c),
        SoundOp::StopEntity(n) => {
            audio.stop_entity(n);
            None
        }
    }
}

/// `(key, alias, origin)` per sound entity (`CG_AddEntityLoopSound`, `CG_AddClientSideSounds`); the
/// map's createfx sounds are entities 1024 on. `pos_of` places an entity's loop.
pub fn loop_sounds(
    ents: &[vcod_cod4::net::delta::EntityState],
    configstring: &dyn Fn(u16) -> String,
    client: &[(Vec3, String)],
    pos_of: &dyn Fn(&vcod_cod4::net::delta::EntityState) -> Vec3,
) -> crate::audio::LoopSounds {
    let mut out = BTreeMap::new();
    for e in ents {
        let n = e.0[es_word!(ET_GENERAL, "loopSound")];
        if n == 0 || e.etype() >= crate::play::cod4::ET_EVENTS {
            continue;
        }
        let alias = configstring(CS_SOUND_ALIASES + n as u16);
        let pos = pos_of(e);
        out.insert(e.number(), (n as i32, Some(alias), pos));
    }
    for (i, (pos, alias)) in client.iter().enumerate() {
        let num = vcod_cod4::fx::createfx::SOUND_ENTITY_BASE + i as u32;
        out.insert(num, (0, Some(alias.clone()), *pos));
    }
    out
}

/// Where `CG_AddEntityLoopSound` plays the loop of `e` at `o` (cod4-sound.md 4), `bounds` the
/// inline models'.
pub fn loop_origin(
    e: &vcod_cod4::net::delta::EntityState,
    o: Vec3,
    bounds: &dyn Fn(usize) -> Option<(Vec3, Vec3)>,
) -> Vec3 {
    let model = bounds(e.0[es_word!(ET_GENERAL, "index")] as usize);
    crate::audio::loop_origin(o, e.0[es_word!(ET_GENERAL, "solid")] as i32, model)
}

/// The impact sound at the world hit (`CG_BulletHitEvent`, cod4-sound.md 4), and `whizby` when the
/// bullet passed the listener at `eye`.
pub fn bullet_cues(
    f: &Fired,
    weapons: &[String],
    defs: &HashMap<String, WeaponAv>,
    hit: &crate::cod4_fx::BulletHit,
    eye: Option<Vec3>,
) -> Vec<Cue> {
    let mut out = Vec::new();
    let weapon = crate::play::cod4::weapon_name(weapons, f.weapon).and_then(|w| defs.get(w));
    // A player's box plays nothing here: the server's `EV_BULLET_HIT`
    // carries the flesh hit and its whizby (cod4-effects.md 12.2).
    if hit.body.is_some() {
        return out;
    }
    if hit.hit
        && let Some(a) = weapon.and_then(|w| impact_sound(w, hit.surf, 0))
    {
        out.push(at_point(a, hit.end));
    }
    // A penetrating round's further contacts: the `_exit` sounds on the far
    // sides (impact flag 4), the plain ones where it enters again.
    for p in hit.pierced.iter().flatten() {
        let flags = if p.exit { 4 } else { 0 };
        if let Some(a) = weapon.and_then(|w| impact_sound(w, p.surf, flags)) {
            out.push(at_point(a, p.at));
        }
    }
    out.extend(eye.and_then(|eye| whizby_cue(hit.muzzle, hit.end, eye)));
    out
}

/// `iw3mp.exe` 0x457f40 (cod4-effects.md 12): `eye` at least 64 units clear of both ends
/// (0x457fe4..0x458011) and within 140 of the line (0x70bbe8); the sound plays 16 units back up the
/// line from the nearest point.
pub fn whizby_cue(muzzle: Vec3, end: Vec3, eye: Vec3) -> Option<Cue> {
    cues::whizby(muzzle, end, eye, 64.0, 140.0, 16.0).map(|pos| at_point("whizby", pos))
}

/// `specialty_quieter`'s bit in `perks` (Dead Silence; `bg_perkNames`'
/// order, cod4-sound.md 4).
const PERK_QUIETER: u32 = 0x100;

/// `CG_RegisterSurfaceTypeSounds`' name: `<prefix>_<surface>`, the
/// surface clamped into the table.
fn surface(prefix: &str, surf: u32) -> String {
    format!(
        "{prefix}_{}",
        SURFACES[(surf as usize).min(SURFACES.len() - 1)]
    )
}

/// `CG_EntityEvent`'s sound arms, the names `CG_RegisterSounds` builds (iw3mp.exe 0x43e140). The
/// playerstate's own ring takes the `_plr` aliases.
pub fn event_cues(
    f: &Fired,
    weapons: &[String],
    defs: &HashMap<String, WeaponAv>,
    configstring: &dyn Fn(u16) -> String,
) -> Vec<Cue> {
    let plr = f.entity.is_none();
    let num = f.entity.unwrap_or(0);
    let on_ent = |alias: String| Cue::on(alias, num, f.origin);
    let weapon = crate::play::cod4::weapon_name(weapons, f.weapon).and_then(|w| defs.get(w));
    // The player's view plays the `Player` field alone: an empty one is silent (`iw3mp.exe`
    // 0x43625b, 0x43633b).
    let pick = |npc: &str, player: &str| -> Option<String> {
        let w = weapon?;
        w.sound(if plr { player } else { npc }).map(str::to_string)
    };
    let plr_tag = if plr { "_plr" } else { "" };
    // Dead Silence takes the `q` set: 29 added to the surface index (`iw3mp.exe`
    // 0x435de9..0x435dfc; the tables at 0x43e370).
    let q = if f.perks & PERK_QUIETER != 0 { "q" } else { "" };
    let surf_of = |s: &str| -> String {
        // `step_run` / `step_run_plr`, `land` / `land_plr`.
        format!("{q}{s}{plr_tag}")
    };
    let state_u32 = |w: usize| f.state.as_ref().map_or(0, |e| e.0[w]);
    let mut out = Vec::new();
    match f.id {
        // EV_LANDING_DEFAULT..EV_LANDING_PAINTEDMETAL, then the pain ones.
        77..=105 => out.push(on_ent(surface(&surf_of("land"), f.id - 77))),
        106..=134 => {
            out.push(on_ent(surface(&surf_of("land"), f.id - 106)));
            out.push(on_ent("land_damage".into()));
        }
        _ => {}
    }
    let gear = |kind: &str| {
        if plr {
            format!("{q}gear_rattle_plr_{kind}")
        } else {
            format!("{q}gear_rattle_{kind}")
        }
    };
    match f.name {
        "EV_FOOTSTEP_SPRINT" => {
            out.push(on_ent(surface(&surf_of("step_sprint"), f.parm)));
            out.push(on_ent(gear("sprint")));
        }
        "EV_FOOTSTEP_RUN" | "EV_JUMP" => {
            out.push(on_ent(surface(&surf_of("step_run"), f.parm)));
            out.push(on_ent(gear("run")));
        }
        "EV_FOOTSTEP_WALK" => {
            out.push(on_ent(surface(&surf_of("step_walk"), f.parm)));
            out.push(on_ent(gear("walk")));
        }
        "EV_FOOTSTEP_PRONE" => {
            out.push(on_ent(surface(&surf_of("step_prone"), f.parm)));
            out.push(on_ent(gear("walk")));
        }
        "EV_FOLIAGE_SOUND" => out.push(on_ent("movement_foliage".into())),
        // A script `playSound` on the entity, at its `trBase`.
        "EV_SOUND_ALIAS" | "EV_SOUND_ALIAS_AS_MASTER" if f.parm != 0 => {
            let alias = configstring(CS_SOUND_ALIASES + f.parm as u16);
            if !alias.is_empty() {
                out.push(on_ent(alias));
            }
        }
        // `CG_FireWeapon`: on the last shot `lastShotSoundPlayer`, else `lastShotSound`, wins over
        // both.
        "EV_FIRE_WEAPON" | "EV_FIRE_WEAPON_LASTSHOT" | "EV_FIRE_WEAPON_MG42" => {
            let either = |npc: &str, player: &str| {
                let w = weapon?;
                plr.then(|| w.sound(player))
                    .flatten()
                    .or_else(|| w.sound(npc))
                    .map(str::to_string)
            };
            let last = (f.name == "EV_FIRE_WEAPON_LASTSHOT")
                .then(|| either("lastShotSound", "lastShotSoundPlayer"))
                .flatten();
            if let Some(a) = last.or_else(|| either("fireSound", "fireSoundPlayer")) {
                out.push(on_ent(a));
            }
        }
        "EV_RELOAD" => out.extend(pick("reloadSound", "reloadSoundPlayer").map(on_ent)),
        "EV_RELOAD_FROM_EMPTY" => {
            out.extend(pick("reloadEmptySound", "reloadEmptySoundPlayer").map(on_ent))
        }
        "EV_RELOAD_START" => {
            out.extend(pick("reloadStartSound", "reloadStartSoundPlayer").map(on_ent))
        }
        "EV_RELOAD_END" => out.extend(pick("reloadEndSound", "reloadEndSoundPlayer").map(on_ent)),
        "EV_RAISE_WEAPON" => out.extend(pick("raiseSound", "raiseSoundPlayer").map(on_ent)),
        "EV_FIRST_RAISE_WEAPON" => {
            out.extend(pick("firstRaiseSound", "firstRaiseSoundPlayer").map(on_ent))
        }
        "EV_PUTAWAY_WEAPON" => out.extend(pick("putawaySound", "putawaySoundPlayer").map(on_ent)),
        "EV_WEAPON_ALT" => out.extend(pick("altSwitchSound", "altSwitchSoundPlayer").map(on_ent)),
        "EV_PULLBACK_WEAPON" => {
            out.extend(pick("pullbackSound", "pullbackSoundPlayer").map(on_ent))
        }
        // The pin and the swing, for the thrower's own view alone (`iw3mp.exe` 0x4367b9, 0x45a9d0).
        "EV_PREP_OFFHAND" | "EV_USE_OFFHAND" if plr => {
            let offhand = crate::play::cod4::weapon_name(weapons, f.parm).and_then(|w| defs.get(w));
            let field = match f.name {
                "EV_PREP_OFFHAND" => "pullbackSound",
                _ => "fireSound",
            };
            out.extend(
                offhand
                    .and_then(|w| w.sound(field))
                    .map(|a| on_ent(a.into())),
            );
        }
        "EV_RECHAMBER_WEAPON" => {
            out.extend(pick("rechamberSound", "rechamberSoundPlayer").map(on_ent))
        }
        "EV_MELEE_SWIPE" => {
            out.extend(pick("meleeSwipeSound", "meleeSwipeSoundPlayer").map(on_ent))
        }
        // On a body the struck entity plays, off the world the point (cod4-sound.md 4; the names
        // registered at iw3mp.exe 0x6cba98..0x6cbacc).
        "EV_MELEE_HIT" | "EV_MELEE_MISS" => {
            let hit = f.name == "EV_MELEE_HIT";
            let own = weapon.and_then(|w| {
                w.sound(if hit {
                    "meleeHitSound"
                } else {
                    "meleeMissSound"
                })
            });
            let alias = match (f.parm != 0, own, hit) {
                (true, _, true) => "melee_knife_hit_body",
                (true, _, false) => "melee_knife_hit_other",
                (false, Some(a), _) => a,
                (false, None, true) => "melee_hit",
                (false, None, false) => "melee_hit_other",
            };
            let other = state_u32(es_word!(ET_EVENTS, "otherEntityNum"));
            out.push(Cue::on(
                alias,
                if hit { other } else { ENTITYNUM_WORLD },
                f.origin,
            ));
        }
        "EV_NOAMMO" if !weapon.is_some_and(|w| w.quiet_empty) => {
            out.extend(pick("emptyFireSound", "emptyFireSoundPlayer").map(on_ent))
        }
        "EV_DETONATE" => out.extend(pick("detonateSound", "detonateSoundPlayer").map(on_ent)),
        // The goggles (`iw3mp.exe` 0x436963, 0x4369b9, cod4-sound.md 4.3).
        "EV_NIGHTVISION_WEAR" | "EV_NIGHTVISION_REMOVE" => {
            let wear = f.name == "EV_NIGHTVISION_WEAR";
            let anim = weapon.is_some_and(|w| w.night_vision_anims[usize::from(!wear)]);
            let on_gun = f.ps_eflags & vcod_cod4::net::flags::EF_TURRET != 0;
            if plr && (on_gun || !anim) {
                let item = if wear { "on" } else { "off" };
                out.push(on_ent(format!("item_nightvision_{item}")));
            }
            let (npc, player) = match wear {
                true => ("nightVisionWearSound", "nightVisionWearSoundPlayer"),
                false => ("nightVisionRemoveSound", "nightVisionRemoveSoundPlayer"),
            };
            out.extend(pick(npc, player).map(on_ent));
        }
        "EV_ITEM_PICKUP" | "EV_AMMO_PICKUP" => {
            let item = crate::play::cod4::weapon_name(weapons, f.parm).and_then(|w| defs.get(w));
            let (npc, player) = if f.name == "EV_ITEM_PICKUP" {
                ("pickupSound", "pickupSoundPlayer")
            } else {
                ("ammoPickupSound", "ammoPickupSoundPlayer")
            };
            if let Some(w) = item {
                let s = if plr { w.sound(player) } else { None };
                out.extend(s.or_else(|| w.sound(npc)).map(|s| on_ent(s.to_string())));
            }
        }
        "EV_BULLET_HIT" => {
            let surf = state_u32(es_word!(ET_EVENTS, "surfType"));
            let flags = state_u32(es_word!(ET_EVENTS, "un1"));
            if let Some(a) = weapon.and_then(|w| impact_sound(w, surf, flags)) {
                out.push(at_point(a, f.origin));
            }
        }
        "EV_BULLET_HIT_CLIENT_SMALL" => out.push(at_point(
            surface("bullet_small", state_u32(es_word!(ET_EVENTS, "surfType"))),
            f.origin,
        )),
        "EV_BULLET_HIT_CLIENT_LARGE" => out.push(at_point(
            surface("bullet_large", state_u32(es_word!(ET_EVENTS, "surfType"))),
            f.origin,
        )),
        "EV_GRENADE_BOUNCE" => {
            let surf = state_u32(es_word!(ET_EVENTS, "surfType")) as usize;
            if let Some(Some(a)) = weapon.and_then(|w| w.bounce.get(surf)) {
                out.push(at_point(a.clone(), f.origin));
            }
        }
        "EV_GRENADE_EXPLODE"
        | "EV_ROCKET_EXPLODE"
        | "EV_ROCKET_EXPLODE_NOMARKS"
        | "EV_CUSTOM_EXPLODE"
        | "EV_CUSTOM_EXPLODE_NOMARKS" => {
            let surf = state_u32(es_word!(ET_EVENTS, "surfType"));
            if let Some(a) = weapon.and_then(|w| impact_sound(w, surf, 0)) {
                out.push(at_point(a, f.origin));
            }
            if let Some(a) = weapon.and_then(|w| w.sound("projExplosionSound")) {
                out.push(at_point(a.to_string(), f.origin));
            }
        }
        "EV_FLASHBANG_EXPLODE" => {
            if let Some(a) = weapon.and_then(|w| w.sound("projExplosionSound")) {
                out.push(at_point(a.to_string(), f.origin));
            }
        }
        _ => {}
    }
    out
}

/// `CG_ImpactEffectForWeapon`'s sound; impact flag 4 is the exit.
fn impact_sound(w: &WeaponAv, surf: u32, flags: u32) -> Option<String> {
    let exit = flags & 4 != 0;
    let pre = match (w.impact_type, exit) {
        (1, false) => "bullet_small",
        (1, true) => "bullet_small_exit",
        (2, false) => "bullet_large",
        (2, true) => "bullet_large_exit",
        (3, false) => "bullet_ap",
        (3, true) => "bullet_ap_exit",
        (4, false) => "bulletspray_small",
        (4, true) => "bulletspray_small_exit",
        (5, _) => return w.bounce.get(surf as usize).cloned().flatten(),
        (6, _) => "grenade_explode",
        (7, _) => "rocket_explode",
        (8, _) => return w.sound("projDudSound").map(str::to_string),
        _ => return None,
    };
    Some(surface(pre, surf))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::AudioSystem;
    use crate::play::rig::{Cod4Opts, Rig, WAR, War};
    use std::time::Duration;

    #[test]
    fn a_mods_weapon_file_gives_the_sounds_and_the_impact() {
        use vcod_cod4::assets::{Id, fx::Fx};
        let file = |sound: &str, impact: &str| {
            let text = format!(
                "WEAPONFILE\\fireSound\\{sound}\\impactType\\{impact}\\explosionRadius\\7\
                 \\viewFlashEffect\\muzzleflashes/mine"
            );
            vcod_cod4::weapon_file::parse("ak47_mp", text.as_bytes(), &[]).unwrap()
        };
        let mut zone = Assets::default();
        zone.fx.push(Fx {
            name: "muzzleflashes/ak47".into(),
            flags: 0,
            msec_looping_life: 0,
            looping: 0,
            one_shot: 0,
            emission: 0,
            elems: Vec::new(),
        });
        let mut w = file("weap_ak47_fire", "bullet_small").weapon;
        w.effects.insert("worldFlashEffect", Id::new(0));
        zone.weapons.push(w);
        let of = |files: &[(String, TextWeapon)]| {
            let w = weapons_from(&[&zone], files).remove("ak47_mp").unwrap();
            let sound = w.sound("fireSound").unwrap().to_string();
            let effects: Vec<_> = w.effects.into_iter().collect();
            (sound, w.impact_type, effects)
        };
        let zones = vec![("worldFlashEffect", "muzzleflashes/ak47".to_string())];
        assert_eq!(of(&[]), ("weap_ak47_fire".into(), 1, zones));
        let files = [("ak47_mp".into(), file("my_fire", "shotgun"))];
        let own = vec![("viewFlashEffect", "muzzleflashes/mine".to_string())];
        assert_eq!(of(&files), ("my_fire".into(), 4, own));
    }

    /// 64 clear of both ends, 140 from the line.
    #[test]
    fn a_round_whizzes_past_only_mid_flight() {
        let (m, e) = (Vec3::ZERO, Vec3::new(1000.0, 0.0, 0.0));
        let cue = whizby_cue(m, e, Vec3::new(500.0, 100.0, 0.0)).unwrap();
        let Source::Entity { pos: at, .. } = cue.source else {
            panic!("{cue:?}");
        };
        assert!(at.abs_diff_eq(Vec3::new(484.0, 0.0, 0.0), 1e-3), "{at}");
        assert!(whizby_cue(m, e, Vec3::new(500.0, 141.0, 0.0)).is_none());
        assert!(whizby_cue(m, e, Vec3::new(63.0, 10.0, 0.0)).is_none());
        assert!(whizby_cue(m, e, Vec3::new(936.0, 10.0, 0.0)).is_some());
        assert!(whizby_cue(m, e, Vec3::new(937.0, 10.0, 0.0)).is_none());
        assert!(whizby_cue(m, e, Vec3::new(1030.0, 10.0, 0.0)).is_none());
    }

    /// cod4-sound.md 2; no map is the default.
    #[test]
    fn a_speaker_map_scales_a_2d_stereo_row() {
        use vcod_cod4::assets::sound::{SpeakerLevels, SpeakerMap};
        let lv = |speaker, l: f32, r: f32| SpeakerLevels {
            speaker,
            levels: [l, r],
        };
        let map = |l: f32| SpeakerMap {
            name: String::new(),
            is_default: false,
            maps: [
                [vec![lv(0, 0.5, 0.0), lv(1, 0.5, 0.0)], vec![]],
                [vec![lv(0, l, 0.0), lv(1, 0.0, l)], vec![]],
            ],
        };
        assert_eq!(stereo_speaker_gain(None), 1.0);
        assert_eq!(stereo_speaker_gain(Some(&map(1.0))), 1.0);
        assert_eq!(stereo_speaker_gain(Some(&map(0.5))), 0.5);
    }

    /// The map's streamed ambient too.
    #[test]
    fn loaded_and_streamed_sounds_decode() {
        use crate::audio::bank::SoundBank;
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let (_, files) = crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
        let mut fs = crate::cod4_fly::open_fs(install.home(), None, None).unwrap();
        let n = files.len();
        let names: Vec<String> = files.iter().map(|(p, _)| p.clone()).collect();
        for (p, w) in files {
            fs.overlay(&p, w);
        }
        let mut bank = SoundBank::default();
        for p in &names {
            let f = p.strip_prefix("sound/").unwrap();
            assert!(bank.get(&fs, f).is_some(), "{p}");
        }
        assert_eq!(bank.failures, 0);
        assert!(n > 700, "{n}");
        let amb = SoundBank::read_stream(&fs, "ambient/amb_middle_east1v7_lr.mp3").unwrap();
        let opened = bank.open_stream(&fs, "ambient/amb_middle_east1v7_lr.mp3");
        assert!(opened.is_some_and(|d| d.stereo()));
        let d = kira::sound::static_sound::StaticSoundData::from_cursor(std::io::Cursor::new(amb));
        assert!(
            d.is_ok_and(|d| d.frames.len() > 44100),
            "the ambient decodes"
        );
    }

    /// Set up as the app sets one up for a CoD4 run, with a CoD4 shell's master volume cvar: an
    /// unregistered cvar reads 0.
    #[test]
    fn kill_capture_sounds_reach_the_mixer_audible() {
        use crate::audio::{AudioOpts, AudioSystem, bank, volume_cvar};
        use crate::play::cod4::CS_AMBIENT;
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let path =
            vcod_common::manifest_path!("/../cod4/tests/fixtures/net/play-1.7-kill-target.txt");
        let mut s =
            crate::play::cod4::Cod4Session::open_capture(&std::fs::read_to_string(path).unwrap())
                .unwrap();
        let map = s.map_name().unwrap();
        let ((mut sounds, _), files) = crate::cod4_fly::load_av(install.home(), &map).unwrap();
        let mut fs = crate::cod4_fly::open_fs(install.home(), None, None).unwrap();
        for (p, w) in files {
            fs.overlay(&p, w);
        }
        let shell = crate::console::shell::Shell::cod4();
        let mut a = AudioSystem::with_aliases(
            AudioOpts {
                enabled: false,
                volume: shell.cvar_f32("mss_volume"),
                rate: bank::mixer_rate(shell.cvar_i32("mss_khz")),
            },
            Default::default(),
        );
        a.on_gamestate(&map);
        // Each alias the mixer held: its loudest gain and its frames' peak.
        let mut heard: HashMap<String, (f32, f32)> = HashMap::new();
        let mut ms = 0.0;
        while !s.finished() {
            ms += 1000.0 / 60.0;
            s.step(ms).unwrap();
            a.set_master_volume(shell.cvar_f32(volume_cvar(&shell)));
            let fired = s.take_fired();
            if let Some(scene) = s.scene() {
                let (f, r, u) =
                    crate::camera::basis(scene.angles.y.to_radians(), -scene.angles.x.to_radians());
                a.set_listener(scene.eye, f, r, u, u32::MAX);
            }
            let Some(gs) = s.gamestate() else { continue };
            if let Some(t) = sounds.take_table() {
                a.set_cod4_aliases(t);
            }
            let key = gs.text(CS_AMBIENT);
            let (ambient, _) = crate::play::cod2_sound::ambient(&key, 0);
            a.crossfade_ambient(&fs, &key, ambient.as_deref(), 0);
            let weapons = crate::play::cod4::weapon_list(gs);
            let cs = |k: u16| gs.text(k);
            for f in &fired {
                for c in sounds.cues(f, &weapons, &cs) {
                    a.play(&fs, c);
                }
            }
            for (row, gain) in a.mix() {
                let e = heard
                    .entry(row.name.clone())
                    .or_insert_with(|| (0.0, a.decoded_peak(&fs, &row).unwrap_or(0.0)));
                e.0 = e.0.max(gain);
            }
            a.step(&HashMap::new(), &HashMap::new());
        }
        let audible = |k: &str| heard.get(k).is_some_and(|&(g, p)| g > 0.01 && p > 0.01);
        assert!(audible("ambient_crash"), "{heard:?}");
        assert!(audible("weap_m16_fire_npc"), "{heard:?}");
        assert!(audible("weap_m16_fire_plr"), "{heard:?}");
    }

    /// cod4-sound.md 4.
    #[test]
    fn events_place_their_voices_as_the_cgame_does() {
        let f = Fired {
            id: 73,
            name: "EV_FOOTSTEP_RUN",
            entity: None,
            server_time: 0,
            parm: 22,
            origin: Vec3::X,
            state: None,
            weapon: 0,
            perks: 0,
            aim: None,
            ps_eflags: 0,
        };
        let flash = |e: Option<u32>| Some(Vec3::splat(e.map_or(1.0, |n| n as f32)));
        let at = Placement {
            own: Some(3),
            flash: &flash,
        };
        let cue = |num, pos| Cue::on("a", num, pos);
        let one = |f: &Fired, c: Cue| place(f, vec![c], &at).pop().unwrap();
        assert_eq!(
            one(&f, cue(0, Vec3::X)),
            SoundOp::Play(cue(3, Vec3::X)),
            "our own step"
        );
        let shot = Fired {
            name: "EV_FIRE_WEAPON",
            entity: Some(7),
            ..f.clone()
        };
        let tagged = |num, pos| Cue::new("a", Source::Tag { num, pos });
        assert_eq!(
            one(&shot, cue(7, Vec3::X)),
            SoundOp::Play(tagged(7, Vec3::splat(7.0)))
        );
        let own_shot = Fired {
            entity: None,
            ..shot.clone()
        };
        assert_eq!(
            one(&own_shot, cue(0, Vec3::X)),
            SoundOp::Play(tagged(3, Vec3::ONE)),
            "our view's flash"
        );
        let own_throw = Fired {
            name: "EV_USE_OFFHAND",
            ..own_shot.clone()
        };
        assert_eq!(
            one(&own_throw, cue(0, Vec3::X)),
            SoundOp::Play(tagged(3, Vec3::ONE)),
            "our grenade's swing"
        );
        let master = Fired {
            name: "EV_SOUND_ALIAS_AS_MASTER",
            entity: Some(9),
            ..f.clone()
        };
        assert_eq!(
            one(&master, cue(9, Vec3::X)),
            SoundOp::PlayAsMaster(cue(9, Vec3::X))
        );
        let stop = Fired {
            name: "EV_STOPSOUNDS",
            entity: Some(9),
            ..f.clone()
        };
        assert_eq!(place(&stop, vec![], &at), [SoundOp::StopEntity(9)]);
    }

    /// `CG_AddEntityLoopSound`.
    #[test]
    fn a_brush_models_loop_plays_at_its_middle() {
        use vcod_cod4::net::{delta::EntityState, flags::SOLID_BMODEL};
        let mut e = EntityState::default();
        e.0[1] = 6;
        let set = |e: &mut EntityState, name: &str, v: u32| {
            let t = EntityState::table(e.etype());
            let w = t.iter().find(|f| f.name == name).unwrap().word();
            e.0[w] = v;
        };
        set(&mut e, "index", 2);
        let bounds =
            |i: usize| (i == 2).then_some((Vec3::new(-8.0, 0.0, 0.0), Vec3::new(8.0, 64.0, 32.0)));
        assert_eq!(loop_origin(&e, Vec3::Z, &bounds), Vec3::Z);
        set(&mut e, "solid", SOLID_BMODEL);
        assert_eq!(
            loop_origin(&e, Vec3::Z, &bounds),
            Vec3::new(0.0, 32.0, 17.0)
        );
    }

    #[test]
    fn a_footstep_names_its_surface() {
        let f = Fired {
            id: 73,
            name: "EV_FOOTSTEP_RUN",
            entity: Some(2),
            server_time: 0,
            parm: 22,
            origin: Vec3::ZERO,
            state: None,
            weapon: 0,
            perks: 0,
            aim: None,
            ps_eflags: 0,
        };
        let cues = event_cues(&f, &[], &HashMap::new(), &|_| String::new());
        let names: Vec<&str> = cues.iter().map(|c| c.alias.as_str()).collect();
        assert_eq!(names, ["step_run_asphalt", "gear_rattle_run"]);
        let own = Fired { entity: None, ..f };
        assert_eq!(
            event_cues(&own, &[], &HashMap::new(), &|_| String::new())[0].alias,
            "step_run_plr_asphalt"
        );
        // Dead Silence on the stepping client: the `q` set, its own view too.
        let quiet = Fired {
            perks: PERK_QUIETER,
            ..f.clone()
        };
        let names: Vec<String> = event_cues(&quiet, &[], &HashMap::new(), &|_| String::new())
            .into_iter()
            .map(|c| c.alias)
            .collect();
        assert_eq!(names, ["qstep_run_asphalt", "qgear_rattle_run"]);
        let land = Fired {
            id: 77 + 22,
            name: "EV_LANDING_ASPHALT",
            entity: None,
            ..quiet
        };
        assert_eq!(
            event_cues(&land, &[], &HashMap::new(), &|_| String::new())[0].alias,
            "qland_plr_asphalt"
        );
    }

    /// The struck body is `otherEntityNum`; a miss plays `melee_knife_hit_other` at the point.
    #[test]
    fn a_knife_contact_plays_its_hit_sound_on_the_body() {
        use vcod_cod4::net::delta::EntityState;
        let etype = crate::play::cod4::ET_EVENTS + 35;
        let mut e = EntityState::default();
        e.0[0] = 120;
        e.0[1] = etype;
        let other = EntityState::table(etype)
            .iter()
            .find(|f| f.name == "otherEntityNum")
            .unwrap()
            .word();
        e.0[other] = 3;
        let f = Fired {
            id: 35,
            name: "EV_MELEE_HIT",
            entity: Some(120),
            server_time: 0,
            parm: 1,
            origin: Vec3::new(1.0, 2.0, 3.0),
            state: Some(e),
            weapon: 0,
            perks: 0,
            aim: None,
            ps_eflags: 0,
        };
        let cues = event_cues(&f, &[], &HashMap::new(), &|_| String::new());
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].alias, "melee_knife_hit_body");
        assert!(matches!(cues[0].source, Source::Entity { num: 3, .. }));
        let miss = Fired {
            id: 36,
            name: "EV_MELEE_MISS",
            ..f.clone()
        };
        let cues = event_cues(&miss, &[], &HashMap::new(), &|_| String::new());
        assert_eq!(cues[0].alias, "melee_knife_hit_other");
        assert!(matches!(
            cues[0].source,
            Source::Entity {
                num: ENTITYNUM_WORLD,
                ..
            }
        ));
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let ((sounds, _), _) = crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
        for a in [
            "melee_knife_hit_body",
            "melee_knife_hit_other",
            "melee_hit",
            "melee_hit_other",
        ] {
            assert!(sounds.has(a), "{a}");
        }
    }

    /// cod4-sound.md 4.3.
    #[test]
    fn night_vision_events_pick_the_item_or_the_weapons_sound() {
        let w = WeaponAv {
            sounds: HashMap::from([
                ("nightVisionWearSound", "wear_npc".to_string()),
                ("nightVisionWearSoundPlayer", "wear_plr".to_string()),
            ]),
            night_vision_anims: [true, false],
            ..Default::default()
        };
        let defs = HashMap::from([("goggles_mp".to_string(), w)]);
        let weapons = ["goggles_mp".to_string()];
        let wear = Fired {
            id: 0x40,
            name: "EV_NIGHTVISION_WEAR",
            entity: None,
            server_time: 0,
            parm: 0,
            origin: Vec3::ZERO,
            state: None,
            weapon: 1,
            perks: 0,
            aim: None,
            ps_eflags: 0,
        };
        let remove = Fired {
            id: 0x41,
            name: "EV_NIGHTVISION_REMOVE",
            ..wear.clone()
        };
        let names = |f: &Fired| -> Vec<String> {
            event_cues(f, &weapons, &defs, &|_| String::new())
                .into_iter()
                .map(|c| c.alias)
                .collect()
        };
        assert_eq!(names(&wear), ["wear_plr"]);
        assert_eq!(names(&remove), ["item_nightvision_off"]);
        // Either gunner bit (`eFlags` 0x300) plays the item sound over the anim.
        for bits in [0x100, 0x200] {
            let gunner = Fired {
                ps_eflags: bits,
                ..wear.clone()
            };
            assert_eq!(names(&gunner), ["item_nightvision_on", "wear_plr"]);
        }
        let other = |f: &Fired| Fired {
            entity: Some(5),
            ps_eflags: 0x300,
            ..f.clone()
        };
        assert_eq!(names(&other(&wear)), ["wear_npc"]);
        assert!(names(&other(&remove)).is_empty());
    }

    /// The stock M16 adds nothing to the goggles.
    #[test]
    fn the_viewers_own_presses_play_their_sounds() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let (on, off) = ("item_nightvision_on", "item_nightvision_off");
        let (pin, swing) = ("weap_fraggrenade_pin", "weap_fraggrenade_fire");
        for (tag, kind, want) in [
            ("nvg-wearer", "NIGHTVISION", vec![on, off, on, off, on]),
            ("throwback-shooter", "OFFHAND", vec![pin, swing]),
        ] {
            let path = format!(
                "{}/play-1.7-{tag}.txt",
                vcod_common::manifest_path!("/../cod4/tests/fixtures/net")
            );
            let mut s = crate::play::cod4::Cod4Session::open_capture(
                &std::fs::read_to_string(path).unwrap(),
            )
            .unwrap();
            let map = s.map_name().unwrap();
            let ((mut sounds, _), _) = crate::cod4_fly::load_av(install.home(), &map).unwrap();
            let mut heard = Vec::new();
            let mut ms = 0.0;
            while !s.finished() {
                ms += 1000.0 / 60.0;
                s.step(ms).unwrap();
                let fired = s.take_fired();
                let Some(gs) = s.gamestate() else { continue };
                let weapons = crate::play::cod4::weapon_list(gs);
                let cs = |k: u16| gs.text(k);
                for f in fired.iter().filter(|f| f.name.contains(kind)) {
                    let cues = sounds.cues(f, &weapons, &cs);
                    assert!(f.entity.is_none() || cues.is_empty(), "{f:?}");
                    heard.extend(cues.into_iter().map(|c| c.alias));
                }
            }
            assert_eq!(heard, want, "{tag}");
        }
    }

    /// Configstring 1342 + the index.
    #[test]
    fn loop_sounds_and_sound_aliases_read_their_configstrings() {
        use vcod_cod4::net::delta::EntityState;
        let cs = |n: u16| match n {
            1347 => "emt_generator".to_string(),
            1344 => "scr_alarm".to_string(),
            _ => String::new(),
        };
        let mut e = EntityState::default();
        e.0[0] = 70;
        e.0[1] = crate::play::cod4::ET_SCRIPTMOVER;
        let word = |name: &str| {
            EntityState::table(crate::play::cod4::ET_SCRIPTMOVER)
                .iter()
                .find(|f| f.name == name)
                .unwrap()
                .word()
        };
        e.0[word("loopSound")] = 5;
        e.0[word("lerp.pos.trBase[0]")] = 64f32.to_bits();
        let mut quiet = e;
        quiet.0[0] = 71;
        quiet.0[word("loopSound")] = 0;
        let client = [(Vec3::new(1.0, 2.0, 3.0), "emt_wind".to_string())];
        let loops = loop_sounds(&[e, quiet], &cs, &client, &crate::play::cod4::origin_of);
        assert_eq!(loops.len(), 2);
        assert_eq!(
            loops[&70],
            (5, Some("emt_generator".into()), Vec3::new(64.0, 0.0, 0.0))
        );
        assert_eq!(loops[&1024].1.as_deref(), Some("emt_wind"));
        let f = Fired {
            id: 1,
            name: "EV_SOUND_ALIAS",
            entity: Some(70),
            server_time: 0,
            parm: 2,
            origin: Vec3::ZERO,
            state: None,
            weapon: 0,
            perks: 0,
            aim: None,
            ps_eflags: 0,
        };
        let cues = event_cues(&f, &[], &HashMap::new(), &cs);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].alias, "scr_alarm");
    }

    /// `mp_level_up` and `MP_hit_alert` ride `auto2d`, which `channels.def` leaves unrestricted. The
    /// volumes are `shock/flashbang.shock`'s.
    #[test]
    fn a_cue_plays_by_its_channels_def_row() {
        use crate::audio::AudioOpts;
        let install = vcod_cod4::testing::cod4_install();
        let (Some(install), Some(world)) = (install, crate::play::cod4::live::crash_world()) else {
            return;
        };
        let ((mut sounds, _), files) =
            crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
        let mut fs = crate::cod4_fly::open_fs(install.home(), None, None).unwrap();
        for (p, w) in files {
            fs.overlay(&p, w);
        }
        let mut a = AudioSystem::with_aliases(
            AudioOpts {
                enabled: false,
                volume: 1.0,
                rate: 44100,
            },
            Default::default(),
        );
        a.on_gamestate("mp_crash");
        a.set_cod4_aliases(sounds.take_table().unwrap());
        let shocked = [
            ("mp_level_up", 0.05),
            ("mp_hit_alert", 0.05),
            ("flashbang_explode_default", 1.0),
            ("breathing_hurt", 0.3),
            ("weap_mark19_fire_plr_layer2", 0.3),
            ("bomb_tick", 0.05),
        ];
        for (n, (alias, _)) in shocked.iter().enumerate() {
            let on = if n < 2 { 0 } else { n as u32 };
            let started = a.play(&fs, Cue::on(*alias, on, Vec3::ZERO));
            assert!(started.is_some(), "{alias}");
        }
        let gains = |a: &mut AudioSystem| -> HashMap<String, f32> {
            let mix = a.mix().into_iter();
            mix.map(|(r, g)| (r.name.to_ascii_lowercase(), g)).collect()
        };
        let before = gains(&mut a);
        for (alias, _) in shocked {
            assert!(before.contains_key(alias), "{alias} in {before:?}");
        }
        let flash = world.shock("flashbang").unwrap();
        let sound = crate::play::cod4_shock::Sound {
            mix: crate::play::shock::ShockMix::Hold {
                volumes: crate::play::cod4_shock::channel_volumes(flash),
                room: "generic".into(),
                wet: 0.0,
                fade_ms: 0,
            },
            loop_blend: None,
            cue: None,
        };
        a.set_cod4_shellshock(&fs, &sound);
        a.advance_fades(16.0);
        let after = gains(&mut a);
        for (alias, want) in shocked {
            let got = after[alias] / before[alias];
            assert!((got - want).abs() < 1e-3, "{alias}: {got}, not {want}");
        }
    }

    /// A loaded, one-shot alias on `row` of a `channels.def`.
    fn alias_on(name: &str, row: u32) -> Alias {
        Alias {
            name: name.into(),
            file: vcod_cod4::sound::AliasFile::Loaded("a.wav".into()),
            sequence: 0,
            vol: (1.0, 1.0),
            pitch: (1.0, 1.0),
            dist: (100.0, 1000.0),
            flags: row << 8 | 0x40,
            slave_percentage: 1.0,
            probability: 1.0,
            start_delay_ms: 0,
            curve: None,
            secondary: None,
            lfe: 0.0,
            center: 0.0,
            speaker_map: None,
        }
    }

    /// A silent system in a game with `aliases` alone, whose voices last until its next `step`.
    fn on_rows(channels: &str, aliases: Vec<Alias>) -> (vcod_common::pk3::Pk3Fs, AudioSystem) {
        let set = SoundSet {
            channels: vcod_cod4::sound::parse_channels(channels),
            aliases: aliases
                .into_iter()
                .map(|a| (a.name.clone(), vec![a]))
                .collect(),
            ..Default::default()
        };
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        fs.overlay("sound/a.wav", crate::audio::bank::tests::wav(64));
        let opts = crate::audio::AudioOpts {
            enabled: false,
            volume: 1.0,
            rate: 0,
        };
        let mut a = AudioSystem::with_aliases(opts, table(&set));
        a.on_gamestate("mp_crash");
        (fs, a)
    }

    /// `SND_PlaySoundAlias_Internal`, 0x5c38a0 (cod4-sound.md 3.1); the rows are the stock file's.
    #[test]
    fn a_sound_ends_its_own_row_on_its_entity_alone() {
        let mut aliases: Vec<Alias> = [
            ("bolt", 4),
            ("land_plr_default", 2),
            ("bolt_npc", 3),
            ("land_default", 1),
            ("raise_npc", 3),
            ("raise_layer", 3),
            ("putaway_npc", 3),
            ("grenade_explode_default", 5),
            ("orders", 6),
            ("rattle", 0),
        ]
        .map(|(name, row)| alias_on(name, row))
        .into();
        aliases[4].secondary = Some("raise_layer".into());
        aliases[6].file = vcod_cod4::sound::AliasFile::Loaded("null.wav".into());
        let channels = "auto,1,3d,unrestricted\nbody,3,3d\nbody2d,3,2d\nreload,3,3d\n\
                        reload2d,3,2d\neffects1,5,3d\nmission,9,3d\n";
        let (fs, mut a) = on_rows(channels, aliases);
        let gun = WeaponAv {
            sounds: HashMap::from([
                ("reloadSoundPlayer", "bolt".to_string()),
                ("reloadSound", "bolt_npc".to_string()),
                ("raiseSound", "raise_npc".to_string()),
                ("putawaySound", "putaway_npc".to_string()),
            ]),
            impact_type: 6,
            ..Default::default()
        };
        let defs = HashMap::from([("ak47_mp".to_string(), gun)]);
        let weapons = ["ak47_mp".to_string()];
        let mut fire = |id, name, entity| -> Vec<String> {
            let f = Fired {
                id,
                name,
                entity,
                server_time: 0,
                parm: 0,
                origin: Vec3::ZERO,
                state: None,
                weapon: 1,
                perks: 0,
                aim: None,
                ps_eflags: 0,
            };
            for cue in event_cues(&f, &weapons, &defs, &|_| String::new()) {
                a.play(&fs, cue);
            }
            let mut live: Vec<String> = a.mix().into_iter().map(|(r, _)| r.name).collect();
            live.sort();
            live
        };
        fire(0, "EV_RELOAD", None);
        let both = ["bolt", "land_plr_default"];
        let land = "EV_LANDING_DEFAULT";
        assert_eq!(fire(77, land, None), both, "a landing in our own reload");
        assert_eq!(fire(77, land, None), both, "the next landing ends the last");
        let him = Some(4);
        fire(0, "EV_RELOAD", him);
        let four = ["bolt", "bolt_npc", "land_default", "land_plr_default"];
        assert_eq!(fire(77, land, him), four, "another man's");
        let raised = ["bolt", "land_default", "land_plr_default", "raise_layer"];
        let raise = "EV_RAISE_WEAPON";
        assert_eq!(fire(0, raise, him), raised, "the layer ends its primary");
        let quiet = ["bolt", "land_default", "land_plr_default"];
        let drop = "EV_PUTAWAY_WEAPON";
        assert_eq!(fire(0, drop, him), quiet, "a silent row ends its row");
        fire(0, "EV_GRENADE_EXPLODE", Some(60));
        let blasts = fire(0, "EV_GRENADE_EXPLODE", Some(61));
        let blasts = blasts.iter().filter(|n| n.starts_with("grenade"));
        assert_eq!(blasts.count(), 1, "the world holds one blast");

        a.stop_all();
        for num in 0..crate::audio::voices::SPATIAL_POOL as u32 {
            assert!(a.play(&fs, Cue::on("orders", num, Vec3::ZERO)).is_some());
        }
        let rattle = Cue::on("rattle", 1, Vec3::ZERO);
        assert_eq!(a.play(&fs, rattle), None, "no voice of a higher priority");
    }

    /// 0x5c1a10 and 0x5c2b90 (cod4-sound.md 3.1); `auto` and `auto2d` are the stock file's rows.
    #[test]
    fn a_full_row_refuses_and_a_full_pool_gives_up_the_farthest() {
        use crate::audio::{MixCommand, voices};
        let channels = "auto,1,3d,unrestricted\nauto2d,1,2d,unrestricted\n\
                        impact,1,3d,unrestricted,,3\nphysics,0,3d,unrestricted\n\
                        ambient,7,2d\nvoice,6,3d\n";
        let mut aliases: Vec<Alias> = [
            ("shot", 0),
            ("chip", 2),
            ("fire", 2),
            ("can", 3),
            ("track", 4),
            ("call", 5),
        ]
        .map(|(name, row)| alias_on(name, row))
        .into();
        aliases[2].flags |= 1;
        for a in &mut aliases[4..] {
            a.flags ^= 0xc0;
        }
        for v in 1..10u8 {
            let mut a = alias_on(&format!("click{v}"), 1);
            a.vol = (f32::from(v) / 10.0, f32::from(v) / 10.0);
            aliases.push(a);
        }
        let (fs, mut a) = on_rows(channels, aliases);
        let at = |x: f32| Vec3::X * x;
        let live = |a: &AudioSystem, id| a.voice_source(id).is_some();
        let look_from = |a: &mut AudioSystem, x: f32| {
            a.set_listener(at(x), Vec3::X, -Vec3::Y, Vec3::Z, u32::MAX);
        };

        let chips: Vec<_> = (0..4)
            .map(|n| a.play(&fs, Cue::on("chip", n, at(500.0 - n as f32))))
            .collect();
        assert!(chips[..3].iter().all(|c| live(&a, c.unwrap())));
        assert_eq!(chips[3], None, "the row is full, and none of it gives way");
        a.stop_voice(chips[0].unwrap());
        let fire = a.play(&fs, Cue::on("fire", 9, at(900.0))).unwrap();
        assert_eq!(a.play(&fs, Cue::on("chip", 4, at(1.0))), None, "a loop");
        look_from(&mut a, -200.0);
        let chip = a.play(&fs, Cue::on("chip", 4, at(1.0)));
        assert!(chip.is_some() && live(&a, fire), "a loop out of its range");

        look_from(&mut a, 0.0);
        a.stop_all();
        let clicks = [2, 3, 4, 5, 6, 7, 8, 9].map(|v: u32| {
            let cue = Cue::on(format!("click{v}"), v, Vec3::ZERO);
            a.play(&fs, cue).unwrap()
        });
        let quiet = Cue::on("click1", 20, Vec3::ZERO);
        assert_eq!(a.play(&fs, quiet), None, "quieter than all eight");
        let loud = Cue::on("click5", 20, Vec3::ZERO);
        assert!(a.play(&fs, loud).is_some() && !live(&a, clicks[0]));
        assert!(
            clicks[1..].iter().all(|&c| live(&a, c)),
            "the quietest went"
        );

        a.stop_all();
        let shots: Vec<_> = (0..voices::SPATIAL_POOL as u32)
            .map(|n| {
                a.play(&fs, Cue::on("shot", n, at(100.0 + n as f32)))
                    .unwrap()
            })
            .collect();
        assert_eq!(a.play(&fs, Cue::on("shot", 99, at(200.0))), None, "farther");
        let near = a.play(&fs, Cue::on("shot", 99, at(50.0)));
        assert!(near.is_some() && !live(&a, shots[31]), "the farthest went");
        let again = a.play(&fs, Cue::on("shot", 0, at(300.0)));
        assert!(again.is_some() && !live(&a, shots[0]), "its entity's own");
        a.stop_voice(again.unwrap());
        let can = a.play(&fs, Cue::on("can", 99, at(1.0))).unwrap();
        assert!(a.play(&fs, Cue::on("shot", 98, at(300.0))).is_some());
        assert!(!live(&a, can), "the lowest priority, however near");

        a.stop_all();
        a.mix_command(&fs, MixCommand::Music("track".into()), |_| None);
        a.ambient_configstring(&fs, "n\\track\\t\\0", 0);
        assert_eq!(a.voice_sources().len(), 2, "music and ambient");
        let calls = (0..voices::STREAM_POOL as u32).map(|n| {
            a.play(&fs, Cue::on("call", n, at(100.0 + n as f32)))
                .unwrap()
        });
        let calls: Vec<_> = calls.collect();
        assert!(
            calls.iter().all(|&c| live(&a, c)),
            "music has its own stream"
        );
    }

    /// Under the probe gsc `loop_stop` (cod4-sound.md 4, cod2-sound.md 7.13). Needs an adapter.
    #[test]
    fn cod4_live_entity_loops_stop_when_their_entity_goes() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use vcod_server::{cod4::Cod4Game, engine::GameModule};
        let over = Arc::new(AtomicBool::new(false));
        let restart = over.clone();
        let mut asked = false;
        let war = War {
            gsc: Some("loop_stop"),
            rig: LISTENER,
            ..WAR
        };
        let heard = war.play(
            move |rig| hear_loops(rig, &over),
            move |sv, now, next| {
                if !asked && restart.load(Ordering::Relaxed) {
                    asked = true;
                    sv.push_console("fast_restart");
                    Cod4Game::drain_console(sv);
                    *next = now;
                }
                true
            },
        );
        let Some((frames, models)) = heard else {
            return;
        };
        // The frame each group was last heard on.
        let last = |prefix: &str| {
            frames
                .iter()
                .rposition(|f| f.iter().any(|n| n.starts_with(prefix)))
        };
        let freed = last("mp_cobra_helicopter").expect("the freed loop never played");
        let stopped = last("veh_mig29_").expect("the stopped loop never played");
        let end = frames.len() - 1;
        assert!(freed < stopped && stopped < end);
        // The hidden model drew until it was hidden, and its loop rose with it.
        let hidden = models.iter().position(|m| m.hidden).expect("never hidden");
        assert!(freed < hidden && hidden < stopped);
        // The frame draws a snapshot behind the newest.
        let drew = models
            .iter()
            .rposition(|m| m.drew)
            .expect("the model never drew");
        assert!(
            drew < hidden + 10,
            "the hidden model drew {} frames on",
            drew - hidden
        );
        let from = models[hidden - 1].height;
        let rising = |m: &LoopingModel| (100.0..400.0).contains(&(m.height - from));
        assert!(
            models.iter().any(rising),
            "the hidden loop jumped 512 units"
        );
        // The kept loop, the hidden one and their secondaries, and the map's ambient
        // with its own.
        let mut at_end: Vec<&str> = frames[end].iter().map(String::as_str).collect();
        at_end.sort_unstable();
        assert_eq!(
            at_end,
            [
                "ambient_crash",
                "ambient_crash_sur",
                "cobra_helicopter_dying_layer",
                "cobra_helicopter_dying_loop",
                "mp_hind_helicopter"
            ]
        );
        // The chain went with its primary, in the same frame.
        assert!(frames[stopped].iter().any(|n| n == "veh_mig29_dist_loop"));
    }

    /// A scope's breath held 1.5 s, then to the end of the server's 2.5 s (cod4-sound.md 4). Needs
    /// an adapter.
    #[test]
    fn cod4_live_a_held_breath_sounds_and_dulls_the_rest() {
        let war = War {
            sets: &[
                ("sv_cheats", "1"),
                ("player_breath_hold_time", "2.5"),
                ("player_breath_snd_lerp", "10"),
            ],
            rig: Cod4Opts {
                class: "sniper_mp,0",
                ..LISTENER
            },
            ..WAR
        };
        let Some(HeardBreath { sounds, volumes }) = war.play(hear_breath, |_, _, _| true) else {
            return;
        };
        let names: Vec<&str> = sounds.iter().map(|h| h.1.as_str()).collect();
        let (first, second) = names.split_at(3);
        assert_eq!(
            first,
            ["breathin", "heartbeat", "breathout"],
            "let go early"
        );
        assert_eq!(second, ["breathin", "heartbeat", "breathgasp"], "held out");
        let ms: Vec<i32> = sounds.iter().map(|h| h.0).collect();
        assert!(
            (7500..7600).contains(&ms[5]),
            "the server's hold time: {ms:?}"
        );
        let at = |ms: i32| volumes.iter().find(|v| v.0 >= ms).unwrap().1;
        assert!((0.3..0.9).contains(&at(550)), "not at once: {}", at(550));
        assert!(at(1500) < 0.02, "dulled: {}", at(1500));
        assert_eq!(
            [at(2400), at(8500)],
            [1.0; 2],
            "after a breath, the key down or not"
        );
    }

    /// Under the probe gsc `sound_turn` the voice starts 100 units off its entity (iw3mp.exe
    /// 0x5c28d0; cod4-sound.md 4). Needs an adapter.
    #[test]
    fn cod4_live_voice_turns_with_its_entity() {
        let war = War {
            gsc: Some("sound_turn"),
            rig: LISTENER,
            ..WAR
        };
        let Some(frames) = war.play(hear_turn, |_, _, _| true) else {
            return;
        };
        assert!(frames.len() > 20, "{} frames", frames.len());
        let (yaw0, off0) = frames[0];
        let heading = |v: Vec3| v.y.atan2(v.x).to_degrees();
        let diff = |a: f32, b: f32| (a - b + 540.0).rem_euclid(360.0) - 180.0;
        let mut turned = 0.0f32;
        for &(yaw, off) in &frames {
            assert!((off.length() - 100.0).abs() < 0.5, "{off}");
            // The offset turns as the entity does, from where it started.
            let want = diff(heading(off0) + (yaw - yaw0), heading(off));
            assert!(want.abs() < 1.0, "yaw {yaw} offset {off}");
            turned = turned.max(diff(yaw, yaw0).abs());
        }
        assert!(turned > 90.0, "the entity turned only {turned}");
    }

    const LISTENER: Cod4Opts = Cod4Opts {
        samples: 1,
        size: (320, 192),
        ..WAR.rig
    };

    /// From the loop's first frame, the entity's live yaw and a voice's offset from it each frame.
    fn hear_turn(rig: &mut Rig) -> Vec<(f32, Vec3)> {
        // A second mixer the client's reap leaves alone, holding the probe
        // voice.
        let install = vcod_cod4::testing::cod4_install().unwrap();
        let ((mut sounds, _), _) = crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
        let opts = crate::audio::AudioOpts {
            enabled: false,
            volume: 1.0,
            rate: crate::audio::bank::mixer_rate(44),
        };
        let mut probe = crate::audio::AudioSystem::with_aliases(opts, Default::default());
        probe.on_gamestate("mp_crash");
        probe.set_cod4_aliases(sounds.take_table().unwrap());
        probe.mock_mixer();
        let mut voice = None;
        let mut frames = Vec::new();
        let (mut started, mut walked) = (HashMap::new(), 0);
        // Past the turn's end (6 s after the spawn) and a second.
        rig.play(Duration::from_secs(8), |rig| {
            rig.key(crate::play::input::Action::Back, true);
            rig.frame().unwrap();
            // Our own sounds walk with us.
            let voices = rig.audio.voice_sources();
            let us = rig.cod4_mut().view_ps().copied();
            for (id, source) in voices {
                if let (Source::Entity { num, pos }, Some(us)) = (source, us)
                    && num == us.client_num
                {
                    let start: &mut Vec3 = started.entry(id).or_insert(pos);
                    assert!(pos.distance(us.origin) < 0.1, "{pos}, we at {}", us.origin);
                    walked += u32::from(pos.distance(*start) > 16.0);
                }
            }
            let c = rig.cod4_mut();
            let positions = c.entity_positions();
            let angles = c.entity_angles();
            let ent = c.session.client().snapshots.last().and_then(|sn| {
                let gs = c.session.gamestate()?;
                let cs = |n: u16| gs.text(n);
                let loops = loop_sounds(&sn.entities, &cs, &[], &crate::play::cod4::origin_of);
                loops
                    .into_iter()
                    .find(|(_, (_, a, _))| a.as_deref() == Some("mp_cobra_helicopter"))
                    .map(|(n, _)| n)
            });
            if let Some(n) = ent
                && let (Some(&o), Some(&a)) = (positions.get(&n), angles.get(&n))
            {
                probe.set_listener(o, Vec3::X, -Vec3::Y, Vec3::Z, u32::MAX);
                let id = *voice.get_or_insert_with(|| {
                    let cue = Cue::new(
                        "mp_cobra_helicopter",
                        Source::Tag {
                            num: n,
                            pos: o + Vec3::Y * 100.0,
                        },
                    );
                    probe
                        .play(&rig.fs, cue)
                        .expect("the probe voice never started")
                });
                probe.step(&positions, &angles);
                let at = probe.voice_source(id).unwrap().pos();
                frames.push((a.y, at - o));
            }
            true
        });
        assert!(walked > 0, "no sound of ours outlived a step");
        frames
    }

    /// By the ms since the sight was up.
    #[derive(Default)]
    struct HeardBreath {
        /// Each of the breath's sounds as it starts.
        sounds: Vec<(i32, String)>,
        /// `channels.def`'s row 18, `weapon`: 0 at `hold_breath.shock`'s volume and 1 undulled.
        volumes: Vec<(i32, f32)>,
    }

    fn hear_breath(rig: &mut Rig) -> HeardBreath {
        use crate::play::input::Action;
        let world = rig.cod4_mut().session.world().unwrap();
        let record = world.shock("hold_breath").unwrap();
        let least = crate::play::cod4_shock::channel_volumes(record)[18];
        let mut heard = HeardBreath::default();
        let (mut sighted, mut last): (Option<f64>, Vec<String>) = (None, Vec::new());
        rig.play(Duration::from_secs(30), |rig| {
            rig.key(Action::Ads, true);
            let up = rig.cod4_mut().view_ps().is_some_and(|p| p.pos_frac == 1.0);
            if up && !rig.frozen() {
                sighted.get_or_insert(rig.time);
            }
            let ms = sighted.map_or(-1, |t| ((rig.time - t) * 1000.0) as i32);
            let held = (500..2000).contains(&ms) || (5000..9000).contains(&ms);
            rig.key(Action::HoldBreath, held);
            rig.frame().unwrap();
            heard
                .volumes
                .push((ms, (rig.audio.heard_levels().0[18] - least) / (1.0 - least)));
            let mix = rig.audio.mix();
            let names = mix
                .iter()
                .filter_map(|(r, _)| r.name.strip_prefix("weap_sniper_"));
            let mut now: Vec<String> = names.map(str::to_string).collect();
            let playing = now.clone();
            for name in last.drain(..) {
                if let Some(i) = now.iter().position(|n| *n == name) {
                    now.remove(i);
                }
            }
            heard.sounds.extend(now.into_iter().map(|name| (ms, name)));
            last = playing;
            ms < 10_000
        });
        heard
    }

    /// `loop_stop`'s looping model in one frame, `height` its loop's.
    struct LoopingModel {
        hidden: bool,
        drew: bool,
        height: f32,
    }

    /// Each frame's looping voices by alias, from the probe's loops on. `over` asks for the round's
    /// restart, which it then checks.
    fn hear_loops(
        rig: &mut Rig,
        over: &std::sync::atomic::AtomicBool,
    ) -> (Vec<Vec<String>>, Vec<LoopingModel>) {
        let mut frames: Vec<Vec<String>> = Vec::new();
        let mut models = Vec::new();
        // The round's leavings: a voice, and the restarts before it.
        let mut left = None;
        let mut restarted = false;
        rig.play(Duration::from_secs(20), |rig| {
            // Past the probe's last step (9 s after the spawn) and a second.
            if rig.time >= 12.0 && left.is_none() {
                let eye = rig.cam.pos;
                let floor = {
                    let clip = &rig.cod4_mut().session.world().unwrap().clip;
                    let down = eye - Vec3::Z * 200.0;
                    let t = clip.trace(eye, down, Vec3::ZERO, Vec3::ZERO, 1);
                    eye.lerp(down, t.fraction)
                };
                let hole = crate::marks::MarkRequest {
                    entity: None,
                    shader: "white".into(),
                    origin: floor,
                    dir: Vec3::Z,
                    orientation: 0.0,
                    rgba: [1.0; 4],
                    fade: crate::marks::Fade::Alpha,
                    radius: 8.0,
                    life_ms: None,
                };
                let world = rig.cod4_mut().session.world().unwrap();
                let flash = world.shock("flashbang").unwrap();
                let script = (crate::play::cod4_shock::channel_volumes(flash), 0.3);
                assert_eq!(rig.audio.heard_levels(), script, "the script's mix");
                rig.r.set_marks(&rig.fs, &[hole], &[], rig.time, true);
                assert!(rig.r.mark_count() > 0, "no mark at {floor}");
                let voice = rig.audio.play_local(&rig.fs, "mp_level_up").unwrap();
                left = Some((voice, rig.cod4_mut().session.restarts));
                over.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            rig.frame().unwrap();
            let levels = rig.audio.heard_levels();
            assert_ne!(levels.0, [0.0; 33], "the gun's breath ends priority 1");
            if let Some((voice, before)) = left {
                let playing = rig.audio.voice_source(voice).is_some();
                restarted = rig.cod4_mut().session.restarts != before;
                if !restarted {
                    assert!(playing, "ended by itself");
                    return true;
                }
                assert!(!playing, "the round's voice");
                assert_eq!(rig.r.mark_count(), 0, "the round's marks");
                assert_eq!(levels, ([1.0; 33], 0.0), "the round's mix");
                return false;
            }
            let looping: Vec<String> = rig
                .audio
                .mix()
                .into_iter()
                .filter(|(row, _)| row.looping)
                .map(|(row, _)| row.name)
                .collect();
            if !frames.is_empty() || looping.iter().any(|n| n == "mp_cobra_helicopter") {
                frames.push(looping);
                let c = rig.cod4_mut();
                let gs = c.session.gamestate().unwrap();
                let ents = &c.session.client().snapshots.last().unwrap().entities;
                let hind = |e: &&vcod_cod4::net::delta::EntityState| {
                    let n = e.0[es_word!(ET_GENERAL, "loopSound")];
                    n > 0 && gs.text(CS_SOUND_ALIASES + n as u16) == "mp_hind_helicopter"
                };
                let e = ents.iter().find(hind).expect("the hind loop left");
                let n = e.number();
                let drew = c.drawn_names.borrow().iter().any(|d| d.2 == n);
                let hidden = e.0[es_word!(ET_GENERAL, "lerp.eFlags")] & 0x20 != 0;
                let height = c.entity_positions()[&n].z;
                models.push(LoopingModel {
                    hidden,
                    drew,
                    height,
                });
            }
            true
        });
        assert!(restarted, "no restart");
        (frames, models)
    }
}
