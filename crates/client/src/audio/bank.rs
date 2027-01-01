//! Lazy decoded-sound cache: the first ask for a file decodes it on a thread of its own, and a
//! failure stays. Streamed aliases open through [`SoundBank::open_stream`], which keeps only the
//! failures.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::task::Poll;
use std::thread::JoinHandle;
use std::time::Duration;
use vcod_common::asset_source::AssetSource;
use vcod_common::pk3::Pk3Fs;

use kira::sound::FromFileError;
use kira::sound::static_sound::StaticSoundData;
use kira::sound::streaming::Decoder;

use crate::audio::stream::{self, FileDecoder, Resampled, Resampler};

#[derive(Default)]
pub struct SoundBank {
    cache: HashMap<String, Loaded>,
    /// What [`Self::measure`] read.
    lengths: HashMap<String, Duration>,
    /// Streamed files that did not open, lower-cased: the ambient and the
    /// loops ask again every frame.
    bad_streams: HashSet<String>,
    held: Arc<Held>,
    /// Read or decode failures, counted once per file.
    pub failures: u64,
    /// The mixer rate `mss_khz` picked ([`mixer_rate`]); a file above it
    /// is resampled down to it once, at decode. 0 keeps every file as is.
    pub rate: u32,
}

/// What the bank's decodes share.
#[derive(Default)]
struct Held {
    /// The decoded frames, those nobody asked for again too.
    frames: AtomicU64,
    /// The long files that read or decode now, up to [`MAX_LONG`].
    long: Mutex<usize>,
    ended: Condvar,
}

/// One of [`Held::long`], until the drop.
struct Turn<'a>(&'a Held);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *self.0.long.lock().unwrap() -= 1;
        self.0.ended.notify_one();
    }
}

/// A loaded (not streamed) file from its first ask on; one with neither job nor data is missing
/// or broken.
pub struct Loaded {
    /// As the file's head says until the decode is done; `None` when it does not.
    pub length: Option<Duration>,
    /// The decode, until [`SoundBank::finish`] takes what it made.
    job: Option<JoinHandle<Option<Decoded>>>,
    data: Option<Decoded>,
}

pub struct Decoded {
    pub data: StaticSoundData,
    /// The file's: kira's frames are always pairs.
    pub stereo: bool,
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

/// The most frames the bank keeps, 1 GiB. Past half of them it forgets the sounds that do not
/// play. The longest file of the installs, CoD4's `emt_distant_war3.wav`, has 8.9M.
const MAX_HELD_FRAMES: u64 = 8 * MAX_STATIC_FRAMES;

/// The long files at once, as each may need 200 MB. The others need 5 MB and wait for nothing, as
/// every weapon's shot does: a file is long past [`SHORT_BYTES`] as stored or [`SHORT_FRAMES`]
/// decoded, 10 s at 48 kHz.
const MAX_LONG: usize = 4;
const SHORT_BYTES: usize = 1 << 20;
const SHORT_FRAMES: usize = 480_000;

/// The bytes that hold a sound's header: every stock WAV's lies in its first 1024.
const HEAD_LEN: usize = 4096;

/// How long the file that starts with `head` plays at `rate`; `None` when its head does not say.
fn head_length(head: Vec<u8>, rate: u32) -> Option<Duration> {
    let d = stream::open(head, rate).ok()?;
    let frames = Some(d.num_frames()).filter(|&n| n > 0)?;
    Some(Duration::from_secs_f64(
        frames as f64 / f64::from(d.sample_rate()),
    ))
}

/// The whole file, taken down to `rate` (0 keeps it) in one linear pass, as Miles' interpolation is
/// not in CoDMP.exe; kira mixes at the device's rate. `Err` past `max` frames of the file's own.
/// `long` runs once it passes [`SHORT_FRAMES`].
fn decode(bytes: Vec<u8>, rate: u32, max: u64, mut long: impl FnMut()) -> Result<Decoded, String> {
    let failed = |e| format!("decode failed: {e}");
    let mut d = stream::open(bytes, 0).map_err(failed)?;
    let mut frames = Vec::new();
    loop {
        let chunk = d.decode().map_err(failed)?;
        if chunk.is_empty() {
            break;
        }
        let was = frames.len();
        frames.extend(chunk);
        if was <= SHORT_FRAMES && frames.len() > SHORT_FRAMES {
            long();
        }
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
    let data = StaticSoundData {
        sample_rate,
        frames: frames.into(),
        settings: Default::default(),
        slice: None,
    };
    Ok(Decoded {
        data,
        stereo: d.stereo(),
    })
}

impl Held {
    /// Waits for one of the long files' places.
    fn turn(&self) -> Turn<'_> {
        let long = self.long.lock().unwrap();
        let mut long = (self.ended).wait_while(long, |n| *n >= MAX_LONG).unwrap();
        *long += 1;
        Turn(self)
    }

    /// Counts `d`; `Err` when the bank is full.
    fn take(&self, d: Decoded) -> Result<Decoded, String> {
        let n = d.data.frames.len() as u64;
        if self.frames.fetch_add(n, Ordering::Relaxed) + n > MAX_HELD_FRAMES {
            self.frames.fetch_sub(n, Ordering::Relaxed);
            return Err(format!(
                "not loaded, the sounds in use pass {MAX_HELD_FRAMES} frames"
            ));
        }
        Ok(d)
    }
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

    /// Reads the lengths of `files` on every core, ahead of their first [`Self::load`]. Marks no
    /// pak referenced: nothing says that they will play.
    pub fn measure<'a>(&mut self, fs: &Pk3Fs, files: impl Iterator<Item = &'a str>) {
        let files: HashSet<String> = files
            .map(str::to_ascii_lowercase)
            .filter(|key| !self.lengths.contains_key(key) && !self.cache.contains_key(key))
            .collect();
        let files = Vec::from_iter(files);
        let lengths = vcod_common::laps::par_map(&files, |file| {
            head_length(fs.read_head(&sound_path(file), HEAD_LEN)?, self.rate)
        });
        let known = files.into_iter().zip(lengths);
        self.lengths
            .extend(known.filter_map(|(f, l)| Some((f, l?))));
    }

    /// `file`, its decode started by the first ask; `None` once it is known to be missing or
    /// broken.
    pub fn load(&mut self, fs: &dyn AssetSource, file: &str) -> Option<&Loaded> {
        let key = file.to_ascii_lowercase();
        if !self.cache.contains_key(&key) {
            let path = sound_path(file);
            let rate = self.rate;
            self.make_room();
            let held = self.held.clone();
            let mut found = fs.found(&path);
            if found.is_none() {
                log::warn!("sound {path}: not found in pk3s");
                self.failures += 1;
            }
            let length = self.lengths.get(&key).copied().or_else(|| {
                let head = found.as_mut()?.head(HEAD_LEN)?;
                head_length(head, rate)
            });
            let job = found.map(|mut f| {
                std::thread::spawn(move || {
                    let mut turn = None;
                    let bytes = match f.head(SHORT_BYTES + 1) {
                        Some(all) if all.len() <= SHORT_BYTES => Some(all),
                        _ => {
                            turn = Some(held.turn());
                            f.read()
                        }
                    };
                    let long = || {
                        turn.get_or_insert_with(|| held.turn());
                    };
                    (bytes.ok_or_else(|| "does not read".to_string()))
                        .and_then(|b| decode(b, rate, MAX_STATIC_FRAMES, long))
                        .and_then(|d| held.take(d))
                        .inspect_err(|e| log::warn!("sound {path}: {e}"))
                        .ok()
                })
            });
            let loaded = Loaded {
                length,
                job,
                data: None,
            };
            self.cache.insert(key.clone(), loaded);
        }
        let loaded = self.cache.get(&key)?;
        (loaded.job.is_some() || loaded.data.is_some()).then_some(loaded)
    }

    /// Forgets the decoded sounds that no voice plays when the bank is half full.
    fn make_room(&mut self) {
        let held = &self.held.frames;
        if held.load(Ordering::Relaxed) <= MAX_HELD_FRAMES / 2 {
            return;
        }
        self.cache.retain(|_, l| {
            let idle = |d: &&Decoded| Arc::strong_count(&d.data.frames) == 1;
            let Some(d) = l.data.as_ref().filter(idle) else {
                return true;
            };
            held.fetch_sub(d.data.frames.len() as u64, Ordering::Relaxed);
            false
        });
    }

    /// The samples of a `file` that [`Self::load`] took: pending while it decodes, `None` when
    /// it is broken.
    pub fn decoded(&mut self, file: &str) -> Poll<Option<&Decoded>> {
        let loaded = self.cache.get(&file.to_ascii_lowercase());
        let job = loaded.and_then(|l| l.job.as_ref());
        if job.is_some_and(|j| !j.is_finished()) {
            return Poll::Pending;
        }
        Poll::Ready(self.finish(file))
    }

    /// [`Self::decoded`], waiting for a decode that still runs.
    fn finish(&mut self, file: &str) -> Option<&Decoded> {
        let loaded = self.cache.get_mut(&file.to_ascii_lowercase())?;
        if let Some(job) = loaded.job.take() {
            loaded.data = job.join().unwrap_or_else(|p| std::panic::resume_unwind(p));
            match &loaded.data {
                Some(d) => loaded.length = Some(d.data.duration()),
                None => self.failures += 1,
            }
        }
        loaded.data.as_ref()
    }

    /// `file` decoded before this returns.
    #[cfg(test)]
    pub fn get(&mut self, fs: &dyn AssetSource, file: &str) -> Option<&StaticSoundData> {
        self.load(fs, file)?;
        self.finish(file).map(|d| &d.data)
    }

    /// `file` as one that decodes until the sender gives its samples.
    #[cfg(test)]
    pub fn hold(&mut self, file: &str) -> std::sync::mpsc::Sender<Option<Decoded>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let loaded = Loaded {
            length: None,
            job: Some(std::thread::spawn(move || rx.recv().ok().flatten())),
            data: None,
        };
        self.cache.insert(file.to_ascii_lowercase(), loaded);
        tx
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

    /// [`wav`], decoded.
    pub(crate) fn silence(frames: u32) -> Decoded {
        decode(wav(frames), 0, frames.into(), || {}).unwrap()
    }

    #[test]
    fn a_sound_past_the_frame_budget_is_refused() {
        assert_eq!(
            decode(wav(5000), 0, 5000, || {}).unwrap().data.frames.len(),
            5000
        );
        assert!(decode(wav(5001), 0, 5000, || {}).is_err());
        assert!(decode(b"not a sound".to_vec(), 0, 5000, || {}).is_err());
    }

    #[test]
    fn a_full_bank_forgets_what_does_not_play_then_refuses() {
        let mut fs = Pk3Fs::empty();
        for name in ["a", "b", "c", "d"] {
            fs.overlay(&format!("sound/{name}"), wav(100));
        }
        let mut bank = SoundBank::default();
        let playing = bank.get(&fs, "a").unwrap().clone();
        assert!(bank.get(&fs, "b").is_some());
        let hold = |b: &SoundBank, n| b.held.frames.store(n, Ordering::Relaxed);
        hold(&bank, MAX_HELD_FRAMES / 2);
        assert!(bank.get(&fs, "c").is_some());
        assert_eq!(bank.len(), 3);
        hold(&bank, MAX_HELD_FRAMES + 200);
        assert!(bank.get(&fs, "d").is_none());
        assert_eq!(bank.len(), 2, "b and c are forgotten, a plays");
        drop(playing);
        hold(&bank, MAX_HELD_FRAMES);
        assert!(bank.get(&fs, "b").is_some(), "a made room");
    }

    #[test]
    fn a_short_sound_waits_for_no_long_one() {
        let mut fs = Pk3Fs::empty();
        fs.overlay("sound/short", wav(100));
        fs.overlay("sound/long", wav(SHORT_FRAMES as u32 + 1));
        let mut bank = SoundBank::default();
        let held = bank.held.clone();
        let turns: Vec<_> = (0..MAX_LONG).map(|_| held.turn()).collect();
        assert!(bank.get(&fs, "short").is_some());
        bank.load(&fs, "long");
        std::thread::sleep(Duration::from_millis(50));
        assert!(bank.decoded("long").is_pending());
        drop(turns);
        assert!(bank.get(&fs, "long").is_some());
    }

    #[test]
    fn files_above_the_mixer_rate_come_down_to_it() {
        let d = decode(pcm8(22050, &[0x80, 0xff, 0x80, 0, 0x80]), 11025, 8, || {})
            .unwrap()
            .data;
        assert_eq!(d.sample_rate, 11025);
        let left: Vec<f32> = d.frames.iter().map(|f| f.left).collect();
        assert_eq!(left, vec![0.0, 0.0, 0.0]);
        // 2.5 source frames a step: frame 1 lerps halfway between 2 and 3
        let d = decode(
            pcm8(27563, &[0x80, 0x80, 0xff, 0x80, 0x80]),
            11025,
            8,
            || {},
        )
        .unwrap()
        .data;
        assert_eq!(d.frames.len(), 2);
        assert!((d.frames[1].left - 0.5).abs() < 0.01);
        // at or below the rate, untouched
        for rate in [22050, 0] {
            let same = decode(pcm8(11025, &[0xc0; 4]), rate, 8, || {})
                .unwrap()
                .data;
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
