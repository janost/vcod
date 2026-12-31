//! CoD2's and CoD4's priorities over the channels' volumes and the room, and the server commands
//! that set them. CoD1 has one level of each, which its shellshock alone holds.

use crate::play::shock::atof;
use vcod_common::fguard;
use vcod_common::text::atoi;

/// The shellshock's priorities.
pub(super) const SHOCK_ROOM: usize = 2;
pub(super) const SHOCK_VOLUMES: usize = 3;
/// The held breath's.
pub(super) const BREATH_VOLUMES: usize = 1;

#[derive(Clone, Debug, PartialEq)]
struct Slot<const N: usize> {
    /// Each level now, its target and its change per ms.
    levels: [[f32; 3]; N],
    active: bool,
}

/// `P` priorities over `N` levels: the highest active one is in force, 0 always on
/// (`SND_Init`, CoD2 Mac 0x4b496).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Priorities<const P: usize, const N: usize> {
    slots: [Slot<N>; P],
    active: usize,
}

/// The rate over `fade_ms`, 1 ms at least.
fn rate(from: f32, to: f32, fade_ms: i32) -> f32 {
    (to - from) / fade_ms.max(1) as f32
}

impl<const P: usize, const N: usize> Priorities<P, N> {
    /// Priority 0 alone, at `rest`.
    pub(super) fn new(rest: f32) -> Self {
        Priorities {
            slots: std::array::from_fn(|i| Slot {
                levels: [[rest, rest, 0.0]; N],
                active: i == 0,
            }),
            active: 0,
        }
    }

    /// `SND_SetEnvironmentEffects`, `SND_SetChannelVolumes` (CoD2 Mac 0x4a782, 0x4a2de; CoD4
    /// `iw3mp.exe` 0x5c5270, 0x5c4ae0): `prio` fades from the levels in force to `to` and takes
    /// over unless a higher one is active.
    pub(super) fn set(&mut self, prio: usize, to: [f32; N], fade_ms: i32) {
        if prio >= P {
            return;
        }
        let from = self.levels();
        self.slots[prio] = Slot {
            levels: std::array::from_fn(|i| [from[i], to[i], rate(from[i], to[i], fade_ms)]),
            active: true,
        };
        if !self.slots[prio + 1..].iter().any(|s| s.active) {
            self.active = prio;
        }
    }

    /// `SND_DeactivateEnvironmentEffects`, `SND_DeactivateChannelVolumes` (CoD2 Mac 0x4a682,
    /// 0x4a3b0; CoD4 0x5c5360, 0x5c4ba0): the next lower active priority fades back in from the
    /// levels in force.
    pub(super) fn deactivate(&mut self, prio: usize, fade_ms: i32) {
        if !(1..P).contains(&prio) {
            return;
        }
        self.slots[prio].active = false;
        if prio != self.active {
            return;
        }
        let from = self.levels();
        self.active = (0..prio).rfind(|&i| self.slots[i].active).unwrap_or(0);
        for (l, from) in self.slots[self.active].levels.iter_mut().zip(from) {
            *l = [from, l[1], rate(from, l[1], fade_ms)];
        }
    }

    /// `SND_Update`'s step over `ms` (CoD2 Mac 0x4df64): each level in force stops on its target.
    pub(super) fn advance(&mut self, ms: f32) {
        for [now, target, rate] in &mut self.slots[self.active].levels {
            *now += *rate * ms;
            if (*rate < 0.0 && *now <= *target) || (*rate > 0.0 && *target <= *now) {
                (*now, *rate) = (*target, 0.0);
            }
        }
    }

    /// The levels in force.
    pub(super) fn levels(&self) -> [f32; N] {
        self.slots[self.active].levels.map(|l| l[0])
    }
}

/// A script's sound command, the same letters and units in CoD2 (Mac 0x1e2ea4) and CoD4
/// (`iw3mp.exe` 0x44be40): cod2-sound.md 7.7, 7.12 and 7.13.
#[derive(Clone, Debug, PartialEq)]
pub enum MixCommand {
    /// `r <priority> "<room>" <dry> <wet> <fade s>`. vcod reads no room type and no dry level.
    Reverb { prio: usize, wet: f32, fade_ms: i32 },
    /// `D <priority> <fade s>`.
    ReverbOff { prio: usize, fade_ms: i32 },
    /// `E <priority> <shock> <fade s>`: the volumes of shellshock record `shock`.
    Volumes {
        prio: usize,
        shock: usize,
        fade_ms: i32,
    },
    /// `F <priority> <fade s>`.
    VolumesOff { prio: usize, fade_ms: i32 },
    /// `o <alias>`, `musicPlay`. CoD4's second word is not read: whether the track's rate follows
    /// the time scale.
    Music(String),
    /// `p <fade ms>`, `musicStop`.
    MusicStop(i64),
    /// `q <volume> <ms>`, `soundFade`.
    Fade(f32, i32),
}

impl MixCommand {
    /// `None` for another command, a wrong word count and a priority or a record there is not.
    pub fn parse(words: &[String]) -> Option<MixCommand> {
        let index = |i: usize, end: usize| {
            let n = usize::try_from(atoi(&words[i])).ok();
            n.filter(|&n| n < end)
        };
        let fade_ms = |i: usize| ((atof(&words[i]) * 1000.0 + 0.5).floor() as i32).max(0);
        let arg = |i: usize| words.get(i).map_or("", String::as_str);
        Some(match (words.first()?.bytes().next()?, words.len()) {
            (b'r', 6) => MixCommand::Reverb {
                prio: index(1, 3)?,
                wet: fguard::clamp(atof(&words[4]), 0.0, 1.0),
                fade_ms: fade_ms(5),
            },
            (b'D', 3) => MixCommand::ReverbOff {
                prio: index(1, 3)?,
                fade_ms: fade_ms(2),
            },
            (b'E', 4) => MixCommand::Volumes {
                prio: index(1, 4)?,
                shock: index(2, 16)?,
                fade_ms: fade_ms(3),
            },
            (b'F', 3) => MixCommand::VolumesOff {
                prio: index(1, 4)?,
                fade_ms: fade_ms(2),
            },
            (b'o', _) => MixCommand::Music(arg(1).to_string()),
            (b'p', _) => MixCommand::MusicStop(i64::from(atoi(arg(1)))),
            (b'q', _) => {
                let volume = arg(1).trim().parse().unwrap_or(0.0);
                MixCommand::Fade(volume, atoi(arg(2)))
            }
            _ => return None,
        })
    }
}
