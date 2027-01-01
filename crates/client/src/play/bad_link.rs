//! What each engine's bad-link test runs under and measures: the link, the player's keys, and how
//! far another player is drawn from where he was.

use glam::Vec3;
use vcod_common::net::netsim::{NetSim, NetSimConfig};

use super::input::Action;

/// A 150 ms round trip with 20 ms of jitter, a packet in twenty lost each way.
pub(crate) fn link() -> NetSim {
    let cfg = NetSimConfig {
        ping_ms: 150.0,
        jitter_ms: 20.0,
        loss_pct: 5.0,
    };
    NetSim::new(cfg, 0x6261_646c)
}

/// A link that only delays.
pub(crate) fn delay(ping_ms: f64) -> NetSim {
    let cfg = NetSimConfig {
        ping_ms,
        ..Default::default()
    };
    NetSim::new(cfg, 1)
}

/// A link nothing gets through.
pub(crate) fn dead() -> NetSim {
    let cfg = NetSimConfig {
        loss_pct: 100.0,
        ..Default::default()
    };
    NetSim::new(cfg, 1)
}

/// Connection Interrupted came `ms` after a fast link went dead. Retail's player gets it once the
/// server's last cmd is `kept - 1` frames of 11 ms old; it was up to 150 ms old as the link died.
pub(crate) fn check_interrupted(name: &str, kept: i32, ms: i32) {
    let old = (kept - 1) * 11;
    println!("{name}: interrupted {ms} ms after the link went dead, retail's rule {old} ms");
    assert!((old - 150..=old).contains(&ms), "{name}: {ms} ms");
}

/// How long the link settles before a run counts, and how long it counts, ms.
pub(crate) const SETTLE_MS: i32 = 3000;
pub(crate) const RUN_MS: i32 = 60_000;

/// Keys held for so many ms while the view turns by so many degrees a second.
type Leg = (i32, &'static [Action], f32);

/// Every move and stance, a leg to its next.
const LEGS: &[Leg] = &[
    (2000, &[Action::Forward], 45.0),
    (1000, &[Action::Right], 0.0),
    (1000, &[Action::Forward, Action::Left], -90.0),
    (700, &[Action::Forward, Action::Jump], 0.0),
    (1500, &[Action::Forward, Action::MoveDown], 0.0),
    (1500, &[Action::Back, Action::HoldProne], 0.0),
    (1500, &[Action::Back], 60.0),
    (500, &[], 0.0),
    (2000, &[Action::Forward, Action::Sprint], 120.0),
];

/// The keys down `ms` into the run, and the view's turn, degrees a second.
pub(crate) fn keys(ms: i32) -> (&'static [Action], f32) {
    let mut at = ms % LEGS.iter().map(|l| l.0).sum::<i32>();
    for &(len, keys, turn) in LEGS {
        if at < len {
            return (keys, turn);
        }
        at -= len;
    }
    unreachable!("a leg covers every ms")
}

/// What a run came to: our prediction, and another player's way, where the server had him and where
/// he was drawn, by server time.
#[derive(Default)]
pub(crate) struct Run {
    pings: Vec<i32>,
    /// The snapshots that corrected the prediction past 0.1 units, but for those beside the other
    /// player, who stands elsewhere on the server by the time a cmd gets there.
    corrected: u64,
    corrected_seen: u64,
    truth: std::collections::BTreeMap<i32, Vec3>,
    drawn: Vec<(i32, Vec3)>,
}

impl Run {
    /// A frame's `cl.snap.ping`, corrections so far, and our place.
    pub(crate) fn frame(&mut self, ping: i32, corrected: u64, us: Vec3) {
        let new = corrected - std::mem::replace(&mut self.corrected_seen, corrected);
        let beside = (self.truth.values().next_back()).is_some_and(|p| p.distance(us) < 150.0);
        if !self.pings.is_empty() && !beside {
            self.corrected += new;
        }
        self.pings.push(ping);
    }

    pub(crate) fn was(&mut self, t: i32, at: Vec3) {
        self.truth.insert(t, at);
    }

    pub(crate) fn drawn(&mut self, t: i32, at: Vec3) {
        self.drawn.push((t, at));
    }

    /// The link was as bad as [`link`]'s, the prediction held and 95 of 100 frames drew the other
    /// player within `off` units of his way.
    pub(crate) fn check(mut self, off: f32) {
        let mut by: Vec<f32> = (self.drawn.iter())
            .filter_map(|&(t, at)| {
                let (&t0, &a) = self.truth.range(..=t).next_back()?;
                let (&t1, &b) = self.truth.range(t..).next()?;
                let frac = (t - t0) as f32 / (t1 - t0).max(1) as f32;
                Some(at.distance(a.lerp(b, frac)))
            })
            .collect();
        by.sort_by(f32::total_cmp);
        self.pings.sort_unstable();
        let (ping, frames) = (self.pings[self.pings.len() / 2], by.len());
        assert!(frames > 1000, "drawn in {frames} frames");
        let [half, most, all] = [50, 95, 100].map(|n| by[(frames * n / 100).min(frames - 1)]);
        println!(
            "ping {ping}, {} corrections, off in {frames} frames: half {half} 95% {most} all {all}",
            self.corrected
        );
        assert!((150..250).contains(&ping), "ping {ping}");
        // Two packets lost in a row take cmds with them; `cl_packetdup` 1 covers one.
        assert!(self.corrected <= 6, "{} corrections", self.corrected);
        assert!(most < off && all < 40.0, "95% off by {most}, all by {all}");
    }
}
