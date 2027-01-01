//! The loops their owners keep going: `loopSound`, missiles, MG fire, blends, holds.

use super::*;

/// One looping voice per entity: a key whose change restarts it, the alias (`None` when it names
/// none) and where it plays. In the snapshot's order: the starts draw from one random stream.
pub type LoopSounds = BTreeMap<u32, (i32, Option<String>, Vec3)>;

/// One live `es.loopSound` or `projectileSound`; `idx` is the `CS_SOUNDS` index
/// or the weapon.
#[derive(Debug)]
pub(super) struct LoopVoice {
    pub(super) idx: i32,
    /// The alias's own voice and its secondaries', each in range by itself.
    pub(super) links: Vec<Link>,
}

/// One alias of a loop. Only a `looping` row's voice is restarted when it is lost.
#[derive(Debug)]
pub(super) struct Link {
    alias: String,
    pub(super) id: VoiceId,
    pub(super) looping: bool,
}

/// A sound blend entity's voice: its alias pair and the pitch it started
/// at, which a refresh keeps unless both rows have a fixed pitch.
pub(super) struct BlendVoice {
    pub(super) aliases: [String; 2],
    pub(super) id: VoiceId,
    pub(super) pitch: f64,
}

/// A body's MG fire loop (uo cgame 0x300490b0): `left` ms of the loop
/// alias, then the stop alias once.
pub(super) struct FireLoop {
    pub(super) weapon: i32,
    pub(super) left: f32,
    pub(super) voice: Option<VoiceId>,
}

/// The voices an owner keeps going, each keyed by entity.
#[derive(Default)]
pub(super) struct Loops {
    /// Live `es.loopSound` voices.
    pub(super) entity: HashMap<u32, LoopVoice>,
    /// Live missile `projectileSound` voices.
    pub(super) projectiles: HashMap<u32, LoopVoice>,
    /// United Offensive's per-body MG fire loops.
    pub(super) fire: BTreeMap<u32, FireLoop>,
    /// United Offensive's sound blend voices.
    pub(super) blends: HashMap<u32, BlendVoice>,
    pub(super) held: HashMap<u32, VoiceId>,
}

impl Loops {
    pub(super) fn clear(&mut self) {
        *self = Loops::default();
    }
}

impl AudioSystem {
    /// `CG_FireWeapon` arms a body's fire loop for `fireTime` + 51 ms
    /// ([`cues::fire_loop`]).
    pub(super) fn start_fire_loop(&mut self, ev: &GameEvent, weapons: &[Option<WeaponDef>]) {
        let Some((weapon, w)) = cues::fire_loop(ev, self.profile.uo, weapons) else {
            return;
        };
        let ent = match ev.entity_num {
            u32::MAX => self.ps_entity,
            n => n,
        };
        let left = w.fire_time_ms + 51.0;
        let entry = self.loops.fire.entry(ent).or_insert(FireLoop {
            weapon,
            left,
            voice: None,
        });
        entry.weapon = weapon;
        entry.left = left;
    }

    /// Where a fire loop's frame plays (uo cgame 0x300490b0): the body's
    /// `tag_flash`, the viewmodel's for the ridden body, else the body's
    /// position. The voice rides the entity at that offset.
    pub(super) fn fire_loop_source(
        &self,
        ent: u32,
        entity_pos: &HashMap<u32, Vec3>,
        muzzles: &HashMap<u32, TagPose>,
    ) -> Source {
        if let Some(tag) = muzzles.get(&ent) {
            return Source::Tag {
                num: ent,
                pos: tag.origin,
            };
        }
        let pos = match ent {
            e if e == self.ps_entity => self.listener.pos,
            e => entity_pos.get(&e).copied().unwrap_or(self.listener.pos),
        };
        Source::Entity { num: ent, pos }
    }

    /// The bodies with a fire loop, whose `muzzles` [`Self::step_fire_loops`] reads.
    pub fn fire_loop_bodies(&self) -> impl Iterator<Item = u32> {
        self.loops.fire.keys().copied()
    }

    /// Runs the fire loops `ms` on (`cg.frametime`): each keeps its loop
    /// alias playing on the body while time is left, then plays the stop
    /// alias once and ends. Both start at `fire_loop_source`.
    pub fn step_fire_loops(
        &mut self,
        fs: &dyn AssetSource,
        weapons: &[Option<WeaponDef>],
        ms: f32,
        entity_pos: &HashMap<u32, Vec3>,
        muzzles: &HashMap<u32, TagPose>,
    ) {
        let ents: Vec<u32> = self.loops.fire.keys().copied().collect();
        for ent in ents {
            let Some(l) = self.loops.fire.get_mut(&ent) else {
                continue;
            };
            l.left -= ms;
            let (left, weapon, voice) = (l.left, l.weapon, l.voice);
            let (looped, stop) = weapon_at(weapons, weapon).map_or((None, None), |d| {
                (d.sounds.loop_fire.clone(), d.sounds.stop_fire.clone())
            });
            let source = self.fire_loop_source(ent, entity_pos, muzzles);
            if left <= 0.0 {
                if let Some(id) = voice {
                    self.stop_voice(id);
                }
                self.loops.fire.remove(&ent);
                if let Some(alias) = stop {
                    self.play(fs, Cue::new(alias, source));
                }
                continue;
            }
            let live = voice.filter(|&id| self.table.looping(id).is_some());
            if let (Some(id), Some(alias)) = (live, looped.as_deref()) {
                self.refresh_loop(id, alias, source);
            } else if let Some(alias) = looped {
                let id = self.play(fs, Cue::new(alias, source));
                if let Some(l) = self.loops.fire.get_mut(&ent) {
                    l.voice = id;
                }
            }
        }
    }

    fn refresh_loop(&mut self, id: VoiceId, alias: &str, source: Source) {
        if let Some(r) = self.pick_row(&Cue::new(alias, source), false) {
            self.refresh(id, &r, source);
        }
    }

    /// Retail's refresh of a playing loop: volume to `vol_min`, stopped past `dist_max`. CoD1 sets
    /// a fixed pitch again (0x44d250, UO's 0x4523c0; cod11-sound-system.md 2), CoD2 none
    /// (cod2-sound.md 5.4), CoD4 `pitch_min` (cod4-sound.md 4). Whether it plays on.
    fn refresh(&mut self, id: VoiceId, r: &AliasRow, source: Source) -> bool {
        if r.channel.spatial
            && source.pos().distance_squared(self.listener.pos) > r.dist.1 * r.dist.1
        {
            self.stop_voice(id);
            return false;
        }
        self.table
            .set_volume(id, r.vol.0 * self.profile.volume_scale);
        let pitched = match self.profile.aliases {
            AliasSource::Cod1Csv => r.pitch.0 == r.pitch.1 && r.pitch.0 != 1.0,
            AliasSource::Cod2Csv => false,
            AliasSource::Zones => true,
        };
        if pitched && let Some(h) = self.handles.get_mut(&id) {
            h.set_playback_rate(f64::from(r.pitch.0));
        }
        true
    }

    /// A frame of a loop: every alias of its chain plays by itself, its voice refreshed or, lost,
    /// started again. `held` are the last frame's.
    fn play_loop(&mut self, fs: &dyn AssetSource, cue: Cue, mut held: Vec<Link>) -> Vec<Link> {
        let rows = self.pick_chain(cue, false);
        if rows.is_empty() {
            return held;
        }
        let mut links = Vec::with_capacity(rows.len());
        for (row, cue, _) in rows {
            let old = held
                .iter()
                .position(|l| l.alias.eq_ignore_ascii_case(&row.name));
            if let Some(l) = old.map(|i| held.swap_remove(i)) {
                if !l.looping {
                    links.push(l);
                    continue;
                }
                if self.table.looping(l.id).is_some() {
                    if self.refresh(l.id, &row, cue.source) {
                        links.push(l);
                    }
                    continue;
                }
            }
            let (alias, looping) = (row.name.clone(), row.looping);
            if let Some(id) = self.start_picked(fs, row, cue, false, 0.0) {
                links.push(Link { alias, id, looping });
            }
        }
        for l in held {
            self.stop_voice(l.id);
        }
        links
    }

    /// This frame's sound blend entities and shells in flight on a United
    /// Offensive connection.
    pub fn step_sound_blends(
        &mut self,
        fs: &dyn AssetSource,
        p: &vcod_common::net::protocol::Cod1Wire,
        pair: (
            &vcod_common::net::snapshot::Snapshot,
            &vcod_common::net::snapshot::Snapshot,
            f32,
        ),
        (configstrings, weapons): (&[String], &[Option<vcod_common::weapon::WeaponDef>]),
        entity_pos: &HashMap<u32, Vec3>,
    ) {
        let mut sources = Vec::new();
        if self.profile.uo {
            sources = blend::sources(p, pair, self.cs_sounds, configstrings, entity_pos);
            sources.extend(blend::shell_sources(
                p,
                pair.0,
                weapons,
                entity_pos,
                self.listener.pos,
            ));
        }
        self.set_sound_blends(fs, &sources);
    }

    /// Starts, refreshes or ends the voice of each blend entity: syscall 199
    /// (`CoDUOMP.exe` 0x452ba0, docs/research/coduo-diff.md 16), volume, pitch
    /// and `dist_max` blended between the pair's rows.
    pub fn set_sound_blends(&mut self, fs: &dyn AssetSource, sources: &[blend::BlendSource]) {
        let gone: Vec<u32> = self
            .loops
            .blends
            .keys()
            .filter(|e| !sources.iter().any(|s| s.entity == **e))
            .copied()
            .collect();
        for ent in gone {
            if let Some(v) = self.loops.blends.remove(&ent) {
                self.stop_voice(v.id);
            }
        }
        for s in sources {
            let source = Source::Entity {
                num: s.entity,
                pos: s.pos,
            };
            let rows = s
                .aliases
                .clone()
                .map(|alias| self.pick_row(&Cue::new(alias, source), false));
            let [Some(r1), Some(r2)] = rows else {
                continue;
            };
            let b = s.blend;
            let lerp = |x: f32, y: f32| b * y + (1.0 - b) * x;
            let same = |v: &BlendVoice| {
                v.aliases
                    .iter()
                    .zip(&s.aliases)
                    .all(|(x, y)| x.eq_ignore_ascii_case(y))
            };
            if let Some(v) = self.loops.blends.get_mut(&s.entity)
                && same(v)
                && self.table.looping(v.id).is_some()
            {
                // The refresh places the voice too (0x4510d0): the blend
                // entity is never drawn, so `step` has no position for it.
                self.table.set_entity_pos(v.id, s.pos);
                self.table
                    .set_volume(v.id, lerp(r1.vol.0, r2.vol.0) * self.profile.volume_scale);
                let fixed = |r: &AliasRow| r.pitch.0 == r.pitch.1;
                if (r1.pitch.0 != 1.0 || r2.pitch.0 != 1.0) && fixed(&r1) && fixed(&r2) {
                    v.pitch = f64::from(lerp(r1.pitch.0, r2.pitch.0));
                }
                if let Some(h) = self.handles.get_mut(&v.id) {
                    h.set_playback_rate(v.pitch * f64::from(s.pitch_scale));
                }
                continue;
            }
            if let Some(v) = self.loops.blends.remove(&s.entity) {
                self.stop_voice(v.id);
            }
            if !r1.file.eq_ignore_ascii_case(&r2.file) || r1.looping != r2.looping {
                let key = format!("{}+{}", r1.name, r2.name);
                if self.warned_loops.insert(key) {
                    log::warn!(
                        "audio: blend of {:?} and {:?}: not one sound file and loop status",
                        r1.name,
                        r2.name
                    );
                }
            }
            let dist = (lerp(r1.dist.0, r2.dist.0), lerp(r1.dist.1, r2.dist.1));
            if r1.channel.spatial && s.pos.distance(self.listener.pos) > dist.1 {
                continue;
            }
            let volume = self
                .rng
                .range(lerp(r1.vol.0, r2.vol.0), lerp(r1.vol.1, r2.vol.1))
                * self.profile.volume_scale;
            let pitch = f64::from(
                self.rng
                    .range(lerp(r1.pitch.0, r2.pitch.0), lerp(r1.pitch.1, r2.pitch.1)),
            );
            let row = AliasRow { dist, ..r1 };
            let started = self.start_row(
                fs,
                Resumable {
                    row,
                    source,
                    volume,
                    pitch: pitch * f64::from(s.pitch_scale),
                    from_s: 0.0,
                },
                0.0,
            );
            if let Some(id) = started {
                self.loops.blends.insert(
                    s.entity,
                    BlendVoice {
                        aliases: s.aliases.clone(),
                        id,
                        pitch,
                    },
                );
            }
        }
    }

    /// Keeps `alias` going on entity `ent` while called each frame: started
    /// when it is not playing, restarted when its row ran out.
    pub fn hold(&mut self, fs: &dyn AssetSource, ent: u32, alias: &str, pos: Vec3) {
        let cue = Cue::on(alias, ent, pos);
        let held = self.loops.held.get(&ent).copied();
        if let Some((id, looping)) = held.and_then(|id| Some((id, self.table.looping(id)?))) {
            if looping {
                self.refresh_loop(id, alias, cue.source);
            }
            return;
        }
        match self.play(fs, cue) {
            Some(id) => {
                self.loops.held.insert(ent, id);
            }
            None => {
                self.loops.held.remove(&ent);
            }
        }
    }

    /// Stops what [`Self::hold`] kept on `ent`.
    pub fn release(&mut self, ent: u32) {
        if let Some(id) = self.loops.held.remove(&ent) {
            self.stop_voice(id);
        }
    }

    /// This snapshot's `es.loopSound` per entity as `(CS_SOUNDS index, origin)`
    /// (research doc, section 9). An entity absent from `loops`, or at index 0,
    /// has its loop stopped.
    pub fn set_loop_sounds(
        &mut self,
        fs: &dyn AssetSource,
        configstrings: &[String],
        loops: &BTreeMap<u32, (i32, Vec3)>,
    ) {
        // Resolved per snapshot; the `CS_SOUNDS` block fills lazily
        // (research doc, section 9).
        let wanted = loops
            .iter()
            .filter(|(_, (idx, _))| *idx > 0)
            .map(|(&ent, &(idx, pos))| {
                let alias = configstrings
                    .get(self.cs_sounds + idx as usize)
                    .filter(|a| !a.is_empty())
                    .cloned();
                (ent, (idx, alias, pos))
            })
            .collect();
        let mut voices = std::mem::take(&mut self.loops.entity);
        self.reconcile_loops(fs, &mut voices, &wanted, "loopSound");
        self.loops.entity = voices;
    }

    /// This snapshot's missiles as `(CS7 weapon index, origin)`
    /// ([`missile_sounds`]), each on its weapon's `projectileSound` (research
    /// doc, section 8).
    pub fn set_projectile_sounds(
        &mut self,
        fs: &dyn AssetSource,
        weapons: &[Option<WeaponDef>],
        missiles: &BTreeMap<u32, (i32, Vec3)>,
    ) {
        let wanted = missiles
            .iter()
            .map(|(&ent, &(weapon, pos))| {
                let alias = weapon_at(weapons, weapon).and_then(|d| d.sounds.projectile.clone());
                (ent, (weapon, alias, pos))
            })
            .collect();
        let mut voices = std::mem::take(&mut self.loops.projectiles);
        self.reconcile_loops(fs, &mut voices, &wanted, "projectileSound");
        self.loops.projectiles = voices;
    }

    /// [`Self::set_loop_sounds`] with the aliases already resolved, per entity
    /// `(key, alias, origin)`.
    pub fn set_loop_aliases(&mut self, fs: &dyn AssetSource, wanted: &LoopSounds) {
        let mut voices = std::mem::take(&mut self.loops.entity);
        self.reconcile_loops(fs, &mut voices, wanted, "loopSound");
        self.loops.entity = voices;
    }

    /// [`Self::set_projectile_sounds`] with the aliases already resolved, keyed
    /// by weapon.
    pub fn set_projectile_aliases(&mut self, fs: &dyn AssetSource, wanted: &LoopSounds) {
        let mut voices = std::mem::take(&mut self.loops.projectiles);
        self.reconcile_loops(fs, &mut voices, wanted, "projectileSound");
        self.loops.projectiles = voices;
    }

    /// Brings `voices` to `wanted`, per entity `(key, alias, origin)`. The
    /// engine's looping dedupe keeps one voice an alias (research doc, section 2), so
    /// only a looping row is restarted once it ends.
    fn reconcile_loops(
        &mut self,
        fs: &dyn AssetSource,
        voices: &mut HashMap<u32, LoopVoice>,
        wanted: &LoopSounds,
        what: &str,
    ) {
        crate::frame_digest::loops(what, wanted);
        voices.retain(|ent, v| {
            let keep = matches!(wanted.get(ent), Some((key, _, _)) if *key == v.idx);
            if !keep {
                log::debug!("audio: {what} off entity {ent}");
                for l in &v.links {
                    self.stop_voice(l.id);
                }
            }
            keep
        });

        for (&ent, (idx, alias, pos)) in wanted {
            let Some(alias) = alias.as_ref().filter(|_| pos.is_finite()) else {
                continue;
            };
            // Dropped here rather than counted as a miss every snapshot.
            if self.aliases.get(alias).is_none() {
                if self.warned_loops.insert(alias.to_ascii_lowercase()) {
                    log::warn!("audio: {what} alias {alias:?} is not in the alias table");
                }
                continue;
            }
            let cue = Cue::new(
                alias.clone(),
                Source::Tag {
                    num: ent,
                    pos: *pos,
                },
            );
            let held = voices.remove(&ent).map_or_else(Vec::new, |v| v.links);
            let links = self.play_loop(fs, cue, held);
            let once = |l: &Link| !l.looping && l.alias.eq_ignore_ascii_case(alias);
            if links.iter().any(once) && self.warned_loops.insert(alias.to_ascii_lowercase()) {
                log::warn!("audio: {what} alias {alias:?} is not a looping row; playing it once");
            }
            if !links.is_empty() {
                voices.insert(ent, LoopVoice { idx: *idx, links });
            }
        }
    }

    /// The voices an owner starts again itself: `snd_restart` leaves them to
    /// their owners and the loop reaper keeps them.
    pub(super) fn owner_started(&self) -> HashSet<VoiceId> {
        let mut ids: HashSet<VoiceId> = self
            .loops
            .entity
            .values()
            .chain(self.loops.projectiles.values())
            .flat_map(|v| v.links.iter().map(|l| l.id))
            .collect();
        ids.extend(self.loops.held.values().copied());
        ids.extend(self.loops.blends.values().map(|b| b.id));
        ids.extend(self.loops.fire.values().filter_map(|f| f.voice));
        ids.extend(self.shock_loop.map(|s| s.0));
        ids
    }
}

/// Where the loop of an entity at `o` plays: there, and for a brush model (`solid` 0xffffff) that
/// plus the middle of its inline model's `bounds`, unturned (cod11-sound-system.md 9,
/// cod2-sound.md 7.6, cod4-sound.md 4).
pub fn loop_origin(o: Vec3, solid: i32, bounds: Option<(Vec3, Vec3)>) -> Vec3 {
    match bounds {
        Some((mins, maxs)) if solid == vcod_common::net::flags::SOLID_BMODEL => {
            o + (mins + maxs) * 0.5
        }
        _ => o,
    }
}

/// Every `loopSound` of `snap`, as `(CS_SOUNDS index, origin)`. `drawn` is the frame's entity
/// positions, `models` the inline models' bounds.
pub fn loop_sounds(
    p: &Cod1Wire,
    snap: &Snapshot,
    drawn: &HashMap<u32, Vec3>,
    models: &[(Vec3, Vec3)],
) -> BTreeMap<u32, (i32, Vec3)> {
    let loops = snap.entities.iter().filter_map(|(&num, e)| {
        let idx = e.get(p, EsField::LoopSound);
        let model = usize::try_from(e.get(p, EsField::Index)).ok();
        let bounds = model.filter(|&m| m != 0).and_then(|m| models.get(m));
        let at = drawn_at(p, (num, e), drawn);
        let at = loop_origin(at, e.get(p, EsField::Solid), bounds.copied());
        (idx != 0).then_some((num, (idx, at)))
    });
    loops.collect()
}

/// Where the frame draws `e`; one it does not draw stands at its base.
fn drawn_at(
    p: &Cod1Wire,
    (num, e): (u32, &vcod_common::net::msg::EntityState),
    drawn: &HashMap<u32, Vec3>,
) -> Vec3 {
    let base = || e.origin(p).into();
    drawn.get(&num).copied().unwrap_or_else(base)
}

/// Every missile `snap` draws, as `(CS7 weapon index, origin)` (1.1 cgame
/// 0x3001b3f0, 1.5's 0x3001c670, UO's 0x3001edb0). The explode rides the
/// missile's own entity as `eType` 0, so the frame it blows stops the sound.
pub fn missile_sounds(
    p: &Cod1Wire,
    snap: &Snapshot,
    drawn: &HashMap<u32, Vec3>,
) -> BTreeMap<u32, (i32, Vec3)> {
    snap.entities
        .iter()
        .filter(|(_, e)| {
            e.get(p, EsField::EType) == ET_MISSILE && e.get(p, EsField::EFlags) & EF_NODRAW == 0
        })
        .map(|(&num, e)| {
            (
                num,
                (e.get(p, EsField::Weapon), drawn_at(p, (num, e), drawn)),
            )
        })
        .collect()
}
