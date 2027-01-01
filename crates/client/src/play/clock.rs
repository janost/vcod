//! The client's server time, retail's `cl.serverTime`: what every entity, the HUD and the usercmds
//! are stamped and drawn at (docs/protocol-1.1.md, "The client's clock").

use vcod_common::net::protocol::Cod1Wire;

/// `CL_AdjustTimeDelta`'s thresholds (CoDMP.exe 0x404bf0): past this the
/// delta is reset to the snapshot's.
const RESET_TIME: i32 = 500;
/// Past this the delta moves halfway to the snapshot's.
const FAST_ADJUST: i32 = 100;
/// `cl_timeNudge`'s clamp in `CL_SetCGameTime` (CoDMP.exe 0x404d60).
const MAX_NUDGE: i32 = 30;
/// `CL_FinishMove` (CoDMP.exe 0x40b690) stamps no cmd past this beyond the
/// snapshot.
const MAX_CMD_AHEAD: i32 = 5000;
/// `timedemo`'s step a frame (`* 0x32`, CoDMP.exe 0x404d60).
pub const TIMEDEMO_MS: i32 = 50;

/// How the delta has moved, for the F3 overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClockStats {
    pub resets: u32,
    pub fast: u32,
    /// Slow drifts forward (+1) and back (-2).
    pub ahead: u32,
    pub back: u32,
    /// Frames whose time reached the newest snapshot's minus 5.
    pub extrapolated: u32,
}

/// Off `cl_freezeDemo` and `timedemo` (`CL_SetCGameTime`, CoDMP.exe 0x404d60).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DemoClock {
    /// `cl_freezeDemo`: the time holds where it was.
    pub freeze: bool,
    /// `clc.timeDemoFrames` (0x15ef014), this frame counted: the time is the first snapshot's plus
    /// 50 ms a frame, frozen or not.
    pub timedemo_frames: Option<i32>,
}

/// Whose `CL_AdjustTimeDelta` runs.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Rules {
    /// 1.1's.
    #[default]
    Cod1,
    /// 1.5's and UO's: 1.1's, but for snapshots that come far apart
    /// (docs/research/cod15-protocol-diff.md 16).
    Cod15,
    /// The delta aims one snapshot behind the newest and slews either way
    /// (docs/research/cod2-protocol.md 18.1).
    Cod2,
    /// CoD2's, except that a reset puts the delta at the newest snapshot's time less 5 ms
    /// (iw3mp.exe 0x45c0e0, docs/research/cod4-client-view.md 1).
    Cod4,
}

/// The newest snapshot of a frame.
#[derive(Clone, Copy)]
pub struct SnapTimes {
    /// Its serverTime.
    pub newest: i32,
    /// The time `cl.snap` held before it (`cl` +0x2700, stored by `CL_ParseSnapshot`, Mac
    /// 0x1d5cb2; 1.5 0x148dcb0, UO 0x495c6e8); 1.1's rules read none.
    pub prev: Option<i32>,
    /// Its message number, which tells a new one: a 1.5 match timeout sends snapshots whose time
    /// stands still (docs/research/cod15-protocol-diff.md, "Match timeout").
    pub num: u32,
}

#[derive(Default)]
pub struct ServerClock {
    rules: Rules,
    /// The snapshot message number seen last frame, to tell a new one.
    last_snap: Option<u32>,
    /// `cl.serverTimeDelta`; `None` until the first snapshot.
    delta: Option<i32>,
    /// `cl.oldServerTime`: the time never runs back below it.
    old_server_time: i32,
    /// `cl.oldFrameServerTime`: the snapshot time last frame.
    old_frame_snap: i32,
    /// `cl.extrapolatedSnapshot`.
    extrapolated: bool,
    /// `clc.timeDemoBaseTime` (0x15ef01c): the first snapshot's time.
    demo_base: i32,
    /// A map restart's `CL_FirstSnapshot`, run at the end of the next frame.
    restart: bool,
    /// The last [`Self::update_demo`]'s [`DemoClock::held`].
    held: bool,
    server_time: i32,
    pub stats: ClockStats,
}

impl DemoClock {
    /// `cl.serverTime` stands, at 0 before a frame ran, so `cg.frametime` is 0 on every frame.
    pub fn held(self) -> bool {
        self.freeze && self.timedemo_frames.is_none()
    }
}

impl Rules {
    pub fn cod1(p: &Cod1Wire) -> Rules {
        if p.is_v1() { Rules::Cod1 } else { Rules::Cod15 }
    }
}

impl ServerClock {
    pub fn new(rules: Rules) -> Self {
        ServerClock {
            rules,
            ..Default::default()
        }
    }

    /// `CL_SetCGameTime` for one frame: `realtime` is local ms, `nudge` `cl_timeNudge`, which CoD2
    /// and CoD4 do not register.
    pub fn update(&mut self, realtime: i32, snaps: SnapTimes, nudge: i32) -> i32 {
        // `CL_FirstSnapshot` (CoDMP.exe 0x404d00) consumes the new snapshot flag of the first, but
        // keeps it when the snapshot clock runs backwards.
        let seen = self.last_snap.replace(snaps.num) == Some(snaps.num) || self.delta.is_none();
        self.frame(realtime, snaps.newest, nudge);
        if !seen {
            self.adjust_delta(realtime, snaps);
        }
        self.end_frame(realtime, snaps.newest);
        self.server_time
    }

    fn frame(&mut self, realtime: i32, snap: i32, nudge: i32) {
        if self.delta.is_none() || snap < self.old_frame_snap {
            self.first_snapshot(realtime, snap);
        }
        let delta = self.delta.expect("seeded above");
        self.old_frame_snap = snap;
        let nudge = nudge.clamp(-MAX_NUDGE, MAX_NUDGE);
        // Snapshot times are the server's ints, and wrap as retail's do.
        let at = realtime.wrapping_add(delta);
        self.server_time = at.wrapping_sub(nudge).max(self.old_server_time);
        self.old_server_time = self.server_time;
        if at >= snap.wrapping_sub(5) {
            self.extrapolated = true;
            self.stats.extrapolated += 1;
        }
    }

    /// `CG_MapRestart` runs `CL_FirstSnapshot` (CoDMP.exe 0x4041b6) after the frame's time is set,
    /// so the delta re-pegs at the end of the next frame (events doc 9.8).
    pub fn map_restart(&mut self) {
        self.restart = true;
    }

    fn end_frame(&mut self, realtime: i32, snap: i32) {
        if std::mem::take(&mut self.restart) {
            self.first_snapshot(realtime, snap);
        }
    }

    /// A demo's delta never adjusts (`CL_AdjustTimeDelta` returns first, CoDMP.exe 0x404bf0). A
    /// frozen demo only seeds the delta, and `CG_ProcessSnapshots` lifts its time to the first
    /// snapshot's (cgame 0x3003043d); `timedemo` then overwrites the time.
    pub fn update_demo(&mut self, realtime: i32, snap: i32, nudge: i32, how: DemoClock) -> i32 {
        self.held = how.held();
        if how.freeze {
            if self.delta.is_none() || snap < self.old_frame_snap {
                self.first_snapshot(realtime, snap);
                self.server_time = snap;
            }
            self.old_frame_snap = snap;
        } else {
            self.frame(realtime, snap, nudge);
        }
        self.end_frame(realtime, snap);
        if let Some(n) = how.timedemo_frames {
            self.server_time = self.demo_base.wrapping_add(n.wrapping_mul(TIMEDEMO_MS));
        }
        self.server_time
    }

    /// Whether the last frame's time was a held demo's.
    pub fn held(&self) -> bool {
        self.held
    }

    /// `cls.state` 6, `CA_ACTIVE`.
    pub fn started(&self) -> bool {
        self.delta.is_some()
    }

    /// The time [`Self::update_demo`] will draw at `realtime`: what a demo is read up to. `None`,
    /// which reads nothing, before the first snapshot and while frozen.
    pub fn time_at(&self, realtime: i32, nudge: i32, how: DemoClock) -> Option<i32> {
        let delta = self.delta?;
        if let Some(n) = how.timedemo_frames {
            return Some(self.demo_base.wrapping_add(n.wrapping_mul(TIMEDEMO_MS)));
        }
        if how.freeze {
            return None;
        }
        let nudge = nudge.clamp(-MAX_NUDGE, MAX_NUDGE);
        Some(
            realtime
                .wrapping_add(delta)
                .wrapping_sub(nudge)
                .max(self.old_server_time),
        )
    }

    /// `CL_FirstSnapshot` (CoDMP.exe 0x404d00).
    fn first_snapshot(&mut self, realtime: i32, snap: i32) {
        self.delta = Some(snap.wrapping_sub(realtime));
        self.old_server_time = snap;
        self.demo_base = snap;
        self.extrapolated = false;
    }

    /// `CL_AdjustTimeDelta` (CoDMP.exe 1.1 0x404bf0, 1.5 0x404d00, UO 0x405560).
    fn adjust_delta(&mut self, realtime: i32, snaps: SnapTimes) {
        if matches!(self.rules, Rules::Cod2 | Rules::Cod4) {
            return self.adjust_delta_cod2(realtime, snaps);
        }
        let snap = snaps.newest;
        let Some(mut delta) = self.delta else { return };
        let new_delta = snap.wrapping_sub(realtime);
        let ahead = new_delta.wrapping_sub(delta);
        let mut off = ahead.wrapping_abs();
        if self.rules == Rules::Cod15
            && ahead > 0
            && let Some(prev) = snaps.prev
        {
            let interval = snap.wrapping_sub(prev);
            if (0..=RESET_TIME).contains(&interval) {
                off = (off - interval).max(0);
            }
            if interval == 0 {
                delta = new_delta;
                self.server_time = snap;
                self.old_server_time = snap;
            }
        }
        let delta = if off > RESET_TIME {
            self.stats.resets += 1;
            self.server_time = snap;
            self.old_server_time = snap;
            new_delta
        } else if off > FAST_ADJUST {
            self.stats.fast += 1;
            delta.wrapping_add(new_delta) >> 1
        } else if self.extrapolated {
            self.extrapolated = false;
            self.stats.back += 1;
            delta.wrapping_sub(2)
        } else {
            self.stats.ahead += 1;
            delta.wrapping_add(1)
        };
        self.delta = Some(delta);
    }

    /// CoD2's `CL_AdjustTimeDelta` (Mac 0x17b544, cod2-protocol.md 18.1): aims at the previous
    /// snapshot less 5 ms. A reset or a fast adjust measures the shortfall past one snapshot
    /// interval, all of it once the interval passes 500 ms.
    fn adjust_delta_cod2(&mut self, realtime: i32, snaps: SnapTimes) {
        let Some(delta) = self.delta else { return };
        let snap = snaps.newest;
        let prev = snaps.prev.unwrap_or(snap);
        let interval = snap.wrapping_sub(prev);
        let new_delta = prev.wrapping_sub(realtime).wrapping_sub(5);
        let short = new_delta.wrapping_sub(delta);
        let off = if short < 1 {
            Some(short.wrapping_neg())
        } else if interval > 500 {
            Some(short)
        } else if short.wrapping_sub(interval) >= 0 {
            Some(short.wrapping_sub(interval))
        } else {
            None
        };
        let delta = match off {
            Some(off) if off > RESET_TIME => {
                self.stats.resets += 1;
                self.server_time = snap;
                self.old_server_time = snap;
                match self.rules {
                    Rules::Cod4 => snap.wrapping_sub(realtime).wrapping_sub(5),
                    _ => new_delta,
                }
            }
            Some(off) if off > FAST_ADJUST => {
                self.stats.fast += 1;
                delta.wrapping_add(new_delta) >> 1
            }
            _ if self.extrapolated => {
                self.extrapolated = false;
                self.stats.back += 1;
                delta.wrapping_sub(2)
            }
            _ => {
                self.stats.ahead += u32::from(delta < new_delta);
                self.stats.back += u32::from(delta > new_delta);
                delta.wrapping_add(new_delta.wrapping_sub(delta).signum())
            }
        };
        self.delta = Some(delta);
    }

    /// The last frame's time.
    pub fn server_time(&self) -> i32 {
        self.server_time
    }

    /// F3's `clock:` line, `snap` the newest snapshot's time.
    pub fn line(&self, snap: vcod_common::net::Msec) -> String {
        let st = self.stats;
        format!(
            "clock: behind {:3}  reset {} fast {} +{} -{}  extrap {}",
            snap - self.server_time,
            st.resets,
            st.fast,
            st.ahead,
            st.back,
            st.extrapolated
        )
    }
    /// Held within 5 s of the snapshot.
    pub fn cmd_time(&self, snap: i32) -> i32 {
        self.server_time.min(snap.wrapping_add(MAX_CMD_AHEAD))
    }

    /// `cl.serverTimeDelta`, for the overlay.
    pub fn delta(&self) -> Option<i32> {
        self.delta
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snaps(newest: i32, prev: Option<i32>, num: u32) -> SnapTimes {
        SnapTimes { newest, prev, num }
    }

    /// A CoD1 frame, `new` when a snapshot came since the last.
    fn frame(c: &mut ServerClock, realtime: i32, snap: i32, new: bool, nudge: i32) -> i32 {
        let num = c.last_snap.unwrap_or(0) + u32::from(new);
        c.update(realtime, snaps(snap, None, num), nudge)
    }

    /// Snapshot times wrap as retail's ints do.
    #[test]
    fn a_snapshot_time_at_the_i32_edges_does_not_overflow() {
        for mut c in [Rules::Cod1, Rules::Cod15, Rules::Cod2, Rules::Cod4].map(ServerClock::new) {
            let (mut n, mut prev) = (0, None);
            for (rt, snap) in [
                (0, i32::MIN),
                (10, i32::MAX),
                (20, i32::MIN),
                (30, i32::MAX - 2),
            ] {
                n += 1;
                c.update(rt, snaps(snap, prev, n), 0);
                prev = Some(snap);
                let _ = c.cmd_time(snap);
            }
            let _ = c.time_at(40, 0, DemoClock::default());
        }
    }

    #[test]
    fn first_snapshot_pegs_the_delta() {
        let mut c = ServerClock::default();
        assert_eq!(frame(&mut c, 1000, 50_000, true, 0), 50_000);
        assert_eq!(c.delta(), Some(49_000));
        assert_eq!(frame(&mut c, 1016, 50_000, false, 0), 50_016);
    }

    #[test]
    fn a_map_restart_repegs_the_delta_after_the_frame() {
        let mut c = ServerClock::default();
        frame(&mut c, 1000, 50_000, true, 0);
        // settled 30 ms behind the newest snapshot
        c.delta = Some(48_970);
        c.map_restart();
        // this frame's time and adjust stand; the delta re-pegs after them
        assert_eq!(frame(&mut c, 1100, 50_100, true, 0), 50_070);
        assert_eq!(c.delta(), Some(49_000));
        assert_eq!(frame(&mut c, 1116, 50_100, false, 0), 50_116);
        // once only
        assert_eq!(frame(&mut c, 1132, 50_150, true, 0), 50_132);
        assert_eq!(
            c.delta(),
            Some(48_998),
            "an extrapolated frame steps back 2"
        );
    }

    #[test]
    fn slow_drift_is_plus_one_or_minus_two() {
        let mut c = ServerClock::default();
        frame(&mut c, 0, 10_000, true, 0);
        c.extrapolated = false;
        // Snapshot 50 ms later arriving on time, drawn time well behind it:
        // the delta creeps forward.
        c.delta = Some(10_000 - 60);
        frame(&mut c, 50, 10_050, true, 0);
        assert_eq!(c.delta(), Some(10_000 - 59));
        assert_eq!(c.stats.ahead, 1);
        // A frame at or past snap - 5 marks the interval extrapolated; the
        // next snapshot pulls the delta back two.
        frame(&mut c, 105, 10_050, false, 0);
        assert!(c.extrapolated);
        frame(&mut c, 110, 10_100, true, 0);
        assert_eq!(c.delta(), Some(10_000 - 61));
        assert_eq!(c.stats.back, 1);
    }

    #[test]
    fn fast_adjust_halves_and_reset_snaps() {
        let mut c = ServerClock::default();
        frame(&mut c, 0, 10_000, true, 0);
        // 200 ms off: half the way.
        frame(&mut c, 50, 10_250, true, 0);
        assert_eq!(c.delta(), Some((10_000 + 10_200) >> 1));
        assert_eq!(c.stats.fast, 1);
        // 2 s off: reset, and the frame draws the snapshot's time.
        assert_eq!(frame(&mut c, 100, 12_300, true, 0), 12_300);
        assert_eq!(c.delta(), Some(12_200));
        assert_eq!(c.stats.resets, 1);
    }

    #[test]
    fn never_runs_backwards() {
        let mut c = ServerClock::default();
        frame(&mut c, 0, 10_000, true, 0);
        let a = frame(&mut c, 40, 10_000, false, 0);
        // A slow-down adjust and a nudge both want an earlier time; held.
        c.delta = Some(c.delta().unwrap() - 20);
        let b = frame(&mut c, 41, 10_000, false, 30);
        assert_eq!(a, b);
    }

    #[test]
    fn nudge_is_clamped_to_30() {
        let mut c = ServerClock::default();
        frame(&mut c, 0, 10_000, true, 0);
        c.old_server_time = 0;
        assert_eq!(frame(&mut c, 100, 10_000, false, 500), 10_100 - 30);
    }

    #[test]
    fn a_snapshot_clock_that_goes_back_repegs() {
        let mut c = ServerClock::default();
        frame(&mut c, 0, 50_000, true, 0);
        frame(&mut c, 16, 50_000, false, 0);
        assert_eq!(frame(&mut c, 32, 100, true, 0), 100);
        // The kept flag runs a slow adjust: the interval read extrapolated.
        assert_eq!(frame(&mut c, 48, 100, false, 0), 114);
    }

    #[test]
    fn cmd_time_holds_within_five_seconds() {
        let mut c = ServerClock::default();
        frame(&mut c, 0, 10_000, true, 0);
        frame(&mut c, 9000, 10_000, false, 0);
        assert_eq!(c.cmd_time(10_000), 15_000);
    }

    /// A jittery, lossy link at 125 fps, a snapshot every 50 ms or less often.
    #[test]
    fn settles_behind_the_newest_snapshot_under_jitter() {
        for (rules, gap) in [
            (Rules::Cod1, 50),
            (Rules::Cod15, 50),
            (Rules::Cod15, 100),
            (Rules::Cod15, 150),
        ] {
            let c = jittery_link(rules, gap);
            assert_eq!(c.resets, 0, "{gap} ms apart");
            assert!(c.jump <= 8 + 2, "jumped {}, {gap} ms apart", c.jump);
            assert!(c.past < 0.05, "{} past, {gap} ms apart", c.past);
            assert!((0.1..1.2).contains(&c.behind), "{} behind", c.behind);
        }
        // 1.1 takes the interval for an error.
        let c = jittery_link(Rules::Cod1, 100);
        assert!(c.jump > 25 && c.past > 0.1, "{} {}", c.jump, c.past);
    }

    /// The drawn time over a minute, the first ten seconds left out.
    struct Link {
        resets: u32,
        /// The longest step between two frames, ms.
        jump: i32,
        /// The share of frames at or past the newest snapshot.
        past: f64,
        /// The mean time behind the newest, in snapshot intervals.
        behind: f64,
    }

    fn jittery_link(rules: Rules, gap: i32) -> Link {
        let mut c = ServerClock::new(rules);
        let mut rng = 12345u64;
        let mut rand = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % 1000) as f64 / 1000.0
        };
        // (arrival local ms, snapshot time)
        let mut arrivals = Vec::new();
        for i in 0..60_000 / gap {
            if rand() < 0.02 {
                continue;
            }
            let sent = 1000 + i * gap;
            let at = f64::from(sent) + 50.0 + (rand() - 0.5) * 20.0;
            arrivals.push((at as i32, 10_000 + i * gap));
        }
        let mut next = 0;
        let (mut snap, mut prev) = (None, None);
        let (mut last, mut jump) = (None, 0);
        let mut behind = Vec::new();
        for realtime in (1000..61_000).step_by(8) {
            while next < arrivals.len() && arrivals[next].0 <= realtime {
                prev = snap.replace(arrivals[next].1);
                next += 1;
            }
            let Some(s) = snap else { continue };
            let t = c.update(realtime, snaps(s, prev, next as u32), 0);
            let step = t - last.replace(t).unwrap_or(t);
            assert!(step >= 0, "ran back");
            if realtime > 11_000 {
                jump = jump.max(step);
                behind.push(s - t);
            }
        }
        let frames = behind.len() as f64;
        Link {
            resets: c.stats.resets,
            jump,
            past: behind.iter().filter(|&&b| b <= 0).count() as f64 / frames,
            behind: f64::from(behind.iter().sum::<i32>()) / frames / f64::from(gap),
        }
    }

    #[test]
    fn a_frozen_snapshot_clock_holds_the_drawn_time() {
        // The 1.5b server during a match timeout: 20 snapshots a second, all at 43600.
        let mut c = ServerClock::new(Rules::Cod15);
        let mut num = 100;
        let mut drawn = 0;
        for frame in 0..15_000 / 8 {
            let realtime = frame * 8;
            if realtime % 50 < 8 {
                num += 1;
            }
            drawn = c.update(realtime, snaps(43_600, Some(43_600), num), 0);
        }
        assert!((43_600..43_800).contains(&drawn), "{drawn}");
    }

    #[test]
    fn a_frozen_demo_holds_and_resumes_from_the_held_time() {
        let run = DemoClock::default();
        let freeze = DemoClock {
            freeze: true,
            ..run
        };
        let mut c = ServerClock::default();
        assert_eq!(c.update_demo(1000, 50_000, 0, run), 50_000);
        assert_eq!(c.update_demo(1100, 50_000, 0, run), 50_100);
        assert_eq!(c.time_at(1500, 0, freeze), None);
        assert_eq!(c.update_demo(1500, 50_200, 0, freeze), 50_100);
        // The delta never moved, so thawed the time jumps to the wall's.
        assert_eq!(c.update_demo(1600, 50_200, 0, run), 50_600);
        assert!(!c.held());
        // frozen before its first frame, it draws the first snapshot
        let mut c = ServerClock::default();
        assert_eq!(c.update_demo(1000, 50_000, 0, freeze), 50_000);
        assert_eq!(c.update_demo(9000, 50_000, 0, freeze), 50_000);
        assert!(c.held());
    }

    #[test]
    fn timedemo_steps_50_ms_a_frame_off_the_first_snapshot() {
        let mut c = ServerClock::default();
        let td = |n| DemoClock {
            timedemo_frames: Some(n),
            ..DemoClock::default()
        };
        assert_eq!(c.time_at(1000, 0, td(1)), None);
        c.update_demo(1000, 50_000, 0, DemoClock::default());
        assert_eq!(c.time_at(1001, 0, td(1)), Some(50_050));
        assert_eq!(c.update_demo(1001, 50_050, 0, td(1)), 50_050);
        // Frozen too: timedemo wins.
        let frozen = DemoClock {
            freeze: true,
            timedemo_frames: Some(2),
        };
        assert_eq!(c.update_demo(1002, 50_100, 0, frozen), 50_100);
        assert!(!c.held());
    }

    /// Mac 0x17b544.
    #[test]
    fn cod2_aims_one_snapshot_behind() {
        let mut c = ServerClock::new(Rules::Cod2);
        c.update(0, snaps(10_000, None, 1), 0);
        assert_eq!(c.delta(), Some(10_000));
        c.extrapolated = false;
        // Next at 10_050 arrives at 50: target 10_000 - 50 - 5 = 9_945,
        // the delta 55 ahead of it: slewed back one.
        c.update(50, snaps(10_050, Some(10_000), 2), 0);
        assert_eq!(c.delta(), Some(10_000 - 2), "extrapolated frame: -2");
        // Drawn at 10_098, inside 5 of the newest: extrapolated, -2 again.
        c.update(100, snaps(10_100, Some(10_050), 3), 0);
        assert_eq!(c.delta(), Some(10_000 - 4));
        // Drawn well short of it: one toward the target.
        c.update(120, snaps(10_150, Some(10_100), 4), 0);
        assert_eq!(c.delta(), Some(10_000 - 5));
        // Next at 10_200 (prev 10_150) at 300: target 9_845. 40 short of
        // it, inside the 50 ms interval: +1.
        c.delta = Some(9_845 - 40);
        c.extrapolated = false;
        c.update(300, snaps(10_200, Some(10_150), 5), 0);
        assert_eq!(c.delta(), Some(9_845 - 39));
        // 200 short: 150 past the interval, fast.
        c.delta = Some(9_845 - 200);
        c.update(300, snaps(10_200, Some(10_150), 6), 0);
        assert_eq!(c.delta(), Some((9_845 - 200 + 9_845) >> 1));
        assert_eq!(c.stats.fast, 1);
        // 600 ahead: reset to the target, the time held at the snapshot.
        c.delta = Some(9_845 + 600);
        assert_eq!(c.update(300, snaps(10_200, Some(10_150), 7), 0), 10_200);
        assert_eq!(c.delta(), Some(9_845));
        assert_eq!(c.stats.resets, 1);
    }

    /// 20 Hz snapshots over a 30 ms jitter and 5 % loss at 125 fps.
    #[test]
    fn cod2_settles_a_snapshot_behind_under_jitter() {
        let mut c = ServerClock::new(Rules::Cod2);
        let mut rng = 999u64;
        let mut rand = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % 1000) as f64 / 1000.0
        };
        let mut arrivals = Vec::new();
        for i in 0..1200 {
            if rand() < 0.05 {
                continue;
            }
            let at = (1000 + i * 50) as f64 + 50.0 + (rand() - 0.5) * 30.0;
            arrivals.push((at as i32, 10_000 + i * 50));
        }
        let (mut next, mut snap, mut prev, mut num) = (0, None, None, 0);
        let mut last = None;
        let mut behind = Vec::new();
        for realtime in (1000..61_000).step_by(8) {
            while next < arrivals.len() && arrivals[next].0 <= realtime {
                // In order (the netchan drops a stale one).
                if snap.is_none_or(|s| arrivals[next].1 > s) {
                    prev = snap;
                    snap = Some(arrivals[next].1);
                    num += 1;
                }
                next += 1;
            }
            let Some(s) = snap else { continue };
            let t = c.update(realtime, snaps(s, prev, num), 0);
            if let Some(l) = last {
                assert!(t >= l, "ran back");
            }
            last = Some(t);
            if realtime > 11_000 {
                behind.push(s - t);
            }
        }
        assert_eq!(c.stats.resets, 0);
        let past = behind.iter().filter(|&&b| b <= 0).count();
        let mean = behind.iter().sum::<i32>() as f64 / behind.len() as f64;
        eprintln!(
            "past {past} of {}, mean lag {mean:.1}, {:?}",
            behind.len(),
            c.stats
        );
        assert!(past * 20 < behind.len(), "past the newest on {past} frames");
        assert!((20.0..80.0).contains(&mean), "mean lag {mean}");
    }
}
