//! A client on a bad link.

use super::*;
use crate::play::bad_link::{RUN_MS, Run, SETTLE_MS, keys, link};
use crate::play::input::Action;

/// Beside a teammate who walks in circles.
#[test]
fn cod4_live_a_bad_link_keeps_up() {
    let mut start = None;
    let mut at = 0.0;
    let mut run = Run::default();
    let teams = ["allies"; 2];
    let ran = live_war_pair_on(teams, ["assault_mp,0"; 2], None, move |f| {
        if !f.both {
            return None;
        }
        let (s, e) = (f.s, f.e);
        let now = s.now_ms;
        let dt = (now - std::mem::replace(&mut at, now)) as f32 / 1000.0;
        let start = *start.get_or_insert_with(|| {
            let Source::Live { conn, .. } = &mut s.source else {
                unreachable!()
            };
            conn.sock.simulate(link());
            e.input.key(Action::Forward, true);
            now
        });
        e.turn([0.0, 60.0 * dt]);
        let ms = (now - start) as i32;
        let (held, turn) = keys(ms);
        s.input.release_all();
        for &a in held {
            s.input.key(a, true);
        }
        s.turn([0.0, turn * dt]);
        if ms < SETTLE_MS {
            return None;
        }
        assert_eq!(s.dropped, None);
        assert!(!s.interrupted(), "the server stopped running our cmds");
        // An entity stands where its player's last cmd took him, at the snapshot's time.
        let own = e.level_snapshot().unwrap();
        let origin = |k: usize| ps_f32(&own.ps, ["origin[0]", "origin[1]", "origin[2]"][k]);
        run.was(own.server_time.raw(), vec3(origin));
        let him = e.gamestate().unwrap().client_num as u32;
        if let Some(d) = f.entities.iter().find(|d| d.number == him) {
            run.drawn(f.render_time, d.origin);
        }
        let Source::Live { conn, .. } = &s.source else {
            unreachable!()
        };
        run.frame(conn.meter.ping, s.level.predictor.stats.missed, f.eye);
        (ms >= SETTLE_MS + RUN_MS).then(|| std::mem::take(&mut run))
    });
    if let Some(run) = ran {
        run.expect("the run ends").check(2.0);
    }
}
