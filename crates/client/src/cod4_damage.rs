//! CoD4 1.7's damage feedback on the 2D layer (docs/research/cod4-hud.md 19): the pulsing
//! `overlay_low_health` (`iw3mp.exe` 0x442e70) and the `hit_direction` icons (0x42c6e0).

use crate::hud::HudQuad;
use crate::hud::cod2elem::ScreenPlacement;
use glam::Vec3;
use vcod_cod4::net::parse::Snapshot;
use vcod_cod4::ps_word;
use vcod_common::fguard;
use vcod_common::net::Msec;
use vcod_common::net::snapshot::ViewOwner;

/// `hud_healthOverlay_pulseStart`: the health fraction under which the
/// overlay throbs, and `regenPauseTime` in ms.
const PULSE_START: f32 = 0.55;
const REGEN_PAUSE_MS: i32 = 8000;
/// A beat's three legs: the beat's magnitude times this, eased to over
/// these ms (`phaseOne_pulseDuration`, `phaseTwo_*`, `phaseThree_*`).
const LEGS: [(f32, i32); 3] = [(1.0, 150), (0.7, 320), (0.6, 400)];
/// The four beats' magnitudes (0x442c23..0x442e5e).
const BEATS: [f32; 4] = [1.0, 0.8, 0.6, 0.3];
/// After the last beat: `phaseEnd_toAlpha` over `phaseEnd_pulseDuration`.
const REST: (f32, i32) = (0.0, 700);

/// `cg_hudDamageIconWidth`, `-Height`, `-Offset` and `-Time` (0x43b3ab..
/// 0x43b4b1); `cg_hudDamageIconInScope` is 0.
const ICON_W: f32 = 128.0;
const ICON_H: f32 = 64.0;
const ICON_OFFSET: f32 = 128.0;
const ICON_MS: i32 = 2000;
/// 0x445f4a.
const FLASH_MS: i32 = 500;
/// The icons' material.
pub(crate) const HIT_DIRECTION: &str = "hit_direction";
/// `damageYaw` and `damagePitch` both 255: a hit from no direction.
const NO_DIRECTION: (u32, u32) = (255, 255);

use vcod_cod4::net::flags::PM_DEAD;

/// A straight ease of the overlay's alpha; `ms` from `start`.
#[derive(Clone, Copy, Debug, Default)]
struct Ease {
    from: f32,
    to: f32,
    start: i32,
    ms: i32,
}

impl Ease {
    fn at(&self, now: i32) -> f32 {
        let t = now.wrapping_sub(self.start).max(0);
        if self.ms <= 0 || t >= self.ms {
            return self.to;
        }
        self.from + (self.to - self.from) * (t as f32 / self.ms as f32)
    }

    fn running(&self, now: i32) -> bool {
        self.start.wrapping_add(self.ms).wrapping_sub(now) > 0
    }

    /// The next ease, on from where this one aimed.
    fn then(&mut self, to: f32, ms: i32, now: i32) {
        *self = Ease {
            from: self.to,
            to,
            start: now,
            ms,
        };
    }
}

/// The low-health overlay's throb (0x442c20, state at `cg` + 0x50334..0x50354): under
/// [`PULSE_START`] four beats, each in three legs, then rest.
#[derive(Clone, Copy, Debug, Default)]
struct Throb {
    ease: Ease,
    /// Which of [`BEATS`] and which of its [`LEGS`] come next.
    beat: usize,
    leg: usize,
    beating: bool,
    /// When the health last fell under the start.
    hurt_at: i32,
    last_health: f32,
}

impl Throb {
    /// The respawn's reset (0x44610a); the ease's start and source survive it.
    fn reset(&mut self) {
        *self = Throb {
            ease: Ease {
                to: REST.0,
                ms: 0,
                ..self.ease
            },
            hurt_at: self.hurt_at,
            last_health: 1.0,
            ..Throb::default()
        };
    }

    /// `health` is 0..1; a fall under the start begins the beats again.
    fn step(&mut self, health: f32, now: i32) {
        let low = health < PULSE_START;
        if low && health < self.last_health {
            self.hurt_at = now;
            self.beat = 0;
        }
        self.last_health = health;
        if self.ease.running(now) {
            return;
        }
        self.beating |= low;
        if !self.beating {
            return;
        }
        let Some(&magnitude) = BEATS.get(self.beat) else {
            self.beating = false;
            self.leg = 0;
            self.ease.then(REST.0, REST.1, now);
            return;
        };
        let (scale, ms) = LEGS[self.leg];
        self.ease
            .then(fguard::clamp(magnitude * scale, 0.0, 1.0), ms, now);
        self.leg = (self.leg + 1) % LEGS.len();
        // A beat's last leg moves on once the regen pause, less three
        // beats, has run since the hurt.
        let beat_ms: i32 = LEGS.iter().map(|l| l.1).sum();
        if self.leg == 0 && now.wrapping_sub(self.hurt_at) >= REGEN_PAUSE_MS - 3 * beat_ms {
            self.beat += 1;
        }
    }
}

/// One of the eight slots (`iw3mp.exe` 0x79e6b8): when, for how long, and the hit's yaw in the
/// world.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Icon {
    pub start: i32,
    pub ms: i32,
    pub yaw: f32,
}

/// What the last taken snapshot's playerstate held.
#[derive(Clone, Copy, Debug)]
struct Seen {
    server_time: i32,
    spawn: ViewOwner,
    damage_event: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Cod4Damage {
    throb: Throb,
    icons: [Icon; 8],
    seen: Option<Seen>,
    /// The newest snapshot's health fraction.
    health: f32,
    /// The state of the CRT `rand()` the icons' jitter draws on.
    rng: vcod_common::rng::MsvcRand,
    /// The view's and gun's kick of the last hit (`play::cod4_kick`).
    kick: vcod_cod4::pmove::aim::DamageKick,
    /// When the last hit's flash is over.
    flash_end: i32,
    /// The last frame's drawn view, degrees, which a hit is measured against
    /// (cod4-client-view.md 14.2).
    view: Vec3,
    /// The client's own `bg_viewKick*`.
    pub(crate) view_kick: vcod_cod4::pmove::aim::ViewKick,
}

impl Cod4Damage {
    /// Takes in the snapshots newer than the last taken and steps the throb at cg time `now`;
    /// `view` is this frame's drawn one.
    pub(crate) fn update(&mut self, snaps: &[Snapshot], now: i32, view: Vec3) {
        let after = self.seen.map_or(i32::MIN, |s| s.server_time);
        for snap in snaps
            .iter()
            .filter(|s| s.server_time > Msec::from_raw(after))
        {
            self.take(snap, now);
        }
        self.view = view;
        if let Some(newest) = snaps.last() {
            self.health = health_frac(newest);
        }
        // The owner draw neither steps nor draws at 0 health.
        if self.health != 0.0 {
            self.throb.step(self.health, now);
        }
    }

    /// A respawn on the first snapshot or on a new spawn, else a hit on a new `damageEvent` with a
    /// `damageCount` (`CG_DamageFeedback`, 0x445d00).
    fn take(&mut self, snap: &Snapshot, now: i32) {
        let ps = &snap.ps;
        let word = |w: usize| ps.word(w);
        let seen = Seen {
            server_time: snap.server_time.raw(),
            spawn: ps.view_owner(),
            damage_event: word(ps_word!("damageEvent")),
        };
        let Some(last) = self.seen.replace(seen) else {
            return self.respawn();
        };
        if last.spawn != seen.spawn {
            return self.respawn();
        }
        let count = word(ps_word!("damageCount"));
        if last.damage_event == seen.damage_event || count == 0 {
            return;
        }
        let (yaw, pitch) = (word(ps_word!("damageYaw")), word(ps_word!("damagePitch")));
        // `cg.snap`, still the snapshot before (cod4-client-view.md 14.2).
        let time = last.server_time;
        self.kick = crate::play::cod4_kick::damage_kick(
            count,
            (yaw, pitch),
            self.view,
            time,
            &self.view_kick,
        );
        self.flash_end = now.wrapping_add(FLASH_MS);
        if (yaw, pitch) != NO_DIRECTION {
            self.mark(time, yaw);
        }
    }

    /// `CG_Respawn` (0x445fa0): the slots cleared, the throb reset.
    fn respawn(&mut self) {
        self.icons = [Icon::default(); 8];
        self.throb.reset();
        self.kick = Default::default();
    }

    /// The oldest slot takes a hit from the byte angle `yaw`, jittered up
    /// to 10 degrees either way (0x445eb0..0x445f2f).
    fn mark(&mut self, server_time: i32, yaw: u32) {
        let jitter = (self.rng.unit() - 0.5) * 20.0;
        let degrees = yaw as f32 / 255.0 * 360.0;
        let oldest = self
            .icons
            .iter_mut()
            .reduce(|a, b| if b.start < a.start { b } else { a })
            .expect("eight slots");
        *oldest = Icon {
            start: server_time,
            ms: ICON_MS,
            yaw: (degrees + jitter).rem_euclid(360.0),
        };
    }

    /// The last hit's kick (cod4-client-view.md 14.2).
    pub(crate) fn kick(&self) -> vcod_cod4::pmove::aim::DamageKick {
        self.kick
    }

    /// The red over the whole screen (`iw3mp.exe` 0x42c600): the hit's pitch kick, 5 at most, fading
    /// over its half second.
    pub(crate) fn flash(&self, now: i32) -> [f32; 4] {
        let left = self.flash_end.wrapping_sub(now).max(0) as f32 / FLASH_MS as f32;
        [
            0.2,
            0.0,
            0.0,
            (self.kick.pitch * left).abs().min(5.0) / 5.0 * 0.7,
        ]
    }

    /// The eight slots, what the live gate reads.
    #[cfg(test)]
    pub(crate) fn icons(&self) -> &[Icon; 8] {
        &self.icons
    }

    /// 0 while the health reads 0.
    pub(crate) fn overlay_alpha(&self, now: i32) -> f32 {
        if self.health == 0.0 {
            0.0
        } else {
            self.throb.ease.at(now)
        }
    }

    /// Each live slot a quad [`ICON_OFFSET`] below the screen's centre, swung by the view's yaw
    /// less the hit's: whole for the first half of its time, then fading. None while `hidden` (a
    /// sight's overlay up, or a shellshock's screen blend).
    pub(crate) fn icon_quads(
        &self,
        sp: &ScreenPlacement,
        now: i32,
        view_yaw: f32,
        hidden: bool,
        texture: &str,
    ) -> Vec<HudQuad> {
        if hidden {
            return Vec::new();
        }
        let centre = [sp.axis(0, 0.0, 0.0, 2).0, sp.axis(1, 0.0, 0.0, 2).0];
        let [sx, sy] = sp.virtual_to_real;
        let half_w = sx * ICON_W * 0.5;
        let near = sy * ICON_OFFSET;
        let far = sy * ICON_H + near;
        // The far edge first, as the texture's top.
        let corners = [
            [half_w, far],
            [-half_w, far],
            [-half_w, near],
            [half_w, near],
        ];
        let live = self.icons.iter().filter_map(|icon| {
            let age = now.wrapping_sub(icon.start);
            (age > 0 && age < icon.ms).then_some((icon, age))
        });
        live.map(|(icon, age)| {
            let fade = 2.0 - (2 * age) as f32 / icon.ms as f32;
            let (sin, cos) = (view_yaw - icon.yaw).to_radians().sin_cos();
            HudQuad {
                verts: corners.map(|c| turn_on_grid(centre, c, [sin, cos], [sx, sy])),
                uvs: HudQuad::UNIT_UVS,
                rgba: [1.0, 1.0, 1.0, fade.min(1.0)],
                texture: texture.into(),
            }
        })
        .collect()
    }
}

/// `[x, y]` are real pixels off `centre`, turned as the 640x480 grid (scales `[sx, sy]`) would turn
/// them.
fn turn_on_grid(
    centre: [f32; 2],
    [x, y]: [f32; 2],
    [sin, cos]: [f32; 2],
    [sx, sy]: [f32; 2],
) -> [f32; 2] {
    [
        centre[0] + cos * x - sin * y * sx / sy,
        centre[1] + cos * y + sin * x * sy / sx,
    ]
}

/// The health fraction (0x442640): `stats[0] / stats[2]` in 0..1, 0 for
/// a dead body or an unset stat.
fn health_frac(snap: &Snapshot) -> f32 {
    let ps = &snap.ps;
    let (hp, max) = (ps.stats[0], ps.stats[2]);
    if hp == 0 || max == 0 || ps.word(ps_word!("pm_type")) == PM_DEAD {
        return 0.0;
    }
    fguard::clamp(hp as f32 / max as f32, 0.0, 1.0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// cod4-hud.md 19.
    #[test]
    fn the_throb_runs_its_legs_and_ends_at_rest() {
        let mut p = Throb::default();
        p.reset();
        p.step(0.5, 1000);
        assert_eq!((p.ease.to, p.ease.ms), (1.0, 150));
        assert_eq!(p.ease.at(1075), 0.5);
        p.step(0.5, 1150);
        assert!((p.ease.to - 0.7).abs() < 1e-6 && p.ease.ms == 320);
        p.step(0.5, 1470);
        assert!((p.ease.to - 0.6).abs() < 1e-6 && p.ease.ms == 400);
        // 1000 - 3 * 870 + 8000 = 6390: not yet, the first beat again.
        assert_eq!(p.beat, 0);
        p.step(0.9, 1870);
        assert_eq!(p.ease.to, 1.0, "a beat running keeps going over 0.55");
        let mut q = p;
        q.beat = 4;
        q.step(0.9, 2020);
        assert_eq!((q.ease.to, q.ease.ms, q.beating), (0.0, 700, false));
        q.step(0.9, 3000);
        assert_eq!(q.ease.at(3000), 0.0);
        let at = |ms: i32| (i32::MAX - 100).wrapping_add(ms);
        let mut p = Throb::default();
        p.reset();
        p.step(0.5, at(0));
        assert_eq!(p.ease.at(at(75)), 0.5, "across the wrap");
        p.step(0.5, at(150));
        p.step(0.5, at(470));
        assert!((p.ease.to - 0.6).abs() < 1e-6 && p.beat == 0);
    }

    fn snap(time: i32, words: &[(&str, u32)], hp: i32, spawn: i32) -> Snapshot {
        let mut ps = vcod_cod4::net::delta::PlayerState::default();
        for (name, v) in words {
            let f = vcod_cod4::net::fields::PLAYER_STATE
                .iter()
                .find(|f| f.name == *name)
                .expect("a playerstate field");
            ps.words[f.word()] = *v;
        }
        ps.stats[0] = hp;
        ps.stats[2] = 100;
        ps.stats[4] = spawn;
        Snapshot {
            message_num: 0,
            server_time: Msec::from_raw(time),
            delta_num: 0,
            base: None,
            snap_flags: 0,
            ps,
            entities: Vec::new(),
            clients: Vec::new(),
            wire: Default::default(),
        }
    }

    /// As [`crate::cod2_player_hud::tests::follow`].
    pub(crate) fn follow(d: &mut Cod4Damage, pair: [(u32, u32); 2], now: i32) -> [bool; 3] {
        let of = |(client, event): (u32, u32), time| {
            let words = [
                ("clientNum", client),
                ("damageEvent", event),
                ("damageCount", 100),
            ];
            snap(time, &words, 100, 0)
        };
        let snaps = [of(pair[0], now - 50), of(pair[1], now)];
        d.update(&snaps, now, Vec3::ZERO);
        let icon = d.icons().iter().any(|i| i.ms > 0);
        [icon, d.flash(now)[3] > 0.0, d.kick().time != 0]
    }

    /// cod4-hud.md 19.
    #[test]
    fn a_hit_marks_the_oldest_slot_and_a_respawn_clears_them() {
        let mut d = Cod4Damage::default();
        let mut hit = |time, event, count, yaw, pitch, spawn| {
            let words = [
                ("damageEvent", event),
                ("damageCount", count),
                ("damageYaw", yaw),
                ("damagePitch", pitch),
            ];
            d.update(&[snap(time, &words, 100, spawn)], time, Vec3::ZERO);
            let marked = d.icons().iter().filter(|i| i.ms > 0).count();
            (marked, d.clone())
        };
        assert_eq!(hit(1000, 0, 0, 0, 0, 1).0, 0);
        let (marked, first) = hit(1100, 1, 30, 64, 0, 1);
        assert_eq!(marked, 1);
        assert_eq!(hit(1150, 1, 30, 64, 0, 1).0, 1, "the same event again");
        assert_eq!(hit(1160, 2, 0, 64, 0, 1).0, 1, "a count of 0");
        assert_eq!(hit(1170, 3, 30, 255, 255, 1).0, 1, "from no direction");
        for n in 0..7 {
            hit(1200 + n, 4 + n as u32, 30, 0, 0, 1);
        }
        let (marked, ninth) = hit(1300, 11, 30, 0, 0, 1);
        assert_eq!(marked, 8);
        let starts = ninth.icons().map(|i| i.start);
        assert!(
            !starts.contains(&1000) && starts.contains(&1206),
            "from the snapshot before the hit's: {starts:?}"
        );
        for (max, kick) in [(90.0, 20.0), (10.0, 10.0)] {
            let mut d = ninth.clone();
            d.view_kick.max = max;
            let words = [("damageEvent", 12), ("damageCount", 100)];
            d.update(&[snap(1350, &words, 100, 1)], 1350, Vec3::ZERO);
            let k = d.kick();
            assert!((k.pitch.hypot(k.roll) - kick).abs() < 1e-3, "{max}: {k:?}");
        }
        let respawned = hit(1400, 12, 30, 0, 0, 2);
        assert_eq!(respawned.0, 0, "a respawn");
        assert_eq!(respawned.1.flash(1400)[3], 0.0, "a respawn");
        // The flash is the pitch's: 6 from behind, none from the side.
        let behind = hit(1410, 13, 30, 0, 0, 2).1;
        let red = |d: &Cod4Damage, t| (d.flash(t)[3] * 100.0).round();
        assert_eq!(
            [1410, 1660, 1910].map(|t| red(&behind, t)),
            [70.0, 42.0, 0.0]
        );
        assert!(red(&first, 1100) < 2.0);

        let icon = *first.icons().iter().find(|i| i.ms > 0).unwrap();
        let hit_yaw = 64.0 / 255.0 * 360.0;
        assert!((icon.yaw - hit_yaw).abs() <= 10.0, "{icon:?}");
        let sp = ScreenPlacement::scr_place(1280.0, 720.0, 1.0);
        // The icon's middle off the screen's, in grid units, and its alpha.
        let drawn = |age, turn: f32, hidden| {
            let q = first.icon_quads(&sp, 1000 + age, icon.yaw + turn, hidden, "hit");
            let [x, y] = crate::cod4_hud::tests::middle(q.first()?, &sp);
            Some([x.round(), y.round(), q[0].rgba[3]])
        };
        assert_eq!(drawn(500, 0.0, false), Some([0.0, 160.0, 1.0]), "below");
        assert_eq!(drawn(500, 90.0, false), Some([-160.0, 0.0, 1.0]), "left");
        assert_eq!(drawn(1500, 0.0, false), Some([0.0, 160.0, 0.5]), "fading");
        assert_eq!(drawn(2000, 0.0, false), None, "its time is over");
        assert_eq!(drawn(500, 0.0, true), None, "hidden");
        let at = |ms: i32| (i32::MAX - 100).wrapping_add(ms);
        let mut d = Cod4Damage::default();
        d.view_kick.max = 20.0;
        d.update(&[snap(at(0), &[], 100, 1)], at(0), Vec3::ZERO);
        let words = [("damageEvent", 1), ("damageCount", 100)];
        d.update(&[snap(at(50), &words, 100, 1)], at(50), Vec3::ZERO);
        assert!(d.flash(at(300))[3] > 0.0, "the flash across the wrap");
        let quads = d.icon_quads(&sp, at(500), 0.0, false, "hit");
        assert_eq!(quads.len(), 1, "the icon across the wrap");
    }
}
