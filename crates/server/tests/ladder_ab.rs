//! Our ladder mover against 1.1d's, 1.5b's and UO's: `--probe-ladder 90
//! --save-ladder [turn]` against `client-probes/probe_ladder` on mp_ship. The
//! same cmds run through `cmd::player_step`, free per phase and rebased on
//! retail's playerstate at every snapshot, and every field a snapshot logs is
//! compared to the bit. Older captures log no view and no `vLadderVec`: their
//! body on the rungs takes the normal the probe faced, square into them.

use crate::common;
use common::ladder::{Line, Snap, parse_fixture};
use glam::Vec3;
use std::collections::BTreeMap;
use vcod_common::collision::CollisionWorld;
use vcod_common::movetrace::MoveWorld;
use vcod_common::net::msg::UserCmd;
use vcod_common::net::protocol::ENTITYNUM_NONE;
use vcod_common::pmove::cmd::{self, EventRing};
use vcod_common::pmove::{MoveRules, PlayerState};
use vcod_common::tracetape::Tape;
use vcod_common::weapon::WeaponDef;

use crate::common::tapes;
use vcod_common::net::flags::{PMF_JUMP_HELD, PMF_LADDER};

/// What a capture's script did, and so how much of it there is to hold.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Up and down the rungs.
    Climb,
    /// The view swept past the ladder yaw cap both ways, hanging and on the ground
    /// (cod11-mantle.md, "The ladder yaw cap").
    Turn,
    /// A turn to the rungs, then a walk into them. The 8-unit view trace meets them before
    /// the trace along their normal: `vLadderVec` comes without the ladder flag for a few
    /// snapshots, where 1.1d grabs at once (cod15-movement.md 2).
    Grab,
}

/// Each capture, the world yaw it faced the rungs at, the patch whose server
/// it ran on and its script.
const CAPTURES: &[(&str, f32, MoveRules, Kind)] = &[
    ("mp_ship-dm-ladder.txt", 90.0, MoveRules::V1_1, Kind::Climb),
    (
        "mp_ship-dm-ladder-crowsnest-climb.txt",
        0.0,
        MoveRules::V1_1,
        Kind::Climb,
    ),
    (
        "mp_ship-dm-ladder-crowsnest.txt",
        0.0,
        MoveRules::V1_1,
        Kind::Climb,
    ),
    (
        "mp_ship-dm-ladder-1.5.txt",
        90.0,
        MoveRules::V1_5,
        Kind::Climb,
    ),
    ("mp_ship-dm-ladder-uo.txt", 90.0, MoveRules::Uo, Kind::Climb),
    (
        "mp_ship-dm-ladder-turn.txt",
        90.0,
        MoveRules::V1_1,
        Kind::Turn,
    ),
    (
        "mp_ship-dm-ladder-turn-1.5.txt",
        90.0,
        MoveRules::V1_5,
        Kind::Turn,
    ),
    (
        "mp_ship-dm-ladder-turn-uo.txt",
        90.0,
        MoveRules::Uo,
        Kind::Turn,
    ),
    (
        "mp_ship-dm-ladder-grab-11.txt",
        240.0,
        MoveRules::V1_1,
        Kind::Grab,
    ),
    (
        "mp_ship-dm-ladder-grab-15.txt",
        240.0,
        MoveRules::V1_5,
        Kind::Grab,
    ),
    (
        "mp_ship-dm-ladder-grab-uo.txt",
        240.0,
        MoveRules::Uo,
        Kind::Grab,
    ),
];

/// Retail's playerstate at a snapshot: origin, velocity, ground, the ladder
/// flag and the held weapon.
fn state_from(snap: &Snap, climb_weapon: u8, yaw: f32, rules: MoveRules) -> PlayerState {
    let mut ps = PlayerState::spawn(snap.origin, snap.view.map_or(yaw, |v| v[1]));
    ps.rules = rules;
    ps.velocity = snap.velocity;
    ps.on_ground = snap.ground != ENTITYNUM_NONE;
    ps.ground_entity = snap.ground;
    ps.jump_latched = snap.pm_flags & PMF_JUMP_HELD != 0;
    ps.on_ladder = snap.pm_flags & PMF_LADDER != 0;
    if let Some(lv) = snap.lv {
        ps.ladder_normal = lv;
    } else if ps.on_ladder {
        let yaw = yaw.to_radians();
        ps.ladder_normal = -Vec3::new(yaw.cos(), yaw.sin(), 0.0);
    }
    ps.weapon = snap.weapon;
    ps.weapons_held = 1 << climb_weapon;
    ps
}

/// One body and its `delta_angles` through the server's step.
struct Body {
    ps: PlayerState,
    da: [i32; 3],
    view: [f32; 3],
    st: i32,
}

impl Body {
    fn from(snap: &Snap, climb_weapon: u8, yaw: f32, rules: MoveRules) -> Self {
        Body {
            ps: state_from(snap, climb_weapon, yaw, rules),
            da: snap.da.map(|d| d & 0xffff),
            view: snap.view.unwrap_or([0.0, yaw, 0.0]),
            st: snap.ct,
        }
    }

    fn run(&mut self, c: &UserCmd, world: &MoveWorld, weapons: &[Option<WeaponDef>]) {
        if c.server_time.wrapping_sub(self.st) <= 0 {
            return;
        }
        let mut ring = EventRing::default();
        let (ps, da, view) = (&mut self.ps, &mut self.da, &mut self.view);
        cmd::chop(self.st, c, |step, dt| {
            *view = cmd::player_step(ps, da, &mut ring, step, dt, world, weapons).view;
            ps.jump_latched
        });
        self.st = c.server_time;
    }
}

/// How far our view yaw lands from retail's on the wire, in shorts: 1.1 and 1.5
/// send the float, which must match to the bit, UO a short truncated toward
/// zero (coduo-diff.md 3).
fn view_miss(ours: f32, retail: f32, rules: MoveRules) -> f32 {
    let unit = f64::from(65536.0f32 / 360.0);
    let shorts = |deg: f64| (deg * unit).round() as i64;
    let wrap = |d: i64| ((d.rem_euclid(65536) + 32768) % 65536 - 32768).abs() as f32;
    if rules == MoveRules::Uo {
        return wrap((f64::from(ours) * unit) as i64 - shorts(f64::from(retail)));
    }
    if ours == retail || (ours - retail).abs() == 360.0 {
        0.0
    } else {
        wrap(shorts(f64::from(ours)) - shorts(f64::from(retail))).max(0.5)
    }
}

/// Every field a snapshot logs, as ours misses it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Delta {
    dz: f32,
    dxy: f32,
    dv: f32,
    /// `delta_angles[1]` and the view yaw, in shorts.
    da: i32,
    view: f32,
    ladder_disagrees: bool,
    normal_disagrees: bool,
}

fn delta(b: &Body, retail: &Snap) -> Delta {
    let d = b.ps.origin - retail.origin;
    let wrap = |d: i32| (d.rem_euclid(65536) + 32768) % 65536 - 32768;
    Delta {
        dz: d.z,
        dxy: d.truncate().length(),
        dv: (b.ps.velocity - retail.velocity).length(),
        da: wrap(b.da[1] - (retail.da[1] & 0xffff)).abs(),
        view: retail
            .view
            .map_or(0.0, |v| view_miss(b.view[1], v[1], b.ps.rules)),
        ladder_disagrees: b.ps.on_ladder != (retail.pm_flags & PMF_LADDER != 0),
        normal_disagrees: retail.lv.is_some_and(|lv| b.ps.ladder_normal != lv),
    }
}

struct Row {
    phase: String,
    retail: Snap,
    /// Retail moved `delta_angles[1]` since the snapshot before.
    capped: bool,
    free: Delta,
    rebased: Delta,
    ours_free: PlayerState,
    ours_rebased: PlayerState,
}

impl Row {
    fn off(&self, ours: &PlayerState, d: Delta) -> String {
        let r = &self.retail;
        format!(
            "{} ct={}: retail at {} v {} pm_flags {:#x} lv {:?}, ours at {} v {} lv {}, {d:?}",
            self.phase,
            r.ct,
            r.origin,
            r.velocity,
            r.pm_flags,
            r.lv,
            ours.origin,
            ours.velocity,
            ours.ladder_normal
        )
    }
}

fn replay(
    lines: &[Line],
    yaw: f32,
    rules: MoveRules,
    world: &CollisionWorld,
    weapons: &[Option<WeaponDef>],
) -> Vec<Row> {
    replay_taped(lines, yaw, rules, world, None, weapons)
}

/// [`replay`], its traces recorded on or answered from `tape`.
fn replay_taped(
    lines: &[Line],
    yaw: f32,
    rules: MoveRules,
    world: &CollisionWorld,
    tape: Option<&Tape>,
    weapons: &[Option<WeaponDef>],
) -> Vec<Row> {
    let cmds: Vec<UserCmd> = lines
        .iter()
        .filter_map(|l| match l {
            Line::Cmd(c) => Some(*c),
            _ => None,
        })
        .collect();
    let climb_weapon = cmds.iter().map(|c| c.weapon).find(|&w| w != 0).unwrap_or(0);
    let mw = MoveWorld::new(world, &[], u32::MAX);
    let mw = tape.map_or(mw, |t| mw.with_tape(t));
    let mut next_cmd = 0usize;
    let mut rows = Vec::new();
    let mut phase = String::new();
    let mut fresh_phase = false;
    let mut prev: Option<Snap> = None;
    let mut free: Option<Body> = None;
    for l in lines {
        let s = match l {
            Line::Phase(p) => {
                phase = p.clone();
                fresh_phase = true;
                continue;
            }
            Line::Cmd(_) => continue,
            Line::Snap(s) => s,
        };
        // The capture records cmds from the script's first on, and the
        // snapshot before it may predate a cmd it never wrote.
        if prev.is_none() && s.ct < cmds[0].server_time {
            continue;
        }
        let Some(p) = prev.as_ref() else {
            prev = Some(s.clone());
            next_cmd = cmds.partition_point(|c| c.server_time <= s.ct);
            continue;
        };
        if s.ct <= p.ct {
            continue;
        }
        // The free run starts over at each phase, from the snapshot before
        // the phase's first.
        if fresh_phase || free.is_none() {
            free = Some(Body::from(p, climb_weapon, yaw, rules));
            fresh_phase = false;
        }
        let free = free.as_mut().expect("set above");
        let mut rebased = Body::from(p, climb_weapon, yaw, rules);
        while next_cmd < cmds.len() && cmds[next_cmd].server_time <= s.ct {
            let c = &cmds[next_cmd];
            free.run(c, &mw, weapons);
            rebased.run(c, &mw, weapons);
            next_cmd += 1;
        }
        rows.push(Row {
            phase: phase.clone(),
            retail: s.clone(),
            capped: s.da[1] & 0xffff != p.da[1] & 0xffff,
            free: delta(free, s),
            rebased: delta(&rebased, s),
            ours_free: free.ps,
            ours_rebased: rebased.ps,
        });
        prev = Some(s.clone());
    }
    rows
}

fn load() -> Option<([CollisionWorld; 2], vcod_server::weapons::WeaponTable)> {
    let fs = vcod_common::testing::game_fs()?;
    Some((
        common::both_builds(&fs, "mp_ship", "dm"),
        vcod_server::weapons::WeaponTable::load(&fs, &vcod_server::defs::V1),
    ))
}

fn fixture(name: &str) -> Vec<Line> {
    let path = format!(
        "{}/tests/fixtures/playerstate/{name}",
        vcod_common::manifest_dir!()
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    parse_fixture(&text)
}

#[test]
fn the_ladder_mover_climbs_where_retail_does() {
    let Some((worlds, weapons)) = load() else {
        return;
    };
    // A 1.1 capture replays on 1.1's paks only (a UO install's `main/` is
    // 1.5's).
    let install_11 = vcod_common::testing::game_fs_11().is_some();
    // UO numbers its weapons its own way (`defs::UO`): the capture's climb
    // weapon 12 is the enfield, and its `moveSpeedScale` sets the deck walk.
    let uo_weapons = vcod_common::testing::uo_fs()
        .map(|fs| vcod_server::weapons::WeaponTable::load(&fs, &vcod_server::defs::UO));
    for &(name, yaw, rules, kind) in CAPTURES {
        if rules == MoveRules::V1_1 && !install_11 {
            continue;
        }
        let weapons = match rules {
            MoveRules::Uo => match &uo_weapons {
                Some(w) => w,
                None => continue,
            },
            _ => &weapons,
        };
        println!("{name}");
        let world = &worlds[usize::from(rules.v15())];
        let rows = replay(&fixture(name), yaw, rules, world, weapons.defs());
        check(name, kind, &rows);
    }
}

/// Every row matches to the bit on all three servers (docs/research/cod11-mantle.md,
/// "Ladders").
fn check(name: &str, kind: Kind, rows: &[Row]) {
    let (snaps, of) = match kind {
        Kind::Climb => (150, rows.len()),
        Kind::Turn => (300, rows.len()),
        // The snapshots past the turn, when the walk starts.
        Kind::Grab => (
            40,
            rows.iter()
                .filter(|r| matches!(r.phase.as_str(), "walk" | "hold"))
                .count(),
        ),
    };
    assert!(of > snaps, "{name}: only {of} snapshots");
    if kind == Kind::Turn {
        let pushes = rows.iter().filter(|r| r.capped).count();
        assert!(
            pushes > 40,
            "{name}: the capture caps on only {pushes} snapshots"
        );
    }
    for r in rows {
        assert!(
            r.rebased == Delta::default(),
            "{name} rebased {}",
            r.off(&r.ours_rebased, r.rebased)
        );
        assert!(
            r.free == Delta::default(),
            "{name} free {}",
            r.off(&r.ours_free, r.free)
        );
    }
}

/// 59.375 units/s level, `pm_ladderScale` 0.5 x upscale 0.625 x 190, and 95 at the clamp
/// (cod11-mantle.md, "Ladders"). The wire velocity is `SnapVector`'s, so 59.375 reads 59.
#[test]
fn retail_climbs_at_the_level_and_clamped_rates() {
    for name in [CAPTURES[0].0, CAPTURES[3].0, CAPTURES[4].0] {
        let lines = fixture(name);
        let mut phase = "";
        let mut seen: BTreeMap<&str, Vec<f32>> = BTreeMap::new();
        for l in &lines {
            match l {
                Line::Phase(p) => phase = p,
                Line::Snap(s) if s.pm_flags & PMF_LADDER != 0 => {
                    seen.entry(phase).or_default().push(s.velocity.z)
                }
                _ => {}
            }
        }
        let settled = |p: &str| -> f32 {
            let v = &seen[p];
            v[v.len() / 2]
        };
        assert_eq!(settled("up-level"), 59.0, "{name}");
        assert_eq!(settled("up-look-up"), 95.0, "{name}");
        assert_eq!(settled("down-look-down"), -95.0, "{name}");
        assert_eq!(settled("down-back"), -59.0, "{name}");
    }
}

const TAPED_WEAPONS: &str = "weapons-ladder-1.1.txt";

/// Rows as the tape's header keeps them: the replay must give them back.
fn summary(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| {
            format!(
                "row {} {} free {:?} rebased {:?}",
                r.phase, r.retail.ct, r.free, r.rebased
            )
        })
        .collect()
}

/// Off its trace tape (docs/dev/testing.md, "Trace tapes"), which
/// `RECORD_TAPES=1` with `COD_DIR` at 1.1 records.
#[test]
fn the_taped_ladder_climbs_without_the_paks() {
    let (name, yaw, rules, kind) = CAPTURES[0];
    let lines = fixture(name);
    if tapes::recording() {
        let fs = vcod_common::testing::game_fs_11().expect("RECORD_TAPES needs COD_DIR at 1.1");
        let ([world, _], weapons) = load().unwrap();
        let tape = Tape::record();
        let rows = replay_taped(&lines, yaw, rules, &world, Some(&tape), weapons.defs());
        let mut header = vec![
            format!("{name} replayed under V1_1 on mp_ship by ladder_ab.rs"),
            "RECORD_TAPES=1 rewrites it (docs/dev/testing.md, \"Trace tapes\")".to_owned(),
        ];
        header.extend(summary(&rows));
        std::fs::write(tapes::tape_path(name), tape.text(&header)).unwrap();
        let carried = lines
            .iter()
            .filter_map(|l| match l {
                Line::Cmd(c) => Some(usize::from(c.weapon)),
                Line::Snap(s) => Some(usize::from(s.weapon)),
                Line::Phase(_) => None,
            })
            .collect();
        tapes::write_weapons(&fs, &vcod_server::defs::V1.weapons, &carried, TAPED_WEAPONS);
        println!("{name}: {} queries", tape.len());
    }
    let weapons = tapes::read_weapons(TAPED_WEAPONS);
    let world = vcod_common::collision::test_world(&[]);
    let text = std::fs::read_to_string(tapes::tape_path(name)).unwrap();
    let tape = Tape::replay(&text);
    let rows = replay_taped(&lines, yaw, rules, &world, Some(&tape), &weapons);
    assert_eq!(tape.remaining(), 0, "{name}: queries left on the tape");
    assert_eq!(
        summary(&rows),
        tapes::recorded(&text, &["row "]),
        "{name}: not the recorded rows"
    );
    check(name, kind, &rows);
}
