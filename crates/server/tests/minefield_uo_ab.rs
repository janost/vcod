//! A UO minefield kill against retail's capture of it:
//! `client-probes/probe_minefield` with a watcher and a victim, who sends
//! retail's cmds (`fixtures/triggers/mp_pavlov-uo-mine-victim.txt`, recipe in
//! its header).

use crate::common;

use std::time::Duration;
use vcod_common::net::event_ids::EV_SOUND_ALIAS;
use vcod_common::net::events::EventTracker;
use vcod_common::net::protocol::PROTOCOL_V22;
use vcod_common::net::snapshot::Snapshot;

const MAP: &str = "mp_pavlov";
const PROBE: &str = "probe_minefield";
/// The victim's `--probe-fall` log of the same run: its `SPAWNED` line and
/// the `CMDS` it sent.
const VICTIM_LOG: &str = include_str!("fixtures/triggers/mp_pavlov-uo-mine-victim.txt");
/// The victim's slot: the watcher joins first.
const VICTIM: u32 = 1;

/// What the watcher saw: the victim's `pos.trBase` per snapshot while he
/// is on the wire, then the `explo_mine` entity's (the stock
/// `playSoundinSpace` model, spawned at the victim's `origin`).
#[derive(Debug, Default)]
struct Seen {
    victim: Vec<(i32, [f32; 3])>,
    sound: Option<[f32; 3]>,
}

impl Seen {
    fn take(&mut self, tracker: &mut EventTracker, s: &Snapshot) {
        let p = &PROTOCOL_V22;
        if let Some(e) = s
            .entities
            .get(&VICTIM)
            .filter(|e| e.field_i32(p, "eType") == 1)
        {
            let base = [0, 1, 2].map(|i| e.field_f32(p, &format!("pos.trBase[{i}]")));
            self.victim.push((s.server_time.raw(), base));
        }
        for ev in tracker.drain(s, p) {
            let model = ev.entity_num != VICTIM && ev.entity_num != u32::MAX;
            if ev.event == EV_SOUND_ALIAS && model && self.sound.is_none() {
                self.sound = Some(ev.pos);
            }
        }
    }

    /// From the `setOrigin` that puts the victim in the field (his base
    /// jumps by more than 100 units) to his last row.
    fn in_field(&self) -> &[(i32, [f32; 3])] {
        let at = self
            .victim
            .windows(2)
            .position(|w| (w[1].1[0] - w[0].1[0]).abs() > 100.0)
            .expect("the victim put in the field");
        &self.victim[at + 1..]
    }
}

fn retail() -> Seen {
    let mut seen = Seen::default();
    let mut tracker = EventTracker::new();
    for f in vcod_common::testing::fixture_frames(
        &PROTOCOL_V22,
        "net/gamestate-uo-mine.bin",
        "net/snapshots-uo-mine.bin",
    ) {
        seen.take(&mut tracker, &f.snapshot);
    }
    seen
}

fn ours() -> Seen {
    let fs = vcod_common::testing::uo_fs().unwrap();
    let src = format!("../gsc/tests/fixtures/semantics/client-probes/{PROBE}.gsc");
    let probe = std::fs::read_to_string(src).expect("read the probe");
    let (mut sv, mut now) = common::Boot {
        proto: Some(&PROTOCOL_V22),
        cvars: &[("probe_field", "1")],
        script: Some(&probe),
        ..common::Boot::new(MAP, PROBE)
    }
    .start(fs);
    common::run_alone(&mut sv, &mut now, common::PROBE_JOIN_MS);
    let mut l = common::Lobby::new(sv, now);
    let watcher = l.add_spectator();
    // The victim's cmds are retail's, moved onto ours' clock by the gap
    // between the two first playing snapshots.
    let spawned: i32 = VICTIM_LOG
        .lines()
        .find_map(|l| l.strip_prefix("SPAWNED t="))
        .and_then(|l| l.split_whitespace().next()?.parse().ok())
        .expect("the victim's SPAWNED line");
    let cmds = common::Cmds::parse(VICTIM_LOG, "");
    let mut victim = None;
    let mut shifted = false;
    let mut seen = Seen::default();
    let mut tracker = EventTracker::new();
    let mut last = None;
    for frame in 0..20_000 / common::FRAME_MS {
        l.now += Duration::from_millis(common::FRAME_MS as u64);
        // The victim two seconds behind, as the recipe starts him.
        if frame == 2_000 / common::FRAME_MS {
            victim = Some(l.add_spectator());
        }
        l.peers[watcher].send_idle();
        if let Some(v) = victim {
            let v = &mut l.peers[v];
            if let (false, true, Some(s)) = (shifted, v.live(), v.cl.snapshots().newest()) {
                let shift = spawned - s.server_time.raw();
                v.hold = common::ProbeHold {
                    aim: true,
                    framed: true,
                    last: v.hold.last,
                    times: cmds.times().into_iter().map(|t| t - shift).collect(),
                    ran: cmds
                        .ran()
                        .into_iter()
                        .map(|(t, ct)| (t - shift, ct - shift))
                        .collect(),
                    ..Default::default()
                };
                shifted = true;
            }
            if shifted {
                let cmds = v.hold.cmds(&v.cl, 0);
                v.cl.send_cmds(&cmds);
            } else {
                v.send_idle();
            }
        }
        l.step(None);
        if let Some(s) = l.peers[watcher].cl.snapshots().newest()
            && last != Some(s.server_time.raw())
        {
            last = Some(s.server_time.raw());
            seen.take(&mut tracker, s);
        }
    }
    seen
}

/// A player's `pos.trBase` is whole units (protocol-1.1.md); the `explo_mine` model keeps the
/// fraction. The rows end at the death, which `minefield_kill`'s `wait(randomFloat(.5))` draws.
#[test]
fn the_minefield_victim_goes_out_in_whole_units() {
    if vcod_common::testing::uo_fs().is_none() {
        return;
    }
    let r = retail();
    let o = ours();
    for (side, seen) in [("retail", &r), ("ours", &o)] {
        assert!(seen.victim.len() > 50, "{side}: {} rows", seen.victim.len());
        for (t, b) in &seen.victim {
            assert!(b.iter().all(|v| v.fract() == 0.0), "{side} t {t}: {b:?}");
        }
        let sound = seen.sound.expect("the explo_mine model");
        assert!(sound[2].fract() != 0.0, "{side}: {sound:?}");
    }
    assert_eq!(o.in_field()[0].1, r.in_field()[0].1);
    let shift = r.victim[0].0 - o.victim[0].0;
    let ours_at: std::collections::BTreeMap<i32, [f32; 3]> = o.victim.iter().copied().collect();
    for (t, b) in &r.victim {
        assert_eq!(
            ours_at.get(&(t - shift)),
            Some(b),
            "retail t {t} (ours {}): the victim's trBase",
            t - shift
        );
    }
    let (rs, os) = (r.sound.unwrap(), o.sound.unwrap());
    assert!(
        (0..3).all(|i| (os[i] - rs[i]).abs() < 0.1),
        "retail {rs:?}, ours {os:?}"
    );
}
