//! UO's own weapon slots at a pickup and the swap's drop
//! (`client-probes/probe_satchelpick`, coduo-diff.md 12.1): a satchel and a
//! binocular into their own slots, ammo only for a held one, and two swaps. The
//! `PROBE` lines are held to retail's without the times, entity numbers, weapon
//! in hand and a `drop`'s thrown start.

use crate::common;

const SCRIPT: &str =
    include_str!("../../gsc/tests/fixtures/semantics/client-probes/probe_satchelpick.gsc");
const RETAIL: &str = include_str!("fixtures/items/mp_carentan-dm-satchelpick-uo.txt");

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
    let mut lobby = common::Lobby::new(sv, now);
    lobby.add("allies", "m1carbine_mp");
    lobby.run_until_done(2000, |l| {
        l.peers[0].send_snap();
        l.step(None);
    });
    lobby.log()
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
    assert_eq!(mine, theirs, "ours:\n{}", log.join("\n"));
}
