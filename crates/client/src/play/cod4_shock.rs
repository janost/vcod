//! CoD4 1.7's shellshock on the client (docs/research/cod4-client-view.md 8): the drawn snapshot's
//! `shellshockIndex` names a configstring (1954 + the index) whose `shock/<name>.shock` record
//! drives the screen blend, the camera's kick, the mouse and the sound mix.

use super::cod4::Cod4Session;
use super::shock::ShockMix;
use crate::audio::alias::ChannelVolumes;
use vcod_cod4::shock::{ScreenType, ShockParms};
use vcod_common::fguard;

/// The screen half of a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Screen {
    /// No blend; the saved still goes.
    Off,
    /// `RB_BlendSavedScreenBlurredCmd`: the last capture over this frame
    /// at `0.01 ^ (age / decay)`, then this frame captured.
    Blur(crate::screen_blend::Trail),
    /// The first frame of a flash: captured, nothing drawn.
    Save,
    /// `RB_BlendSavedScreenFlashedCmd`: the still times `grab` plus `white`, added to the frame;
    /// both the bytes the vertex colour carries.
    Flash { white: f32, grab: f32 },
}

/// The sensitivity's scale and the turn caps, degrees a second (0 for none).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub sensitivity: f32,
    pub max_pitch: f32,
    pub max_yaw: f32,
}

impl Look {
    pub const NONE: Look = Look {
        sensitivity: 1.0,
        max_pitch: 0.0,
        max_yaw: 0.0,
    };
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    pub mix: ShockMix,
    /// `SND_PlayBlendedSoundAliases(loop, loopSilent, fade)`.
    pub loop_blend: Option<(String, String, f32)>,
    /// A one-shot this frame and how far into it, ms.
    pub cue: Option<(String, i32)>,
}

impl Sound {
    fn idle(cue: Option<(String, i32)>) -> Sound {
        Sound {
            mix: ShockMix::Release { fade_ms: 0 },
            loop_blend: None,
            cue,
        }
    }
}

/// One frame's shellshock.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub screen: Screen,
    /// `cg.shellshock.viewDelta`: the forward axis's turn toward the left
    /// and up axes (`CG_PerturbCamera`).
    pub kick: [f32; 2],
    pub look: Look,
    pub sound: Sound,
}

impl Frame {
    pub fn rest() -> Frame {
        Frame {
            screen: Screen::Off,
            kick: [0.0, 0.0],
            look: Look::NONE,
            sound: Sound::idle(None),
        }
    }
}

/// `soundaliases/channels.def`'s rows, whose `bg_shock_volume_*` each a voice takes
/// (`iw3mp.exe` 0x4094a0 loops over the channels).
const CHANNELS: [&str; 33] = [
    "physics",
    "auto",
    "auto2",
    "autodog",
    "bulletimpact",
    "bulletwhizby",
    "element",
    "auto2d",
    "vehicle",
    "vehiclelimited",
    "menu",
    "body",
    "body2d",
    "reload",
    "reload2d",
    "item",
    "effects1",
    "effects2",
    "weapon",
    "weapon2d",
    "nonshock",
    "voice",
    "local",
    "local2",
    "ambient",
    "hurt",
    "player1",
    "player2",
    "music",
    "musicnopause",
    "mission",
    "announcer",
    "shellshock",
];

pub(crate) fn channel_volumes(p: &ShockParms) -> ChannelVolumes {
    CHANNELS.map(|c| p.volume(c))
}

/// The record of `shellshockIndex` `index`, which configstring 1954 + `index` names.
fn record(s: &Cod4Session, index: u32) -> Option<ShockParms> {
    let index = (1..16).contains(&index).then_some(index as u16)?;
    let name = s.gamestate()?.text(1954 + index);
    s.world()?
        .shock(&name)
        .filter(|_| !name.is_empty())
        .cloned()
}

/// The channel volumes `setChannelVolumes` takes off record `index`, 0 the console's.
pub(crate) fn script_volumes(s: &Cod4Session, index: usize) -> Option<ChannelVolumes> {
    match index {
        0 => s.level.console_shock.as_ref().map(|c| c.0.clone()),
        i => record(s, i as u32),
    }
    .map(|p| channel_volumes(&p))
}

/// `cg.snap`'s shock, as the frame takes it (`iw3mp.exe` 0x452907): its record, `shellshockTime`
/// and `shellshockDuration`; under an index of 0 [`command`]'s.
pub(crate) fn of_session(s: &Cod4Session) -> (Option<ShockParms>, i32, i32) {
    let ps = s.cg_snap_ps();
    let u = |w: usize| ps.map_or(0, |ps| ps.word(w));
    let (index, start, duration) = (
        u(vcod_cod4::ps_word!("shellshockIndex")),
        u(vcod_cod4::ps_word!("shellshockTime")) as i32,
        u(vcod_cod4::ps_word!("shellshockDuration")) as i32,
    );
    if index == 0
        && let Some((parms, start, duration)) = &s.level.console_shock
    {
        return (Some(parms.clone()), *start, *duration);
    }
    (record(s, index), start, duration)
}

/// `cg_shellshock <duration> [file]` (`iw3mp.exe` 0x42ab40, cod4-client-view.md 8.1).
pub(crate) fn command(s: &mut Cod4Session, args: &[String]) {
    use crate::console::log::print;
    let Some(now) = s.level.cg_time else {
        return;
    };
    let record = |name: &str| s.world().and_then(|w| w.shock(name)).cloned();
    let (duration, parms) = match args {
        [duration] => {
            let last = s.level.console_shock.as_ref().map(|(p, ..)| p.clone());
            (duration, last.or_else(|| record("hold_breath")))
        }
        [duration, file] => {
            let key = file.to_ascii_lowercase();
            if !s.world().is_some_and(|w| w.shocks.contains_key(&key)) {
                print(&format!("^1Error: couldn't open 'shock/{file}.shock'."));
            }
            (duration, record(file))
        }
        _ => return print("USAGE: cg_shellshock <duration> <filename?>"),
    };
    let duration = vcod_cod4::shock::ms(super::shock::atof(duration));
    if let Some(p) = parms {
        s.level.console_shock = Some((p, now, duration));
    }
}

/// The shock's ms left at `now`, 0 or less with none.
pub(crate) fn left_ms(parms: Option<&ShockParms>, start: i32, duration: i32, now: i32) -> i32 {
    parms.map_or(0, |_| start.wrapping_sub(now).wrapping_add(duration))
}

/// `CG_Flashbanged` (`iw3mp.exe` 0x42c6f3): a shock still running at `now` whose record is not a
/// `blurred` one (cod4-hud.md 19).
pub(crate) fn flashbanged(parms: Option<&ShockParms>, start: i32, duration: i32, now: i32) -> bool {
    left_ms(parms, start, duration, now) > 0
        && parms.is_some_and(|p| p.screen != ScreenType::Blurred)
}

/// What `cg.shellshock` carries from frame to frame.
#[derive(Default)]
pub struct Cod4Shock {
    /// A flash still has been captured for the running shock.
    still: bool,
    /// The end time whose end sound has already played.
    end_played_at: Option<i32>,
}

/// Client time `now` against a shock from `start` for `duration` ms.
#[derive(Clone, Copy)]
struct Span {
    start: i32,
    duration: i32,
    now: i32,
}

impl Span {
    fn elapsed(self) -> i32 {
        self.now.wrapping_sub(self.start)
    }

    /// Ms to the shock's end (negative past it).
    fn left(self) -> i32 {
        self.start
            .wrapping_add(self.duration)
            .wrapping_sub(self.now)
    }
}

/// 0 at `ms <= 0`, 1 at `ms >= span`. The fades read the time left, the mix's fade-in the time
/// spent.
fn ramp(ms: i32, span: i32) -> f32 {
    if ms <= 0 {
        0.0
    } else if ms >= span {
        1.0
    } else {
        ms as f32 / span as f32
    }
}

/// `value` reached `share` of the way from 1.
fn toward(value: f32, share: f32) -> f32 {
    value * share + (1.0 - share)
}

/// `BlendSmooth` (`iw3mp.exe` 0x44c9a0): a sine ease of `p` in 0..1.
fn ease(p: f32) -> f32 {
    0.5 + 0.5 * (std::f32::consts::PI * (p - 0.5)).sin()
}

/// A 0..1 factor through the vertex colour's byte (`f * 255` rounded).
fn colour_byte(f: f32) -> f32 {
    fguard::clamp((255.0 * f).round_ties_even(), 0.0, 255.0) / 255.0
}

/// The generic abort `iw3mp.exe` 0x44cb30 plays when a shock's sound is
/// dropped after its end sound played.
const GENERIC_ABORT: &str = "shellshock_end_abort";

impl Cod4Shock {
    /// The frame at client time `now`; `start` 0, or no record, is no shock. One runs once `now`
    /// reaches its start (the gate at `iw3mp.exe` 0x44d020); past the end its still and any end
    /// sound are dropped.
    pub fn frame(
        &mut self,
        parms: Option<&ShockParms>,
        start: i32,
        duration: i32,
        now: i32,
    ) -> Frame {
        let span = Span {
            start,
            duration,
            now,
        };
        match parms {
            Some(p) if start != 0 && span.elapsed() >= 0 => Frame {
                screen: self.blend(p, span),
                kick: kick(p, span),
                look: look(p, span),
                sound: self.mix(p, span),
            },
            _ => {
                self.still = false;
                Frame {
                    sound: Sound::idle(self.drop_end()),
                    ..Frame::rest()
                }
            }
        }
    }

    /// `iw3mp.exe` 0x44ca00 flashed, 0x44c8d0 blurred (cod4-client-view.md 8).
    fn blend(&mut self, p: &ShockParms, span: Span) -> Screen {
        let left = span.left();
        if span.duration <= 0 || left <= 0 || p.screen == ScreenType::None {
            self.still = false;
            return Screen::Off;
        }
        if p.screen == ScreenType::Blurred {
            // Every frame is captured, the first included, so the blur
            // has a capture from the next frame on.
            self.still = true;
            let share = ramp(left, p.blur_fade_ms);
            return Screen::Blur(crate::screen_blend::Trail {
                decay_ms: (share * p.blur_effect_ms as f32).round_ties_even() as i32,
                now: span.now,
            });
        }
        if !std::mem::replace(&mut self.still, true) {
            return Screen::Save;
        }
        let fade = |span_ms| colour_byte(ease(ramp(left, span_ms)));
        Screen::Flash {
            white: fade(p.flash_white_fade_ms),
            grab: fade(p.flash_shot_fade_ms),
        }
    }

    /// `iw3mp.exe` 0x44cbc0 (cod4-client-view.md 8).
    fn mix(&mut self, p: &ShockParms, span: Span) -> Sound {
        if !p.sound {
            return Sound::idle(self.drop_end());
        }
        // Fades out over `soundFadeOutTime`, ending `soundModEndDelay` past the shock.
        let until_off = span
            .left()
            .wrapping_add(p.mod_end_delay_ms)
            .wrapping_add(p.fade_out_ms);
        let hold = |fade_ms| ShockMix::Hold {
            volumes: channel_volumes(p),
            room: p.room.clone(),
            wet: p.wet,
            fade_ms,
        };
        let mix = if span.elapsed() < p.fade_in_ms {
            hold(p.fade_in_ms.wrapping_sub(span.elapsed()))
        } else if until_off > p.fade_out_ms {
            hold(0)
        } else {
            ShockMix::Release { fade_ms: until_off }
        };
        // The loop runs to `soundLoopEndDelay` past the shock plus its
        // fade, blending toward the silent twin over that fade.
        let loop_left = span
            .left()
            .wrapping_add(p.loop_end_delay_ms)
            .wrapping_add(p.loop_fade_ms);
        let loop_blend = (loop_left > 0).then(|| {
            (
                p.sound_loop.clone(),
                p.sound_loop_silent.clone(),
                1.0 - ramp(loop_left, p.loop_fade_ms),
            )
        });
        let end_at = span
            .start
            .wrapping_add(span.duration)
            .wrapping_add(p.loop_end_delay_ms);
        let cue = if span.now < end_at {
            // A shock restarted or stretched before its end: the end
            // already played is cut off.
            self.end_played_at
                .take()
                .map(|_| (p.sound_end_abort.clone(), 0))
        } else if self.end_played_at.replace(end_at) != Some(end_at) {
            Some((p.sound_end.clone(), span.now.wrapping_sub(end_at)))
        } else {
            None
        };
        Sound {
            mix,
            loop_blend,
            cue,
        }
    }

    /// Forgets a played end sound, cutting it off with the generic abort.
    fn drop_end(&mut self) -> Option<(String, i32)> {
        self.end_played_at
            .take()
            .map(|_| (GENERIC_ABORT.to_string(), 0))
    }
}

/// `iw3mp.exe` 0x44cf10: 1.1's kick over the same table, its radius eased out over the last 3 s.
fn kick(p: &ShockParms, span: Span) -> [f32; 2] {
    let k = crate::play::shock::ShockParams {
        kick_rate: p.kick_rate,
        kick_radius: p.kick_radius,
        ..crate::play::shock::ShockParams::defaults()
    };
    crate::play::shock::view_kick(&k, span.elapsed(), span.duration)
}

/// `iw3mp.exe` 0x44ce30: held while `lookControl_fadeTime` or more is left, then eased back to
/// none.
fn look(p: &ShockParms, span: Span) -> Look {
    let left = span.left();
    if !p.look || left <= 0 {
        return Look::NONE;
    }
    let share = ramp(left, p.look_fade_ms);
    Look {
        sensitivity: toward(p.sensitivity, share),
        max_pitch: p.max_pitch_speed / share,
        max_yaw: p.max_yaw_speed / share,
    }
}

/// The times wrap as retail's do.
#[cfg(test)]
#[test]
fn shock_times_at_the_i32_edges_do_not_overflow() {
    assert!(!flashbanged(None, i32::MIN, 100, 1000));
    let p = ShockParms::default();
    for start in [i32::MIN, -5, 990, i32::MAX] {
        for duration in [i32::MIN, 0, i32::MAX - 5, i32::MAX] {
            for now in [1000, i32::MIN + 5] {
                let _ = Cod4Shock::default().frame(Some(&p), start, duration, now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flash() -> ShockParms {
        ShockParms::from_text(
            "bg_shock_screenType \"flashed\"\n\
             bg_shock_screenFlashWhiteFadeTime \"3.5\"\n\
             bg_shock_screenFlashShotFadeTime \"1.0\"\n\
             bg_shock_soundLoop \"flashbang_tinnitus_loop\"\n\
             bg_shock_soundLoopSilent \"flashbang_tinnitus_loop_silent\"\n\
             bg_shock_soundEnd \"flashbang_tinnitus_end\"\n\
             bg_shock_soundEndAbort \"flashbang_tinnitus_abort\"\n\
             bg_shock_soundFadeInTime \".25\"\n\
             bg_shock_soundFadeOutTime \"2.0\"\n\
             bg_shock_soundModEndDelay \"1.5\"\n\
             bg_shock_soundLoopFadeTime \"2\"\n\
             bg_shock_soundLoopEndDelay \"2.0\"\n\
             bg_shock_volume_weapon \"0.1\"\n\
             bg_shock_lookControl \"0\"",
        )
    }

    /// A 6 s flashbang; the white eases out over the last 3.5 s, the still over the last one.
    #[test]
    fn a_flashbang_whites_out_then_fades_to_the_still() {
        let p = flash();
        let mut s = Cod4Shock::default();
        assert_eq!(s.frame(Some(&p), 1000, 6000, 1000).screen, Screen::Save);
        assert_eq!(
            s.frame(Some(&p), 1000, 6000, 1050).screen,
            Screen::Flash {
                white: 1.0,
                grab: 1.0
            }
        );
        let Screen::Flash { white, grab } = s.frame(Some(&p), 1000, 6000, 5250).screen else {
            panic!()
        };
        // 1.75 s of the 3.5 left: half way down the white's ease.
        assert_eq!(white, colour_byte(0.5));
        assert_eq!(grab, 1.0);
        let Screen::Flash { grab, .. } = s.frame(Some(&p), 1000, 6000, 6500).screen else {
            panic!()
        };
        assert_eq!(grab, colour_byte(ease(0.5)));
        assert_eq!(s.frame(Some(&p), 1000, 6000, 7000).screen, Screen::Off);
        // A new shock saves a new still.
        assert_eq!(s.frame(Some(&p), 8000, 2000, 8000).screen, Screen::Save);
    }

    /// `soundLoopEndDelay` is 2 s; the end plays once while the loop blends toward its silent twin.
    #[test]
    fn the_flashbangs_tinnitus_loops_then_ends() {
        let p = flash();
        let mut s = Cod4Shock::default();
        let f = s.frame(Some(&p), 1000, 6000, 1000);
        let hold = |fade_ms| ShockMix::Hold {
            volumes: channel_volumes(&p),
            room: p.room.clone(),
            wet: p.wet,
            fade_ms,
        };
        assert_eq!(f.sound.mix, hold(250));
        let l = f.sound.loop_blend.clone().unwrap();
        assert_eq!((l.0.as_str(), l.2), ("flashbang_tinnitus_loop", 0.0));
        let f = s.frame(Some(&p), 1000, 6000, 2000);
        assert_eq!(f.sound.mix, hold(0));
        assert_eq!(s.frame(Some(&p), 1000, 6000, 8000).sound.cue, None);
        let f = s.frame(Some(&p), 1000, 6000, 9050);
        assert!(f.sound.loop_blend.is_some());
        assert_eq!(f.sound.cue, Some(("flashbang_tinnitus_end".into(), 50)));
        // 1 s into the loop's 2 s fade.
        let f = s.frame(Some(&p), 1000, 6000, 10_000);
        assert_eq!(f.sound.loop_blend.unwrap().2, 0.5);
        // The mix goes back over the 2 s from 1.5 s past the shock.
        assert_eq!(f.sound.mix, ShockMix::Release { fade_ms: 500 });
        assert_eq!(f.sound.cue, None);
        assert_eq!(s.frame(Some(&p), 1000, 6000, 11_050).sound.loop_blend, None);
        // The look is the record's to leave alone; the kick runs.
        assert_eq!(f.look, Look::NONE);
        assert_ne!(s.frame(Some(&p), 1000, 6000, 2000).kick, [0.0, 0.0]);
    }

    /// The concussion's record: 35 degrees a second, both easing back over its last 2 s.
    #[test]
    fn the_concussion_caps_the_turn() {
        let p = ShockParms::from_text(
            "bg_shock_lookControl \"1\"\n\
             bg_shock_lookControl_maxpitchspeed \"35\"\n\
             bg_shock_lookControl_maxyawspeed \"35\"\n\
             bg_shock_lookControl_mousesensitivityscale \"0.1\"\n\
             bg_shock_lookControl_fadeTime \"2\"",
        );
        let mut s = Cod4Shock::default();
        let f = s.frame(Some(&p), 1000, 4000, 2000);
        assert_eq!(
            f.look,
            Look {
                sensitivity: 0.1,
                max_pitch: 35.0,
                max_yaw: 35.0
            }
        );
        let f = s.frame(Some(&p), 1000, 4000, 4000);
        assert!((f.look.sensitivity - 0.55).abs() < 1e-6);
        assert_eq!(f.look.max_yaw, 70.0);
        assert_eq!(s.frame(Some(&p), 1000, 4000, 5000).look, Look::NONE);
    }

    /// The mouse under `p` over a shock: finite turns at every frame.
    fn turns(p: &ShockParms) {
        let mut s = Cod4Shock::default();
        for now in (1000..12_000).step_by(500) {
            let f = s.frame(Some(p), 1000, 4000, now);
            for ms in [0.0, 10.0] {
                let mut cap = crate::play::shock::TurnCap::default();
                cap.set(ms, [f.look.max_pitch, f.look.max_yaw]);
                let t = cap.turn([5.0 * f.look.sensitivity; 2]);
                assert!(t.iter().all(|d| d.is_finite()), "{t:?} {:?}", f.look);
            }
        }
    }

    #[test]
    fn hostile_look_values_leave_a_finite_turn() {
        for bad in ["nan", "inf", "-1", "1e39"] {
            turns(&ShockParms::from_text(&format!(
                "bg_shock_lookControl_maxpitchspeed \"{bad}\"\n\
                 bg_shock_lookControl_maxyawspeed \"{bad}\"\n\
                 bg_shock_lookControl_mousesensitivityscale \"{bad}\"\n\
                 bg_shock_volume_weapon \"{bad}\""
            )));
        }
    }

    #[test]
    fn a_hostile_shock_file_never_panics() {
        let good = "bg_shock_viewKickPeriod \"0.75\"\n\
             bg_shock_soundFadeInTime \"0.25\"\n\
             bg_shock_soundLoopEndDelay \"-3\"\n\
             bg_shock_volume_weapon \"0.1\"\n\
             bg_shock_lookControl \"1\"\n\
             bg_shock_lookControl_fadeTime \"2\"\n\
             bg_shock_lookControl_maxpitchspeed \"90\"\n\
             bg_shock_lookControl_maxyawspeed \"90\"\n\
             bg_shock_lookControl_mousesensitivityscale \"0.5\"";
        vcod_common::testing::fuzz("cod4 shock", good.as_bytes(), 3000, |b| {
            turns(&ShockParms::from_text(&vcod_common::text::latin1(b)));
        });
    }
}

#[cfg(test)]
#[test]
fn the_zones_hold_the_shocks_records_and_the_console_plays_them() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let w = crate::play::cod4::live::crash_world().unwrap();
    let flash = w.shock("flashbang").unwrap();
    assert_eq!(flash.screen, ScreenType::Flashed);
    assert!(!flash.movement && !flash.look);
    let conc = w.shock("concussion_grenade_mp").unwrap();
    assert!(conc.movement && conc.look);
    let ((sounds, _), _) = crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
    for a in [&flash.sound_loop, &flash.sound_end, &conc.sound_loop] {
        assert!(sounds.has(a), "{a}");
    }
    let path = vcod_common::manifest_path!("/../cod4/tests/fixtures/net/play-1.7-csb0-shooter.txt");
    let mut s = Cod4Session::open_capture(&std::fs::read_to_string(path).unwrap()).unwrap();
    s.set_world(w.clone());
    let c = crate::cod4_client::Cod4Client::new(s, Default::default());
    let mut sess = crate::session::Session::Cod4(Box::new(c));
    let mut shock = |line: &[&str]| {
        let known = sess.shellshock(line.iter().map(|a| a.to_string()).collect());
        assert!(known.is_ok(), "the command is unknown");
        let s = &mut sess.cod4_mut().unwrap().session;
        let shock = of_session(s);
        let mut ms = 0.0;
        while s.level.cg_time.is_none() {
            ms += 50.0;
            s.step(ms).unwrap();
        }
        (shock, s.level.cg_time.unwrap())
    };
    let (early, now) = shock(&["5", "flashbang"]);
    assert_eq!(early.0, None, "no snapshot yet");
    for (line, name, duration) in [
        (&["2"][..], "hold_breath", 2000),
        (&["1.5", "Flashbang"], "flashbang", 1500),
        (&["3"], "flashbang", 3000),
        (&["1", "no_such_file"], "default", 1000),
        (&[], "default", 1000),
        (&["1", "flashbang", "2"], "default", 1000),
    ] {
        let want = (w.shock(name).cloned(), now, duration);
        assert_eq!(shock(line).0, want, "{line:?}");
    }
}
