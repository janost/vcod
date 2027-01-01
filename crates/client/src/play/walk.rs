//! `CG_ProcessSnapshots` (1.1 cgame 0x300302c0): a frame goes through every snapshot since the
//! last one in order, however long it took (docs/research/cod11-events-and-fx.md 1).

use vcod_common::net::snapshot::{Snapshot, SnapshotRing};

/// How far one pass has come. It never goes back.
#[derive(Default)]
struct Pass(Option<u32>);

impl Pass {
    /// The snapshots on the way to `to`, oldest first; the first time `to` alone.
    fn on<'a>(&mut self, ring: &'a SnapshotRing, to: &'a Snapshot) -> Vec<&'a Snapshot> {
        let num = to.message_num;
        match self.0 {
            Some(at) if num <= at => Vec::new(),
            Some(at) => {
                self.0 = Some(num);
                let mut passed = ring.newer_than(at);
                passed.retain(|s| s.message_num <= num);
                passed
            }
            None => {
                self.0 = Some(num);
                vec![to]
            }
        }
    }
}

/// The snapshots a frame goes through, each once and oldest first.
#[derive(Default)]
pub struct Walked<'a> {
    /// Up to the newest.
    pub arrived: Vec<&'a Snapshot>,
    /// Up to `cg.nextSnap`, the newer one of the drawn pair (`CG_SetNextSnap`, 0x3002fc80).
    pub next: Vec<&'a Snapshot>,
    /// Up to `cg.snap`, the older one (`CG_TransitionSnapshot`, 0x3002faa0).
    pub current: Vec<&'a Snapshot>,
}

#[derive(Default)]
pub struct SnapshotWalk {
    arrived: Pass,
    next: Pass,
    current: Pass,
}

impl SnapshotWalk {
    /// One frame on `drawn`'s pair, `None` while nothing is drawn.
    pub fn frame<'a>(
        &mut self,
        ring: &'a SnapshotRing,
        drawn: Option<(&'a Snapshot, &'a Snapshot)>,
    ) -> Walked<'a> {
        let (current, next) = drawn.unzip();
        let pass = |pass: &mut Pass, to: Option<&'a Snapshot>| {
            to.map_or_else(Vec::new, |to| pass.on(ring, to))
        };
        Walked {
            arrived: pass(&mut self.arrived, ring.newest()),
            next: pass(&mut self.next, next),
            current: pass(&mut self.current, current),
        }
    }
}
