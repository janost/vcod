//! The client's predictor against retail's mover under each patch's rules.
//!
//! A third half replays United Offensive's sprint and bipod capture
//! (`the_predictor_replays_uo_sprint_and_bipod`, below) under UO's rules.
//!
//! The fixtures are `--save-slope --probe-moves` runs of one movement script
//! (`moves_script` in `crates/client/src/probe/scripts.rs`: jumps inside and past
//! 1.5's jump penalty, crouch, prone, the prone press while running,
//! strafes, hip and sighted shots) against the retail 1.1d server and the
//! retail 1.5b server, tagged `moves-1.1` and `moves-1.5`, and two
//! `--probe-turns` runs (prone turns where the legs meet the
//! kerb, a turn past the yaw cap, lean, sighted and crouched gaits), tagged
//! `turns-1.1` and `turns-1.5`. Every snapshot
//! carries its whole decoded playerstate, so each one is rebuilt through
//! `predict::from_wire` under the capture's protocol, the cmds up to the
//! next snapshot's `commandTime` are run through `predict::run_cmd`, and the
//! prediction is compared field by field with the next snapshot rebuilt the
//! same way. The 1.5 capture is also replayed under 1.1's rules, which it
//! must fail: that is what shows the gate can tell the two apart.
//!
//! `MOVES_REPORT=1` prints every miss, `MOVES_TRACE=<commandTime>` the
//! prediction cmd by cmd up to that snapshot, `MOVES_EXACT=1` how many
//! snapshots' origins match retail's to the bit, and `MOVES_INEXACT=1`
//! each one that does not.
//!
//! Needs `COD_DIR`; without the paks it returns early, save the taped
//! replays at the end (docs/dev/testing.md, "Trace tapes").

use std::collections::{BTreeMap, HashMap};
use vcod_common::collision::CollisionWorld;
use vcod_common::movetrace::{ContentsBox, MoveWorld};
use vcod_common::net::event_ids::EV_PAIN;
use vcod_common::net::msg::{self, NULL_USERCMD, UserCmd};
use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};
use vcod_common::patch::Arith;
use vcod_common::pmove::predict::{self, Predicted};
use vcod_common::pmove::{MoveRules, Stance};
use vcod_common::testing::SlopeLine;
use vcod_common::tracetape::Tape;

use crate::common::tapes;
use vcod_common::weapon::WeaponDef;
use vcod_common::x87::angle_subtract;

static FIXTURE_DIR: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/tests/fixtures/playerstate");

/// Retail's configstring 7 on mp_carentan dm; 1.5b sends the same list
/// (docs/research/cod15-protocol-diff.md, section 7).
fn retail_cs7() -> &'static str {
    include_str!("fixtures/configstrings/mp_carentan-dm.txt")
        .lines()
        .find_map(|l| l.strip_prefix("7 "))
        .expect("configstring 7 in the fixture")
}

fn load_world(fs: &vcod_common::pk3::Pk3Fs, map: &str) -> (CollisionWorld, String) {
    let bsp_path = fs.resolve_map(map).expect("map in the mounted paks");
    let bsp = vcod_common::bsp::parse(&fs.read(&bsp_path).expect("read the bsp")).expect("parse");
    let world =
        CollisionWorld::with_statics(&bsp, &vcod_common::props::static_models(fs, &bsp.entities));
    (world, bsp.entities.clone())
}

/// A `--save-slope` line, less what these gates do not read.
enum Line {
    Cmd(UserCmd),
    /// The playerstate, and in a UO seat its vehicle's angles (`vang`).
    Snap(Box<msg::PlayerState>, Option<[f32; 3]>),
}

fn parse(p: &Cod1Wire, text: &str) -> Vec<Line> {
    vcod_common::testing::parse_slope(p, text)
        .into_iter()
        .map(|l| match l {
            SlopeLine::Cmd(c) => Line::Cmd(c),
            SlopeLine::Snap(s) => Line::Snap(Box::new(s.ps), s.vang),
        })
        .collect()
}

/// One compared field: its name and its value on each side, printed.
type Field = (&'static str, String, String);

/// The fields prediction draws from, predicted against retail's next
/// snapshot. Floats compare within `eps`; the rest exactly.
fn compare(pred: &Predicted, truth: &Predicted) -> Vec<Field> {
    let mut bad = Vec::new();
    let mut f = |name: &'static str, a: f32, b: f32, eps: f32| {
        if (a - b).abs() > eps {
            bad.push((name, format!("{a}"), format!("{b}")));
        }
    };
    let (a, b) = (&pred.ps, &truth.ps);
    // In a UO seat the vehicle carries the body after pmove
    // (`G_PlayerVehiclePositionAndBlend`), and nothing writes the velocity.
    if a.seat.is_none() && b.seat.is_none() {
        let d = a.origin - b.origin;
        f("origin.xy", d.truncate().length(), 0.0, 0.0);
        f("origin.z", d.z, 0.0, 0.0);
        let dv = a.velocity - b.velocity;
        f("velocity", dv.length(), 0.0, 0.0);
    }
    f("viewHeightCurrent", a.view_height(), b.view_height(), 0.0);
    f("fJumpPeak", a.jump_origin_z, b.jump_origin_z, 0.01);
    f(
        "aimSpreadScale",
        a.aim_spread_scale,
        b.aim_spread_scale,
        0.5,
    );
    f(
        "fWeaponPosFrac",
        a.weapon_pos_frac,
        b.weapon_pos_frac,
        0.001,
    );
    f("pm_time", a.knockback_ms, b.knockback_ms, 0.5);
    f("proneDirection", a.prone_direction, b.prone_direction, 1e-6);
    // At the cap of a UO bipod or seat retail's view lies less than a short under ours.
    let view_eps = if a.rules == MoveRules::Uo {
        0.0055
    } else {
        1.6e-5
    };
    for (name, a, b, eps) in [
        (
            "proneDirectionPitch",
            a.prone_direction_pitch,
            b.prone_direction_pitch,
            3.1e-5,
        ),
        (
            "proneTorsoPitch",
            a.prone_torso_pitch,
            b.prone_torso_pitch,
            3.1e-5,
        ),
        (
            "viewangles[0]",
            a.pitch.to_degrees(),
            b.pitch.to_degrees(),
            view_eps,
        ),
        (
            "viewangles[1]",
            a.yaw.to_degrees(),
            b.yaw.to_degrees(),
            view_eps,
        ),
    ] {
        f(name, angle_subtract(a, b), 0.0, eps);
    }
    let (ab, bb) = (a.prone_body, b.prone_body);
    f("fTorsoHeight", ab.torso_height, bb.torso_height, 0.0);
    f("fTorsoPitch", ab.torso_pitch, bb.torso_pitch, 0.0);
    f("fWaistPitch", ab.waist_pitch, bb.waist_pitch, 0.0);
    // Only 1.5's rules step the target; 1.1's set it with the flags.
    if a.rules.v15() {
        f("viewHeightTarget", a.view_target, b.view_target, 0.0);
    }
    if a.rules == MoveRules::Uo {
        f("fatigueScale", a.fatigue, b.fatigue, 1e-4);
    }
    let uo = a.rules == MoveRules::Uo;
    let mut e = |name: &'static str, a: i64, b: i64| {
        if a != b {
            bad.push((name, a.to_string(), b.to_string()));
        }
    };
    e(
        "groundEntityNum",
        a.ground_entity_num().into(),
        b.ground_entity_num().into(),
    );
    let stance = |s: Stance| s as i64;
    e("stance", stance(a.stance), stance(b.stance));
    e("ducked", a.ducked.into(), b.ducked.into());
    e("prone_dive", a.prone_dive.into(), b.prone_dive.into());
    e("jump_latched", a.jump_latched.into(), b.jump_latched.into());
    e("jump_penalty", a.jump_penalty.into(), b.jump_penalty.into());
    e(
        "knockback_flags",
        a.knockback_flags.into(),
        b.knockback_flags.into(),
    );
    e(
        "jumpTime",
        (pred.command_time as f32 - a.since_jump_ms) as i64,
        (truth.command_time as f32 - b.since_jump_ms) as i64,
    );
    e(
        "viewHeightLerpTime",
        pred.view_lerp_start.into(),
        truth.view_lerp_start.into(),
    );
    e(
        "viewHeightLerpTarget",
        a.view_lerp_target as i64,
        b.view_lerp_target as i64,
    );
    e("weaponstate", a.weaponstate.into(), b.weaponstate.into());
    e("weapAnim", a.weap_anim.into(), b.weap_anim.into());
    e("ads", a.ads_active.into(), b.ads_active.into());
    e("sprinting", a.sprinting.into(), b.sprinting.into());
    e("winded", a.winded.into(), b.winded.into());
    e(
        "lastSprintTime",
        a.last_sprint_time.into(),
        b.last_sprint_time.into(),
    );
    e(
        "weaponTime",
        a.weapon_time_ms.into(),
        b.weapon_time_ms.into(),
    );
    e("bobCycle", a.bob_cycle.into(), b.bob_cycle.into());
    // UO's cook (the fuse, the trigger's pin, the spoon and throw events)
    // and its winded breaths.
    if uo {
        e(
            "grenadeTimeLeft",
            a.grenade_time_left_ms.into(),
            b.grenade_time_left_ms.into(),
        );
        e(
            "weaponDelay",
            a.weapon_delay_ms.into(),
            b.weapon_delay_ms.into(),
        );
        e("eventSequence", pred.ring.seq.into(), truth.ring.seq.into());
        e(
            "iFatigueSoundTime",
            a.fatigue_sound_time.into(),
            b.fatigue_sound_time.into(),
        );
    }
    e("movementDir", a.movement_dir.into(), b.movement_dir.into());
    for (i, name) in ["delta_angles[0]", "delta_angles[1]"]
        .into_iter()
        .enumerate()
    {
        e(
            name,
            pred.delta_angles[i].into(),
            truth.delta_angles[i].into(),
        );
    }
    bad
}

/// Per field, the snapshots predicted wrong, and how many were compared.
struct Report {
    compared: usize,
    /// Snapshots whose predicted origin is retail's to the bit, past the
    /// gate's tolerance: what `MOVES_EXACT=1` prints, the measure for an
    /// arithmetic port too small for `compare` to see.
    exact: usize,
    misses: BTreeMap<&'static str, Vec<String>>,
}

impl Report {
    fn count(&self, field: &str) -> usize {
        self.misses.get(field).map_or(0, Vec::len)
    }
}

/// The cmd that ran to a snapshot the capture holds none for (the first, sent
/// before the probe logged): its angles are the view less `delta_angles`,
/// which `PM_UpdateViewAngles` composed them from, and its sight bit is
/// `fWeaponPosFrac != 0`, as `SV_UserMove`'s base cmd (docs/protocol-1.1.md,
/// "The base cmd is built from the playerstate").
fn base_cmd(p: &Cod1Wire, w: &msg::PlayerState) -> UserCmd {
    let view = w.viewangles(p);
    let short = |i: usize| {
        let delta = w.field_i32(p, &format!("delta_angles[{i}]"));
        ((view[i] * vcod_common::pmove::cmd::ANGLE2SHORT).round() as i32 - delta) & 0xffff
    };
    let ads = w.field_f32(p, "fWeaponPosFrac") != 0.0;
    UserCmd {
        server_time: w.field_i32(p, "commandTime"),
        angles: [short(0), short(1), short(2)],
        buttons: if ads { msg::BUTTON_ADS } else { 0 },
        ..NULL_USERCMD
    }
}

/// Each snapshot rebuilt and predicted to the next one under `rules`.
fn replay(
    p: &Cod1Wire,
    rules: MoveRules,
    lines: &[Line],
    world: &CollisionWorld,
    weapons: &[Option<WeaponDef>],
) -> Report {
    replay_taped(p, rules, lines, world, None, &[], weapons)
}

/// [`replay`], its traces recorded on or answered from `tape`, its point
/// contents meeting `mounts` as the server's do ([`script_mounts`]).
fn replay_taped(
    p: &Cod1Wire,
    rules: MoveRules,
    lines: &[Line],
    world: &CollisionWorld,
    tape: Option<&Tape>,
    mounts: &[ContentsBox],
    weapons: &[Option<WeaponDef>],
) -> Report {
    let cmds: Vec<UserCmd> = lines
        .iter()
        .filter_map(|l| match l {
            Line::Cmd(c) => Some(*c),
            _ => None,
        })
        .collect();
    // A capture can hold two cmds stamped alike; the server runs the first
    // and drops the second (`SV_UserMove`'s `lastUsercmd` test), so the
    // first is the one a snapshot's `commandTime` names.
    let mut by_time: HashMap<i32, UserCmd> = HashMap::new();
    for c in &cmds {
        by_time.entry(c.server_time).or_insert(*c);
    }
    let rebuild = |(w, vang): (&msg::PlayerState, Option<[f32; 3]>)| {
        let ct = w.field_i32(p, "commandTime");
        let base = by_time.get(&ct).copied().unwrap_or_else(|| base_cmd(p, w));
        let mut pred = predict::from_wire(p, w, Some(&base));
        pred.ps.rules = rules;
        if let (Some(seat), Some(a)) = (&mut pred.ps.seat, vang) {
            seat.angles = a;
        }
        pred
    };
    let snaps: Vec<(&msg::PlayerState, Option<[f32; 3]>)> = lines
        .iter()
        .filter_map(|l| match l {
            Line::Snap(s, vang) => Some((&**s, *vang)),
            _ => None,
        })
        .collect();
    world.set_arith(if rules.v15() {
        Arith::Stored
    } else {
        Arith::Kept
    });
    let mw = MoveWorld::bare(world).with_boxes(mounts);
    let mw = tape.map_or(mw, |t| mw.with_tape(t));
    let mut report = Report {
        compared: 0,
        exact: 0,
        misses: BTreeMap::new(),
    };
    for pair in snaps.windows(2) {
        let (from, to) = (rebuild(pair[0]), rebuild(pair[1]));
        if to.command_time <= from.command_time {
            continue;
        }
        let from_seq = from.ring.seq;
        let mut pred = from;
        let trace = std::env::var("MOVES_TRACE")
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            == Some(to.command_time);
        for c in cmds
            .iter()
            .filter(|c| c.server_time > from.command_time && c.server_time <= to.command_time)
        {
            predict::run_cmd(&mut pred, c, &mw, weapons);
            if trace {
                println!(
                    "  st {} sf {:#x} origin {} vel {} ground {} pm_time {} bob {} yaw {} pdir {} da {:?} spread {}",
                    c.server_time,
                    pred.ps.ground_surface_flags,
                    pred.ps.origin,
                    pred.ps.velocity,
                    pred.ps.on_ground,
                    pred.ps.knockback_ms,
                    pred.ps.bob_cycle,
                    pred.ps.yaw.to_degrees(),
                    pred.ps.prone_direction,
                    pred.delta_angles,
                    pred.ps.aim_spread_scale
                );
            }
        }
        if pred.command_time != to.command_time {
            // The cmd that ended the frame was not captured.
            continue;
        }
        server_writes(p, &mut pred, (&from, pair[0].0), (&to, pair[1].0));
        report.compared += 1;
        if pred.ps.origin == to.ps.origin {
            report.exact += 1;
        } else if std::env::var_os("MOVES_INEXACT").is_some() {
            println!(
                "inexact ct {} ours {} retail {} d {} vel {} ground {}",
                to.command_time,
                pred.ps.origin,
                to.ps.origin,
                pred.ps.origin - to.ps.origin,
                to.ps.velocity,
                to.ps.on_ground
            );
        }
        let mut bad = compare(&pred, &to);
        // UO's new events by id, both rings in 1.1's numbering: the spoon, the throw,
        // the breaths and the sprint's own footsteps.
        if rules == MoveRules::Uo && pred.ring.seq == to.ring.seq {
            let gained = (to.ring.seq - from_seq) & 0xff;
            for k in (to.ring.seq - gained.min(4))..to.ring.seq {
                let slot = (k & 3) as usize;
                let theirs = to.ring.events[slot];
                if pred.ring.events[slot] != theirs {
                    bad.push((
                        "events",
                        pred.ring.events[slot].to_string(),
                        theirs.to_string(),
                    ));
                }
            }
        }
        for (name, ours, theirs) in bad {
            report.misses.entry(name).or_default().push(format!(
                "ct {}: ours {ours} retail {theirs}",
                to.command_time
            ));
        }
    }
    report
}

/// What the server writes between two snapshots past the cmds, which no
/// predictor runs (retail's cgame mispredicts both), applied to `pred` from
/// what the later snapshot `to` shows of its inputs. `vehicle_ab` compares
/// the server's own writes (coduo-vehicles.md 7, 11.3).
/// - A seat change (`nextvehslot`): `SetClientViewAngle` (game 0x44301)
///   writes the new seat's view and `delta_angles` as it less the last
///   cmd's angles; the seat's view is the hull's tag, so `to`'s stand in.
/// - A new `damageEvent`: `P_DamageFeedback` (game 0x3f65a) adds its
///   `damageCount` to `aimSpreadScale` and raises `EV_PAIN`, whose parm
///   (the health left) is `to`'s.
fn server_writes(
    p: &Cod1Wire,
    pred: &mut Predicted,
    (from, from_w): (&Predicted, &msg::PlayerState),
    (to, to_w): (&Predicted, &msg::PlayerState),
) {
    if let (Some(a), Some(b)) = (&from.ps.seat, &to.ps.seat)
        && a.pos != b.pos
    {
        pred.delta_angles = to.delta_angles;
        (pred.ps.pitch, pred.ps.yaw) = (to.ps.pitch, to.ps.yaw);
    }
    let event = |w: &msg::PlayerState| w.field_i32(p, "damageEvent");
    if event(from_w) != event(to_w) {
        let count = to_w.field_i32(p, "damageCount") as f32;
        pred.ps.aim_spread_scale = (pred.ps.aim_spread_scale + count).min(255.0);
        let slot = (to.ring.seq.wrapping_sub(1) & 3) as usize;
        if to.ring.events[slot] == EV_PAIN {
            pred.ring.add(EV_PAIN, to.ring.parms[slot]);
        }
    }
}

fn print(name: &str, r: &Report) {
    println!("{name}: {} snapshots compared", r.compared);
    if std::env::var_os("MOVES_EXACT").is_some() {
        println!(
            "exact {name}: origin to the bit {} of {}",
            r.exact, r.compared
        );
    }
    for (field, misses) in &r.misses {
        println!("  {field}: {} wrong, first {}", misses.len(), misses[0]);
        if std::env::var_os("MOVES_REPORT").is_some() {
            for m in misses {
                println!("    {m}");
            }
        }
    }
}

struct Capture {
    file: &'static str,
    protocol: &'static Cod1Wire,
    rules: MoveRules,
}

const CAPTURES: &[Capture] = &[
    Capture {
        file: MOVES_1_1,
        protocol: &PROTOCOL_V1,
        rules: MoveRules::V1_1,
    },
    Capture {
        file: MOVES_1_5,
        protocol: &PROTOCOL_V6,
        rules: MoveRules::V1_5,
    },
    Capture {
        file: TURNS_1_1,
        protocol: &PROTOCOL_V1,
        rules: MoveRules::V1_1,
    },
    Capture {
        file: TURNS_1_5,
        protocol: &PROTOCOL_V6,
        rules: MoveRules::V1_5,
    },
    Capture {
        file: SPRINGFIELD_1_1,
        protocol: &PROTOCOL_V1,
        rules: MoveRules::V1_1,
    },
    Capture {
        file: SPRINGFIELD_HELD_1_1,
        protocol: &PROTOCOL_V1,
        rules: MoveRules::V1_1,
    },
    Capture {
        file: SPEEDGRAV_1_1,
        protocol: &PROTOCOL_V1,
        rules: MoveRules::V1_1,
    },
    Capture {
        file: SPEEDGRAV_1_5,
        protocol: &PROTOCOL_V6,
        rules: MoveRules::V1_5,
    },
    Capture {
        file: TALK_1_1,
        protocol: &PROTOCOL_V1,
        rules: MoveRules::V1_1,
    },
    Capture {
        file: TALK_1_5,
        protocol: &PROTOCOL_V6,
        rules: MoveRules::V1_5,
    },
    Capture {
        file: PRONEMOVE_1_1,
        protocol: &PROTOCOL_V1,
        rules: MoveRules::V1_1,
    },
    Capture {
        file: PRONEMOVE_1_5,
        protocol: &PROTOCOL_V6,
        rules: MoveRules::V1_5,
    },
    Capture {
        file: ROUTE_8MS_1_1,
        protocol: &PROTOCOL_V1,
        rules: MoveRules::V1_1,
    },
    Capture {
        file: ROUTE_25MS_1_1,
        protocol: &PROTOCOL_V1,
        rules: MoveRules::V1_1,
    },
    Capture {
        file: PRONE_STREET_1_1,
        protocol: &PROTOCOL_V1,
        rules: MoveRules::V1_1,
    },
    Capture {
        file: PRONE_MOUND_1_1,
        protocol: &PROTOCOL_V1,
        rules: MoveRules::V1_1,
    },
];

/// The `--probe-pvs` route over the map's grades with the sight held.
const ROUTE_8MS_1_1: &str = "mp_carentan-dm-slope-8ms.txt";
const ROUTE_25MS_1_1: &str = "mp_carentan-dm-slope-25ms.txt";
/// `--probe-prone`: crawls, dives and a turn past the yaw cap
/// (cod11-mantle.md, "What the prone crawl capture measured").
const PRONE_STREET_1_1: &str = "mp_carentan-dm-slope-8ms-prone-street-1.1.txt";
const PRONE_MOUND_1_1: &str = "mp_carentan-dm-slope-8ms-prone-mound-1.1.txt";
const MOVES_1_1: &str = "mp_carentan-dm-slope-8ms-moves-1.1.txt";
const MOVES_1_5: &str = "mp_carentan-dm-slope-8ms-moves-1.5.txt";
const TURNS_1_1: &str = "mp_carentan-dm-slope-8ms-turns-1.1.txt";
const TURNS_1_5: &str = "mp_carentan-dm-slope-8ms-turns-1.5.txt";
/// The moves script with a bolt-action (`--probe-weapon springfield_mp`):
/// each shot's rechamber opens one cmd after its `fireTime` runs out
/// (cod11-combat.md 1.4).
const SPRINGFIELD_1_1: &str = "mp_carentan-dm-slope-8ms-springfield-1.1.txt";
/// The autofire script with the same bolt-action (`--probe-autofire
/// --probe-weapon springfield_mp`): the trigger held through each shot's
/// `fireTime` and its rechamber, so the latch meets states 3 and 4
/// (cod11-combat.md 1.4).
const SPRINGFIELD_HELD_1_1: &str = "mp_carentan-dm-slope-8ms-springfield-held-1.1.txt";
/// The moves script at `ps.speed` 250 and `ps.gravity` 400
/// (`client-probes/probe_speedgrav`: `g_speed 250` on 1.1d, a script
/// `maxspeed` on 1.5b and UO, `g_gravity` set after the load;
/// cod15-movement.md, "ps.speed" and "ps.gravity").
const SPEEDGRAV_1_1: &str = "mp_carentan-dm-slope-8ms-speedgrav-1.1.txt";
const SPEEDGRAV_1_5: &str = "mp_carentan-dm-slope-8ms-speedgrav-1.5.txt";
const SPEEDGRAV_UO: &str = "mp_carentan-dm-slope-8ms-speedgrav-uo.txt";
/// The talk script (`--probe-talk`): the talk bit over the sight, a run, a
/// shot, a jump, a crouch and a prone crawl. 1.1 drops the sight under it,
/// 1.5 and UO keep it (cod15-movement.md 5, "The talk button").
const TALK_1_1: &str = "mp_carentan-dm-slope-8ms-talk-1.1.txt";
const TALK_1_5: &str = "mp_carentan-dm-slope-8ms-talk-1.5.txt";
const TALK_UO: &str = "mp_carentan-dm-slope-8ms-talk-uo.txt";
/// The prone move key (`--probe-pronemove rifle`, springfield_mp): pressed prone under the
/// sight, in a rechamber and in a swing's windup, which
/// `PM_InteruptWeaponWithProneMove` answers per patch (cod11-combat.md
/// 1.13), then a prone press from a crouched walk back.
const PRONEMOVE_1_1: &str = "mp_carentan-dm-slope-8ms-pronemove-rifle-1.1.txt";
const PRONEMOVE_1_5: &str = "mp_carentan-dm-slope-8ms-pronemove-rifle-1.5.txt";
const PRONEMOVE_UO: &str = "mp_carentan-dm-slope-8ms-pronemove-rifle-uo.txt";
/// The same on UO's bipod and binoculars (`--probe-pronemove lmg`,
/// mg30cal_mp).
const PRONEMOVE_LMG_UO: &str = "mp_carentan-dm-slope-8ms-pronemove-lmg-uo.txt";
/// The bipod deployed standing on a script mount after a prone up the
/// mound and one down it (`--probe-pronemove deploy`, mg30cal_mp,
/// `client-probes/probe_uofoot` at `probe_spot mound`), pitched past the
/// clamp: centred on the stale `proneTorsoPitch` each prone left
/// (coduo-movement.md 7).
const PRONEMOVE_DEPLOY_UO: &str = "mp_carentan-dm-slope-8ms-pronemove-deploy-uo.txt";
/// The same crouched on a crouched script mount (`--probe-pronemove
/// deploy-crouch`, `probe_spot moundcrouch`).
const PRONEMOVE_DEPLOY_CROUCH_UO: &str = "mp_carentan-dm-slope-8ms-pronemove-deploy-crouch-uo.txt";

/// Fields a capture's replay may miss, with how many snapshots and why.
/// The 1.5 captures replay under 1.5b's stored arithmetic
/// (cod15-movement.md 7).
const GAPS: &[(&str, &str, &[i32])] = &[
    // One short (0.0055 degrees) under retail's.
    (PRONE_MOUND_1_1, "proneDirectionPitch", &[40999]),
    (PRONE_MOUND_1_1, "fTorsoPitch", &[86833, 86899]),
];

fn setup() -> Option<(CollisionWorld, Vec<Option<WeaponDef>>)> {
    let fs = vcod_common::testing::game_fs()?;
    let weapons = vcod_common::weapon_table::from_configstring(&fs, retail_cs7());
    let (world, entities) = load_world(&fs, "mp_carentan");
    world.unlink_script_brushes(&entities, "dm");
    Some((world, weapons))
}

#[test]
fn the_predictor_replays_each_patch_under_its_own_rules() {
    let Some((world, weapons)) = setup() else {
        return;
    };
    let mut failures = Vec::new();
    // A 1.1 capture replays on 1.1's paks only: the springfield's file
    // differs on 1.5's (its sight's lerp), and a UO install's `main/` is
    // 1.5's.
    let install_11 = vcod_common::testing::game_fs_11().is_some();
    for c in CAPTURES {
        if c.rules == MoveRules::V1_1 && !install_11 {
            continue;
        }
        // And a 1.5 springfield capture on 1.5's.
        if c.file == PRONEMOVE_1_5 && install_11 {
            continue;
        }
        let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{}", c.file)).unwrap();
        let r = replay(
            c.protocol,
            c.rules,
            &parse(c.protocol, &text),
            &world,
            &weapons,
        );
        print(c.file, &r);
        // The held-trigger script is 12 s against the moves script's 60,
        // the prone move key's 25.
        let floor = if c.file == SPRINGFIELD_HELD_1_1 {
            200
        } else if c.file == PRONEMOVE_1_1 || c.file == PRONEMOVE_1_5 {
            400
        } else {
            500
        };
        assert!(
            r.compared > floor,
            "{}: only {} snapshots",
            c.file,
            r.compared
        );
        let gaps = gaps_of(GAPS, c.file);
        failures.extend(
            over(&r, &gaps)
                .into_iter()
                .map(|f| format!("{}: {f}", c.file)),
        );
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The 1.5 capture under 1.1's rules: the jump penalty, the missing dive
/// and the stepped eye put the body and the eye off on enough snapshots
/// that the gate above would fail.
#[test]
fn the_1_5_capture_fails_under_1_1_rules() {
    let Some((world, weapons)) = setup() else {
        return;
    };
    let c = &CAPTURES[1];
    let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{}", c.file)).unwrap();
    let r = replay(
        c.protocol,
        MoveRules::V1_1,
        &parse(c.protocol, &text),
        &world,
        &weapons,
    );
    print("1.5 under 1.1 rules", &r);
    let off: usize = [
        "origin.xy",
        "origin.z",
        "velocity",
        "viewHeightCurrent",
        "pm_time",
    ]
    .iter()
    .map(|f| r.count(f))
    .sum();
    assert!(off > 50, "{off}");

    // The turns capture: 1.1's swing takes the legs where 1.5's search
    // refuses them, and 1.1 has no view pull.
    let c = &CAPTURES[3];
    let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{}", c.file)).unwrap();
    let r = replay(
        c.protocol,
        MoveRules::V1_1,
        &parse(c.protocol, &text),
        &world,
        &weapons,
    );
    print("1.5 turns under 1.1 rules", &r);
    let off = r.count("proneDirection") + r.count("delta_angles[1]");
    assert!(off > 20, "{off}");
}

/// Each talk capture under the other patch's rules: the sight under the
/// talk bit is the one thing the scripts tell apart, so the ADS fraction
/// and `pm_flags` miss on every talking snapshot of a sighted phase.
#[test]
fn the_talk_captures_fail_under_the_other_rules() {
    let Some((world, weapons)) = setup() else {
        return;
    };
    let install_11 = vcod_common::testing::game_fs_11().is_some();
    for (file, protocol, rules) in [
        (TALK_1_1, &PROTOCOL_V1, MoveRules::V1_5),
        (TALK_1_5, &PROTOCOL_V6, MoveRules::V1_1),
    ] {
        if protocol.transport.version == 1 && !install_11 {
            continue;
        }
        let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{file}")).unwrap();
        let r = replay(protocol, rules, &parse(protocol, &text), &world, &weapons);
        print(&format!("{file} under {rules:?}"), &r);
        let off = r.count("fWeaponPosFrac") + r.count("pm_flags");
        assert!(off > 20, "{file}: {off}");
    }
}

/// United Offensive's prone move key (`PRONEMOVE_UO`, `PRONEMOVE_LMG_UO`):
/// UO keeps a rechamber and drops a bipod's or the binoculars' raise and
/// lowering; and a standing and a crouched deploy's pitch clamp
/// (`PRONEMOVE_DEPLOY_UO`, `PRONEMOVE_DEPLOY_CROUCH_UO`).
/// Needs `COD_DIR` at a UO install.
#[test]
fn the_predictor_replays_uo_prone_moves() {
    let mut failures = Vec::new();
    for file in [
        PRONEMOVE_UO,
        PRONEMOVE_LMG_UO,
        PRONEMOVE_DEPLOY_UO,
        PRONEMOVE_DEPLOY_CROUCH_UO,
    ] {
        let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{file}")).unwrap();
        let Some((world, weapons)) = uo_setup(&text, "mp_carentan") else {
            return;
        };
        let r = replay_taped(
            &PROTOCOL_V22,
            MoveRules::Uo,
            &parse(&PROTOCOL_V22, &text),
            &world,
            None,
            &script_mounts(file),
            &weapons,
        );
        print(file, &r);
        assert!(r.compared > 400, "{file}: only {} snapshots", r.compared);
        let gaps = gaps_of(PRONEMOVE_GAPS, file);
        failures.extend(over(&r, &gaps).into_iter().map(|f| format!("{file}: {f}")));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Fields the prone move captures' replays may miss, per capture. None
/// since the replay's point contents meet the script mount
/// ([`script_mounts`]).
const PRONEMOVE_GAPS: &[(&str, &str, &[i32])] = &[];

/// The `spawnTriggerMount` box `client-probes/probe_uofoot` linked for the
/// capture `file`, as the server's pmove point contents meet it
/// (`trap_PointContents`, game.mp.uo 0x7443a, coduo-movement.md 11.1). The
/// trigger reaches no client, so the predictor alone deploys a crouched one
/// standing for a snapshot off hint 7 value 0, as the retail cgame does;
/// the capture is the server's pmove, which deploys it crouched.
fn script_mounts(file: &str) -> Vec<ContentsBox> {
    let mount = |mins: [f32; 3], maxs: [f32; 3], crouch: bool| ContentsBox {
        mins: mins.into(),
        maxs: maxs.into(),
        contents: vcod_server::game::trigger::mount_contents(crouch, false) as u32,
    };
    // probe_spot mound and moundcrouch on mp_carentan, mount on mp_foy.
    let mound = ([-244.0, 30.0, -20.0], [-204.0, 52.0, 120.0]);
    match file {
        PRONEMOVE_DEPLOY_UO => vec![mount(mound.0, mound.1, false)],
        PRONEMOVE_DEPLOY_CROUCH_UO => vec![mount(mound.0, mound.1, true)],
        UOFOOT_MOUNT => vec![mount([-130.0, 2598.0, -20.0], [-70.0, 2640.0, 40.0], true)],
        _ => Vec::new(),
    }
}

/// United Offensive's talk mask (`TALK_UO`), which keeps the sight as
/// 1.5's does. Needs `COD_DIR` at a UO install.
#[test]
fn the_predictor_replays_uo_talk() {
    let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{TALK_UO}")).unwrap();
    let Some((world, weapons)) = uo_setup(&text, "mp_carentan") else {
        return;
    };
    let lines = parse(&PROTOCOL_V22, &text);
    let r = replay(&PROTOCOL_V22, MoveRules::Uo, &lines, &world, &weapons);
    print(TALK_UO, &r);
    assert!(r.compared > 400, "only {} snapshots", r.compared);
    let failures = over(&r, &[]);
    assert!(failures.is_empty(), "{failures:#?}");
}

const SPRINT_UO: &str = "mp_carentan-dm-slope-8ms-sprint-uo.txt";

/// United Offensive's sprint and bipod (`--probe-sprint`,
/// docs/research/coduo-movement.md): a
/// sprint to exhaustion, its regeneration, sprint with every other gait,
/// the bipod deployed prone, swung past its yaw cap, moved and fired, and
/// broken down. The weapon defs are UO's, so this runs only with `COD_DIR`
/// at a United Offensive install (its `uo/` over `main/`); mp_carentan is
/// the stock pak4 map both patches load. The same capture under 1.5's rules
/// must fail, which is what shows the sprint is measured.
#[test]
fn the_predictor_replays_uo_sprint_and_bipod() {
    let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{SPRINT_UO}")).unwrap();
    let Some((world, weapons)) = uo_setup(&text, "mp_carentan") else {
        return;
    };
    let lines = parse(&PROTOCOL_V22, &text);
    let r = replay(&PROTOCOL_V22, MoveRules::Uo, &lines, &world, &weapons);
    print(SPRINT_UO, &r);
    assert!(r.compared > 500, "only {} snapshots", r.compared);
    let failures = over(&r, &[]);
    assert!(failures.is_empty(), "{failures:#?}");

    let r = replay(&PROTOCOL_V22, MoveRules::V1_5, &lines, &world, &weapons);
    print("UO under 1.5 rules", &r);
    let off = r.count("origin.xy") + r.count("velocity") + r.count("sprinting");
    assert!(off > 50, "{off}");
}

/// The windows out of United Offensive's walled-in spawn rooms
/// (`--probe-crouchjump`, `client-probes/probe_crouchjump`):
/// a run at the wall under the window, a jump, crouch held in the air for
/// a second (none in the `-stand` controls), then on through the window and
/// down outside. At 8 ms cmds every run gets out; at 50 ms, a bot's frame,
/// only the crouched ones do. Needs `COD_DIR` at a UO install, as the
/// sprint gate does.
const CROUCHJUMP_UO: [(&str, &str); 12] = [
    (
        "mp_cassino",
        "mp_cassino-dm-slope-8ms-crouchjump-cassino.txt",
    ),
    (
        "mp_cassino",
        "mp_cassino-dm-slope-8ms-crouchjump-cassino-stand.txt",
    ),
    (
        "mp_streets",
        "mp_streets-dm-slope-8ms-crouchjump-streets.txt",
    ),
    (
        "mp_streets",
        "mp_streets-dm-slope-8ms-crouchjump-streets-stand.txt",
    ),
    ("mp_streets", "mp_streets-dm-slope-8ms-crouchjump-low.txt"),
    (
        "mp_streets",
        "mp_streets-dm-slope-8ms-crouchjump-low-stand.txt",
    ),
    (
        "mp_cassino",
        "mp_cassino-dm-slope-50ms-crouchjump-cassino.txt",
    ),
    (
        "mp_cassino",
        "mp_cassino-dm-slope-50ms-crouchjump-cassino-stand.txt",
    ),
    (
        "mp_streets",
        "mp_streets-dm-slope-50ms-crouchjump-streets.txt",
    ),
    (
        "mp_streets",
        "mp_streets-dm-slope-50ms-crouchjump-streets-stand.txt",
    ),
    ("mp_streets", "mp_streets-dm-slope-50ms-crouchjump-low.txt"),
    (
        "mp_streets",
        "mp_streets-dm-slope-50ms-crouchjump-low-stand.txt",
    ),
];

#[test]
fn the_predictor_replays_uo_jumps_through_low_windows() {
    let mut failures = Vec::new();
    for (map, file) in CROUCHJUMP_UO {
        let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{file}")).unwrap();
        let Some((world, weapons)) = uo_setup(&text, map) else {
            return;
        };
        let lines = parse(&PROTOCOL_V22, &text);
        let r = replay(&PROTOCOL_V22, MoveRules::Uo, &lines, &world, &weapons);
        print(file, &r);
        assert!(r.compared > 120, "{file}: only {} snapshots", r.compared);
        failures.extend(over(&r, &[]).into_iter().map(|f| format!("{file}: {f}")));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

const AUTOFIRE_UO: &str = "mp_carentan-dm-slope-8ms-autofire-uo.txt";

/// United Offensive's automatic fire (`--probe-autofire`,
/// docs/research/coduo-movement.md): the
/// mp44 held from the hip, held down the sight, then tapped. Needs
/// `COD_DIR` at a UO install, as the sprint gate does.
#[test]
fn the_predictor_replays_uo_automatic_fire() {
    let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{AUTOFIRE_UO}")).unwrap();
    let Some((world, weapons)) = uo_setup(&text, "mp_carentan") else {
        return;
    };
    let lines = parse(&PROTOCOL_V22, &text);
    let r = replay(&PROTOCOL_V22, MoveRules::Uo, &lines, &world, &weapons);
    print(AUTOFIRE_UO, &r);
    assert!(r.compared > 200, "only {} snapshots", r.compared);
    let failures = over(&r, &[]);
    assert!(failures.is_empty(), "{failures:#?}");
}

const TANK_SEATS_UO: &str = "mp_cassino-tdm-slope-8ms-tank-seats-uo.txt";
const JEEP_SEATS_UO: &str = "mp_peaks-tdm-slope-8ms-jeep-seats-uo.txt";

/// United Offensive's seats against retail 1.51b: one probe through a
/// Panzer IV's driver and gunner seats and a Willys jeep's three
/// (`--probe-vehicle seats`, vehicle_probe.rs `SEATS`), each snapshot
/// replayed under UO's rules with its vehicle's angles. It covers the
/// 12000 pitch clamp, the driver's snapped sight, the gunner's ramped one,
/// the jeep passenger's arcs and its own weapon, and the walk after the
/// exit (docs/research/coduo-vehicles.md, 3 and 8). Needs `COD_DIR` at a UO
/// install, as the sprint gate does.
#[test]
fn the_predictor_replays_uo_seats() {
    let uo = vcod_common::testing::game_dir().join("uo");
    if !uo.is_dir() {
        return;
    }
    let fs = vcod_common::pk3::Pk3Fs::open(&uo).expect("the UO paks");
    for (file, map) in [(TANK_SEATS_UO, "mp_cassino"), (JEEP_SEATS_UO, "mp_peaks")] {
        let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{file}")).unwrap();
        let cs7 = text
            .lines()
            .find_map(|l| l.strip_prefix("# cs7 "))
            .expect("the capture names its weapon list");
        let weapons = vcod_common::weapon_table::from_configstring(&fs, cs7);
        let (world, entities) = load_world(&fs, map);
        world.unlink_script_brushes(&entities, "tdm");
        let lines = parse(&PROTOCOL_V22, &text);
        let seated = lines
            .iter()
            .filter(|l| matches!(l, Line::Snap(_, Some(_))))
            .count();
        assert!(seated > 400, "{file}: only {seated} seated snapshots");
        let r = replay(&PROTOCOL_V22, MoveRules::Uo, &lines, &world, &weapons);
        print(file, &r);
        let failures = over(&r, &gaps_of(SEAT_GAPS, file));
        assert!(failures.is_empty(), "{file}: {failures:#?}");

        // The same capture with every seat taken off the playerstate must
        // miss the clamps and the sight: that is what shows the seat is
        // measured.
        let on_foot: Vec<Line> = lines
            .into_iter()
            .map(|l| match l {
                Line::Snap(mut w, _) => {
                    let i = msg::PlayerState::field_index(&PROTOCOL_V22, "eFlags").unwrap();
                    w.fields[i] &= !vcod_common::net::flags::EF_IN_VEHICLE_V22;
                    Line::Snap(w, None)
                }
                cmd => cmd,
            })
            .collect();
        let r = replay(&PROTOCOL_V22, MoveRules::Uo, &on_foot, &world, &weapons);
        print("seats taken off", &r);
        let off =
            r.count("delta_angles[0]") + r.count("delta_angles[1]") + r.count("fWeaponPosFrac");
        assert!(off > 20, "{file}: {off}");
    }
}

/// Fields the seat captures' replays may miss, per capture, with the
/// commandTimes it misses them on and why. None since [`server_writes`]
/// stands in for the seat change's and the damage feedback's writes.
const SEAT_GAPS: &[(&str, &str, &[i32])] = &[];

/// What the server makes of a driver's cmd bytes, off the tank capture
/// (docs/research/coduo-vehicles.md 2): `forwardmove` drives the hull
/// without turning it, and `upmove` > 0 turns the hull to the view. These
/// are the bytes the client's stock keys put on a seated cmd
/// (`play::input`'s `a_seat_drives_with_the_stock_keys`).
#[test]
fn the_tank_capture_drives_and_turns_on_the_seat_cmds() {
    let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{TANK_SEATS_UO}")).unwrap();
    let lines = parse(&PROTOCOL_V22, &text);
    let p = &PROTOCOL_V22;
    // Per snapshot in the driver's seat: the last cmd before it, the body's
    // origin, the view's yaw and the hull's.
    let mut last = None;
    let mut rows = Vec::new();
    for l in &lines {
        match l {
            Line::Cmd(c) => last = Some(*c),
            Line::Snap(w, Some(vang)) if w.field_i32(p, "vehPos") == 1 => {
                if let Some(c) = last {
                    rows.push((
                        c,
                        glam::Vec3::from(w.origin(p)),
                        w.viewangles(p)[1],
                        vang[1],
                    ));
                }
            }
            _ => {}
        }
    }
    let ahead: Vec<_> = rows.iter().filter(|r| r.0.forward == 127).collect();
    let (first, end) = (ahead.first().unwrap(), ahead.last().unwrap());
    assert!(first.1.distance(end.1) > 200.0, "{} {}", first.1, end.1);
    assert!(
        ahead.iter().all(|r| r.3 == first.3),
        "forward alone turns nothing"
    );
    let turning: Vec<_> = rows.iter().filter(|r| r.0.up == 127).collect();
    let (first, end) = (turning.first().unwrap(), turning.last().unwrap());
    let off = |a: f32, b: f32| (a - b + 540.0).rem_euclid(360.0) - 180.0;
    assert!(off(end.3, first.3).abs() > 100.0, "{} {}", first.3, end.3);
    assert!(
        off(end.3, end.2).abs() < 3.0,
        "hull {} view {}",
        end.3,
        end.2
    );
}

/// The UO captures' weapon list, defs and world: `COD_DIR` at a United
/// Offensive install (its `uo/` over `main/`), or `None`.
fn uo_setup(text: &str, map: &str) -> Option<(CollisionWorld, Vec<Option<WeaponDef>>)> {
    let uo = vcod_common::testing::game_dir().join("uo");
    if !uo.is_dir() {
        return None;
    }
    let fs = vcod_common::pk3::Pk3Fs::open(&uo).expect("the UO paks");
    let cs7 = text
        .lines()
        .find_map(|l| l.strip_prefix("# cs7 "))
        .expect("the capture names its weapon list");
    let weapons = vcod_common::weapon_table::from_configstring(&fs, cs7);
    let (world, entities) = load_world(&fs, map);
    world.unlink_script_brushes(&entities, "dm");
    Some((world, weapons))
}

/// A gap: a field a replay misses and the commandTimes it misses it on.
type Gap = (&'static str, &'static [i32]);

/// Where `r` and `gaps` disagree: a miss off the list, or a listed one the
/// replay no longer misses (drop it from the list).
fn over(r: &Report, gaps: &[Gap]) -> Vec<String> {
    let mut out = Vec::new();
    for (field, misses) in &r.misses {
        let cts: Vec<i32> = misses
            .iter()
            .map(|m| m[3..m.find(':').unwrap()].parse().unwrap())
            .collect();
        let listed = gaps.iter().find(|g| g.0 == *field).map_or(&[][..], |g| g.1);
        if cts != listed {
            out.push(format!("{field} wrong at ct {cts:?}, listed {listed:?}"));
        }
    }
    for (field, listed) in gaps {
        if !r.misses.contains_key(field) {
            out.push(format!("{field} listed at ct {listed:?} matches: drop it"));
        }
    }
    out
}

/// The gaps `list` holds for the capture `file`, which names its key.
fn gaps_of(list: &[(&str, &'static str, &'static [i32])], file: &str) -> Vec<Gap> {
    list.iter()
        .filter(|(f, _, _)| file.contains(f))
        .map(|&(_, field, cts)| (field, cts))
        .collect()
}

const UOFOOT_MOUNT: &str = "mp_foy-dm-slope-8ms-uofoot-mount-fires.txt";
const UOFOOT: [&str; 3] = [
    "mp_foy-dm-slope-8ms-uofoot-stand.txt",
    "mp_foy-dm-slope-8ms-uofoot-crouch.txt",
    UOFOOT_MOUNT,
];

/// United Offensive's mounts and grenade cook (`--probe-uofoot`,
/// `client-probes/probe_uofoot`, docs/research/coduo-movement.md 11 and 12) on mp_foy: the
/// mg30cal deployed standing on an `hmgstanding` brush, crouched on an
/// `hmgcrouching` one and crouched at a script `trigger_mount` the client
/// knows only through `serverCursorHint` 7, swung past its cap, fired and
/// broken down, then the frag thrown plain, cooked twice and cooked out.
/// Needs `COD_DIR` at a UO install, as the sprint gate does.
#[test]
fn the_predictor_replays_uo_mounts_and_cook() {
    let mut failures = Vec::new();
    for file in UOFOOT {
        let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{file}")).unwrap();
        let Some((world, weapons)) = uo_setup(&text, "mp_foy") else {
            return;
        };
        let lines = parse(&PROTOCOL_V22, &text);
        let mounts = script_mounts(file);
        let r = replay_taped(
            &PROTOCOL_V22,
            MoveRules::Uo,
            &lines,
            &world,
            None,
            &mounts,
            &weapons,
        );
        print(file, &r);
        assert!(r.compared > 500, "{file}: only {} snapshots", r.compared);
        let gaps = gaps_of(UOFOOT_GAPS, file);
        failures.extend(over(&r, &gaps).into_iter().map(|f| format!("{file}: {f}")));

        // Without the trigger, as the client's point contents are, hint 7
        // value 0 stands each crouched deploy for one snapshot: what shows
        // the box is measured.
        if file == UOFOOT_MOUNT {
            let r = replay(&PROTOCOL_V22, MoveRules::Uo, &lines, &world, &weapons);
            print("mount without the trigger", &r);
            let stance = r.misses.get("stance").map_or(0, Vec::len);
            assert_eq!(stance, 2, "{file}: the client's deploys");
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Fields the mount and cook captures' replays may miss, per capture. None
/// since the replay's point contents meet the script mount
/// ([`script_mounts`]).
const UOFOOT_GAPS: &[(&str, &str, &[i32])] = &[];

/// Runs at, along and over mp_carentan's patches (`--probe-patchwalk`,
/// `client-probes/probe_patchwalk`): a pole (patch 4), a pillar on terrain (11) and the
/// row of posts round the square (97, 98, 133, 136 and their neighbours),
/// on each server build, replayed under that build's rules and patch
/// arithmetic (bsp-ibsp59-format.md, "Patch collision on 1.5 and UO").
/// The 1.1 and 1.5 runs need `COD_DIR` at the 1.1 install, as the moves
/// gate does; the UO ones at a UO install.
const PATCHWALK: [(&str, &Cod1Wire, MoveRules); 9] = [
    (
        "mp_carentan-dm-slope-8ms-patchwalk-pole-1.1.txt",
        &PROTOCOL_V1,
        MoveRules::V1_1,
    ),
    (
        "mp_carentan-dm-slope-8ms-patchwalk-pillar-1.1.txt",
        &PROTOCOL_V1,
        MoveRules::V1_1,
    ),
    (
        "mp_carentan-dm-slope-8ms-patchwalk-kerb-1.1.txt",
        &PROTOCOL_V1,
        MoveRules::V1_1,
    ),
    (
        "mp_carentan-dm-slope-8ms-patchwalk-pole-1.5.txt",
        &PROTOCOL_V6,
        MoveRules::V1_5,
    ),
    (
        "mp_carentan-dm-slope-8ms-patchwalk-pillar-1.5.txt",
        &PROTOCOL_V6,
        MoveRules::V1_5,
    ),
    (
        "mp_carentan-dm-slope-8ms-patchwalk-kerb-1.5.txt",
        &PROTOCOL_V6,
        MoveRules::V1_5,
    ),
    (
        "mp_carentan-dm-slope-8ms-patchwalk-pole-uo.txt",
        &PROTOCOL_V22,
        MoveRules::Uo,
    ),
    (
        "mp_carentan-dm-slope-8ms-patchwalk-pillar-uo.txt",
        &PROTOCOL_V22,
        MoveRules::Uo,
    ),
    (
        "mp_carentan-dm-slope-8ms-patchwalk-kerb-uo.txt",
        &PROTOCOL_V22,
        MoveRules::Uo,
    ),
];

#[test]
fn the_predictor_replays_walks_against_patches() {
    let mut failures = Vec::new();
    for (file, p, rules) in PATCHWALK {
        let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{file}")).unwrap();
        let setup = if rules == MoveRules::Uo {
            uo_setup(&text, "mp_carentan")
        } else if vcod_common::testing::game_fs_11().is_some() {
            setup()
        } else {
            None
        };
        let Some((world, weapons)) = setup else {
            continue;
        };
        let r = replay(p, rules, &parse(p, &text), &world, &weapons);
        print(file, &r);
        assert!(r.compared > 300, "{file}: only {} snapshots", r.compared);
        failures.extend(over(&r, &[]).into_iter().map(|f| format!("{file}: {f}")));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// `lines` with every snapshot's `speed` and `gravity` put back to the
/// stock 190 and 800.
fn at_stock_speed_and_gravity(p: &Cod1Wire, mut lines: Vec<Line>) -> Vec<Line> {
    let speed = msg::PlayerState::field_index(p, "speed").unwrap();
    let gravity = msg::PlayerState::field_index(p, "gravity").unwrap();
    for l in &mut lines {
        if let Line::Snap(w, _) = l {
            w.fields[speed] = 190;
            w.fields[gravity] = 800;
        }
    }
    lines
}

/// The speedgrav captures replayed at the stock speed and gravity: the
/// runs, the jumps and the falls go wrong, which shows the gate above reads
/// both off the wire.
#[test]
fn the_speedgrav_captures_fail_at_stock_speed_and_gravity() {
    let Some((world, weapons)) = setup() else {
        return;
    };
    let install_11 = vcod_common::testing::game_fs_11().is_some();
    for (file, p, rules) in [
        (SPEEDGRAV_1_1, &PROTOCOL_V1, MoveRules::V1_1),
        (SPEEDGRAV_1_5, &PROTOCOL_V6, MoveRules::V1_5),
    ] {
        if rules == MoveRules::V1_1 && !install_11 {
            continue;
        }
        let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{file}")).unwrap();
        let lines = at_stock_speed_and_gravity(p, parse(p, &text));
        let r = replay(p, rules, &lines, &world, &weapons);
        print(&format!("{file} at stock"), &r);
        let off = r.count("origin.xy") + r.count("origin.z") + r.count("velocity");
        assert!(off > 100, "{file}: {off}");
    }
}

/// UO's half of the speedgrav gate: a script `maxspeed` 250 and
/// `g_gravity` 400 on the UO 1.51b server. Needs `COD_DIR` at a UO
/// install, as the sprint gate does.
#[test]
fn the_predictor_replays_uo_at_maxspeed_and_gravity() {
    let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{SPEEDGRAV_UO}")).unwrap();
    let Some((world, weapons)) = uo_setup(&text, "mp_carentan") else {
        return;
    };
    let lines = parse(&PROTOCOL_V22, &text);
    let r = replay(&PROTOCOL_V22, MoveRules::Uo, &lines, &world, &weapons);
    print(SPEEDGRAV_UO, &r);
    assert!(r.compared > 500, "only {} snapshots", r.compared);
    let failures = over(&r, &[]);
    assert!(failures.is_empty(), "{failures:#?}");

    let lines = at_stock_speed_and_gravity(&PROTOCOL_V22, lines);
    let r = replay(&PROTOCOL_V22, MoveRules::Uo, &lines, &world, &weapons);
    print("UO speedgrav at stock", &r);
    let off = r.count("origin.xy") + r.count("origin.z") + r.count("velocity");
    assert!(off > 100, "{off}");
}

/// The 1.1 captures replayed off trace tapes (docs/dev/testing.md, "Trace
/// tapes"), with the gate's snapshot floor: the moves script's ground,
/// air, crouch, prone and strafes, and the kerb patch walk's steps up and
/// slides along the kerb.
const TAPED: &[(&str, usize)] = &[
    (MOVES_1_1, 500),
    ("mp_carentan-dm-slope-8ms-patchwalk-kerb-1.1.txt", 300),
];
const TAPED_WEAPONS: &str = "weapons-moves-1.1.txt";

/// A report as the tape's header keeps it: the replay must give it back.
fn summary(r: &Report) -> Vec<String> {
    let mut out = vec![format!("report compared {} exact {}", r.compared, r.exact)];
    for (field, misses) in &r.misses {
        out.extend(misses.iter().map(|m| format!("miss {field} {m}")));
    }
    out
}

/// `RECORD_TAPES=1` with `COD_DIR` at the 1.1 install: replays each taped
/// capture against mp_carentan, writes its tape and the weapon list.
fn record_tapes() {
    let Some((world, weapons)) = setup().filter(|_| vcod_common::testing::game_fs_11().is_some())
    else {
        panic!("RECORD_TAPES needs COD_DIR at the 1.1 install");
    };
    let mut carried = std::collections::BTreeSet::new();
    for &(file, _) in TAPED {
        let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{file}")).unwrap();
        let lines = parse(&PROTOCOL_V1, &text);
        for l in &lines {
            if let Line::Snap(w, _) = l {
                carried.insert(w.field_i32(&PROTOCOL_V1, "weapon") as usize);
            }
        }
        let tape = Tape::record();
        let r = replay_taped(
            &PROTOCOL_V1,
            MoveRules::V1_1,
            &lines,
            &world,
            Some(&tape),
            &[],
            &weapons,
        );
        let mut header = vec![
            format!("{file} replayed under V1_1 on mp_carentan by moves_ab.rs"),
            "RECORD_TAPES=1 rewrites it (docs/dev/testing.md, \"Trace tapes\")".to_owned(),
        ];
        header.extend(summary(&r));
        std::fs::write(tapes::tape_path(file), tape.text(&header)).unwrap();
        println!("{file}: {} queries", tape.len());
    }
    let fs = vcod_common::testing::game_fs_11().unwrap();
    tapes::write_weapons(&fs, retail_cs7(), &carried, TAPED_WEAPONS);
}

/// The taped 1.1 captures replayed with no install: every trace and point
/// contents pmove asks is answered off the capture's tape, and the replay
/// must give the report the live gate gave when the tape was recorded, and
/// pass the gate's own checks. A query off the tape stops the replay
/// there: a change that moves what pmove traces needs `RECORD_TAPES=1`.
#[test]
fn the_taped_captures_replay_without_the_paks() {
    if tapes::recording() {
        record_tapes();
    }
    let weapons = tapes::read_weapons(TAPED_WEAPONS);
    // The tape answers every query; this world only carries the arithmetic.
    let world = vcod_common::collision::test_world(&[]);
    let mut failures = Vec::new();
    for &(file, floor) in TAPED {
        let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{file}")).unwrap();
        let tape_text = std::fs::read_to_string(tapes::tape_path(file)).unwrap();
        let tape = Tape::replay(&tape_text);
        let r = replay_taped(
            &PROTOCOL_V1,
            MoveRules::V1_1,
            &parse(&PROTOCOL_V1, &text),
            &world,
            Some(&tape),
            &[],
            &weapons,
        );
        print(file, &r);
        assert_eq!(tape.remaining(), 0, "{file}: queries left on the tape");
        assert_eq!(
            summary(&r),
            tapes::recorded(&tape_text, &["report ", "miss "]),
            "{file}: not the recorded report"
        );
        assert!(r.compared > floor, "{file}: only {} snapshots", r.compared);
        failures.extend(over(&r, &[]).into_iter().map(|f| format!("{file}: {f}")));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The moves capture replayed on the kerb walk's tape stops at the first
/// query, the one the two runs ask differently.
#[test]
#[should_panic(expected = "trace tape: query 1 (line")]
fn a_tape_from_another_capture_stops_at_the_first_query() {
    let weapons = tapes::read_weapons(TAPED_WEAPONS);
    let world = vcod_common::collision::test_world(&[]);
    let text = std::fs::read_to_string(format!("{FIXTURE_DIR}/{MOVES_1_1}")).unwrap();
    let tape = Tape::replay(&std::fs::read_to_string(tapes::tape_path(TAPED[1].0)).unwrap());
    replay_taped(
        &PROTOCOL_V1,
        MoveRules::V1_1,
        &parse(&PROTOCOL_V1, &text),
        &world,
        Some(&tape),
        &[],
        &weapons,
    );
}
