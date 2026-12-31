//! CoD2's shellshock records: `shock/<name>.shock` read into the 29 `cg_shock_*` dvars and built
//! into the record `play::shock` steps. The per-frame half is 1.1's (docs/research/cod2-hud.md 16).

use vcod_common::fguard;
use vcod_common::pk3::Pk3Fs;
use vcod_common::text::atoi;

use crate::audio::alias::ChannelVolumes;
use crate::audio::{AudioSystem, BREATH_ENTITY};
use crate::play::shock::{ShellShock, ShockParams, atof};
use glam::Vec3;
use vcod_common::text::parse_named;

/// One dvar of `_cg_shock_dvar_names` (Mac `.data` 0x34d680, 29 names):
/// its `CG_RegisterDvars` default and range.
#[derive(Clone, Copy)]
enum Dvar {
    Float(f32, f32, f32),
    Bool(bool),
    /// `cg_shock_soundRoomType` over `_cg_soundRoomTypes`, default `generic`.
    Room,
}

const NAMES: [(&str, Dvar); 29] = [
    ("cg_shock_screenBlendTime", Dvar::Float(0.4, 0.001, 10.0)),
    (
        "cg_shock_screenBlendFadeTime",
        Dvar::Float(1.0, 0.001, 10.0),
    ),
    ("cg_shock_viewKickPeriod", Dvar::Float(0.75, 0.001, 10.0)),
    ("cg_shock_viewKickRadius", Dvar::Float(0.05, 0.0, 1.0)),
    ("cg_shock_sound", Dvar::Bool(true)),
    ("cg_shock_soundFadeInTime", Dvar::Float(0.25, 0.001, 10.0)),
    ("cg_shock_soundFadeOutTime", Dvar::Float(2.5, 0.001, 10.0)),
    ("cg_shock_soundLoopFadeTime", Dvar::Float(1.5, 0.001, 10.0)),
    ("cg_shock_soundLoopEndDelay", Dvar::Float(-3.0, -10.0, 10.0)),
    ("cg_shock_soundRoomType", Dvar::Room),
    ("cg_shock_soundDryLevel", Dvar::Float(1.0, 0.0, 1.0)),
    ("cg_shock_soundWetLevel", Dvar::Float(0.5, 0.0, 1.0)),
    ("cg_shock_soundModEndDelay", Dvar::Float(2.0, -10.0, 10.0)),
    ("cg_shock_volume_auto", Dvar::Float(0.1, 0.0, 1.0)),
    ("cg_shock_volume_auto2d", Dvar::Float(0.1, 0.0, 1.0)),
    ("cg_shock_volume_menu", Dvar::Float(1.0, 0.0, 1.0)),
    ("cg_shock_volume_weapon", Dvar::Float(0.5, 0.0, 1.0)),
    ("cg_shock_volume_voice", Dvar::Float(0.2, 0.0, 1.0)),
    ("cg_shock_volume_item", Dvar::Float(0.1, 0.0, 1.0)),
    ("cg_shock_volume_body", Dvar::Float(0.1, 0.0, 1.0)),
    ("cg_shock_volume_local", Dvar::Float(1.0, 0.0, 1.0)),
    ("cg_shock_volume_music", Dvar::Float(1.0, 0.0, 1.0)),
    ("cg_shock_volume_announcer", Dvar::Float(1.0, 0.0, 1.0)),
    ("cg_shock_volume_shellshock", Dvar::Float(1.0, 0.0, 1.0)),
    ("cg_shock_mouse", Dvar::Bool(true)),
    (
        "cg_shock_mouse_maxpitchspeed",
        Dvar::Float(90.0, 0.0, f32::MAX),
    ),
    (
        "cg_shock_mouse_maxyawspeed",
        Dvar::Float(90.0, 0.0, f32::MAX),
    ),
    (
        "cg_shock_mouse_sensitivityscale",
        Dvar::Float(0.5, 0.0, 2.0),
    ),
    ("cg_shock_mouse_fadeTime", Dvar::Float(2.0, 0.001, 10.0)),
];

/// `_cg_soundRoomTypes` (Mac `.data` 0x34ad00).
const ROOMS: [&str; 26] = [
    "generic",
    "paddedcell",
    "room",
    "bathroom",
    "livingroom",
    "stoneroom",
    "auditorium",
    "concerthall",
    "cave",
    "arena",
    "hangar",
    "carpetedhallway",
    "hallway",
    "stonecorridor",
    "alley",
    "forest",
    "city",
    "mountains",
    "quarry",
    "plain",
    "parkinglot",
    "sewerpipe",
    "underwater",
    "drugged",
    "dizzy",
    "psychotic",
];

/// The `cg_shock_volume_*` dvar feeding each `audio::alias::Channel` index.
/// `CG_SetShellShockParmsFromDvars` stores body, item, weapon, voice at +0x44..+0x50, so as in 1.1
/// the four 3D channels after `menu` are crossed.
const VOLUMES: [usize; 11] = [13, 15, 19, 18, 16, 17, 20, 21, 22, 23, 14];

/// `Dvar_SetFromStringFromSource` refuses a value outside the range: the reset default stays.
fn float(text: &str, d: Dvar) -> f32 {
    match d {
        Dvar::Float(def, min, max) => {
            let v = atof(text);
            if (min..=max).contains(&v) { v } else { def }
        }
        Dvar::Bool(def) => {
            if text.trim().is_empty() {
                f32::from(u8::from(def))
            } else {
                f32::from(u8::from(atoi(text) != 0))
            }
        }
        Dvar::Room => 0.0,
    }
}

/// `floorf(x * 1000 + 0.5)`.
fn ms(x: f32) -> i32 {
    (x * 1000.0 + 0.5).floor() as i32
}

/// `CG_SetShellShockParmsFromDvars` (Mac 0x1d6f2a); `v` in [`NAMES`] order.
pub fn from_values(v: &[String]) -> ShockParams {
    let f = |i: usize| float(&v[i], NAMES[i].1);
    let period = f(2);
    let room = ROOMS
        .iter()
        .find(|r| r.eq_ignore_ascii_case(v[9].trim()))
        .copied()
        .unwrap_or(ROOMS[0]);
    ShockParams {
        blend_ms: ms(f(0)),
        blend_fade_ms: ms(f(1)),
        kick_rate: if 0.001 - period < 0.0 {
            0.001 / period
        } else {
            1.0
        },
        kick_radius: f(3),
        sound: f(4) != 0.0,
        fade_in_ms: ms(f(5)),
        fade_out_ms: ms(f(6)),
        loop_fade_ms: ms(f(7)),
        loop_end_delay_ms: ms(f(8)),
        room: room.to_string(),
        wet: f(11),
        mod_end_delay_ms: ms(f(12)),
        volumes: {
            let mut v = [1.0; 33];
            for (o, i) in v.iter_mut().zip(VOLUMES) {
                *o = fguard::clamp(f(i), 0.0, 1.0);
            }
            v
        },
        mouse: f(24) != 0.0,
        max_pitch: f(25),
        max_yaw: f(26),
        sensitivity: f(27),
        mouse_fade_ms: ms(f(28)),
    }
}

/// `CG_LoadShellShockDvars` (Mac 0x1d6d88): falls back to `shock/default.shock`; `None` when
/// neither opens or the file leaves a dvar out.
pub fn load(fs: &Pk3Fs, name: &str) -> Option<ShockParams> {
    let path = format!("shock/{name}.shock");
    let (path, bytes) = match fs.read(&path) {
        Some(b) => (path, b),
        None => {
            log::warn!("cod2 shellshock: couldn't open '{path}'");
            let d = "shock/default.shock".to_string();
            let b = fs.read(&d)?;
            (d, b)
        }
    };
    let names = NAMES.map(|(n, _)| n);
    match parse_named(&vcod_common::text::latin1(&bytes), &path, &names) {
        Ok(v) => Some(from_values(&v)),
        Err(missing) => {
            log::warn!(
                "cod2 shellshock: the following dvars were not specified in file '{path}': {}",
                missing.join(" ")
            );
            None
        }
    }
}

/// What `cg_shellshock <duration>` plays before any file loaded.
pub fn defaults() -> ShockParams {
    let v: Vec<String> = NAMES
        .iter()
        .map(|(_, d)| match *d {
            Dvar::Float(def, _, _) => def.to_string(),
            Dvar::Bool(b) => u8::from(b).to_string(),
            Dvar::Room => ROOMS[0].to_string(),
        })
        .collect();
    from_values(&v)
}

pub fn state() -> ShellShock {
    ShellShock::with_loader(load, defaults)
}

/// `player_breath_hold_time`, `player_breath_snd_lerp` and `player_breath_snd_delay`.
#[derive(Clone, Copy, Debug)]
pub struct BreathDvars {
    pub hold_s: f32,
    pub snd_lerp: f32,
    pub snd_delay_s: f32,
}

impl BreathDvars {
    /// CoD2's, at their defaults (`BG_RegisterDvars`, Mac 0x694d4).
    pub const COD2: BreathDvars = BreathDvars {
        hold_s: 4.5,
        snd_lerp: 2.0,
        snd_delay_s: 1.0,
    };
}
/// `pm_flags` 0x4000: the breath is held (cod2-movement.md 19).
pub const PMF_BREATH: i32 = 0x4000;

/// The hold-breath sounds and mix of `CG_AddPlayerWeapon` (Mac 0x1d9c8e) and CoD4's view weapon
/// (`iw3mp.exe` 0x455700). The mix is `hold_breath.shock`'s volumes, each `(v - 1) * f + 1`,
/// at channel priority 1.
pub struct HoldBreath {
    held_ms: i32,
    in_ms: i32,
    delay_ms: i32,
    lerp: f32,
    /// CoD2's `hold_breath.shock`, loaded on first use.
    record: Option<Option<ShockParams>>,
}

impl Default for HoldBreath {
    fn default() -> Self {
        HoldBreath {
            held_ms: -1,
            in_ms: 0,
            delay_ms: 0,
            lerp: 0.0,
            record: None,
        }
    }
}

/// One frame of [`HoldBreath`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BreathFrame {
    /// Aliases to play once on the client (`CG_PlayClientSoundAlias`).
    pub cues: Vec<&'static str>,
    /// `weap_sniper_heartbeat` (a looping alias) asked for this frame.
    pub heartbeat: bool,
    /// The channel volumes at priority 1, `None` deactivated.
    pub volumes: Option<ChannelVolumes>,
}

impl HoldBreath {
    /// `CG_HoldBreathInit` (Mac 0x1d7ddc): the timers back to rest, the record kept.
    pub fn reset(&mut self) {
        *self = HoldBreath {
            record: self.record.take(),
            ..HoldBreath::default()
        };
    }

    /// Plays what [`Self::step`] asked for, heard at `pos`; `None` with no view weapon up, which
    /// leaves the mix as it was.
    pub fn play(
        &mut self,
        audio: &mut AudioSystem,
        fs: &Pk3Fs,
        frame: Option<&BreathFrame>,
        pos: Vec3,
    ) {
        if let Some(b) = frame {
            audio.breath_volumes(b.volumes);
        }
        for alias in frame.iter().flat_map(|b| &b.cues) {
            let v = audio.play_local(fs, alias);
            if *alias == "weap_sniper_breathin" {
                self.in_ms = v.and_then(|v| audio.voice_ms(v)).unwrap_or(0);
            }
        }
        if frame.is_some_and(|b| b.heartbeat) {
            audio.hold(fs, BREATH_ENTITY, "weap_sniper_heartbeat", pos);
        } else {
            audio.release(BREATH_ENTITY);
        }
    }

    /// `ms` is `cg.frametime`, `held` CoD2's `pm_flags` 0x4000 or CoD4's `weapFlags` 4; `volumes`
    /// is the record's.
    pub fn step(
        &mut self,
        dvars: BreathDvars,
        held: bool,
        ms: i32,
        volumes: Option<ChannelVolumes>,
    ) -> BreathFrame {
        let mut out = BreathFrame::default();
        if self.delay_ms > 0 {
            self.delay_ms -= ms;
        }
        let delay = (dvars.snd_delay_s * 1000.0) as i32;
        if !held {
            if self.held_ms >= 0 {
                self.held_ms = self.held_ms.saturating_add(ms);
                if self.held_ms > (dvars.hold_s * 1000.0) as i32 {
                    out.cues.push("weap_sniper_breathgasp");
                } else if self.delay_ms < 1 {
                    out.cues.push("weap_sniper_breathout");
                    self.delay_ms = delay;
                }
            }
            self.held_ms = -1;
            self.in_ms = 0;
            self.lerp = 0.0;
        } else {
            self.lerp = vcod_cod2::pmove::aim::diff_track(
                1.0,
                self.lerp,
                dvars.snd_lerp,
                ms as f32 * 0.001,
            );
            if self.held_ms < 0 {
                self.held_ms = 0;
                if self.delay_ms < 1 {
                    out.cues.push("weap_sniper_breathin");
                    self.delay_ms = delay;
                } else {
                    self.in_ms = 0;
                }
            } else if self.in_ms < self.held_ms {
                out.heartbeat = true;
            }
            self.held_ms = self.held_ms.saturating_add(ms);
        }
        if self.lerp != 0.0 {
            let f = self.lerp;
            out.volumes = volumes.map(|v| v.map(|v| (v - 1.0) * f + 1.0));
        }
        out
    }

    /// `CG_RegisterGraphics` makes a missing file a `Com_Error`, vcod a silent mix.
    pub fn volumes(&mut self, fs: &Pk3Fs) -> Option<ChannelVolumes> {
        self.record
            .get_or_insert_with(|| load(fs, "hold_breath"))
            .as_ref()
            .map(|p| p.volumes)
    }
}

/// Configstring `CS_SHELLSHOCKS + i` names shock `i` (1..15); slot 0 is the console's
/// (`CG_RegisterGraphics`, Mac 0x143c4a).
pub const CS_SHELLSHOCKS: usize = 0x48e;

#[cfg(test)]
pub(in crate::play) mod tests {
    use super::*;

    pub(in crate::play) const DEFAULT_SHOCK: &str = "cg_shock_screenBlendTime \"0.4\"\n\
        cg_shock_screenBlendFadeTime \"1\"\n\
        cg_shock_viewKickPeriod \".75\"\n\
        cg_shock_viewKickRadius \".05\"\n\
        cg_shock_viewKickFadeTime \"3\"\n\
        cg_shock_sound \"1\"\n\
        cg_shock_soundFadeInTime \".25\"\n\
        cg_shock_soundFadeOutTime \"2.5\"\n\
        cg_shock_soundLoopFadeTime \"2\"\n\
        cg_shock_soundLoopEndDelay \"-1.5\"\n\
        cg_shock_soundRoomType \"underwater\"\n\
        cg_shock_soundDryLevel \"1.0\"\n\
        cg_shock_soundWetLevel \"0.50\"\n\
        cg_shock_soundModEndDelay \"-.75\"\n\
        cg_shock_volume_auto \"0.1\"\n\
        cg_shock_volume_auto2d \"0.1\"\n\
        cg_shock_volume_menu \"1.0\"\n\
        cg_shock_volume_weapon \"0.5\"\n\
        cg_shock_volume_voice \"0.2\"\n\
        cg_shock_volume_item \"0.1\"\n\
        cg_shock_volume_body \"0.1\"\n\
        cg_shock_volume_local \"0.1\"\n\
        cg_shock_volume_music \"0.1\"\n\
        cg_shock_volume_announcer \"1\"\n\
        cg_shock_volume_shellshock \"1.0\"\n\
        cg_shock_mouse \"1\"\n\
        cg_shock_mouse_maxpitchspeed \"90\"\n\
        cg_shock_mouse_maxyawspeed \"90\"\n\
        cg_shock_mouse_sensitivityscale \"0.5\"\n\
        cg_shock_mouse_fadeTime \"2\"\n";

    /// `iw_07.iwd`'s `shock/default.shock`, the one stock MP's `_shellshock.gsc` plays.
    #[test]
    fn default_shock_builds_retails_record() {
        let names = NAMES.map(|(n, _)| n);
        let p = from_values(&parse_named(DEFAULT_SHOCK, "default", &names).unwrap());
        assert_eq!((p.blend_ms, p.blend_fade_ms), (400, 1000));
        assert!((p.kick_rate - 0.001 / 0.75).abs() < 1e-9);
        assert_eq!(p.kick_radius, 0.05);
        assert_eq!(
            (p.fade_in_ms, p.fade_out_ms, p.loop_fade_ms),
            (250, 2500, 2000)
        );
        assert_eq!((p.loop_end_delay_ms, p.mod_end_delay_ms), (-1500, -750));
        assert_eq!((p.room.as_str(), p.wet), ("underwater", 0.5));
        // auto, menu, weapon <- body, voice <- item, item <- weapon,
        // body <- voice, local, music, announcer, shellshock, auto2d.
        assert_eq!(
            p.volumes[..11],
            [0.1, 1.0, 0.1, 0.1, 0.5, 0.2, 0.1, 0.1, 1.0, 1.0, 0.1]
        );
        assert!(p.sound && p.mouse);
        assert_eq!((p.max_pitch, p.max_yaw, p.sensitivity), (90.0, 90.0, 0.5));
        assert_eq!(p.mouse_fade_ms, 2000);
    }

    #[test]
    fn out_of_range_values_keep_the_default() {
        let mut v: Vec<String> = NAMES.iter().map(|_| "0".to_string()).collect();
        v[0] = "20".into();
        v[2] = "0.001".into();
        v[9] = "nowhere".into();
        let p = from_values(&v);
        assert_eq!(p.blend_ms, 400);
        assert_eq!(p.kick_rate, 1.0);
        assert_eq!(p.room, "generic");
        // 0 is below the fade dvars' 0.001: their defaults.
        assert_eq!(p.fade_in_ms, 250);
    }

    /// The registered dvars are CoD2's 29, not 1.1's 27.
    #[test]
    fn the_console_shock_takes_cod2s_defaults() {
        let d = defaults();
        assert_eq!((d.blend_ms, d.blend_fade_ms), (400, 1000));
        assert_eq!((d.loop_end_delay_ms, d.mod_end_delay_ms), (-3000, 2000));
        assert_eq!((d.max_pitch, d.max_yaw, d.sensitivity), (90.0, 90.0, 0.5));
        assert_eq!(d.room, "generic");
        let mut s = state();
        let fs = Pk3Fs::empty();
        s.command(&fs, &["2.5"], 1000).unwrap();
        let f = s.frame(&fs, |_| None, (0, 0, 0), 1500);
        assert!(f.slowed && f.left_ms == 2000, "{}", f.left_ms);
        // A file that does not load starts nothing and says nothing more.
        assert_eq!(s.command(&fs, &["1", "nothing"], 1000), Err(String::new()));
        assert!(s.command(&fs, &[], 0).is_err());
    }

    #[test]
    fn the_breath_hold_breathes_and_mixes() {
        let vols = Some([0.5; 33]);
        let step = |b: &mut HoldBreath, held, ms, vols| b.step(BreathDvars::COD2, held, ms, vols);
        let mut b = HoldBreath::default();
        let f = step(&mut b, false, 16, vols);
        assert_eq!(f, BreathFrame::default());
        let f = step(&mut b, true, 100, vols);
        assert_eq!(f.cues, ["weap_sniper_breathin"]);
        assert!(!f.heartbeat);
        // DiffTrack: a fifth of the gap at 2 a second over 100 ms.
        assert!(
            (f.volumes.unwrap()[0] - 0.9).abs() < 1e-6,
            "{:?}",
            f.volumes
        );
        b.in_ms = 300;
        assert!(!step(&mut b, true, 100, vols).heartbeat, "held 100 of 300");
        assert!(!step(&mut b, true, 100, vols).heartbeat);
        assert!(!step(&mut b, true, 100, vols).heartbeat, "held 300 of 300");
        assert!(step(&mut b, true, 100, vols).heartbeat);
        // The breath in's delay runs out 1 s after it.
        for _ in 0..6 {
            step(&mut b, true, 100, vols);
        }
        let f = step(&mut b, false, 100, vols);
        assert_eq!(f.cues, ["weap_sniper_breathout"]);
        assert_eq!(f.volumes, None);
        // Again at once: the breath out's delay runs, so no breath in, and
        // the heartbeat starts on the next frame.
        let f = step(&mut b, true, 100, vols);
        assert!(f.cues.is_empty());
        assert!(step(&mut b, true, 100, vols).heartbeat);
        for _ in 0..50 {
            step(&mut b, true, 100, vols);
        }
        assert_eq!(
            step(&mut b, false, 100, vols).cues,
            ["weap_sniper_breathgasp"]
        );
        // No record, no mix.
        assert_eq!(step(&mut b, true, 100, None).volumes, None);
    }

    #[test]
    fn stock_shock_files_load() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        for name in ["default", "pain", "hold_breath", "victoryscreen"] {
            assert!(load(&fs, name).is_some(), "{name}");
        }
        // A missing name falls back to the default file.
        assert_eq!(load(&fs, "no_such_shock"), load(&fs, "default"));
    }
}
