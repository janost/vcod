//! A live session's lifetime: lerps, silences, drops, shed snapshots,
//! pitch limits and the team pick.

use super::*;
use crate::play::cod4::scene::lerp_wrapped;

/// The short way round, as its angles.
#[test]
fn lean_and_move_direction_lerp_between_snapshots() {
    let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
    assert!(near(lerp_wrapped(0.25, 0.75, 0.5), 0.5));
    assert!(near(lerp_wrapped(-0.5, 0.0, 0.25), -0.375));
    assert!(near(lerp_wrapped(170.0, -170.0, 0.5), 180.0));
    assert!(near(lerp_wrapped(-45.0, 45.0, 1.0), 45.0));
}

/// 0x42f95b reads `cg.nextSnap`; the pair is drawn 1 ms past the older.
#[test]
fn interrupted_reads_the_newer_snapshot() {
    let text = std::fs::read_to_string(format!("{FIXTURES}/play-1.7-svfps40.txt")).unwrap();
    let mut s = Cod4Session::open_capture(&text).unwrap();
    let mut ms = 0.0;
    while s.client().snapshots.len() < 2 {
        ms += 1000.0 / 60.0;
        s.step(ms).unwrap();
    }
    let snaps = &s.client().snapshots;
    let now = snaps[snaps.len() - 2].server_time.raw() + 1;
    // Retail's 128th cmd back, 11 ms each.
    let oldest = now - 1397;
    for (first, command_time, want, case) in [
        (oldest, oldest, false, "it ran"),
        (oldest, oldest - 1, true, "unrun"),
        (oldest + 1, oldest - 1, false, "too few cmds"),
    ] {
        let Source::Capture { session, .. } = &mut s.source else {
            unreachable!()
        };
        for (snap, t) in session
            .client
            .snapshots
            .iter_mut()
            .rev()
            .zip([command_time, oldest - 100])
        {
            snap.ps.words[ps_word!("commandTime")] = t as u32;
        }
        s.level.cg_time = Some(now);
        s.level.first_cmd = Some(first);
        assert_eq!(s.interrupted(), want, "{case}");
    }
}

/// A frame every 4 ms makes the 128 cmds kept half a second, and retail's at its own rate 1.4 s: the
/// ping between shows nothing. `EXE_ERR_SERVER_TIMEOUT` comes after `cl_timeout`, 6 s here.
#[test]
fn cod4_live_silence_interrupts_then_times_out() {
    use crate::play::bad_link::{check_interrupted, delay};
    const TIMEOUT: Duration = Duration::from_secs(6);
    let Some((interrupted, dropped)) = live_join_ctl(|s, _, t0, tx| {
        // When the first frame with the message came, and how long after the last packet the drop.
        let frames = |s: &mut Cod4Session, ms: u64| {
            let start = clk_now();
            let mut interrupted = None;
            while since(start) < Duration::from_millis(ms) {
                s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                s.take_commands();
                s.scene();
                s.take_fired();
                if s.interrupted() {
                    interrupted.get_or_insert(since(start));
                }
                if let Some(why) = s.take_dropped() {
                    let Source::Live { last_msg, .. } = &s.source else {
                        unreachable!()
                    };
                    return (interrupted, Some((why, since(*last_msg))));
                }
                clk_sleep(Duration::from_millis(4));
            }
            (interrupted, None)
        };
        let link = |s: &mut Cod4Session, ping_ms| {
            let Source::Live { conn, .. } = &mut s.source else {
                unreachable!()
            };
            conn.sock.simulate(delay(ping_ms));
        };
        link(s, 1100.0);
        frames(s, 5000);
        assert_eq!(frames(s, 5000), (None, None), "1100 ms");
        link(s, 0.0);
        frames(s, 5000);
        s.timeout = TIMEOUT;
        tx.send(Ctl::Silence).unwrap();
        frames(s, 30_000)
    }) else {
        return;
    };
    println!("interrupted {interrupted:?}, dropped {dropped:?}");
    let ms = interrupted
        .expect("Connection Interrupted drew")
        .as_millis();
    check_interrupted("CoD4", 128, ms as i32);
    let (why, when) = dropped.expect("dropped");
    assert_eq!(why, "EXE_ERR_SERVER_TIMEOUT");
    assert!(when >= TIMEOUT, "{when:?}");
}

/// `CL_DisconnectError`: the server's `quit`, a kick.
#[test]
fn cod4_live_w_drops_with_its_reason() {
    let Some(why) = live_join_ctl(|s, _, t0, tx| {
        tx.send(Ctl::Command("w \"EXE_SERVERQUIT\"".into()))
            .unwrap();
        let sent = clk_now();
        while since(sent) < Duration::from_secs(3) {
            s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            if let Some(why) = s.take_dropped() {
                return why;
            }
            clk_sleep(Duration::from_millis(16));
        }
        String::new()
    }) else {
        return;
    };
    assert_eq!(why, "EXE_SERVERDISCONNECTREASON\u{15}EXE_SERVERQUIT");
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let text = localize_drop(&why, install.root());
    assert!(!text.contains("EXE_") && !text.contains("&&1"), "{text}");
}

#[test]
fn cod4_live_session_sheds_old_snapshots_and_plays_on() {
    use crate::console::shell::Effect;
    use crate::play::input::Action;
    // A turn of the wheel: whether the selection moved.
    let wheel = |s: &mut Cod4Session| {
        let was = s.input.weapons().0;
        s.key_effect(&Effect::Impulse(Action::NextWeapon), 0);
        s.input.weapons().0 != was
    };
    // What 100 ms of `+left` and a mouse move give the view.
    let look = |s: &mut Cod4Session| {
        s.input.key(Action::TurnLeft, true);
        let keys = s.turn_keys(100, Default::default());
        s.input.key(Action::TurnLeft, false);
        let moved = crate::play::input::MouseMove {
            turn: [1.0, 0.0],
            forward: 0,
            side: 9,
        };
        (keys, s.mouse_move(moved))
    };
    let Some((got, shed, max_len, fired_late, scenes)) = live_join(move |s, _, t0| {
        // The prematch freezes the weapon (`PMF_FROZEN` 0x800).
        let frozen = |s: &Cod4Session| {
            s.client()
                .snapshots
                .last()
                .and_then(|x| x.ps.get("pm_flags"))
                .is_some_and(|f| f & 0x800 != 0)
        };
        let (wait, mut frozen_turns) = (clk_now(), 0);
        while frozen(s) && since(wait) < Duration::from_secs(30) {
            s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            s.take_fired();
            if frozen(s) {
                assert!(!wheel(s), "a frozen player switched");
                assert_eq!(look(s), ([0.0; 2], [0.0; 2]), "a frozen player turned");
                frozen_turns += 1;
            }
            clk_sleep(Duration::from_millis(16));
        }
        assert!(frozen_turns > 0, "no prematch freeze");
        // `+left`, and the mouse under `+strafe`, in the cmd (0x462ff0, 0x4635d4).
        s.input.key(Action::Strafe, true);
        assert_eq!(s.mlook_strafe(), (false, true));
        let yaw = |s: &Cod4Session| s.level.sent_cmds.back().unwrap().angles[1];
        s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
        let was = yaw(s);
        s.input.key(Action::Strafe, false);
        let (keys, mouse) = look(s);
        assert_eq!((keys, mouse), ([0.0, 14.0], [1.0, 0.0]));
        s.turn(keys);
        s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
        let turned = yaw(s).wrapping_sub(was) as i16;
        assert!((turned - 2548).abs() <= 2, "14 degrees, {turned}");
        assert_eq!(s.level.sent_cmds.back().unwrap().right_move, 9);
        s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
        assert_eq!(s.level.sent_cmds.back().unwrap().right_move, 0, "one cmd's");
        s.keep_snapshots = 40;
        let (mut fired_late, mut scenes, mut max_len) = (0, 0, 0);
        let (mut last_time, mut stuck, mut held) = (0, 0, false);
        let start = s.client().total_snapshots();
        let t1 = clk_now();
        while since(t1) < Duration::from_secs(30) && s.client().total_snapshots() < start + 240 {
            let want = since(t1).as_millis() % 1000 < 300;
            if want != held {
                s.input.key(Action::Attack, want);
                held = want;
            }
            s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            let shed = s.client().shed_count > 0;
            fired_late += s
                .take_fired()
                .iter()
                .filter(|f| shed && f.event.is_shot())
                .count();
            max_len = max_len.max(s.client().snapshots.len());
            let scene = s.scene();
            if shed && let Some(scene) = scene {
                scenes += 1;
                // The clock still reads each new snapshot across a shed.
                assert!(scene.server_time >= last_time, "time ran back");
                stuck = if scene.server_time == last_time {
                    stuck + 1
                } else {
                    0
                };
                assert!(stuck < 60, "the drawn time stuck");
                last_time = scene.server_time;
            }
            clk_sleep(Duration::from_millis(16));
        }
        assert!(wheel(s), "the same turn switches once the freeze is over");
        let c = s.client();
        (
            c.total_snapshots() - start,
            c.shed_count,
            max_len,
            fired_late,
            scenes,
        )
    }) else {
        return;
    };
    assert!(got >= 200, "{got} snapshots");
    assert!(shed + 120 >= got, "{shed} of {got} shed");
    // Twice 40, and what a late step reads on top.
    assert!(max_len < 120, "{max_len} snapshots held");
    assert!(fired_late > 0, "no shot fired after a shed");
    assert!(scenes > 100, "{scenes} scenes");
}

/// `player_view_pitch_down` is 85. The mouse turns `cl.viewangles` on past the limit, and the
/// server's `delta_angles` pushes take the excess back.
#[test]
fn cod4_live_pitch_held_past_the_limit_stays_at_the_limit() {
    let Some(out) = live_join(|s, _, t0| {
        // (mouse degrees a frame, frames): counted in frames, as a loaded machine stretches each;
        // the drawn pitch of each.
        let phases = [(3.0f32, 125u32), (-0.5, 31), (-3.0, 156)];
        let mut drawn = vec![Vec::new(); phases.len()];
        let mut held = Vec::new();
        let mut jumps = 0;
        for (k, &(mouse, frames)) in phases.iter().enumerate() {
            if k == 1 {
                // Still until the server has run every held cmd, so that its last push has taken
                // all the excess back.
                let last = s.level.sent_cmds.back().map_or(0, |c| c.server_time);
                let run = |s: &Cod4Session| {
                    s.client()
                        .snapshots
                        .last()
                        .is_some_and(|x| x.ps.get("commandTime").unwrap_or(0) as i32 >= last)
                };
                let wait = clk_now();
                while !run(s) && since(wait) < Duration::from_secs(30) {
                    s.turn([0.0, 0.0]);
                    s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                    s.take_commands();
                    jumps += usize::from(s.take_view_jump());
                    if let Some(scene) = s.scene() {
                        held.push(scene.angles.x);
                    }
                    clk_sleep(Duration::from_millis(16));
                }
            }
            for _ in 0..frames {
                s.turn([mouse, 0.0]);
                s.step(since(t0).as_secs_f64() * 1000.0).unwrap();
                s.take_commands();
                jumps += usize::from(s.take_view_jump());
                if let Some(scene) = s.scene() {
                    drawn[k].push(scene.angles.x);
                }
                clk_sleep(Duration::from_millis(16));
            }
        }
        (drawn, held, jumps)
    }) else {
        return;
    };
    let (drawn, held, jumps) = out;
    println!(
        "pitch: {:?} frames, {jumps} jumps",
        drawn.iter().map(Vec::len).collect::<Vec<_>>()
    );
    assert!(jumps > 0, "the server never pushed the pitch");
    // Held down: once at the limit the view never leaves it.
    let at = drawn[0]
        .iter()
        .position(|&p| p >= 84.99)
        .expect("never reached 85");
    assert!(drawn[0][at..].len() > 60, "{}", drawn[0].len());
    assert!(
        drawn[0][at..].iter().all(|&p| (84.99..=85.01).contains(&p)),
        "{:?}",
        drawn[0]
    );
    assert!(
        held.iter().all(|&p| (84.99..=85.01).contains(&p)),
        "{held:?}"
    );
    // Turned back slowly: the view comes off the limit and never
    // steps back toward it.
    let back = &drawn[1];
    assert!(back.last().is_some_and(|&p| p < 84.0), "{back:?}");
    assert!(back.windows(2).all(|w| w[1] <= w[0] + 0.01), "{back:?}");
    // Held up: the same at -85.
    let up = &drawn[2];
    let at = up
        .iter()
        .position(|&p| p <= -84.99)
        .expect("never reached -85");
    assert!(up[at..].len() > 60, "{}", up.len());
    assert!(
        up[at..].iter().all(|&p| (-85.01..=-84.99).contains(&p)),
        "{up:?}"
    );
}
