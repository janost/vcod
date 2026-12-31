//! One type over kira's static and streaming handles. They share no trait and
//! their builders take different receivers, so the start chain is a macro.

use kira::sound::static_sound::StaticSoundHandle;
use kira::sound::streaming::StreamingSoundHandle;
use kira::sound::{FromFileError, PlaybackState};
use kira::{Decibels, Panning, PlaybackRate, StartTime, Tween};
use vcod_common::fguard;

pub(super) enum Handle {
    /// Not on the mixer yet. Dropped, it never plays: what ends a voice ends its wait.
    Waiting(Waiting),
    Static(StaticSoundHandle),
    Stream(StreamingSoundHandle<FromFileError>),
}

/// A loaded sound whose file still decodes: how it starts once that is done. Its gains come
/// from the voice table then.
pub(super) struct Waiting {
    pub(super) file: String,
    pub(super) pitch: f64,
    pub(super) start: StartTime,
    pub(super) from_s: f64,
    pub(super) looping: bool,
}

impl Handle {
    pub(super) fn state(&self) -> PlaybackState {
        match self {
            Handle::Waiting(_) => PlaybackState::Playing,
            Handle::Static(h) => h.state(),
            Handle::Stream(h) => h.state(),
        }
    }

    pub(super) fn set_sides(&mut self, sides: (f32, f32)) {
        let (volume, pan) = kira_place(sides);
        match self {
            Handle::Waiting(_) => {}
            Handle::Static(h) => {
                h.set_volume(volume, Tween::default());
                h.set_panning(pan, Tween::default());
            }
            Handle::Stream(h) => {
                h.set_volume(volume, Tween::default());
                h.set_panning(pan, Tween::default());
            }
        }
    }

    pub(super) fn set_playback_rate(&mut self, rate: f64) {
        let rate = playback_rate(rate);
        match self {
            Handle::Waiting(w) => w.pitch = rate,
            Handle::Static(h) => h.set_playback_rate(PlaybackRate(rate), Tween::default()),
            Handle::Stream(h) => h.set_playback_rate(PlaybackRate(rate), Tween::default()),
        }
    }

    /// A dropped kira handle keeps playing; call this before forgetting one.
    pub(super) fn stop(&mut self) {
        self.fade_out(Tween::default());
    }

    /// Stops over `tween`; the state reads `Stopped` once the fade is done.
    pub(super) fn fade_out(&mut self, tween: Tween) {
        match self {
            Handle::Waiting(_) => {}
            Handle::Static(h) => h.stop(tween),
            Handle::Stream(h) => h.stop(tween),
        }
    }

    /// Playback position in seconds; a stream's is in output frames, which
    /// `stream::Resampled` keeps at the file's timeline.
    pub(super) fn position(&self) -> f64 {
        match self {
            Handle::Waiting(w) => w.from_s,
            Handle::Static(h) => h.position(),
            Handle::Stream(h) => h.position(),
        }
    }
}

/// Fastest playback rate a voice takes, three octaves up; csv pitches and
/// UO's packed blend pitch are otherwise unbounded.
pub(super) const MAX_RATE: f64 = 8.0;

/// The volume and pan at which kira plays the gains `l` and `r`: a pan `p` takes the sides by
/// `sqrt(1 - p)` and `sqrt(1 + p)`.
pub(super) fn kira_place((l, r): (f32, f32)) -> (Decibels, Panning) {
    let power = l * l + r * r;
    if power == 0.0 {
        return (Decibels::SILENCE, Panning::CENTER);
    }
    let db = (10.0 * (power / 2.0).log10()).max(Decibels::SILENCE.0);
    (Decibels(db), Panning((r * r - l * l) / power))
}

/// `rate` held to 0..=[`MAX_RATE`]; a non-finite one plays at 1.
pub(crate) fn playback_rate(rate: f64) -> f64 {
    if rate.is_finite() {
        fguard::clamp64(rate, 0.0, MAX_RATE)
    } else {
        1.0
    }
}

/// `$start` is the start time, `$from_s` the position in seconds. The error is
/// stringified so both kinds share a type.
macro_rules! start_sound {
    ($manager:expr, $data:expr, $variant:ident, $sides:expr, $pitch:expr, $start:expr, $from_s:expr, $looping:expr) => {{
        let (volume, pan) = $crate::audio::handle::kira_place($sides);
        let mut data = $data
            .volume(volume)
            .panning(pan)
            .playback_rate($crate::audio::handle::playback_rate($pitch))
            .start_time($start)
            .start_position($from_s);
        if $looping {
            data = data.loop_region(..);
        }
        $manager
            .play(data)
            .map($crate::audio::handle::Handle::$variant)
            .map_err(|e| e.to_string())
    }};
}

pub(super) use start_sound;
