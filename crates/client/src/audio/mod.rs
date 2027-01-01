//! Client audio for every game, session and front end. CoD1 engine facts are in
//! docs/research/cod11-sound-system.md.

pub mod alias;
mod ambient;
pub mod bank;
pub mod blend;
pub mod cod2;
pub mod cues;
mod handle;
mod loops;
mod mix;
#[cfg(any(test, feature = "testing"))]
mod mock;
mod music;
pub mod spatial;
mod stream;
pub mod voices;

pub use loops::{LoopSounds, loop_origin, loop_sounds, missile_sounds};

use ambient::Ambient;
use loops::Loops;
pub use mix::MixCommand;
use music::{Music, SoundFade, Track};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::task::Poll;
use std::time::{Duration, Instant};
use vcod_common::asset_source::AssetSource;
use vcod_common::fguard;
use vcod_common::net::msg::EsField;

use glam::{Mat3, Vec3};
use kira::effect::reverb::{ReverbBuilder, ReverbHandle};
use kira::effect::volume_control::{VolumeControlBuilder, VolumeControlHandle};
use kira::sound::PlaybackState;
use kira::sound::streaming::StreamingSoundData;
use kira::track::MainTrackBuilder;
use kira::{AudioManager, AudioManagerSettings, Decibels, DefaultBackend, Mix, StartTime, Tween};

use crate::audio::alias::{AliasRow, AliasTable, Pick};
use crate::audio::bank::SoundBank;
use crate::audio::cues::{Cue, CueCtx, Source};
use crate::audio::handle::{Handle, Waiting, start_sound};
use crate::audio::spatial::{Listener, Miles};
use crate::audio::voices::{NewVoice, VoiceId, VoiceTable};
use crate::fx::registry::weapon_at;
use crate::fx::sim::{FxSound, Rng, TagPose};
use crate::play::shock::ShockMix;
use vcod_common::net::events::GameEvent;
use vcod_common::net::flags::{EF_NODRAW, ET_MISSILE};
use vcod_common::net::protocol::{CS_LAYOUT_V1, Cod1Wire};
use vcod_common::net::snapshot::Snapshot;
use vcod_common::pk3::Pk3Fs;
use vcod_common::weapon::WeaponDef;

/// Kira's per-track sound cap, a backstop: `VoiceTable` enforces retail's pools
/// (research doc, section 2).
const SOUND_CAPACITY: usize = 256;

/// Applied to every alias's random volume; `FUN_0044d5c0` @ `CoDMP.exe
/// 0x44d5c0` (research doc, section 3).
const VOLUME_SCALE: f32 = 0.8;

/// CoD2's master gain is `snd_volume` times this (`FLOAT_00326234`, Mac
/// `SND_Init` and `SND_Update`'s `g_snd` +0x24), which every voice's
/// volume multiplies (docs/research/cod2-sound.md 3).
const COD2_VOLUME_SCALE: f32 = 0.75;
/// The secondary aliases a CoD4 row's chain starts at most: the recursion
/// check's 10 links (`cmp [esp+0x10],0xa`, iw3mp.exe 0x5c3b66).
const MAX_SECONDARY_CHAIN: usize = 10;

/// CoD4 1.7's master gain is `snd_volume` times this, the double at iw3mp.exe
/// 0x70b0c8 that `SND_Init` (0x5c6ff0) and the master's update (0x5c4fa4)
/// multiply by (docs/research/cod4-sound.md 4).
pub(crate) const COD4_VOLUME_SCALE: f32 = 0.75;

/// The 0x3ff the cgame starts its shellshock sounds on (`0x3002f2d0`).
const SHOCK_ENTITY: u32 = 1023;

/// A CoD2 scope's heartbeat ([`AudioSystem::hold`]); retail plays it on the
/// client's own entity, which vcod's holds may already key.
pub const BREATH_ENTITY: u32 = 1022;

/// The shellshock room: one dark reverb on the main track stands in for every
/// Miles room but `generic` (CoDMP.exe 0x44f3c0, 0x44f430), its gain set so the
/// dry path stays at 1 (docs/research/cod11-shellshock.md, "Sound").
const ROOM_FEEDBACK: f64 = 0.85;
const ROOM_DAMPING: f64 = 0.9;

pub struct AudioOpts {
    pub enabled: bool,
    /// Master volume, linear 0..1.
    pub volume: f32,
    /// `mss_khz`'s mixer rate in Hz (`bank::mixer_rate`).
    pub rate: u32,
}

#[derive(Default, Clone, Copy, Debug)]
pub struct AudioStats {
    pub voices: usize,
    pub plays: u64,
    /// Cues whose alias is not in the table.
    pub misses: u64,
    /// 3D cues whose emitter was already past `dist_max` at start.
    pub culled: u64,
    /// Read or decode failures, once per file (the bank caches them). Only
    /// the tests read it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub decode_failures: u64,
    /// Sounds refused for lack of capacity: every pool slot was held by
    /// voices the newcomer may not steal, or kira itself refused.
    pub drops: u64,
    /// Voices ended early to make room (`FUN_0044c350`, research doc,
    /// section 2).
    pub steals: u64,
    pub step_ms: f32,
}

pub struct AudioSystem {
    /// The connection's `CS_SOUNDS` (`Cod1Wire::cs`), 1.1's until a
    /// gamestate names another.
    cs_sounds: usize,
    /// `None` when disabled or no device opened; cues still resolve, nothing
    /// starts.
    manager: Option<Mixer>,
    /// [`AudioOpts::enabled`]: `--no-audio` never looks for a device.
    wanted: bool,
    /// Whether the device still plays, and when to look for another.
    watch: DeviceWatch,
    /// Mixers open on the mock backend, and whether it has a device
    /// ([`Self::mock_mixer`]).
    #[cfg(any(test, feature = "testing"))]
    mock: Option<bool>,
    /// The main menu's looping sound, its music: the menu plays it once as
    /// it opens, so a new device starts it again.
    menu_loop: Option<String>,
    aliases_all: AliasTable,
    /// The game's sound rules, fixed when the session starts.
    profile: AudioProfile,
    /// `aliases_all` filtered by loadspec for the current map; empty before
    /// the first gamestate.
    aliases: AliasTable,
    /// `aliases_all` filtered for the name `menu`: CoDMP.exe's alias set 0,
    /// which `CL_InitUI` loads (0x418f10) and the UI's sounds play from
    /// (docs/research/cod11-front-end.md section 20).
    menu_aliases: AliasTable,
    /// The map `aliases` was filtered for.
    map: Option<String>,
    bank: SoundBank,
    table: VoiceTable,
    handles: HashMap<VoiceId, Handle>,
    listener: Listener,
    /// Entity whose playerState we ride. Its body is never drawn, so `step`
    /// pins its voices to the camera. `u32::MAX` before the first
    /// `set_listener`.
    ps_entity: u32,
    /// Lowercased alias name -> last picked row index, for the no-repeat
    /// rule (research doc, section 1e).
    last_pick: HashMap<String, usize>,
    /// Lowercased alias name -> each row's pick counter, United Offensive's
    /// no-repeat state, which its `lod` pick reads per admitted row.
    pick_counts: HashMap<String, Vec<u32>>,
    rng: Rng,
    master_volume: f32,
    stats: AudioStats,
    missed: HashSet<String>,
    ambient: Ambient,
    loops: Loops,
    /// What `snd_restart` needs to reopen a stream where it was, per
    /// streamed voice outside the menu set.
    resumable: HashMap<VoiceId, Resumable>,
    music: Music,
    /// When `step` last advanced the fades; they run on wall time.
    last_step: Option<Instant>,
    /// Aliases already warned about on the `loopSound` path, which retries
    /// every snapshot.
    warned_loops: HashSet<String>,
    /// The shellshock room's stand-in ([`ROOM_FEEDBACK`]) and its current
    /// wet level.
    reverb: Option<Room>,
    room_wet: f32,
    /// `shellshock_loop`'s voice and its picked volume, and the end cue's.
    shock_loop: Option<(VoiceId, f32)>,
    shock_end: Option<VoiceId>,
    /// The room's wet level and the channels' volumes by priority.
    room_levels: mix::Priorities<3, 1>,
    channel_levels: mix::Priorities<4, 33>,
    /// CoD2 subtitles of the rows started since the last
    /// [`Self::take_subtitles`]: the `subtitle.str` key and how long it
    /// shows, ms.
    subtitles: Vec<(String, i32)>,
    /// Each started voice's row, for the tests that follow a cue to the
    /// mixer ([`Self::mix`]).
    #[cfg(test)]
    rows: HashMap<VoiceId, AliasRow>,
}

/// How [`AudioSystem::reopen`] reloads the alias table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AliasSource {
    Cod1Csv,
    Cod2Csv,
    /// CoD4's: the search path has no csvs, so a reopen keeps the table.
    Zones,
}

/// What a new ambient configstring does to the track that plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AmbientRule {
    /// CoD1 and CoD2: they crossfade, and `ambientStop` stops nothing (cod11-sound-system.md 9,
    /// cod2-sound.md 7.3).
    Crossfade,
    /// CoD4: so do their secondaries, and `ambientStop` fades both (cod4-sound.md 4).
    CrossfadeBoth,
}

/// One game's sound rules, fixed when its session starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AudioProfile {
    pub(crate) aliases: AliasSource,
    pub(crate) volume_scale: f32,
    pub(crate) miles: Miles,
    /// CoD2's slave fade, which CoD4 keeps (docs/research/cod2-sound.md 5.1).
    pub(crate) slave_lerp: bool,
    /// CoD4: a secondary alias starts its own in turn (iw3mp.exe 0x5c3b5f;
    /// cod4-sound.md 4). Off, CoD2's: one secondary, refused when it names its
    /// own.
    pub(crate) chain_secondaries: bool,
    /// CoD4: a `null.wav` of a restricted row ends that row's voices on its entity
    /// (cod4-sound.md 3.1).
    pub(crate) silent_row_ends: bool,
    pub(crate) pools: voices::Pools,
    pub(crate) ambient: AmbientRule,
    /// United Offensive: `loopFireSound`, the sound blends and the `lod` pick.
    pub(crate) uo: bool,
}

impl AudioProfile {
    /// CoD 1.1 and 1.5.
    pub(crate) const COD1: AudioProfile = AudioProfile {
        aliases: AliasSource::Cod1Csv,
        volume_scale: VOLUME_SCALE,
        miles: Miles::Cod1,
        slave_lerp: false,
        chain_secondaries: false,
        silent_row_ends: false,
        pools: voices::Pools::Cod1,
        ambient: AmbientRule::Crossfade,
        uo: false,
    };

    /// United Offensive 1.51.
    pub(crate) const UO: AudioProfile = AudioProfile {
        uo: true,
        ..AudioProfile::COD1
    };

    /// CoD2 1.3.
    pub(crate) const COD2: AudioProfile = AudioProfile {
        aliases: AliasSource::Cod2Csv,
        volume_scale: COD2_VOLUME_SCALE,
        miles: Miles::Cod2,
        slave_lerp: true,
        pools: voices::Pools::Cod2,
        ..AudioProfile::COD1
    };

    /// The slave rules are CoD2's (docs/research/cod2-sound.md 5.1), the room
    /// CoD 1's stand-in.
    pub(crate) const COD4: AudioProfile = AudioProfile {
        aliases: AliasSource::Zones,
        volume_scale: COD4_VOLUME_SCALE,
        miles: Miles::Cod4,
        slave_lerp: true,
        chain_secondaries: true,
        silent_row_ends: true,
        pools: voices::Pools::Cod4,
        ambient: AmbientRule::CrossfadeBoth,
        ..AudioProfile::COD1
    };
}

/// `snd_slaveFadeTime`'s default, ms (Mac `SND_Init`, 0x4b496).
const SLAVE_FADE_MS: i32 = 500;
/// `cg_subtitleMinTime`'s default, 3 s (`CG_Init`, Mac 0x145214).
const SUBTITLE_MIN_MS: i32 = 3000;

/// A playing stream's start parameters, replayed by `restart`.
#[derive(Clone, Debug)]
struct Resumable {
    row: AliasRow,
    source: Source,
    volume: f32,
    pitch: f64,
    /// Where it started, in seconds; the position when no handle reports one.
    from_s: f64,
}

/// Silence from the device this long means it is gone: kira pushes a value
/// per device callback, some hundred a second.
const DEVICE_DEAD_MS: f32 = 3000.0;
const NO_DEVICE: &str = "No sound device opened. Plug a headset in or choose another output.";
const DEVICE_LOST: &str = "Sound device lost. Plug the headset in again or choose another output.";

/// The waits between two tries to open a device: doubled from the first up
/// to the last.
const RETRY_MS: (f32, f32) = (2000.0, 30_000.0);

/// [`AudioSystem::watch_device`]'s clock.
#[derive(Default)]
struct DeviceWatch {
    /// Since the device was last heard from or opened.
    silent_ms: f32,
    /// The wait before the next try; 0 while the device plays.
    retry_ms: f32,
}

impl DeviceWatch {
    /// The device is gone until [`Self::heard`]; whether that is news.
    fn lose(&mut self) -> bool {
        let news = self.retry_ms == 0.0;
        self.silent_ms = 0.0;
        self.retry_ms = fguard::clamp(self.retry_ms * 2.0, RETRY_MS.0, RETRY_MS.1);
        news
    }

    /// The device played; whether that is news.
    fn heard(&mut self) -> bool {
        std::mem::take(self).retry_ms > 0.0
    }

    /// `ms` more of silence; whether it is time to open a device.
    fn silent(&mut self, ms: f32) -> bool {
        self.silent_ms += ms;
        self.silent_ms
            >= match self.retry_ms {
                0.0 => DEVICE_DEAD_MS,
                wait => wait,
            }
    }
}

/// The shellshock room's effects on the main track.
type Room = (ReverbHandle, VolumeControlHandle);

/// The main track every mixer plays into, with the shellshock room's reverb
/// and its wet level.
fn main_track() -> (MainTrackBuilder, Room) {
    let mut main = MainTrackBuilder::new().sound_capacity(SOUND_CAPACITY);
    let room = (
        main.add_effect(
            ReverbBuilder::new()
                .feedback(ROOM_FEEDBACK)
                .damping(ROOM_DAMPING)
                .mix(Mix::DRY),
        ),
        main.add_effect(VolumeControlBuilder::new(Decibels::IDENTITY)),
    );
    (main, room)
}

/// The kira manager voices start on: the output device's, or under test
/// kira's mock backend, which renders only when [`AudioSystem::pump_mixer`]
/// runs it.
// one per AudioSystem; the mock variant exists only in the test build
#[cfg_attr(any(test, feature = "testing"), expect(clippy::large_enum_variant))]
enum Mixer {
    Device(AudioManager<DefaultBackend>),
    /// With the blocks rendered since the last [`Mixer::beat`].
    #[cfg(any(test, feature = "testing"))]
    Mock(AudioManager<kira::backend::mock::MockBackend>, usize),
}

impl Mixer {
    /// A mixer on the default output device.
    fn open() -> Result<(Mixer, Room), kira::backend::cpal::Error> {
        let (main, room) = main_track();
        let m = AudioManager::<DefaultBackend>::new(AudioManagerSettings {
            main_track_builder: main,
            ..Default::default()
        })?;
        Ok((Mixer::Device(m), room))
    }

    /// Whether the device asked for sound since the last call. kira's error
    /// queue does not tell: it also holds the errors kira got over by itself.
    fn beat(&mut self) -> bool {
        match self {
            Mixer::Device(m) => {
                let backend = m.backend_mut();
                std::iter::from_fn(|| backend.pop_cpu_usage()).count() > 0
            }
            #[cfg(any(test, feature = "testing"))]
            Mixer::Mock(_, blocks) => std::mem::take(blocks) > 0,
        }
    }

    fn play<D: kira::sound::SoundData>(
        &mut self,
        d: D,
    ) -> Result<D::Handle, kira::PlaySoundError<D::Error>> {
        match self {
            Mixer::Device(m) => m.play(d),
            #[cfg(any(test, feature = "testing"))]
            Mixer::Mock(m, _) => m.play(d),
        }
    }
}

impl AudioSystem {
    /// The system of the search path's game, CoD1's and CoD2's over its
    /// csvs; CoD4's aliases come with [`Self::set_cod4_aliases`].
    pub fn new(fs: &dyn AssetSource, opts: AudioOpts) -> AudioSystem {
        use vcod_common::game::Game;
        let (aliases, profile) = match fs.game() {
            Game::Cod1 => (AliasTable::load(fs), AudioProfile::COD1),
            Game::Cod2 => (cod2::load(fs), AudioProfile::COD2),
            Game::Cod4 => return Self::with_aliases(opts, AliasTable::default()),
        };
        Self::build(opts, aliases, profile)
    }

    /// CoD4's system over a table read off its zones; a session's own comes
    /// with [`Self::set_cod4_aliases`].
    pub fn with_aliases(opts: AudioOpts, aliases_all: AliasTable) -> AudioSystem {
        Self::build(opts, aliases_all, AudioProfile::COD4)
    }

    fn build(opts: AudioOpts, aliases_all: AliasTable, profile: AudioProfile) -> AudioSystem {
        let opened = opts.enabled.then(Mixer::open).and_then(|m| {
            m.inspect_err(|e| {
                log::warn!("audio: cannot open an output device ({e}); silent until one opens");
            })
            .ok()
        });
        let (manager, reverb) = opened.unzip();
        let mut table = VoiceTable::new();
        if profile.slave_lerp {
            table.use_slave_lerp();
        }
        table.use_pools(profile.pools);
        AudioSystem {
            profile,
            manager,
            wanted: opts.enabled,
            watch: DeviceWatch::default(),
            #[cfg(any(test, feature = "testing"))]
            mock: None,
            menu_loop: None,
            cs_sounds: CS_LAYOUT_V1.sounds(),
            menu_aliases: aliases_all.for_map("menu"),
            aliases_all,
            aliases: AliasTable::default(),
            map: None,
            bank: SoundBank::at_rate(opts.rate),
            table,
            handles: HashMap::new(),
            listener: Listener::default(),
            ps_entity: u32::MAX,
            last_pick: HashMap::new(),
            pick_counts: HashMap::new(),
            rng: Rng::new(0x5eed_a11a5),
            master_volume: fguard::clamp(opts.volume, 0.0, 1.0),
            stats: AudioStats::default(),
            missed: HashSet::new(),
            ambient: Ambient {
                pair: 1,
                ..Default::default()
            },
            loops: Loops::default(),
            resumable: HashMap::new(),
            music: Music {
                track: None,
                fade: SoundFade::FULL,
            },
            last_step: None,
            warned_loops: HashSet::new(),
            reverb,
            room_wet: 0.0,
            shock_loop: None,
            shock_end: None,
            room_levels: mix::Priorities::new(0.0),
            channel_levels: mix::Priorities::new(1.0),
            subtitles: Vec::new(),
            #[cfg(test)]
            rows: HashMap::new(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.manager.is_some()
    }

    /// `mss_volume`, linear 0..1; live voices pick it up on their next step.
    pub fn set_master_volume(&mut self, v: f32) {
        self.master_volume = fguard::clamp(v, 0.0, 1.0);
    }

    /// A mixer on a device of its own; `None` when none opens or none is
    /// wanted.
    fn open_mixer(&self) -> Option<(Mixer, Room)> {
        #[cfg(any(test, feature = "testing"))]
        if let Some(there) = self.mock {
            return there.then(|| self.open_mock());
        }
        if !self.wanted {
            return None;
        }
        Mixer::open()
            .inspect_err(|e| log::debug!("audio: no output device: {e}"))
            .ok()
    }

    /// Once a frame in every mode, `ms` after the last: opens a lost or missing device again,
    /// its streams going on as over a `snd_restart`; kira does not once it found none. Returns
    /// a new loss no device takes over, the one at the start included, for the player.
    pub fn watch_device(&mut self, fs: &dyn AssetSource, ms: f32) -> Option<&'static str> {
        if !self.wanted {
            return None;
        }
        // Only a start that found no device has neither a mixer nor a try to wait for.
        if self.manager.is_none() && self.watch.retry_ms == 0.0 {
            self.watch.lose();
            return Some(NO_DEVICE);
        }
        if self.manager.as_mut().is_some_and(Mixer::beat) {
            if self.watch.heard() {
                crate::console::log::print("audio: output device open again");
            }
            return None;
        }
        if !self.watch.silent(ms) {
            return None;
        }
        let lost = self.watch.lose();
        let Some(mixer) = self.open_mixer() else {
            // `step` ends the voices: nothing plays them out.
            self.manager = None;
            self.reverb = None;
            return lost.then_some(DEVICE_LOST);
        };
        if lost {
            crate::console::log::print("audio: output device lost");
        }
        let menu = self.menu_loop.take().filter(|_| !self.in_game());
        self.restart_on(fs, self.bank.rate, Some(mixer));
        if let Some(alias) = menu {
            self.play_menu(fs, &alias);
        }
        None
    }

    /// `snd_restart` at `rate` (research doc, section 10): streams reopen at
    /// their position, everything else stops, and the master fade is back at
    /// full. A device that does not open again leaves the old mixer up.
    pub fn restart(&mut self, fs: &dyn AssetSource, rate: u32) {
        self.music.fade = SoundFade::FULL;
        let mixer = self.open_mixer();
        self.restart_on(fs, rate, mixer);
    }

    /// [`Self::restart`] past the master fade.
    fn restart_on(&mut self, fs: &dyn AssetSource, rate: u32, mixer: Option<(Mixer, Room)>) {
        let ambient = self.ambient.asked.clone();
        // `SND_Save` (CoD2 Mac 0x4d36a) and 1.1's (0x4510f0) write both.
        let levels = (self.room_levels.clone(), self.channel_levels.clone());
        let loops = self.owner_started();
        let music = self.music.track;
        let mut saved: Vec<(VoiceId, Resumable)> = self
            .table
            .ids()
            .into_iter()
            .filter(|id| {
                self.in_game() && !self.ambient.ramps.contains_key(id) && !loops.contains(id)
            })
            .filter_map(|id| {
                let mut r = self.resumable.get(&id)?.clone();
                match self.handles.get(&id) {
                    Some(h) if h.state() == PlaybackState::Stopped => return None,
                    Some(h) => r.from_s = h.position(),
                    None => {}
                }
                r.volume = self.table.volume(id)?;
                Some((id, r))
            })
            .collect();
        // Retail's save and restore walk the slots in order.
        saved.sort_by_key(|(id, _)| *id);
        // The room is dry after the stop, as a new mixer's is.
        self.stop_all();
        (self.room_levels, self.channel_levels) = levels;
        if let Some((mixer, room)) = mixer {
            self.manager = Some(mixer);
            self.reverb = Some(room);
        }
        self.bank = SoundBank::at_rate(rate);
        if let Some((key, alias)) = ambient {
            self.crossfade_ambient(fs, &key, alias.as_deref(), 0);
        }
        for (old, r) in saved {
            let new = self.start_row(fs, r, 0.0);
            if let Some(m) = music.filter(|m| m.id == old) {
                self.music.track = new.map(|id| Track { id, ..m });
            }
        }
    }

    /// A game is up: the map set is a level's, not the main menu's.
    fn in_game(&self) -> bool {
        self.map.as_deref().is_some_and(|m| m != "menu")
    }

    /// Where the connection's sound aliases sit, which United Offensive
    /// moved (docs/research/coduo-diff.md, section 7).
    pub fn set_protocol(&mut self, p: &vcod_common::net::protocol::Cod1Wire) {
        self.cs_sounds = p.cs.sounds();
        debug_assert_eq!(self.profile.aliases, AliasSource::Cod1Csv);
        self.profile = match p.is_uo() {
            true => AudioProfile::UO,
            false => AudioProfile::COD1,
        };
    }

    /// New map: refilters the aliases by loadspec and drops everything keyed to
    /// the old table. The front end's map is `menu`.
    pub fn on_gamestate(&mut self, map: &str) {
        self.aliases = match self.profile.uo {
            true => self.aliases_all.for_uo_map(map),
            false => self.aliases_all.for_map(map),
        };
        self.map = Some(map.to_string());
        self.stop_all();
        // The cgame's first snapshot (cod11-sound-system.md 10).
        self.music.fade = SoundFade::FULL;
        self.last_pick.clear();
        self.pick_counts.clear();
        self.subtitles.clear();
    }

    /// Reads how long the level's sounds are, so that the first play of one waits for no disk.
    /// CoD4 needs none of it: its loaded sounds are in memory.
    pub fn prewarm(&mut self, fs: &Pk3Fs) {
        let rows = self.aliases.rows.values().flatten();
        let loaded = rows.filter(|r| !r.streamed).map(|r| r.file.as_str());
        self.bank.measure(fs, loaded);
    }

    /// `S_StopAllSounds` (0x44fa40; `CG_MapRestart`'s syscall 0xd3) with 0, CoD2's and CoD4's
    /// `SND_StopSounds` (Mac 0x4ca92, `iw3mp.exe` 0x5c6220). The caller restarts the ambient from
    /// its configstring; a loop restarts with the next snapshot.
    pub fn stop_all(&mut self) {
        self.stop_voices();
        self.room_levels = mix::Priorities::new(0.0);
        self.set_room_wet(0.0);
    }

    /// [`Self::stop_all`] with 1, which keeps the room, and the cgame that starts over.
    pub fn stop_for_vid_restart(&mut self) {
        self.stop_voices();
        self.music.fade = SoundFade::FULL;
    }

    fn stop_voices(&mut self) {
        // The table too, so a sound started this frame meets clean pools.
        self.table.clear();
        // A dropped kira handle keeps playing.
        for (_, mut h) in self.handles.drain() {
            h.stop();
        }
        self.ambient.clear();
        self.loops.clear();
        self.music.clear();
        self.menu_loop = None;
        self.resumable.clear();
        self.shock_loop = None;
        self.shock_end = None;
        self.channel_levels = mix::Priorities::new(1.0);
        self.table.set_channel_volumes([1.0; 33]);
        self.stats.voices = 0;
    }

    /// The room's wet level over a dry path held at 1: kira's mix crossfades
    /// `sqrt(1 - m)` dry against `sqrt(m)` wet, so `m = w^2 / (1 + w^2)`
    /// under a gain of `sqrt(1 + w^2)`.
    fn set_room_wet(&mut self, wet: f32) {
        if wet == self.room_wet {
            return;
        }
        self.room_wet = wet;
        if let Some((reverb, gain)) = &mut self.reverb {
            let w2 = wet * wet;
            let tween = Tween {
                duration: Duration::from_millis(30),
                ..Default::default()
            };
            reverb.set_mix(Mix(w2 / (1.0 + w2)), tween);
            gain.set_volume(Decibels(10.0 * (1.0 + w2).log10()), tween);
        }
    }

    /// A frame of the shellshock's sound half (`play::shock::ShockSound`):
    /// the channel mix, the room, `shellshock_loop` blended toward its
    /// silent twin while the blend lasts, and the end or abort cue.
    pub fn set_shellshock(&mut self, fs: &dyn AssetSource, s: &crate::play::shock::ShockSound) {
        self.shock_sound(
            fs,
            &s.mix,
            s.loop_blend.map(|b| ("shellshock_loop", b)),
            s.cue,
            "shellshock_end_abort",
        );
    }

    /// A frame of a CoD4 shellshock's sound half: the record's loop, end and
    /// abort aliases and its room's levels. The abort alias plays in the end's
    /// place.
    pub fn set_cod4_shellshock(
        &mut self,
        fs: &dyn AssetSource,
        s: &crate::play::cod4_shock::Sound,
    ) {
        self.shock_sound(
            fs,
            &s.mix,
            s.loop_blend.as_ref().map(|(a, _, b)| (a.as_str(), *b)),
            s.cue.as_ref().map(|(a, ms)| (a.as_str(), *ms)),
            "",
        );
    }

    /// The shellshock mix: its priorities (`CG_UpdateShellShock`, CoD2 Mac 0x1d7528; CoD4
    /// `iw3mp.exe` 0x44cbc0), the `loop` alias at `1 - blend` of its volume while `Some`, and a
    /// one-shot `cue` (`abort`, the end's abort, stops the end).
    fn shock_sound(
        &mut self,
        fs: &dyn AssetSource,
        mix: &ShockMix,
        looping: Option<(&str, f32)>,
        cue: Option<(&str, i32)>,
        abort: &str,
    ) {
        match mix {
            ShockMix::Hold {
                volumes,
                room,
                wet,
                fade_ms,
            } => {
                let dry = room.eq_ignore_ascii_case("generic");
                let wet = if dry { 0.0 } else { *wet };
                self.room_levels.set(mix::SHOCK_ROOM, [wet], *fade_ms);
                self.channel_levels
                    .set(mix::SHOCK_VOLUMES, *volumes, *fade_ms);
            }
            ShockMix::Release { fade_ms } => {
                self.room_levels.deactivate(mix::SHOCK_ROOM, *fade_ms);
                self.channel_levels.deactivate(mix::SHOCK_VOLUMES, *fade_ms);
            }
        }
        let shock_cue = |alias: &str, pos: Vec3| Cue::on(alias, SHOCK_ENTITY, pos);
        match looping {
            Some((alias, blend)) => {
                let live = self
                    .shock_loop
                    .filter(|(id, _)| self.table.looping(*id).is_some());
                let started = live.or_else(|| {
                    let id = self.play(fs, shock_cue(alias, self.listener.pos))?;
                    Some((id, self.table.volume(id)?))
                });
                // The silent twin's volume is 0: the blend scales the row's.
                if let Some((id, base)) = started {
                    self.table.set_volume(id, base * (1.0 - blend));
                }
                self.shock_loop = started;
            }
            None => {
                if let Some((id, _)) = self.shock_loop.take() {
                    self.stop_voice(id);
                }
            }
        }
        match cue {
            // `null.wav` on the end's channel and entity replaces it.
            Some((alias, _)) if alias == abort => {
                if let Some(id) = self.shock_end.take() {
                    self.stop_voice(id);
                }
            }
            Some((alias, ms)) => {
                if let Some(id) = self.shock_end.take() {
                    self.stop_voice(id);
                }
                let cue = shock_cue(alias, self.listener.pos);
                crate::frame_digest::cue(&cue);
                // Starts as far in as the frame came late (syscall 0xc2's last argument).
                let from_s = ms.max(0) as f32 / 1000.0;
                self.shock_end = self
                    .pick_row(&cue, false)
                    .and_then(|row| self.start_picked(fs, row, cue, true, from_s));
            }
            None => {}
        }
    }

    /// A download reopened the search path: reloads the aliases, drops every
    /// decoded sound and redoes the current map's `on_gamestate`. A CoD4 zone
    /// table stays.
    pub fn reopen(&mut self, fs: &dyn AssetSource) {
        self.aliases_all = match self.profile.aliases {
            AliasSource::Cod1Csv => AliasTable::load(fs),
            AliasSource::Cod2Csv => cod2::load(fs),
            AliasSource::Zones => std::mem::take(&mut self.aliases_all),
        };
        self.start_over();
    }

    /// The table comes with a new search path, so every decoded sound goes.
    pub fn set_cod4_aliases(&mut self, table: AliasTable) {
        debug_assert_eq!(self.profile.aliases, AliasSource::Zones);
        self.aliases_all = table;
        self.start_over();
    }

    /// Drops all that came off the last search path but `aliases_all`, the new one's already.
    fn start_over(&mut self) {
        self.menu_aliases = self.aliases_all.for_map("menu");
        self.bank = SoundBank::at_rate(self.bank.rate);
        self.missed.clear();
        self.warned_loops.clear();
        match self.map.clone() {
            Some(map) => self.on_gamestate(&map),
            None => self.aliases = self.aliases_all.for_map(""),
        }
    }

    /// Whether the zones' table holds `alias`, whatever the map: what
    /// CoD4's impact sound handles look up (cod4-gsc.md 3.6.7).
    pub fn has_alias(&self, alias: &str) -> bool {
        self.aliases_all.get(alias).is_some()
    }

    pub fn set_listener(
        &mut self,
        pos: Vec3,
        forward: Vec3,
        right: Vec3,
        up: Vec3,
        ps_entity: u32,
    ) {
        self.listener = Listener {
            pos,
            forward,
            right,
            up,
        };
        self.ps_entity = ps_entity;
    }

    pub fn on_game_event(
        &mut self,
        fs: &dyn AssetSource,
        ev: &GameEvent,
        (configstrings, weapons): (&[String], &[Option<WeaponDef>]),
        muzzles: &HashMap<u32, TagPose>,
        shot_fallbacks: &HashMap<u32, Vec3>,
    ) {
        self.start_fire_loop(ev, weapons);
        let cues = {
            let ctx = CueCtx {
                configstrings,
                sounds: self.cs_sounds,
                weapons,
                muzzles,
                shot_fallbacks,
                listener_pos: self.listener.pos,
                ps_entity: self.ps_entity,
                uo: self.profile.uo,
            };
            cues::resolve(ev, &ctx)
        };
        for c in cues {
            self.play(fs, c);
        }
    }

    /// Starts a sound vcod builds itself on the main track (CoD4 voice
    /// chat's talker streams, `crate::voice`); nothing without a device.
    pub fn play_custom<D: kira::sound::SoundData>(&mut self, d: D) -> Option<D::Handle> {
        self.manager.as_mut()?.play(d).ok()
    }

    /// A playing voice's expected ms left, what `SND_PlaySoundAlias`
    /// returns at the start; `None` for a stream or a voice gone.
    pub fn voice_ms(&self, id: VoiceId) -> Option<i32> {
        self.table.duration_ms(id)
    }

    /// The listener distance United Offensive's pick weighs `lod` by: -1 for
    /// an emitter at the origin (`CoDUOMP.exe` 0x438300).
    fn lod_distance(&self, source: Source) -> f32 {
        let pos = source.pos();
        if pos == Vec3::ZERO {
            -1.0
        } else {
            pos.distance(self.listener.pos)
        }
    }

    /// `None` for an unknown alias (a miss) and for a `null.wav` row (not a
    /// miss).
    fn pick_row(&mut self, cue: &Cue, menu: bool) -> Option<AliasRow> {
        let roll = self.rng.next_f32();
        let key = cue.alias.to_ascii_lowercase();
        let last = self.last_pick.get(&key).copied();
        let dist = self.lod_distance(cue.source);
        let set = if menu {
            &self.menu_aliases
        } else {
            &self.aliases
        };
        // United Offensive's pick weighs only the rows whose `lod` admits
        // the emitter's distance (syscall 0xc4).
        let (pick, index) = match self.profile.uo && !menu {
            true => {
                let counts = self.pick_counts.entry(key.clone()).or_default();
                (set.pick_lod(&cue.alias, roll, counts, dist), None)
            }
            false => set.pick(&cue.alias, roll, last),
        };
        let row = match pick {
            Pick::Row(r) => Some(r.clone()),
            Pick::Silent(r) => {
                let silent = r.filter(|_| self.profile.silent_row_ends);
                if let Some((row, dist_max)) = silent.map(|r| (r.channel, r.dist.1))
                    && !(row.spatial && cue.source.pos().distance(self.listener.pos) > dist_max)
                {
                    for id in self.table.ended_by(&cue.source, row) {
                        self.stop_voice(id);
                    }
                }
                None
            }
            Pick::Unknown => {
                self.stats.misses += 1;
                if self.missed.insert(key) {
                    log::debug!("audio: unknown sound alias {:?}", cue.alias);
                }
                return None;
            }
        };
        if let Some(i) = index {
            self.last_pick.insert(key, i);
        }
        row
    }

    /// Starts `cue`. A disabled system still resolves and allocates the voice
    /// (counters and loop bookkeeping are table state); `step` reaps the
    /// handleless voice next frame.
    pub fn play(&mut self, fs: &dyn AssetSource, cue: Cue) -> Option<VoiceId> {
        self.play_pair(fs, cue, false, false)
    }

    /// `SND_PlaySoundAliasAsMaster` (CoD4's `EV_SOUND_ALIAS_AS_MASTER`,
    /// cod4-sound.md 4): the voices duck the slaves whatever their rows say.
    pub fn play_as_master(&mut self, fs: &dyn AssetSource, cue: Cue) -> Option<VoiceId> {
        self.play_pair(fs, cue, false, true)
    }

    /// `SND_StopSoundsOnEnt` (CoD4's `EV_STOPSOUNDS`, cod4-sound.md 4). A loop
    /// the entity still asks for starts again on the next refresh. Returns how
    /// many it stopped.
    pub fn stop_entity(&mut self, num: u32) -> usize {
        let ids: Vec<VoiceId> = self
            .table
            .ids()
            .into_iter()
            .filter(|&id| self.table.entity(id) == Some(num))
            .collect();
        for &id in &ids {
            self.stop_voice(id);
        }
        ids.len()
    }

    /// A `Sound` emitter inside an effect is a world-point cue.
    pub fn play_fx(&mut self, fs: &dyn AssetSource, sounds: Vec<FxSound>) {
        for s in sounds {
            self.play(
                fs,
                Cue {
                    alias: s.alias,
                    source: Source::Point(s.pos),
                    delay_s: s.delay_s,
                },
            );
        }
    }

    /// The rows one play of `cue` starts, in the order they start: the picked one and those of its
    /// secondary aliases. `menu` picks from the menu set. The flag marks the cue's own row.
    fn pick_chain(&mut self, cue: Cue, menu: bool) -> Vec<(AliasRow, Cue, bool)> {
        let Some(row) = self.pick_row(&cue, menu) else {
            return Vec::new();
        };
        // Its secondary plays from the same place: CoD2 refuses one with its own
        // (cod2-sound.md 3), CoD4 goes down the chain (0x5c3b5f, cod4-sound.md 4).
        let chained = self.profile.chain_secondaries;
        let mut rows = vec![(row, cue, true)];
        while let Some((last, cue, _)) = rows.last()
            && let Some(second) = last.secondary.clone()
        {
            let sub = Cue {
                alias: second,
                ..cue.clone()
            };
            let set = match menu {
                true => &self.menu_aliases,
                false => &self.aliases,
            };
            // Passed over rather than counted as a miss every frame of a loop.
            if set.get(&sub.alias).is_none() {
                break;
            }
            let Some(r) = self.pick_row(&sub, menu) else {
                break;
            };
            if chained {
                let seen = |(x, ..): &(AliasRow, Cue, bool)| x.name.eq_ignore_ascii_case(&r.name);
                if rows.iter().any(seen) || rows.len() > MAX_SECONDARY_CHAIN {
                    log::debug!("audio: secondary aliases loop at {:?}", r.name);
                    break;
                }
            } else if r.secondary.is_some() {
                log::debug!("audio: secondary alias {:?} has its own", r.name);
                break;
            }
            rows.push((r, sub, false));
        }
        // CoD4's primary starts first (0x5c3a5e, then 0x5c3bdb), so a secondary on its own
        // restricted row ends it. CoD2's starts last.
        if !chained {
            rows.rotate_left(1);
        }
        rows
    }

    /// Starts `cue`'s row and those of its secondary aliases. `menu` picks from the menu set;
    /// `master` makes each of them a master.
    fn play_pair(
        &mut self,
        fs: &dyn AssetSource,
        cue: Cue,
        menu: bool,
        master: bool,
    ) -> Option<VoiceId> {
        crate::frame_digest::cue(&cue);
        let emitter = cue.source.pos();
        // A NaN origin passes every distance test, and a NaN pan poisons
        // kira's mix for good.
        if !emitter.is_finite() {
            log::debug!("audio: {:?} at a non-finite position {emitter}", cue.alias);
            self.stats.culled += 1;
            return None;
        }
        let mut started = None;
        for (mut row, cue, primary) in self.pick_chain(cue, menu) {
            if master {
                row.master_slave = alias::MasterSlave::Master;
            }
            // In a game the end-of-frame reaper (syscall 0xd2, 0x44e600) ends a
            // loop nobody refreshes, so a menu's looping music stops at once.
            if menu && primary && row.looping {
                if self.in_game() {
                    continue;
                }
                self.menu_loop = Some(cue.alias.clone());
            }
            let subtitle = row.subtitle.clone();
            let id = self.start_picked(fs, row, cue, true, 0.0);
            if !primary {
                continue;
            }
            started = id;
            // `CG_PlaySoundAliasByName` (Mac 0x144474) prints the subtitle for
            // `cg_subtitleMinTime` or the sound's length, whichever is longer.
            if let Some((key, id)) = subtitle.filter(|_| !menu).zip(id) {
                let ms = self.table.duration_ms(id).unwrap_or(0);
                self.subtitles.push((key, ms.max(SUBTITLE_MIN_MS)));
            }
        }
        started
    }

    /// The subtitles of the CoD2 rows started since the last call, oldest
    /// first: the `subtitle.str` key and the ms it shows
    /// (`CL_SubtitlePrint`, Mac 0x17ab76).
    pub fn take_subtitles(&mut self) -> Vec<(String, i32)> {
        std::mem::take(&mut self.subtitles)
    }

    /// [`Self::play_pair`] past the pick: the volume and pitch drawn, the start-time cull, then
    /// [`Self::start_row`] after the cue's delay and a CoD2 row's `startdelay`, `from_s` seconds
    /// in. `count_cull` is false for a loop, which retries every snapshot.
    fn start_picked(
        &mut self,
        fs: &dyn AssetSource,
        row: AliasRow,
        cue: Cue,
        count_cull: bool,
        from_s: f32,
    ) -> Option<VoiceId> {
        let emitter = cue.source.pos();
        // Sampled before the device check so the rng path is device
        // independent.
        let volume = self.rng.range(row.vol.0, row.vol.1) * self.profile.volume_scale;
        let pitch = self.rng.range(row.pitch.0, row.pitch.1) as f64;
        let row_delay_s = row.start_delay_ms as f32 / 1000.0;
        // Start-time cull, `FUN_0044d670` @ `CoDMP.exe 0x44d670` (research
        // doc, section 3). There is no later cull.
        if row.channel.spatial && emitter.distance(self.listener.pos) > row.dist.1 {
            if count_cull {
                self.stats.culled += 1;
            }
            return None;
        }
        self.start_row(
            fs,
            Resumable {
                row,
                source: cue.source,
                volume,
                pitch,
                from_s: f64::from(from_s),
            },
            cue.delay_s + row_delay_s,
        )
    }

    /// Admits and starts a picked row after the cull, `r.from_s` seconds in.
    /// Every streamed voice gets a `resumable` entry, kept on a silent
    /// system too.
    fn start_row(&mut self, fs: &dyn AssetSource, r: Resumable, delay_s: f32) -> Option<VoiceId> {
        let Resumable {
            ref row,
            source,
            volume,
            pitch,
            from_s,
        } = r;
        // Looked up before admission, so a missing file never steals a pool slot; the length
        // feeds the steal tiebreak. A stream's is known once it is open.
        let length = match row.streamed {
            true => None,
            // The bank already counted and warned about a failure.
            false => self.bank.load(fs, &row.file)?.length,
        };
        // At its pitch: the samples over the rate just set (1.1 0x44cb90, CoD2 Mac 0x57806), and
        // 0 for a loop (1.1 0x44ce7a, CoD2MP_s.exe 0x4b6d99, 0x4b70b0, 0x4b73e6).
        let at_pitch = |secs: f64| {
            let d = Duration::try_from_secs_f64(secs / handle::playback_rate(pitch)).ok();
            d.and_then(|d| u32::try_from(d.as_millis()).ok())
        };
        let duration_ms = match row.looping {
            true => Some(0),
            false => length.and_then(|d| at_pitch(d.as_secs_f64())),
        };
        let Some(admitted) = self.table.add(
            NewVoice {
                source,
                channel: row.channel,
                volume,
                dist: row.dist,
                curve: row.curve.clone(),
                master_slave: row.master_slave,
                looping: row.looping,
                streamed: row.streamed,
                duration_ms,
                protected: matches!(
                    source,
                    Source::Entity { num, .. }
                        if num == cues::MUSIC_ENTITY || cues::AMBIENT_SLOTS.contains(&num)
                ),
                row: (row.name.clone(), row.file.clone()),
            },
            &self.listener,
            |id| {
                self.handles
                    .get(&id)
                    .is_some_and(|h| h.state() == PlaybackState::Stopped)
            },
        ) else {
            // Its row is at its limit, or every slot was held by voices this sound
            // may not steal; retail's allocator comes up empty in the same case.
            self.stats.drops += 1;
            return None;
        };
        let id = admitted.id;
        self.stats.steals += u64::from(admitted.stolen.is_some());
        // Replacement and stealing already removed the victims from the
        // table; only their kira handles remain.
        for r in admitted.replaced.iter().chain(&admitted.stolen) {
            if let Some(mut h) = self.handles.remove(r) {
                h.stop();
            }
        }
        // `from_secs_f32` panics on a negative or NaN delay, and effect files
        // can carry one.
        let start = match Duration::try_from_secs_f32(delay_s) {
            Ok(d) if !d.is_zero() => StartTime::Delayed(d),
            _ => StartTime::Immediate,
        };

        // No device: the voice stays in the table and `step` reaps it next
        // frame.
        if row.streamed {
            self.resumable.insert(id, r.clone());
        }
        #[cfg(test)]
        self.rows.insert(id, row.clone());
        if self.manager.is_none() {
            return Some(id);
        }
        if !row.streamed {
            let waiting = Waiting {
                file: row.file.clone(),
                pitch,
                start,
                from_s,
                looping: row.looping,
            };
            self.handles.insert(id, Handle::Waiting(waiting));
            return self.start_waiting(id).then_some(id);
        }
        // The bank already counted and warned about a failure, here too.
        let decoder = self.bank.open_stream(fs, &row.file);
        let stereo = decoder.as_ref().is_some_and(|d| d.stereo());
        self.table.set_stereo(id, stereo);
        let length = decoder.as_ref().and_then(|d| at_pitch(d.secs()));
        if let Some(ms) = length.filter(|_| !row.looping) {
            self.table.set_duration(id, ms);
        }
        let sides = self.first_sides(id);
        let started = decoder.zip(self.manager.as_mut()).map(|(decoder, m)| {
            let data = StreamingSoundData::from_decoder(decoder);
            start_sound!(m, data, Stream, sides, pitch, start, from_s, row.looping)
        });
        self.keep_started(id, started).then_some(id)
    }

    /// The gains a voice's first audio chunk plays at.
    fn first_sides(&self, id: VoiceId) -> (f32, f32) {
        self.table
            .update_one(id, &self.listener, self.master())
            // Unreachable; silence if it ever is.
            .map_or((0.0, 0.0), |u| self.profile.miles.sides(&u))
    }

    /// Puts a voice whose file is decoded by now on the mixer, where it stands; one whose file
    /// still decodes waits on. `false` ends one that cannot play.
    fn start_waiting(&mut self, id: VoiceId) -> bool {
        let Some(Handle::Waiting(w)) = self.handles.get(&id) else {
            return true;
        };
        let Poll::Ready(file) = self.bank.decoded(&w.file) else {
            return true;
        };
        self.table.set_stereo(id, file.is_some_and(|d| d.stereo));
        let data = file.map(|d| d.data.clone());
        let sides = self.first_sides(id);
        let started = data.zip(self.manager.as_mut()).map(|(data, m)| {
            start_sound!(
                m, data, Static, sides, w.pitch, w.start, w.from_s, w.looping
            )
        });
        self.keep_started(id, started)
    }

    /// Keeps the handle a voice started with, or drops the voice; `None` is a file that does not
    /// decode. Whether it plays.
    fn keep_started(&mut self, id: VoiceId, started: Option<Result<Handle, String>>) -> bool {
        match started {
            Some(Ok(h)) => {
                self.handles.insert(id, h);
                self.stats.plays += 1;
                return true;
            }
            Some(Err(e)) => {
                log::debug!("audio: voice {id}: {e}");
                self.stats.drops += 1;
            }
            None => {}
        }
        self.stop_voice(id);
        false
    }

    /// CoD4 (cod4-sound.md 4): once a frame, a looping voice nothing refreshed
    /// stops, so a looping row a one-shot path started plays a frame. Returns
    /// how many it stopped.
    pub fn reap_loops(&mut self) -> usize {
        let mut kept = self.owner_started();
        kept.extend(self.ambient.ramps.keys());
        kept.extend(self.music.track.as_ref().map(|m| m.id));
        kept.extend(self.shock_end);
        let gone: Vec<VoiceId> = self
            .table
            .ids()
            .into_iter()
            .filter(|&id| self.table.looping(id) == Some(true) && !kept.contains(&id))
            .collect();
        for &id in &gone {
            log::debug!("audio: looping voice {id:?} not refreshed; stopped");
            self.stop_voice(id);
        }
        gone.len()
    }

    /// Ends a voice [`Self::play`] started (CoD4's `stopLocalSound`).
    pub fn stop_voice(&mut self, id: VoiceId) {
        self.table.remove(id);
        self.resumable.remove(&id);
        if let Some(mut h) = self.handles.remove(&id) {
            h.stop();
        }
    }

    /// `volumes` reads a shellshock record's, `None` for one nothing loaded, whose zeros silence
    /// every channel (cod2-sound.md 7.13).
    pub fn mix_command(
        &mut self,
        fs: &dyn AssetSource,
        cmd: MixCommand,
        volumes: impl FnOnce(usize) -> Option<alias::ChannelVolumes>,
    ) {
        match cmd {
            MixCommand::Reverb { prio, wet, fade_ms } => {
                self.room_levels.set(prio, [wet], fade_ms);
            }
            MixCommand::ReverbOff { prio, fade_ms } => self.room_levels.deactivate(prio, fade_ms),
            MixCommand::Volumes {
                prio,
                shock,
                fade_ms,
            } => {
                let to = volumes(shock).unwrap_or([0.0; 33]);
                self.channel_levels.set(prio, to, fade_ms);
            }
            MixCommand::VolumesOff { prio, fade_ms } => {
                self.channel_levels.deactivate(prio, fade_ms);
            }
            MixCommand::Music(alias) => self.music_play(fs, &alias),
            MixCommand::MusicStop(ms) => self.music_stop(ms),
            MixCommand::Fade(volume, ms) => self.sound_fade(volume, ms),
        }
    }

    /// The held breath's volumes, once a frame while a view weapon is up; `None` with none held,
    /// which also ends a script's at that priority.
    pub fn breath_volumes(&mut self, volumes: Option<alias::ChannelVolumes>) {
        match volumes {
            Some(v) => self.channel_levels.set(mix::BREATH_VOLUMES, v, 0),
            None => self.channel_levels.deactivate(mix::BREATH_VOLUMES, 0),
        }
    }

    /// Whether the menu set has `alias` (UI syscall 0x26).
    pub fn has_menu_alias(&self, alias: &str) -> bool {
        self.menu_aliases.get(alias).is_some()
    }

    /// A menu's sound: `alias` from the menu set on the listener, as UI
    /// syscall 0x27 (CoDMP.exe 0x44d9c0) plays it.
    pub fn play_menu(&mut self, fs: &dyn AssetSource, alias: &str) -> Option<VoiceId> {
        let cue = Cue::on(alias, self.ps_entity, self.listener.pos);
        self.play_pair(fs, cue, true, false)
    }

    /// `alias` on the viewer, the way `CG_LocalSound` and the chat and game
    /// message beeps play.
    pub fn play_local(&mut self, fs: &dyn AssetSource, alias: &str) -> Option<VoiceId> {
        let cue = Cue::on(alias, self.ps_entity, self.listener.pos);
        self.play(fs, cue)
    }

    /// Whether it was a sound command. The alias is resolved at receive time,
    /// as the `CS_SOUNDS` slot often comes in the `d` update just before it. `setReverb`'s `r` is
    /// not one: retail's shellshock step undoes it in the same frame (cod11-shellshock.md 5.1).
    pub fn on_server_command(
        &mut self,
        fs: &dyn AssetSource,
        tokens: &[String],
        configstrings: &[String],
    ) -> bool {
        let Some(cmd) = tokens.first() else {
            return false;
        };
        match cmd.as_str() {
            // United Offensive's `playLocalAnnouncerSound` sends `S`, read
            // the same way (coduo-diff.md, section 8).
            "s" | "S" => {
                let idx = tokens
                    .get(1)
                    .and_then(|t| t.parse::<usize>().ok())
                    .filter(|i| (1..=255).contains(i));
                let Some(idx) = idx else {
                    log::debug!("audio: malformed playLocalSound command {tokens:?}");
                    return true;
                };
                match configstrings.get(self.cs_sounds + idx) {
                    Some(a) if !a.is_empty() => {
                        log::debug!("audio: playLocalSound {idx} = {a:?}");
                        self.play_local(fs, a);
                    }
                    _ => log::debug!("audio: playLocalSound {idx}: no alias in that configstring"),
                }
                true
            }
            "o" => {
                if let Some(alias) = tokens.get(1) {
                    self.music_play(fs, alias);
                }
                true
            }
            "p" => {
                let fade_ms = tokens.get(1).and_then(|t| t.parse::<i64>().ok());
                self.music_stop(fade_ms.unwrap_or(0));
                true
            }
            "q" => {
                // `atof` and `atol`: an unparsable word reads as 0.
                let target = tokens.get(1).and_then(|t| t.parse::<f32>().ok());
                let ms = tokens.get(2).and_then(|t| t.parse::<i32>().ok());
                self.sound_fade(target.unwrap_or(0.0), ms.unwrap_or(0));
                true
            }
            // Quick chat (`j`/`k`/`l`) is handled by `quick_chat::QuickChat`
            // before commands reach here.
            _ => false,
        }
    }

    /// Once per frame, after the event drain. `entity_angles` turn a tag
    /// voice's offset.
    pub fn step(&mut self, entity_pos: &HashMap<u32, Vec3>, entity_angles: &HashMap<u32, Vec3>) {
        let t0 = Instant::now();
        let ms = self
            .last_step
            .map_or(0.0, |t| t0.duration_since(t).as_secs_f32() * 1000.0);
        self.last_step = Some(t0);
        self.table.begin_frame(t0);
        self.advance_fades(ms);
        self.table.advance_slave_lerp(ms, SLAVE_FADE_MS);
        let waiting = |(&id, h): (&VoiceId, &Handle)| matches!(h, Handle::Waiting(_)).then_some(id);
        for id in self.handles.iter().filter_map(waiting).collect::<Vec<_>>() {
            self.start_waiting(id);
        }
        let (master, miles) = (self.master(), self.profile.miles);
        let handles = &mut self.handles;
        self.table.retain(|id| {
            handles
                .get(&id)
                .is_some_and(|h| h.state() != PlaybackState::Stopped)
        });
        let live: HashSet<VoiceId> = self.table.ids().into_iter().collect();
        // A dropped kira handle keeps playing.
        handles.retain(|id, h| {
            let keep = live.contains(id);
            if !keep {
                h.stop();
            }
            keep
        });
        self.resumable.retain(|id, _| live.contains(id));
        // A test binary's row log follows the live voices too, or a soak
        // run under it grows by every row it ever played.
        #[cfg(test)]
        self.rows.retain(|id, _| live.contains(id));

        if !self.table.is_empty() {
            // The ridden entity has no drawn body, so `entity_pos` never
            // carries it.
            let (ps, l) = (self.ps_entity, &self.listener);
            let positions = |n: u32| match n {
                _ if n == ps || n == cues::MUSIC_ENTITY => Some(l.pos),
                _ => entity_pos.get(&n).copied(),
            };
            // cgame `vmMain` 13: `AnglesToAxis` of the centity's `lerpAngles`,
            // the view's for the ridden body.
            let axes = |n: u32| match n {
                _ if n == ps => Some(Mat3::from_cols(l.forward, -l.right, l.up)),
                _ => entity_angles.get(&n).map(|a| {
                    let [f, l, u] = vcod_common::pmove::aim::angles_to_axis_msvc(a.to_array());
                    Mat3::from_cols(f.into(), l.into(), u.into())
                }),
            };
            for u in self.table.update(&self.listener, &positions, &axes, master) {
                if let Some(h) = handles.get_mut(&u.id) {
                    h.set_sides(miles.sides(&u));
                }
            }
        }
        self.stats.voices = self.table.len();
        self.stats.step_ms = t0.elapsed().as_secs_f32() * 1000.0;
    }

    pub fn stats(&self) -> AudioStats {
        AudioStats {
            decode_failures: self.bank.failures,
            ..self.stats
        }
    }
}

/// CoD2's `snd_volume` where the shell registered it, else `mss_volume`: an
/// unregistered cvar reads 0, a silent master.
pub fn volume_cvar(shell: &crate::console::shell::Shell) -> &'static str {
    match shell.cvar("snd_volume") {
        Some(_) => "snd_volume",
        None => "mss_volume",
    }
}

#[cfg(test)]
mod tests {
    use super::loops::FireLoop;
    use super::*;
    use vcod_common::weapon::WeaponSounds;

    #[test]
    fn disabled_system_is_inert_but_counts_resolution() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        assert!(!a.enabled());
        a.play(
            &fs,
            Cue::new("weap_thompson_fire", Source::Point(Vec3::ZERO)),
        );
        a.play(&fs, Cue::new("no_such_alias", Source::Point(Vec3::ZERO)));
        // Out of range, so culled rather than missed.
        a.play(
            &fs,
            Cue::new("step_run_dirt", Source::Point(Vec3::splat(100_000.0))),
        );
        a.step(&HashMap::new(), &HashMap::new());
        let s = a.stats();
        assert_eq!((s.plays, s.misses, s.voices, s.culled), (0, 1, 0, 1));
    }

    /// Else a sound started in the same frame counts against a full pool.
    #[test]
    fn stop_all_leaves_no_voice_in_the_pools() {
        let (_, mut a) = system(ROWS, "mp_carentan");
        let v = voices::NewVoice {
            source: Source::Point(Vec3::ZERO),
            channel: alias::Channel::Auto.row(),
            volume: 1.0,
            dist: (100.0, 1100.0),
            curve: None,
            master_slave: alias::MasterSlave::None,
            looping: false,
            streamed: false,
            duration_ms: Some(500),
            protected: false,
            row: Default::default(),
        };
        assert!(a.table.add(v, &Listener::default(), |_| false).is_some());
        a.stop_all();
        assert!(a.table.is_empty());
    }

    #[test]
    fn menu_sounds_play_from_the_menu_set_over_a_game() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        // The `menu` loadspec rows are not the map's.
        assert!(a.aliases.get("mouse_over").is_none());
        assert!(a.has_menu_alias("mouse_over"));
        assert!(a.play_menu(&fs, "mouse_over").is_some());
        assert!(a.play_menu(&fs, "mouse_click").is_some());
        assert_eq!(a.stats().misses, 0);
        // The looping menu music is reaped over a game, not in the front end.
        assert!(a.play_menu(&fs, "music_mainmenu").is_none());
        a.on_gamestate("menu");
        assert!(a.play_menu(&fs, "music_mainmenu").is_some());
    }

    #[test]
    fn repeated_plays_thread_the_no_repeat_index() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        // At least 3 variants, so the no-repeat rule applies.
        assert!(a.aliases.get("step_run_dirt").unwrap().len() >= 3);
        let mut picks = Vec::new();
        for _ in 0..3 {
            a.play(&fs, Cue::new("step_run_dirt", Source::Point(Vec3::ZERO)));
            picks.push(a.last_pick["step_run_dirt"]);
        }
        assert_ne!(picks[0], picks[1], "picks: {picks:?}");
        assert_ne!(picks[1], picks[2], "picks: {picks:?}");
        let s = a.stats();
        assert_eq!((s.plays, s.misses), (0, 0));
    }

    #[test]
    fn game_event_resolves_a_weapon_fire_cue() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let mut a = AudioSystem::new(
            &fs,
            AudioOpts {
                enabled: false,
                volume: 1.0,
                rate: 0,
            },
        );
        a.on_gamestate("mp_carentan");
        a.set_listener(Vec3::ZERO, Vec3::X, -Vec3::Y, Vec3::Z, 5);
        let weapons = vcod_common::weapon_table::from_configstring(&fs, "kar98k_mp thompson_mp");
        let ev = GameEvent {
            event: crate::fx::registry::EV_FIRE_WEAPON,
            entity_num: 5,
            client_num: 5,
            weapon: 2,
            ..GameEvent::default()
        };
        a.on_game_event(&fs, &ev, (&[], &weapons), &HashMap::new(), &HashMap::new());
        assert!(a.last_pick.contains_key("weap_thompson_fire"));
        let s = a.stats();
        assert_eq!(
            (s.plays, s.misses, s.decode_failures, s.culled),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn loop_sounds_start_stop_with_entities() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        let mut cs = vec![String::new(); 800];
        cs[CS_LAYOUT_V1.sounds() + 3] = "bomb_tick".to_string();
        let mut loops = BTreeMap::new();
        loops.insert(12u32, (3, Vec3::new(1.0, 2.0, 3.0)));
        a.set_loop_sounds(&fs, &cs, &loops);
        assert_eq!(a.loops.entity.len(), 1);
        let id = a.loops.entity[&12].links[0].id;
        a.set_loop_sounds(&fs, &cs, &loops); // same state, no second voice
        assert_eq!(a.loops.entity.len(), 1);
        assert_eq!(a.loops.entity[&12].links[0].id, id);
        assert_eq!(a.table.len(), 1);

        // A looping voice that lost its table entry is restarted next
        // snapshot.
        a.step(&HashMap::new(), &HashMap::new());
        assert_eq!(a.table.len(), 0);
        a.set_loop_sounds(&fs, &cs, &loops);
        assert_eq!(a.loops.entity.len(), 1);
        assert_ne!(a.loops.entity[&12].links[0].id, id);
        assert_eq!(a.table.len(), 1);

        // The starts draw from one random stream, in the snapshot's order.
        loops.extend((20..40).map(|n| (n, (3, Vec3::ZERO))));
        a.set_loop_sounds(&fs, &cs, &loops);
        let ids: Vec<_> = (20..40).map(|n| a.loops.entity[&n].links[0].id).collect();
        assert!(ids.is_sorted(), "{ids:?}");

        // Off a snapshot, on each wire: a drawn mover, an undrawn one, and brush models.
        let models = [
            (Vec3::splat(-9.0), Vec3::splat(5.0)),
            (Vec3::new(-8.0, 0.0, 0.0), Vec3::new(8.0, 64.0, 32.0)),
        ];
        use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};
        for p in [&PROTOCOL_V1, &PROTOCOL_V6, &PROTOCOL_V22] {
            let ent = |(num, solid, index): (u32, i32, i32)| {
                let mut e = vcod_common::net::msg::EntityState::null(p);
                e.number = num;
                e.set(p, EsField::LoopSound, 3);
                e.set(p, EsField::Solid, solid);
                e.set(p, EsField::Index, index);
                e.set_f32(p, EsField::POS_TR_BASE[0], 100.0);
                (num, e)
            };
            let rows = [(1, 0, 1), (2, 0, 1), (3, 0xff_ffff, 1), (4, 0xff_ffff, 0)];
            let snap = Snapshot {
                entities: rows.map(ent).into_iter().collect(),
                ..Snapshot::default()
            };
            let drawn = [1, 3, 4].map(|n| (n, Vec3::Z)).into();
            let got = loop_sounds(p, &snap, &drawn, &models);
            let middle = Vec3::new(0.0, 32.0, 17.0);
            let want = [Vec3::Z, Vec3::X * 100.0, middle, Vec3::Z];
            let want = (1..).zip(want.map(|at| (3, at))).collect();
            assert_eq!(got, want, "protocol {}", p.transport.version);
        }

        // Retail's refresh: 0x44d250 in 1.1, 0x4503c0 in 1.5, 0x4523c0 in UO, 0x44d180 in CoD2,
        // 0x5c3550 in CoD4.
        let csv = "name,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,loop\n\
                   fire,a.wav,0.9,2.5,0.5,0.9,10,1000,looping\n";
        let games = [
            ("1.1", &PROTOCOL_V1, None),
            ("1.5", &PROTOCOL_V6, None),
            ("UO", &PROTOCOL_V22, None),
            ("CoD2", &PROTOCOL_V1, Some(AudioProfile::COD2)),
            ("CoD4", &PROTOCOL_V1, Some(AudioProfile::COD4)),
        ];
        for (game, p, profile) in games {
            let mut a = silent(&fs, 0);
            a.aliases_all = AliasTable::parse_csv(csv, "fire.csv");
            a.set_protocol(p);
            a.profile = profile.unwrap_or(a.profile);
            a.on_gamestate("mp_carentan");
            let mut cs = vec![String::new(); 1200];
            cs[p.cs.sounds() + 3] = "fire".to_string();
            let at = |d: f32| (1..9).map(|n| (n, (3, Vec3::X * d))).collect();
            let volumes = |a: &AudioSystem| -> Vec<f32> {
                let ids = a.table.ids().into_iter();
                let v = ids.filter_map(|id| a.table.volume(id));
                v.map(|v| v / a.profile.volume_scale).collect()
            };
            a.set_loop_sounds(&fs, &cs, &at(100.0));
            a.hold(&fs, 50, "fire", Vec3::X * 100.0);
            let first = volumes(&a);
            assert!(first.iter().any(|&v| v > 1.0), "the start draws {first:?}");
            for id in a.table.ids() {
                let waiting = Waiting {
                    file: String::new(),
                    pitch: 0.8,
                    start: StartTime::Immediate,
                    from_s: 0.0,
                    looping: true,
                };
                a.handles.insert(id, Handle::Waiting(waiting));
            }
            a.set_loop_sounds(&fs, &cs, &at(100.0));
            a.hold(&fs, 50, "fire", Vec3::X * 100.0);
            let low = |v: &f32| (v - 0.9).abs() < 1e-6;
            let next = volumes(&a);
            assert!(next.len() == 9 && next.iter().all(low), "{game}: {next:?}");
            let pitch = if game == "CoD4" { 0.5 } else { 0.8 };
            let pitched =
                |h: &Handle| matches!(h, Handle::Waiting(w) if (w.pitch - pitch).abs() < 1e-6);
            assert!(a.handles.values().all(pitched), "{game}: the pitch");
            a.set_loop_sounds(&fs, &cs, &at(1001.0));
            a.hold(&fs, 50, "fire", Vec3::X * 1001.0);
            assert_eq!(a.table.len(), 0, "{game}: past dist_max");
        }

        // The entity leaves the snapshot; live stops arrive this way
        // (research doc, section 9).
        a.set_loop_sounds(&fs, &cs, &BTreeMap::new());
        assert!(a.loops.entity.is_empty());
        assert_eq!(a.table.len(), 0);
    }

    #[test]
    fn mixer_voices_play_out_and_step_reaps_the_stopped() {
        let mut fs = Pk3Fs::empty();
        // a tenth of a second at 22050 Hz
        fs.overlay("sound/a.wav", silent_wav(2205));
        let csv = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop,masterslave,loadspec,subtitle\n\
              shot,,a.wav,1,,1,,10,5000,,,auto,,,\n\
              hum,,a.wav,1,,1,,10,5000,,,auto,,,looping\n";
        let mut a = silent(&fs, 0);
        a.aliases_all = AliasTable::parse_csv(csv, "mixer.csv");
        a.on_gamestate("mp_crash");
        a.mock_mixer();
        assert!(a.enabled());
        let cue = |alias: &str| Cue::new(alias, Source::Point(Vec3::X * 50.0));
        let shot = a.play(&fs, cue("shot")).unwrap();
        let hum = a.play(&fs, cue("hum")).unwrap();
        let none = HashMap::new();
        a.bank.get(&fs, "a.wav");
        a.step(&none, &none);
        assert_eq!(a.stats.plays, 2, "both started on the mixer");
        a.pump_mixer(0.05);
        a.step(&none, &none);
        assert!(a.table.looping(shot).is_some(), "half-way through");
        assert_eq!(a.handles[&shot].state(), PlaybackState::Playing);
        a.pump_mixer(0.1);
        assert_eq!(a.handles[&shot].state(), PlaybackState::Stopped);
        a.step(&none, &none);
        assert!(a.table.looping(shot).is_none() && !a.handles.contains_key(&shot));
        assert_eq!(a.table.looping(hum), Some(true), "a loop plays on");
        let mut h = a.handles.remove(&hum).unwrap();
        h.fade_out(Tween {
            duration: Duration::from_millis(100),
            ..Default::default()
        });
        a.pump_mixer(0.05);
        assert_eq!(h.state(), PlaybackState::Stopping);
        a.pump_mixer(0.1);
        assert_eq!(h.state(), PlaybackState::Stopped);
    }

    #[test]
    fn a_sound_starts_once_decoded_and_only_while_its_voice_lives() {
        let csv = "name,file,dist_min,dist_max,loop\n\
                   shot,a.wav,10,5000,\n\
                   hum,a.wav,10,5000,looping\n";
        let fs = Pk3Fs::empty();
        let none = HashMap::new();
        let wanted = BTreeMap::from([(5u32, (3, Some("hum".to_string()), Vec3::ZERO))]);
        // A shot and a loop wait three frames for their file, then `ends` happens; `plays` is
        // what starts once `samples` come, or the file proves broken.
        let run =
            |case: &str, ends: &dyn Fn(&mut AudioSystem, VoiceId), samples: bool, plays: u64| {
                let mut a = silent(&fs, 0);
                a.aliases_all = AliasTable::parse_csv(csv, "t.csv");
                a.on_gamestate("mp_crash");
                a.mock_mixer();
                let decode = a.bank.hold("a.wav");
                let shot = a.play(&fs, Cue::new("shot", Source::Point(Vec3::X)));
                for _ in 0..3 {
                    a.set_loop_aliases(&fs, &wanted);
                    a.step(&none, &none);
                }
                assert_eq!((a.table.len(), a.stats.plays), (2, 0), "both wait");
                ends(&mut a, shot.unwrap());
                let data = bank::tests::silence(2205);
                decode.send(samples.then_some(data)).unwrap();
                a.bank.get(&fs, "a.wav");
                for _ in 0..3 {
                    a.step(&none, &none);
                }
                assert_eq!(a.stats.plays, plays, "{case}");
                assert_eq!(a.table.len() as u64, plays, "{case}: no voice waits on");
            };
        run("both live on", &|_, _| {}, true, 2);
        run("the shot stops", &|a, shot| a.stop_voice(shot), true, 1);
        let gone = |a: &mut AudioSystem, _| a.set_loop_aliases(&Pk3Fs::empty(), &BTreeMap::new());
        run("the loop's entity leaves", &gone, true, 1);
        run("the level ends", &|a, _| a.on_gamestate("mp_bog"), true, 0);
        run("the file is broken", &|_, _| {}, false, 0);
        // A brush model's loop, 32 over its origin, whose file comes while the model moves.
        let wanted = BTreeMap::from([(5u32, (3, Some("hum".to_string()), Vec3::Z * 32.0))]);
        for profile in [AudioProfile::COD2, AudioProfile::COD4] {
            let mut a = silent(&fs, 0);
            a.aliases_all = AliasTable::parse_csv(csv, "t.csv");
            a.on_gamestate("mp_crash");
            a.profile = profile;
            a.mock_mixer();
            let decode = a.bank.hold("a.wav");
            a.set_loop_aliases(&fs, &wanted);
            for x in 0..4 {
                if x == 2 {
                    assert_eq!(a.stats.plays, 0, "it waits");
                    let mut file = bank::tests::silence(2205);
                    file.stereo = true;
                    decode.send(Some(file)).unwrap();
                    a.bank.get(&fs, "a.wav");
                }
                a.step(&HashMap::from([(5, Vec3::X * x as f32)]), &none);
                let at = a
                    .table
                    .source(a.loops.entity[&5].links[0].id)
                    .map(|s| s.pos());
                assert_eq!(at, Some(Vec3::new(x as f32, 0.0, 32.0)), "{profile:?}");
            }
            assert_eq!(a.stats.plays, 1, "{profile:?}");
            let update = a
                .table
                .update_one(a.loops.entity[&5].links[0].id, &a.listener, 1.0);
            assert!(update.unwrap().stereo, "{profile:?}: the file's channels");
        }
    }

    /// `cobra_helicopter_dying_loop` and its `_layer`.
    #[test]
    fn a_loops_secondary_ends_with_it() {
        let mut fs = Pk3Fs::empty();
        fs.overlay("sound/a.wav", silent_wav(64));
        let csv = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop,masterslave,loadspec,subtitle\n\
              veh_loop,,a.wav,1,,1,,10,500,,,auto,,,looping\n\
              veh_loop_layer,,a.wav,1,,1,,10,5000,,,auto,,,looping\n";
        let mut a = silent(&fs, 0);
        a.aliases_all = AliasTable::parse_csv(csv, "loops.csv");
        for r in a.aliases_all.rows.get_mut("veh_loop").unwrap() {
            r.secondary = Some("veh_loop_layer".into());
        }
        a.on_gamestate("mp_crash");
        let wanted = |x: f32| {
            BTreeMap::from([(
                5u32,
                (3, Some("veh_loop".to_string()), Vec3::new(x, 0.0, 0.0)),
            )])
        };
        for profile in [AudioProfile::COD2, AudioProfile::COD4] {
            a.profile = profile;
            a.set_loop_aliases(&fs, &wanted(100.0));
            assert_eq!(a.table.len(), 2, "the loop and its secondary");
            a.set_loop_aliases(&fs, &wanted(100.0));
            assert_eq!(a.table.len(), 2, "refreshed, not started again");
            let layer = |a: &AudioSystem| {
                let links = a.loops.entity[&5].links.iter();
                let ids = links.map(|l| (l.id, a.rows[&l.id].name.clone()));
                ids.filter(|(_, n)| n == "veh_loop_layer")
                    .collect::<Vec<_>>()
            };
            let near = layer(&a);
            // Past the primary's 500, inside the secondary's 5000.
            for _ in 0..3 {
                a.set_loop_aliases(&fs, &wanted(1000.0));
                assert_eq!(a.table.len(), 1, "the secondary alone");
                assert_eq!(layer(&a), near, "the same voice");
            }
            a.set_loop_aliases(&fs, &wanted(100.0));
            assert_eq!(a.table.len(), 2, "the loop is back");
            a.set_loop_aliases(&fs, &BTreeMap::new());
            assert_eq!(a.table.len(), 0, "the entity left: both stop");
            a.set_loop_aliases(&fs, &wanted(1000.0));
            assert_eq!(a.table.len(), 1, "started out there");
            a.set_loop_aliases(&fs, &wanted(5001.0));
            assert_eq!(a.table.len(), 0);
            assert!(a.loops.entity.is_empty());
        }
    }

    /// `CoDMP.exe` 0x44c350, `CoD2MP_s.exe` 0x44cb10 and 0x44d056 (cod2-sound.md 5.3).
    #[test]
    fn a_full_pool_gives_up_a_loop_then_the_first_to_end() {
        let rows = "shot,,a.wav,1,,1,,10,5000,,,auto\n\
            hum,,a.wav,1,,1,,10,5000,,,auto,,,looping\n\
            tick,,a.wav,1,,1,,,,,,local\n\
            buzz,,a.wav,1,,1,,,,,,local,,,looping\n\
            call,,a.wav,1,,1,,10,5000,,,auto,streamed\n\
            song,,a.wav,1,,1,,10,5000,,,auto,streamed,,looping\n";
        use voices::Pools;
        for (pools, flat, streams) in [(Pools::Cod1, 32, 8), (Pools::Cod2, 8, 10)] {
            for (once, looped, places) in [
                ("shot", "hum", 32),
                ("tick", "buzz", flat),
                ("call", "song", streams),
            ] {
                let what = format!("{pools:?} {once}");
                let (fs, mut a) = system(rows, "mp_carentan");
                a.table.use_pools(pools);
                // It has a stream of its own.
                play_ambient(&mut a, &fs, "song");
                let play = |a: &mut AudioSystem, alias: &str, n: u32, x: f32| {
                    a.play(&fs, Cue::on(alias, n, Vec3::X * x))
                };
                let first: Vec<_> = (1..places)
                    .map(|n| play(&mut a, once, n, 100.0 + n as f32).unwrap())
                    .collect();
                let hum = play(&mut a, looped, 50, 100.0).unwrap();
                assert_eq!(a.table.len() as u32, places + 1, "{what}");
                let live = |a: &AudioSystem, id| a.table.looping(id).is_some();
                assert!(play(&mut a, once, 60, 10.0).is_some(), "{what}");
                assert!(!live(&a, hum) && live(&a, first[0]), "{what}: the loop");
                let next = play(&mut a, once, 61, 10.0).unwrap();
                assert!(!live(&a, first[0]), "{what}: the first place");
                // All of one frame end together, so the first place gives way again.
                assert!(play(&mut a, once, 62, 5.0).is_some(), "{what}");
                assert!(!live(&a, next) && live(&a, first[1]), "{what}");
                a.table.set_duration(first[3], 1);
                assert!(play(&mut a, once, 63, 10.0).is_some(), "{what}");
                assert!(!live(&a, first[3]), "{what}: the first to end");
                // CoD2 refuses a stream whose own row would give way from nearer by.
                let far = play(&mut a, once, 64, 4000.0);
                let refused = pools == Pools::Cod2 && once == "call";
                assert_eq!(far.is_none(), refused, "{what}");
                assert_eq!(a.table.len() as u32, places + 1, "{what}");
            }
        }
    }

    /// The jets' chain (cod4-sound.md 4); CoD2's rule starts only a secondary
    /// with none of its own.
    #[test]
    fn a_cod4_loop_starts_its_whole_secondary_chain() {
        let mut fs = Pk3Fs::empty();
        fs.overlay("sound/a.wav", silent_wav(64));
        let csv = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop,masterslave,loadspec,subtitle\n\
              jet_dist,,a.wav,1,,1,,10,5000,,,auto,,,looping\n\
              jet_mid,,a.wav,1,,1,,10,5000,,,auto,,,looping\n\
              jet_mid2,,a.wav,1,,1,,10,5000,,,auto,,,looping\n\
              jet_close,,a.wav,1,,1,,10,5000,,,auto,,,looping\n";
        let chain = |a: &mut AudioSystem, close_to: &str| {
            for (from, to) in [
                ("jet_dist", "jet_mid"),
                ("jet_mid", "jet_mid2"),
                ("jet_mid2", "jet_close"),
                ("jet_close", close_to),
            ] {
                for r in a.aliases_all.rows.get_mut(from).unwrap() {
                    r.secondary = (!to.is_empty()).then(|| to.into());
                }
            }
        };
        let wanted = BTreeMap::from([(
            5u32,
            (3, Some("jet_dist".to_string()), Vec3::new(100.0, 0.0, 0.0)),
        )]);
        let mut a = silent(&fs, 0);
        a.aliases_all = AliasTable::parse_csv(csv, "loops.csv");
        chain(&mut a, "");
        a.on_gamestate("mp_crash");
        a.set_loop_aliases(&fs, &wanted);
        assert_eq!(
            a.table.len(),
            1,
            "CoD2's rule: jet_mid has its own, refused"
        );
        a.set_loop_aliases(&fs, &BTreeMap::new());
        a.profile.chain_secondaries = true;
        a.set_loop_aliases(&fs, &wanted);
        assert_eq!(a.table.len(), 4, "the loop and its three links");
        assert_eq!(a.loops.entity[&5].links.len(), 4);
        a.set_loop_aliases(&fs, &BTreeMap::new());
        assert_eq!(a.table.len(), 0, "the entity left: all stop");
        // The last link back to the second: the chain ends there.
        chain(&mut a, "jet_mid");
        a.on_gamestate("mp_crash");
        a.set_loop_aliases(&fs, &wanted);
        assert_eq!(a.table.len(), 4);
    }

    #[test]
    fn cod4_reaps_the_loops_nothing_refreshed() {
        let mut fs = Pk3Fs::empty();
        fs.overlay("sound/a.wav", silent_wav(64));
        let csv = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop,masterslave,loadspec,subtitle\n\
              veh_loop,,a.wav,1,,1,,10,5000,,,auto,,,looping\n\
              veh_loop_layer,,a.wav,1,,1,,10,5000,,,auto,,,looping\n\
              shot,,a.wav,1,,1,,10,5000,,,auto,,,\n";
        let mut a = silent(&fs, 0);
        a.aliases_all = AliasTable::parse_csv(csv, "loops.csv");
        for r in a.aliases_all.rows.get_mut("veh_loop").unwrap() {
            r.secondary = Some("veh_loop_layer".into());
        }
        a.on_gamestate("mp_crash");
        let cue = |alias: &str| Cue::new(alias, Source::Point(Vec3::X * 100.0));
        let stray = a.play(&fs, cue("veh_loop")).unwrap();
        let shot = a.play(&fs, cue("shot")).unwrap();
        a.set_loop_aliases(
            &fs,
            &BTreeMap::from([(5u32, (3, Some("veh_loop".to_string()), Vec3::X * 100.0))]),
        );
        // The stray loop and its secondary go; the shot plays out.
        assert_eq!(a.reap_loops(), 2);
        assert!(a.table.looping(stray).is_none());
        assert!(a.table.looping(shot).is_some());
        assert_eq!(a.table.len(), 3, "the shot, the entity loop, its secondary");
        assert_eq!(a.reap_loops(), 0);
    }

    /// `iw3mp.exe` 0x5c4850 (cod4-sound.md 4).
    #[test]
    fn cod4_ambients_crossfade_with_their_secondaries() {
        let fs = Pk3Fs::empty();
        let csv = "name,file,vol_min,channel,type,loop\n\
                   a,ambient/a.mp3,0.8,local,streamed,looping\n\
                   a_sur,ambient/a_sur.mp3,0.4,local,streamed,looping\n\
                   b,ambient/b.mp3,0.6,local,streamed,looping\n\
                   b_sur,ambient/b_sur.mp3,0.2,local,streamed,looping\n\
                   lone,ambient/lone.mp3,1,local,streamed,looping\n";
        let mut a = cod2_silent(csv);
        a.profile = AudioProfile {
            volume_scale: 1.0,
            ..AudioProfile::COD4
        };
        for (name, second) in [("a", "a_sur"), ("b", "b_sur")] {
            for r in a.aliases.rows.get_mut(name).unwrap() {
                r.secondary = Some(second.into());
            }
        }
        // Each playing row's volume, by name.
        let heard = |a: &mut AudioSystem| -> Vec<(String, f32)> {
            assert_eq!(a.reap_loops(), 0, "every track is kept");
            let rows = a.rows.iter();
            let mut v: Vec<_> = rows
                .filter_map(|(id, r)| Some((r.name.clone(), a.table.volume(*id)?)))
                .map(|(n, v)| (n, (v * 100.0).round() / 100.0))
                .collect();
            v.sort_by(|x, y| x.0.cmp(&y.0));
            v
        };
        let is = |v: &[(&str, f32)]| -> Vec<(String, f32)> {
            v.iter().map(|(n, v)| (n.to_string(), *v)).collect()
        };
        a.crossfade_ambient(&fs, "1", Some("a"), 0);
        assert_eq!(heard(&mut a), is(&[("a", 0.8), ("a_sur", 0.4)]));
        a.crossfade_ambient(&fs, "2", Some("b"), 1000);
        a.advance_fades(500.0);
        let half = [("a", 0.4), ("a_sur", 0.2), ("b", 0.3), ("b_sur", 0.1)];
        assert_eq!(heard(&mut a), is(&half), "halfway through the crossfade");
        a.advance_fades(600.0);
        assert_eq!(heard(&mut a), is(&[("b", 0.6), ("b_sur", 0.2)]));
        // A next track with no secondary fades the last one's out too.
        a.crossfade_ambient(&fs, "3", Some("lone"), 1000);
        a.advance_fades(1100.0);
        assert_eq!(heard(&mut a), is(&[("lone", 1.0)]));
        a.crossfade_ambient(&fs, "4", Some("a"), 0);
        // `ambientStop(1)`.
        a.crossfade_ambient(&fs, "5", None, 1000);
        a.advance_fades(500.0);
        assert_eq!(heard(&mut a), is(&[("a", 0.4), ("a_sur", 0.2)]));
        a.advance_fades(600.0);
        assert_eq!(heard(&mut a), []);
    }

    /// cod4-sound.md 4.
    #[test]
    fn cod4_stops_an_entity_plays_a_master_and_offsets_a_loop() {
        let mut fs = Pk3Fs::empty();
        fs.overlay("sound/a.wav", silent_wav(64));
        let csv = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop,masterslave,loadspec,subtitle\n\
            veh_loop,,a.wav,1,,1,,10,5000,,,auto,,,looping\n\
            shot,,a.wav,1,,1,,10,5000,,,auto,,,\n";
        let mut a = silent(&fs, 0);
        a.aliases_all = AliasTable::parse_csv(csv, "loops.csv");
        a.on_gamestate("mp_crash");
        let on = |num: u32| Cue::on("shot", num, Vec3::X * 100.0);
        // A brush model's loop 32 above its origin at 0.
        let wanted = BTreeMap::from([(5u32, (3, Some("veh_loop".to_string()), Vec3::Z * 32.0))]);
        a.mock_mixer();
        a.set_loop_aliases(&fs, &wanted);
        a.step(&HashMap::from([(5, Vec3::ZERO)]), &HashMap::new());
        a.step(&HashMap::from([(5, Vec3::X * 10.0)]), &HashMap::new());
        let shot = a.play(&fs, on(5)).unwrap();
        let other = a.play(&fs, on(6)).unwrap();
        let lp = a.loops.entity[&5].links[0].id;
        assert_eq!(
            a.table.source(lp),
            Some(Source::Tag {
                num: 5,
                pos: Vec3::new(10.0, 0.0, 32.0)
            })
        );
        assert_eq!(a.stop_entity(5), 2, "the loop and the shot");
        assert!(a.table.looping(shot).is_none() && a.table.looping(lp).is_none());
        assert!(a.table.looping(other).is_some());
        a.set_loop_aliases(&fs, &wanted);
        assert_ne!(a.loops.entity[&5].links[0].id, lp, "the loop starts again");
        let m = a.play_as_master(&fs, on(6)).unwrap();
        assert_eq!(a.table.master_slave(m), Some(alias::MasterSlave::Master));
        let plain = a.play(&fs, on(7)).unwrap();
        assert_eq!(a.table.master_slave(plain), Some(alias::MasterSlave::None));
    }

    #[test]
    fn non_looping_loop_alias_plays_once_and_is_not_restarted() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        let mut cs = vec![String::new(); 800];
        // `MP_bomb_plant` is `all_mp`, one-shot, channel `auto`.
        cs[CS_LAYOUT_V1.sounds() + 4] = "MP_bomb_plant".to_string();
        let mut loops = BTreeMap::new();
        loops.insert(13u32, (4, Vec3::ZERO));
        a.set_loop_sounds(&fs, &cs, &loops);
        let id = a.loops.entity[&13].links[0].id;
        assert!(!a.loops.entity[&13].links[0].looping);
        a.step(&HashMap::new(), &HashMap::new());
        assert_eq!(a.table.len(), 0);
        a.set_loop_sounds(&fs, &cs, &loops);
        assert_eq!(a.loops.entity[&13].links[0].id, id); // not restarted
        assert_eq!(a.table.len(), 0);
        a.set_loop_sounds(&fs, &cs, &BTreeMap::new());
        assert!(a.loops.entity.is_empty());
    }

    #[test]
    fn loop_sound_index_change_restarts_and_zero_stops() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        let mut cs = vec![String::new(); 800];
        cs[CS_LAYOUT_V1.sounds() + 3] = "bomb_tick".to_string();
        cs[CS_LAYOUT_V1.sounds() + 4] = "ambient_mp_carentan".to_string();
        let mut loops = BTreeMap::new();
        loops.insert(12u32, (3, Vec3::ZERO));
        a.set_loop_sounds(&fs, &cs, &loops);
        let first = a.loops.entity[&12].links[0].id;
        loops.insert(12u32, (4, Vec3::ZERO));
        a.set_loop_sounds(&fs, &cs, &loops);
        assert_eq!(a.loops.entity.len(), 1);
        assert_ne!(a.loops.entity[&12].links[0].id, first);
        assert_eq!(a.table.len(), 1); // the old voice was stopped, not left
        loops.insert(12u32, (0, Vec3::ZERO));
        a.set_loop_sounds(&fs, &cs, &loops);
        assert!(a.loops.entity.is_empty());
        assert_eq!(a.table.len(), 0);
    }

    fn silent(fs: &dyn AssetSource, rate: u32) -> AudioSystem {
        AudioSystem::new(
            fs,
            AudioOpts {
                enabled: false,
                volume: 1.0,
                rate,
            },
        )
    }

    const HEADER: &str = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop,masterslave,loadspec,subtitle\n";

    /// One row for each role; a silent system opens no streamed file.
    const ROWS: &str = "bomb_tick,,a.wav,1,,1,,10,1000,,,,,,looping\n\
        MP_bomb_plant,,a.wav,1,,1,,10,1000,,,auto\n\
        weap_thompson_fire,,a.wav,1,,1,,10,5000,,,weapon\n\
        player_out_of_ammo,,a.wav,1,,1,,,,,,local\n\
        step_run_dirt,1,a.wav,1,,1,,10,1000,,,body\n\
        step_run_dirt,2,a.wav,1,,1,,10,1000,,,body\n\
        step_run_dirt,3,a.wav,1,,1,,10,1000,,,body\n\
        ambient_mp_carentan,,a.wav,1,,1,,,,,,local,streamed,,looping\n\
        ambient_mp_harbor,,a.wav,1,,1,,,,,,local,streamed,,looping\n\
        MP_announcer_allies_win,,a.wav,1,,1,,,,,,local,streamed\n\
        MP_announcer_axis_win,,a.wav,1,,1,,,,,,local,streamed\n\
        mouse_over,,a.wav,1,,1,,,,,,local,,,,,menu\n\
        mouse_click,,a.wav,1,,1,,,,,,local,,,,,menu\n\
        music_mainmenu,,a.wav,1,,1,,,,,,local,streamed,,looping,,menu\n";

    /// A silent system on `map` over the `rows` of a csv, their file `a.wav`.
    fn system(rows: &str, map: &str) -> (Pk3Fs, AudioSystem) {
        let mut fs = Pk3Fs::empty();
        fs.overlay("sound/a.wav", silent_wav(22050));
        let mut a = silent(&fs, 0);
        a.aliases_all = AliasTable::parse_csv(&format!("{HEADER}{rows}"), "t.csv");
        a.menu_aliases = a.aliases_all.for_map("menu");
        a.on_gamestate(map);
        (fs, a)
    }

    fn play_ambient(a: &mut AudioSystem, fs: &Pk3Fs, alias: &str) {
        a.ambient_configstring(fs, &format!("n\\{alias}\\t\\0"), 0);
    }

    /// The current ambient's voice.
    fn ambient_voice(a: &AudioSystem) -> Option<VoiceId> {
        let track = a.ambient.tracks[a.ambient.pair * 2].as_ref();
        track.map(|(_, id)| *id)
    }

    /// [`silent`] built as a CoD4 session builds it, before its table.
    fn cod4_silent() -> AudioSystem {
        let mut a = AudioSystem::with_aliases(
            AudioOpts {
                enabled: false,
                volume: 1.0,
                rate: 0,
            },
            AliasTable::default(),
        );
        a.on_gamestate("mp_carentan");
        a
    }

    fn cmd(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn snd_restart_resumes_dialog_and_restarts_the_ambient_from_the_top() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        play_ambient(&mut a, &fs, "ambient_mp_carentan");
        let ambient = ambient_voice(&a).unwrap();
        let line = a.play_local(&fs, "MP_announcer_allies_win").unwrap();
        // A silent system has no handle to ask; stand in for 1.25 s played.
        a.resumable.get_mut(&line).unwrap().from_s = 1.25;
        a.resumable.get_mut(&ambient).unwrap().from_s = 9.0;
        a.restart(&fs, 11025);
        assert_eq!(a.bank.rate, 11025);
        let new_ambient = ambient_voice(&a).unwrap();
        assert_ne!(new_ambient, ambient);
        assert_eq!(a.resumable[&new_ambient].from_s, 0.0);
        let resumed: Vec<&Resumable> = a
            .resumable
            .iter()
            .filter(|(id, _)| **id != new_ambient)
            .map(|(_, r)| r)
            .collect();
        assert_eq!(resumed.len(), 1);
        assert!(
            resumed[0]
                .row
                .name
                .eq_ignore_ascii_case("MP_announcer_allies_win")
        );
        assert_eq!(resumed[0].from_s, 1.25);
        assert_eq!(a.table.len(), 2);
    }

    #[test]
    fn snd_restart_drops_loaded_sounds() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        a.play_local(&fs, "weap_thompson_fire");
        assert_eq!(a.table.len(), 1);
        assert!(a.resumable.is_empty());
        a.restart(&fs, 22050);
        assert_eq!(a.table.len(), 0);
    }

    /// CoDMP.exe 0x44dc40, 0x44db90.
    #[test]
    fn music_play_waits_for_an_idle_slot_and_survives_snd_restart() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        let cs = Vec::new();
        assert!(a.on_server_command(&fs, &cmd(&["o", "MP_announcer_allies_win"]), &cs));
        let first = a.music.track.unwrap().id;
        assert!(a.on_server_command(&fs, &cmd(&["o", "MP_announcer_axis_win"]), &cs));
        assert_eq!(a.music.track.unwrap().id, first);
        assert_eq!(a.table.len(), 1);
        a.resumable.get_mut(&first).unwrap().from_s = 0.5;
        a.restart(&fs, 44100);
        let Track { id: resumed, fade } = a.music.track.unwrap();
        assert!(fade.is_none());
        assert_ne!(resumed, first);
        assert_eq!(a.resumable[&resumed].from_s, 0.5);
        assert!(a.on_server_command(&fs, &cmd(&["p", "0"]), &cs));
        assert!(a.music.track.is_none());
        assert_eq!(a.table.len(), 0);
        a.on_server_command(&fs, &cmd(&["o", "MP_announcer_axis_win"]), &cs);
        let id = a.music.track.unwrap().id;
        assert!(
            a.resumable[&id]
                .row
                .name
                .eq_ignore_ascii_case("MP_announcer_axis_win")
        );
    }

    /// CoDMP.exe 0x44db90, 0x44e7a0.
    #[test]
    fn music_stop_ramps_the_track_out_and_closes_it() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        let cs = Vec::new();
        a.on_server_command(&fs, &cmd(&["o", "MP_announcer_allies_win"]), &cs);
        let id = a.music.track.unwrap().id;
        let start = a.table.volume(id).unwrap();
        a.on_server_command(&fs, &cmd(&["p", "1000"]), &cs);
        a.advance_fades(250.0);
        a.on_server_command(&fs, &cmd(&["p", "100"]), &cs);
        a.advance_fades(250.0);
        let half = a.table.volume(id).unwrap();
        assert!((half - start * 0.5).abs() < 1e-5, "{half} vs {start}");
        a.advance_fades(600.0);
        assert!(a.music.track.is_none());
        assert_eq!(a.table.len(), 0);
    }

    /// CoDMP.exe 0x44e0f0, 0x44e890.
    #[test]
    fn sound_fade_ramps_the_master_and_stops_everything_at_zero() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        let cs = Vec::new();
        a.set_master_volume(0.8);
        play_ambient(&mut a, &fs, "ambient_mp_carentan");
        a.on_server_command(&fs, &cmd(&["o", "MP_announcer_allies_win"]), &cs);
        assert!(a.on_server_command(&fs, &cmd(&["q", "0.000000", "1000"]), &cs));
        a.advance_fades(400.0);
        assert!((a.master() - 0.8 * 0.6).abs() < 1e-5);
        assert_eq!(a.table.len(), 2);
        a.advance_fades(700.0);
        assert_eq!(a.music.fade.level, 0.0);
        assert_eq!(a.table.len(), 0);
        assert!(ambient_voice(&a).is_none() && a.music.track.is_none());
        a.on_server_command(&fs, &cmd(&["q", "1.000000", "0"]), &cs);
        assert_eq!(a.music.fade.level, 0.0);
        a.advance_fades(16.0);
        assert_eq!(a.music.fade, SoundFade::FULL);
        // CoD2's and CoD4's client hands the configstring over again on every frame.
        play_ambient(&mut a, &fs, "ambient_mp_carentan");
        a.restart(&fs, 0);
        play_ambient(&mut a, &fs, "ambient_mp_carentan");
        assert_eq!(a.table.len(), 0, "the same configstring after the fade");
        a.ambient_configstring(&fs, "n\\ambient_mp_carentan\\t\\50", 0);
        assert_eq!(a.table.len(), 1, "a changed one");
        a.on_server_command(&fs, &cmd(&["q", "0", "0"]), &cs);
        a.stop_all();
        a.ambient_configstring(&fs, "n\\ambient_mp_carentan\\t\\50", 0);
        assert_eq!(a.table.len(), 1, "a map restart");
        a.advance_fades(16.0);
        assert_eq!(a.master(), 0.0, "a map restart keeps the level");
        a.on_gamestate("mp_harbor");
        assert_eq!(a.master(), 0.8, "a new map");
        a.sound_fade(0.0, 0);
        a.advance_fades(16.0);
        a.stop_for_vid_restart();
        assert_eq!(a.master(), 0.8, "a vid_restart");

        // CoD4's commands as its server sends them.
        let (fs, mut a) = system(ROWS, "mp_carentan");
        a.profile = AudioProfile::COD4;
        let send = |a: &mut AudioSystem, text: &str| {
            let words = vcod_common::text::cmd_tokenize(vcod_common::game::Game::Cod4, text);
            a.mix_command(&fs, MixCommand::parse(&words).unwrap(), |_| None);
            a.advance_fades(16.0);
            // `cod4_client` hands the configstring over again on every frame.
            play_ambient(a, &fs, "ambient_mp_carentan");
            a.table.len()
        };
        play_ambient(&mut a, &fs, "ambient_mp_carentan");
        assert_eq!(send(&mut a, "o MP_announcer_allies_win 1"), 2, "musicPlay");
        assert_eq!(send(&mut a, "p 1000"), 2, "musicStop over a second");
        a.advance_fades(1000.0);
        assert_eq!(a.table.len(), 1, "the ambient alone");
        assert_eq!(send(&mut a, "q 0.000000 0"), 0, "soundFade to 0");
        assert_eq!(send(&mut a, "q 1.000000 0"), 0, "and up again");
        assert_eq!(a.music.fade, SoundFade::FULL);
        a.ambient_configstring(&fs, "n\\ambient_mp_carentan\\t\\50", 0);
        assert_eq!(a.table.len(), 1, "CoD4: a changed configstring");
    }

    #[test]
    fn sound_fade_to_zero_in_no_time_stops_at_once() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        a.play_local(&fs, "MP_announcer_allies_win");
        a.on_server_command(&fs, &cmd(&["q", "0.000000", "0"]), &[]);
        assert_eq!(a.table.len(), 0);
    }

    /// A UO blend of -1e9 packs a pitch of 1e7.
    #[test]
    fn hostile_fade_and_pitch_stay_bounded() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        for v in ["inf", "nan", "-inf"] {
            a.on_server_command(&fs, &cmd(&["q", v, "0"]), &[]);
            a.advance_fades(16.0);
            assert_eq!(a.music.fade, SoundFade::FULL, "{v}");
        }
        a.on_server_command(&fs, &cmd(&["q", "1000", "0"]), &[]);
        a.advance_fades(16.0);
        assert_eq!(a.master(), 1000.0);

        let (_, pitch) = blend::split(-1e9);
        assert_eq!(handle::playback_rate(f64::from(pitch)), handle::MAX_RATE);
        assert_eq!(handle::playback_rate(f64::NAN), 1.0);
        assert_eq!(handle::playback_rate(-3.0), 0.0);
    }

    /// CoDMP.exe 0x450029, 0x4510f0, 0x451330.
    #[test]
    fn snd_restart_resets_the_master_fade_and_keeps_a_music_fade() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        let cs = Vec::new();
        a.on_server_command(&fs, &cmd(&["o", "MP_announcer_allies_win"]), &cs);
        let start = a.table.volume(a.music.track.unwrap().id).unwrap();
        a.on_server_command(&fs, &cmd(&["p", "1000"]), &cs);
        a.on_server_command(&fs, &cmd(&["q", "0.500000", "1000"]), &cs);
        a.advance_fades(250.0);
        let rate = a.music.track.unwrap().fade;
        a.restart(&fs, 44100);
        assert_eq!(a.music.fade, SoundFade::FULL);
        let m = a.music.track.unwrap();
        assert_eq!(m.fade, rate);
        let resumed = a.table.volume(m.id).unwrap();
        assert!((resumed - start * 0.75).abs() < 1e-5);
        assert_eq!(a.resumable[&m.id].volume, resumed);
        a.advance_fades(800.0);
        assert!(a.music.track.is_none());
    }

    /// With no game up the main menu replays its own music, so a restart
    /// saves nothing (research doc, section 10).
    #[test]
    fn snd_restart_saves_nothing_at_the_main_menu() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        a.on_gamestate("menu");
        assert!(a.play_menu(&fs, "music_mainmenu").is_some());
        assert_eq!(a.resumable.len(), 1);
        a.restart(&fs, 44100);
        assert_eq!(a.table.len(), 0);
    }

    /// CoDMP.exe 0x44dc80 and the cgame's 0x30021b30, 1.5's and UO's alike.
    #[test]
    fn a_cod1_ambient_crossfades_and_plays_on_past_ambient_stop() {
        let rows = "ambient_mp_carentan,,a.wav,1,,1,,,,,,local,streamed,,looping\n\
                    ambient_mp_harbor,,b.wav,1,,1,,,,,,local,streamed,,looping\n";
        let (fs, mut a) = system(rows, "mp_carentan");
        a.ambient_configstring(&fs, "n\\ambient_mp_carentan\\t\\9000", 0);
        let id = ambient_voice(&a).unwrap();
        let full = a.table.volume(id).unwrap();
        assert!(full > 0.0, "a new cgame's starts at once");
        a.ambient_configstring(&fs, "n\\ambient_mp_carentan\\t\\20000", 10_000);
        assert_eq!(
            (ambient_voice(&a), a.table.len()),
            (Some(id), 1),
            "a resend"
        );
        a.ambient_configstring(&fs, "t\\21000", 20_000);
        a.advance_fades(2000.0);
        assert_eq!(a.table.volume(id), Some(full), "ambientStop");
        a.ambient_configstring(&fs, "n\\ambient_mp_harbor\\t\\24000", 22_000);
        a.advance_fades(500.0);
        let next = ambient_voice(&a).unwrap();
        assert!((a.table.volume(id).unwrap() - full * 0.75).abs() < 1e-5);
        assert!((a.table.volume(next).unwrap() - full * 0.25).abs() < 1e-5);
        a.advance_fades(1600.0);
        assert_eq!(a.table.volume(id), None);
        a.ambient_configstring(&fs, "n\\ambient_mp_carentan\\t\\0", 25_000);
        assert_eq!(a.table.len(), 1, "a time gone by cuts over");
    }

    #[test]
    fn server_command_s_plays_the_announcer_alias() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        let mut cs = vec![String::new(); 800];
        cs[CS_LAYOUT_V1.sounds() + 5] = "MP_announcer_allies_win".to_string();
        let tok = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        assert!(a.on_server_command(&fs, &tok(&["s", "5"]), &cs));
        assert_eq!(a.table.len(), 1);
        assert_eq!(a.stats().misses, 0);

        // Unparsable, empty slot, out of range; recognised, silent.
        assert!(a.on_server_command(&fs, &tok(&["s", "x"]), &cs));
        assert!(a.on_server_command(&fs, &tok(&["s", "6"]), &cs));
        assert!(a.on_server_command(&fs, &tok(&["s", "0"]), &cs));
        assert_eq!(a.table.len(), 1);

        // Quick chat (`j`/`k`/`l`) is `quick_chat::QuickChat`'s.
        assert!(!a.on_server_command(&fs, &tok(&["j", "0", "0", "0", "yes_sir"]), &cs));
        assert_eq!(a.table.len(), 1);

        // The HUD's scoreboard command, not ours.
        assert!(!a.on_server_command(&fs, &tok(&["b", "1"]), &cs));
        assert!(!a.on_server_command(&fs, &[], &cs));
    }

    #[test]
    fn ambient_keeps_a_reserved_identity_and_restarts_when_lost() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        a.set_listener(Vec3::ZERO, Vec3::X, -Vec3::Y, Vec3::Z, 5);
        play_ambient(&mut a, &fs, "ambient_mp_carentan");
        let id = ambient_voice(&a).unwrap();

        // `player_out_of_ammo` has a `local` row; on a shared
        // `(ps_entity, Local)` identity it would replace the ambient.
        for _ in 0..8 {
            a.play(&fs, Cue::on("player_out_of_ammo", 5, Vec3::ZERO));
        }
        assert!(a.table.looping(id).is_some(), "the ambient was replaced");

        // No handles on a silent system, so `step` reaps every voice.
        a.step(&HashMap::new(), &HashMap::new());
        assert!(a.table.looping(id).is_none());
        a.ambient_configstring(&fs, "n\\ambient_mp_carentan\\t\\50", 50);
        assert_ne!(ambient_voice(&a).unwrap(), id);
        assert_eq!(a.table.len(), 1);
    }

    #[test]
    fn loop_retries_do_not_inflate_the_counters() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        let far = Vec3::splat(50_000.0);
        let row = &a.aliases.get("bomb_tick").unwrap()[0];
        assert!(row.channel.spatial && row.dist.1 < far.length());

        let mut cs = vec![String::new(); 800];
        cs[CS_LAYOUT_V1.sounds() + 3] = "bomb_tick".to_string();
        cs[CS_LAYOUT_V1.sounds() + 4] = "no_such_loop_alias".to_string();
        let mut loops = BTreeMap::new();
        loops.insert(12u32, (3, far));
        loops.insert(13u32, (4, Vec3::ZERO));
        for _ in 0..3 {
            a.set_loop_sounds(&fs, &cs, &loops);
        }
        let s = a.stats();
        assert_eq!((s.culled, s.misses), (0, 0));
        assert!(a.loops.entity.is_empty());
        assert_eq!(a.table.len(), 0);
    }

    #[test]
    fn non_finite_cue_positions_are_rejected() {
        let (fs, mut a) = system(ROWS, "mp_carentan");
        a.play(&fs, Cue::new("step_run_dirt", Source::Point(Vec3::NAN)));
        a.play(
            &fs,
            Cue::on("step_run_dirt", 7, Vec3::new(0.0, f32::INFINITY, 0.0)),
        );
        let s = a.stats();
        assert_eq!((s.culled, s.misses, s.plays), (2, 0, 0));
        assert_eq!(a.table.len(), 0);
        // Rejected ahead of the pick, so the no-repeat state is untouched.
        assert!(!a.last_pick.contains_key("step_run_dirt"));
    }

    /// A mono 16-bit wav of `n` silent samples.
    fn silent_wav(n: u32) -> Vec<u8> {
        let mut w = Vec::new();
        let data = n * 2;
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&22050u32.to_le_bytes());
        w.extend_from_slice(&44100u32.to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&data.to_le_bytes());
        w.resize(w.len() + data as usize, 0);
        w
    }

    /// `net/snapshots-uo-{tank,jeep,overheat}.bin` on the rows of UO's
    /// `gmi_mp_vehicles_ge.csv` (coduo-diff.md 19.6, "Captures").
    #[test]
    fn the_uo_vehicle_captures_blend_the_engines_and_the_mg_loops() {
        let p = &vcod_common::net::protocol::PROTOCOL_V22;
        let mut fs = Pk3Fs::empty();
        // The stock rows, `pakuo` `soundaliases/gmi_mp_vehicles_ge.csv`.
        let csv = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop,masterslave,loadspec,subtitle\n\
              panzerIV_idle_low,,vehicles/tank_02_idle.wav,0,,1,,300,3500,,,,,,looping,,,\n\
              panzerIV_idle_high,,vehicles/tank_02_idle.wav,0.75,,1,,300,3500,,,,,,looping,,,\n\
              panzerIV_engine_low,,vehicles/tank_03_move.wav,0,,1,,400,4500,,,,,,looping\n\
              panzerIV_engine_high,,vehicles/tank_03_move.wav,1.5,,1,,400,4500,,,,,,looping\n\
              jeep_idle_low,,vehicles/jeep_idle01.wav,0,,1,,150,2000,,,voice,,,looping\n\
              jeep_idle_high,,vehicles/jeep_idle01.wav,0.8,,1,,150,2000,,,voice,,,looping\n\
              jeep_engine_low,,vehicles/jeep_move01.wav,0.2,,0.75,,350,3500,,,voice,,,looping\n\
              jeep_engine_high,,vehicles/jeep_move01.wav,2.5,,1.25,,350,3500,,,voice,,,looping\n\
              weap_mg42_loop,1,weapons/mg42/mg42_loop02.wav,1.25,1.4,1,1.07,10,3500,0,1800,weapon,,,looping\n\
              weap_mg42_loop,2,weapons/mg42/mg42_loop.wav,1,1.2,1,1.07,10,8500,1800,8500,weapon,,,looping\n\
              weap_mg34_loop,1,weapons/mg34/mg34_loop01.wav,1.4,1.5,1,1.1,50,3500,0,1800,weapon,,,looping\n\
              weap_mg34_loop,2,weapons/mg34/mg34_loop01_distant.wav,0.85,0.95,1,1.1,7,8500,1800,8500,weapon,,,looping\n";
        for f in [
            "vehicles/tank_02_idle.wav",
            "vehicles/tank_03_move.wav",
            "vehicles/jeep_idle01.wav",
            "vehicles/jeep_move01.wav",
            "weapons/mg42/mg42_loop02.wav",
            "weapons/mg34/mg34_loop01.wav",
        ] {
            fs.overlay(&format!("sound/{f}"), silent_wav(64));
        }
        let mut seen = HashMap::<String, usize>::new();
        for (tag, map) in [
            ("uo-tank", "mp_cassino"),
            ("uo-jeep", "mp_peaks"),
            ("uo-overheat", "mp_cassino"),
        ] {
            let mut a = silent(&fs, 0);
            a.aliases_all = AliasTable::parse_csv(csv, "gmi_mp_vehicles_ge.csv");
            a.set_protocol(p);
            a.on_gamestate(map);
            let h = vcod_common::net::huffman::Huffman::new();
            let gs_data = vcod_common::testing::fixture(&format!("net/gamestate-{tag}.bin"));
            let gs = vcod_common::net::gamestate::parse(
                &mut vcod_common::net::msg::MsgReader::new(&gs_data[4..], &h),
                p,
            )
            .unwrap();
            let frames = vcod_common::testing::fixture_frames(
                p,
                &format!("net/gamestate-{tag}.bin"),
                &format!("net/snapshots-{tag}.bin"),
            );
            for pair in frames.windows(2) {
                let (older, newer) = (&pair[0].snapshot, &pair[1].snapshot);
                // Beside the blends' vehicle, inside every row's `dist_max`.
                let eye = older
                    .entities
                    .values()
                    .find(|e| e.field_i32(p, "eType") == 9 && e.field_i32(p, "eventParm") != 0)
                    .and_then(|e| {
                        older
                            .entities
                            .get(&(e.field_i32(p, "otherEntityNum") as u32))
                    })
                    .map_or(Vec3::ZERO, |e| Vec3::from(e.origin(p)) + Vec3::Z * 60.0);
                a.set_listener(eye, Vec3::X, Vec3::NEG_Y, Vec3::Z, 0);
                let pos: HashMap<u32, Vec3> = older
                    .entities
                    .iter()
                    .map(|(&n, e)| (n, Vec3::from(e.origin(p))))
                    .collect();
                a.step_sound_blends(&fs, p, (older, newer, 0.0), (&gs.configstrings, &[]), &pos);
                let t = older.server_time;
                // A blend linked with no aliases yet plays nothing.
                let blends: Vec<u32> = older
                    .entities
                    .iter()
                    .filter(|(_, e)| {
                        e.field_i32(p, "eType") == 9
                            && e.field_i32(p, "eventParm") != 0
                            && e.field_i32(p, "_union.scale") != 0
                    })
                    .map(|(&n, _)| n)
                    .collect();
                let mut live: Vec<u32> = a.loops.blends.keys().copied().collect();
                live.sort();
                assert_eq!(live, blends, "{tag} at {t}");
                for n in blends {
                    let e = &older.entities[&n];
                    let v = &a.loops.blends[&n];
                    let owner = e.field_i32(p, "otherEntityNum") as u32;
                    let at = match a.table.source(v.id) {
                        Some(Source::Entity { num, pos }) if num == n => Some(pos),
                        _ => None,
                    };
                    assert_eq!(at, pos.get(&owner).copied(), "{tag} {n} at {t}");
                    *seen.entry(v.aliases.join("+")).or_default() += 1;
                    let b = e.field_f32(p, "angles2[1]");
                    let (vol, pitch) = match v.aliases[0].as_str() {
                        "panzerIV_idle_low" => (0.75 * b, 1.0),
                        "panzerIV_engine_low" => (1.5 * b, 1.0),
                        "jeep_idle_low" => (0.8 * b, 1.0),
                        "jeep_engine_low" => (0.2 + 2.3 * b, 0.75 + 0.5 * b),
                        _ => continue,
                    };
                    let got = a.table.volume(v.id).unwrap();
                    let want = vol * VOLUME_SCALE;
                    assert!((got - want).abs() < 1e-5, "{tag} {n} at {t}: {got} {want}");
                    assert!(
                        (v.pitch - f64::from(pitch)).abs() < 1e-5,
                        "{tag} {n} at {t}"
                    );
                }
            }
        }
        for pair in [
            "panzerIV_idle_low+panzerIV_idle_high",
            "panzerIV_engine_low+panzerIV_engine_high",
            "jeep_idle_low+jeep_idle_high",
            "jeep_engine_low+jeep_engine_high",
            "weap_mg42_loop+weap_mg42_loop",
            "weap_mg34_loop+weap_mg34_loop",
        ] {
            assert!(
                seen.get(pair).copied().unwrap_or(0) > 10,
                "{pair}: {seen:?}"
            );
        }
    }

    /// `net/snapshots-uo-tank.bin` on `gmi_mp_artillery.csv`'s
    /// `artillery_whiz_low` and `_high`.
    #[test]
    fn the_uo_tank_capture_shell_whizzes_in_flight() {
        use crate::fx::registry::uo_captures::weapons;
        let p = &vcod_common::net::protocol::PROTOCOL_V22;
        let mut fs = Pk3Fs::empty();
        let csv = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop,masterslave,loadspec,subtitle\n\
              artillery_whiz_low,,whizbys/artillery_whiz14.wav,1.3,,0.97,,200,6000,,,item,,,looping\n\
              artillery_whiz_high,,whizbys/artillery_whiz14.wav,0.4,,1,,200,6000,,,item,,,looping\n";
        fs.overlay("sound/whizbys/artillery_whiz14.wav", silent_wav(64));
        let mut a = silent(&fs, 0);
        a.aliases_all = AliasTable::parse_csv(csv, "gmi_mp_artillery.csv");
        a.set_protocol(p);
        a.on_gamestate("mp_cassino");
        let weapons = weapons("uo-tank");
        let frames = vcod_common::testing::fixture_frames(
            p,
            "net/gamestate-uo-tank.bin",
            "net/snapshots-uo-tank.bin",
        );
        let (mut flying, mut ended) = (0, 0);
        let mut last: Vec<u32> = Vec::new();
        for pair in frames.windows(2) {
            let (older, newer) = (&pair[0].snapshot, &pair[1].snapshot);
            let shells: Vec<u32> = older
                .entities
                .iter()
                .filter(|(_, e)| {
                    e.field_i32(p, "eType") == vcod_common::net::flags::ET_MISSILE
                        && e.field_i32(p, "weapon") == 42
                })
                .map(|(&n, _)| n)
                .collect();
            // The listener stands 1000 units off the first shell's line.
            let eye = shells
                .first()
                .map(|n| Vec3::from(older.entities[n].origin(p)) + Vec3::Y * 1000.0)
                .unwrap_or(Vec3::ZERO);
            a.set_listener(eye, Vec3::X, Vec3::NEG_Y, Vec3::Z, 0);
            let pos: HashMap<u32, Vec3> = older
                .entities
                .iter()
                .map(|(&n, e)| (n, Vec3::from(e.origin(p))))
                .collect();
            a.step_sound_blends(&fs, p, (older, newer, 0.0), (&[], &weapons), &pos);
            let mut live: Vec<u32> = a.loops.blends.keys().copied().collect();
            live.sort();
            assert_eq!(live, shells, "at {}", older.server_time);
            for n in &shells {
                let v = &a.loops.blends[n];
                assert_eq!(v.aliases, ["artillery_whiz_low", "artillery_whiz_high"]);
                let e = &older.entities[n];
                let vel = vcod_common::net::trajectory::Trajectory::read(
                    e,
                    p,
                    vcod_common::net::trajectory::Trajectory::POS,
                )
                .delta;
                let b = blend::shell_blend(pos[n], vel, eye);
                let want = (1.3 + (0.4 - 1.3) * b) * VOLUME_SCALE;
                let got = a.table.volume(v.id).unwrap();
                assert!((got - want).abs() < 1e-5, "{n}: {got} {want}");
                flying += 1;
            }
            ended += last.iter().filter(|n| !shells.contains(n)).count();
            last = shells;
        }
        assert!(flying >= 1 && ended >= 1, "{flying} {ended}");
    }

    /// `net/snapshots-uo-mg.bin`: the mg34's 70 ms `fireTime` plus 51 ms
    /// bridges every gap between the shots.
    #[test]
    fn the_uo_mg_capture_holds_one_fire_loop_through_the_burst() {
        use crate::fx::registry::uo_captures::weapons;
        let p = &vcod_common::net::protocol::PROTOCOL_V22;
        let fs = Pk3Fs::empty();
        let mut a = silent(&fs, 0);
        a.set_protocol(p);
        let weapons = weapons("uo-mg");
        let none = HashMap::new();
        let mut tracker = vcod_common::net::events::EventTracker::new();
        let mut last_time = None;
        let mut shots = Vec::new();
        let mut running = Vec::new();
        for f in vcod_common::testing::fixture_frames(
            p,
            "net/gamestate-uo-mg.bin",
            "net/snapshots-uo-mg.bin",
        ) {
            let t = f.snapshot.server_time;
            if let Some(last) = last_time {
                a.step_fire_loops(&fs, &weapons, (t - last) as f32, &none, &HashMap::new());
            }
            last_time = Some(t);
            for ev in tracker.drain(&f.snapshot, p) {
                if ev.event == crate::fx::registry::EV_FIRE_WEAPON && ev.weapon == 26 {
                    shots.push(t);
                    a.start_fire_loop(&ev, &weapons);
                }
            }
            running.push((t, !a.loops.fire.is_empty()));
        }
        let (first, last) = (shots[0], *shots.last().unwrap());
        assert!(shots.len() >= 30, "{} shots", shots.len());
        for (t, on) in running {
            assert_eq!(on, (first..=last + 100).contains(&t), "at {t}");
        }
    }

    #[test]
    fn a_uo_body_holds_its_fire_loop_past_the_last_shot() {
        let fs = Pk3Fs::empty();
        let mut a = silent(&fs, 0);
        let weapons = [
            None,
            None,
            None,
            None,
            cues::tests::armed(WeaponSounds {
                loop_fire: Some("weap_mg34_loop".into()),
                stop_fire: Some("weap_mg34_cooldown".into()),
                fire_time_ms: 100.0,
                ..Default::default()
            }),
        ];
        let shot = GameEvent {
            event: crate::fx::registry::EV_FIRE_WEAPON,
            entity_num: 3,
            client_num: 3,
            weapon: 4,
            e_type: vcod_common::net::flags::ET_PLAYER,
            ..GameEvent::default()
        };
        let none = HashMap::new();
        a.start_fire_loop(&shot, &weapons);
        assert!(a.loops.fire.is_empty(), "1.1 plays no loop");
        a.set_protocol(&vcod_common::net::protocol::PROTOCOL_V22);
        a.start_fire_loop(&shot, &weapons);
        a.step_fire_loops(&fs, &weapons, 100.0, &none, &HashMap::new());
        a.start_fire_loop(&shot, &weapons);
        a.step_fire_loops(&fs, &weapons, 150.0, &none, &HashMap::new());
        assert_eq!(a.loops.fire[&3].left, 1.0);
        a.step_fire_loops(&fs, &weapons, 1.0, &none, &HashMap::new());
        assert!(a.loops.fire.is_empty());
        // The loop starts at the body's `tag_flash`, else where it stands.
        let flash = Vec3::new(40.0, 10.0, 50.0);
        let muzzles = HashMap::from([(3, TagPose::along(flash, Vec3::X))]);
        let at = HashMap::from([(3, Vec3::new(0.0, 0.0, 0.0)), (6, Vec3::ONE)]);
        assert_eq!(
            a.fire_loop_source(3, &at, &muzzles),
            Source::Tag { num: 3, pos: flash }
        );
        assert_eq!(
            a.fire_loop_source(6, &at, &muzzles),
            Source::Entity {
                num: 6,
                pos: Vec3::ONE
            }
        );
        // Mounted, the turret's own loop plays instead.
        a.start_fire_loop(
            &GameEvent {
                eflags: crate::turret::EF_MOUNTED,
                ..shot
            },
            &weapons,
        );
        assert!(a.loops.fire.is_empty());
    }

    /// 0x4523c0.
    #[test]
    fn a_uo_fire_loop_refreshes_to_its_rows_vol_min() {
        let mut fs = Pk3Fs::empty();
        fs.overlay("sound/a.wav", silent_wav(2205));
        let csv = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop,masterslave,loadspec,subtitle\n\
              weap_mg34_loop,,a.wav,1.25,1.4,0.95,1,10,7800,,,weapon,,,looping\n";
        let mut a = silent(&fs, 0);
        a.aliases_all = AliasTable::parse_csv(csv, "loop.csv");
        a.set_protocol(&vcod_common::net::protocol::PROTOCOL_V22);
        a.on_gamestate("mp_cassino");
        let weapons = [
            None,
            None,
            None,
            None,
            cues::tests::armed(WeaponSounds {
                loop_fire: Some("weap_mg34_loop".into()),
                fire_time_ms: 100.0,
                ..Default::default()
            }),
        ];
        a.loops.fire.insert(
            3,
            FireLoop {
                weapon: 4,
                left: 1000.0,
                voice: None,
            },
        );
        let at = HashMap::from([(3, Vec3::X * 100.0)]);
        let scale = a.profile.volume_scale;
        let mut drawn = Vec::new();
        for _ in 0..8 {
            a.loops.fire.get_mut(&3).unwrap().voice = None;
            a.step_fire_loops(&fs, &weapons, 1.0, &at, &HashMap::new());
            let id = a.loops.fire[&3].voice.unwrap();
            drawn.push(a.table.volume(id).unwrap() / scale);
            a.step_fire_loops(&fs, &weapons, 1.0, &at, &HashMap::new());
            assert_eq!(a.loops.fire[&3].voice, Some(id), "one voice");
            assert!((a.table.volume(id).unwrap() / scale - 1.25).abs() < 1e-6);
            a.stop_voice(id);
        }
        assert!(drawn.iter().any(|v| *v > 1.26), "the start draws {drawn:?}");
        // Many bodies draw in the entities' order.
        for n in 10..30 {
            let (weapon, left, voice) = (4, 1000.0, None);
            let l = FireLoop {
                weapon,
                left,
                voice,
            };
            a.loops.fire.insert(n, l);
        }
        a.step_fire_loops(&fs, &weapons, 1.0, &at, &HashMap::new());
        let ids: Vec<_> = (10..30).map(|n| a.loops.fire[&n].voice.unwrap()).collect();
        assert!(ids.is_sorted(), "{ids:?}");
    }

    /// 0x452870.
    #[test]
    fn a_uo_fire_loop_past_dist_max_ends_and_restarts_in_range() {
        let mut fs = Pk3Fs::empty();
        fs.overlay("sound/a.wav", silent_wav(2205));
        let csv = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop,masterslave,loadspec,subtitle\n\
              weap_mg34_loop,,a.wav,1.25,1.4,0.95,1,10,500,,,weapon,,,looping\n";
        let mut a = silent(&fs, 0);
        a.aliases_all = AliasTable::parse_csv(csv, "loop.csv");
        a.set_protocol(&vcod_common::net::protocol::PROTOCOL_V22);
        a.on_gamestate("mp_cassino");
        let weapons = [
            None,
            None,
            None,
            None,
            cues::tests::armed(WeaponSounds {
                loop_fire: Some("weap_mg34_loop".into()),
                fire_time_ms: 100.0,
                ..Default::default()
            }),
        ];
        a.loops.fire.insert(
            3,
            FireLoop {
                weapon: 4,
                left: 1000.0,
                voice: None,
            },
        );
        let listener = a.listener.pos;
        let at = |d: f32| HashMap::from([(3, listener + Vec3::X * d)]);
        let none = HashMap::new();
        a.step_fire_loops(&fs, &weapons, 1.0, &at(100.0), &none);
        let id = a.loops.fire[&3].voice.unwrap();
        a.step_fire_loops(&fs, &weapons, 1.0, &at(500.0), &none);
        assert!(a.table.looping(id).is_some(), "kept at exactly dist_max");
        a.step_fire_loops(&fs, &weapons, 1.0, &at(501.0), &none);
        assert!(a.table.looping(id).is_none(), "ended past dist_max");
        a.step_fire_loops(&fs, &weapons, 1.0, &at(501.0), &none);
        assert!(a.table.ids().is_empty(), "no restart out of range");
        a.step_fire_loops(&fs, &weapons, 1.0, &at(100.0), &none);
        let again = a.loops.fire[&3].voice.unwrap();
        assert!(a.table.looping(again).is_some(), "restarted in range");
    }

    /// `net/snapshots-uo-bazooka.bin` (coduo-diff.md 19): eight snapshots as
    /// `eType` 4. The stock row is `null.wav`, so retail's round flies silent.
    #[test]
    fn the_uo_bazooka_capture_plays_its_projectile_sound_in_flight() {
        let p = &vcod_common::net::protocol::PROTOCOL_V22;
        let mut fs = Pk3Fs::empty();
        fs.overlay(
            "weapons/mp/bazooka_mp",
            b"WEAPONFILE\\weaponType\\projectile\\projectileSound\\weap_panzerfaust_projectile"
                .to_vec(),
        );
        fs.overlay("sound/weapons/rocket_loop.wav", silent_wav(64));
        let header = "name,sequence,file,vol_min,vol_max,pitch_min,pitch_max,dist_min,dist_max,lod_min,lod_max,channel,type,probability,loop,masterslave,loadspec,subtitle\n";
        // The stock row, `pakuo` `soundaliases/generic_mp_sound.csv`.
        let stock = "weap_panzerfaust_projectile,,null.wav,1.14,1.25,,,7,500,,,auto,,,looping\n";
        let audible = stock.replace("null.wav", "weapons/rocket_loop.wav");
        let gs = vcod_common::testing::fixture_gamestate(p, "net/gamestate-uo-bazooka.bin");
        let weapons = vcod_common::weapon_table::from_configstring(&fs, &gs.configstrings[7]);
        let frames = vcod_common::testing::fixture_frames(
            p,
            "net/gamestate-uo-bazooka.bin",
            "net/snapshots-uo-bazooka.bin",
        );
        for (row, heard) in [(audible.as_str(), true), (stock, false)] {
            let mut a = silent(&fs, 0);
            a.aliases_all =
                AliasTable::parse_csv(&format!("{header}{row}"), "generic_mp_sound.csv");
            a.set_protocol(p);
            a.on_gamestate("mp_cassino");
            a.mock_mixer();
            let (mut flying, mut voice) = (0, None);
            for (i, f) in frames.iter().enumerate() {
                // The frame draws it on its way, not at its launch.
                let drawn = HashMap::from([(158, Vec3::X * 40.0 * i as f32)]);
                let missiles = missile_sounds(p, &f.snapshot, &drawn);
                // On the round, inside the row's 500 `dist_max`.
                let eye = missiles.get(&158).map_or(Vec3::ZERO, |&(_, pos)| pos);
                a.set_listener(eye, Vec3::X, Vec3::NEG_Y, Vec3::Z, 0);
                a.set_projectile_sounds(&fs, &weapons, &missiles);
                a.step(&drawn, &HashMap::new());
                assert!(missiles.keys().all(|&n| n == 158));
                if missiles.is_empty() || !heard {
                    assert!(a.loops.projectiles.is_empty());
                    assert_eq!(a.table.len(), 0);
                    continue;
                }
                flying += 1;
                let id = a.loops.projectiles[&158].links[0].id;
                assert_eq!(*voice.get_or_insert(id), id, "one voice for the flight");
                let at = a.table.source(id).map(|s| s.pos());
                assert_eq!(at, drawn.get(&158).copied(), "off its rocket");
            }
            assert_eq!(flying, if heard { 8 } else { 0 });
            assert_eq!(a.stats.misses, 0);
        }
    }

    #[test]
    fn reopen_keeps_a_cod4_zone_table() {
        let csv = "name,file\nweap_m4_fire,weapons/m4.wav\n";
        let fs = Pk3Fs::empty();
        let mut a = cod4_silent();
        a.set_cod4_aliases(AliasTable::parse_csv(csv, "zone"));
        a.on_gamestate("mp_crash");
        assert!(a.aliases.get("weap_m4_fire").is_some());
        a.reopen(&fs);
        assert!(a.aliases_all.get("weap_m4_fire").is_some());
        assert!(a.aliases.get("weap_m4_fire").is_some());
    }

    #[test]
    fn a_cod4_table_drops_the_old_search_paths_decodes() {
        use crate::audio::bank::tests::wav;
        let mut fs = Pk3Fs::empty();
        fs.overlay("sound/weapons/shot.wav", wav(100));
        let mut a = cod4_silent();
        a.set_cod4_aliases(AliasTable::default());
        assert_eq!(
            a.bank.get(&fs, "weapons/shot.wav").unwrap().frames.len(),
            100
        );
        fs.overlay("sound/weapons/shot.wav", wav(200));
        a.warned_loops.insert("hum".into());
        a.set_cod4_aliases(AliasTable::default());
        assert!(a.warned_loops.is_empty(), "a loop the new paks lack too");
        assert_eq!(
            a.bank.get(&fs, "weapons/shot.wav").unwrap().frames.len(),
            200
        );
    }

    /// A silent system over a CoD2 table of `csv`, on mp_toujane.
    fn cod2_silent(csv: &str) -> AudioSystem {
        let ctx = cod2::Ctx {
            groups: &[],
            curves: &[],
        };
        let profile = AudioProfile {
            volume_scale: 1.0,
            ..AudioProfile::COD2
        };
        let opts = AudioOpts {
            enabled: false,
            volume: 1.0,
            rate: 0,
        };
        let mut a = AudioSystem::build(opts, cod2::parse_csv(csv, "t.csv", &ctx), profile);
        a.on_gamestate("mp_toujane");
        a
    }

    #[test]
    fn an_ambient_asked_for_every_frame_fails_and_logs_once() {
        let mut fs = Pk3Fs::empty();
        let csv = "name,file,vol_min,channel,type,loop\n\
                   amb,ambient/gone.mp3,0.8,local,streamed,looping\n";
        let frames = |a: &mut AudioSystem, fs: &Pk3Fs| {
            for _ in 0..5 {
                play_ambient(a, fs, "amb");
                a.step(&HashMap::new(), &HashMap::new());
            }
        };
        let mut a = cod2_silent(csv);
        a.mock_mixer();
        frames(&mut a, &fs);
        assert_eq!(a.stats().decode_failures, 1);
        fs.overlay("sound/ambient/gone.mp3", b"not a sound".to_vec());
        a.restart(&fs, 0);
        frames(&mut a, &fs);
        assert_eq!(a.stats().decode_failures, 1, "the new bank tried again");
    }

    /// `secs` of 60 fps frames, the mock device playing or `dead`; what the player is told.
    fn frames(a: &mut AudioSystem, fs: &Pk3Fs, secs: f32, dead: bool) -> Vec<&'static str> {
        let mut told = Vec::new();
        for _ in 0..(secs * 60.0) as usize {
            if !dead {
                a.pump_mixer(1.0 / 60.0);
            }
            told.extend(a.watch_device(fs, 1000.0 / 60.0));
            a.step(&HashMap::new(), &HashMap::new());
        }
        told
    }

    /// `amb`, a streamed loop, on a mock device.
    fn on_a_device() -> (AudioSystem, Pk3Fs) {
        let rows = "amb,,a.wav,1,,1,,,,,,local,streamed,,looping\n\
                    music_mainmenu,,a.wav,1,,1,,,,,,local,streamed,,looping,,menu\n";
        let (fs, mut a) = system(rows, "mp_carentan");
        a.mock_mixer();
        (a, fs)
    }

    /// How many voices have a sound on the mixer.
    fn playing(a: &AudioSystem) -> usize {
        a.table
            .ids()
            .iter()
            .filter(|id| a.handles.contains_key(*id))
            .count()
    }

    #[test]
    fn snd_restart_opens_the_device_again() {
        let (mut a, fs) = on_a_device();
        a.on_gamestate("mp_crash");
        play_ambient(&mut a, &fs, "amb");
        frames(&mut a, &fs, 0.1, false);
        a.pump_mixer(0.1);
        a.restart(&fs, 0);
        assert!(!a.manager.as_mut().unwrap().beat(), "a new mixer");
        a.pump_mixer(0.1);
        assert_eq!(playing(&a), 1);
        a.mock = Some(false);
        a.restart(&fs, 0);
        assert!(a.enabled());
        assert_eq!(playing(&a), 1);
        // Without a mixer the restart is the way back.
        a.manager = None;
        a.mock = Some(true);
        a.restart(&fs, 0);
        assert_eq!(playing(&a), 1);
    }

    #[test]
    fn a_lost_device_comes_back_with_the_ambient() {
        let (mut a, fs) = on_a_device();
        a.on_gamestate("mp_crash");
        play_ambient(&mut a, &fs, "amb");
        // CoD1's `ambientStop`, past which it plays on.
        a.ambient_configstring(&fs, "t\\50", 0);
        a.sound_fade(0.5, 1);
        frames(&mut a, &fs, 5.0, false);
        assert_eq!((playing(&a), a.watch.retry_ms), (1, 0.0));
        let told = frames(&mut a, &fs, 3.5, true);
        assert!(told.is_empty(), "another device takes over: {told:?}");
        frames(&mut a, &fs, 0.1, false);
        assert_eq!((playing(&a), a.watch.retry_ms), (1, 0.0));
        a.mock = Some(false);
        let told = frames(&mut a, &fs, 2.5, true);
        assert!(a.enabled() && told.is_empty(), "a stall is no loss yet");
        assert_eq!(frames(&mut a, &fs, 1.0, true), [DEVICE_LOST]);
        assert!(!a.enabled() && a.table.is_empty());
        a.mock = Some(true);
        frames(&mut a, &fs, 2.0, false);
        assert_eq!((playing(&a), a.watch.retry_ms), (1, 0.0));
        assert_eq!(a.music.fade.level, 0.5);
        // Gone for good, it is looked for every 30 s at last.
        a.mock = Some(false);
        let told = frames(&mut a, &fs, 70.0, true);
        assert_eq!(told, [DEVICE_LOST], "a loss is told once, not each try");
        assert_eq!(a.watch.retry_ms, RETRY_MS.1);
    }

    #[test]
    fn a_device_found_in_the_menu_plays_its_music() {
        let (mut a, fs) = on_a_device();
        a.manager = None;
        a.mock = Some(false);
        a.on_gamestate("menu");
        a.play_menu(&fs, "music_mainmenu").unwrap();
        let told = frames(&mut a, &fs, 4.0, true);
        assert_eq!(told, [NO_DEVICE], "no device at the start");
        assert_eq!(a.table.len(), 0);
        a.mock = Some(true);
        frames(&mut a, &fs, 5.0, false);
        assert_eq!(playing(&a), 1);
        a.on_gamestate("mp_crash");
        assert_eq!(a.menu_loop, None);
    }

    #[test]
    fn a_system_without_audio_stays_silent() {
        let fs = Pk3Fs::empty();
        let mut a = silent(&fs, 0);
        frames(&mut a, &fs, 60.0, false);
        a.restart(&fs, 0);
        assert!(!a.enabled() && a.watch.silent_ms == 0.0);
    }

    /// `SND_PlayAmbientAlias` (cod2-sound.md 7.3).
    #[test]
    fn cod2_ambients_crossfade() {
        let fs = Pk3Fs::empty();
        let csv = "name,file,vol_min,channel,type,loop\n\
                   amb_a,ambient/a.mp3,0.8,local,streamed,looping\n\
                   amb_b,ambient/b.mp3,0.6,local,streamed,looping\n\
                   amb_b_quiet,ambient/b.mp3,0.2,local,streamed,looping\n";
        let mut a = cod2_silent(csv);
        a.crossfade_ambient(&fs, "n\\amb_a\\t\\0", Some("amb_a"), 0);
        let first = ambient_voice(&a).unwrap();
        assert_eq!(a.table.volume(first), Some(0.8));
        assert_eq!(a.table.entity(first), Some(cues::AMBIENT_SLOTS[0]));
        // The same text again is not a new `CG_StartAmbient`.
        a.crossfade_ambient(&fs, "n\\amb_a\\t\\0", Some("amb_a"), 0);
        assert_eq!(a.table.len(), 1);
        a.crossfade_ambient(&fs, "n\\amb_b\\t\\2000", Some("amb_b"), 1000);
        let second = ambient_voice(&a).unwrap();
        assert_eq!(a.table.entity(second), Some(cues::AMBIENT_SLOTS[2]));
        assert_eq!(a.table.volume(second), Some(0.0));
        a.advance_fades(500.0);
        assert!((a.table.volume(first).unwrap() - 0.4).abs() < 1e-5);
        assert!((a.table.volume(second).unwrap() - 0.3).abs() < 1e-5);
        a.advance_fades(600.0);
        assert_eq!(a.table.volume(first), None);
        assert_eq!(a.table.volume(second), Some(0.6));
        // Same file, loop, pitch and channel: the volume ramps, no restart.
        a.crossfade_ambient(&fs, "n\\amb_b_quiet\\t\\4000", Some("amb_b_quiet"), 400);
        assert_eq!(ambient_voice(&a), Some(second));
        a.advance_fades(200.0);
        assert!((a.table.volume(second).unwrap() - 0.4).abs() < 1e-5);
        a.advance_fades(300.0);
        assert!((a.table.volume(second).unwrap() - 0.2).abs() < 1e-5);
        // `ambientStop`: nothing to pick, nothing changes.
        a.crossfade_ambient(&fs, "t\\5000", None, 1000);
        a.advance_fades(2000.0);
        assert_eq!(a.table.volume(second), Some(0.2));
        // A cut (fade 0) stops the old track at once.
        a.crossfade_ambient(&fs, "n\\amb_a\\t\\6000", Some("amb_a"), 0);
        assert_eq!(a.table.volume(second), None);
        assert_eq!(a.table.len(), 1);
    }

    /// A script's mix, the breath's and the shock's by priority (cod2-sound.md 7.12, 7.13).
    #[test]
    fn a_scripts_reverb_and_volumes_keep_their_priority() {
        let mut fs = Pk3Fs::empty();
        fs.overlay("sound/a.wav", silent_wav(22050));
        let csv = "name,file,channel,loop\ngun,a.wav,local,looping\ntune,a.wav,music,looping\n";
        let start = || {
            let mut a = cod2_silent(csv);
            for alias in ["gun", "tune"] {
                a.play(&fs, Cue::new(alias, Source::Point(Vec3::ZERO)));
            }
            a
        };
        let mut record = [1.0; 33];
        record[alias::Channel::Local as usize] = 0.5;
        let send = |a: &mut AudioSystem, text: &str| {
            let words = vcod_common::text::cmd_tokenize(vcod_common::game::Game::Cod2, text);
            if let Some(c) = MixCommand::parse(&words) {
                a.mix_command(&fs, c, |i| (i == 1).then_some(record));
            }
        };
        // The gains of `gun` and `tune` and the room, `ms` on.
        let hear = |a: &mut AudioSystem, ms: f32| {
            a.advance_fades(ms);
            let gain = a.mix();
            let of = |n: &str| gain.iter().find(|(r, _)| r.name == n).unwrap().1;
            [of("gun"), of("tune"), a.room_wet].map(|v| (v * 1000.0).round() / 1000.0)
        };
        let shock = |a: &mut AudioSystem, room: &str| {
            let mix = ShockMix::Hold {
                volumes: [0.1; 33],
                room: room.into(),
                wet: 0.9,
                fade_ms: 0,
            };
            a.shock_sound(&Pk3Fs::empty(), &mix, None, None, "");
        };
        let calm = |a: &mut AudioSystem, fade_ms| {
            let mix = ShockMix::Release { fade_ms };
            a.shock_sound(&Pk3Fs::empty(), &mix, None, None, "");
        };

        let mut a = start();
        send(&mut a, "E 2 1 1");
        assert_eq!(hear(&mut a, 500.0), [0.75, 1.0, 0.0], "half of its fade");
        assert_eq!(hear(&mut a, 600.0), [0.5, 1.0, 0.0]);
        send(&mut a, "r 1 \"hall\" 1 0.4 0");
        a.breath_volumes(Some([0.2; 33]));
        assert_eq!(hear(&mut a, 16.0), [0.5, 1.0, 0.4], "the breath is under 2");
        shock(&mut a, "underwater");
        assert_eq!(hear(&mut a, 16.0), [0.1, 0.1, 0.9], "the shock is over 2");
        send(&mut a, "E 2 1 0");
        assert_eq!(hear(&mut a, 16.0), [0.1, 0.1, 0.9], "2 waits its turn");
        shock(&mut a, "generic");
        assert_eq!(hear(&mut a, 16.0), [0.1, 0.1, 0.0], "a dry shock");
        calm(&mut a, 1000);
        assert_eq!(
            hear(&mut a, 500.0),
            [0.3, 0.55, 0.2],
            "back to the script's"
        );
        calm(&mut a, 484);
        assert_eq!(hear(&mut a, 600.0), [0.5, 1.0, 0.4]);
        send(&mut a, "F 2 0");
        send(&mut a, "D 1 1");
        assert_eq!(hear(&mut a, 500.0), [0.2, 0.2, 0.2], "the breath's turn");
        a.breath_volumes(None);
        assert_eq!(hear(&mut a, 600.0), [1.0, 1.0, 0.0]);
        send(&mut a, "E 1 0 0");
        assert_eq!(hear(&mut a, 16.0), [0.0, 0.0, 0.0], "no record");
        a.breath_volumes(None);
        assert_eq!(hear(&mut a, 16.0), [1.0, 1.0, 0.0], "the breath's priority");

        let ends = |case: &str, end: &dyn Fn(&mut AudioSystem), left: [f32; 2]| {
            let mut a = start();
            send(&mut a, "E 3 1 0");
            send(&mut a, "r 2 \"hall\" 1 0.4 0");
            hear(&mut a, 16.0);
            end(&mut a);
            a.advance_fades(16.0);
            let local = a.channel_levels.levels()[alias::Channel::Local as usize];
            assert_eq!([local, a.room_wet], left, "{case}");
        };
        ends("a level", &|a| a.on_gamestate("mp_burgundy"), [1.0, 0.0]);
        ends("a round", &|a| a.stop_all(), [1.0, 0.0]);
        ends("vid_restart", &|a| a.stop_for_vid_restart(), [1.0, 0.4]);
        ends("snd_restart", &|a| a.restart(&fs, 0), [0.5, 0.4]);

        for bad in [
            "r 1 \"x\" 1 1e39 1e39",
            "r 1 \"x\" 1 -1e39 -1e39",
            "r -1 \"x\" 1 1 0",
            "D 0 0",
            "D 1 1e39",
            "E 9 1 0",
            "E 1 99999999999 0",
            "F -1 1e39",
        ] {
            let mut a = start();
            send(&mut a, bad);
            a.advance_fades(f32::MAX);
            let l = [a.room_levels.levels()[0], a.channel_levels.levels()[0]];
            assert!(l.iter().all(|v| (0.0..=1.0).contains(v)), "{bad}: {l:?}");
        }
    }

    #[test]
    fn cod2_rows_queue_their_subtitles() {
        let mut fs = Pk3Fs::empty();
        fs.overlay("sound/vo/a.wav", silent_wav(64));
        fs.overlay("sound/vo/c.wav", silent_wav(22050));
        let csv = "name,file,subtitle,channel,pitch_min,pitch_max,type\n\
                   vo_a,vo/a.wav,SUBTITLE_VO_A,local,,,\n\
                   vo_b,vo/a.wav,,local,,,\n\
                   vo_c,vo/c.wav,SUBTITLE_VO_C,local,0.25,0.25,\n\
                   vo_d,vo/c.wav,SUBTITLE_VO_D,local,0.25,0.25,streamed\n";
        let mut a = cod2_silent(csv);
        let cue = |alias: &str| Cue::new(alias, Source::Point(Vec3::ZERO));
        assert!(a.play(&fs, cue("vo_a")).is_some());
        assert!(a.play(&fs, cue("vo_b")).is_some());
        assert_eq!(
            a.take_subtitles(),
            [("SUBTITLE_VO_A".to_string(), SUBTITLE_MIN_MS)]
        );
        assert!(a.take_subtitles().is_empty());
        // A second of sound, four at its pitch.
        a.play(&fs, cue("vo_c"));
        let ms = a.take_subtitles()[0].1;
        assert!((3900..=4000).contains(&ms), "{ms}");
        a.mock_mixer();
        a.play(&fs, cue("vo_d"));
        let ms = a.take_subtitles()[0].1;
        assert!((3900..=4000).contains(&ms), "streamed: {ms}");
        // The length a level load read holds: the play does not open the file for it.
        let mut a = cod2_silent(csv);
        a.prewarm(&fs);
        fs.overlay("sound/vo/c.wav", silent_wav(64));
        a.play(&fs, cue("vo_c"));
        let ms = a.take_subtitles()[0].1;
        assert!((3900..=4000).contains(&ms), "prewarmed: {ms}");
    }
}
