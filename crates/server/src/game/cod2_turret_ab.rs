//! Retail's mount of mp_carentan's mg42 (`vcod-cod2`'s `turret/carentan-mg42.txt`, cod2-turrets.md
//! 8) replayed through `Cod2Level`, cmds as the snapshot's `commandTime` says. With a second client
//! (`<name>-b.txt`, slot 0) both clients' packets run in the order they were sent.

use std::collections::BTreeMap;
use std::rc::Rc;

use glam::Vec3;
use vcod_cod2::net::delta::field_index;
use vcod_cod2::net::fields::PLAYER_STATE_FIELDS;
use vcod_cod2::net::{EntityState2, PlayerState2, UserCmd2};
use vcod_cod2::pmove::PlayerState;
use vcod_gsc::EntId;

use crate::game::cod2::Cod2Level;
use crate::game::cod2_replay::{
    Capture, Side, Snap, load_probe, parse, run_cmds, weapon_from_wire,
};
use crate::server::MAX_CLIENTS;

/// One retail capture beside `probe_turret.gsc`: the gun it mans, retail's number and where it
/// stands. The gametype's cvars come off the capture's header.
struct Fixture {
    name: &'static str,
    gun: u32,
    gun_at: Vec3,
    /// A second client's `<name>-b.txt` beside it, joined first (slot 0;
    /// the capture's own client is slot 1).
    second: bool,
}

static FIXTURES: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../cod2/tests/fixtures/turret");

const MG42: Fixture = Fixture {
    name: "carentan-mg42",
    gun: 295,
    gun_at: Vec3::new(1718.0, 1824.0, 5.0),
    second: false,
};

/// A `spawnTurret` prone and duck gun on mp_toujane's open ground
/// (cod2-turrets.md 13).
const PRONE: Fixture = Fixture {
    name: "toujane-prone",
    gun: 619,
    gun_at: Vec3::new(-299.0, 1080.0, 28.125),
    second: false,
};
const DUCK: Fixture = Fixture {
    name: "toujane-duck",
    ..PRONE
};
/// The prone 30cal there (cod2-turrets.md 13).
const CAL30: Fixture = Fixture {
    name: "toujane-30cal",
    ..PRONE
};

/// mp_carentan's mg42 with its gunner killed on it (cod2-turrets.md 14).
const DIE: Fixture = Fixture {
    name: "carentan-die",
    ..MG42
};
/// Its gunner shot dead off it while he fires (cod2-turrets.md 14.1).
const SHOT: Fixture = Fixture {
    name: "carentan-shot",
    second: true,
    ..DIE
};
/// Two players at it: the second's use refused while the first mans it,
/// then taken once he lets go (cod2-turrets.md 14.2).
const SHARE: Fixture = Fixture {
    name: "carentan-share",
    second: true,
    ..DIE
};

/// One client's capture with the gun's entity at each snapshot.
struct Run {
    slot: usize,
    side: Side,
    guns: Vec<EntityState2>,
    /// The gametype's log.
    probes: Vec<String>,
}

impl Run {
    fn at(&self, time: i32) -> Option<(&Snap, &EntityState2)> {
        let k = self.side.snaps.iter().position(|s| s.time == time)?;
        Some((&self.side.snaps[k], &self.guns[k]))
    }
}

fn run_of(fx: &Fixture, slot: usize, cap: Capture) -> Run {
    let mut gun = EntityState2::null(fx.gun);
    let guns = cap
        .side
        .snaps
        .iter()
        .map(|s| {
            if let Some(e) = s.ents.get(&fx.gun) {
                gun.f = *e;
            }
            gun
        })
        .collect();
    Run {
        slot,
        side: cap.side,
        guns,
        probes: cap.probes,
    }
}

/// The level with every client spawned, each body as retail's stood at
/// the main capture's first snapshot, the clock there: (level, the gun,
/// the runs, each run's cmds already done).
fn spawned(fx: &Fixture) -> Option<(Cod2Level, EntId, Vec<Run>, Vec<i32>)> {
    let fs = Rc::new(vcod_common::testing::cod2_fs()?);
    let read = |n: &str| std::fs::read_to_string(format!("{FIXTURES}/{n}.txt")).unwrap();
    let main = parse(&read(fx.name));
    let map = main.map.clone();
    let cvar_sets = main.cvars.clone();
    let mut runs = Vec::new();
    if fx.second {
        runs.push(run_of(fx, 0, parse(&read(&format!("{}-b", fx.name)))));
    }
    runs.push(run_of(fx, runs.len(), main));
    let gsc = std::fs::read_to_string(format!("{FIXTURES}/probe_turret.gsc")).unwrap();
    let mut level = load_probe(fs, &map, "probe_turret", gsc, &cvar_sets, 0);
    let slots: Vec<usize> = runs.iter().map(|r| r.slot).collect();
    let mut now = 0;
    let idle = |level: &mut Cod2Level, now: &mut i32| {
        *now += 50;
        let cmd = UserCmd2 {
            server_time: *now,
            ..Default::default()
        };
        for &slot in &slots {
            level.client_think(slot, &cmd);
        }
        level.run_frame(*now);
    };
    for &slot in &slots {
        level.connect(slot, "gunner");
    }
    idle(&mut level, &mut now);
    for &slot in &slots {
        level.begin(slot);
    }
    idle(&mut level, &mut now);
    let first = runs.last().unwrap().side.snaps[0].time;
    while now + 50 < first {
        idle(&mut level, &mut now);
    }
    let guns: Vec<EntId> = level.rt.host.turrets.keys().copied().collect();
    let gun = guns
        .into_iter()
        .min_by_key(|id| {
            let o = Vec3::from(level.rt.entity_origin_of(*id).unwrap());
            (o.distance(fx.gun_at) * 16.0) as i32
        })
        .unwrap();
    let mut done = Vec::new();
    for run in &runs {
        assert_eq!(
            level.rt.client_field(run.slot, "sessionstate").as_deref(),
            Some("playing")
        );
        let snap = run
            .side
            .snaps
            .iter()
            .rev()
            .find(|s| s.time <= first)
            .unwrap();
        let ct = snap.ps.f[0] as i32;
        let cmds = &run.side.cmds;
        // The first snapshot comes before the first logged cmd: the cmd
        // before it held the same view.
        let ci = cmds.iter().take_while(|c| c.server_time <= ct).count();
        let p = level.players[run.slot].as_mut().unwrap();
        p.ps = PlayerState::from_wire(&snap.ps);
        if fx.second {
            weapon_from_wire(p, &snap.ps);
        }
        p.oldcmd = UserCmd2 {
            server_time: ct,
            buttons: 0,
            ..cmds[ci.min(cmds.len() - 1)]
        };
        done.push(ct);
    }
    level.run_frame(first);
    Some((level, gun, runs, done))
}

fn f(ps: &PlayerState2, n: &str) -> f32 {
    f32::from_bits(ps.f[field_index(&PLAYER_STATE_FIELDS, n)])
}
fn i(ps: &PlayerState2, n: &str) -> i32 {
    ps.f[field_index(&PLAYER_STATE_FIELDS, n)] as i32
}

/// `a - b` folded into (-180, 180].
fn adiff(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

/// What a replay measured against the capture.
#[derive(Default, Debug)]
struct Tally {
    mounted: usize,
    fired: usize,
    worst_view: f32,
    worst_origin: f32,
    worst_barrel: f32,
    worst_mark: f32,
    mismatches: Vec<String>,
}

/// The playerstate checks of one client against its capture, into `bad`;
/// `gun` is ours's number and `retail_gun` retail's.
fn check_player(
    t: &mut Tally,
    bad: &mut Vec<String>,
    ours: &PlayerState2,
    retail: &PlayerState2,
    gun: u32,
    retail_gun: u32,
) {
    let mut check = |what: &str, ok: bool, detail: String| {
        if !ok {
            bad.push(format!("{what}: {detail}"));
        }
    };
    let mounted = i(retail, "eFlags") & 0x300;
    for bit in [0x300, 0x40] {
        check(
            "eFlags",
            i(ours, "eFlags") & bit == i(retail, "eFlags") & bit,
            format!(
                "{bit:x}: {:x} vs {:x}",
                i(ours, "eFlags"),
                i(retail, "eFlags")
            ),
        );
    }
    // The gunner's anim group (the toggle aside) while on the gun.
    if mounted != 0 {
        let legs = |ps: &PlayerState2| i(ps, "legsAnim") & !0x200;
        check(
            "legsAnim",
            legs(ours) == legs(retail),
            format!("{:x} vs {:x}", i(ours, "legsAnim"), i(retail, "legsAnim")),
        );
    }
    let stance_events = |ps: &PlayerState2| -> Vec<i32> {
        (0..4)
            .map(|k| i(ps, &format!("events[{k}]")))
            .filter(|e| (140..=142).contains(e))
            .collect()
    };
    check(
        "stance event",
        stance_events(ours).is_empty() == stance_events(retail).is_empty(),
        format!("{:?} vs {:?}", stance_events(ours), stance_events(retail)),
    );
    check(
        "viewlocked",
        i(ours, "viewlocked") == i(retail, "viewlocked"),
        format!("{} vs {}", i(ours, "viewlocked"), i(retail, "viewlocked")),
    );
    let locked = |ps: &PlayerState2, n| i(ps, "viewlocked_entNum") == n;
    check(
        "viewlocked_entNum",
        locked(retail, 1023) == locked(ours, 1023)
            && locked(retail, retail_gun as i32) == locked(ours, gun as i32),
        format!("{}", i(ours, "viewlocked_entNum")),
    );
    for k in 0..2 {
        let view = adiff(
            f(ours, &format!("viewangles[{k}]")),
            f(retail, &format!("viewangles[{k}]")),
        );
        t.worst_view = t.worst_view.max(view.abs());
        check("view", view.abs() < 0.01, format!("[{k}] off {view}"));
    }
    if mounted != 0 {
        t.mounted += 1;
        for n in [
            "viewAngleClampBase[0]",
            "viewAngleClampBase[1]",
            "viewAngleClampRange[0]",
            "viewAngleClampRange[1]",
        ] {
            check(
                n,
                adiff(f(ours, n), f(retail, n)).abs() < 1e-3,
                format!("{} vs {}", f(ours, n), f(retail, n)),
            );
        }
    }
    let o =
        |ps: &PlayerState2| Vec3::new(f(ps, "origin[0]"), f(ps, "origin[1]"), f(ps, "origin[2]"));
    let off = o(ours).distance(o(retail));
    t.worst_origin = t.worst_origin.max(off);
    check(
        "origin",
        off < 0.01,
        format!("{} vs {}", o(ours), o(retail)),
    );
    // The hint names the gun's weapon (`weapon + 4`) in retail's
    // registration order.
    check(
        "cursorHint",
        i(ours, "cursorHint") == i(retail, "cursorHint")
            && i(ours, "cursorHintString") == i(retail, "cursorHintString"),
        format!(
            "{}/{} vs {}/{}",
            i(ours, "cursorHint"),
            i(ours, "cursorHintString"),
            i(retail, "cursorHint"),
            i(retail, "cursorHintString")
        ),
    );
}

/// Each `marks` line's time with the gunner's knee, head and wrist.
fn marks(log: &[String]) -> BTreeMap<i32, [Vec3; 3]> {
    log.iter()
        .filter_map(|l| {
            let (time, at) = l.strip_prefix("marks ")?.split_once(' ')?;
            let at = at.replace(['(', ')', ','], " ");
            let n: Vec<f32> = at.split_whitespace().map(|n| n.parse().unwrap()).collect();
            let mark = |k: usize| Vec3::from_slice(&n[3 * k..]);
            Some((time.parse().unwrap(), [mark(0), mark(1), mark(2)]))
        })
        .collect()
}

fn replay(fx: &Fixture) -> Option<Tally> {
    let (mut level, gun, runs, mut done) = spawned(fx)?;
    // A man who respawns over his corpse is put where its death anim lets the trace fall.
    let pins = &mut level.rt.host.cod2_mut().death_pins;
    pins.resize_with(MAX_CLIENTS, Default::default);
    for run in &runs {
        pins[run.slot] = run.side.death_anims();
    }
    let mut t = Tally::default();
    let main = runs.last().unwrap();
    let mut now = main.side.snaps[0].time;
    let mut ours_seq = None;
    let mut retail_seq = main.guns[0].i32("eventSequence");
    for (k, snap) in main.side.snaps.iter().enumerate().skip(1) {
        while now + 50 < snap.time {
            now += 50;
            level.run_frame(now);
        }
        // The capture's weapon byte as sent: the level registers its
        // weapons in retail's order (cod2-protocol.md 15.3).
        let sides: Vec<&Side> = runs.iter().map(|r| &r.side).collect();
        let snaps: Vec<Option<&Snap>> = runs.iter().map(|r| Some(r.at(snap.time)?.0)).collect();
        run_cmds(&mut level, &sides, &snaps, &mut done);
        now = snap.time;
        level.run_frame(now);
        let mut bad = Vec::new();
        for run in &runs {
            let Some((rs, _)) = run.at(snap.time) else {
                continue;
            };
            let ours = level.wire_playerstate(run.slot, 0).unwrap();
            let mut mine = Vec::new();
            check_player(&mut t, &mut mine, &ours, &rs.ps, gun.0, fx.gun);
            bad.extend(mine.into_iter().map(|b| format!("slot {}: {b}", run.slot)));
        }
        let ent = level
            .rt
            .packet_entities(vcod_cod2::net::PROTOCOL_118.as_cod1_shim());
        let ours_gun = crate::game::cod2_wire::to_cod2_entity(&ent[&gun.0]).unwrap();
        let retail_gun = &main.guns[k];
        let mut check = |what: &str, ok: bool, detail: String| {
            if !ok {
                bad.push(format!("{what}: {detail}"));
            }
        };
        for k in 0..2 {
            let n = format!("angles2[{k}]");
            let d = adiff(ours_gun.f32(&n), retail_gun.f32(&n));
            t.worst_barrel = t.worst_barrel.max(d.abs());
            check(
                "barrel",
                d.abs() < 1e-2,
                format!("{n} {} vs {}", ours_gun.f32(&n), retail_gun.f32(&n)),
            );
        }
        check(
            "gun weapon",
            ours_gun.i32("weapon") == retail_gun.i32("weapon"),
            format!("{} vs {}", ours_gun.i32("weapon"), retail_gun.i32("weapon")),
        );
        check(
            "gun eFlags",
            ours_gun.i32("eFlags") & 0x40 == retail_gun.i32("eFlags") & 0x40,
            format!(
                "{:x} vs {:x}",
                ours_gun.i32("eFlags"),
                retail_gun.i32("eFlags")
            ),
        );
        check(
            "loopSound",
            ours_gun.i32("loopSound") == retail_gun.i32("loopSound"),
            format!(
                "{} vs {}",
                ours_gun.i32("loopSound"),
                retail_gun.i32("loopSound")
            ),
        );
        // The gun's new events since the last snapshot, by id.
        let events = |e: &EntityState2, from: i32| -> Vec<i32> {
            (from..e.i32("eventSequence"))
                .map(|s| e.i32(&format!("events[{}]", s & 3)))
                .collect()
        };
        let ours_from = ours_seq.unwrap_or(ours_gun.i32("eventSequence"));
        let (a, b) = (events(&ours_gun, ours_from), events(retail_gun, retail_seq));
        t.fired += b.iter().filter(|&&e| e == 175).count();
        check("gun events", a == b, format!("{a:?} vs {b:?}"));
        ours_seq = Some(ours_gun.i32("eventSequence"));
        retail_seq = retail_gun.i32("eventSequence");
        t.mismatches
            .extend(bad.into_iter().map(|b| format!("{}: {b}", snap.time)));
    }
    let log = level.rt.host.game_log.iter();
    let ours: Vec<String> = log
        .filter_map(|(_, l)| Some(l.trim_end().split_once("PROBE ")?.1.to_string()))
        .collect();
    // His bones each frame on the gun and for a second after the release.
    let on = |s: &&Snap| i(&s.ps, "eFlags") & 0x300 != 0;
    let mount = main.side.snaps.iter().find(on).unwrap().time;
    let release = main.side.snaps.iter().rfind(on).unwrap().time;
    let ours = marks(&ours);
    for (time, retail) in marks(&main.probes).range(mount..release + 1000) {
        let at = ours[time];
        let off = (at.iter().zip(retail)).fold(0.0f32, |m, (a, b)| m.max(a.distance(*b)));
        t.worst_mark = t.worst_mark.max(off);
        if off >= 0.25 {
            t.mismatches
                .push(format!("{time}: bones {at:.2?} vs {retail:.2?}"));
        }
    }
    Some(t)
}

fn gate(fx: &Fixture, fired: usize) {
    let Some(t) = replay(fx) else {
        return;
    };
    eprintln!(
        "mounted {} fired {} worst view {} origin {} barrel {} bones {}",
        t.mounted, t.fired, t.worst_view, t.worst_origin, t.worst_barrel, t.worst_mark
    );
    assert!(t.mounted > 20, "{t:?}");
    assert!(t.fired >= fired, "{t:?}");
    assert!(
        t.mismatches.is_empty(),
        "{} mismatches, first: {:#?}",
        t.mismatches.len(),
        &t.mismatches[..t.mismatches.len().min(12)]
    );
}

#[test]
fn retail_mg42_mount_fire_and_release_replay_on_the_cod2_server() {
    gate(&MG42, 20);
}

#[test]
fn retail_prone_gun_mount_fire_and_release_replay_on_the_cod2_server() {
    gate(&PRONE, 20);
}

#[test]
fn retail_duck_gun_mount_fire_and_release_replay_on_the_cod2_server() {
    gate(&DUCK, 20);
}

#[test]
fn retail_prone_30cal_mount_fire_and_release_replay_on_the_cod2_server() {
    gate(&CAL30, 15);
}

#[test]
fn retail_gunner_shot_off_the_gun_while_firing_replays_on_the_cod2_server() {
    gate(&SHOT, 20);
}

#[test]
fn retail_second_player_at_a_manned_gun_replays_on_the_cod2_server() {
    gate(&SHARE, 10);
}

#[test]
fn retail_gunner_killed_on_the_gun_replays_on_the_cod2_server() {
    // The trigger goes down on the frame the gunner dies: no round.
    gate(&DIE, 0);
}

/// mp_carentan's mg42 manned by the dm client, the clock at the mount.
fn manned() -> Option<(Cod2Level, EntId, usize, i32)> {
    manned_as(&MG42, 0)
}

/// The gun of `fixture` manned by the client in `slot`.
fn manned_as(fixture: &Fixture, slot: usize) -> Option<(Cod2Level, EntId, usize, i32)> {
    let (mut level, gun, _, done) = spawned(fixture)?;
    level.mount_turret(slot, gun);
    let now = done[0] + 50;
    level.run_frame(now);
    assert_eq!(level.manned_gun(slot), Some(gun));
    Some((level, gun, slot, now))
}

/// A recording off retail's server of a gunner seen by a second player (cod2-turrets.md 15).
#[test]
fn a_gunner_and_his_gun_name_each_other_to_the_others() {
    let Some((mut level, gun, slot, now)) = manned_as(&SHARE, 1) else {
        return;
    };
    let named = |level: &mut Cod2Level| {
        let world = level.world_entities(0);
        let word = |n: u32, k: &str| {
            let e = crate::game::cod2_wire::to_cod2_entity(&world[&n].0).unwrap();
            e.f[field_index(&vcod_cod2::net::fields::ENTITY_STATE_FIELDS, k)] as i32
        };
        let him = (
            word(slot as u32, "eFlags") & 0x300,
            word(slot as u32, "otherEntityNum"),
        );
        (him, word(gun.0, "otherEntityNum"))
    };
    let (g, s) = (gun.0 as i32, slot as i32);
    assert_eq!(named(&mut level), ((0x300, g), s));
    level.players[slot].as_mut().unwrap().gunner.busy = 2;
    level.run_frame(now + 50);
    assert_eq!(named(&mut level), ((0x300, 0), s), "the release");
    level.run_frame(now + 100);
    assert_eq!(named(&mut level), ((0, 0), s), "the frame after");
}

/// A spectator pick or the map's intermission does it.
#[test]
fn a_spawn_off_a_manned_gun_lands_at_the_spawn() {
    use crate::game::host::{SpawnMode, SpawnRequest};
    for mode in [SpawnMode::Spectator, SpawnMode::Intermission] {
        let Some((mut level, _, slot, now)) = manned() else {
            return;
        };
        let at = [100.0, 200.0, 300.0];
        let teleport = |l: &Cod2Level| l.players[slot].as_ref().unwrap().ps.e_flags & 2;
        let before = teleport(&level);
        level.rt.host.client_spawns.push(SpawnRequest {
            slot,
            origin: at,
            yaw_deg: 0.0,
            angles: [0.0; 3],
            mode,
        });
        level.run_frame(now + 50);
        assert_eq!(
            teleport(&level),
            before,
            "the release and the spawn flip it"
        );
        let p = level.players[slot].as_ref().unwrap();
        assert_eq!(p.ps.origin, Vec3::from(at), "{mode:?}");
        assert_eq!(level.manned_gun(slot), None);
        assert_eq!((p.gunner.busy, p.gunner.viewlocked), (0, 0));
        assert_eq!(p.ps.e_flags & 0x300, 0);
    }
}

#[test]
fn a_freed_gun_lets_its_gunner_go() {
    let Some((mut level, gun, slot, now)) = manned() else {
        return;
    };
    // `delete()` less its `death` notify.
    crate::game::builtins::entity::unlink_and_free(&mut level.rt.host, gun);
    level.run_frame(now + 50);
    let p = level.players[slot].as_ref().unwrap();
    assert_eq!(p.ps.e_flags & 0x300, 0);
    assert_eq!((p.gunner.busy, p.gunner.viewlocked), (0, 0));
    assert!(level.rt.host.turret_ops.is_empty());
}
