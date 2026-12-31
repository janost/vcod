//! The music track and the master fade over every voice.

use super::*;

/// `musicPlay`'s track. `fade` is `musicStop`'s per-ms change of the voice's
/// volume while it fades out, retail's music slot ramp (CoDMP.exe 0x44e7a0,
/// research doc, section 10, "`musicPlay` and `musicStop`").
#[derive(Clone, Copy, Debug)]
pub(super) struct Track {
    pub(super) id: VoiceId,
    pub(super) fade: Option<f32>,
}

/// The master fade `soundFade` drives (CoDMP.exe 0x8e0790..0x8e0798):
/// `level` scales every voice, moving `rate` per ms toward `target`
/// (research doc, section 10, "`soundFade`").
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SoundFade {
    pub(super) level: f32,
    pub(super) target: f32,
    pub(super) rate: f32,
}

impl SoundFade {
    /// `S_Init`'s values (0x450029), which `snd_restart` also lands on.
    pub(super) const FULL: SoundFade = SoundFade {
        level: 1.0,
        target: 1.0,
        rate: 0.0,
    };
}

pub(super) struct Music {
    /// `musicPlay`'s voice (`o`).
    pub(super) track: Option<Track>,
    /// `soundFade`'s master fade (`q`).
    pub(super) fade: SoundFade,
}

impl Music {
    /// The master fade stays: `soundFade` to 0 stops every sound and holds there.
    pub(super) fn clear(&mut self) {
        self.track = None;
    }
}

impl AudioSystem {
    /// `musicPlay`'s `o <alias>` (CoDMP.exe 0x44dc40): only while the music
    /// slot is idle, so a second `o` during a track is dropped (research doc,
    /// section 10).
    pub fn music_play(&mut self, fs: &dyn AssetSource, alias: &str) {
        if self
            .music
            .track
            .is_some_and(|m| self.table.looping(m.id).is_some())
        {
            return;
        }
        self.music.track = None;
        if let Some(row) = self.aliases.get(alias).and_then(|rows| rows.first()) {
            if !row.streamed {
                log::warn!(
                    "audio: alias {} sound {} played as an ambient / music track is not streamed",
                    row.name,
                    row.file
                );
            }
            if row.channel.is_spatial() {
                log::warn!(
                    "audio: alias {} sound {} played as an ambient / music track uses a 3D channel",
                    row.name,
                    row.file
                );
            }
        }
        let cue = Cue::on(alias, cues::MUSIC_ENTITY, self.listener.pos);
        self.music.track = self.play(fs, cue).map(|id| Track { id, fade: None });
    }

    /// `musicStop`'s `p <fade ms>` (CoDMP.exe 0x44db90): 0 closes the track at
    /// once, and a second fade leaves one in progress alone.
    pub fn music_stop(&mut self, fade_ms: i64) {
        let Some(m) = self.music.track else {
            return;
        };
        if fade_ms <= 0 {
            self.stop_voice(m.id);
            self.music.track = None;
            return;
        }
        if m.fade.is_some() {
            return;
        }
        let volume = self.table.volume(m.id).unwrap_or(0.0);
        self.music.track = Some(Track {
            fade: Some(-volume / fade_ms as f32),
            ..m
        });
    }

    /// `soundFade`'s `q <volume> <ms>` (CoDMP.exe 0x44e0f0): 0 ms lands on the
    /// next step, and a target of 0 then stops every sound (research doc,
    /// section 10).
    pub fn sound_fade(&mut self, target: f32, ms: i32) {
        // No retail server sends one, and it would poison every voice.
        if !target.is_finite() {
            return;
        }
        let delta = target - self.music.fade.level;
        self.music.fade.target = target;
        if ms != 0 {
            self.music.fade.rate = delta / ms as f32;
            return;
        }
        self.music.fade.rate = delta;
        if target == 0.0 {
            self.stop_faded();
        }
    }

    /// The stop of a fade that landed on 0. The ambient stays off until its configstring changes
    /// or a stop of another kind: retail starts it on those events alone (cod2-sound.md 7.3).
    fn stop_faded(&mut self) {
        let asked = self.ambient.asked.take();
        self.stop_all();
        self.ambient.asked = asked.map(|(key, _)| (key, None));
    }

    /// Linear master gain: `mss_volume` times the `soundFade` level, as
    /// retail's 0x8e078c is `s_volume` times 0x8e0790 (0x44ece8).
    pub(super) fn master(&self) -> f32 {
        self.master_volume * self.music.fade.level
    }

    /// Before any voice's volume is set, as `S_Update` does (0x44e890 the
    /// master, 0x44e7a0 the music slot, 0x44f430 the room). The master landing on 0 stops every
    /// sound; the music at 0 closes it.
    pub(super) fn advance_fades(&mut self, ms: f32) {
        self.advance_ambient_ramps(ms);
        self.channel_levels.advance(ms);
        self.table.set_channel_volumes(self.channel_levels.levels());
        self.room_levels.advance(ms);
        let [wet] = self.room_levels.levels();
        self.set_room_wet(wet);
        let f = &mut self.music.fade;
        if f.rate != 0.0 {
            f.level += f.rate * ms;
            let past = if f.rate >= 0.0 {
                f.level > f.target
            } else {
                f.level < f.target
            };
            if past {
                f.level = f.target;
                f.rate = 0.0;
            }
            if f.level == 0.0 && f.rate == 0.0 {
                self.stop_faded();
            }
        }
        if let Some(Track {
            id,
            fade: Some(rate),
        }) = self.music.track
        {
            let volume = self.table.volume(id).unwrap_or(0.0) + rate * ms;
            if volume < 0.0 {
                self.stop_voice(id);
                self.music.track = None;
            } else {
                self.table.set_volume(id, volume);
            }
        }
    }
}
