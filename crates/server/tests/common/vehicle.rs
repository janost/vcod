//! The net probe's seat script (the client's `vehicle_probe.rs`) in process.

use std::ops::Range;
use std::time::{Duration, Instant};
use vcod_common::net::NetState;
use vcod_common::net::msg::BUTTON_USE;
use vcod_common::net::snapshot::Snapshot;
use vcod_server::Server;

use super::*;

const TAP_MS: i64 = 150;

/// A [`ride`]'s times in ms, the use tap `settle_ms` past the placement and every other one
/// counted from the tap's end.
pub struct Ride {
    pub settle_ms: i64,
    /// Where the run ends.
    pub end_ms: i64,
    /// `nextvehslot`.
    pub switch_ms: Option<i64>,
    /// Where forward is held.
    pub drive_ms: Range<i64>,
}

/// One rider through `ride` once the script has logged `PROBE place`, at most `frames`:
/// `each` sees every new snapshot and the script log comes back.
pub fn ride(
    mut sv: Server,
    mut now: Instant,
    ride: &Ride,
    frames: i64,
    mut each: impl FnMut(&Snapshot),
) -> Vec<String> {
    run_alone(&mut sv, &mut now, PROBE_JOIN_MS);
    let mut l = Lobby::new(sv, now);
    let c = l.add("axis", "kar98k_mp");
    l.peers[c].hold.follow = true;
    let mut placed_at: Option<i64> = None;
    let mut seen_time = 0;
    let mut said = false;
    for i in 0..frames {
        l.now += Duration::from_millis(FRAME_MS as u64);
        let past = placed_at.map(|at| (i - at) * FRAME_MS - ride.settle_ms - TAP_MS);
        if past.is_some_and(|ms| ms >= ride.end_ms) {
            break;
        }
        let tap = past.is_some_and(|ms| (-TAP_MS..0).contains(&ms));
        let p = &mut l.peers[c];
        // The probe holds the view from the use tap on.
        if tap {
            p.hold.follow = false;
        }
        p.hold.forward = match past {
            Some(ms) if ride.drive_ms.contains(&ms) => 127,
            _ => 0,
        };
        if !said && past.is_some_and(|ms| ride.switch_ms.is_some_and(|at| ms >= at)) {
            said = true;
            p.cl.send_reliable("nextvehslot");
        }
        if placed_at.is_some() && p.cl.state() == NetState::Active {
            let buttons = if tap { BUTTON_USE } else { 0 };
            let cmds = p.hold.cmds(&p.cl, buttons);
            p.cl.send_cmds(&cmds);
        } else {
            p.send_idle();
        }
        l.step(None);
        if let Some(s) = l.peers[c].cl.snapshots().newest()
            && s.server_time.raw() != seen_time
        {
            seen_time = s.server_time.raw();
            each(s);
        }
        if placed_at.is_none() && l.sv.script_log().iter().any(|l| l.contains("PROBE place")) {
            placed_at = Some(i);
        }
    }
    l.sv.script_log().to_vec()
}
