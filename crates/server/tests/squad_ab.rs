//! 1.5's `say_squad` against retail 1.5b (`client-probes/probe_squad`,
//! cod15-protocol-diff.md 13): four clients on sides and in squads, three of
//! them say, and each must get retail's `h`/`i` lines. The fixture's `!log`
//! lines are the `games_mp.log` format `game::say`'s unit tests pin.

use crate::common;

use std::time::Duration;
use vcod_common::net::protocol::PROTOCOL_V6;
use vcod_common::net::{NetEvent, Userinfo};

const PROBE: &str = "probe_squad";

/// A chat line as the probe prints it: the command letter (`i` a team
/// line) and the text, control bytes as `\xNN`.
fn escaped(letter: &str, text: &str) -> String {
    let body: String = text
        .chars()
        .map(|c| {
            if (c as u32) < 0x20 {
                format!("\\x{:02x}", c as u32)
            } else {
                c.to_string()
            }
        })
        .collect();
    format!("{letter} \"{body}\"")
}

#[test]
fn squad_says_reach_retail_s_listeners_on_15b() {
    let Some(fs) = vcod_common::testing::game_fs_15() else {
        return;
    };
    let text = include_str!("fixtures/chat/mp_carentan-squad-1.5.txt");
    let says: Vec<(usize, &str)> = text
        .lines()
        .filter_map(|l| l.strip_prefix("!say "))
        .map(|r| {
            let (n, cmd) = r.split_once(' ').unwrap();
            (n.parse().unwrap(), cmd)
        })
        .collect();
    let mut want: [Vec<String>; 4] = Default::default();
    for r in text.lines().filter_map(|l| l.strip_prefix("!chat ")) {
        let (n, line) = r.split_once(' ').unwrap();
        want[n.parse::<usize>().unwrap()].push(line.to_string());
    }

    let (sv, now) = common::Boot {
        proto: Some(&PROTOCOL_V6),
        script: Some(include_str!(
            "../../gsc/tests/fixtures/semantics/client-probes/probe_squad.gsc"
        )),
        ..common::Boot::new("mp_carentan", PROBE)
    }
    .start(fs);

    let mut l = common::Lobby::new(sv, now);
    let mut got: [Vec<String>; 4] = Default::default();
    let mut placed_at = None;
    let mut says = says.iter();
    let mut next_say = None;
    for frame in 0..800 {
        l.now += Duration::from_millis(common::FRAME_MS as u64);
        if placed_at.is_none()
            && l.sv
                .script_log()
                .iter()
                .filter(|l| l.contains("PROBE squad "))
                .count()
                == 4
        {
            placed_at = Some(l.now);
            next_say = Some(l.now + Duration::from_secs(1));
        }
        // One client more every 30 frames, so each takes its slot in turn.
        if l.peers.len() < (frame / 30 + 1).min(4) {
            let k = l.add_spectator();
            l.peers[k].cl.set_userinfo(Userinfo {
                name: "vcod".into(),
                ..Userinfo::default()
            });
        }
        // A second between says, clear of retail's 800 ms flood window.
        if next_say.is_some_and(|t| l.now >= t) {
            match says.next() {
                Some((n, cmd)) => {
                    l.peers[*n].cl.send_reliable(cmd);
                    next_say = Some(l.now + Duration::from_secs(1));
                }
                None => next_say = None,
            }
        }
        for p in &mut l.peers {
            p.cl.send_frame(&vcod_common::net::msg::NULL_USERCMD);
        }
        for (i, events) in l.step(None).into_iter().enumerate() {
            for e in events {
                if let NetEvent::Chat { text, team } = e {
                    got[i].push(escaped(if team { "i" } else { "h" }, &text));
                }
            }
        }
        if placed_at.is_some() && next_say.is_none() && frame % 20 == 0 {
            break;
        }
    }
    assert!(placed_at.is_some(), "the probe never placed four clients");
    for i in 0..4 {
        assert_eq!(got[i], want[i], "client {i}'s lines");
    }
}
