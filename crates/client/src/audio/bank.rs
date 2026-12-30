//! Lazy decoded-sound cache; a failure caches as `None`. Streamed aliases
//! open through [`SoundBank::open_stream`], which keeps only the failures.

use std::collections::{HashMap, HashSet};
use vcod_common::asset_source::AssetSource;

use kira::sound::FromFileError;
use kira::sound::static_sound::StaticSoundData;
use kira::sound::streaming::Decoder;

use crate::audio::stream::{self, FileDecoder, Resampled, Resampler};

#[derive(Default)]
pub struct SoundBank {
    cache: HashMap<String, Option<StaticSoundData>>,
    /// Streamed files that did not open, lower-cased: the ambient and the
    /// loops ask again every frame.
    bad_streams: HashSet<String>,
    /// Read or decode failures, counted once per file.
    pub failures: u64,
    /// The mixer rate `mss_khz` picked ([`mixer_rate`]); a file above it
    /// is resampled down to it once, at decode. 0 keeps every file as is.
    pub rate: u32,
}

/// `mss_khz` as the Miles start-up reads it (CoDMP.exe 0x44ba30); any other
/// value warns and takes 22050.
pub fn mixer_rate(khz: i32) -> u32 {
    match khz {
        11 => 11025,
        22 => 22050,
        44 => 44100,
        _ => {
            crate::console::log::print(&format!(
                "invalid value {khz} for mss_khz, using 22 khz instead"
            ));
            22050
        }
    }
}

/// vcod's cap on a loaded (not streamed) sound, about six minutes at
/// 44.1 kHz, 128 MiB decoded: a pak's file decodes whole before it plays.
const MAX_STATIC_FRAMES: u64 = 1 << 24;

/// The whole file, taken down to `rate` (0 keeps it); `Err` past `max` frames of the file's own.
/// Retail mixes at the output rate, so a file above it loses what that rate cannot carry; kira
/// mixes at the device's. One linear pass stands in: Miles' interpolation is not in CoDMP.exe.
fn decode(bytes: Vec<u8>, rate: u32, max: u64) -> Result<StaticSoundData, String> {
    let failed = |e| format!("decode failed: {e}");
    let mut d = stream::open(bytes, 0).map_err(failed)?;
    let mut frames = Vec::new();
    loop {
        let chunk = d.decode().map_err(failed)?;
        if chunk.is_empty() {
            break;
        }
        frames.extend(chunk);
        if frames.len() as u64 > max {
            return Err(format!("longer than {max} frames, not loaded"));
        }
    }
    let mut sample_rate = d.sample_rate();
    if rate != 0 && sample_rate > rate {
        let mut r = Resampler::new(sample_rate, rate);
        let mut down = Vec::new();
        r.push(&frames, &mut down);
        r.finish(&mut down);
        (frames, sample_rate) = (down, rate);
    }
    Ok(StaticSoundData {
        sample_rate,
        frames: frames.into(),
        settings: Default::default(),
        slice: None,
    })
}

/// Alias `file` values are relative to `sound/`; some carry a leading slash.
pub(crate) fn sound_path(file: &str) -> String {
    format!("sound/{}", file.trim_start_matches('/'))
}

impl SoundBank {
    /// An empty bank that takes files down to `rate` (0 keeps them).
    pub fn at_rate(rate: u32) -> SoundBank {
        SoundBank {
            rate,
            ..Default::default()
        }
    }

    /// `None` (cached) when the file is missing or fails to decode.
    pub fn get(&mut self, fs: &dyn AssetSource, file: &str) -> Option<&StaticSoundData> {
        let key = file.to_ascii_lowercase();
        if !self.cache.contains_key(&key) {
            let path = sound_path(file);
            let decoded = match fs.read(&path) {
                Some(bytes) => decode(bytes, self.rate, MAX_STATIC_FRAMES)
                    .inspect_err(|e| log::warn!("sound {path}: {e}"))
                    .ok(),
                None => {
                    log::warn!("sound {path}: not found in pk3s");
                    None
                }
            };
            if decoded.is_none() {
                self.failures += 1;
            }
            self.cache.insert(key.clone(), decoded);
        }
        self.cache.get(&key).and_then(Option::as_ref)
    }

    /// A streamed alias's file opened at the bank's rate; `None` when it is
    /// missing or fails to decode, warned about and counted once.
    pub fn open_stream(
        &mut self,
        fs: &dyn AssetSource,
        file: &str,
    ) -> Option<Resampled<FileDecoder>> {
        let key = file.to_ascii_lowercase();
        if self.bad_streams.contains(&key) {
            return None;
        }
        let opened = Self::read_stream(fs, file).and_then(|bytes| {
            stream::open(bytes, self.rate)
                .and_then(|d| match d.num_frames() {
                    0 => Err(FromFileError::UnknownDuration),
                    _ => Ok(d),
                })
                .inspect_err(|e| log::warn!("audio: stream {file}: decode failed: {e}"))
                .ok()
        });
        if opened.is_none() {
            self.failures += 1;
            self.bad_streams.insert(key);
        }
        opened
    }

    /// Raw bytes for a streamed alias; nothing is cached and a missing file
    /// is not counted here.
    pub fn read_stream(fs: &dyn AssetSource, file: &str) -> Option<Vec<u8>> {
        let path = sound_path(file);
        let bytes = fs.read(&path);
        if bytes.is_none() {
            log::warn!("sound {path}: not found in pk3s");
        }
        bytes
    }

    /// Cached entries, failures included. Only the tests ask.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn len(&self) -> usize {
        self.cache.len()
    }

    /// Only the tests ask.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn decodes_retail_wav_once_and_caches_failures() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let mut bank = SoundBank::default();
        assert!(bank.is_empty());
        let d = bank.get(&fs, "weapons/kar98k/kar98_01.wav");
        assert!(d.is_some());
        assert!(d.unwrap().duration().as_secs_f32() > 0.1);
        assert!(bank.get(&fs, "Footsteps/foot_stone01.wav").is_some()); // case-insensitive dir
        assert!(bank.get(&fs, "nope/missing.wav").is_none());
        assert!(bank.get(&fs, "nope/missing.wav").is_none());
        assert_eq!(bank.failures, 1);
        assert_eq!(bank.len(), 3);
    }

    /// An 8-bit mono WAV of `samples`, 0x80 silence.
    fn pcm8(rate: u32, samples: &[u8]) -> Vec<u8> {
        let frames = samples.len() as u32;
        let mut b = Vec::new();
        b.extend(b"RIFF");
        b.extend((36 + frames).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes()); // PCM
        b.extend(1u16.to_le_bytes()); // mono
        b.extend(rate.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(8u16.to_le_bytes());
        b.extend(b"data");
        b.extend(frames.to_le_bytes());
        b.extend(samples);
        b
    }

    /// `frames` of silence at 8 kHz.
    pub(crate) fn wav(frames: u32) -> Vec<u8> {
        pcm8(8000, &vec![0x80; frames as usize])
    }

    #[test]
    fn a_sound_past_the_frame_budget_is_refused() {
        assert_eq!(decode(wav(5000), 0, 5000).unwrap().frames.len(), 5000);
        assert!(decode(wav(5001), 0, 5000).is_err());
        assert!(decode(b"not a sound".to_vec(), 0, 5000).is_err());
    }

    #[test]
    fn files_above_the_mixer_rate_come_down_to_it() {
        let d = decode(pcm8(22050, &[0x80, 0xff, 0x80, 0, 0x80]), 11025, 8).unwrap();
        assert_eq!(d.sample_rate, 11025);
        let left: Vec<f32> = d.frames.iter().map(|f| f.left).collect();
        assert_eq!(left, vec![0.0, 0.0, 0.0]);
        // 2.5 source frames a step: frame 1 lerps halfway between 2 and 3
        let d = decode(pcm8(27563, &[0x80, 0x80, 0xff, 0x80, 0x80]), 11025, 8).unwrap();
        assert_eq!(d.frames.len(), 2);
        assert!((d.frames[1].left - 0.5).abs() < 0.01);
        // at or below the rate, untouched
        for rate in [22050, 0] {
            let same = decode(pcm8(11025, &[0xc0; 4]), rate, 8).unwrap();
            assert_eq!((same.sample_rate, same.frames.len()), (11025, 4));
        }
    }

    #[test]
    fn streamed_bytes_come_back_raw() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let bytes = SoundBank::read_stream(&fs, "ambient/amb_harbor.mp3").unwrap();
        assert!(bytes.len() > 100_000);
    }
}
