//! CoD4 1.7's sound aliases as a player reads them: the zones' alias
//! lists ([`crate::assets::sound`]) flattened into [`Alias`] rows, the
//! entity channels of `soundaliases/channels.def`, and the zone's loaded
//! sounds decoded to PCM and wrapped as `.wav` bytes
//! (docs/research/cod4-sound.md).

use crate::assets::Assets;
use crate::assets::sound::{LoadedSound, SndCurve, SoundAlias, SoundFile, SpeakerMap};
use anyhow::{Result, bail, ensure};
use std::collections::HashMap;
use std::sync::Arc;
use vcod_common::pk3::Overlay;

/// `snd_alias_t.flags` bit 0: the alias loops (cod4-sound.md 2).
pub const FLAG_LOOPING: u32 = 0x1;
/// Bit 1: a master alias, which ducks the slaves while it plays.
pub const FLAG_MASTER: u32 = 0x2;
/// Bit 2: a slave alias.
pub const FLAG_SLAVE: u32 = 0x4;
/// Bits 6-7: the sound file's type, 1 loaded or [`TYPE_STREAMED`].
const TYPE_SHIFT: u32 = 6;
pub const TYPE_STREAMED: u32 = 2;
/// Bits 8-13: the entity channel, a row of `channels.def`.
const CHANNEL_SHIFT: u32 = 8;
const CHANNEL_MASK: u32 = 0x3f;

/// The 29 surface types, in `infoParms` order (`iw3mp.exe` 0x71fbbc):
/// the suffix of every per-surface alias and the index footsteps,
/// landings and impacts carry.
pub const SURFACES: [&str; 29] = [
    "default",
    "bark",
    "brick",
    "carpet",
    "cloth",
    "concrete",
    "dirt",
    "flesh",
    "foliage",
    "glass",
    "grass",
    "gravel",
    "ice",
    "metal",
    "mud",
    "paper",
    "plaster",
    "rock",
    "sand",
    "snow",
    "water",
    "wood",
    "asphalt",
    "ceramic",
    "plastic",
    "rubber",
    "cushion",
    "fruit",
    "paintedmetal",
];

/// Where an alias's samples are.
#[derive(Clone, Debug, PartialEq)]
pub enum AliasFile {
    /// A loaded sound, by its name in the zone (`footsteps/foot_stone01.wav`).
    Loaded(String),
    /// A streamed file under `sound/` in the iwds (`ambient/x.mp3`).
    Streamed(String),
}

impl AliasFile {
    /// The path under `sound/` either lives at.
    pub fn path(&self) -> &str {
        match self {
            AliasFile::Loaded(p) | AliasFile::Streamed(p) => p,
        }
    }
}

/// One `snd_alias_t` (0x5C), the fields a player reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Alias {
    pub name: String,
    pub file: AliasFile,
    pub sequence: i32,
    pub vol: (f32, f32),
    pub pitch: (f32, f32),
    pub dist: (f32, f32),
    pub flags: u32,
    pub slave_percentage: f32,
    /// A weight among the list's rows.
    pub probability: f32,
    pub start_delay_ms: i32,
    /// The falloff curve's knots `(x, y)`; `None` for no curve.
    pub curve: Option<Vec<[f32; 2]>>,
    pub secondary: Option<String>,
    /// `lfePercentage` (60) and `centerPercentage` (64): a multichannel
    /// output's sends only (cod4-sound.md 2).
    pub lfe: f32,
    pub center: f32,
    /// The speaker map a 2D voice plays through.
    pub speaker_map: Option<Arc<SpeakerMap>>,
}

impl Alias {
    pub fn looping(&self) -> bool {
        self.flags & FLAG_LOOPING != 0
    }

    pub fn master(&self) -> bool {
        self.flags & FLAG_MASTER != 0
    }

    pub fn slave(&self) -> bool {
        self.flags & FLAG_SLAVE != 0
    }

    pub fn streamed(&self) -> bool {
        (self.flags >> TYPE_SHIFT) & 3 == TYPE_STREAMED
    }

    /// The row of `channels.def` it plays on.
    pub fn channel(&self) -> usize {
        ((self.flags >> CHANNEL_SHIFT) & CHANNEL_MASK) as usize
    }

    /// The alias at `al` of zone `a`, its `,` curve read from `curves`;
    /// `None` with no file.
    pub fn of(a: &Assets, list: &str, al: &SoundAlias, curves: &Curves) -> Option<Alias> {
        let f = |o: usize| f32::from_le_bytes(al.raw[o..o + 4].try_into().unwrap());
        let i = |o: usize| i32::from_le_bytes(al.raw[o..o + 4].try_into().unwrap());
        let file = match al.file.as_ref()? {
            SoundFile::Loaded(id) => AliasFile::Loaded(
                loaded_name(&a.loaded_sounds[id.as_ref()?.index()].name).to_string(),
            ),
            SoundFile::Streamed { dir, name } => {
                let name = name.as_deref().filter(|n| !n.is_empty())?;
                AliasFile::Streamed(match dir.as_deref().filter(|d| !d.is_empty()) {
                    Some(d) => format!("{d}/{name}"),
                    None => name.to_string(),
                })
            }
        };
        let curve = al
            .falloff
            .and_then(|c| curves.resolve(&a.snd_curves[c.index()]));
        Some(Alias {
            name: al.name.clone().unwrap_or_else(|| list.to_string()),
            file,
            sequence: i(20),
            vol: (f(24), f(28)),
            pitch: (f(32), f(36)),
            dist: (f(40), f(44)),
            flags: i(48) as u32,
            slave_percentage: f(52),
            probability: f(56),
            start_delay_ms: i(68),
            curve,
            secondary: al.secondary.clone().filter(|s| !s.is_empty()),
            lfe: f(60),
            center: f(64),
            speaker_map: al.speaker_map.clone().map(Arc::new),
        })
    }
}

/// A loaded sound's name without the `,` that marks a reference to one
/// an earlier zone loaded (cod4-sound.md 3).
pub fn loaded_name(name: &str) -> &str {
    name.strip_prefix(',').unwrap_or(name)
}

/// One row of `channels.def`.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelDef {
    pub name: String,
    pub priority: i32,
    pub is3d: bool,
    /// One sound per channel per entity (the file's own word for it), the
    /// default; `unrestricted` lets them stack.
    pub restricted: bool,
    /// How many of the row's sounds play at once.
    pub max_voices: u8,
}

/// What a row without a limit, or with one out of range, gets (iw3mp.exe 0x5c6a32..0x5c6a76).
const MAX_VOICES: u8 = 53;

/// `soundaliases/channels.def`: `name, priority, is3d, restricted,
/// pausable, maxvoices`, `#` comments; a row's index is the alias
/// flags' channel.
pub fn parse_channels(text: &str) -> Vec<ChannelDef> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let cells: Vec<&str> = l.split(',').map(str::trim).collect();
            ChannelDef {
                name: cells[0].to_ascii_lowercase(),
                priority: cells.get(1).and_then(|c| c.parse().ok()).unwrap_or(0),
                is3d: cells.get(2).is_some_and(|c| c.eq_ignore_ascii_case("3d")),
                restricted: !cells
                    .get(3)
                    .is_some_and(|c| c.eq_ignore_ascii_case("unrestricted")),
                max_voices: cells
                    .get(5)
                    .and_then(|c| c.parse().ok())
                    .filter(|n| (1..MAX_VOICES).contains(n))
                    .unwrap_or(MAX_VOICES),
            }
        })
        .collect()
}

/// The falloff curves of the zones linked so far, by lowercased name.
#[derive(Default)]
pub struct Curves(HashMap<String, Vec<[f32; 2]>>);

/// The asset 1.7 links in place of a missing reference (cod4-sound.md 2.1).
const DEFAULT_CURVE: &str = "default";

impl Curves {
    /// Records zone `a`'s own curves; a later zone's name replaces an
    /// earlier one's.
    pub fn add(&mut self, a: &Assets) {
        for c in &a.snd_curves {
            if !c.name.starts_with(',') && c.knots.len() >= 2 {
                self.0.insert(c.name.to_ascii_lowercase(), c.knots.clone());
            }
        }
    }

    /// `c`'s knots; a `,name` reference takes the linked curve of that
    /// name, else `default` (cod4-sound.md 2.1).
    pub fn resolve(&self, c: &SndCurve) -> Option<Vec<[f32; 2]>> {
        match c.name.strip_prefix(',') {
            Some(name) => self
                .0
                .get(&name.to_ascii_lowercase())
                .or_else(|| self.0.get(DEFAULT_CURVE))
                .cloned(),
            None => (c.knots.len() >= 2).then(|| c.knots.clone()),
        }
    }
}

#[derive(Default)]
pub struct SoundSet {
    /// Lowercased list name to its rows; a later zone's list replaces an
    /// earlier one's.
    pub aliases: HashMap<String, Vec<Alias>>,
    /// Lowercased loaded-sound name to the sound holding its samples.
    pub loaded: HashMap<String, Arc<LoadedSound>>,
    pub channels: Vec<ChannelDef>,
    pub curves: Curves,
    /// Alias rows dropped for no file.
    pub skipped: usize,
}

impl SoundSet {
    /// Adds zone `a`'s alias lists and the loaded sounds that carry data.
    pub fn add(&mut self, a: &Assets) {
        self.curves.add(a);
        for list in &a.sounds {
            let rows: Vec<Alias> = list
                .aliases
                .iter()
                .filter_map(|al| {
                    let r = Alias::of(a, &list.name, al, &self.curves);
                    self.skipped += usize::from(r.is_none());
                    r
                })
                .collect();
            self.aliases.insert(list.name.to_ascii_lowercase(), rows);
        }
        for l in &a.loaded_sounds {
            if l.data.is_some() && !l.name.starts_with(',') {
                self.loaded
                    .insert(l.name.to_ascii_lowercase(), Arc::new(l.clone()));
            }
        }
        if let Some(r) = a
            .raw_files
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case("soundaliases/channels.def"))
        {
            self.channels = parse_channels(&vcod_common::text::latin1(&r.data));
        }
    }

    pub fn alias(&self, name: &str) -> Option<&[Alias]> {
        vcod_common::text::with_ascii_lowercase(name, |n| self.aliases.get(n)).map(Vec::as_slice)
    }

    /// The `.wav` bytes of loaded sound `name` (no leading `,`, any case).
    pub fn wav(&self, name: &str) -> Option<Result<Overlay>> {
        let l = vcod_common::text::with_ascii_lowercase(name, |n| self.loaded.get(n))?;
        Some(wav(l))
    }
}

/// `WAVE_FORMAT_PCM`, the `AILSOUNDINFO.format` of every stock loaded
/// sound that carries data (cod4-sound.md 3).
pub const FORMAT_PCM: u32 = 1;

/// A loaded sound as a RIFF `.wav` over the zone's own samples: the zone
/// keeps them bare, with an `AILSOUNDINFO` and no header.
pub fn wav(l: &LoadedSound) -> Result<Overlay> {
    let data = l.data.clone().unwrap_or_default();
    ensure!(
        l.format == FORMAT_PCM,
        "{}: format {} is not PCM",
        l.name,
        l.format
    );
    if !(l.bits == 8 || l.bits == 16) || !(1..=2).contains(&l.channels) || l.rate == 0 {
        bail!(
            "{}: {} bits, {} channels at {} Hz",
            l.name,
            l.bits,
            l.channels,
            l.rate
        );
    }
    let block = l.channels * l.bits / 8;
    let byte_rate = l.rate.checked_mul(block);
    let len = u32::try_from(data.len()).map(|n| n / block * block).ok();
    let (Some(byte_rate), Some(len), Some(riff)) =
        (byte_rate, len, len.and_then(|n| n.checked_add(36)))
    else {
        bail!(
            "{}: {} Hz or {} bytes past a wav header",
            l.name,
            l.rate,
            data.len()
        );
    };
    let mut out = Vec::with_capacity(44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff.to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(l.channels as u16).to_le_bytes());
    out.extend_from_slice(&l.rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&(block as u16).to_le_bytes());
    out.extend_from_slice(&(l.bits as u16).to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&len.to_le_bytes());
    Ok(Overlay {
        head: out,
        body: data,
        len: len as usize,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_def_rows_index_the_flags() {
        let text = "# c\nphysics,0,3d,unrestricted,pause,6\nauto,1,3d,unrestricted\nauto2d,1,2d,unrestricted\nlocal,7,2d\n";
        let c = parse_channels(text);
        assert_eq!(c.len(), 4);
        assert!(!c[2].restricted && c[3].restricted);
        assert_eq!(c[1].name, "auto");
        assert!(c[1].is3d && !c[2].is3d);
        assert_eq!(c[2].priority, 1);
    }

    #[test]
    fn a_byte_rate_past_u32_is_refused() {
        let l = LoadedSound {
            name: "x.wav".into(),
            format: 1,
            rate: u32::MAX,
            bits: 16,
            channels: 2,
            samples: 1,
            block_size: 4,
            data_len: 4,
            data: Some(Arc::new(vec![0; 4])),
        };
        assert!(wav(&l).is_err());
    }

    /// cod4-sound.md 2.1.
    #[test]
    fn a_comma_curve_takes_the_linked_curve_of_its_name() {
        use crate::assets::Id;
        use crate::assets::sound::SoundAliasList;
        let curve = |name: &str, knots: Vec<[f32; 2]>| SndCurve {
            name: name.into(),
            knots,
        };
        let row = |c: usize| SoundAlias {
            name: None,
            subtitle: None,
            secondary: None,
            chain: None,
            file: Some(SoundFile::Streamed {
                dir: None,
                name: Some("x.wav".into()),
            }),
            falloff: Some(Id::new(c)),
            speaker_map: None,
            raw: vec![0; 0x5C],
        };
        let default = vec![[0.0, 1.0], [0.25, 0.65], [1.0, 0.0]];
        let weapon1 = vec![[0.0, 1.0], [0.0415, 0.6839], [1.0, 0.0]];
        let common = Assets {
            snd_curves: vec![
                curve("default", default.clone()),
                curve("Weapon1", weapon1.clone()),
            ],
            ..Assets::default()
        };
        let map = Assets {
            snd_curves: vec![curve(",weapon1", vec![]), curve(",nowhere", vec![])],
            sounds: vec![SoundAliasList {
                name: "shot".into(),
                aliases: vec![row(0), row(1)],
            }],
            ..Assets::default()
        };
        let mut set = SoundSet::default();
        set.add(&common);
        set.add(&map);
        let rows = set.alias("shot").unwrap();
        assert_eq!(rows[0].curve.as_ref(), Some(&weapon1));
        assert_eq!(rows[1].curve.as_ref(), Some(&default));
    }

    #[test]
    fn a_pcm_sound_gets_a_header() {
        let l = LoadedSound {
            name: "x.wav".into(),
            format: 1,
            rate: 22050,
            bits: 16,
            channels: 1,
            samples: 2,
            block_size: 2,
            data_len: 5,
            data: Some(Arc::new(vec![1, 0, 2, 0, 3])),
        };
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        fs.overlay("sound/x.wav", wav(&l).unwrap());
        let w = fs.read("sound/x.wav").unwrap();
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(w.len(), 48);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 22050);
        assert_eq!(&w[44..], &[1, 0, 2, 0], "whole samples only");
        assert!(fs.read_limited("sound/x.wav", 47).is_none());
        assert!(fs.read_limited("sound/x.wav", 48).is_some());
        assert_eq!(fs.read_head("sound/x.wav", 46).unwrap(), &w[..46]);
        assert_eq!(fs.read_head("sound/x.wav", 99).unwrap(), w);
    }
}
