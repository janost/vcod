//! The ambient: CoD1's one alias, CoD2's and CoD4's crossfading pairs.

use super::*;

#[derive(Default)]
pub(super) struct Ambient {
    /// Configstring 3 ambient and its voice; the name lets a same-alias
    /// resend be a no-op.
    pub(super) current: Option<(String, VoiceId)>,
    /// The last ambient logged: a silent system starts it every frame.
    pub(super) asked: Option<String>,
    /// CoD2's and CoD4's ambient tracks by slot ([`cues::AMBIENT_SLOTS`]).
    pub(super) tracks: [Option<(AliasRow, VoiceId)>; 4],
    /// The current pair of slots, 0 or 1.
    pub(super) pair: usize,
    /// The configstring as [`AudioSystem::crossfade_ambient`] last applied it.
    pub(super) key: Option<String>,
    /// Each fading ambient voice's target volume and change per ms
    /// (`SND_UpdateBackgroundVolume`, Mac 0x4a5d2).
    pub(super) ramps: HashMap<VoiceId, (f32, f32)>,
}

impl Ambient {
    /// `pair` stays: the next crossfade moves off it.
    pub(super) fn clear(&mut self) {
        self.current = None;
        self.asked = None;
        self.tracks = Default::default();
        self.key = None;
        self.ramps.clear();
    }
}

impl AudioSystem {
    /// Configstring 3's `n` (research doc, section 9): an unchanged alias with
    /// a live voice is a no-op, as a round restart resends it. The `t`
    /// crossfade deadline is ignored; vcod cuts over.
    pub fn set_ambient(&mut self, fs: &dyn AssetSource, alias: Option<&str>) {
        let alias = alias.unwrap_or("").trim();
        if self
            .ambient
            .current
            .as_ref()
            .is_some_and(|(cur, id)| cur == alias && self.table.looping(*id).is_some())
        {
            return;
        }
        if let Some((_, id)) = self.ambient.current.take() {
            self.stop_voice(id);
        }
        if alias.is_empty() {
            return;
        }
        // The row is 2D; the position is never read.
        let cue = Cue::on(alias, cues::AMBIENT_ENTITY, self.listener.pos);
        if let Some(id) = self.play(fs, cue) {
            if self.ambient.asked.as_deref() != Some(alias) {
                log::info!("audio: ambient {alias}");
                self.ambient.asked = Some(alias.to_string());
            }
            self.ambient.current = Some((alias.to_string(), id));
        }
    }

    /// The ambient configstring on CoD2 (`CG_StartAmbient`, Mac 0x143de6; cod2-sound.md 7.3) and
    /// CoD4 (`iw3mp.exe` 0x43f200, 0x5c4850; cod4-sound.md 4), `key` its text: crossfades between
    /// two pairs of slots over `fade_ms`.
    pub fn crossfade_ambient(
        &mut self,
        fs: &dyn AssetSource,
        key: &str,
        alias: Option<&str>,
        fade_ms: i32,
    ) {
        if self.ambient.key.as_deref() == Some(key) {
            return;
        }
        self.ambient.key = Some(key.to_string());
        let both = self.profile.ambient == AmbientRule::CrossfadeBoth;
        let Some(alias) = alias.map(str::trim).filter(|a| !a.is_empty()) else {
            if both {
                (0..4).for_each(|slot| self.fade_out_ambient(slot, fade_ms));
                self.ambient.current = None;
            }
            return;
        };
        let pick = |a: &mut Self, name: &str| {
            let cue = Cue::on(name, cues::AMBIENT_SLOTS[0], a.listener.pos);
            a.pick_row(&cue, false)
        };
        let Some(primary) = pick(self, alias) else {
            return;
        };
        let second = primary.secondary.clone().filter(|_| both);
        let second = second.and_then(|name| pick(self, &name));
        // A secondary moves to the other pair with its primary alone.
        let (old, mut pair) = (self.ambient.pair, self.ambient.pair);
        for (part, row) in [Some(primary), second].into_iter().enumerate() {
            let slot = old * 2 + part;
            if let Some(row) = &row
                && self.keep_ambient(slot, row, fade_ms)
            {
                continue;
            }
            self.fade_out_ambient(slot, fade_ms);
            let Some(row) = row else { continue };
            if part == 0 {
                pair = 1 - old;
            }
            self.start_ambient(fs, pair * 2 + part, row, fade_ms);
        }
        self.ambient.pair = pair;
        let playing = self.ambient.tracks[pair * 2].as_ref();
        self.ambient.current = playing.map(|(_, id)| (alias.to_string(), *id));
    }

    /// Whether the track in `slot` plays on as `row`: the same one untouched, a row of the same
    /// file with its volume ramped.
    fn keep_ambient(&mut self, slot: usize, row: &AliasRow, fade_ms: i32) -> bool {
        let Some((cur, id)) = self.ambient.tracks[slot].clone() else {
            return false;
        };
        if self.table.looping(id).is_none() {
            return false;
        }
        if cur == *row {
            return true;
        }
        if !cur.file.eq_ignore_ascii_case(&row.file)
            || cur.looping != row.looping
            || cur.pitch != row.pitch
            || cur.channel != row.channel
        {
            return false;
        }
        let vol = self.rng.range(row.vol.0, row.vol.1) * self.profile.volume_scale;
        let old = self.ambient.ramps.get(&id).map_or(vol, |r| r.0);
        let rate = match fade_ms {
            ..1 => 0.0,
            ms => (vol - old) / ms as f32,
        };
        self.ambient.ramps.insert(id, (vol, rate));
        self.ambient.tracks[slot] = Some((row.clone(), id));
        true
    }

    /// One slot's track falls to 0 over `fade_ms`, or stops for 0 (`iw3mp.exe` 0x5c4770). One
    /// already on its way out keeps its rate.
    fn fade_out_ambient(&mut self, slot: usize, fade_ms: i32) {
        let Some((_, id)) = &self.ambient.tracks[slot] else {
            return;
        };
        let id = *id;
        if fade_ms <= 0 {
            self.stop_voice(id);
            self.ambient.ramps.remove(&id);
            self.ambient.tracks[slot] = None;
        } else if let Some(&(target, _)) = self.ambient.ramps.get(&id)
            && target > 0.0
        {
            self.ambient
                .ramps
                .insert(id, (0.0, -target / fade_ms as f32));
        }
    }

    /// `SND_StartBackground` (CoD2 Mac 0x4c5c8) on `slot`, ending whatever still fades there.
    fn start_ambient(&mut self, fs: &dyn AssetSource, slot: usize, row: AliasRow, fade_ms: i32) {
        self.fade_out_ambient(slot, 0);
        let vol = self.rng.range(row.vol.0, row.vol.1) * self.profile.volume_scale;
        let pitch = f64::from(self.rng.range(row.pitch.0, row.pitch.1));
        let (start, rate) = match fade_ms {
            ..1 => (vol, 0.0),
            ms => (0.0, vol / ms as f32),
        };
        let resumable = Resumable {
            row: row.clone(),
            source: Source::Entity {
                num: cues::AMBIENT_SLOTS[slot],
                pos: self.listener.pos,
            },
            volume: start,
            pitch,
            from_s: 0.0,
        };
        if let Some(id) = self.start_row(fs, resumable, 0.0) {
            log::info!("audio: ambient {}", row.name);
            self.ambient.ramps.insert(id, (vol, rate));
            self.ambient.tracks[slot] = Some((row, id));
        }
    }

    /// `SND_UpdateBackgroundVolume` (Mac 0x4a5d2) for each CoD2 and CoD4 ambient
    /// voice over `ms`: the volume moves by its rate and stops on its
    /// target; one falling below a target of 0 ends.
    pub(super) fn advance_ambient_ramps(&mut self, ms: f32) {
        let ramps: Vec<(VoiceId, (f32, f32))> =
            self.ambient.ramps.iter().map(|(&i, &r)| (i, r)).collect();
        for (id, (target, rate)) in ramps {
            let Some(cur) = self.table.volume(id) else {
                self.ambient.ramps.remove(&id);
                continue;
            };
            let next = cur + rate * ms;
            let v = if rate <= 0.0 {
                if next < target && target == 0.0 {
                    self.stop_voice(id);
                    self.ambient.ramps.remove(&id);
                    continue;
                }
                if next < target { target } else { next }
            } else if target < next {
                target
            } else {
                next
            };
            self.table.set_volume(id, v);
        }
    }
}
