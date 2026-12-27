//! A CoD2 session's lagometer, its two rings (docs/research/cod2-protocol.md 18.5, 18.6), and how
//! its frames lerped.

use std::collections::VecDeque;
use vcod_common::net::meter::PACKET_BACKUP;

/// The lagometer's rings' depth, `& 0x7f`.
const LAG_RING: usize = 128;

/// `CG_AddLagometerFrameInfo` and `CG_AddLagometerSnapshotInfo` (Mac 0x1cd7c0, 0x1cd7f2): each
/// frame's `cg.time` less the newest snapshot's time, and each asked-for snapshot's ping and
/// `snapFlags`, -1 for one refused.
#[derive(Clone)]
pub struct Lagometer {
    frames: [i32; LAG_RING],
    frame_count: usize,
    snaps: [(i32, u8); LAG_RING],
    snap_count: usize,
    /// `cg.latestSnapshotTime`.
    pub latest: i32,
    /// Each parsed snapshot's message number, `cl.snap.ping` and `snapFlags`, newest last.
    parsed: VecDeque<(i32, i32, u8)>,
}

impl Default for Lagometer {
    fn default() -> Self {
        Lagometer {
            frames: [0; LAG_RING],
            frame_count: 0,
            snaps: [(0, 0); LAG_RING],
            snap_count: 0,
            latest: 0,
            parsed: VecDeque::new(),
        }
    }
}

impl Lagometer {
    /// A snapshot came in with this ping (`CL_ParseSnapshot`).
    pub fn parsed(&mut self, message_num: i32, ping: i32, flags: u8) {
        self.parsed.push_back((message_num, ping, flags));
        while self.parsed.len() > PACKET_BACKUP {
            self.parsed.pop_front();
        }
    }

    /// `t` is the cg time before the frame's `CG_ProcessSnapshots`.
    pub fn frame(&mut self, t: i32) {
        self.frames[self.frame_count % LAG_RING] = t - self.latest;
        self.frame_count += 1;
    }

    /// The message numbers `CG_ProcessSnapshots` asked for, each with
    /// whether a snapshot came back.
    pub fn read(&mut self, read: &[(i32, bool)]) {
        for &(n, ok) in read {
            let got = ok
                .then(|| self.parsed.iter().find(|p| p.0 == n))
                .flatten()
                .map_or((-1, 0), |&(_, ping, flags)| (ping, flags));
            self.snaps[self.snap_count % LAG_RING] = got;
            self.snap_count += 1;
        }
    }

    /// The newest `n` frame offsets, newest first.
    pub fn frames(&self, n: usize) -> impl Iterator<Item = i32> + '_ {
        (1..=n.min(LAG_RING)).map(|i| self.frames[self.frame_count.wrapping_sub(i) % LAG_RING])
    }

    /// The newest `n` snapshot entries (ping or -1, `snapFlags`), newest
    /// first. Unwritten slots read 0, as the cgame's zeroed arrays do.
    pub fn snaps(&self, n: usize) -> impl Iterator<Item = (i32, u8)> + '_ {
        (1..=n.min(LAG_RING)).map(|i| self.snaps[self.snap_count.wrapping_sub(i) % LAG_RING])
    }
}

/// How the frames drew `CG_ProcessSnapshots`' pair, counted since the session started, and for
/// comparison the newest two snapshots alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LerpStats {
    pub frames: u64,
    /// The time sat before the pair's older snapshot: drawn held there.
    pub held: u64,
    /// The time ran past the newest snapshot: nothing to lerp to.
    pub extrapolated: u64,
    /// The same two counts had only the newest two snapshots been kept.
    pub two_held: u64,
    pub two_extrapolated: u64,
}

impl LerpStats {
    /// `t` is the clock, `drawn` the time drawn between `cur` and `next` (the same when there is
    /// nothing to lerp to); `prev` and `newest` are the newest two snapshots.
    pub fn frame(
        &mut self,
        t: i32,
        drawn: i32,
        (cur, next): (i32, i32),
        (prev, newest): (i32, i32),
    ) {
        self.frames += 1;
        if t < cur {
            self.held += 1;
        } else if cur == next && drawn > cur {
            self.extrapolated += 1;
        }
        if t < prev {
            self.two_held += 1;
        } else if t > newest {
            self.two_extrapolated += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lagometer_rings() {
        let mut l = Lagometer {
            latest: 1000,
            ..Default::default()
        };
        l.frame(970);
        l.frame(1012);
        assert_eq!(l.frames(3).collect::<Vec<_>>(), [12, -30, 0]);
        l.parsed(7, 80, 0);
        l.parsed(9, 95, 1);
        l.read(&[(7, true), (8, false), (9, true)]);
        assert_eq!(
            l.snaps(4).collect::<Vec<_>>(),
            [(95, 1), (-1, 0), (80, 0), (0, 0)]
        );
    }
}
