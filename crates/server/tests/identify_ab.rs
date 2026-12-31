//! Whom `ps.stats[3]` and `stats[4]` name, against retail's (`client-probes/probe_identify`;
//! docs/protocol-1.1.md, "Whom `stats[3]` names").

use crate::common;

use common::{Join, Queues};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use vcod_common::net::msg::{BUTTON_ADS, BUTTON_ATTACK, PsField};
use vcod_common::net::{NetClient, NetEvent};

type Named = (i32, i32);
const NOBODY: Named = (63, 0);

/// Each phase's last snapshot of the viewer (client 0) and the target (client 1), one table for
/// 1.1d, 1.5b and UO.
const RETAIL: [(&str, Named, Named); 10] = [
    ("enemy", (1, 100), (0, 100)),
    ("mate", (1, 100), (0, 100)),
    ("hurt", (1, 40), (0, 100)),
    ("over", NOBODY, (0, 100)),
    ("barrel", (1, 40), (0, 100)),
    ("none", NOBODY, NOBODY),
    ("target_none", (1, 40), NOBODY),
    ("dead", (1, 40), NOBODY),
    ("spectator", (1, 40), NOBODY),
    ("body", NOBODY, (0, 100)),
];
/// Where retail sends a player the health of one not on his team, which vcod does not.
const WITHHELD: [&str; 3] = ["enemy", "target_none", "dead"];

/// A client who picked no team, 256 units in front of a player and looking at his chest: retail's
/// words by the end of each phase, on the three wires (`client-probes/probe_identify_free`).
fn a_free_spectator_is_told(fs: Rc<vcod_common::pk3::Pk3Fs>) {
    let src = common::client_probe("probe_identify_free");
    let (sv, now) = common::Boot {
        script: Some(&src),
        ..common::Boot::new("mp_carentan", "probe_identify_free")
    }
    .start(fs);
    let mut l = common::Lobby::new(sv, now);
    l.add("allies", "m1garand_mp");
    let spectator = l.add_spectator();
    let mut seen = Vec::new();
    l.run_until_done(800, |l| {
        for p in &mut l.peers {
            p.cl.send_frame(&common::holding(&p.cl));
        }
        l.step(None);
        if l.sv.script_log().iter().any(|x| x.contains("PROBE phase")) {
            let stats = l.snap(spectator).ps.arrays.stats;
            seen.push((stats[3], stats[4]));
        }
    });
    seen.dedup();
    assert_eq!(seen, [(0, 100), (0, 40)], "a free spectator");
}

fn check(fs: Option<vcod_common::pk3::Pk3Fs>) {
    let Some(fs) = fs.map(Rc::new) else {
        return;
    };
    a_free_spectator_is_told(fs.clone());
    let src = common::client_probe("probe_identify");
    let (mut sv, mut now) = common::Boot {
        script: Some(&src),
        ..common::Boot::new("mp_carentan", "probe_identify")
    }
    .start(fs);
    let q: [Rc<RefCell<Queues>>; 3] = Default::default();
    let mut cl: [NetClient<common::ClientEnd>; 3] = std::array::from_fn(|i| {
        NetClient::start_with_qport(common::ClientEnd(q[i].clone()), now, 0x2001 + i as u16)
    });
    let mut joins = [
        Join::new("allies", "m1garand_mp"),
        Join::new("axis", "kar98k_mp"),
    ];
    let named = |c: &NetClient<common::ClientEnd>| -> (Named, i32) {
        let s = c.snapshots().newest().expect("a snapshot");
        let st = &s.ps.arrays.stats;
        ((st[3], st[4]), s.ps.get(c.protocol(), PsField::ClientNum))
    };
    let mut phase: Option<String> = None;
    let mut seen: Vec<(String, Named, Named)> = Vec::new();
    // The players' last frame, the frames a change reached the follower late, and his own words
    // once he let go beside the copy he had.
    let (mut before, mut late, mut let_go) = ([NOBODY; 2], 0, None);
    let mut copy = None;
    for i in 0..800 {
        now += Duration::from_millis(50);
        for (n, c) in cl.iter_mut().enumerate() {
            let mut cmd = common::holding(c);
            cmd.buttons = match (n, phase.as_deref()) {
                (2, Some("enemy")) => BUTTON_ATTACK,
                (2, Some("barrel")) => BUTTON_ADS,
                _ => 0,
            };
            c.send_frame(&cmd);
        }
        let [a, b, c] = &mut cl;
        let events = common::step_trio(
            &mut sv,
            (common::ADDR, &q[0], a),
            (common::ADDR_B, &q[1], b),
            (common::ADDR_C, &q[2], c),
            now,
        );
        for (n, events) in [events.0, events.1].into_iter().enumerate() {
            for e in events {
                if let NetEvent::ServerCommand(tokens) = e {
                    joins[n].on_server_command(&tokens, &mut cl[n], now);
                }
            }
        }
        let logged = sv.script_log().iter().rev();
        let new = logged
            .filter_map(|l| l.trim().strip_prefix("PROBE phase "))
            .find_map(|l| l.split_whitespace().nth(1).map(str::to_string));
        let done = sv.script_log().iter().any(|l| l.contains("PROBE done"));
        if new.is_none() {
            continue;
        }
        if new != phase || done {
            if let Some(p) = phase.take() {
                seen.push((p, before[0], before[1]));
            }
            phase = new;
        }
        if done {
            break;
        }
        let players = [named(&cl[0]).0, named(&cl[1]).0];
        let (spectators, own) = named(&cl[2]);
        if own != 2 {
            assert_eq!(
                spectators, before[own as usize],
                "the follower's copy, step {i}"
            );
            late += u32::from(before[own as usize] != players[own as usize]);
            copy = Some(spectators);
        } else if let Some(copy) = copy.take() {
            let_go = Some((spectators, copy));
        }
        before = players;
    }
    let ours = RETAIL.map(|(phase, viewer, target)| {
        let kept = !WITHHELD.contains(&phase);
        let target = if phase == "enemy" { NOBODY } else { target };
        (
            phase.to_string(),
            if kept { viewer } else { NOBODY },
            target,
        )
    });
    assert_eq!(seen, ours);
    assert!(late > 0, "nothing changed under the follower");
    // `StopFollowing` leaves him over the followed head, looking past everyone.
    let (own, copy) = let_go.expect("the spectator let go");
    assert!(own == NOBODY && copy != NOBODY, "{own:?} after {copy:?}");
}

#[test]
fn a_teammate_under_the_crosshair_is_named_like_retail_1_1() {
    check(vcod_common::testing::game_fs_11());
}

#[test]
fn a_teammate_under_the_crosshair_is_named_like_retail_1_5() {
    check(vcod_common::testing::game_fs_15());
}

#[test]
fn a_teammate_under_the_crosshair_is_named_like_retail_uo() {
    check(vcod_common::testing::uo_fs());
}
