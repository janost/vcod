//! Demos: a live session recorded and played back, retail's framed demos
//! and old snapshots shed on playback.

use super::*;
use crate::play::cod4_menus::Join as MenuJoin;

/// [`Cod4Session::keep_snapshots`] for a test that compares every snapshot.
const ALL: usize = 100_000;

/// Four shooting bots, watched as a spectator (cod4-demos.md 6): every snapshot from the session's
/// first full frame on, state for state.
#[test]
fn cod4_live_recorded_demo_plays_back_what_the_session_saw() {
    use vcod_server::cod4::{Cod4Config, Cod4Server};
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let _live = live_slot();
    let mut sv = Cod4Server::new(
        Cod4Config {
            map: "mp_crash".into(),
            gametype: "war".into(),
            hostname: "vcod".into(),
            max_clients: 8,
        },
        7,
    );
    sv.set_cvar("scr_game_playerwaittime", "1");
    sv.set_cvar("scr_game_matchstarttime", "1");
    sv.load(Some(&install)).unwrap();
    sv.add_bots(4);
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_nonblocking(true).unwrap();
    let addr = sock.local_addr().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let demos = dir.path().to_path_buf();
    let clock = sim::Clock::new();
    let client = sim::spawn(&clock, move || {
        let join = MenuJoin {
            team: Some("spectator".into()),
            class: None,
        };
        let mut s = Cod4Session::connect(addr, Connect::new("recorder", join)).unwrap();
        s.keep_snapshots = ALL;
        let t0 = clk_now();
        let mut started = None;
        let mut fired = Vec::new();
        let mut lines = Vec::new();
        while since(t0) < Duration::from_secs(16) {
            s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            // Past the match start's `d`s (at 3 s): one landing while the record waits for its full
            // frame never reaches the file (cod4-demos.md 4).
            if started.is_none() && since(t0) > Duration::from_secs(4) {
                // A name that leaves `demos/` opens nothing.
                for bad in ["../escape", "/escape", "C:escape"] {
                    let why = s.start_recording(&demos, Some(bad)).unwrap_err();
                    if why != "You must be in level to record." {
                        assert_eq!(why, "ERROR: couldn't open.", "{bad}");
                    }
                }
                if let Ok(line) = s.start_recording(&demos, Some("live")) {
                    assert_eq!(line, "recording to demos/live.dm_1.");
                    let again = s.start_recording(&demos, None);
                    assert_eq!(again, Err("Already recording.".into()));
                    started = Some(s.client().snapshots.len());
                    s.take_fired();
                }
            }
            if started.is_some() {
                fired.extend(s.take_fired());
            }
            lines.extend(s.recording_status().map(|(n, b)| (n.to_string(), b)));
            clk_sleep(Duration::from_millis(16));
        }
        assert_eq!(s.stop_recording(), "Stopped demo.");
        assert_eq!(s.stop_recording(), "Not recording demo.");
        let snaps = s.client().snapshots[started.unwrap()..].to_vec();
        let table: Vec<Vec<u8>> = s
            .gamestate()
            .unwrap()
            .all_configstrings()
            .into_iter()
            .map(<[u8]>::to_vec)
            .collect();
        s.disconnect();
        (snaps, fired, table, lines)
    });
    serve(&mut sv, &sock, &clock, &client, |_, _, _| true);
    let (live, live_fired, live_table, status) = client.join().unwrap();
    let (name, bytes) = status.last().cloned().unwrap();
    assert_eq!(name, "live");
    assert!(!dir.path().join("../escape.dm_1").exists());
    let data = std::fs::read(dir.path().join("live.dm_1")).unwrap();
    // The trailer: a type 0 record of -1 and -1.
    assert_eq!(
        &data[data.len() - 9..],
        &[0, 255, 255, 255, 255, 255, 255, 255, 255]
    );
    assert!(data.len() as u64 >= bytes);

    // `timedemo`: 50 ms of the demo a frame, one snapshot each
    // (vcod-server's 20 a second).
    let mut t = Cod4Session::play_demo(data.clone(), true).unwrap();
    let mut steps = 0;
    while !t.finished() && steps < 10_000 {
        t.step(f64::from(steps) * 3.0).unwrap();
        steps += 1;
    }
    let report = t.playback().unwrap().clock.timedemo_report().unwrap();
    let frames: usize = report.split(' ').next().unwrap().parse().unwrap();
    let snaps = t.client().total_snapshots();
    assert!(frames.abs_diff(snaps) <= 2, "{report}: {snaps} snapshots");
    assert!(
        report.contains(" frames, ") && report.ends_with(" fps"),
        "{report}"
    );

    let mut d = Cod4Session::play_demo(data, false).unwrap();
    d.keep_snapshots = ALL;
    assert!(d.is_demo() && !d.is_live());
    assert_eq!(d.map_name().as_deref(), Some("mp_crash"));
    let mut fired = Vec::new();
    let mut now = 0.0;
    while !d.finished() && now < 120_000.0 {
        d.step(now).unwrap();
        d.take_commands();
        fired.extend(d.take_fired());
        now += 16.0;
    }
    assert!(d.finished(), "the demo never ended");
    let (messages, errors) = d.demo_counts().unwrap();
    assert_eq!(errors, 0);
    let demo = &d.client().snapshots;
    assert!(demo.len() > 100, "{} snapshots", demo.len());
    assert_eq!(
        messages,
        demo.len() + 1,
        "the gamestate, then a snapshot a message"
    );
    // The first is the full frame `demowaiting` asked for.
    assert_eq!(demo[0].delta_num, 0);
    let first = live
        .iter()
        .position(|s| s.server_time == demo[0].server_time)
        .expect("the demo's first frame is one the session saw");
    assert_eq!(live.len() - first, demo.len());
    for (l, m) in live[first..].iter().zip(demo) {
        assert_eq!(l.server_time, m.server_time);
        assert_eq!(l.ps, m.ps, "{}", l.server_time);
        assert_eq!(l.entities, m.entities, "{}", l.server_time);
        assert_eq!(l.clients, m.clients, "{}", l.server_time);
    }
    let table: Vec<Vec<u8>> = d
        .gamestate()
        .unwrap()
        .all_configstrings()
        .into_iter()
        .map(<[u8]>::to_vec)
        .collect();
    assert_eq!(table, live_table);
    // Events off the snapshots past the first, which both walked from
    // the same state.
    let key = |f: &Fired| (f.name, f.entity, f.server_time, f.parm);
    let after = |v: &[Fired]| -> Vec<_> {
        v.iter()
            .filter(|f| f.server_time > demo[0].server_time.raw())
            .map(key)
            .collect()
    };
    let (a, b) = (after(&live_fired), after(&fired));
    eprintln!(
        "demo: {bytes} bytes, {messages} messages, {} snapshots, {} events",
        demo.len(),
        a.len()
    );
    assert!(!a.is_empty(), "no event in the session");
    assert_eq!(a, b);
}

/// A server that reads each packet 400 ms late.
struct LateUplink {
    sv: vcod_server::cod4::Cod4Server,
    held: std::collections::VecDeque<(Instant, std::net::SocketAddr, Vec<u8>)>,
}

impl Held for LateUplink {
    fn turn(&mut self) {
        self.sv.turn();
    }

    fn frame(&mut self, at: Instant) {
        while self.held.front().is_some_and(|(due, ..)| *due <= at) {
            let (_, from, pkt) = self.held.pop_front().unwrap();
            self.sv.handle_packet(from, &pkt, at);
        }
        self.sv.frame(at);
    }

    fn frame_ms(&self) -> u64 {
        Held::frame_ms(&self.sv)
    }

    fn handle_packet(&mut self, from: std::net::SocketAddr, pkt: &[u8], now: Instant) {
        self.held
            .push_back((now + Duration::from_millis(400), from, pkt.to_vec()));
    }

    fn take_outgoing(&mut self) -> Vec<(std::net::SocketAddr, Vec<u8>)> {
        self.sv.take_outgoing()
    }
}

/// `record` 150 ms after the first snapshot: the server's next one is whole and the one after it
/// deltas from the first (cod4-demos.md 4).
#[test]
fn cod4_live_a_demo_recorded_right_after_the_join_plays_to_its_end() {
    use vcod_server::cod4::{Cod4Config, Cod4Server};
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let _live = live_slot();
    let mut sv = Cod4Server::new(
        Cod4Config {
            map: "mp_crash".into(),
            gametype: "war".into(),
            hostname: "vcod".into(),
            max_clients: 8,
        },
        7,
    );
    sv.load(Some(&install)).unwrap();
    let mut sv = LateUplink {
        sv,
        held: Default::default(),
    };
    let dir = tempfile::tempdir().unwrap();
    let demos = dir.path().to_path_buf();
    let live = run_held(
        &mut sv,
        move |addr| {
            let join = MenuJoin {
                team: Some("axis".into()),
                class: Some("assault_mp,0".into()),
            };
            let mut s = Cod4Session::connect(addr, Connect::new("recorder", join)).unwrap();
            let t0 = clk_now();
            let mut first = None;
            let mut seen: Vec<(i32, Option<i32>)> = Vec::new();
            while since(t0) < Duration::from_secs(8) {
                s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                s.take_commands();
                let c = s.client();
                if let Some(last) = c.snapshots.last() {
                    let base = last.base.map(|b| c.snapshots[b].message_num);
                    seen.push((last.message_num, base));
                    if since(*first.get_or_insert_with(clk_now)) >= Duration::from_millis(150)
                        && s.recording.is_none()
                    {
                        s.start_recording(&demos, Some("early")).unwrap();
                    }
                }
                clk_sleep(Duration::from_millis(16));
            }
            assert_eq!(s.stop_recording(), "Stopped demo.");
            seen.dedup();
            assert!(
                matches!(seen[..], [(at, None), (_, None), (_, Some(base)), ..] if base == at),
                "no delta from before the record: {:?}",
                &seen[..8]
            );
            let last = s.client().snapshots.last().unwrap().server_time;
            s.disconnect();
            last
        },
        |_, _, _| true,
    );
    let data = std::fs::read(dir.path().join("early.dm_1")).unwrap();
    let mut d = Cod4Session::play_demo(data, false).unwrap();
    let mut now = 0.0;
    while !d.finished() && now < 60_000.0 {
        d.step(now).unwrap();
        d.take_commands();
        now += 16.0;
    }
    let (messages, errors) = d.demo_counts().unwrap();
    assert_eq!(errors, 0, "of {messages} messages");
    assert_eq!(d.client().snapshots.last().unwrap().server_time, live);
}

/// Written byte by byte off the binary (cod4-demos.md 2, 3, 8), apart from
/// [`vcod_cod4::net::demo::Recording`].
#[derive(Default)]
struct RetailDemo(Vec<u8>);

impl RetailDemo {
    /// `CL_WriteDemoMessage` (0x468850): byte 0, the sequence, the
    /// length, the bytes.
    pub(super) fn message(&mut self, sequence: i32, msg: &[u8]) {
        self.0.push(0);
        self.0.extend(sequence.to_le_bytes());
        self.0.extend((msg.len() as i32).to_le_bytes());
        self.0.extend(msg);
    }

    /// 0x468750: byte 1, the index, then the row's +0x04, +0x10,
    /// +0x20, +0x1c, +0x00 and +0x24.
    fn row(&mut self, index: usize, a: &vcod_cod4::net::demo::Archive) {
        self.0.push(1);
        self.0.extend((index as i32).to_le_bytes());
        for v in a.origin.iter().chain(&a.velocity) {
            self.0.extend(v.to_le_bytes());
        }
        self.0.extend(a.movement_dir.to_le_bytes());
        self.0.extend(a.bob_cycle.to_le_bytes());
        self.0.extend(a.server_time.to_le_bytes());
        for v in &a.view_angles {
            self.0.extend(v.to_le_bytes());
        }
    }

    /// `CL_StopRecord_f` (0x4688c0): byte 0 and two -1 longs.
    fn stop(&mut self) {
        self.0.push(0);
        self.0.extend((-1i32).to_le_bytes());
        self.0.extend((-1i32).to_le_bytes());
    }
}

/// A [`std::io::Write`] whose bytes the test reads back.
#[derive(Clone, Default)]
struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Sink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A retail capture's server messages written by [`RetailDemo`] and by vcod's `Recording`, a row
/// from each snapshot's playerstate after each message, as `CL_WritePacket` adds one. Returns both
/// files and the capture client's closing table.
fn capture_demo(name: &str) -> (Vec<u8>, Vec<u8>, Vec<Vec<u8>>) {
    use vcod_cod4::net::capture::{self, Item, Session};
    use vcod_cod4::net::demo::{ARCHIVE_ROWS, Archive, ArchiveRing, Recording};
    let text = std::fs::read_to_string(format!("{FIXTURES}/{name}")).unwrap();
    let mut session = Session::new();
    let mut retail = RetailDemo::default();
    let sink = Sink::default();
    let mut rec: Option<Recording> = None;
    let mut ring = ArchiveRing::default();
    // `clc.demowaiting` and the last row written (+0x4014c).
    let mut waiting = true;
    let mut written = 0;
    let mut applied = 0;
    for l in capture::parse(&text).unwrap() {
        let Some(Item::Server { msg, parsed }) = session.feed(&l).unwrap() else {
            continue;
        };
        vcod_cod4::net::conn::apply_configstrings(&mut session.client, &mut applied, &parsed);
        let c = &session.client;
        let Some(r) = rec.as_mut() else {
            let Some(gs) = &c.gamestate else { continue };
            let reliable = session.client_commands.keys().max().copied();
            let opening = vcod_cod4::net::demo::gamestate_message(
                &c.huff,
                reliable.unwrap_or(0),
                gs.server_command_sequence,
                gs,
            );
            retail.message(msg.sequence as i32, &opening);
            for (i, a) in ring.rows.iter().enumerate() {
                retail.row(i, a);
            }
            written = ring.index;
            rec = Some(
                Recording::start(
                    Box::new(sink.clone()),
                    "capture",
                    msg.sequence as i32,
                    &opening,
                    &ring,
                )
                .unwrap(),
            );
            continue;
        };
        for o in &parsed.ops {
            if let Op::Snapshot(i) = o {
                let s = &c.snapshots[*i];
                // Cleared inside the snapshot parse, ahead of the write
                // (0x4737d5).
                waiting &= s.base.is_some();
                let base = s.base.map(|b| c.snapshots[b].message_num);
                r.wait.snapshot(s.message_num, base);
            }
        }
        let mut bytes = msg.reliable_ack.to_le_bytes().to_vec();
        bytes.extend(&msg.block);
        if !waiting {
            while written != ring.index {
                retail.row(written, &ring.rows[written]);
                written = (written + 1) % ARCHIVE_ROWS;
            }
            retail.message(msg.sequence as i32, &bytes);
        }
        r.write(msg.sequence as i32, &bytes, &ring).unwrap();
        if let Some(s) = c.snapshots.last() {
            let ps = pm::PlayerState::from_wire(&s.ps);
            ring.add(Archive {
                server_time: s.server_time.raw(),
                origin: ps.origin.to_array(),
                velocity: ps.velocity.to_array(),
                bob_cycle: ps.bob_cycle,
                movement_dir: ps.movement_dir,
                view_angles: ps.view_angles,
            });
        }
    }
    retail.stop();
    rec.unwrap().finish().unwrap();
    let vcod = sink.0.lock().unwrap().clone();
    let table = session
        .client
        .gamestate
        .as_ref()
        .unwrap()
        .all_configstrings();
    let table = table.into_iter().map(<[u8]>::to_vec).collect();
    (retail.0, vcod, table)
}

/// cod4-demos.md 8: a retail spectator capture in retail's framing; vcod's recorder, fed the same
/// messages and rows, writes it byte for byte.
#[test]
fn cod4_retail_framed_demo_plays_and_vcod_writes_it_alike() {
    let name = "play-1.7-spec.txt";
    let (retail, vcod, capture_table) = capture_demo(name);
    assert_eq!(retail.len(), vcod.len(), "file length");
    if let Some(at) = (0..retail.len()).find(|&i| retail[i] != vcod[i]) {
        panic!("vcod's file differs from retail's framing at byte {at}");
    }

    let text = std::fs::read_to_string(format!("{FIXTURES}/{name}")).unwrap();
    let mut live = Cod4Session::open_capture(&text).unwrap();
    let mut live_fired = Vec::new();
    let mut ms = 0.0;
    while !live.finished() {
        ms += 1000.0 / 60.0;
        live.step(ms).unwrap();
        live_fired.extend(live.take_fired());
    }

    let mut d = Cod4Session::play_demo(retail, false).unwrap();
    d.keep_snapshots = ALL;
    assert_eq!(d.map_name(), live.map_name());
    let mut fired = Vec::new();
    let mut now = 0.0;
    while !d.finished() && now < 600_000.0 {
        d.step(now).unwrap();
        d.take_commands();
        fired.extend(d.take_fired());
        now += 16.0;
    }
    assert!(d.finished(), "the demo never ended");
    let (messages, errors) = d.demo_counts().unwrap();
    assert_eq!(errors, 0);
    let (demo, cap) = (&d.client().snapshots, &live.client().snapshots);
    assert_eq!(demo.len(), cap.len(), "a snapshot a message");
    assert_eq!(messages, demo.len() + 1, "the gamestate, then the rest");
    assert_eq!(demo[0].delta_num, 0);
    for (l, m) in cap.iter().zip(demo) {
        assert_eq!(l.server_time, m.server_time);
        assert_eq!(l.ps, m.ps, "{}", l.server_time);
        assert_eq!(l.entities, m.entities, "{}", l.server_time);
        assert_eq!(l.clients, m.clients, "{}", l.server_time);
    }
    let table = d.gamestate().unwrap().all_configstrings();
    assert_eq!(table.len(), capture_table.len());
    for (i, (m, l)) in table.iter().zip(&capture_table).enumerate() {
        assert_eq!(
            vcod_common::text::latin1(m),
            vcod_common::text::latin1(l),
            "slot {i}"
        );
    }
    let key = |f: &Fired| (f.name, f.entity, f.server_time, f.parm);
    let after = |v: &[Fired]| -> Vec<_> {
        v.iter()
            .filter(|f| f.server_time > demo[0].server_time.raw())
            .map(key)
            .collect()
    };
    let (a, b) = (after(&live_fired), after(&fired));
    eprintln!(
        "{name}: {} bytes, {messages} messages, {} snapshots, {} events",
        vcod.len(),
        demo.len(),
        a.len()
    );
    assert!(!a.is_empty(), "no event in the capture");
    assert_eq!(a, b);
}

/// The seed and spread of each round `iw3mp.exe` fires for the recorder (0x456470) at 20 frames a
/// second (cod4-effects.md 12.2.1).
#[test]
fn a_demos_own_rounds_spread_as_retails() {
    let Some(world) = crash_world() else {
        return;
    };
    let (demo, ..) = capture_demo("play-1.7-kill-shooter.txt");
    let mut s = Cod4Session::play_demo(demo, false).unwrap();
    s.set_world(world);
    let mut aims = Vec::new();
    let mut now = 0.0;
    while !s.finished() && now < 600_000.0 {
        s.step(now).unwrap();
        s.take_commands();
        let own = (s.take_fired().into_iter())
            .filter(|f| f.entity.is_none() && f.name.starts_with("EV_FIRE_WEAPON"));
        aims.extend(own.map(|f| f.aim.expect("a round without its spread")));
        s.scene();
        now += 50.0;
    }
    let retail = [
        (47880, 3.0),
        (47930, 3.0),
        (48034, 5.144),
        (54601, 3.0),
        (54705, 3.0),
        (54761, 5.4),
        (55124, 3.352),
        (55175, 3.0),
        (55283, 5.144),
        (55648, 3.128),
        (55700, 3.0),
        (55804, 6.536),
        (56110, 4.008),
        (56213, 3.0),
        (56267, 5.4),
        (56632, 3.432),
        (56686, 3.0),
        (56744, 3.0),
        (57100, 3.688),
        (57202, 3.0),
        (57255, 5.4),
        (57622, 3.336),
        (57678, 3.0),
        (57783, 5.144),
        (58148, 3.096),
        (58202, 3.0),
        (58250, 4.888),
        (58617, 3.608),
        (58672, 3.0),
        (58774, 5.144),
    ];
    let ours: Vec<(i32, f32)> = aims.iter().map(|a| (a.seed, a.spread)).collect();
    assert_eq!(ours.len(), retail.len(), "{ours:?}");
    for (o, r) in ours.iter().zip(&retail) {
        assert!(
            o.0 == r.0 && (o.1 - r.1).abs() < 1e-3,
            "{o:?}, retail {r:?}"
        );
    }
    let from = |a: &crate::cod4_fx::Aim| {
        let from = a.from.expect("where it left from");
        from.eye == Vec3::new(123.0, 2110.0, 296.125) && from.gun.iter().all(|g| g.abs() < 0.01)
    };
    assert!(aims.iter().all(from), "{aims:?}");
}

/// Each round of another player as `iw3mp.exe` fires it (`fixtures/rounds`), but those a frame
/// after their shooter's clip started (cod4-effects.md 12.2.1).
#[test]
fn another_players_rounds_leave_where_retails_do() {
    use crate::cod4_fx::{LastFlash, ShotWorld, client_bullets};
    use crate::play::cod4_players::Cod4Players;
    let names = ["kill-target", "sway-target"];
    let files = names.map(|n| format!("play-1.7-{n}.txt"));
    let Some((_, (_, models, src))) =
        super::capture_bullets::captures(files.each_ref().map(|f| &**f))
    else {
        return;
    };
    let (world, defs) = (crash_world().unwrap(), crash_weapons().unwrap());
    // The frame's ms: 20 and 30 a second, the second between the snapshots.
    for ((name, file), (ms, held, blended)) in
        (names.iter().zip(&files)).zip([(50.0, 19, 11), (33.0, 54, 0)])
    {
        let text = std::fs::read_to_string(format!("{FIXTURES}/../rounds/{name}.txt")).unwrap();
        let mut retail = text.lines().map(|l| {
            let w: Vec<f32> = l.split(' ').skip(2).map(|w| w.parse().unwrap()).collect();
            let at: Vec<i32> = l.split(' ').take(2).map(|w| w.parse().unwrap()).collect();
            (at, Vec3::from_slice(&w), Vec3::from_slice(&w[3..]))
        });
        let mut s = Cod4Session::play_demo(capture_demo(file).0, false).unwrap();
        s.set_world(world.clone());
        let mut players = Cod4Players::default();
        s.legs_movetypes = players.legs_movetypes(&src);
        // Each body's clips on the last two frames.
        let mut clips: [HashMap<u32, (i32, i32)>; 2] = Default::default();
        let (mut now, mut compared, mut left_out) = (0.0, 0, 0);
        while !s.finished() && now < 600_000.0 {
            s.step(now).unwrap();
            now += ms;
            s.take_commands();
            let fired = s.take_fired();
            let flash = LastFlash::of(&fired, &mut players, Some(&src), &HashMap::new());
            let Some(scene) = s.scene() else { continue };
            let weapons = weapon_list(s.gamestate().unwrap());
            let shot_world = ShotWorld {
                clip: &world.clip,
                solids: &s.level.shot_solids,
            };
            for f in fired.iter().filter(|f| f.entity.is_some()) {
                let Some(hit) = client_bullets(f, &weapons, &defs, &flash, None, shot_world).pop()
                else {
                    continue;
                };
                let (at, start, forward) = retail.next().expect("a round retail never fired");
                let aim = f.aim.unwrap();
                assert_eq!(at, [scene.render_time, aim.seed], "{name}");
                if clips[0].get(&f.entity.unwrap()) != clips[1].get(&f.entity.unwrap()) {
                    left_out += 1;
                    continue;
                }
                let ours = vcod_common::x87::angle_vectors(aim.body.unwrap().1)[0];
                let off = (hit.start.distance(start), ours.distance(forward));
                assert!(off.0 < 0.1 && off.1 < 2e-5, "{name} {at:?}: off by {off:?}");
                compared += 1;
            }
            let views: Vec<(u32, &BodyView)> = (scene.entities.iter())
                .filter_map(|d| Some((d.number, d.body.as_ref()?)))
                .collect();
            let anims = |(n, v): &(u32, &BodyView)| (*n, (v.frame.legs_anim, v.frame.torso_anim));
            clips = [
                std::mem::take(&mut clips[1]),
                views.iter().map(anims).collect(),
            ];
            players.posed(
                &src,
                &models,
                &views,
                &[],
                scene.render_time,
                scene.server_time,
            );
        }
        assert_eq!(retail.next(), None, "{name}: a round vcod never fired");
        assert_eq!((compared, left_out), (held, blended), "{name}");
    }
}

/// 0x468f90.
#[test]
fn a_demo_record_past_the_limit_drops_the_playback_with_its_reason() {
    // A message record of sequence 2 and 0x20001 bytes.
    let too_long = vec![0, 2, 0, 0, 0, 1, 0, 2, 0];
    let (_, opening) = opening("mp_crash");
    let mut demo = RetailDemo::default();
    demo.message(1, &opening);
    demo.0.extend(&too_long);
    let mut s = Cod4Session::play_demo(demo.0, false).unwrap();
    for now in [0.0, 16.0] {
        s.step(now).unwrap();
    }
    let why = "CL_ReadDemoMessage: demoMsglen > MAX_MSGLEN";
    assert_eq!(s.take_dropped().as_deref(), Some(why));
    let broken = Cod4Session::play_demo(too_long, false).err().unwrap();
    assert_eq!(broken.to_string(), why, "ahead of the gamestate");
}

/// `iw3mp.exe` 0x46907c; `reliableSequence` stays 0 on playback.
#[test]
fn a_demo_message_acknowledging_behind_the_ring_is_skipped() {
    use std::collections::BTreeMap;
    use vcod_cod4::net::parse::{Gamestate, MAX_CONFIGSTRINGS};
    let huff = vcod_cod4::net::huffman::Huffman::new();
    let table = vec![String::new(); MAX_CONFIGSTRINGS as usize];
    let gs = Gamestate::from_table(0, &table, &BTreeMap::new(), 0, 0);
    let mut demo = RetailDemo::default();
    demo.message(
        1,
        &vcod_cod4::net::demo::gamestate_message(&huff, 0, 0, &gs),
    );
    // An op no server sends: a parsed message fails.
    let bad = huff.compress(&[0xee]);
    for (seq, ack) in [(2, -129i32), (3, -128)] {
        let mut m = ack.to_le_bytes().to_vec();
        m.extend(&bad);
        demo.message(seq, &m);
    }
    demo.stop();
    let mut d = Cod4Session::play_demo(demo.0, false).unwrap();
    let mut now = 0.0;
    while !d.finished() && now < 10_000.0 {
        d.step(now).unwrap();
        now += 16.0;
    }
    assert!(d.finished());
    assert_eq!(d.demo_counts(), Some((3, 1)), "records read, parse errors");
    assert_eq!(d.take_dropped(), None, "played out");
}

/// A gamestate that names `map`, and its message.
fn opening(map: &str) -> (Gamestate, Vec<u8>) {
    let mut table = vec![String::new(); vcod_cod4::net::parse::MAX_CONFIGSTRINGS as usize];
    table[0] = format!("\\mapname\\{map}");
    let gs = Gamestate::from_table(0, &table, &BTreeMap::new(), 0, 0);
    let huff = vcod_cod4::net::huffman::Huffman::new();
    let message = vcod_cod4::net::demo::gamestate_message(&huff, 0, 0, &gs);
    (gs, message)
}

/// The message of a full snapshot of `entities`.
fn snapshot(gs: &Gamestate, time: i32, entities: Vec<EntityState>) -> Vec<u8> {
    snapshot_of(gs, time, 0, Default::default(), entities)
}

fn snapshot_of(
    gs: &Gamestate,
    time: i32,
    snap_flags: u8,
    ps: PlayerState,
    entities: Vec<EntityState>,
) -> Vec<u8> {
    use vcod_cod4::net::wire::{EOF, Frame4, write_snapshot};
    let mut w = vcod_common::net::codec::MsgWriter::new();
    let frame = Frame4 {
        server_time: Msec::from_raw(time),
        map_center: gs.map_center,
        ps,
        entities,
        clients: Vec::new(),
    };
    let head = vcod_common::net::protocol::SnapshotHead {
        delta_num: 0,
        snap_flags: snap_flags.into(),
    };
    write_snapshot(&mut w, None, &frame, head, &BTreeMap::new());
    w.write_byte(EOF);
    let mut m = 0i32.to_le_bytes().to_vec();
    m.extend(vcod_cod4::net::huffman::Huffman::new().compress(&w.into_ops()));
    m
}

/// `CL_InitCGame`'s `CA_PRIMED` (`iw3mp.exe` 0x45c023) ends `CL_SetCGameTime`'s read loop
/// (0x45c627). The old clock would wait four seconds to reach the new snapshot.
#[test]
fn a_gamestate_inside_a_demo_primes_its_clock_again() {
    let (gs, opening) = opening("mp_crash");
    let mut demo = RetailDemo::default();
    demo.message(1, &opening);
    demo.message(2, &snapshot(&gs, 1000, Vec::new()));
    demo.message(3, &snapshot(&gs, 1050, Vec::new()));
    demo.message(4, &opening);
    demo.message(5, &snapshot(&gs, 5000, Vec::new()));
    demo.stop();
    let mut s = Cod4Session::play_demo(demo.0, false).unwrap();
    let Source::Demo(d) = &mut s.source else {
        unreachable!()
    };
    assert_eq!(d.demo_frame(0), None, "the first frame reads nothing");
    assert_eq!(d.demo_frame(16), Some(1000));
    assert_eq!(d.demo_frame(66), Some(1050), "reads the gamestate");
    assert_eq!(d.demo_frame(82), Some(5000), "seeded off the next snapshot");
    assert_eq!(d.gamestates, 2);
}

/// The step that reads the gamestate reads the old level's last snapshot too.
#[test]
fn a_gamestate_leaves_nothing_of_the_last_level() {
    let (gs, opening) = opening("mp_crash");
    let mut sound = EntityState::default();
    sound.0[..2].copy_from_slice(&[70, ET_EVENTS + 1]);
    for new_level in [false, true] {
        let mut demo = RetailDemo::default();
        demo.message(1, &opening);
        demo.message(2, &snapshot(&gs, 1000, Vec::new()));
        demo.message(3, &snapshot(&gs, 1050, Vec::new()));
        demo.message(4, &snapshot(&gs, 1100, vec![sound]));
        if new_level {
            demo.message(5, &opening);
        }
        demo.message(6, &snapshot(&gs, 5000, Vec::new()));
        demo.stop();
        let mut s = Cod4Session::play_demo(demo.0, false).unwrap();
        for ms in [0.0, 16.0] {
            s.step(ms).unwrap();
        }
        s.scene().expect("a frame of the old level");
        s.step(126.0).unwrap();
        assert_eq!(s.take_fired().is_empty(), new_level, "its last sound");
        assert_eq!(s.level.last_frame.is_none(), new_level, "a round's aim");
        assert_eq!(s.level_snapshot().is_none(), new_level, "its snapshots");
        assert_eq!(s.scene().is_none(), new_level, "its bodies");
    }
}

/// `CG_SetNextSnap` (`iw3mp.exe` 0x44dcc4).
#[test]
fn a_view_starts_over_by_whose_it_is() {
    let (gs, opening) = opening("mp_crash");
    use vcod_cod4::ps_word;
    // pm_type, otherFlags, eFlags, clientNum, stats[4], snapFlags
    type View = [i32; 6];
    let (spectator, follower) = ([4, 0, 0, 0, 1, 0], [0, 2, 0, 3, 1, 0]);
    let (player, watcher) = ([0, 4, 0, 0, 1, 0], [5, 0, 0, 0, 1, 0]);
    let rows: [(&str, View, View, bool); 11] = [
        (
            "a spectator turned by a script",
            spectator,
            [4, 0, 2, 0, 1, 0],
            false,
        ),
        ("a follower let go", follower, spectator, false),
        ("a spectator's restart", spectator, [4, 0, 2, 0, 1, 4], true),
        ("a player who walks", player, player, false),
        ("a player teleported", player, [0, 4, 2, 0, 1, 0], true),
        ("a player's next life", player, [0, 4, 0, 0, 2, 0], true),
        ("a spectator's spawn", spectator, player, true),
        (
            "a followed player teleported",
            follower,
            [0, 2, 2, 3, 1, 0],
            true,
        ),
        ("another one followed", follower, [0, 2, 0, 5, 1, 0], true),
        (
            "an intermission teleported",
            watcher,
            [5, 0, 2, 0, 1, 0],
            false,
        ),
        ("a follower's intermission", follower, watcher, true),
    ];
    for (case, from, to, cut) in rows {
        let mut demo = RetailDemo::default();
        demo.message(1, &opening);
        for (k, (v, x, yaw)) in [(from, 0.0f32, 350.0f32), (to, 100.0, 10.0)]
            .into_iter()
            .enumerate()
        {
            let mut ps = PlayerState::default();
            let mut set = |w: usize, v: u32| ps.words[w] = v;
            set(ps_word!("pm_type"), v[0] as u32);
            set(ps_word!("otherFlags"), v[1] as u32);
            set(ps_word!("eFlags"), v[2] as u32);
            set(ps_word!("clientNum"), v[3] as u32);
            set(ps_word!("origin[0]"), x.to_bits());
            set(ps_word!("viewangles[1]"), yaw.to_bits());
            ps.stats[4] = v[4];
            let time = 1000 + 100 * k as i32;
            let snap = snapshot_of(&gs, time, v[5] as u8, ps, Vec::new());
            demo.message(2 + k as i32, &snap);
        }
        demo.stop();
        let mut s = Cod4Session::play_demo(demo.0, false).unwrap();
        for ms in [0.0, 16.0, 66.0] {
            s.step(ms).unwrap();
        }
        let sc = s.scene().expect(case);
        let (x, yaw) = if cut { (100.0, 10.0) } else { (50.0, 0.0) };
        assert_eq!(sc.eye.x, x, "{case}");
        let off = (sc.angles.y - yaw + 180.0).rem_euclid(360.0) - 180.0;
        assert!(off.abs() < 0.01, "{case}: yaw {}", sc.angles.y);
    }
}

/// `iw3mp.exe` 0x45c350.
#[test]
fn cod4_timedemo_writes_a_row_a_frame_after_the_first() {
    let (gs, opening) = opening("mp_crash");
    let mut demo = RetailDemo::default();
    demo.message(1, &opening);
    for (seq, time) in (2..).zip((1000..1400).step_by(50)) {
        demo.message(seq, &snapshot(&gs, time, Vec::new()));
    }
    demo.stop();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let mut plain = Cod4Session::play_demo(demo.0.clone(), false).unwrap();
    plain.playback_mut().unwrap().write_csv(dir.clone(), 2);
    assert!(plain.playback().unwrap().csv.is_none());
    crate::play::demos::tests::on_sim(move |sleep| {
        let mut s = Cod4Session::play_demo(demo.0, true).unwrap();
        s.playback_mut().unwrap().write_csv(dir.clone(), 2);
        let Source::Demo(d) = &mut s.source else {
            unreachable!()
        };
        for step in [16, 17, 15, 30, 16, 16, 16, 16, 16, 16, 16] {
            if d.play.ended {
                break;
            }
            // The local time stands: `cl_avidemo` and `timedemo` step it, the csv does not see it.
            d.demo_frame(5);
            sleep(step);
        }
        assert!(d.play.ended, "the demo never ended");
        let counted = d.play.clock.timedemo.as_ref().unwrap().frames();
        let text = std::fs::read_to_string(dir.join("timedemo_mp_crash_mode_2.csv")).unwrap();
        // The first frame reads the opening record, the second seeds and
        // counts frame 1 at 16 ms; each later frame writes its row first.
        let want: String = [
            (1, 17),
            (2, 15),
            (3, 30),
            (4, 16),
            (5, 16),
            (6, 16),
            (7, 16),
        ]
        .iter()
        .take(counted as usize - 1)
        .map(|(f, ms)| format!("{f},{ms}\n"))
        .collect();
        assert_eq!(text, want, "{counted} frames");
        assert!(counted >= 4, "{counted}");
    });
}

#[test]
fn cod4_demo_sheds_old_snapshots_and_plays_on() {
    let (retail, _, _) = capture_demo("play-1.7-spec.txt");
    let play = |keep: usize| {
        let mut d = Cod4Session::play_demo(retail.clone(), false).unwrap();
        d.keep_snapshots = keep;
        let (mut fired, mut most, mut now) = (Vec::new(), 0, 0.0);
        while !d.finished() && now < 600_000.0 {
            d.step(now).unwrap();
            d.take_commands();
            fired.extend(
                d.take_fired()
                    .iter()
                    .map(|f| (f.name, f.entity, f.server_time)),
            );
            most = most.max(d.client().snapshots.len());
            now += 16.0;
        }
        assert!(d.finished());
        (
            fired,
            most,
            d.client().shed_count,
            d.client().total_snapshots(),
        )
    };
    let (all, _, none_shed, total) = play(ALL);
    let (shed, most, shed_count, total_shed) = play(40);
    assert_eq!(none_shed, 0);
    assert!(total > 2 * 40, "{total} snapshots");
    assert!(shed_count > 0 && most <= 2 * 40, "held {most}");
    assert_eq!(total_shed, total);
    assert_eq!(shed, all);
}

/// The HUD looks both up in the snapshots after the step that read them. The hit pushes along yaw 66,
/// the recorder's view until he turns to 0 in the stall; a kick is measured against the last drawn.
#[test]
fn a_stall_loses_no_kill_line_and_no_hit() {
    let (demo, _, _) = capture_demo("play-1.7-kill-target.txt");
    // A step and the HUD's update at each of `times`, until 1.7 s past the kill line, short of the
    // killcam, which clears the hit: that time, the kill lines and the last hit.
    let play = |times: &mut dyn Iterator<Item = f64>| {
        let mut d = Cod4Session::play_demo(demo.clone(), false).unwrap();
        d.keep_snapshots = 32;
        let mut hud = crate::cod4_hud::Cod4Hud::default();
        let (mut killed, mut end) = (f64::MAX, 0.0);
        for now in times.take_while(|&t| t < 600_000.0) {
            d.step(now).unwrap();
            d.scene();
            let fired = d.take_fired();
            let time = d.level.cg_time.unwrap_or(0);
            hud.update(&mut d, &fired, time, (1280.0, 960.0));
            end = now;
            if hud.kill_lines() > 0 {
                killed = killed.min(now);
            }
            if now > killed + 1700.0 {
                break;
            }
        }
        (end, hud.kill_lines(), hud.damage_kick())
    };
    let steady = || (0..).map(|i| f64::from(i) * 16.0);
    let (end, lines, hit) = play(&mut steady());
    assert_eq!(lines, 1);
    assert_ne!(hit.time, 0, "no hit");
    let mut stall = steady().take_while(|&t| t < end - 5000.0).chain([end]);
    let (_, stalled, stalled_hit) = play(&mut stall);
    assert_eq!((stalled, stalled_hit.time), (lines, hit.time));
    let of = |k: vcod_cod4::pmove::aim::DamageKick| [k.pitch, k.roll].map(f32::round);
    assert_eq!(of(hit), [4.0, -10.0], "pushed ahead and to the left");
    assert_eq!(
        of(stalled_hit),
        [11.0, 0.0],
        "pushed ahead, before the turn"
    );
}

/// Played back at 144 frames a second (cod4-demos.md 5).
#[test]
fn cod4_live_recorded_run_plays_back_smoothly() {
    use crate::play::input::Action;
    use vcod_server::cod4::{Cod4Config, Cod4Server};
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let Some(world) = crash_world() else {
        return;
    };
    let _live = live_slot();
    let mut sv = Cod4Server::new(
        Cod4Config {
            map: "mp_crash".into(),
            gametype: "war".into(),
            hostname: "vcod".into(),
            max_clients: 4,
        },
        7,
    );
    sv.set_cvar("scr_game_playerwaittime", "1");
    sv.set_cvar("scr_game_matchstarttime", "1");
    sv.load(Some(&install)).unwrap();
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_nonblocking(true).unwrap();
    let addr = sock.local_addr().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let demos = dir.path().to_path_buf();
    let clock = sim::Clock::new();
    let client = sim::spawn(&clock, move || {
        let join = MenuJoin {
            team: Some("allies".into()),
            class: Some("assault_mp,0".into()),
        };
        let mut s = Cod4Session::connect(addr, Connect::new("runner", join)).unwrap();
        s.set_world(world);
        let t0 = clk_now();
        let mut started = None;
        while since(t0) < Duration::from_secs(20) {
            let now = since(t0).as_secs_f64() * 1000.0;
            s.step(now).unwrap();
            s.take_commands();
            // The app draws a scene each frame, which predicts.
            s.scene();
            s.take_fired();
            if s.spawn().is_some() && started.is_none() {
                started = Some(now);
            }
            if let Some(at) = started {
                // A steady turn, 30 degrees a second.
                s.level.view[1] = (s.level.view[1] + 0.21).rem_euclid(360.0);
                // Back and forth, so a wall stops no run for long.
                let back = ((now - at) / 1500.0) as i32 % 2 == 1;
                s.input.key(Action::Forward, !back && now - at > 500.0);
                s.input.key(Action::Back, back);
                if now - at > 1000.0 && s.recording_status().is_none() {
                    let _ = s.start_recording(&demos, Some("run"));
                }
                if now - at > 7000.0 {
                    break;
                }
            }
            clk_sleep(Duration::from_millis(7));
        }
        s.stop_recording();
        s.disconnect();
    });
    serve(&mut sv, &sock, &clock, &client, |_, _, _| true);
    client.join().unwrap();
    let data = std::fs::read(dir.path().join("run.dm_1")).unwrap();
    // The recorder's view by his cmds' times.
    let mut reader = vcod_cod4::net::demo::DemoReader::new(data.clone());
    let mut rows = std::collections::BTreeMap::new();
    while let Ok(r) = reader.next_record() {
        if let vcod_cod4::net::demo::Record::Archive(_, a) = r {
            rows.insert(a.server_time, a.view_angles[1]);
        }
    }
    let mut d = Cod4Session::play_demo(data, false).unwrap();
    let (mut eyes, mut behind) = (Vec::new(), Vec::new());
    let mut now = 0.0;
    while !d.finished() && now < 60_000.0 {
        d.step(now).unwrap();
        d.take_commands();
        d.take_fired();
        if let Some(sc) = d.scene() {
            eyes.push((sc.eye, sc.angles[1]));
            let ps = &d.client().snapshots.last().unwrap();
            let cmd = ps.ps.word(ps_word!("commandTime")) as i32;
            let at = sc.render_time - (ps.server_time.raw() - cmd);
            if let (Some((_, now)), Some((_, then))) = (
                rows.range(..=sc.render_time).next_back(),
                rows.range(..=at).next_back(),
            ) {
                let off = |a: f32| ((a - sc.angles[1] + 540.0).rem_euclid(360.0) - 180.0).abs();
                behind.push((off(*now), off(*then)));
            }
        }
        now += 1000.0 / 144.0;
    }
    // Per frame: how far the eye went and the view turned.
    let steps: Vec<(f32, f32)> = eyes
        .windows(2)
        .map(|w| {
            let turn = (w[1].1 - w[0].1 + 540.0).rem_euclid(360.0) - 180.0;
            ((w[1].0 - w[0].0).truncate().length(), turn.abs())
        })
        .collect();
    // Frames past the recording's first second, where both run.
    let steps = &steps[steps.len().min(144)..];
    let still = |k: fn(&(f32, f32)) -> f32| {
        let mut v: Vec<f32> = steps.iter().map(k).collect();
        v.sort_by(f32::total_cmp);
        let median = v[v.len() / 2];
        let still = v.iter().filter(|&&x| x < median * 0.25).count();
        (median, still)
    };
    let (run, run_still) = still(|s| s.0);
    let (turn, turn_still) = still(|s| s.1);
    eprintln!(
        "demo run: {} frames, eye median {run:.3} still {run_still}, turn median {turn:.3} still {turn_still}",
        steps.len()
    );
    assert!(steps.len() > 500, "{} frames", steps.len());
    assert!(turn > 0.1, "the view never turned: {turn}");
    // A frame or two a second stand still at a wall or where the run turns back.
    assert!(turn_still * 20 < steps.len(), "{turn_still} still turns");
    assert!(run_still * 5 < steps.len(), "{run_still} still eyes");
    // cod4-demos.md 5: the view of the snapshots' `commandTime`, not of the drawn time.
    let mean = |k: fn(&(f32, f32)) -> f32| behind.iter().map(k).sum::<f32>() / behind.len() as f32;
    let (now, then) = (mean(|b| b.0), mean(|b| b.1));
    assert!(
        then * 2.0 < now,
        "off the view now by {now} and at the cmd's time by {then}"
    );
}
