//! Retail's pickups (`vcod-cod2`'s `pickup/*.txt`) replayed through `Cod2Level`: the use-key weapon
//! swap (cod2-combat.md 6.3), a kar98k in hand, a thompson in the other slot, an mp40 hanging ahead,
//! and what a still man takes by touch: a grenade, rounds and the health items (6.3.3).

use std::collections::BTreeMap;
use std::rc::Rc;

use glam::Vec3;
use vcod_cod2::net::delta::field_index;
use vcod_cod2::net::fields::{ENTITY_STATE_FIELDS, PLAYER_STATE_FIELDS};
use vcod_cod2::net::{EntityState2, PlayerState2, UserCmd2};
use vcod_cod2::pmove::PlayerState;

use crate::game::cod2::Cod2Level;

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

struct Snap {
    time: i32,
    ps: PlayerState2,
    ents: BTreeMap<u32, EntityState2>,
}

struct Capture {
    cmds: Vec<UserCmd2>,
    snaps: Vec<Snap>,
    /// Server commands, with their packet's snapshot's time.
    commands: Vec<(i32, String)>,
}

fn parse(text: &str) -> Capture {
    let mut c = Capture {
        cmds: Vec::new(),
        snaps: Vec::new(),
        commands: Vec::new(),
    };
    let mut ps = PlayerState2::default();
    let mut ents: BTreeMap<u32, EntityState2> = BTreeMap::new();
    let fields = |e: &mut EntityState2, kv: std::str::SplitWhitespace| {
        for kv in kv {
            let (k, v) = kv.split_once('=').unwrap();
            e.f[field_index(&ENTITY_STATE_FIELDS, k)] = u32::from_str_radix(v, 16).unwrap();
        }
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# cmd ") {
            let (t, text) = rest.split_once(' ').unwrap();
            c.commands.push((t.parse().unwrap(), text.to_string()));
            continue;
        }
        let mut w = line.split_whitespace();
        match w.next() {
            Some("c") => {
                let n: Vec<i64> = w
                    .enumerate()
                    .map(|(k, t)| {
                        if k == 1 {
                            i64::from_str_radix(t, 16).unwrap()
                        } else {
                            t.parse().unwrap()
                        }
                    })
                    .collect();
                c.cmds.push(UserCmd2 {
                    server_time: n[0] as i32,
                    buttons: n[1] as i32,
                    weapon: n[2] as u8,
                    off_hand_index: n[3] as u8,
                    angles: [n[4] as i32, n[5] as i32, n[6] as i32],
                    forward_move: n[7] as i8,
                    right_move: n[8] as i8,
                });
            }
            Some("s") => {
                let time = w.nth(1).unwrap().parse().unwrap();
                for kv in w {
                    let (k, v) = kv.split_once('=').unwrap();
                    let v = u32::from_str_radix(v, 16).unwrap();
                    let at = |k: &str| k[2..k.len() - 1].parse::<usize>().unwrap();
                    match &k[..2] {
                        "S[" => ps.stats[at(k)] = v as i32,
                        "A[" => ps.ammo[at(k)] = v as i32,
                        "C[" => ps.ammoclip[at(k)] = v as i32,
                        _ => ps.f[field_index(&PLAYER_STATE_FIELDS, k)] = v,
                    }
                }
                c.snaps.push(Snap {
                    time,
                    ps: ps.clone(),
                    ents: ents.clone(),
                });
            }
            Some(kind @ ("e" | "e-")) => {
                let n = w.next().unwrap().parse().unwrap();
                if kind == "e" {
                    fields(ents.entry(n).or_insert(EntityState2::null(n)), w);
                } else {
                    ents.remove(&n);
                }
                c.snaps.last_mut().unwrap().ents = ents.clone();
            }
            _ => {}
        }
    }
    c
}

fn i(ps: &PlayerState2, n: &str) -> i32 {
    ps.f[field_index(&PLAYER_STATE_FIELDS, n)] as i32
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
    let first = &c.snaps[0];
    let mut cvars = crate::cvars::Cvars::new();
    for (k, v) in [
        ("probe_x", "1718"),
        ("probe_y", "1824"),
        ("probe_z", "5"),
        ("developer", "1"),
    ] {
        cvars.set(k, v);
    }
    let mut level = Cod2Level::load_with_script(
        Rc::new(fs),
        "mp_carentan",
        "probe_pickup",
        (
            "maps/mp/gametypes/probe_pickup".to_string(),
            GSC.to_string(),
        ),
        cvars,
        first.time - 2000,
    )
    .expect("load probe_pickup");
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
    let item = &c.snaps[0].ents[&ITEM];
    let at = Vec3::new(
        item.f32("pos.trBase[0]"),
        item.f32("pos.trBase[1]"),
        item.f32("pos.trBase[2]"),
    );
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
    let mut ci = c.cmds.iter().take_while(|k| k.server_time <= ct).count();
    p.oldcmd = UserCmd2 {
        server_time: ct,
        buttons: 0,
        ..c.cmds[ci]
    };
    level.run_frame(first.time);
    let mut diffs = Vec::new();
    let mut sent = Vec::new();
    let mut dropped_at = None;
    let seq0 = (
        i(&first.ps, "eventSequence"),
        level.wire_playerstate(0, 0).map(|w| i(&w, "eventSequence")),
    );
    for snap in &c.snaps[1..] {
        let ct = snap.ps.f[0] as i32;
        while now + 50 < snap.time {
            now += 50;
            level.run_frame(now);
        }
        while ci < c.cmds.len() && c.cmds[ci].server_time <= ct {
            level.client_think(0, &c.cmds[ci]);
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
    let item = &c.snaps[0].ents[&ITEM];
    let at = Vec3::new(
        item.f32("pos.trBase[0]"),
        item.f32("pos.trBase[1]"),
        item.f32("pos.trBase[2]"),
    );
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

fn shown(ps: &PlayerState2, ents: &BTreeMap<u32, EntityState2>, commands: Vec<String>) -> Shown {
    let last = (i(ps, "eventSequence") - 1) & 3;
    let event = ["events", "eventParms"].map(|n| i(ps, &format!("{n}[{last}]")));
    let items = (ents.values())
        .filter(|e| e.i32("eType") == vcod_cod2::net::events::ET_ITEM)
        .map(|e| e.i32("index"))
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
        (c.snaps.iter())
            .map(|s| shown(&s.ps, &s.ents, sent(s.time).collect()))
            .collect(),
        capture.lines().filter_map(logged).collect(),
    );
    for (k, v) in [("x", "-299"), ("y", "997"), ("z", "43"), ("yaw", "90")] {
        level.rt.host.cvars.set(&format!("probe_{k}"), v);
    }
    let start = c.snaps[0].time;
    level.connect(0, "vcodmoves");
    level.run_frame(start - 50);
    level.begin(0);
    let mut cmds = c.cmds.iter().peekable();
    let mut frames = Vec::new();
    for now in (start..=c.snaps.last().unwrap().time).step_by(50) {
        while let Some(cmd) = cmds.next_if(|k| k.server_time <= now) {
            level.client_think(0, cmd);
        }
        level.run_frame(now);
        let commands = level.rt.host.client_commands.take();
        let ps = level.wire_playerstate(0, 0).unwrap();
        let ents = (level.world_entities(now).into_iter())
            .filter_map(|(n, (e, _))| Some((n, crate::game::cod2_wire::to_cod2_entity(&e)?)))
            .collect();
        frames.push(shown(
            &ps,
            &ents,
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
