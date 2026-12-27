//! A client on a bad link.

use super::*;
use crate::play::bad_link::{RUN_MS, Run, SETTLE_MS, keys, link};
use vcod_server::cod2::{Cod2Config, Cod2Server};

/// Beside a teammate who walks in circles.
#[test]
fn cod2_live_a_bad_link_keeps_up() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = std::rc::Rc::new(fs);
    let mut sv = Cod2Server::new(
        Cod2Config {
            map: "mp_toujane".into(),
            gametype: "tdm".into(),
            hostname: "bad link".into(),
            max_clients: 4,
            gametype_script: None,
        },
        7,
        Instant::now(),
    );
    sv.exec_default_cfg(&*fs);
    sv.set_cvar("sv_pure", "0");
    sv.load(Some(fs)).unwrap();
    let client = |addr: std::net::SocketAddr| {
        let fs = vcod_common::testing::cod2_fs().unwrap();
        let join = |name: &str, qport: u16| {
            let opts = ConnectOpts {
                name: name.into(),
                allow_download: false,
                www_download: false,
                qport,
                ..ConnectOpts::default()
            };
            let mut s =
                Cod2Session::connect(&addr.to_string(), &opts, Duration::from_secs(60)).unwrap();
            s.join = Some(Join {
                team: "allies".into(),
                weapon: None,
            });
            s
        };
        let (mut s, mut e) = (join("joiner", 1), join("walker", 2));
        let map = vcod_cod2::map::LoadedMap::find(&fs, "mp_toujane").unwrap();
        let world = prediction_world(&map.world, map.clip);
        world.unlink_script_brushes(&map.world.entities, "tdm");
        s.install_world(&fs, "mp_toujane", Ok(world));
        let mut cams = [0.0; 2].map(|yaw| FlyCamera::new(Vec3::ZERO, yaw));
        let mut start = None;
        let mut run = Run::default();
        let t0 = clock_now();
        loop {
            clock_sleep(Duration::ZERO);
            for (s, cam) in [&mut s, &mut e].into_iter().zip(&mut cams) {
                s.fly(cam, &fs);
            }
            let playing = |s: &Cod2Session| {
                (s.view.snap.as_ref())
                    .is_some_and(|x| x.ps.pm_type == 0 && x.ps.client_num == x.ps.own_client_num)
            };
            if start.is_none() && !(playing(&s) && playing(&e)) {
                assert!(since(t0) < Duration::from_secs(60), "never spawned");
                continue;
            }
            let start = *start.get_or_insert_with(|| {
                s.sock.as_mut().unwrap().simulate(link());
                e.input.key(Action::Forward, true);
                clock_now()
            });
            cams[1].yaw += 60f32.to_radians() * 0.016;
            let ms = since(start).as_millis() as i32;
            let (held, turn) = keys(ms);
            s.input.release_all();
            for &a in held {
                s.input.key(a, true);
            }
            cams[0].yaw += turn.to_radians() * 0.016;
            if ms < SETTLE_MS {
                continue;
            }
            assert_eq!(s.dropped, None);
            assert!(!s.interrupted(), "the server stopped running our cmds");
            // An entity runs on from its player's last cmd for 50 ms.
            let own = &e.view.snap.as_ref().unwrap().ps;
            run.was(own.command_time.raw(), Vec3::from(own.origin));
            let f = s.frame().unwrap();
            if let Some(him) = f.snap.entity(own.own_client_num as u32) {
                run.drawn(f.time_ms, f.entity_place(him).0);
            }
            let stats = s.predictor.stats;
            assert_eq!(stats.misses, 0, "the kept cmds reach every snapshot");
            run.frame(s.meter.ping, stats.missed, Vec3::from(f.snap.ps.origin));
            if ms >= SETTLE_MS + RUN_MS {
                s.disconnect();
                e.disconnect();
                return run;
            }
        }
    };
    crate::harness::run_held(&mut sv, client, |_, _, _| true).check(8.0);
}
