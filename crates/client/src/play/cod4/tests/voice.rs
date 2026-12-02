//! Voice chat on a live server.

use vcod_cod4::net::conn::Cp;

use super::*;
use crate::play::cod4_menus::Join as MenuJoin;

/// Three clients on vcod-server's war with `sv_voice 1`: we (allies)
/// hold `+talk` with a tone for a microphone, through the session's
/// batch (`CL_VoiceTransmit`) out of band to the server, which relays
/// each frame to our teammate (allies) and not the enemy (axis); with
/// `voice_global 1` the enemy hears too. The teammate's talker list
/// names us, and the server stamps our `lastVoiceTime`. With the
/// system's libspeex the frames are Speex: 20 bytes at quality 3,
/// which decode back to the tone; without it the test sends fixed
/// frames (cod4-voice.md 5).
#[test]
fn cod4_live_voice_reaches_the_team_and_voice_global_the_enemy() {
    use crate::voice::{Speex, Tone, VoiceChat, VoiceFrame, VoiceInput, may_send};
    const RATE: u32 = vcod_cod4::net::voice::SAMPLE_RATE;
    use crate::play::input::Action;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use vcod_server::cod4::{Cod4Config, Cod4Server};
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    struct Steady(Tone);
    impl VoiceInput for Steady {
        fn take(&mut self) -> Vec<i16> {
            // 16 ms of 8000 Hz a frame, as the clock steps.
            self.0.samples(128)
        }
    }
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
    sv.set_cvar("sv_voice", "1");
    sv.load(Some(&install)).unwrap();
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_nonblocking(true).unwrap();
    let addr = sock.local_addr().unwrap();
    let global = Arc::new(AtomicBool::new(false));
    let stamped = Arc::new(AtomicI32::new(-1));
    let (g, st) = (global.clone(), stamped.clone());
    let clock = sim::Clock::new();
    #[derive(Debug, Default)]
    struct Seen {
        mate: Vec<(u8, Vec<u8>)>,
        enemy_before: usize,
        enemy_after: Vec<(u8, Vec<u8>)>,
        mate_listed: bool,
        sent: u64,
    }
    let client = sim::spawn(&clock, move || {
        let join = |team: &str| MenuJoin {
            team: Some(team.into()),
            class: Some("assault_mp,0".into()),
        };
        let mut t = Cod4Session::connect(addr, "talker", Cp::Bare, join("allies")).unwrap();
        let mut m = Cod4Session::connect(addr, "mate", Cp::Bare, join("allies")).unwrap();
        let mut e = Cod4Session::connect(addr, "enemy", Cp::Bare, join("axis")).unwrap();
        let speex = Speex::open(RATE);
        let real = speex.is_some();
        let mut chat = VoiceChat::with(RATE, speex, Some(Box::new(Steady(Tone::new(RATE)))));
        let mut seen = Seen::default();
        let t0 = clk_now();
        let mut talk_from = None;
        while since(t0) < Duration::from_secs(60) {
            let now = since(t0).as_secs_f64() * 1000.0;
            for c in [&mut t, &mut m, &mut e] {
                c.step(now).unwrap();
                c.take_commands();
                c.take_fired();
            }
            let all = [&t, &m, &e].iter().all(|c| c.spawn().is_some());
            if all && talk_from.is_none() {
                talk_from = Some(now);
                t.input.key(Action::Talk, true);
            }
            let (sv_voice, quality) = t.voice_settings();
            let held = t.input.held(Action::Talk);
            let f = VoiceFrame {
                sending: may_send(
                    held,
                    t.client().snapshots.last().is_some(),
                    sv_voice,
                    true,
                    25000,
                ),
                quality,
                mic: Default::default(),
                save: None,
            };
            if real {
                chat.frame(&mut t.voice, &f, None);
            } else if f.sending {
                t.voice.queue(vec![0x5a; 20]);
            }
            let mate_heard = m.voice.take_heard();
            if !mate_heard.is_empty() && m.talkers() == vec![0] {
                seen.mate_listed = true;
            }
            seen.mate.extend(mate_heard);
            let enemy_heard = e.voice.take_heard();
            if g.load(Ordering::Relaxed) {
                seen.enemy_after.extend(enemy_heard);
            } else {
                seen.enemy_before += enemy_heard.len();
            }
            match talk_from.map(|t0| now - t0) {
                Some(ms) if ms > 4000.0 => break,
                Some(ms) if ms > 2000.0 => g.store(true, Ordering::Relaxed),
                _ => {}
            }
            clk_sleep(Duration::from_millis(16));
        }
        seen.sent = chat.sent;
        for c in [&mut t, &mut m, &mut e] {
            c.disconnect();
        }
        (seen, real)
    });
    let mut set = false;
    serve(&mut sv, &sock, &clock, &client, |sv, _, _| {
        if global.load(Ordering::Relaxed) && !set {
            set = true;
            sv.set_cvar("voice_global", "1");
        }
        if let Some(t) = sv.game.level.as_ref().and_then(|l| l.last_voice_time(0)) {
            st.store(t, Ordering::Relaxed);
        }
        true
    });
    let (seen, real) = client.join().unwrap();
    assert!(
        seen.mate.len() > 50,
        "{} frames reached the mate",
        seen.mate.len()
    );
    assert!(seen.mate.iter().all(|(t, _)| *t == 0));
    assert!(seen.mate_listed, "the mate's talker list never named us");
    assert_eq!(
        seen.enemy_before, 0,
        "the enemy heard us without voice_global"
    );
    assert!(
        !seen.enemy_after.is_empty(),
        "voice_global relayed nothing to the enemy"
    );
    assert!(stamped.load(Ordering::Relaxed) > 0, "no lastVoiceTime");
    if real {
        assert!(seen.sent as usize >= seen.mate.len());
        assert!(seen.mate.iter().all(|(_, f)| f.len() == 20));
        let mut dec = Speex::open(RATE).unwrap();
        let pcm: Vec<i16> = seen.mate[20..40]
            .iter()
            .flat_map(|(_, f)| dec.decode(f))
            .collect();
        assert_eq!(pcm.len(), 20 * 160);
        let rms =
            (pcm.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / pcm.len() as f64).sqrt();
        assert!(rms > 1000.0, "the tone decoded to rms {rms}");
    }
}

/// Retail 1.7's `cod4_lnxded` (`$COD4_LNXDED_DIR`, `sv_voice 1`) under
/// `tools/cod4x_capture.sh`, this test run again inside
/// ([`talk_inside`]). Every `v` the server sent round-trips through
/// vcod's reader and writer byte for byte, and each follows a snapshot
/// to the same client (cod4-voice.md 2.1).
#[test]
#[ignore = "live: retail cod4_lnxded under tools/cod4x_capture.sh; set COD4_LNXDED_DIR and COD4_DIR, ~40 s"]
fn cod4_retail_voice_relays_the_talker_and_marks_no_snapshot_bit() {
    use vcod_common::net::voice as wire;
    if let Ok(addr) = std::env::var("COD4X_INNER_ADDR") {
        talk_inside(addr.parse().unwrap());
        return;
    }
    let dir = std::env::var("COD4_LNXDED_DIR").expect("set COD4_LNXDED_DIR");
    let bin = format!("{dir}/cod4_lnxded");
    let mut lo = std::path::PathBuf::new();
    let test =
        "play::cod4::tests::voice::cod4_retail_voice_relays_the_talker_and_marks_no_snapshot_bit";
    super::cod4x::run_bin_in_capture(&bin, test, "+set sv_voice 1", |out| {
        lo = out.join("lo.txt");
    });
    let log = std::fs::read_to_string(&lo).unwrap();
    // (ms, direction, peer, bytes)
    let lines: Vec<(f64, &str, &str, Vec<u8>)> = log
        .lines()
        .filter_map(|l| {
            let mut w = l.split(' ');
            let ms = w.next()?.parse().ok()?;
            let dir = w.next()?;
            let peer = w.next()?;
            let hex = w.next()?;
            let bytes = (0..hex.len() / 2)
                .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
                .collect();
            Some((ms, dir, peer, bytes))
        })
        .collect();
    let is_v = |d: &[u8]| d.starts_with(&[0xff, 0xff, 0xff, 0xff, b'v']);
    let mut down = 0;
    let mut up = 0;
    for (i, (ms, dir, peer, d)) in lines.iter().enumerate() {
        if !is_v(d) {
            continue;
        }
        if *dir == "c2s" {
            let (qport, frames) = wire::parse_client(&d[6..]).unwrap();
            assert_eq!(d[5], 0, "the client's v has its NUL");
            assert_eq!(&wire::client_packet(qport, &frames), d);
            up += 1;
            continue;
        }
        assert_eq!(*dir, "s2c");
        let talked = wire::parse_server(&d[6..]);
        assert_eq!(
            &wire::server_packet(&talked),
            d,
            "a retail v vcod writes otherwise"
        );
        let before = lines[..i]
            .iter()
            .rev()
            .find(|(_, dir, p, d)| *dir == "s2c" && p == peer && !d.starts_with(&[0xff; 4]))
            .expect("a v before any message");
        println!(
            "voice: s2c v to {peer} at {ms:.1}, {} frames, {:.2} ms past its message",
            talked.len(),
            ms - before.0
        );
        assert!(ms - before.0 < 5.0, "a v away from its message");
        down += 1;
    }
    println!("voice: {up} client v, {down} server v");
    assert!(up > 0 && down > 0);
}

/// The inside run: a talker and a mate on allies. The talker holds
/// `+talk` for 1.5 s and sends a numbered 20-byte frame each 20 ms. The
/// mate hears every frame in order with the talker's client number, reads
/// him talking while frames come and 300 ms past the last, and the
/// talker's entity carries the same `eFlags` talking as quiet.
fn talk_inside(addr: std::net::SocketAddr) {
    use crate::play::input::Action;
    use std::collections::BTreeSet;
    use std::time::Instant;
    let join = |team: &str| MenuJoin {
        team: Some(team.into()),
        class: Some("assault_mp,0".into()),
    };
    let mut t = Cod4Session::connect(addr, "talker", Cp::Bare, join("allies")).unwrap();
    let mut m = Cod4Session::connect(addr, "mate", Cp::Bare, join("allies")).unwrap();
    let t0 = Instant::now();
    let now = || t0.elapsed().as_secs_f64() * 1000.0;
    let step = |c: &mut Cod4Session, ms: f64| {
        c.step(ms).unwrap();
        c.take_commands();
        c.take_fired();
    };
    while t.spawn().is_none() || m.spawn().is_none() {
        assert!(t0.elapsed() < Duration::from_secs(60), "no spawn");
        let ms = now();
        step(&mut t, ms);
        step(&mut m, ms);
        std::thread::sleep(Duration::from_millis(10));
    }
    let talker = t.own_client().unwrap();
    println!(
        "voice: talker is client {talker}, mate {:?}",
        m.own_client()
    );
    let start = now() + 1000.0;
    let stop = start + 1500.0;
    let end = stop + 1500.0;
    let mut next = start;
    let mut n = 0u8;
    let mut heard: Vec<(f64, u8, Vec<u8>)> = Vec::new();
    let mut flips: Vec<(f64, bool)> = Vec::new();
    let (mut quiet_flags, mut talk_flags) = (BTreeSet::new(), BTreeSet::new());
    loop {
        let ms = now();
        if ms > end {
            break;
        }
        let talking = (start..stop).contains(&ms);
        t.input.key(Action::Talk, talking);
        while talking && next <= ms {
            t.voice.queue(vec![n; 20]);
            n += 1;
            next += 20.0;
        }
        step(&mut t, ms);
        step(&mut m, ms);
        for (who, f) in m.voice.take_heard() {
            heard.push((ms, who, f));
        }
        assert!(t.voice.take_heard().is_empty(), "the talker heard himself");
        let on = m.is_talking(talker);
        if flips.last().map(|f| f.1) != Some(on) {
            flips.push((ms, on));
        }
        if let Some(e) = m
            .client()
            .snapshots
            .last()
            .and_then(|s| s.entities.iter().find(|e| e.number() == talker))
        {
            let flags = crate::play::cod4::ent_u32(e, "lerp.eFlags");
            if heard.is_empty() {
                quiet_flags.insert(flags);
            } else if on {
                talk_flags.insert(flags);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    t.disconnect();
    m.disconnect();
    let mut at = None;
    for (ms, who, f) in &heard {
        if at != Some(*ms) {
            println!(
                "voice: mate heard at {ms:.0} from {who}, first frame {}",
                f[0]
            );
            at = Some(*ms);
        }
    }
    println!("voice: talking flips {flips:?}");
    println!("voice: talker eFlags quiet {quiet_flags:x?}, talking {talk_flags:x?}");
    assert_eq!(heard.len(), usize::from(n), "frames lost");
    for (i, (_, who, f)) in heard.iter().enumerate() {
        assert_eq!(u32::from(*who), talker);
        assert_eq!(f, &vec![i as u8; 20]);
    }
    let last = heard.last().unwrap().0;
    let off = flips.iter().rev().find(|f| !f.1).unwrap().0;
    assert!(flips.iter().any(|f| f.1));
    assert!(
        (off - last - 300.0).abs() < 20.0,
        "off {off}, last frame {last}"
    );
    assert!(!talk_flags.is_empty());
    assert_eq!(quiet_flags, talk_flags, "a talking bit in eFlags");
}
