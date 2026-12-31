//! Retail's client shellshock: `scripts/<name>.shock` parsed into the 27 `cg_shock_*` cvars, and
//! the per-frame effect the playerstate's shellshock fields drive
//! (docs/research/cod11-shellshock.md).

use crate::audio::alias::ChannelVolumes;
use glam::{Mat3, Mat4, Vec3};
use vcod_common::fguard;
use vcod_common::pk3::Pk3Fs;
use vcod_common::text::{atoi_msvc, parse_named};

/// In the parser's table order (cgame `0x300748a0`), with the defaults `CG_RegisterCvars` gives
/// them (`0x30075260`).
pub const CVARS: [(&str, &str); 27] = [
    ("cg_shock_screenBlendTime", "0.4"),
    ("cg_shock_screenBlendFadeTime", "1"),
    ("cg_shock_viewKickPeriod", ".75"),
    ("cg_shock_viewKickRadius", ".05"),
    ("cg_shock_sound", "1"),
    ("cg_shock_soundFadeInTime", "0.25"),
    ("cg_shock_soundFadeOutTime", "2.5"),
    ("cg_shock_soundLoopFadeTime", "1.5"),
    ("cg_shock_soundLoopEndDelay", "-3.0"),
    ("cg_shock_soundRoomType", "underwater"),
    ("cg_shock_soundWetLevel", "0.5"),
    ("cg_shock_soundModEndDelay", "2"),
    ("cg_shock_volume_auto", "0.1"),
    ("cg_shock_volume_menu", "1.0"),
    ("cg_shock_volume_weapon", "0.5"),
    ("cg_shock_volume_voice", "0.2"),
    ("cg_shock_volume_item", "0.1"),
    ("cg_shock_volume_body", "0.1"),
    ("cg_shock_volume_local", "1.0"),
    ("cg_shock_volume_music", "1.0"),
    ("cg_shock_volume_announcer", "1.0"),
    ("cg_shock_volume_shellshock", "1.0"),
    ("cg_shock_mouse", "1"),
    ("cg_shock_mouse_maxpitchspeed", "90"),
    ("cg_shock_mouse_maxyawspeed", "90"),
    ("cg_shock_mouse_sensitivityscale", "0.5"),
    ("cg_shock_mouse_fadeTime", "2"),
];

/// The index into [`CVARS`] `CG_ShellShockParms` (`0x3002eb30`) stores at each engine channel's
/// slot. The four 3D channels after `menu` are crossed: `body` scales the weapon channel, `item`
/// voices, `weapon` items and `voice` bodies.
const VOLUME_CVARS: [usize; 10] = [12, 13, 17, 16, 14, 15, 18, 19, 20, 21];

/// The view kick's fade, a constant in 1.1 (`0x3002ec13`): the `.shock`
/// files' `cg_shock_viewKickFadeTime` is no cvar the parser knows.
const KICK_FADE_MS: i32 = 3000;

/// One shellshock's parameters, cgame's 0x7c-byte record.
#[derive(Clone, Debug, PartialEq)]
pub struct ShockParams {
    pub blend_ms: i32,
    pub blend_fade_ms: i32,
    /// Kicks per ms, `0.001 / max(period, 0.001)`.
    pub kick_rate: f32,
    pub kick_radius: f32,
    pub sound: bool,
    pub fade_in_ms: i32,
    pub fade_out_ms: i32,
    pub loop_fade_ms: i32,
    pub loop_end_delay_ms: i32,
    /// Up to 15 characters, as `strncpy` leaves it.
    pub room: String,
    pub wet: f32,
    pub mod_end_delay_ms: i32,
    /// By `audio::alias::Channel` index ([`VOLUME_CVARS`]); 1.1 has no
    /// `auto2d`, so its slot (10) stays 1.
    pub volumes: ChannelVolumes,
    pub mouse: bool,
    pub max_pitch: f32,
    pub max_yaw: f32,
    pub sensitivity: f32,
    pub mouse_fade_ms: i32,
}

/// `(int)(x * 1000 + 2^-30)` under the x87's round-to-nearest.
fn ms(x: f32) -> i32 {
    (f64::from(x) * 1000.0 + 9.313226e-10).round_ties_even() as i32
}

/// The fades are at least a millisecond.
fn ms1(x: f32) -> i32 {
    ms(x).max(1)
}

/// A NaN lands on 0, as the compares fall through.
fn unit(x: f32) -> f32 {
    if x >= 0.0 { x.min(1.0) } else { 0.0 }
}

/// C's `atof` ([`vcod_common::text::atof`]) stored as a float.
pub(crate) fn atof(s: &str) -> f32 {
    vcod_common::text::atof(s) as f32
}

/// The 27 values in [`CVARS`] order, or the names the file left out.
pub fn parse_cvars(text: &str, file: &str) -> Result<[String; 27], Vec<&'static str>> {
    let names = CVARS.map(|(n, _)| n);
    let v = parse_named(text, file, &names)?;
    Ok(std::array::from_fn(|i| v[i].clone()))
}

impl ShockParams {
    /// `CG_ShellShockParms` (`0x3002eb30`); an infinite value reads as 0.
    pub fn from_cvars(v: &[String; 27]) -> ShockParams {
        let f = |i: usize| fguard::finite(atof(&v[i]));
        ShockParams {
            blend_ms: ms1(f(0)),
            blend_fade_ms: ms1(f(1)),
            kick_rate: 0.001 / f(2).max(0.001),
            kick_radius: f(3),
            sound: atoi_msvc(&v[4]) != 0,
            fade_in_ms: ms1(f(5)),
            fade_out_ms: ms1(f(6)),
            loop_fade_ms: ms1(f(7)),
            loop_end_delay_ms: ms(f(8)),
            room: v[9].chars().take(15).collect(),
            wet: unit(f(10)),
            mod_end_delay_ms: ms(f(11)),
            volumes: {
                let mut v = [1.0; 33];
                for (o, i) in v.iter_mut().zip(VOLUME_CVARS) {
                    *o = unit(f(i));
                }
                v
            },
            mouse: atoi_msvc(&v[22]) != 0,
            max_pitch: f(23).max(0.0),
            max_yaw: f(24).max(0.0),
            sensitivity: f(25),
            mouse_fade_ms: ms1(f(26)),
        }
    }

    /// What `cg_shellshock <duration>` uses before any file has been read.
    pub fn defaults() -> ShockParams {
        ShockParams::from_cvars(&CVARS.map(|(_, d)| d.to_string()))
    }

    /// `None` (with the console's message) when the file is missing or leaves a cvar out.
    pub fn load(fs: &Pk3Fs, name: &str) -> Option<ShockParams> {
        let path = format!("scripts/{name}.shock");
        let Some(bytes) = fs.read(&path) else {
            log::warn!("shellshock: couldn't open '{path}'");
            return None;
        };
        match parse_cvars(&vcod_common::text::latin1(&bytes), &path) {
            Ok(v) => Some(ShockParams::from_cvars(&v)),
            Err(missing) => {
                log::warn!(
                    "shellshock: the following cvars were not specified in file '{path}': {}",
                    missing.join(" ")
                );
                None
            }
        }
    }
}

/// The view kick's noise: 128 points in the unit disc (cgame `0x300608f8`),
/// the table's first three repeated after it so a cubic can read past 127.
#[rustfmt::skip]
const KICK_POINTS: [[f32; 2]; 131] = include!("shock_kick.in");

/// Bourke's cubic through `p1..p2` at `t`, as cgame `0x3002f6b0` spells it.
fn cubic(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let a = p3 - p2 + p1 - p0;
    ((p2 - p0 + (a * t + (p0 - p1 - a)) * t) * t) + p1
}

/// `0x3002f6b0`: how far the view's forward axis moves by `[left, up]` before it is normalized.
/// Zero once the shock is over; full radius until its last 3 s, then a smoothstep down.
pub fn view_kick(p: &ShockParams, elapsed: i32, duration: i32) -> [f32; 2] {
    let remaining = duration.wrapping_sub(elapsed);
    if remaining < 1 {
        return [0.0, 0.0];
    }
    let amp = kick_amplitude(p, remaining);
    let t = elapsed as f32 * p.kick_rate;
    let i = t.floor();
    let frac = t - i;
    let base = (duration.wrapping_mul(0x3d).wrapping_add(i as i32) & 0x7f) as usize;
    let k = |axis: usize| {
        let q = |n: usize| KICK_POINTS[base + n][axis];
        cubic(q(0), q(1), q(2), q(3), frac) * amp
    };
    [k(0), k(1)]
}

/// `0x3002e7a0`: `angles` (wire degrees, pitch down) turned by `kick` in their own frame: the
/// forward moves by `kick[0] * left + kick[1] * up`.
pub fn kicked_angles(angles: [f32; 3], kick: [f32; 2]) -> [f32; 3] {
    if kick == [0.0, 0.0] {
        return angles;
    }
    let [f, l, u] = kick_axes(kick);
    let [af, al, au] = vcod_common::pmove::aim::angles_to_axis_msvc(angles).map(Vec3::from);
    let turn = |k: Vec3| af * k.x + al * k.y + au * k.z;
    let (nf, nl, nu) = (turn(f), turn(l), turn(u));
    let yaw = nf.y.atan2(nf.x).to_degrees();
    let pitch = (-nf.z).atan2(nf.x.hypot(nf.y)).to_degrees();
    let roll = nl.z.atan2(nu.z).to_degrees();
    [pitch, yaw, roll]
}

/// The kicked view's forward, left and up in the view's own frame.
fn kick_axes(kick: [f32; 2]) -> [Vec3; 3] {
    let f = Vec3::new(1.0, kick[0], kick[1]).normalize();
    let l = Vec3::Z.cross(f).normalize();
    [f, l, f.cross(l)]
}

/// From the view's (forward, left, up) to the kicked view's: every retail cgame hangs the gun and
/// the scope's overlay off the view before the kick (cod11-shellshock.md 5.3).
pub fn unkicked(kick: [f32; 2]) -> Mat3 {
    Mat3::from_cols_array_2d(&kick_axes(kick).map(|a| a.to_array())).transpose()
}

/// [`unkicked`] for a gun placed in view space.
pub fn unkicked_gun(kick: [f32; 2]) -> Mat4 {
    let axes = crate::play::view::axis_transform(Vec3::ZERO, Vec3::AXES);
    axes * Mat4::from_mat3(unkicked(kick)) * axes.transpose()
}

/// The kick's radius `remaining` ms before the end.
fn kick_amplitude(p: &ShockParams, remaining: i32) -> f32 {
    let f = if remaining < KICK_FADE_MS {
        remaining as f32 / KICK_FADE_MS as f32
    } else {
        1.0
    };
    (3.0 - (f + f)) * f * f * p.kick_radius
}

/// The turn sway's factor (`0x300361f0`) for a weapon's `swayShellShockScale`: the kick's
/// smoothstep over the last 3 s, 1 once it is over.
pub fn sway_scale(weapon_scale: f32, left_ms: i32) -> f32 {
    if left_ms < 1 {
        return 1.0;
    }
    let f = if left_ms < KICK_FADE_MS {
        left_ms as f32 / KICK_FADE_MS as f32
    } else {
        1.0
    };
    (weapon_scale - 1.0) * (3.0 - (f + f)) * f * f + 1.0
}

/// The mouse half (`0x3002f5b0`): the sensitivity scale and the turn caps,
/// degrees a second, 0 for none (CoDMP.exe `CL_MouseMove` 0x40b240).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShockMouse {
    pub sensitivity: f32,
    pub max_pitch: f32,
    pub max_yaw: f32,
}

impl ShockMouse {
    pub const NONE: ShockMouse = ShockMouse {
        sensitivity: 1.0,
        max_pitch: 0.0,
        max_yaw: 0.0,
    };
}

fn mouse(p: &ShockParams, elapsed: i32, duration: i32) -> ShockMouse {
    if !p.mouse {
        return ShockMouse::NONE;
    }
    let remaining = duration.wrapping_sub(elapsed);
    if remaining < p.mouse_fade_ms {
        if remaining < 1 {
            return ShockMouse::NONE;
        }
        let f = remaining as f32 / p.mouse_fade_ms as f32;
        if f != 1.0 {
            return ShockMouse {
                sensitivity: (p.sensitivity - 1.0) * f + 1.0,
                max_pitch: 1.0 / f * p.max_pitch,
                max_yaw: 1.0 / f * p.max_yaw,
            };
        }
    }
    ShockMouse {
        sensitivity: p.sensitivity,
        max_pitch: p.max_pitch,
        max_yaw: p.max_yaw,
    }
}

/// A shellshock's turn caps [pitch, yaw], 0 for none (`CL_MouseMove`, CoDMP.exe 0x40b240, CoD2 Mac
/// 0x18908e, cod2-hud.md 16.1). The mouse arrives in several moves a frame: their sum is held.
#[derive(Clone, Copy, Debug, Default)]
pub struct TurnCap {
    caps: [Option<f32>; 2],
    sum: [f32; 2],
    passed: [f32; 2],
}

impl TurnCap {
    /// `max` in degrees a second. A negative or not finite cap, which only a hostile file holds, is
    /// none.
    pub fn set(&mut self, frame_ms: f32, max: [f32; 2]) {
        *self = TurnCap {
            caps: max.map(|m| {
                let cap = frame_ms * m * 0.001;
                (m > 0.0 && cap.is_finite()).then_some(cap)
            }),
            ..TurnCap::default()
        };
    }

    /// What of one mouse move's `[pitch, yaw]` degrees the frame's caps let through.
    pub fn turn(&mut self, d: [f32; 2]) -> [f32; 2] {
        let mut out = d;
        for (axis, o) in out.iter_mut().enumerate() {
            if let Some(cap) = self.caps[axis] {
                self.sum[axis] += *o;
                let total = fguard::clamp(self.sum[axis], -cap, cap);
                *o = total - self.passed[axis];
                self.passed[axis] = total;
            }
        }
        out
    }
}

/// What a frame of shellshock does with the channels' volumes and the room.
#[derive(Clone, Debug, PartialEq)]
pub enum ShockMix {
    Hold {
        /// By `audio::alias::Channel` index (syscall 0xd8).
        volumes: ChannelVolumes,
        /// The room type and its wet level (syscall 0xd9).
        room: String,
        wet: f32,
        fade_ms: i32,
    },
    /// Both go back to what the shock covers.
    Release { fade_ms: i32 },
}

/// The sound half's per-frame state (`0x3002f2d0`).
#[derive(Clone, Debug, PartialEq)]
pub struct ShockSound {
    pub mix: ShockMix,
    /// `shellshock_loop` blended toward `shellshock_loop_silent` by this
    /// (syscall 0xc3), refreshed while `Some`.
    pub loop_blend: Option<f32>,
    /// A one-shot this frame: the alias and how far into it, ms.
    pub cue: Option<(&'static str, i32)>,
}

impl ShockSound {
    fn idle(cue: Option<(&'static str, i32)>) -> ShockSound {
        ShockSound {
            mix: ShockMix::Release { fade_ms: 0 },
            loop_blend: None,
            cue,
        }
    }
}

/// What a frame of shellshock asks of the rest of the client.
#[derive(Clone, Debug, PartialEq)]
pub struct ShockFrame {
    /// `Some(ms)` captures the finished 3D view after blending the last capture over it with `ms`
    /// as the decay (render command 10, 0 skips the blend); `None` forgets the last capture.
    pub blend_ms: Option<i32>,
    pub kick: [f32; 2],
    pub mouse: ShockMouse,
    /// `wbuttons` 0x4 on the next cmds (syscall 0x57).
    pub slowed: bool,
    pub sound: ShockSound,
    /// The shock's end less this frame's clock, ms; 0 with none. The view
    /// weapon's sway reads it ([`sway_scale`]).
    pub left_ms: i32,
}

impl ShockFrame {
    /// No shock: what a frame with no snapshot to read asks for.
    pub fn rest() -> ShockFrame {
        ShockFrame {
            blend_ms: None,
            kick: [0.0, 0.0],
            mouse: ShockMouse::NONE,
            slowed: false,
            sound: ShockSound::idle(None),
            left_ms: 0,
        }
    }
}

/// The parsed records by configstring slot, the console's own shock in slot 0, and the latches the
/// cgame keeps between frames.
#[derive(Default)]
pub struct ShellShock {
    /// Slot `i` is configstring `CsRange::ShellShock` + `i - 1`; parsed by
    /// name, `None` for a file that failed.
    loaded: std::collections::HashMap<String, Option<ShockParams>>,
    /// `cg_shellshock`'s record and `(start, duration)` (`0x3020d5d0`).
    local: Option<(ShockParams, i32, i32)>,
    /// The last file parsed, which `cg_shellshock <duration>` reuses, as the
    /// cvars hold it.
    last: Option<ShockParams>,
    /// The screen blend captured last frame (`0x3020d5cc`).
    captured: bool,
    /// The end cue's latch (`0x3020d5bc`): the end time it played for.
    end_latch: i32,
    /// 1.1's `scripts/<name>.shock` when `None`, else CoD2's `play::cod2_shock::load`.
    loader: Option<fn(&Pk3Fs, &str) -> Option<ShockParams>>,
    /// The defaults `cg_shellshock <duration>` takes before any file loaded: 1.1's when `None`.
    defaults: Option<fn() -> ShockParams>,
}

impl ShellShock {
    /// Only the last file parsed, which the cvars hold, survives a cgame restart.
    pub fn restart_cgame(&mut self) -> ShellShock {
        ShellShock {
            last: self.last.take(),
            loader: self.loader,
            defaults: self.defaults,
            ..ShellShock::default()
        }
    }

    /// CoD2's: its files through `loader`, its registered dvars as `defaults`.
    pub fn with_loader(
        loader: fn(&Pk3Fs, &str) -> Option<ShockParams>,
        defaults: fn() -> ShockParams,
    ) -> ShellShock {
        ShellShock {
            loader: Some(loader),
            defaults: Some(defaults),
            ..ShellShock::default()
        }
    }

    fn params(&mut self, fs: &Pk3Fs, name: &str) -> Option<&ShockParams> {
        if !self.loaded.contains_key(name) {
            let p = match self.loader {
                Some(load) => load(fs, name),
                None => ShockParams::load(fs, name),
            };
            if let Some(p) = &p {
                self.last = Some(p.clone());
            }
            self.loaded.insert(name.to_string(), p);
        }
        self.loaded.get(name).and_then(Option::as_ref)
    }

    /// The channel volumes of record `index`, 0 the console's.
    pub fn volumes(&mut self, fs: &Pk3Fs, index: usize, name: &str) -> Option<ChannelVolumes> {
        match index {
            0 => self.local.as_ref().map(|(p, ..)| p.volumes),
            _ if name.is_empty() => None,
            _ => self.params(fs, name).map(|p| p.volumes),
        }
    }

    /// The gamestate's registration (cgame 0x30021a3a..0x30021a77, 1.5 0x30022d00, UO 0x3002c7c0).
    /// `Err` is the `CG_Error` that drops the game; a file a later configstring names fails quietly
    /// ([`Self::frame`]).
    pub fn register<'a>(
        &mut self,
        fs: &Pk3Fs,
        names: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), String> {
        for name in names.into_iter().take_while(|n| !n.is_empty()) {
            if self.params(fs, name).is_none() {
                return Err(format!(
                    "couldn't register shell shock '{name}' -- see console"
                ));
            }
        }
        Ok(())
    }

    /// `cg_shellshock <duration> [file]` (`0x30013e70`), the shock slot 0 plays while the
    /// playerstate names none. `Err` is the console's reply.
    pub fn command(&mut self, fs: &Pk3Fs, args: &[&str], now: i32) -> Result<(), String> {
        let params = match args {
            [_] => self
                .last
                .clone()
                .unwrap_or_else(self.defaults.unwrap_or(ShockParams::defaults)),
            // CoD2's loader warns on its own and the command then starts nothing
            // (`CG_ShellShock_f`, Mac 0x1d2e3c).
            [_, file] => {
                let p = match self.loader {
                    Some(load) => load(fs, file).ok_or_else(String::new)?,
                    None => ShockParams::load(fs, file)
                        .ok_or_else(|| format!("couldn't load 'scripts/{file}.shock'"))?,
                };
                self.last = Some(p.clone());
                p
            }
            _ => return Err("USAGE: cg_shellshock <duration> <filename?>".into()),
        };
        let duration = ms(atof(args[0]));
        self.local = Some((params, now, duration));
        Ok(())
    }

    /// `ps` is the playerstate's `(shellshockIndex, shellshockTime, shellshockDuration)`; `names`
    /// resolves an index to its configstring.
    pub fn frame<'a>(
        &mut self,
        fs: &Pk3Fs,
        names: impl Fn(i32) -> Option<&'a str>,
        ps: (i32, i32, i32),
        now: i32,
    ) -> ShockFrame {
        let (index, start, duration) = ps;
        let picked = if index == 0 {
            self.local.as_ref().map(|(p, s, d)| (p.clone(), *s, *d))
        } else {
            names(index)
                .filter(|n| !n.is_empty())
                .and_then(|n| self.params(fs, n).cloned())
                .map(|p| (p, start, duration))
        };
        let Some((p, start, duration)) = picked else {
            self.captured = false;
            return self.reset();
        };
        let blend_ms = self.screen_blend(&p, start, duration, now);
        let left_ms = start.wrapping_add(duration).wrapping_sub(now);
        let elapsed = now.wrapping_sub(start);
        if start == 0 || elapsed < 0 {
            return ShockFrame {
                blend_ms,
                left_ms,
                ..self.reset()
            };
        }
        ShockFrame {
            blend_ms,
            kick: view_kick(&p, elapsed, duration),
            mouse: mouse(&p, elapsed, duration),
            slowed: elapsed < duration,
            sound: self.sound(&p, start, duration, now),
            left_ms,
        }
    }

    /// `0x3002f270`: everything back to rest, the end cue cut off if one
    /// played.
    fn reset(&mut self) -> ShockFrame {
        ShockFrame {
            blend_ms: None,
            kick: [0.0, 0.0],
            mouse: ShockMouse::NONE,
            slowed: false,
            sound: ShockSound::idle(self.abort_end()),
            left_ms: 0,
        }
    }

    fn abort_end(&mut self) -> Option<(&'static str, i32)> {
        (std::mem::take(&mut self.end_latch) != 0).then_some(("shellshock_end_abort", 0))
    }

    /// `0x3002e900`: the blend's decay, shortened over the last
    /// `blend_fade_ms` of the shock.
    fn screen_blend(
        &mut self,
        p: &ShockParams,
        start: i32,
        duration: i32,
        now: i32,
    ) -> Option<i32> {
        let remaining = start.wrapping_sub(now).wrapping_add(duration);
        if start == 0 || duration <= 0 || remaining <= 0 {
            self.captured = false;
            return None;
        }
        let ms = if remaining < p.blend_fade_ms {
            (remaining as f32 / p.blend_fade_ms as f32 * p.blend_ms as f32 + 9.313226e-10)
                .round_ties_even() as i32
        } else {
            p.blend_ms
        };
        // The first frame only captures.
        Some(if std::mem::replace(&mut self.captured, true) {
            ms
        } else {
            0
        })
    }

    fn sound(&mut self, p: &ShockParams, start: i32, duration: i32, now: i32) -> ShockSound {
        if !p.sound {
            return ShockSound::idle(self.abort_end());
        }
        let elapsed = now.wrapping_sub(start);
        let until_off = p
            .mod_end_delay_ms
            .wrapping_sub(elapsed)
            .wrapping_add(p.fade_out_ms)
            .wrapping_add(duration);
        let f = if until_off < p.fade_out_ms {
            (until_off as f32 / p.fade_out_ms as f32).max(0.0)
        } else if elapsed < p.fade_in_ms {
            (elapsed as f32 / p.fade_in_ms as f32).max(0.0)
        } else {
            1.0
        };
        let mix = if f == 0.0 {
            ShockMix::Release { fade_ms: 0 }
        } else {
            ShockMix::Hold {
                volumes: p.volumes.map(|v| (v - 1.0) * f + 1.0),
                room: p.room.clone(),
                wet: f * p.wet,
                fade_ms: 0,
            }
        };
        let until_loop_off = p
            .loop_end_delay_ms
            .wrapping_sub(elapsed)
            .wrapping_add(p.loop_fade_ms)
            .wrapping_add(duration);
        let loop_blend = (until_loop_off > 0)
            .then(|| (1.0 - until_loop_off as f32 / p.loop_fade_ms as f32).max(0.0));
        let end = start
            .wrapping_add(duration)
            .wrapping_add(p.loop_end_delay_ms);
        let cue = if now < end {
            self.abort_end()
        } else if end != self.end_latch {
            self.end_latch = end;
            Some(("shellshock_end", now.wrapping_sub(end)))
        } else {
            None
        };
        ShockSound {
            mix,
            loop_blend,
            cue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT_SHOCK: &str = "cg_shock_screenBlendTime \"0.4\"\r\n\
        cg_shock_screenBlendFadeTime \"1\"\r\n\
        cg_shock_viewKickPeriod \".75\"\r\n\
        cg_shock_viewKickRadius \".05\"\r\n\
        cg_shock_viewKickFadeTime \"3\"\r\n\
        cg_shock_sound \"1\"\r\n\
        cg_shock_soundFadeInTime \".25\"\r\n\
        cg_shock_soundFadeOutTime \"2.5\"\r\n\
        cg_shock_soundLoopFadeTime \"2\"\r\n\
        cg_shock_soundLoopEndDelay \"-1.5\"\r\n\
        cg_shock_soundRoomType \"underwater\"\r\n\
        cg_shock_soundWetLevel \"0.5\"\r\n\
        cg_shock_soundModEndDelay \"-.75\"\r\n\
        cg_shock_volume_auto \"0.1\"\r\n\
        cg_shock_volume_menu \"1.0\"\r\n\
        cg_shock_volume_weapon \"0.5\"\r\n\
        cg_shock_volume_voice \"0.2\"\r\n\
        cg_shock_volume_item \"0.1\"\r\n\
        cg_shock_volume_body \"0.1\"\r\n\
        cg_shock_volume_local \".1\"\r\n\
        cg_shock_volume_music \".1\"\r\n\
        cg_shock_volume_announcer \"1\"\r\n\
        cg_shock_volume_shellshock \"1.0\"\r\n\
        cg_shock_mouse \"1\"\r\n\
        cg_shock_mouse_maxpitchspeed \"90\"\r\n\
        cg_shock_mouse_maxyawspeed \"90\"\r\n\
        cg_shock_mouse_sensitivityscale \"0.5\"\r\n\
        cg_shock_mouse_fadeTime \"2\"\r\n";

    fn default_shock() -> ShockParams {
        ShockParams::from_cvars(&parse_cvars(DEFAULT_SHOCK, "default").unwrap())
    }

    #[test]
    fn the_turn_caps_hold_a_frames_mouse() {
        let mut t = TurnCap::default();
        assert_eq!(t.turn([5.0, -7.0]), [5.0, -7.0]);
        t.set(20.0, [90.0, 0.0]);
        // 1.8 degrees of pitch a 20 ms frame.
        assert_eq!(t.turn([1.0, 3.0]), [1.0, 3.0]);
        let [p, y] = t.turn([1.5, 3.0]);
        assert!((p - 0.8).abs() < 1e-6 && y == 3.0, "{p} {y}");
        assert_eq!(t.turn([1.0, 0.0])[0], 0.0);
        // Back the other way: the frame's sum, 0.5, is under the cap.
        let back = t.turn([-3.0, 0.0])[0];
        assert!((back + 1.3).abs() < 1e-5, "{back}");
        t.set(20.0, [90.0, 0.0]);
        assert!((t.turn([-4.0, 0.0])[0] + 1.8).abs() < 1e-6);
    }

    #[test]
    fn a_hostile_shock_file_never_panics() {
        fn frames(p: &ShockParams) {
            let mut s = ShellShock {
                local: Some((p.clone(), 1000, 4000)),
                ..ShellShock::default()
            };
            for now in (1000..12_000).step_by(500) {
                let f = s.frame(&Pk3Fs::empty(), |_| None, (0, 0, 0), now);
                for ms in [0.0, 10.0] {
                    let mut cap = TurnCap::default();
                    cap.set(ms, [f.mouse.max_pitch, f.mouse.max_yaw]);
                    cap.turn([5.0 * f.mouse.sensitivity; 2]);
                }
                kicked_angles([10.0, 20.0, 0.0], f.kick);
            }
        }
        vcod_common::testing::fuzz("shock", DEFAULT_SHOCK.as_bytes(), 3000, |b| {
            if let Ok(v) = parse_cvars(&vcod_common::text::latin1(b), "fuzz") {
                frames(&ShockParams::from_cvars(&v));
            }
        });
    }

    /// `pak4.pk3`'s `scripts/default.shock` through the record builder.
    #[test]
    fn default_shock_builds_retails_record() {
        let p = default_shock();
        assert_eq!((p.blend_ms, p.blend_fade_ms), (400, 1000));
        assert!((p.kick_rate - 0.001 / 0.75).abs() < 1e-9);
        assert_eq!(p.kick_radius, 0.05);
        assert!(p.sound);
        assert_eq!((ms(-0.75), ms1(0.0)), (-750, 1));
        assert_eq!(
            (p.fade_in_ms, p.fade_out_ms, p.loop_fade_ms),
            (250, 2500, 2000)
        );
        assert_eq!((p.loop_end_delay_ms, p.mod_end_delay_ms), (-1500, -750));
        assert_eq!((p.room.as_str(), p.wet), ("underwater", 0.5));
        // auto, menu, then body/item/weapon/voice crossed onto weapon/voice/
        // item/body, then local, music, announcer, shellshock.
        assert_eq!(
            p.volumes[..11],
            [0.1, 1.0, 0.1, 0.1, 0.5, 0.2, 0.1, 0.1, 1.0, 1.0, 1.0]
        );
        assert!(p.mouse);
        assert_eq!((p.max_pitch, p.max_yaw, p.sensitivity), (90.0, 90.0, 0.5));
        assert_eq!(p.mouse_fade_ms, 2000);
    }

    #[test]
    fn a_shock_that_fails_at_the_gamestate_drops_the_game() {
        fn load(_: &Pk3Fs, name: &str) -> Option<ShockParams> {
            (name != "missing").then(default_shock)
        }
        let fs = Pk3Fs::empty();
        let mut s = ShellShock::with_loader(load, ShockParams::defaults);
        assert_eq!(s.register(&fs, ["default", "", "missing"]), Ok(()));
        assert_eq!(
            s.register(&fs, ["default", "missing", "pain"]),
            Err("couldn't register shell shock 'missing' -- see console".into())
        );
        // A later configstring's failure plays nothing and drops nothing.
        let names = |_| Some("missing");
        assert_eq!(s.frame(&fs, names, (1, 1000, 2000), 1500).left_ms, 0);
    }

    #[test]
    fn a_missing_cvar_fails_the_file() {
        let commented =
            format!("// cg_shock_sound \"0\"\n{DEFAULT_SHOCK}/* cg_shock_mouse \"0\" */\n");
        assert_eq!(
            ShockParams::from_cvars(&parse_cvars(&commented, "x").unwrap()),
            default_shock()
        );
        let short = DEFAULT_SHOCK.replace("cg_shock_mouse_fadeTime \"2\"\r\n", "");
        assert_eq!(
            parse_cvars(&short, "x").unwrap_err(),
            vec!["cg_shock_mouse_fadeTime"]
        );
    }

    #[test]
    fn view_kick_fades_over_the_last_three_seconds() {
        let p = default_shock();
        assert_eq!(view_kick(&p, 2500, 2500), [0.0, 0.0]);
        let full = view_kick(&p, 100, 10_000);
        assert!(full[0].hypot(full[1]) <= 0.05 * 1.5, "{full:?}");
        assert_eq!(view_kick(&p, 100, 10_000), full);
        // Half way through the fade the smoothstep is a half.
        assert_eq!(kick_amplitude(&p, 3000), 0.05);
        assert_eq!(kick_amplitude(&p, 1500), 0.025);
        assert_eq!(kick_amplitude(&p, 750), 0.05 * 0.15625);
        // At a knot the cubic passes through the table point.
        let mut q = p.clone();
        q.kick_rate = 0.001;
        let at_knot = view_kick(&q, 5000, 100_000);
        let base = ((100_000i32 * 0x3d + 5) & 0x7f) as usize;
        assert!((at_knot[0] - KICK_POINTS[base + 1][0] * 0.05).abs() < 1e-6);
        assert!((at_knot[1] - KICK_POINTS[base + 1][1] * 0.05).abs() < 1e-6);
    }

    /// On a rolled view too.
    #[test]
    fn kick_turns_the_view_in_its_own_frame() {
        assert_eq!(
            kicked_angles([10.0, 20.0, 5.0], [0.0, 0.0]),
            [10.0, 20.0, 5.0]
        );
        let [p, y, r] = kicked_angles([0.0, 90.0, 0.0], [0.05, 0.0]);
        assert!(p.abs() < 1e-4 && r.abs() < 1e-4);
        assert!(
            (y - (90.0 + 0.05f32.atan().to_degrees())).abs() < 1e-3,
            "{y}"
        );
        let [p, y, _] = kicked_angles([0.0, 0.0, 0.0], [0.0, 0.05]);
        assert!((p + 0.05f32.atan().to_degrees()).abs() < 1e-3, "{p}");
        assert!(y.abs() < 1e-4);
        // Rolled 90 degrees the view's up is the world's right: a kick up
        // it turns the yaw right.
        let axes = |a| {
            let a = vcod_common::pmove::aim::angles_to_axis_msvc(a);
            Mat3::from_cols_array_2d(&a)
        };
        let (view, kick) = ([10.0, 20.0, 5.0], [0.03, -0.04]);
        let left = axes(kicked_angles(view, kick)) * unkicked(kick);
        assert!(left.abs_diff_eq(axes(view), 1e-5), "the gun stays: {left}");
        let [_, y, r] = kicked_angles([0.0, 0.0, 90.0], [0.0, 0.05]);
        assert!(y < -2.0 && (r - 90.0).abs() < 1e-2, "{y} {r}");
    }

    #[test]
    fn sway_scale_eases_out_over_the_last_three_seconds() {
        assert_eq!(sway_scale(5.0, 10_000), 5.0);
        assert_eq!(sway_scale(5.0, 1500), 3.0);
        assert_eq!(sway_scale(5.0, 0), 1.0);
        assert_eq!(sway_scale(0.0, 0), 1.0);
    }

    /// Shock times wrap as retail's do.
    #[test]
    fn shock_times_at_the_i32_edges_do_not_overflow() {
        let p = default_shock();
        let _ = view_kick(&p, 10, i32::MIN);
        let _ = view_kick(&p, -10, i32::MAX);
        let _ = mouse(&p, 10, i32::MIN);
        let mut s = ShellShock::default();
        let _ = s.sound(&p, i32::MAX - 5, i32::MAX, i32::MIN + 5);
        let _ = s.sound(&p, 10, i32::MAX, 20);
    }

    #[test]
    fn mouse_damps_and_fades_back() {
        let p = default_shock();
        let full = mouse(&p, 0, 5000);
        assert_eq!(
            full,
            ShockMouse {
                sensitivity: 0.5,
                max_pitch: 90.0,
                max_yaw: 90.0
            }
        );
        // A second left of a 2 s fade: half way back.
        let m = mouse(&p, 4000, 5000);
        assert_eq!(m.sensitivity, 0.75);
        assert_eq!((m.max_pitch, m.max_yaw), (180.0, 180.0));
        assert_eq!(mouse(&p, 5000, 5000), ShockMouse::NONE);
    }

    /// In over 0.25 s, out over 2.5 s from 0.75 s before the end; the loop to 1.5 s before the end,
    /// faded over the 2 s after.
    #[test]
    fn sound_mix_follows_the_records_times() {
        let p = default_shock();
        let mut s = ShellShock::default();
        let (start, dur) = (10_000, 5000);
        let at = |s: &mut ShellShock, t: i32| s.sound(&p, start, dur, start + t);
        let first = at(&mut s, 125);
        let held = |s: &ShockSound| match &s.mix {
            ShockMix::Hold {
                volumes, room, wet, ..
            } => (*volumes, room.clone(), *wet),
            m => panic!("{m:?}"),
        };
        let (volumes, room, wet) = held(&first);
        assert!((volumes[0] - 0.55).abs() < 1e-6, "{volumes:?}");
        assert_eq!((room.as_str(), wet), ("underwater", 0.25));
        assert_eq!(first.loop_blend, Some(0.0));
        assert_eq!(first.cue, None);
        let full = at(&mut s, 2000);
        for (a, b) in held(&full).0.iter().zip(p.volumes) {
            assert!((a - b).abs() < 1e-6, "{full:?}");
        }
        // The end cue at 3500, a frame late plays 16 ms in.
        let end = at(&mut s, 3516);
        assert_eq!(end.cue, Some(("shellshock_end", 16)));
        assert_eq!(at(&mut s, 3532).cue, None);
        // Mod fade: off 2.5 s after 4250.
        let fading = at(&mut s, 4250 + 1250);
        assert!((held(&fading).0[0] - 0.55).abs() < 1e-6);
        let off = at(&mut s, 4250 + 2500);
        assert_eq!(off.mix, ShockMix::Release { fade_ms: 0 });
        // Loop: half faded a second past 3500, gone at 5500.
        assert_eq!(at(&mut s, 4500).loop_blend, Some(0.5));
        assert_eq!(at(&mut s, 5500).loop_blend, None);
        // A new shock before its end time aborts the end cue once.
        let again = s.sound(&p, 20_000, dur, 20_100);
        assert_eq!(again.cue, Some(("shellshock_end_abort", 0)));
        assert_eq!(s.sound(&p, 20_000, dur, 20_116).cue, None);
    }

    /// The decay shortens over the last second.
    #[test]
    fn screen_blend_captures_then_blends() {
        let p = default_shock();
        let mut s = ShellShock::default();
        assert_eq!(s.screen_blend(&p, 1000, 3000, 1000), Some(0));
        assert_eq!(s.screen_blend(&p, 1000, 3000, 1016), Some(400));
        assert_eq!(s.screen_blend(&p, 1000, 3000, 3500), Some(200));
        assert_eq!(s.screen_blend(&p, 1000, 3000, 4000), None);
        assert_eq!(s.screen_blend(&p, 1000, 3000, 3990), Some(0));
    }
}
