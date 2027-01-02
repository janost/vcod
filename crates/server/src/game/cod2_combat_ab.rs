//! Two-client retail captures (`crates/cod2/tests/fixtures/combat/`, the recipes in their headers)
//! replayed on `Cod2Level`: cod2-combat.md 9.
//! `COMBAT_ONLY=<name>` replays one capture, `COMBAT_MISSILES=<name>` prints its missiles frame by
//! frame.

use std::collections::BTreeMap;
use std::rc::Rc;

use glam::Vec3;
use vcod_cod2::net::delta::{ENTITY_FIELDS, field_index};
use vcod_cod2::net::fields::{ENTITY_STATE_FIELDS, PLAYER_STATE_FIELDS};

use crate::game::cod2::Cod2Level;
use crate::game::cod2_replay::{
    Capture, Ents, Side, Snap, eword, load_probe, parse, probe_parts, run_cmds, take_snapshot, word,
};

static FIXTURES: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../cod2/tests/fixtures/combat");

/// Each a shooter's `<name>.txt` and its target's `<name>-b.txt`, the recipe in its header
/// (cod2-combat.md 9.7).
const CAPTURES: &[&str] = &[
    "hit-head",
    "hit-legs",
    "hit-smg",
    "hit-smg-far",
    "hit-kill",
    "hit-through",
    "hit-throw",
    "hit-turret",
    "hit-spray",
    "hit-rocket-wall",
    "hit-rocket-rand",
    "hit-rocket-stable",
    "hit-rocket-cover",
    "hit-rocket-body",
    "hit-melee",
    "hit-scope",
];

/// (capture, seed, skip): the glibc seed of `G_InitGame`'s `srand`, which `Rand_Init` seeds
/// `holdrand` with too, and the draws made before the replay's first, found by search
/// (cod2-combat.md 9.6, 9.7).
const SEEDS: &[(&str, u32, usize)] = &[
    ("hit-smg", 1_679_727_541, 5),
    ("hit-rocket-wall", 3_500_459_442, 5),
];

/// How far a logged point or direction may sit from retail's, in units:
/// the log prints six significant digits, two decimals on a map
/// coordinate past 1000.
const VEC_TOLERANCE: f32 = 0.02;

/// How far the shooter may stand from retail's. A gunner's place at his turret is 0.004 off.
const ORIGIN_TOLERANCE: f32 = 0.01;

const TARGET_WORDS: &[&str] = &[
    "pm_type",
    "maxs[2]",
    "damageEvent",
    "damageYaw",
    "damagePitch",
    "damageCount",
    "damageDuration",
    "flinchYaw",
    "pm_flags",
    "pm_time",
    "velocity[0]",
    "velocity[1]",
    "velocity[2]",
];

const SHOOTER_WORDS: &[&str] = &[
    "weapon",
    "weaponstate",
    "weaponTime",
    "weaponDelay",
    "weapAnim",
    "fWeaponPosFrac",
    "eventSequence",
    "events[0]",
    "events[1]",
    "events[2]",
    "events[3]",
    "viewangles[0]",
    "viewangles[1]",
];

/// The entity words an event entity is compared on.
const EVENT_WORDS: &[&str] = &[
    "eType",
    "eventParm",
    "otherEntityNum",
    "attackerEntityNum",
    "surfType",
    "pos.trBase[0]",
    "pos.trBase[1]",
    "pos.trBase[2]",
];

/// The entity words a missile is compared on.
const MISSILE_WORDS: &[&str] = &[
    "eType",
    "eFlags",
    "pos.trType",
    "pos.trTime",
    "pos.trBase[0]",
    "pos.trBase[1]",
    "pos.trBase[2]",
    "pos.trDelta[0]",
    "pos.trDelta[1]",
    "pos.trDelta[2]",
    "groundEntityNum",
    "weapon",
    "time",
    "eventSequence",
    "events[0]",
    "events[1]",
    "events[2]",
    "events[3]",
];

/// The words a rocket (`eFlags` 0x400) is compared on beside those:
/// `G_SetAngle`'s stationary `apos` at each wobble.
const ROCKET_WORDS: &[&str] = &[
    "apos.trType",
    "apos.trTime",
    "apos.trBase[0]",
    "apos.trBase[1]",
    "apos.trBase[2]",
];

/// The words a rocket is compared on once it went off: the contact's
/// snapped point, its surface and the explode on its ring.
const SPENT_ROCKET_WORDS: &[&str] = &[
    "pos.trType",
    "pos.trTime",
    "pos.trBase[0]",
    "pos.trBase[1]",
    "pos.trBase[2]",
    "surfType",
    "eventSequence",
    "events[0]",
    "eventParms[0]",
];

/// `G_InitGame`'s `srand` (lnxded 0x810911e).
const SRAND_INIT_GAME: u32 = 0x0810_911e;

impl Capture {
    /// Off a traced capture: `G_InitGame`'s last seed, how many draws it
    /// made before `start`, and the level time of each after, up to `end`.
    fn traced_rand(&self, start: i32, end: i32) -> Option<(u32, usize, Vec<i32>)> {
        let at = self
            .rand
            .iter()
            .rposition(|r| r.0 && r.2 == SRAND_INIT_GAME)?;
        let draws: Vec<i32> = self.rand[at + 1..]
            .iter()
            .filter(|r| !r.0)
            .map(|r| r.1)
            .collect();
        let skip = draws.iter().take_while(|&&t| t < start).count();
        let after = draws[skip..].iter().copied().filter(|&t| t < end).collect();
        Some((self.rand[at].3, skip, after))
    }
}

/// The word as the wire carries it (see `moves_ab::on_wire`).
fn on_wire(bits: i32, v: u32) -> u32 {
    match bits {
        -100 => {
            ((f64::from(f32::from_bits(v)) * f64::from(65536.0f32 / 360.0)) as i64 as i16) as u16
                as u32
        }
        0 if v == 0x8000_0000 => 0,
        0 | 32 => v,
        b if b > 0 => v & ((1u32 << b) - 1),
        b => {
            let n = -b;
            (((v << (32 - n)) as i32) >> (32 - n)) as u32
        }
    }
}

fn ps_bits(name: &str) -> i32 {
    PLAYER_STATE_FIELDS[field_index(&PLAYER_STATE_FIELDS, name)].bits
}

fn es_bits(name: &str) -> i32 {
    ENTITY_STATE_FIELDS[field_index(&ENTITY_STATE_FIELDS, name)].bits
}

fn show(bits: i32, v: u32) -> String {
    if bits == 0 {
        format!("{}", f32::from_bits(v))
    } else {
        format!("{}", v as i32)
    }
}

/// What one capture's replay found wrong: check -> (count, first).
type Found = BTreeMap<String, (usize, String)>;

fn note(found: &mut Found, check: &str, what: String) {
    let e = found.entry(check.to_string()).or_insert((0, what));
    e.0 += 1;
}

/// The event entities and missiles of `level` this frame, as the wire
/// sends them (the shooter's view: a scope that hides one from slot 1
/// leaves it out).
fn our_entities(level: &Cod2Level) -> Ents {
    let mut out = Ents::new();
    for (n, te) in level.rt.temp_entities() {
        if !te.scope.admits(1) {
            continue;
        }
        let Some(e) = crate::game::cod2_wire::temp_entity(te, n) else {
            continue;
        };
        if let Some(c) = crate::game::cod2_wire::to_cod2_entity(&e) {
            out.insert(n, c.f);
        }
    }
    for (n, e) in level.missile_entities() {
        if let Some(c) = crate::game::cod2_wire::to_cod2_entity(&e) {
            out.insert(n, c.f);
        }
    }
    out
}

fn is_event(e: &[u32; ENTITY_FIELDS]) -> bool {
    eword(e, "eType") as i32 >= vcod_cod2::net::events::ET_EVENTS
}

/// A missile that went off: `ET_GENERAL` carrying an explode event.
fn is_spent(e: &[u32; ENTITY_FIELDS]) -> bool {
    use vcod_cod2::net::events as c2;
    let explode = [
        c2::EV_GRENADE_EXPLODE,
        c2::EV_ROCKET_EXPLODE,
        c2::EV_CUSTOM_EXPLODE,
        c2::EV_CUSTOM_EXPLODE_NOMARKS,
    ];
    eword(e, "eType") == 0
        && (0..4).any(|k| explode.contains(&(eword(e, &format!("events[{k}]")) as i32)))
}

fn is_missile(e: &[u32; ENTITY_FIELDS]) -> bool {
    eword(e, "eType") as i32 == vcod_cod2::net::events::ET_MISSILE
        || (eword(e, "eType") == 0 && eword(e, "pos.trType") == 5)
}

fn replay(fs: &Rc<vcod_common::pk3::Pk3Fs>, name: &str) -> Found {
    let read = |n: &str| std::fs::read_to_string(format!("{FIXTURES}/{n}.txt")).unwrap();
    let shooter = parse(&read(name));
    let target = parse(&read(&format!("{name}-b")));
    let gsc = std::fs::read_to_string(format!("{FIXTURES}/probe_combat.gsc")).unwrap();
    // The first snapshot time both clients share once both are playing.
    let playing = |s: &Snap| word(&s.ps, "pm_type") == 0 && word(&s.ps, "weapon") != 0;
    let start = shooter
        .side
        .snaps
        .iter()
        .filter(|s| playing(s))
        .find(|s| target.side.at(s.time).is_some_and(playing))
        .map(|s| s.time)
        .expect("no snapshot time both share");
    // The spawn's snapshot carries its own `commandTime`. The target plays two seconds before the
    // shooter spawns, and its legs clip started then (cod2-combat.md 9.5, 9.7).
    let sides = [&target.side, &shooter.side];
    let first = |side: &Side| {
        side.snaps
            .iter()
            .find(|s| word(&s.ps, "pm_type") == 0)
            .map(|s| s.time)
            .expect("a side never plays")
    };
    let firsts = [first(sides[0]), first(sides[1])];
    let t0 = (start - 2000).min(firsts[0] - 100).min(firsts[1] - 100);
    let end = shooter
        .side
        .snaps
        .last()
        .unwrap()
        .time
        .min(target.side.snaps.last().unwrap().time);
    // The capture's seed: its trace's, else `SEEDS`', and glibc's draws
    // before the replay's start.
    let traced = shooter.traced_rand(start, end);
    let seed = traced
        .as_ref()
        .map(|t| (t.0, t.1))
        .or_else(|| SEEDS.iter().find(|s| s.0 == name).map(|s| (s.1, s.2)));
    let mut level = load_probe(
        fs.clone(),
        &shooter.map,
        "probe_combat",
        gsc,
        &shooter.cvars,
        t0,
    );
    // `G_InitGame`'s seed: the spawns' script draws take `holdrand` from it.
    if let Some((seed, _)) = seed {
        level.combat.rand.reseed(seed);
    }
    level.connect(0, "target");
    level.connect(1, "vcodmoves");
    let mut done = [None::<i32>; 2];
    let mut t = t0;
    while t < start {
        t += 50;
        for (slot, &f) in firsts.iter().enumerate() {
            if t == f {
                level.begin(slot);
            }
        }
        let snaps = [0, 1].map(|s| done[s].and_then(|_| sides[s].at(t)));
        let mut d = done.map(|d| d.unwrap_or(0));
        run_cmds(&mut level, &sides, &snaps, &mut d);
        for s in 0..2 {
            if done[s].is_some() {
                done[s] = Some(d[s]);
            }
        }
        level.run_frame(t);
        for (slot, side) in sides.iter().enumerate() {
            if done[slot].is_none() && t == firsts[slot] && t < start {
                let snap = side.at(t).expect("a snapshot at its first");
                done[slot] = Some(take_snapshot(&mut level, slot, side, snap));
            }
        }
    }
    // Both bodies as retail's snapshot has them.
    let mut done = [0, 1].map(|slot| {
        let snap = sides[slot]
            .at(start)
            .expect("a snapshot at the replay's start");
        take_snapshot(&mut level, slot, sides[slot], snap)
    });
    // glibc's `rand()` from where the replay starts.
    if let Some((seed, skip)) = seed {
        level.combat.pin_rand(seed, skip);
    }
    // Each of our draws from here by the level time retail's would log: a
    // cmd's at the frame before, the frame's at its own.
    let mut our_draws: Vec<i32> = Vec::new();
    let drawn0 = level.combat.rand.drawn();
    let tag = |draws: &mut Vec<i32>, level: &Cod2Level, time: i32| {
        let n = (level.combat.rand.drawn() - drawn0) as usize;
        draws.resize(n.max(draws.len()), time);
    };
    let mut found = Found::new();
    let trace_missiles = std::env::var("COMBAT_MISSILES").is_ok_and(|v| v == name);
    // Event entities each side saw, in order of first appearance: (time,
    // number, state).
    let mut retail_events: Vec<(i32, [u32; ENTITY_FIELDS])> = Vec::new();
    let mut our_events: Vec<(i32, [u32; ENTITY_FIELDS])> = Vec::new();
    // An event entity is new when its number was not one the frame
    // before, or held another type: numbers are reused.
    let mut seen_retail: BTreeMap<u32, u32> = BTreeMap::new();
    let mut seen_ours: BTreeMap<u32, u32> = BTreeMap::new();
    let mut t = start;
    while t < end {
        t += 50;
        let (Some(rs), Some(rt)) = (shooter.side.at(t), target.side.at(t)) else {
            continue;
        };
        run_cmds(&mut level, &sides, &[Some(rt), Some(rs)], &mut done);
        tag(&mut our_draws, &level, t - 50);
        level.run_frame(t);
        if t < end {
            tag(&mut our_draws, &level, t);
        }
        let row = format!("serverTime {t}");
        let team = 0;
        let ours_t = level.wire_playerstate(0, team).unwrap();
        let ours_s = level.wire_playerstate(1, team).unwrap();
        if ours_t.stats[0] != rt.ps.stats[0] {
            note(
                &mut found,
                "target health",
                format!("{row}: ours {} retail {}", ours_t.stats[0], rt.ps.stats[0]),
            );
        }
        for (who, ours, retail, words) in [
            ("target", &ours_t, &rt.ps, TARGET_WORDS),
            ("shooter", &ours_s, &rs.ps, SHOOTER_WORDS),
        ] {
            for &n in words {
                let b = ps_bits(n);
                let (a, r) = (on_wire(b, word(ours, n)), on_wire(b, word(retail, n)));
                if a != r {
                    note(
                        &mut found,
                        &format!("{who} {n}"),
                        format!("{row}: ours {} retail {}", show(b, a), show(b, r)),
                    );
                }
            }
        }
        let at = |ps| [0, 1, 2].map(|k| f32::from_bits(word(ps, &format!("origin[{k}]"))));
        let (a, r) = (Vec3::from(at(&ours_s)), Vec3::from(at(&rs.ps)));
        if a.distance(r) > ORIGIN_TOLERANCE {
            note(
                &mut found,
                "shooter origin",
                format!("{row}: ours {a} retail {r}"),
            );
        }
        if let Some(k) = (0..64)
            .find(|&k| ours_s.ammoclip[k] != rs.ps.ammoclip[k] || ours_s.ammo[k] != rs.ps.ammo[k])
        {
            note(
                &mut found,
                "shooter rounds",
                format!(
                    "{row}: [{k}] ours {}+{} retail {}+{}",
                    ours_s.ammoclip[k], ours_s.ammo[k], rs.ps.ammoclip[k], rs.ps.ammo[k]
                ),
            );
        }
        // Missiles, frame by frame; events by first appearance.
        let ours_e = our_entities(&level);
        let retail_missiles: Vec<_> = rs.ents.values().filter(|e| is_missile(e)).collect();
        let our_missiles: Vec<_> = ours_e.values().filter(|e| is_missile(e)).collect();
        if retail_missiles.len() != our_missiles.len() {
            note(
                &mut found,
                "missiles",
                format!(
                    "{row}: ours {} retail {}",
                    our_missiles.len(),
                    retail_missiles.len()
                ),
            );
        }
        if trace_missiles {
            let row = |e: &[u32; ENTITY_FIELDS]| -> String {
                MISSILE_WORDS
                    .iter()
                    .map(|&n| show(es_bits(n), on_wire(es_bits(n), eword(e, n))))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            for e in &our_missiles {
                eprintln!("  {t} ours   {}", row(e));
            }
            for e in &retail_missiles {
                eprintln!("  {t} retail {}", row(e));
            }
        }
        for (a, r) in our_missiles.iter().zip(&retail_missiles) {
            let rocket = eword(r, "eFlags") & 0x400 != 0;
            let extra = if rocket { ROCKET_WORDS } else { &[] };
            for &n in MISSILE_WORDS.iter().chain(extra) {
                let b = es_bits(n);
                let (x, y) = (on_wire(b, eword(a, n)), on_wire(b, eword(r, n)));
                if x != y {
                    note(
                        &mut found,
                        &format!("missile {n}"),
                        format!("{row}: ours {} retail {}", show(b, x), show(b, y)),
                    );
                }
            }
        }
        // Its `eFlags` read whole: the delta's change and zero bits carry what sits above the
        // field's 24 (cod2-protocol.md 5.2).
        let retail_spent: Vec<_> = rs.ents.values().filter(|e| is_spent(e)).collect();
        let our_spent: Vec<_> = ours_e.values().filter(|e| is_spent(e)).collect();
        if retail_spent.len() != our_spent.len() {
            note(
                &mut found,
                "spent missiles",
                format!(
                    "{row}: ours {} retail {}",
                    our_spent.len(),
                    retail_spent.len()
                ),
            );
        }
        for (a, r) in our_spent.iter().zip(&retail_spent) {
            if eword(r, "eFlags") & 0x400 == 0 {
                continue;
            }
            for &n in SPENT_ROCKET_WORDS {
                let b = es_bits(n);
                let (x, y) = (on_wire(b, eword(a, n)), on_wire(b, eword(r, n)));
                if x != y {
                    note(
                        &mut found,
                        &format!("spent rocket {n}"),
                        format!("{row}: ours {} retail {}", show(b, x), show(b, y)),
                    );
                }
            }
        }
        let pairs = our_missiles.iter().zip(&retail_missiles);
        for (a, r) in pairs.chain(our_spent.iter().zip(&retail_spent)) {
            let (x, y) = (eword(a, "eFlags"), eword(r, "eFlags"));
            if x != y {
                note(
                    &mut found,
                    "missile eFlags whole",
                    format!("{row}: ours {x:#x} retail {y:#x}"),
                );
            }
        }
        for (ents, seen, events) in [
            (&rs.ents, &mut seen_retail, &mut retail_events),
            (&ours_e, &mut seen_ours, &mut our_events),
        ] {
            for (n, e) in ents {
                if is_event(e) && seen.get(n) != Some(&eword(e, "eType")) {
                    events.push((t, *e));
                }
            }
            *seen = ents
                .iter()
                .filter(|(_, e)| is_event(e))
                .map(|(n, e)| (*n, eword(e, "eType")))
                .collect();
        }
    }
    // The event entities, in order.
    if retail_events.len() != our_events.len() {
        let list = |v: &[(i32, [u32; ENTITY_FIELDS])]| -> String {
            v.iter()
                .map(|(t, e)| format!("{t}:{}", eword(e, "eType") as i32 - 10))
                .collect::<Vec<_>>()
                .join(" ")
        };
        note(
            &mut found,
            "events",
            format!(
                "ours [{}] retail [{}]",
                list(&our_events),
                list(&retail_events)
            ),
        );
    }
    for ((ta, a), (tr, r)) in our_events.iter().zip(&retail_events) {
        if ta != tr {
            note(
                &mut found,
                "event time",
                format!(
                    "event {}: ours {ta} retail {tr}",
                    eword(r, "eType") as i32 - 10
                ),
            );
        }
        for &n in EVENT_WORDS {
            let b = es_bits(n);
            let (x, y) = (on_wire(b, eword(a, n)), on_wire(b, eword(r, n)));
            // A float origin goes out truncated to whole units both ways.
            let close = b == 0 && (f32::from_bits(x) - f32::from_bits(y)).abs() <= 1.0;
            if x != y && !close {
                note(
                    &mut found,
                    &format!("event {n}"),
                    format!(
                        "event {} at {tr}: ours {} retail {}",
                        eword(r, "eType") as i32 - 10,
                        show(b, x),
                        show(b, y)
                    ),
                );
            }
        }
    }
    // The draws, one by one: a missing or extra one shifts the rest.
    if let Some((_, _, retail)) = &traced {
        let wrong: Vec<usize> = (0..our_draws.len().max(retail.len()))
            .filter(|&k| our_draws.get(k) != retail.get(k))
            .collect();
        if let Some(&k) = wrong.first() {
            let at = |v: &[i32]| v.get(k).map_or("none".to_string(), |t| t.to_string());
            let what = format!(
                "ours {} retail {}, draw {k}: ours at {} retail at {}",
                our_draws.len(),
                retail.len(),
                at(&our_draws),
                at(retail)
            );
            // Counted by draw, as the other checks by row.
            found.insert("rand draws".to_string(), (wrong.len(), what));
        }
    }
    // The callbacks' lines.
    let ours: Vec<String> = level
        .rt
        .host
        .script_log
        .iter()
        .filter_map(|l| l.split_once("PROBE ").map(|p| p.1.to_string()))
        .filter(|l| !l.starts_with("spawned"))
        .collect();
    let retail: Vec<&String> = shooter
        .probes
        .iter()
        .filter(|l| !l.starts_with("spawned"))
        .collect();
    if ours.len() != retail.len() {
        note(
            &mut found,
            "probe lines",
            format!("ours {ours:?} retail {retail:?}"),
        );
    }
    for (a, r) in ours.iter().zip(&retail) {
        let ((wa, va), (wr, vr)) = (probe_parts(a), probe_parts(r));
        let words = [
            "kind", "entity", "time", "damage", "flags", "mod", "weapon", "hitloc", "health",
        ];
        for (k, label) in words.iter().enumerate() {
            if wa.get(k) != wr.get(k) {
                note(
                    &mut found,
                    &format!("probe {label}"),
                    format!("ours `{a}` retail `{r}`"),
                );
            }
        }
        for (k, label) in ["point", "dir"].iter().enumerate() {
            if let (Some(x), Some(y)) = (va.get(k), vr.get(k))
                && (*x - *y).abs().max_element() > VEC_TOLERANCE
            {
                note(
                    &mut found,
                    &format!("probe {label}"),
                    format!("ours `{a}` retail `{r}`"),
                );
            }
        }
    }
    let aborts = level.rt.aborts();
    if !aborts.is_empty() {
        note(&mut found, "script errors", aborts.join("; "));
    }
    found
}

#[test]
fn retail_combat_replays_on_cod2_level() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let mut wrong = Vec::new();
    let only = std::env::var("COMBAT_ONLY").ok();
    for name in CAPTURES
        .iter()
        .filter(|n| only.as_deref().is_none_or(|o| o == **n))
    {
        let found = replay(&fs, name);
        eprintln!("{name:<14} {} checks wrong", found.len());
        for (check, (n, first)) in &found {
            wrong.push(format!("{name} {check}: {n}, first {first}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "combat checks wrong:\n{}",
        wrong.join("\n")
    );
}
