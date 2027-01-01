//! Votes against 1.1d, 1.5b and UO (`fixtures/votes/`, cod11-votes.md): three
//! clients send the captures' `callvote` and `vote` commands at the same
//! seconds, and each must get the same `e` lines, `n`s and vote configstring
//! changes in the same order.

use crate::common;

use common::Join;
use std::rc::Rc;
use std::time::Duration;
use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};
use vcod_common::net::{NetEvent, NetState, Userinfo};

const NAMES: [&str; 3] = ["Able", "Baker", "Charlie"];
const PICKS: [(&str, &str); 3] = [
    ("axis", "kar98k_mp"),
    ("allies", "m1carbine_mp"),
    ("spectator", ""),
];

/// A client command, or a console line when `who` is `None`.
struct Say {
    secs: f32,
    who: Option<usize>,
    cmd: String,
}

struct Retail {
    says: Vec<Say>,
    lines: [Vec<String>; 3],
}

fn unescape(s: &str) -> String {
    s.replace("\\x14", "\u{14}").replace("\\x15", "\u{15}")
}

fn who(name: &str) -> usize {
    NAMES
        .iter()
        .position(|n| *n == name)
        .expect("a client name")
}

fn retail(fixture: &str) -> Retail {
    let path = format!(
        "{}/tests/fixtures/votes/{fixture}",
        vcod_common::manifest_dir!()
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut r = Retail {
        says: Vec::new(),
        lines: Default::default(),
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("!say ") {
            let mut it = rest.splitn(3, ' ');
            let (name, secs, cmd) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
            r.says.push(Say {
                secs: secs.parse().unwrap(),
                who: Some(who(name)),
                cmd: cmd.to_string(),
            });
        } else if let Some(rest) = line.strip_prefix("!rcon ") {
            let (secs, cmd) = rest.split_once(' ').unwrap();
            r.says.push(Say {
                secs: secs.parse().unwrap(),
                who: None,
                cmd: cmd.to_string(),
            });
        } else if let Some(rest) = line.strip_prefix("!cmd ") {
            let (name, cmd) = rest.split_once(' ').unwrap();
            r.lines[who(name)].push(unescape(cmd));
        }
    }
    r.says.sort_by(|a, b| a.secs.total_cmp(&b.secs));
    r
}

/// `order` is the connect order, which fixes the slots: retail's 1.5b run
/// put the spectator in slot 0.
fn run(fixture: &str, proto: &'static Cod1Wire, cvars: &[(&str, &str)], order: [usize; 3]) {
    let fs = if proto.transport.version == PROTOCOL_V22.transport.version {
        vcod_common::testing::uo_fs()
    } else {
        vcod_common::testing::game_fs()
    };
    let Some(fs) = fs else {
        return;
    };
    if vcod_server::server::install_protocol(&fs).transport.version != proto.transport.version {
        return;
    }
    let retail = retail(fixture);
    let fs = Rc::new(fs);
    let (sv, now) = common::Boot {
        proto: Some(proto),
        cvars,
        ..common::Boot::new("mp_carentan", "tdm")
    }
    .start(fs);

    let mut l = common::Lobby::new(sv, now);
    for name in NAMES {
        // The joins are the test's own: it resets their menus on an `n`.
        let k = l.add_spectator();
        l.peers[k].cl.set_userinfo(Userinfo {
            name: name.into(),
            ..Userinfo::default()
        });
    }
    let mut joins: [Join; 3] = std::array::from_fn(|i| Join::new(PICKS[i].0, PICKS[i].1));
    let mut got: [Vec<String>; 3] = Default::default();
    let mut joined = None;
    let mut says = retail.says.iter().peekable();
    let vote = proto.cs.vote;
    // Frames past retail's last line, for a line that only ours sends.
    let mut after = 0;
    for frame in 0..2400 {
        l.now += Duration::from_millis(common::FRAME_MS as u64);
        // Join in `order`, one client a frame, so each takes its slot.
        let live = (frame + 1).min(3);
        if let Some(start) = joined {
            let secs = l.now.duration_since(start).as_secs_f32();
            while let Some(s) = says.next_if(|s| secs >= s.secs) {
                match s.who {
                    Some(i) => l.peers[i].cl.send_reliable(&s.cmd),
                    None => l.sv.push_console(&s.cmd),
                }
            }
        }
        // Until the pair has joined, the reverse of `order`: the clients spawn in `order`
        // (`common::join_pair`). After that two votes in one frame must arrive in it.
        let mut packets: Vec<usize> = order[..live].to_vec();
        if joined.is_none() && l.peers.iter().all(|p| p.cl.state() == NetState::Active) {
            packets.reverse();
        }
        for &i in &packets {
            l.peers[i]
                .cl
                .send_frame(&vcod_common::net::msg::NULL_USERCMD);
        }
        let events = l.step(Some(&packets));
        let now = l.now;
        for (i, events) in events.into_iter().enumerate() {
            let cl = &mut l.peers[i].cl;
            for e in events {
                match e {
                    NetEvent::ServerCommand(tokens) => {
                        if tokens.first().is_some_and(|t| t == "n") {
                            joins[i].reset_menus();
                        }
                        joins[i].on_server_command(&tokens, cl, now);
                        if joined.is_none() {
                            continue;
                        }
                        match tokens.first().map(String::as_str) {
                            Some("e") => got[i].push(format!(
                                "e \"{}\"",
                                tokens.get(1).map_or("", String::as_str)
                            )),
                            Some("n") => got[i].push("n".into()),
                            _ => {}
                        }
                    }
                    NetEvent::ConfigstringChanged(cs)
                        if joined.is_some() && (vote..vote + 4).contains(&cs) =>
                    {
                        let mut v = cl.configstring(cs).to_string();
                        if cs == vote
                            && proto.transport.version == PROTOCOL_V1.transport.version
                            && !v.is_empty()
                        {
                            let t = cl.snapshots().newest().map_or(0, |s| s.server_time.raw());
                            v = format!("+{}", v.parse::<i32>().unwrap() - t);
                        }
                        got[i].push(format!("d {cs} {v}"));
                    }
                    NetEvent::Dropped(r) => panic!("{} dropped: {r}", NAMES[i]),
                    _ => {}
                }
            }
        }
        if joined.is_none() && joins[0].settled(now) && joins[1].settled(now) {
            joined = Some(now);
        }
        if says.peek().is_none() && (0..3).all(|i| got[i].len() >= retail.lines[i].len()) {
            after += 1;
            if after > 20 {
                break;
            }
        }
    }
    assert!(joined.is_some(), "{}", joins[0].summary());
    for i in 0..3 {
        assert_eq!(got[i], retail.lines[i], "{}'s lines", NAMES[i]);
    }
}

#[test]
fn votes_run_as_11d_ran_them() {
    run(
        "mp_carentan-tdm-votes.txt",
        &PROTOCOL_V1,
        &[("rconPassword", "pw")],
        [0, 1, 2],
    );
}

#[test]
fn votes_run_as_15b_ran_them() {
    run(
        "mp_carentan-tdm-votes-1.5.txt",
        &PROTOCOL_V6,
        &[
            ("g_allowVoteKick", "1"),
            ("g_allowVoteKillCam", "1"),
            ("g_allowVoteFriendlyFire", "1"),
            ("g_allowVoteDrawFriend", "1"),
            ("g_allowVoteTempBanClient", "1"),
        ],
        [2, 0, 1],
    );
}

/// UO 1.51b: 1.5b's vote kinds and lines, in its own vote slots.
#[test]
fn votes_run_as_uo_ran_them() {
    run(
        "mp_carentan-tdm-votes-uo.txt",
        &PROTOCOL_V22,
        &[
            ("g_allowVoteKick", "1"),
            ("g_allowVoteKillCam", "1"),
            ("g_allowVoteFriendlyFire", "1"),
            ("g_allowVoteDrawFriend", "1"),
            ("g_allowVoteTempBanClient", "1"),
        ],
        [0, 1, 2],
    );
}
