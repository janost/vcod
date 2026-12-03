//! UO's own weapon slots at a pickup and the swap's drop, ours against
//! retail UO 1.51b's (`items/mp_carentan-dm-satchelpick-uo.txt`, coduo-diff.md
//! 12.1). `client-probes/probe_satchelpick` drives one `--probe-uo-weapon
//! direct` client's use key through `PROBE_IN` lines: an mp44 carrier takes
//! a dropped satchel and a binocular into their own slots, a held satchel
//! takes ammo only, and two swaps (off a placed kar98k and off the dropped
//! mp44 it left) leave their drop on the ground for 5 s.
//!
//! Ours runs the same gsc with one in-process client sending one cmd a
//! frame at the newest snapshot's view, as rise_ab does. The `PROBE` lines
//! are held to retail's with the times, entity numbers and weapon in hand
//! left out, but for the `drop` line, whose thrown start is not what this
//! gate measures.
//!
//! `SATCHEL_REPORT=1` prints both sides' lines. Needs `COD_DIR` at a UO
//! install; without the paks it returns early.

use crate::common;
use vcod_common::net::Msec;

use common::{Join, Queues};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use vcod_common::net::msg::{self, UserCmd};
use vcod_common::net::{NetClient, NetEvent};

const SCRIPT: &str =
    include_str!("../../gsc/tests/fixtures/semantics/client-probes/probe_satchelpick.gsc");
const RETAIL: &str = include_str!("fixtures/items/mp_carentan-dm-satchelpick-uo.txt");

/// The buttons of a `f "PROBE_IN ..."` command.
fn direct_buttons(tokens: &[String]) -> Option<u8> {
    if tokens.first().map(String::as_str) != Some("f") {
        return None;
    }
    tokens
        .get(1)?
        .strip_prefix("PROBE_IN ")?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// A `PROBE` line with its time dropped, a `trigger` line's entity number
/// and a `slots` line's weapon in hand; `None` for the lines the gate does
/// not hold.
fn key(line: &str) -> Option<String> {
    let t: Vec<&str> = line.split_whitespace().collect();
    match t.as_slice() {
        ["PROBE", "drop" | "start", ..] => None,
        ["PROBE", "trigger", _, tag, _num, rest @ ..] if !rest.is_empty() => {
            Some(format!("trigger {tag} {}", rest.join(" ")))
        }
        // The weapon in hand is the client's pick (retail's probe raised
        // what it was handed), so the slots and the satchel clip only.
        ["PROBE", "slots", _, rest @ .., _current, clip] => {
            Some(format!("slots {} {clip}", rest.join(" ")))
        }
        ["PROBE", kind, _, rest @ ..] => Some(format!("{kind} {}", rest.join(" "))),
        _ => None,
    }
}

fn ours(fs: vcod_common::pk3::Pk3Fs) -> Vec<String> {
    let p = vcod_server::server::install_protocol(&fs);
    let (mut sv, mut now) = common::Boot {
        proto: Some(p),
        script: Some(SCRIPT),
        ..common::Boot::new("mp_carentan", "probe_satchelpick")
    }
    .start(fs);
    common::run_alone(&mut sv, &mut now, common::PROBE_JOIN_MS);
    let q = Rc::new(RefCell::new(Queues::default()));
    let mut cl = NetClient::start_with_qport(common::ClientEnd(q.clone()), now, 0x2001);
    let mut join = Join::new("allies", "m1carbine_mp");
    let mut buttons = 0u8;
    let mut spawned = false;
    let mut last_cmd = i32::MIN;
    let frame = Duration::from_millis(common::FRAME_MS as u64);
    for _ in 0..2000 {
        if sv
            .script_log()
            .iter()
            .any(|l| l.contains("PROBE done") || l.contains("PROBE unsupported"))
        {
            break;
        }
        now += frame;
        let newest = cl
            .snapshots()
            .newest()
            .map(|s| (s.server_time, s.ps.clone()));
        spawned |= newest
            .as_ref()
            .is_some_and(|(_, ps)| ps.field_i32(p, "pm_type") == 0);
        match newest {
            Some((t, ps)) if spawned && t > Msec::from_raw(last_cmd) => {
                let view = ps.viewangles(p);
                let angles = std::array::from_fn(|i| {
                    let da = ps.field_i32(p, &format!("delta_angles[{i}]"));
                    ((view[i] * 65536.0 / 360.0).round() as i32 - da) & 0xffff
                });
                cl.send_cmds(&[UserCmd {
                    server_time: t.raw(),
                    angles,
                    buttons,
                    weapon: ps.field_i32(p, "weapon") as u8,
                    ..msg::NULL_USERCMD
                }]);
                last_cmd = t.raw();
            }
            _ if !spawned => {
                cl.send_frame(&UserCmd::default());
            }
            _ => {}
        }
        let pending: Vec<Vec<u8>> = q.borrow_mut().to_server.drain(..).collect();
        for pk in pending {
            sv.handle_packet(common::ADDR, &pk, now);
        }
        sv.tick(now);
        for (_, pk) in sv.take_outgoing() {
            q.borrow_mut().to_client.push_back(pk);
        }
        for e in cl.pump_at(now) {
            if let NetEvent::ServerCommand(tokens) = e {
                if let Some(b) = direct_buttons(&tokens) {
                    buttons = b;
                }
                join.on_server_command(&tokens, &mut cl, now);
            }
        }
    }
    sv.script_log()
        .iter()
        .filter_map(|l| l.find("PROBE ").map(|i| l[i..].trim_end().to_string()))
        .collect()
}

#[test]
fn a_satchel_and_a_binocular_take_their_own_slots_and_a_swap_s_drop_stays_as_on_uo() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        return;
    };
    let theirs: Vec<String> = RETAIL
        .lines()
        .filter(|l| l.starts_with("PROBE "))
        .filter_map(key)
        .collect();
    let log = ours(fs);
    let mine: Vec<String> = log.iter().filter_map(|l| key(l)).collect();
    if std::env::var_os("SATCHEL_REPORT").is_some() {
        eprintln!("retail:\n  {}", theirs.join("\n  "));
        eprintln!("ours:\n  {}", log.join("\n  "));
    }
    assert_eq!(mine, theirs, "ours:\n{}", log.join("\n"));
}
