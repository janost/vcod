//! Retail's pickups (`vcod-cod2`'s `pickup/*.txt`) replayed through `Cod2Level`: the use-key weapon
//! swap (cod2-combat.md 6.3), a kar98k in hand, a thompson in the other slot, an mp40 hanging ahead,
//! and what a still man takes by touch: a grenade, rounds and the health items (6.3.3).

use std::rc::Rc;

use glam::Vec3;
use vcod_cod2::net::delta::ENTITY_FIELDS;
use vcod_cod2::net::{PlayerState2, UserCmd2};
use vcod_cod2::pmove::PlayerState;

use crate::game::cod2::Cod2Level;
use crate::game::cod2_replay::{Capture, eword, load_probe, parse, word};

const SWAP: &str = include_str!("../../../cod2/tests/fixtures/pickup/carentan-swap.txt");
/// The items a still client takes by touch, each run's gametype, script and capture.
const TOUCHED: [(&str, &str, &str); 2] = [
    (
        "probe_health",
        include_str!("../../../cod2/tests/fixtures/pickup/probe_health.gsc"),
        include_str!("../../../cod2/tests/fixtures/pickup/toujane-health.txt"),
    ),
    (
        "probe_takes",
        include_str!("../../../cod2/tests/fixtures/pickup/probe_takes.gsc"),
        include_str!("../../../cod2/tests/fixtures/pickup/toujane-takes.txt"),
    ),
];
const GSC: &str = include_str!("../../../cod2/tests/fixtures/pickup/probe_pickup.gsc");
/// Retail's mp40 item, and the kar98k the swap dropped.
const ITEM: u32 = 298;
const DROPPED: u32 = 299;

fn i(ps: &PlayerState2, n: &str) -> i32 {
    word(ps, n) as i32
}

/// Where retail's mp40 hangs.
fn item_at(c: &Capture) -> Vec3 {
    let item = &c.side.snaps[0].ents[&ITEM];
    let base = [0, 1, 2].map(|k| f32::from_bits(eword(item, &format!("pos.trBase[{k}]"))));
    Vec3::from(base)
}

/// The words compared each snapshot.
const WORDS: &[&str] = &[
    "weapon",
    "weaponstate",
    "weapons[0]",
    "weaponslots[0]",
    "eventSequence",
    "events[0]",
    "eventParms[0]",
    "events[1]",
];

/// The replay's diffs, one line per mismatching word and snapshot, the
/// server commands ours sent with the frame they went out on, and where
/// the dropped kar98k lay.
type Replayed = (Vec<String>, Vec<(i32, String)>, Option<Vec3>);

fn replay() -> Option<Replayed> {
    let fs = vcod_common::testing::cod2_fs()?;
    let c = parse(SWAP);
    let first = &c.side.snaps[0];
    let mut level = load_probe(
        Rc::new(fs),
        "mp_carentan",
        "probe_pickup",
        GSC,
        &c.cvars,
        first.time - 2000,
    );
    let names: Vec<String> = (1..=6)
        .map(|k| level.rt.host.weapon_name(k).unwrap_or_default())
        .collect();
    assert_eq!(
        names[3..],
        ["kar98k_mp", "thompson_mp", "mp40_mp"],
        "retail's weapon order"
    );
    level.connect(0, "vcodmoves");
    let mut now = first.time - 1950;
    level.run_frame(now);
    level.begin(0);
    while now < first.time {
        now += 50;
        level.run_frame(now);
    }
    let at = item_at(&c);
    let gun = (level.rt.host.ents.iter_inuse()).find(|(_, e)| e.item.is_some());
    let gun = gun.expect("the script's mp40 is an item").0;
    let ours = Vec3::from(level.rt.entity_origin_of(gun).unwrap());
    assert!(
        ours.distance(at) < 0.01,
        "the mp40 hangs at {ours}, not {at}"
    );
    let p = level.players[0].as_mut().unwrap();
    p.ps = PlayerState::from_wire(&first.ps);
    let ct = first.ps.f[0] as i32;
    let cmds = &c.side.cmds;
    let mut ci = cmds.iter().take_while(|k| k.server_time <= ct).count();
    p.oldcmd = UserCmd2 {
        server_time: ct,
        buttons: 0,
        ..cmds[ci]
    };
    level.run_frame(first.time);
    let mut diffs = Vec::new();
    let mut sent = Vec::new();
    let mut dropped_at = None;
    let seq0 = (
        i(&first.ps, "eventSequence"),
        level.wire_playerstate(0, 0).map(|w| i(&w, "eventSequence")),
    );
    for snap in &c.side.snaps[1..] {
        let ct = snap.ps.f[0] as i32;
        while now + 50 < snap.time {
            now += 50;
            level.run_frame(now);
        }
        while ci < cmds.len() && cmds[ci].server_time <= ct {
            level.client_think(0, &cmds[ci]);
            ci += 1;
        }
        now = snap.time;
        level.run_frame(now);
        for (_, text) in level.rt.host.client_commands.take() {
            sent.push((now, text));
        }
        let ours = level.wire_playerstate(0, 0).unwrap();
        let retail = &snap.ps;
        for &n in WORDS {
            let (mut a, mut r) = (i(&ours, n), i(retail, n));
            if n == "eventSequence" {
                // Our ring counts from its own start.
                a -= seq0.1.unwrap_or(0);
                r -= seq0.0;
            }
            if n.starts_with("events") && a == 0 && r == 0 {
                (a, r) = (0, 0);
            }
            if a != r {
                diffs.push(format!("{} {n}: ours {a:x} retail {r:x}", snap.time));
            }
        }
        // The weapon's anim, its restart toggle aside.
        let anim = |ps: &PlayerState2| i(ps, "weapAnim") & !0x200;
        if anim(&ours) != anim(retail) {
            diffs.push(format!(
                "{} weapAnim: ours {:x} retail {:x}",
                snap.time,
                i(&ours, "weapAnim"),
                i(retail, "weapAnim")
            ));
        }
        // The mp40's reserve is a `rand()` draw between `dropAmmoMin` and `dropAmmoMax`, which no
        // replay repeats.
        for w in ["kar98k_mp", "mp40_mp"] {
            let k = level.rt.host.weapon_index(w).unwrap();
            let d = level.rt.host.weapons.get(k).unwrap();
            let (ca, aa) = (d.clip_index, d.ammo_index);
            let reserve = |ps: &PlayerState2| if w == "mp40_mp" { 0 } else { ps.ammo[aa] };
            let ours_r = (ours.ammoclip[ca], reserve(&ours));
            let retail_r = (retail.ammoclip[ca], reserve(retail));
            if ours_r != retail_r {
                diffs.push(format!(
                    "{} {w} rounds: ours {ours_r:?} retail {retail_r:?}",
                    snap.time
                ));
            }
        }
        if snap.ents.contains_key(&DROPPED) && dropped_at.is_none() {
            let kar = level.rt.host.weapon_index("kar98k_mp").unwrap() as u8;
            let id = level
                .rt
                .host
                .ents
                .iter_inuse()
                .filter_map(|(id, e)| Some((id, e.item?)))
                .find(|(_, s)| s.index == kar && !s.taken)
                .map(|(id, _)| id);
            dropped_at = id.map(|id| Vec3::from(level.rt.entity_origin_of(id).unwrap()));
        }
    }
    assert!(
        level.rt.host.ents.get(gun).is_none(),
        "a taken mp40 is freed"
    );
    Some((diffs, sent, dropped_at))
}

#[test]
fn retail_use_key_swap_replays_on_the_cod2_server() {
    let Some((diffs, sent, dropped_at)) = replay() else {
        return;
    };
    let c = parse(SWAP);
    let texts = |sent: &[(i32, String)]| sent.iter().map(|k| k.1.clone()).collect::<Vec<_>>();
    let retail = texts(&c.commands);
    assert_eq!(retail[2..], ["a 6", "I \"1\""]);
    assert_eq!(texts(&sent), retail, "the swap selects the new weapon");
    let at = item_at(&c);
    let dropped = dropped_at.expect("the kar98k was dropped");
    assert!(dropped.distance(at) < 1.0, "{dropped} vs {at}");
    assert!(
        diffs.is_empty(),
        "{} diffs:\n{}",
        diffs.len(),
        diffs.join("\n")
    );
}

/// What a frame shows of a take: health and max health, the last event with its parm, the items by
/// row, the server commands, the hands and the rounds.
type Shown = (
    [i32; 2],
    [i32; 2],
    Vec<i32>,
    Vec<String>,
    [i32; 5],
    [Vec<i32>; 2],
);

const HANDS: [&str; 5] = [
    "weapon",
    "weapons[0]",
    "weaponslots[0]",
    "offHandIndex",
    "cursorHint",
];

fn shown<'a>(
    ps: &PlayerState2,
    ents: impl Iterator<Item = &'a [u32; ENTITY_FIELDS]>,
    commands: Vec<String>,
) -> Shown {
    let last = (i(ps, "eventSequence") - 1) & 3;
    let event = ["events", "eventParms"].map(|n| i(ps, &format!("{n}[{last}]")));
    let items = ents
        .filter(|e| eword(e, "eType") as i32 == vcod_cod2::net::events::ET_ITEM)
        .map(|e| eword(e, "index") as i32)
        .collect();
    (
        [ps.stats[0], ps.stats[2]],
        event,
        items,
        commands,
        HANDS.map(|n| i(ps, n)),
        [ps.ammo.to_vec(), ps.ammoclip.to_vec()],
    )
}

/// A game log line without its clock: the script's own, or the server's for a weapon taken.
fn logged(line: &str) -> Option<String> {
    let at = line.find("PROBE ").or_else(|| line.find("Weapon;"))?;
    Some(line[at..].trim_end().to_string())
}

/// The runs of equal frames as one, and the log.
fn steps(mut frames: Vec<Shown>, log: Vec<String>) -> (Vec<Shown>, Vec<String>) {
    frames.dedup();
    (frames, log)
}

#[test]
fn retail_touched_items_replay_on_the_cod2_server() {
    for (gametype, gsc, capture) in TOUCHED {
        let level = super::cod2_scriptmodel_ab::level("mp_toujane", gametype, gsc);
        let Some(level) = level else {
            return;
        };
        touched_replays(level, gametype, capture);
    }
}

fn touched_replays(mut level: Cod2Level, gametype: &str, capture: &str) {
    let c = parse(capture);
    let sent = |t| {
        c.commands
            .iter()
            .filter(move |k| k.0 == t)
            .map(|k| k.1.clone())
    };
    let retail = steps(
        (c.side.snaps.iter())
            .map(|s| shown(&s.ps, s.ents.values(), sent(s.time).collect()))
            .collect(),
        capture.lines().filter_map(logged).collect(),
    );
    for (k, v) in [("x", "-299"), ("y", "997"), ("z", "43"), ("yaw", "90")] {
        level.rt.host.cvars.set(&format!("probe_{k}"), v);
    }
    let start = c.side.snaps[0].time;
    level.connect(0, "vcodmoves");
    level.run_frame(start - 50);
    level.begin(0);
    let mut cmds = c.side.cmds.iter().peekable();
    let mut frames = Vec::new();
    for now in (start..=c.side.snaps.last().unwrap().time).step_by(50) {
        while let Some(cmd) = cmds.next_if(|k| k.server_time <= now) {
            level.client_think(0, cmd);
        }
        level.run_frame(now);
        let commands = level.rt.host.client_commands.take();
        let ps = level.wire_playerstate(0, 0).unwrap();
        let ents: Vec<_> = (level.world_entities(now).into_values())
            .filter_map(|(e, _)| crate::game::cod2_wire::to_cod2_entity(&e))
            .collect();
        frames.push(shown(
            &ps,
            ents.iter().map(|e| &e.f),
            commands.into_iter().map(|k| k.1).collect(),
        ));
    }
    let log = (level.rt.host.game_log.iter())
        .filter_map(|(_, l)| logged(l))
        .collect();
    let ours = steps(frames, log);
    assert_eq!(ours.1, retail.1, "{gametype}");
    assert_eq!(ours.0, retail.0, "{gametype}");
}
