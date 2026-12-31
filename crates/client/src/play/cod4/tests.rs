//! The replay gate: the committed captures through the session's frame path at 60 frames a second
//! of the capture's clock.

use super::*;
use glam::Vec3;
use std::collections::BTreeMap;

use super::scene::crosshair_scan;

use super::live::*;
use crate::harness::*;
use vcod_cod4::net::delta::{PlayerState, word_at};
use vcod_cod4::net::fields::CLIENT_STATE;
use vcod_cod4::{es_word, ps_word};
use vcod_common::net::Msec;

mod bad_link;
mod hud_menus;

mod capture;
mod capture_bodies;
mod capture_bullets;
mod capture_view;
mod cod4x;
mod demo;
mod join;
mod live_hud;
mod live_play;
mod live_rounds;
mod live_session;
mod live_spectate;
mod live_streaks;
mod live_view;
mod ragdoll;
mod voice;
mod www;

#[test]
fn a_command_past_the_reliable_ring_drops_the_session() {
    use vcod_cod4::net::parse::{Gamestate, SVC_EOF, SVC_SERVERCOMMAND};
    use vcod_common::net::codec::MsgWriter;
    let huff = vcod_cod4::net::huffman::Huffman::new();
    let gs = Gamestate {
        server_command_sequence: 3,
        ..Default::default()
    };
    let opening = vcod_cod4::net::demo::gamestate_message(&huff, 0, 3, &gs);
    let mut demo = vec![0];
    demo.extend(1i32.to_le_bytes());
    demo.extend((opening.len() as i32).to_le_bytes());
    demo.extend(&opening);
    let mut s = Cod4Session::play_demo(demo, false).unwrap();
    let command = |seq: i32| {
        let mut w = MsgWriter::new();
        w.write_byte(SVC_SERVERCOMMAND);
        w.write_long(seq);
        w.write_string_bytes(b"x");
        w.write_byte(SVC_EOF);
        huff.compress(&w.into_ops())
    };
    let feed = |s: &mut Cod4Session, seq: i32| {
        let Source::Demo(d) = &mut s.source else {
            unreachable!()
        };
        d.client.parse(2, &command(seq)).unwrap();
        s.queue_commands()
    };
    assert_eq!(feed(&mut s, 4), [b"x".to_vec()]);
    assert!(s.take_dropped().is_none());
    assert!(feed(&mut s, i32::MAX).is_empty());
    assert_eq!(
        s.take_dropped().as_deref(),
        Some("EXE_ERR_RELIABLE_CYCLED_OUT")
    );
}

/// A live session on a server that answers the connect and nothing after it.
fn silent_session(challenge: &str) -> (Cod4Session, std::net::UdpSocket) {
    use vcod_cod4::net::conn::{Conn, Join};
    let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    server
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let addr = server.local_addr().unwrap();
    let conn = std::thread::scope(|s| {
        let join = s.spawn(|| Conn::join(addr, Join::default()));
        let mut buf = [0u8; 2048];
        while !join.is_finished() {
            let Ok((n, from)) = server.recv_from(&mut buf) else {
                continue;
            };
            let answer = match buf[..n].get(4..).unwrap_or_default() {
                b if b.starts_with(b"getchallenge") => challenge,
                b if b.starts_with(b"connect") => "connectResponse ",
                b if b.starts_with(b"stats") => "statResponse 0",
                _ => continue,
            };
            let answer = [&[0xff; 4], answer.as_bytes()].concat();
            server.send_to(&answer, from).unwrap();
        }
        join.join().unwrap().unwrap()
    });
    let s = Cod4Session::new(Source::Live {
        conn: Box::new(conn),
        last_msg: clock_now(),
    });
    (s, server)
}

/// The demo reader takes 1.7's form alone.
#[test]
fn record_on_a_cod4x_server_refuses_and_makes_no_file() {
    let dir = tempfile::tempdir().unwrap();
    for (challenge, why) in [
        ("challengeResponse 1", "You must be in level to record."),
        (
            "challengeResponse 1 1 0 xproto 18",
            "Demos cannot be recorded on a CoD4x server.",
        ),
    ] {
        let (mut s, _server) = silent_session(challenge);
        assert_eq!(s.start_recording(dir.path(), None), Err(why.into()));
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_connection_that_cannot_go_on_ends_the_session_with_its_reason() {
    let (mut s, _server) = silent_session("challengeResponse 1");
    // `CL_AddReliableCommand` compares with more than 0x80 (cod4-handshake.md 4).
    for _ in 0..129 {
        s.command("say x");
    }
    s.step(0.0).unwrap();
    assert_eq!(s.take_dropped(), None, "the ring is not over-full yet");
    s.command("say x");
    s.step(16.0).unwrap();
    let why = s.take_dropped();
    assert_eq!(why.as_deref(), Some("EXE_ERR_CLIENT_CMD_OVERFLOW"));

    let (mut s, _server) = silent_session("challengeResponse 1");
    let Source::Live { conn, .. } = &mut s.source else {
        unreachable!()
    };
    conn.client.gamestate = Some(Default::default());
    let e = s.step(2000.0).expect_err("a gamestate without sv_serverid");
    s.fail(&e);
    let unread = JoinError::BadData(String::new()).to_string();
    assert_eq!(s.take_dropped(), Some(unread));
}

#[test]
fn the_crosshair_scan_names_the_client_it_meets() {
    struct Hits(u32);
    impl vcod_cod4::pmove::PmWorld for Hits {
        fn trace(&self, start: Vec3, end: Vec3, _: Vec3, _: Vec3, pass: u32, mask: u32) -> pm::Tr {
            assert_eq!((pass, mask), (2, 0x280_3001));
            // straight ahead along +x, 8192 out
            assert!((end - start - Vec3::X * 8192.0).length() < 0.01);
            pm::Tr {
                entity_num: self.0,
                ..Default::default()
            }
        }
    }
    let team = |n: u32| match n {
        2 | 7 => 1,
        _ => 2,
    };
    let at = |_| Some(Vec3::new(300.0, 0.0, 60.0));
    let eye = Vec3::new(0.0, 0.0, 60.0);
    let scan = |hit, own| crosshair_scan(&Hits(hit), eye, Vec3::ZERO, own, team, at);
    let enemy = scan(9, 2).unwrap();
    assert_eq!((enemy.client, enemy.friendly), (9, Some(false)));
    assert_eq!(enemy.dist_sq, 90_000.0);
    assert_eq!(scan(7, 2).unwrap().friendly, Some(true));
    assert_eq!(scan(1022, 2), None);
    assert_eq!(scan(64, 2), None);
    let spectating = |n: u32| if n == 2 { 3 } else { 1 };
    let s = crosshair_scan(&Hits(9), eye, Vec3::ZERO, 2, spectating, at).unwrap();
    assert_eq!(s.friendly, None);
}

static FIXTURES: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../cod4/tests/fixtures/net");

/// What the events of a capture play (`cod4_audio`, `cod4_fx`).
#[derive(Default, Debug)]
struct AvCounts {
    /// Cues by alias, and the aliases no zone holds.
    sounds: BTreeMap<String, usize>,
    sounds_missing: std::collections::BTreeSet<String>,
    /// Effects by name, and the names no zone holds.
    effects: BTreeMap<String, usize>,
    effects_missing: std::collections::BTreeSet<String>,
    quakes: Vec<crate::play::quake::Quake>,
}

/// An index past the map's lights writes none.
#[test]
fn a_light_entity_lerps_its_light_between_snapshots() {
    use vcod_cod4::light_entity::{ET_PRIMARY_LIGHT, LightState};
    use vcod_cod4::map::PrimaryLight;
    use vcod_cod4::net::parse::Snapshot;
    let base = PrimaryLight {
        kind: vcod_cod4::primarylight::SPOT,
        can_shadow: false,
        exponent: 2,
        color: [1.0; 3],
        dir: [0.0, 0.0, -1.0],
        origin: [0.0, 0.0, 100.0],
        radius: 200.0,
        cos_half_fov_outer: 0.5,
        cos_half_fov_inner: 0.9,
        cos_half_fov_expanded: 0.45,
        rotation_limit: 1.0,
        translation_limit: 0.0,
        def: None,
    };
    let lights = [base.clone(), base];
    let set = |e: &mut EntityState, name: &str, v: u32| {
        let f = EntityState::table(ET_PRIMARY_LIGHT)
            .iter()
            .find(|f| f.name == name)
            .unwrap();
        e.0[f.word()] = v;
    };
    let ent = |number, index, colour: [u8; 3], eflags| {
        let st = LightState {
            colour,
            exponent: 2,
            intensity: 1.0,
            radius: 200.0,
            cos_half_fov_outer: 0.5,
            cos_half_fov_inner: 0.9,
        };
        let mut e = EntityState::default();
        e.0[0] = number;
        e.0[1] = ET_PRIMARY_LIGHT;
        set(&mut e, "index", index);
        set(&mut e, "lerp.eFlags", eflags);
        for (k, w) in st.words().into_iter().enumerate() {
            set(&mut e, &format!("lerp.u.anonymous.data[{k}]"), w);
        }
        e
    };
    let snap = |entities| Snapshot {
        message_num: 0,
        server_time: Msec::from_raw(0),
        delta_num: 0,
        base: None,
        snap_flags: 0,
        ps: Default::default(),
        entities,
        clients: Vec::new(),
        wire: Default::default(),
    };
    let old = snap(vec![ent(5, 1, [255, 0, 0], 0), ent(6, 0, [255, 0, 0], 0)]);
    let new = snap(vec![
        ent(5, 1, [0, 0, 255], 0),
        ent(6, 0, [0, 0, 255], EF_TELEPORT),
        ent(7, 0, [0, 255, 0], 0),
        ent(8, 2, [0, 255, 0], 0),
    ]);
    let got: Vec<(u8, [f32; 3])> = super::scene::light_slots(&lights, &old, &new, 0.5, 0)
        .into_iter()
        .map(|(i, s)| (i, s.colour))
        .collect();
    assert_eq!(
        got,
        [
            (1, [0.5, 0.0, 0.5]),
            (0, [0.0, 0.0, 1.0]),
            (0, [0.0, 1.0, 0.0])
        ]
    );
}

/// Each fired event's cues and effects, counted as `cod4_client` plays them.
fn replay_av(name: &str) -> Option<AvCounts> {
    let install = vcod_cod4::testing::cod4_install()?;
    let ((mut sounds, mut effects), _) =
        crate::cod4_fly::load_av(install.home(), "mp_crash").unwrap();
    let text = std::fs::read_to_string(format!("{FIXTURES}/{name}")).unwrap();
    let mut s = Cod4Session::open_capture(&text).unwrap();
    let mut n = AvCounts::default();
    let mut ms = 0.0;
    while !s.finished() {
        ms += 1000.0 / 60.0;
        s.step(ms).unwrap();
        let fired = s.take_fired();
        let Some(gs) = s.gamestate() else { continue };
        let weapons = weapon_list(gs);
        let cs = |k: u16| gs.text(k);
        for f in &fired {
            for c in sounds.cues(f, &weapons, &cs) {
                *n.sounds.entry(c.alias).or_default() += 1;
            }
            for p in effects.plays(f, &weapons, &cs, &HashMap::new(), None) {
                *n.effects.entry(p.key).or_default() += 1;
            }
            n.quakes.extend(crate::cod4_fx::earthquake(f));
        }
    }
    n.sounds_missing = sounds.missing.iter().cloned().collect();
    n.effects_missing = effects.missing.iter().cloned().collect();
    assert_eq!(sounds.started, n.sounds.values().sum::<usize>());
    assert_eq!(effects.spawned, n.effects.values().sum::<usize>());
    println!("{name}: {n:#?}");
    println!("element types left out: {:?}", effects.gaps);
    Some(n)
}

/// Per shot the hit's distance and surface, the impacts by name, the
/// whizbys.
type Bullets = (Vec<(f32, u32)>, BTreeMap<String, usize>, usize);

fn first_bullet(
    f: &Fired,
    weapons: &[String],
    defs: &HashMap<String, crate::cod4_audio::WeaponAv>,
    tags: &HashMap<u32, crate::play::cod4_players::WeaponTags>,
    own: Option<&crate::cod4_fx::OwnView>,
    clip: &vcod_cod4::collision::ClipMap,
    solids: &[Solid],
) -> Option<crate::cod4_fx::BulletHit> {
    let world = crate::cod4_fx::ShotWorld { clip, solids };
    crate::cod4_fx::client_bullets(f, weapons, defs, tags, own, world)
        .into_iter()
        .next()
}
