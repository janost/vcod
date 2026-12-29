//! Retail's mover capture (`vcod-cod2`'s `movers/toujane-slab.txt`, cod2-movement.md 23) replayed
//! through `Cod2Level`: `probe_movers.gsc` moves a brush model under, into and onto the one player,
//! an mp40 it spawned lying on top.

use std::rc::Rc;

use glam::Vec3;
use vcod_cod2::net::PlayerState2;

use crate::game::cod2::Cod2Level;
use crate::game::cod2_combat_ab::{Capture, Snap, eword, parse, word};

const CAPTURE: &str = include_str!("../../../cod2/tests/fixtures/movers/toujane-slab.txt");
const GSC: &str = include_str!("../../../cod2/tests/fixtures/movers/probe_movers.gsc");

const BASE: [&str; 3] = ["pos.trBase[0]", "pos.trBase[1]", "pos.trBase[2]"];

/// What the spawned gun's row holds as whole numbers.
const GUN: [&str; 7] = [
    "eType",
    "index",
    "eFlags",
    "clientNum",
    "groundEntityNum",
    "pos.trType",
    "pos.trTime",
];
const LIE: [&str; 3] = ["apos.trBase[0]", "apos.trBase[1]", "apos.trBase[2]"];

/// The words of the first `PROBE <what>` line.
pub(super) fn probe<'a>(cap: &'a Capture, what: &str) -> Vec<&'a str> {
    let line = cap.probes.iter().find(|p| p.starts_with(what));
    line.expect("the probe's line").split(' ').collect()
}

/// The level under gametype `name`, a frame before its thread wakes at `begun` on client `slot`'s
/// `begin`, on retail's clock.
pub(super) fn joined(
    cap: &Capture,
    (name, gsc): (&str, &str),
    slot: usize,
    begun: i32,
) -> Option<(Cod2Level, i32)> {
    let fs = Rc::new(vcod_common::testing::cod2_fs()?);
    let mut cvars = crate::cvars::Cvars::new();
    cvars.set("developer", "1");
    for (k, v) in &cap.cvars {
        cvars.set(k, v);
    }
    let script = (format!("maps/mp/gametypes/{name}"), gsc.to_string());
    let mut level = Cod2Level::load_with_script(fs, &cap.map, name, script, cvars, 0).unwrap();
    let mut now = begun % 50;
    while now < begun - 50 {
        now += 50;
        if now == begun - 100 {
            level.connect(slot, "rider");
        }
        level.run_frame(now);
    }
    level.begin(slot);
    Some((level, now))
}

/// Runs client `slot`'s cmds up to each of the capture's snapshots, `each` after its frame.
pub(super) fn replay(
    cap: &Capture,
    (level, mut now): (&mut Cod2Level, i32),
    slot: usize,
    mut each: impl FnMut(&mut Cod2Level, &Snap),
) {
    let mut done = 0;
    for snap in &cap.side.snaps {
        while now + 50 < snap.time {
            now += 50;
            level.run_frame(now);
        }
        let ct = word(&snap.ps, "commandTime") as i32;
        for cmd in &cap.side.cmds {
            if cmd.server_time > done && cmd.server_time <= ct {
                level.client_think(slot, cmd);
            }
        }
        done = done.max(ct);
        now = snap.time;
        level.run_frame(now);
        each(level, snap);
    }
    let abort = level.rt.aborts();
    assert!(abort.is_empty(), "{}", abort.join("\n"));
}

pub(super) fn vec(ps: &PlayerState2, name: &str) -> Vec3 {
    Vec3::from([0, 1, 2].map(|k| f32::from_bits(word(ps, &format!("{name}[{k}]")))))
}

#[test]
fn a_mover_takes_its_players_along_as_retails_does() {
    let cap = parse(CAPTURE);
    let begun = probe(&cap, "slab ")[2].parse().unwrap();
    let Some((mut level, now)) = joined(&cap, ("probe_movers", GSC), 0, begun) else {
        return;
    };
    let slab: u32 = probe(&cap, "slab ")[1].parse().unwrap();
    let gun: u32 = probe(&cap, "gun ")[1].parse().unwrap();
    let phase = |t: i32| {
        let p = cap.probes.iter().rev().find(|p| {
            let at = p.strip_prefix("phase ").and_then(|p| p.split(' ').nth(1));
            at.is_some_and(|at| at.parse::<i32>().unwrap() <= t)
        });
        p.map_or("spawn", |p| p.split(' ').nth(1).unwrap())
    };
    let (mut bad, mut worst, mut seen) = (Vec::new(), 0f32, Vec::new());
    replay(&cap, (&mut level, now), 0, |level, snap| {
        let ours = level.wire_playerstate(0, 0).unwrap();
        let name = phase(snap.time);
        if !seen.contains(&name) {
            seen.push(name);
        }
        let mut check = |what: &str, a: String, r: String| {
            if a != r {
                bad.push(format!("{name} {}: {what} ours {a} retail {r}", snap.time));
            }
        };
        let off = vec(&ours, "origin") - vec(&snap.ps, "origin");
        worst = worst.max(off.length());
        if off.length() > 0.001 {
            let at = |ps| format!("{}", vec(ps, "origin"));
            check("origin", at(&ours), at(&snap.ps));
        }
        for w in ["groundEntityNum", "delta_angles[1]", "pm_type"] {
            let on = |ps| format!("{}", word(ps, w) & 0xffff);
            check(w, on(&ours), on(&snap.ps));
        }
        let ents = level
            .rt
            .packet_entities(vcod_cod2::net::PROTOCOL_118.as_cod1_shim());
        let mine = ents
            .get(&slab)
            .and_then(crate::game::cod2_wire::to_cod2_entity);
        let (a, r) = (mine.expect("our slab"), &snap.ents[&slab]);
        for w in ["pos.trType", "pos.trTime", "apos.trType", "apos.trTime"] {
            let on = |e| format!("{}", eword(e, w) as i32);
            check(w, on(&a.f), on(r));
        }
        let at = |e, words: [&str; 3]| Vec3::from(words.map(|w| f32::from_bits(eword(e, w))));
        if at(&a.f, BASE).distance(at(r, BASE)) > 0.001 {
            check(
                "slab",
                format!("{}", at(&a.f, BASE)),
                format!("{}", at(r, BASE)),
            );
        }
        let ours = (level.rt.host.ents.iter_inuse()).find(|(_, e)| e.item.is_some());
        let ours = ours.and_then(|(id, _)| ents.get(&id.0));
        let ours = ours.and_then(crate::game::cod2_wire::to_cod2_entity);
        let (a, r) = (ours.expect("our gun"), &snap.ents[&gun]);
        for w in GUN {
            let on = |e| format!("{}", eword(e, w) as i32);
            check(w, on(&a.f), on(r));
        }
        for words in [BASE, LIE] {
            if at(&a.f, words).distance(at(r, words)) > 0.001 {
                let on = |e| format!("{}", at(e, words));
                check(words[0], on(&a.f), on(r));
            }
        }
    });
    eprintln!("{seen:?}, worst origin {worst}");
    let shown = bad[..bad.len().min(40)].join("\n");
    assert!(bad.is_empty(), "{} off:\n{shown}", bad.len());
}
