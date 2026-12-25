//! What the stock `dm` join leaves on a client's script entity, against the
//! lines of the shipped `dm.gsc`: retail sends a client no entity for itself,
//! so no capture has these fields. What a second client sees of the first:
//! `two_clients.rs`.

use crate::common;

use common::Queues;
use std::cell::RefCell;
use std::rc::Rc;

fn cfg(map: &str) -> vcod_server::ServerConfig {
    common::cfg(map, "dm")
}

/// `spawnPlayer`'s last lines. `.sessionteam` is `"none"`: line 584 overwrites
/// the menu's answer.
const AFTER_SPAWN: &[(&str, &str, u32)] = &[
    ("sessionteam", "none", 584),
    ("statusicon", "", 598),
    ("maxhealth", "100", 599),
    ("health", "100", 600),
];

fn check(map: &str) {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };

    let fs = Rc::new(fs);
    let (mut sv, mut now) = common::Boot::on(cfg(map)).start(fs);

    let q = Rc::new(RefCell::new(Queues::default()));
    let (team, weapon) = common::captured_join(map, &cfg(map).gametype);
    let (_cl, join) = common::join(&mut sv, &q, &mut now, &team, &weapon);
    assert!(
        join.findings().is_empty(),
        "{map}: {}\n{}",
        join.summary(),
        join.findings().join("\n")
    );

    let mut diffs = Vec::new();
    for (name, want, line) in AFTER_SPAWN {
        let got = sv
            .client_field(0, name)
            .unwrap_or_else(|| panic!("{map}: client 0 has no script entity"));
        if got != *want {
            diffs.push(format!(".{name} is {got:?}, dm.gsc:{line} sets {want:?}"));
        }
    }
    // The two the menu answers wrote, which nothing after them touches:
    // `dm.gsc:267` stores the team response and `dm.gsc:349`/`354` the weapon.
    for (key, want, line) in [
        ("team", team.as_str(), 267),
        ("weapon", weapon.as_str(), 349),
    ] {
        let got = sv
            .client_pers(0, key)
            .unwrap_or_else(|| panic!("{map}: client 0 has no script entity"));
        if got != want {
            diffs.push(format!(
                ".pers[{key:?}] is {got:?}, dm.gsc:{line} stores the menu answer {want:?}"
            ));
        }
    }
    assert!(
        diffs.is_empty(),
        "{map}: {} client field(s) are not what the stock scripts set\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}

#[test]
fn the_join_leaves_the_stock_client_fields_on_mp_pavlov() {
    check("mp_pavlov");
}

/// The other nationality branch: `.pers["weapon"]` differs.
#[test]
fn the_join_leaves_the_stock_client_fields_on_mp_carentan() {
    check("mp_carentan");
}
