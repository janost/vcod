//! The mock backend tests run the mixer on, and what they read back.

use super::*;

/// kira's default internal buffer.
const MOCK_BLOCK: usize = 128;

impl AudioSystem {
    /// Voices start on kira's mock backend from here on, as on a device but
    /// rendered only by [`Self::pump_mixer`]: no test opens an output.
    pub(crate) fn mock_mixer(&mut self) {
        self.wanted = true;
        self.mock = Some(true);
        (self.manager, self.reverb) = self.open_mixer().unzip();
    }

    pub(super) fn open_mock(&self) -> (Mixer, Room) {
        let (main, room) = main_track();
        let settings = AudioManagerSettings {
            main_track_builder: main,
            backend_settings: kira::backend::mock::MockBackendSettings {
                sample_rate: self.mock_rate(),
            },
            ..Default::default()
        };
        let m = AudioManager::new(settings).expect("the mock backend opens");
        (Mixer::Mock(m, 0), room)
    }

    /// The mock mixer's rate: the bank's, 44.1 kHz where the bank keeps the
    /// files' own.
    fn mock_rate(&self) -> u32 {
        if self.bank.rate == 0 {
            44100
        } else {
            self.bank.rate
        }
    }

    /// Renders `secs` of the mock mixer's output, its sounds' clocks and
    /// fades with it; nothing on a device's.
    pub(crate) fn pump_mixer(&mut self, secs: f64) {
        let frames = (secs * f64::from(self.mock_rate())).ceil() as usize;
        let Some(Mixer::Mock(m, played)) = &mut self.manager else {
            return;
        };
        let b = m.backend_mut();
        let blocks = frames.div_ceil(MOCK_BLOCK);
        *played += blocks;
        for _ in 0..blocks {
            b.on_start_processing();
            b.process();
        }
    }

    /// Where a live voice stands after the last [`Self::step`].
    #[cfg(test)]
    pub(crate) fn voice_source(&self, id: voices::VoiceId) -> Option<Source> {
        self.table.source(id)
    }

    /// Every live voice's place after the last [`Self::step`].
    #[cfg(test)]
    pub(crate) fn voice_sources(&self) -> Vec<(VoiceId, Source)> {
        let ids = self.table.ids().into_iter();
        ids.filter_map(|id| Some((id, self.table.source(id)?)))
            .collect()
    }

    /// What the mixer would play now: each live voice's row and the gain
    /// `step` would hand kira, at the listener as it stands. A silent
    /// system's voices last until its next `step`.
    #[cfg(test)]
    pub(crate) fn mix(&mut self) -> Vec<(AliasRow, f32)> {
        let master = self.master();
        let gains = self
            .table
            .update(&self.listener, &|_| None, &|_| None, master);
        gains
            .into_iter()
            .filter_map(|u| Some((self.rows.get(&u.id)?.clone(), u.gain)))
            .collect()
    }

    /// The channels' volumes and the room's wet level as the last [`Self::step`] left them.
    #[cfg(test)]
    pub(crate) fn heard_levels(&self) -> (alias::ChannelVolumes, f32) {
        (self.table.channel_volumes(), self.room_wet)
    }

    /// The peak of a row's decoded frames as the mixer gets them: the
    /// bank's for a loaded sound, the stream decoder's first chunks for a
    /// streamed one.
    #[cfg(test)]
    pub(crate) fn decoded_peak(&mut self, fs: &dyn AssetSource, row: &AliasRow) -> Option<f32> {
        use kira::sound::streaming::Decoder;
        let peak = |f: &[kira::Frame]| {
            f.iter()
                .map(|f| f.left.abs().max(f.right.abs()))
                .fold(0.0, f32::max)
        };
        if row.streamed {
            let bytes = SoundBank::read_stream(fs, &row.file)?;
            let mut d = stream::open(bytes, self.bank.rate).ok()?;
            let mut p = 0.0f32;
            for _ in 0..64 {
                p = p.max(peak(&d.decode().ok()?));
            }
            return Some(p);
        }
        self.bank.get(fs, &row.file).map(|d| peak(&d.frames))
    }
}
