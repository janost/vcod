//! A UO vehicle against retail's, cmd for cmd: `--probe-vehicle seats|drive
//! --save-slope` captures under `client-probes/probe_vehicle`
//! (coduo-vehicles.md, "The server"). The replay boards the same vehicle
//! through the same gametype and the use key, sends the capture's cmds rebased
//! onto our clock and, once a seat, onto our `delta_angles`, and compares each
//! snapshot's playerstate and, on the drives, the vehicle's entity.

use crate::common;
use vcod_common::net::msg::PsField;

use common::{ClientEnd, Join, Queues, step};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vcod_common::net::NetClient;
use vcod_common::net::NetEvent;
use vcod_common::net::event_ids::{EV_BULLET_HIT_LARGE, EV_BULLET_HIT_SMALL, EV_UO_BULLET_HIT};
use vcod_common::net::flags::ET_SOUND_BLEND_V22;
use vcod_common::net::msg::{BUTTON_USE, EntityState, PlayerState, UserCmd};
use vcod_common::net::protocol::PROTOCOL_V22;

/// From the snapshot a seat first shows on to the capture's first: the
/// retail logs' `activated` times against the captures' first snapshots
/// (tank 15150 and 16050, jeep 15550 and 16450).
const CAPTURE_LAG_MS: i32 = 900;

/// One `!cmd` or `!snap` line.
enum Line {
    Cmd(UserCmd),
    Snap(Snap),
}

impl Snap {
    fn delta_angles(&self) -> [i32; 3] {
        ["delta_angles[0]", "delta_angles[1]", "delta_angles[2]"]
            .map(|n| self.wire.get(n).copied().unwrap_or(0))
    }
}

#[derive(Clone, Debug)]
struct Snap {
    t: i32,
    /// `commandTime`: the last cmd the frame had run.
    ct: i32,
    /// Every non-zero playerstate netfield as decoded.
    wire: BTreeMap<String, i32>,
    /// The seat's vehicle's every non-zero entity field (drive captures).
    veh: Option<BTreeMap<String, i32>>,
    /// Every bullet-impact temp entity on the snapshot, `(number, at)`.
    imp: Vec<(u32, [i32; 3])>,
}

fn kv(s: &str) -> BTreeMap<String, i32> {
    s.split(',')
        .filter_map(|p| p.split_once(':'))
        .map(|(k, v)| (k.to_string(), v.parse().unwrap()))
        .collect()
}

fn parse(text: &str) -> Vec<Line> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((kind, rest)) = line.split_once(' ') else {
            continue;
        };
        let field = |name: &str| {
            rest.split(' ')
                .find_map(|t| t.strip_prefix(&format!("{name}=")))
                .unwrap_or("")
        };
        match kind {
            "!cmd" => {
                let n = |name: &str| field(name).parse::<i32>().unwrap();
                let a: Vec<i32> = field("angles")
                    .split(',')
                    .map(|x| x.parse().unwrap())
                    .collect();
                out.push(Line::Cmd(UserCmd {
                    server_time: n("st"),
                    buttons: n("buttons") as u8,
                    wbuttons: n("wbuttons") as u8,
                    weapon: n("weapon") as u8,
                    up: n("up") as i8,
                    forward: n("forward") as i8,
                    right: n("right") as i8,
                    angles: [a[0], a[1], a[2]],
                    ..UserCmd::default()
                }));
            }
            "!snap" => {
                let veh = field("veh");
                out.push(Line::Snap(Snap {
                    t: field("t").parse().unwrap(),
                    ct: field("ct").parse().unwrap(),
                    wire: kv(field("wire")),
                    veh: (!veh.is_empty()).then(|| kv(veh)),
                    imp: field("imp")
                        .split(';')
                        .filter_map(|e| e.split_once(':'))
                        .map(|(n, at)| {
                            let at: Vec<f32> = at.split(',').map(|c| c.parse().unwrap()).collect();
                            (n.parse().unwrap(), std::array::from_fn(|i| at[i] as i32))
                        })
                        .collect(),
                }));
            }
            _ => {}
        }
    }
    out
}

/// Ours, one sample per retail snapshot.
struct Sample {
    ps: PlayerState,
    veh: Option<EntityState>,
    /// The sound-blend entities on the wire: number, both aliases.
    blends: Vec<(u32, i32, i32)>,
    /// The bullet impacts on the wire, `(number, at)`.
    impacts: Vec<(u32, [i32; 3])>,
}

/// A cmd that holds the view where the newest snapshot has it, stamped at
/// that snapshot's time so the capture's first cmd is never stale behind it.
fn holding(cl: &NetClient<ClientEnd>, buttons: u8) -> UserCmd {
    let p = &PROTOCOL_V22;
    let Some(s) = cl.snapshots().newest() else {
        return UserCmd::default();
    };
    let v = s.ps.viewangles(p);
    let da = PsField::DELTA_ANGLES.map(|f| s.ps.get(p, f));
    UserCmd {
        server_time: s.server_time.raw(),
        angles: std::array::from_fn(|i| (common::angle_to_short(v[i]) - da[i]) & 0xffff),
        buttons,
        weapon: s.ps.field_i32(p, "weapon") as u8,
        ..UserCmd::default()
    }
}

fn seated(cl: &NetClient<ClientEnd>) -> bool {
    cl.snapshots().newest().is_some_and(|s| {
        s.ps.field_i32(&PROTOCOL_V22, "eFlags") & vcod_common::net::flags::EF_IN_VEHICLE_V22 != 0
    })
}

/// Our replay of `lines` on `map`, boarding a `vehicletype` beside it.
fn ours(
    map: &str,
    vehicletype: &str,
    cvars: &[(&str, &str)],
    lines: &[Line],
) -> Option<Vec<Sample>> {
    Some(replay(map, vehicletype, cvars, lines)?.samples)
}

/// What a replay left: a sample per capture snapshot, the gsc's `PROBE`
/// lines, and how far our clock runs ahead of the capture's.
struct Replay {
    samples: Vec<Sample>,
    log: Vec<String>,
    offset: i32,
}

/// A client in a seat on ours: the server, its queues, the client, the
/// clock, the join and the last cmd's `serverTime`.
struct Boarded {
    sv: vcod_server::Server,
    q: Rc<RefCell<Queues>>,
    cl: NetClient<ClientEnd>,
    now: Instant,
    join: Join,
    last_sent: i32,
}

impl Boarded {
    /// One frame on `cmd`, its clock kept past the last one's (a cmd's
    /// clock rides as a delta on the last one's, so it must not go back).
    fn frame(&mut self, mut cmd: UserCmd) {
        self.now += Duration::from_millis(common::FRAME_MS as u64);
        cmd.server_time = cmd.server_time.max(self.last_sent + 1);
        self.last_sent = cmd.server_time;
        self.cl.send_cmds(&[cmd]);
        for e in step(&mut self.sv, &self.q, &mut self.cl, self.now) {
            if let NetEvent::ServerCommand(tokens) = e {
                self.join.on_server_command(&tokens, &mut self.cl, self.now);
            }
        }
    }
}

/// `client-probes/probe_vehicle` on `map` with `cvars`, one axis client
/// joined, placed beside the `vehicletype` and in its seat by the use key.
fn board(map: &str, vehicletype: &str, cvars: &[(&str, &str)]) -> Option<Boarded> {
    board_with(map, vehicletype, cvars, &Setup::default(), |_| {})
}

/// Each map's first spawn when a [`Setup`] pins none: a flat one, whose think
/// starts the idle on the spawn frame, where a sloped point slides and sets a
/// walk first (coduo-vehicles.md 13.7, "The driver's idle").
const FLAT_SPAWNS: &[(&str, Spot)] = &[("mp_cassino", ([64.0, 152.0, 0.125], [0.0, 270.0, 0.0]))];

/// A spawn pin's origin and angles.
type Spot = ([f32; 3], [f32; 3]);

/// What a replay changes on the server before the load: the seed, for a
/// death clip's random draw, and the spawn picks, for a respawn's (none:
/// the map's [`FLAT_SPAWNS`] entry).
#[derive(Default)]
struct Setup {
    seed: Option<u64>,
    pins: Vec<Vec<vcod_server::game::host::SpawnPin>>,
}

/// [`board`] with the paks changed first and `setup`'s seed and pins.
fn board_with(
    map: &str,
    vehicletype: &str,
    cvars: &[(&str, &str)],
    setup: &Setup,
    edit: impl FnOnce(&mut vcod_common::pk3::Pk3Fs),
) -> Option<Boarded> {
    let mut fs = vcod_common::testing::uo_fs()?;
    edit(&mut fs);
    let p = &PROTOCOL_V22;
    let pins = match (
        setup.pins.is_empty(),
        FLAT_SPAWNS.iter().find(|(m, _)| *m == map),
    ) {
        (true, Some((_, pin))) => vec![vec![Some(*pin)]],
        _ => setup.pins.clone(),
    };
    let cvars: Vec<_> = [("sv_pure", "0"), ("probe_vehicletype", vehicletype)]
        .iter()
        .chain(cvars)
        .copied()
        .collect();
    let (mut sv, mut now) = common::Boot {
        proto: Some(p),
        cvars: &cvars,
        script: Some(include_str!(
            "../../gsc/tests/fixtures/semantics/client-probes/probe_vehicle.gsc"
        )),
        prep: Some(&|sv| sv.pin_spawns(pins.clone())),
        seed: setup.seed,
        ..common::Boot::new(map, "probe_vehicle")
    }
    .start(fs);
    common::run_alone(&mut sv, &mut now, common::PROBE_JOIN_MS);
    let q = Rc::new(RefCell::new(Queues::default()));
    let (cl, join, last_sent) = take_seat(&mut sv, &q, &mut now);
    Some(Boarded {
        sv,
        q,
        cl,
        now,
        join,
        last_sent,
    })
}

/// An axis client connected in slot 0 or 1, which the probe puts beside its vehicle, seated by
/// the use key: the client, its join and the last cmd's `serverTime`.
fn take_seat(
    sv: &mut vcod_server::Server,
    q: &Rc<RefCell<Queues>>,
    now: &mut Instant,
) -> (NetClient<ClientEnd>, Join, i32) {
    let places = |sv: &vcod_server::Server| {
        let log = sv.script_log().iter();
        log.filter(|l| l.contains("PROBE place")).count()
    };
    let before = places(sv);
    let mut cl = common::connect(sv, q, now);
    let mut join = Join::new("axis", "kar98k_mp");
    let frame = Duration::from_millis(common::FRAME_MS as u64);
    let mut placed_at = None;
    // A cmd's clock rides as a delta on the last one's, so it must not go
    // back.
    let mut last_sent = 0;
    // The probe settles 2 s from the placed snapshot and its use lands a frame
    // later: `PROBE activated` is 2050 past `PROBE place`.
    for i in 0..2000i64 {
        *now += frame;
        let tap = placed_at.is_some_and(|at| {
            (i - at) * common::FRAME_MS >= 2050 && (i - at) * common::FRAME_MS < 2200
        });
        if cl.snapshots().newest().is_some() {
            let mut cmd = holding(&cl, if tap { BUTTON_USE } else { 0 });
            cmd.server_time = cmd.server_time.max(last_sent + 1);
            last_sent = cmd.server_time;
            cl.send_cmds(&[cmd]);
        } else if let Some(c) = cl.send_frame(&UserCmd::default()) {
            last_sent = c.server_time;
        }
        for e in step(sv, q, &mut cl, *now) {
            if let NetEvent::ServerCommand(tokens) = e {
                join.on_server_command(&tokens, &mut cl, *now);
            }
        }
        if placed_at.is_none() && places(sv) > before {
            placed_at = Some(i);
        }
        if seated(&cl) {
            break;
        }
    }
    assert!(seated(&cl), "never got into the vehicle");
    (cl, join, last_sent)
}

fn replay(map: &str, vehicletype: &str, cvars: &[(&str, &str)], lines: &[Line]) -> Option<Replay> {
    replay_with(map, vehicletype, cvars, lines, &Setup::default(), |_| {})
}

/// [`replay`] with the paks changed first.
fn replay_with(
    map: &str,
    vehicletype: &str,
    cvars: &[(&str, &str)],
    lines: &[Line],
    setup: &Setup,
    edit: impl FnOnce(&mut vcod_common::pk3::Pk3Fs),
) -> Option<Replay> {
    let Boarded {
        mut sv,
        q,
        mut cl,
        mut now,
        mut join,
        mut last_sent,
    } = board_with(map, vehicletype, cvars, setup, edit)?;
    let frame = Duration::from_millis(common::FRAME_MS as u64);
    let first = lines.iter().find_map(|l| match l {
        Line::Snap(s) => Some(s.t),
        _ => None,
    });
    let first = first.expect("the capture has no snapshot line");
    // The probe's capture opens 900 ms after the seat, still holding the view
    // it boarded with.
    let first_cmd = lines.iter().find_map(|l| match l {
        Line::Cmd(c) => Some(*c),
        _ => None,
    });
    let first_cmd = first_cmd.expect("the capture has no cmd line");
    let first_da = lines.iter().find_map(|l| match l {
        Line::Snap(s) => Some(s.delta_angles()),
        _ => None,
    });
    let first_da = first_da.expect("the capture has no snapshot line");
    let newest = |cl: &NetClient<_>| cl.snapshots().newest().expect("a snapshot").server_time;
    let seated_at = newest(&cl).raw();
    let mut ours_first = seated_at;
    let mut budget = common::Budget::until(&cl, seated_at + CAPTURE_LAG_MS);
    while ours_first < seated_at + CAPTURE_LAG_MS {
        budget.frame(&cl);
        now += frame;
        let mut cmd = rebased(first_cmd, first_da, &cl);
        cmd.server_time = ours_first.max(last_sent + 1);
        last_sent = cmd.server_time;
        cl.send_cmds(&[cmd]);
        step(&mut sv, &q, &mut cl, now);
        ours_first = newest(&cl).raw();
    }
    let offset = ours_first - first;
    // Once a seat: retail's `delta_angles` onto ours at the first snapshot both
    // show it. In between a clamp's push moves ours as it moved retail's.
    let mut base = rebase_from(first_da, &cl);
    let mut reanchor = false;
    let mut out = Vec::new();
    // Each cmd with the `delta_angles` of the last retail snapshot ahead of
    // it, which the probe built it against.
    let mut pending: Vec<(UserCmd, [i32; 3])> = Vec::new();
    let mut da = first_da;
    let mut last_seat = 0;
    let mut last_eflags = 0;
    let mut started = false;
    for line in lines {
        match line {
            Line::Cmd(c) => {
                if started {
                    let mut c = *c;
                    c.server_time += offset;
                    pending.push((c, da));
                }
            }
            Line::Snap(s) => {
                da = s.delta_angles();
                let seat = s.wire.get("vehPos").copied().unwrap_or(0);
                if !started {
                    started = true;
                    last_seat = seat;
                    last_eflags = s.wire.get("eFlags").copied().unwrap_or(0);
                    out.push(sample(&cl));
                    continue;
                }
                // The probe's `nextvehslot` rides no cmd: a seat change in
                // the capture is where it went.
                let mut change = seat != 0 && last_seat != 0 && seat != last_seat;
                reanchor |= change;
                last_seat = seat;
                let want = s.t + offset;
                // A spawn (`eFlags` 0x8 flips) thinks at the frame's own time, so a
                // `commandTime` there is no cmd's: the frame ran those before.
                let eflags = s.wire.get("eFlags").copied().unwrap_or(0);
                let spawned = std::mem::replace(&mut last_eflags, eflags) & 8 != eflags & 8;
                let ran = if spawned && s.ct == s.t {
                    s.t - 1
                } else {
                    s.ct
                } + offset;
                for _ in 0..40 {
                    if cl
                        .snapshots()
                        .newest()
                        .is_some_and(|n| n.server_time.raw() >= want)
                    {
                        break;
                    }
                    now += frame;
                    let due: Vec<UserCmd> = pending
                        .iter()
                        .filter(|(c, _)| c.server_time <= ran)
                        .map(|(c, _)| shifted(*c, base))
                        .collect();
                    pending.retain(|(c, _)| c.server_time > ran);
                    if std::mem::take(&mut change) {
                        // The seat change runs after the frame's cmds up to the last step's held
                        // view: `SetClientViewAngle` bases `delta_angles` on the last of them.
                        let held = due
                            .iter()
                            .rev()
                            .take_while(|c| due.last().is_some_and(|l| l.angles == c.angles))
                            .count();
                        let (before, after) = due.split_at(due.len() - held);
                        if !before.is_empty() {
                            cl.send_cmds(before);
                        }
                        cl.send_reliable("nextvehslot");
                        cl.send_cmds(after);
                    } else {
                        cl.send_cmds(&due);
                    }
                    for e in step(&mut sv, &q, &mut cl, now) {
                        if let NetEvent::ServerCommand(tokens) = e {
                            join.on_server_command(&tokens, &mut cl, now);
                        }
                    }
                }
                let ours_seat = cl
                    .snapshots()
                    .newest()
                    .map_or(0, |n| n.ps.field_i32(&PROTOCOL_V22, "vehPos"));
                if reanchor && ours_seat == seat {
                    base = rebase_from(da, &cl);
                    reanchor = false;
                }
                out.push(sample(&cl));
            }
        }
    }
    let log = sv
        .script_log()
        .iter()
        .filter(|l| l.contains("PROBE"))
        .cloned()
        .collect();
    Some(Replay {
        samples: out,
        log,
        offset,
    })
}

/// What turns a capture cmd's angles into ours: our `delta_angles` less
/// retail's, both read at the capture's first snapshot.
fn rebase_from(retail_da: [i32; 3], cl: &NetClient<ClientEnd>) -> [i32; 3] {
    let p = &PROTOCOL_V22;
    let ours = cl
        .snapshots()
        .newest()
        .map_or([0; 3], |s| PsField::DELTA_ANGLES.map(|f| s.ps.get(p, f)));
    std::array::from_fn(|i| retail_da[i] - ours[i])
}

fn shifted(mut c: UserCmd, base: [i32; 3]) -> UserCmd {
    for (a, b) in c.angles.iter_mut().zip(base) {
        *a = (*a + b) & 0xffff;
    }
    c
}

/// A capture cmd as the probe would have sent it to ours: an absolute view,
/// rebased on the newest `delta_angles` it saw, which differ from retail's by
/// the cmds at the seat's `SetClientViewAngle`.
fn rebased(mut c: UserCmd, retail_da: [i32; 3], cl: &NetClient<ClientEnd>) -> UserCmd {
    let p = &PROTOCOL_V22;
    let ours = cl
        .snapshots()
        .newest()
        .map_or([0; 3], |s| PsField::DELTA_ANGLES.map(|f| s.ps.get(p, f)));
    for i in 0..3 {
        c.angles[i] = (c.angles[i] + retail_da[i] - ours[i]) & 0xffff;
    }
    c
}

fn sample(cl: &NetClient<ClientEnd>) -> Sample {
    let p = &PROTOCOL_V22;
    let s = cl.snapshots().newest().unwrap();
    let veh_num = s.ps.field_i32(p, "viewlocked_entNum") as u32;
    let blends = s
        .entities
        .iter()
        .filter(|(_, e)| e.field_i32(p, "eType") == ET_SOUND_BLEND_V22)
        .map(|(n, e)| {
            (
                *n,
                e.field_i32(p, "eventParm"),
                e.field_i32(p, "_union.scale"),
            )
        })
        .collect();
    let impacts = s
        .entities
        .iter()
        .filter(|(_, e)| {
            p.event_of(e.field_i32(p, "eType")).is_some_and(|ev| {
                [EV_BULLET_HIT_SMALL, EV_BULLET_HIT_LARGE, EV_UO_BULLET_HIT].contains(&ev)
            })
        })
        .map(|(&n, e)| {
            let at = vcod_common::net::trajectory::Trajectory::read(
                e,
                p,
                vcod_common::net::trajectory::Trajectory::POS,
            )
            .base;
            (n, at.to_array().map(|c| c as i32))
        })
        .collect();
    Sample {
        ps: s.ps.clone(),
        veh: s.entities.get(&veh_num).cloned(),
        blends,
        impacts,
    }
}

fn f(v: i32) -> f32 {
    f32::from_bits(v as u32)
}

/// Per field, the snapshots that differ: a float to `tol`, an angle
/// modulo 360, an int exactly.
#[derive(Default)]
struct Tally {
    seen: BTreeMap<String, (usize, usize)>,
    /// Every miss: its snapshot, its field and both values.
    missed: Vec<(usize, String, String)>,
}

impl Tally {
    fn check(&mut self, k: usize, name: &str, retail: Option<i32>, ours: i32, kind: Kind) {
        let r = retail.unwrap_or(0);
        let same = match kind {
            Kind::Int => r == ours,
            Kind::Mask(m) => r & m == ours & m,
            Kind::Float(tol) => (f(r) - f(ours)).abs() <= tol,
            Kind::Angle(tol) => {
                let d = (f(r) - f(ours)).rem_euclid(360.0);
                d.min(360.0 - d) <= tol
            }
        };
        let e = self.seen.entry(name.to_string()).or_default();
        e.0 += 1;
        if !same {
            e.1 += 1;
            let show = |v: i32| match kind {
                Kind::Float(_) | Kind::Angle(_) => format!("{}", f(v)),
                _ => format!("{v}"),
            };
            let values = format!("retail {} ours {}", show(r), show(ours));
            self.missed.push((k, name.to_string(), values));
        }
    }

    /// Every miss is one a gap names, and every gap still misses.
    fn assert_within(&self, gaps: &[Gap]) {
        let stray: Vec<String> = self
            .missed
            .iter()
            .filter(|(k, n, _)| !gaps.iter().any(|g| g.covers(*k, n)))
            .map(|(k, n, values)| format!("snap {k} {n}: {values}"))
            .collect();
        assert!(
            stray.is_empty(),
            "{} miss(es) outside the gaps\n{}",
            stray.len(),
            stray.join("\n")
        );
        for g in gaps {
            assert!(
                self.missed.iter().any(|(k, n, _)| g.covers(*k, n)),
                "{} {:?} now matches retail; drop the gap ({})",
                g.field,
                g.snaps,
                g.why
            );
        }
    }
}

/// Snapshots where a field knowingly differs, with the reason.
struct Gap {
    field: &'static str,
    snaps: std::ops::RangeInclusive<usize>,
    why: &'static str,
}

impl Gap {
    fn covers(&self, k: usize, name: &str) -> bool {
        self.snaps.contains(&k) && name.starts_with(self.field)
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Int,
    Mask(i32),
    Float(f32),
    Angle(f32),
}

const PS_FIELDS: &[(&str, Kind)] = &[
    ("pm_type", Kind::Int),
    ("eFlags", Kind::Mask(!0x10)),
    ("pm_flags", Kind::Int),
    ("vehPos", Kind::Int),
    ("vehType", Kind::Int),
    ("vehMotion", Kind::Int),
    ("viewlocked_entNum", Kind::Int),
    ("viewangles[0]", Kind::Angle(0.01)),
    ("viewangles[1]", Kind::Angle(0.01)),
    ("origin[0]", Kind::Float(0.01)),
    ("origin[1]", Kind::Float(0.01)),
    ("origin[2]", Kind::Float(0.01)),
    ("fWeaponPosFrac", Kind::Float(0.001)),
    ("legsAnim", Kind::Int),
    ("torsoAnim", Kind::Int),
    ("weapon", Kind::Int),
    ("aimSpreadScale", Kind::Float(0.001)),
    ("weaponstate", Kind::Int),
    ("weaponTime", Kind::Int),
    ("weaponDelay", Kind::Int),
    ("eventSequence", Kind::Int),
    ("events[0]", Kind::Int),
    ("events[1]", Kind::Int),
    ("events[2]", Kind::Int),
    ("events[3]", Kind::Int),
    ("eventParms[0]", Kind::Int),
    ("eventParms[1]", Kind::Int),
    ("eventParms[2]", Kind::Int),
    ("eventParms[3]", Kind::Int),
    ("damageEvent", Kind::Int),
    ("damageCount", Kind::Int),
    ("velocity[0]", Kind::Float(0.0)),
    ("velocity[1]", Kind::Float(0.0)),
    ("velocity[2]", Kind::Float(0.0)),
    ("pm_time", Kind::Int),
    ("leanf", Kind::Float(0.001)),
    ("viewHeightCurrent", Kind::Float(0.001)),
    ("viewHeightTarget", Kind::Int),
];

const VEH_FIELDS: &[(&str, Kind)] = &[
    ("pos.trBase[0]", Kind::Float(0.01)),
    ("pos.trBase[1]", Kind::Float(0.01)),
    ("pos.trBase[2]", Kind::Float(0.01)),
    ("apos.trBase[0]", Kind::Angle(0.01)),
    ("apos.trBase[1]", Kind::Angle(0.0)),
    ("apos.trBase[2]", Kind::Angle(0.01)),
    ("angles2[0]", Kind::Angle(0.01)),
    ("angles2[1]", Kind::Angle(0.0)),
    ("angles2[2]", Kind::Angle(0.01)),
    ("origin2[0]", Kind::Int),
    ("origin2[1]", Kind::Angle(0.01)),
    ("origin2[2]", Kind::Int),
    ("leanf", Kind::Float(0.01)),
    ("time", Kind::Int),
    ("time2", Kind::Int),
    ("animMovetype", Kind::Int),
    ("otherEntityNum", Kind::Int),
    ("eFlags", Kind::Int),
    ("weapon", Kind::Int),
    ("index", Kind::Int),
    ("solid", Kind::Int),
    ("xmodel", Kind::Int),
    ("surfType", Kind::Int),
    ("attackerEntityNum", Kind::Int),
    ("fTorsoPitch", Kind::Float(0.0)),
    ("fWaistPitch", Kind::Float(0.0)),
    ("loopSound", Kind::Int),
    ("iHeadIcon", Kind::Int),
    ("iHeadIconTeam", Kind::Int),
    ("eventSequence", Kind::Int),
    ("events[0]", Kind::Int),
    ("events[1]", Kind::Int),
    ("events[2]", Kind::Int),
    ("events[3]", Kind::Int),
    ("eventParms[0]", Kind::Int),
    ("eventParms[1]", Kind::Int),
    ("eventParms[2]", Kind::Int),
    ("eventParms[3]", Kind::Int),
];

fn tally(lines: &[Line], ours: &[Sample]) -> Tally {
    let p = &PROTOCOL_V22;
    let snaps: Vec<&Snap> = lines
        .iter()
        .filter_map(|l| match l {
            Line::Snap(s) => Some(s),
            _ => None,
        })
        .collect();
    let mut t = Tally::default();
    let da = |ps: &PlayerState| PsField::DELTA_ANGLES.map(|f| ps.get(p, f));
    for (k, (r, o)) in snaps.iter().zip(ours).enumerate() {
        for (name, kind) in PS_FIELDS {
            let i = PlayerState::field_index(p, name).unwrap();
            t.check(k, name, r.wire.get(*name).copied(), o.ps.fields[i], *kind);
        }
        // `delta_angles` ride each side's own cmds, so only their step between
        // snapshots compares (coduo-vehicles.md 11.3).
        if k > 0 {
            let (r0, o0) = (snaps[k - 1].delta_angles(), da(&ours[k - 1].ps));
            let (r1, o1) = (r.delta_angles(), da(&o.ps));
            for (i, name) in ["delta_angles step[0]", "delta_angles step[1]"]
                .into_iter()
                .enumerate()
            {
                let step = |a: i32, b: i32| (b - a) & 0xffff;
                t.check(
                    k,
                    name,
                    Some(step(r0[i], r1[i])),
                    step(o0[i], o1[i]),
                    Kind::Int,
                );
            }
        }
        if let (Some(rv), Some(ov)) = (&r.veh, &o.veh) {
            for (name, kind) in VEH_FIELDS {
                let i = EntityState::field_index(p, name).unwrap();
                let mut ours = ov.fields[i];
                // The wire keeps `time` to 16 bits and `time2` to 6.
                if *name == "time" {
                    ours &= 0xffff;
                }
                t.check(
                    k,
                    &format!("veh {name}"),
                    rv.get(*name).copied(),
                    ours,
                    *kind,
                );
            }
        }
    }
    for (name, (n, miss)) in &t.seen {
        eprintln!("{name}: {miss} of {n} differ");
    }
    t
}

const TANK_SEATS: &str = "tests/fixtures/playerstate/mp_cassino-tdm-slope-8ms-tank-seats-uo.txt";

#[test]
fn the_tank_seats_replay_on_ours() {
    let text = std::fs::read_to_string(TANK_SEATS).unwrap();
    let lines = parse(&text);
    let Some(ours) = ours("mp_cassino", "panzeriv_mp", &[], &lines) else {
        return;
    };
    tally(&lines, &ours).assert_within(&[]);
}

const JEEP_SEATS: &str = "tests/fixtures/playerstate/mp_peaks-tdm-slope-8ms-jeep-seats-uo.txt";

#[test]
fn the_jeep_seats_replay_on_ours() {
    let text = std::fs::read_to_string(JEEP_SEATS).unwrap();
    let lines = parse(&text);
    let cvars = [("probe_side", "75"), ("probe_pitch", "15")];
    let Some(ours) = ours("mp_peaks", "willyjeep_mp", &cvars, &lines) else {
        return;
    };
    tally(&lines, &ours).assert_within(&[]);
}

const TANK_DRIVE: &str = "tests/fixtures/playerstate/mp_cassino-tdm-slope-8ms-tank-drive-uo.txt";
const JEEP_DRIVE: &str = "tests/fixtures/playerstate/mp_peaks-tdm-slope-8ms-jeep-drive-uo.txt";

#[test]
fn the_tank_drive_replays_on_ours() {
    let text = std::fs::read_to_string(TANK_DRIVE).unwrap();
    let lines = parse(&text);
    let Some(ours) = ours("mp_cassino", "panzeriv_mp", &[], &lines) else {
        return;
    };
    tally(&lines, &ours).assert_within(&[Gap {
        field: "veh apos.trBase[1]",
        snaps: 286..=286,
        why: "coduo-vehicles.md 14: the wire's hull yaw is a 65536th low beside a whole degree",
    }]);
    // The engine pairs ride the first two blends while the driver runs it: 187
    // for the idle, 188 for the engine.
    let driven = &ours[100];
    assert!(
        driven.blends.contains(&(187, 17, 18)),
        "{:?}",
        driven.blends
    );
    assert!(
        driven.blends.contains(&(188, 19, 20)),
        "{:?}",
        driven.blends
    );
}

#[test]
fn the_jeep_drive_replays_on_ours() {
    let text = std::fs::read_to_string(JEEP_DRIVE).unwrap();
    let lines = parse(&text);
    let cvars = [("probe_side", "75"), ("probe_pitch", "15")];
    let Some(ours) = ours("mp_peaks", "willyjeep_mp", &cvars, &lines) else {
        return;
    };
    tally(&lines, &ours).assert_within(&[]);
}

const JEEP_CLOSESPEED: &str =
    "tests/fixtures/playerstate/mp_peaks-tdm-slope-8ms-jeep-closespeed-uo.txt";

/// `probe_closespeed` halves the step's speed cap (coduo-vehicles.md 17).
#[test]
fn the_jeep_drive_under_closespeed_replays_on_ours() {
    let text = std::fs::read_to_string(JEEP_CLOSESPEED).unwrap();
    let lines = parse(&text);
    let cvars = [
        ("probe_side", "75"),
        ("probe_pitch", "15"),
        ("probe_closespeed", "0.5"),
    ];
    let Some(ours) = ours("mp_peaks", "willyjeep_mp", &cvars, &lines) else {
        return;
    };
    let why = "coduo-vehicles.md 17.1: the exit spot is 7e-5 low, and the fall off it 3 u/s slow";
    let end = usize::MAX;
    let gaps = [
        ("origin[0]", 424..=end),
        ("origin[1]", 424..=end),
        ("origin[2]", 419..=end),
        ("velocity[0]", 424..=424),
        ("velocity[1]", 424..=424),
        ("velocity[2]", 419..=424),
        ("legsAnim", 424..=424),
    ];
    tally(&lines, &ours).assert_within(&gaps.map(|(field, snaps)| Gap { field, snaps, why }));
}

const TANK_CLOSESPEED: &str =
    "tests/fixtures/playerstate/mp_cassino-tdm-slope-8ms-tank-closespeed-uo.txt";

/// Half the speed cap, and the turret held 10 degrees off the hull
/// (coduo-vehicles.md 17).
#[test]
fn the_tank_drive_under_closespeed_and_harc_replays_on_ours() {
    let text = std::fs::read_to_string(TANK_CLOSESPEED).unwrap();
    let lines = parse(&text);
    let cvars = [("probe_closespeed", "0.5"), ("probe_harc", "10")];
    let Some(ours) = ours("mp_cassino", "panzeriv_mp", &cvars, &lines) else {
        return;
    };
    tally(&lines, &ours).assert_within(&[]);
}

const JEEP_DIE: &str = "tests/fixtures/playerstate/mp_peaks-tdm-slope-8ms-jeep-die-uo.txt";

/// `probe_suicide`, coduo-vehicles.md 11.7: out of the seat on the death's frame and thrown
/// off the coasting hull a cmd at a time, then respawned on foot with `vehType` cleared.
#[test]
fn the_jeep_driver_killed_in_his_seat_replays_on_ours() {
    let text = std::fs::read_to_string(JEEP_DIE).unwrap();
    let lines = parse(&text);
    let cvars = [
        ("probe_side", "75"),
        ("probe_pitch", "15"),
        ("probe_suicide", "3.5"),
    ];
    let setup = Setup {
        // Seed 28 draws retail's death clip, `legsAnim` 20.
        seed: Some(28),
        // The first spawn the gsc moves at once; the respawn is retail's.
        pins: vec![vec![
            None,
            Some(([-832.0, -504.0, 339.125], [0.0, -90.0, 0.0])),
        ]],
    };
    let Some(ours) = replay_with("mp_peaks", "willyjeep_mp", &cvars, &lines, &setup, |_| {}) else {
        return;
    };
    tally(&lines, &ours.samples).assert_within(&[]);
}

const JEEP_BONES: &str = "tests/fixtures/playerstate/mp_peaks-tdm-slope-8ms-jeep-bones-uo.txt";
const JEEP_BONES_LOG: &str = "tests/fixtures/vehicles/mp_peaks-jeep-bones-uo.txt";

/// The steer's seat blend and its 100 ms ramp, the controls' easing and the
/// rider's frame (coduo-vehicles.md 14, "The seat blend's ramp").
#[test]
fn the_jeep_driver_s_bones_follow_retail_s() {
    let text = std::fs::read_to_string(JEEP_BONES).unwrap();
    let lines = parse(&text);
    let cvars = [
        ("probe_side", "75"),
        ("probe_pitch", "15"),
        ("probe_bones", "1"),
    ];
    let Some(ours) = replay("mp_peaks", "willyjeep_mp", &cvars, &lines) else {
        return;
    };
    let retail: Vec<String> = std::fs::read_to_string(JEEP_BONES_LOG)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let (r, o) = (
        common::bones(&retail, 0),
        common::bones(&ours.log, ours.offset),
    );
    // The links' first frame: retail's marks read the pose of the frame
    // after, ours the frame's own (one sample a bone).
    let first = r.keys().map(|(t, _)| *t).min().unwrap_or(0) + 50;
    let (mut n, mut sum, mut worst) = (0, 0.0, (0.0f32, 0, String::new()));
    for ((t, tag), a) in r.iter().filter(|((t, _), _)| *t > first) {
        let Some(b) = o.get(&(*t, tag.clone())) else {
            continue;
        };
        let d = (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max);
        n += 1;
        sum += d;
        if d > worst.0 {
            worst = (d, *t, format!("{tag}: retail {a:?} ours {b:?}"));
        }
    }
    let mean = sum / n.max(1) as f32;
    eprintln!("{n} bone samples, mean {mean:.3}, worst {worst:?}");
    assert!(n > 2000, "only {n} samples in common");
    assert!(
        mean <= 0.002,
        "the bones sit {mean} off retail's on average, worst {worst:?}"
    );
    assert!(worst.0 <= BONE_TOLERANCE, "{worst:?} off retail's");
}

/// How far a bone may sit off retail's in one sample: all read retail's to the
/// print's 0.01 but one 0.02 on the first steer.
const BONE_TOLERANCE: f32 = 0.05;

const JEEP_GUN: &str = "tests/fixtures/playerstate/mp_peaks-tdm-slope-8ms-jeep-gun-uo.txt";

/// Retail's spawn in [`JEEP_GUN_SPAWN`], tdm spawnpoint 277: a think that
/// lands sliding sets a walk before the idle, one `legsAnim` toggle more than
/// a flat spawn (coduo-vehicles.md 13.7, "The driver's idle").
const JEEP_GUN_PIN: Spot = ([-3872.0, 3064.0, -25.528], [0.0, 255.0, 0.0]);

const JEEP_GUN_SPAWN: &str =
    "tests/fixtures/playerstate/mp_peaks-tdm-slope-8ms-jeep-gun-spawn-uo.txt";

/// The spawn's think lands sliding with the walk set, so the seat reads another `legsAnim`
/// than after a still one. Compared from where [`replay`] opens a capture.
#[test]
fn the_jeep_gun_from_a_logged_spawn_replays_on_ours() {
    let text = std::fs::read_to_string(JEEP_GUN_SPAWN).unwrap();
    let lines = from_the_seat(parse(&text));
    let cvars = [("probe_side", "75"), ("probe_pitch", "15")];
    let setup = Setup {
        pins: vec![vec![Some(JEEP_GUN_PIN)]],
        ..Setup::default()
    };
    let Some(ours) = replay_with("mp_peaks", "willyjeep_mp", &cvars, &lines, &setup, |_| {}) else {
        return;
    };
    tally(&lines, &ours.samples).assert_within(&[]);
}

/// A capture logged from the spawn cut where a seated one opens: at the
/// first snapshot [`CAPTURE_LAG_MS`] past the seat, with the cmds sent
/// since the snapshot before it.
fn from_the_seat(lines: Vec<Line>) -> Vec<Line> {
    let seated = lines
        .iter()
        .find_map(|l| match l {
            Line::Snap(s) if s.wire.get("pm_type") == Some(&1) => Some(s.t),
            _ => None,
        })
        .expect("a seated snapshot");
    let first = lines
        .iter()
        .position(|l| matches!(l, Line::Snap(s) if s.t >= seated + CAPTURE_LAG_MS))
        .expect("a snapshot past the lag");
    let from = lines[..first]
        .iter()
        .rposition(|l| matches!(l, Line::Snap(_)))
        .map_or(0, |i| i + 1);
    lines.into_iter().skip(from).collect()
}

const TANK_GUN: &str = "tests/fixtures/playerstate/mp_cassino-tdm-slope-8ms-tank-gun-uo.txt";
const TANK_GUN_BONES: &str = "tests/fixtures/vehicles/mp_cassino-tank-gun-bones-uo.txt";

/// A driver boarded by use is linked with no seat offset, so every mark reads 20 above the
/// seat until his `nextvehslot` (coduo-vehicles.md 13.7, "The tank driver's link offset").
#[test]
fn the_tank_rider_s_bones_follow_retail_s_in_both_seats() {
    let text = std::fs::read_to_string(TANK_GUN).unwrap();
    let lines = parse(&text);
    // Retail's spawn did not slide: its seat's `legsAnim` is the idle, toggled
    // once since the spawn.
    let Some(ours) = replay("mp_cassino", "panzeriv_mp", &[("probe_bones", "1")], &lines) else {
        return;
    };
    tally(&lines, &ours.samples).assert_within(&[]);
    let retail: Vec<String> = std::fs::read_to_string(TANK_GUN_BONES)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let seat_of = |log: &[String], offset: i32| -> BTreeMap<i32, i32> {
        log.iter()
            .filter_map(|l| l.trim().strip_prefix("PROBE bone "))
            .map(|r| {
                let t: Vec<&str> = r.split_whitespace().collect();
                (t[0].parse::<i32>().unwrap() - offset, t[2].parse().unwrap())
            })
            .collect()
    };
    let (r, o) = (
        common::bones(&retail, 0),
        common::bones(&ours.log, ours.offset),
    );
    let seats = seat_of(&retail, 0);
    let first = r.keys().map(|(t, _)| *t).min().unwrap_or(0) + 50;
    // Per seat: samples, their sum, and the worst (miss, time, tag).
    type Worst = (f32, i32, String);
    let mut per_seat: BTreeMap<i32, (usize, f32, Worst)> = BTreeMap::new();
    for ((t, tag), a) in r.iter().filter(|((t, _), _)| *t > first) {
        let Some(b) = o.get(&(*t, tag.clone())) else {
            continue;
        };
        let d = (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max);
        let e = per_seat
            .entry(seats[t])
            .or_insert((0, 0.0, (0.0, 0, String::new())));
        e.0 += 1;
        e.1 += d;
        if d > e.2.0 {
            e.2 = (d, *t, format!("{tag}: retail {a:?} ours {b:?}"));
        }
    }
    for (seat, (n, sum, worst)) in &per_seat {
        eprintln!(
            "seat {seat}: {n} samples, mean {:.3}, worst {worst:?}",
            sum / *n as f32
        );
    }
    for (seat, mean_tol, worst_tol) in TANK_BONE_TOLERANCE {
        let (n, sum, worst) = per_seat.get(&seat).cloned().unwrap_or_default();
        assert!(n > 200, "seat {seat}: only {n} samples in common");
        let mean = sum / n as f32;
        assert!(
            mean <= mean_tol,
            "seat {seat}: mean {mean} off, worst {worst:?}"
        );
        assert!(worst.0 <= worst_tol, "seat {seat}: {worst:?} off retail's");
    }
}

/// Per seat, the mean and worst miss of one bone sample: both seats read
/// retail's marks to the print's 0.01 (driver 0, gunner 0.01 at 18500).
const TANK_BONE_TOLERANCE: [(i32, f32, f32); 2] = [(1, 0.001, 0.02), (2, 0.001, 0.02)];

/// The client draws it off its view, turned into the hull and clamped to
/// `fTorsoPitch`/`fWaistPitch` (cgame 0x300207c0).
#[test]
fn the_own_gunner_s_gun_settles_where_retail_s_server_puts_it() {
    use vcod_common::vehiclepose::{self, KIND_FOUR_WHEEL, VehicleFields};
    let text = std::fs::read_to_string(JEEP_GUN).unwrap();
    let snaps: Vec<Snap> = parse(&text)
        .into_iter()
        .filter_map(|l| match l {
            Line::Snap(s) => Some(s),
            _ => None,
        })
        .collect();
    let f = |m: &BTreeMap<String, i32>, k: &str| f32::from_bits(*m.get(k).unwrap_or(&0) as u32);
    let diff = |a: f32, b: f32| ((a - b + 540.0).rem_euclid(360.0) - 180.0).abs();
    let (mut n, mut worst, mut worst_on, mut pinned) = (0, 0.0f32, 0.0f32, 0);
    for w in snaps.windows(2) {
        let (prev, s) = (&w[0], &w[1]);
        let (Some(pv), Some(v)) = (&prev.veh, &s.veh) else {
            continue;
        };
        let gun = |m: &BTreeMap<String, i32>| [f(m, "angles2[2]"), f(m, "origin2[1]")];
        let view = |m: &BTreeMap<String, i32>| [0, 1].map(|i| f(m, &format!("viewangles[{i}]")));
        if s.wire.get("vehPos") != Some(&2)
            || gun(pv) != gun(v)
            || view(&prev.wire) != view(&s.wire)
        {
            continue; // the server's gun still turning
        }
        let i = |k: &str| *v.get(k).unwrap_or(&0);
        let fields = VehicleFields {
            body_packed: [i("origin2[0]"), i("origin2[2]")],
            turret: [f(v, "angles2[0]"), f(v, "angles2[1]")],
            gunner: gun(v),
            steer: f(v, "leanf"),
            tread_ms: i("time"),
            kind: i("surfType"),
            gunner_spans: [f(v, "fTorsoPitch"), f(v, "fWaistPitch")],
        };
        assert_eq!(fields.kind, KIND_FOUR_WHEEL);
        let mut pose = vehiclepose::lerp(&fields, &fields, 0.0);
        let [vp, vy] = view(&s.wire);
        let hull = [0, 1, 2].map(|k| f(v, &format!("apos.trBase[{k}]")));
        vehiclepose::own_gunner(&mut pose, [vp, vy, 0.0], hull, fields.gunner_spans);
        // A 16-bit angle reads the span's 30 as 29.998.
        let [up, down] = fields.gunner_spans;
        let on_span = diff(fields.gunner[0], -up) < 0.01 || diff(fields.gunner[0], down) < 0.01;
        let (dp, dy) = (
            diff(pose.gunner_gun[0], fields.gunner[0]),
            diff(pose.gunner_base[1], fields.gunner[1]),
        );
        assert!(
            dp < 0.02,
            "t={} ours {pose:?} wire {:?}",
            s.t,
            fields.gunner
        );
        // On a span the client turns the clamped view back into the hull, so its yaw comes
        // off the tilted frame; the server clamps the pitch alone.
        let tol = if on_span { 1.0 } else { 0.02 };
        assert!(dy < tol, "t={} ours {pose:?} wire {:?}", s.t, fields.gunner);
        if on_span {
            worst_on = worst_on.max(dy);
        } else {
            worst = worst.max(dy.max(dp));
        }
        n += 1;
        pinned += usize::from(on_span);
    }
    eprintln!("{n} settled, {pinned} on a pitch span (yaw within {worst_on}), worst off {worst}");
    assert!(n > 100 && pinned > 20, "{n} settled, {pinned} pinned");
}

/// `ClientSpawn` takes him out of the seat (0x44df4) and thinks on his last
/// cmd, inside the spawning thread (coduo-vehicles.md 11.5).
#[test]
fn a_driver_spawned_out_of_the_seat_reads_retail_s_origin() {
    let Some(mut b) = board("mp_cassino", "panzeriv_mp", &[("probe_respawn", "3")]) else {
        return;
    };
    let fixture = include_str!("fixtures/seatspawn/mp_cassino-tank-uo.txt");
    // The capture's `ram` sits 2 s, then holds forward.
    for i in 0..120 {
        let mut c = holding(&b.cl, 0);
        if i >= 40 {
            c.forward = 127;
        }
        b.frame(c);
        if b.sv
            .script_log()
            .iter()
            .any(|l| l.starts_with("PROBE seat "))
        {
            break;
        }
    }
    let read = |l: &str| l.split(' ').skip(3).collect::<Vec<_>>().join(" ");
    let theirs = fixture
        .lines()
        .find(|l| l.starts_with("PROBE seat "))
        .map(read)
        .unwrap();
    let mine =
        b.sv.script_log()
            .iter()
            .find(|l| l.starts_with("PROBE seat "))
            .map(|l| read(l))
            .expect("our PROBE seat");
    assert_eq!(
        mine, theirs,
        "origin and angles the script reads after the spawn"
    );
}

/// The Flak 88 never moves: its gunner gets out at `tag_detach`, 24 units left of the seat
/// (coduo-vehicles.md 11.2, "The Flak 88").
#[test]
fn the_flak_s_gunner_gets_out_beside_his_seat() {
    let Some(mut b) = board("mp_foy", "Flak88_MP", &[]) else {
        return;
    };
    let p = &PROTOCOL_V22;
    for _ in 0..40 {
        let c = holding(&b.cl, 0);
        b.frame(c);
    }
    let c = holding(&b.cl, BUTTON_USE);
    b.frame(c);
    for _ in 0..3 {
        if !seated(&b.cl) {
            break;
        }
        let c = holding(&b.cl, 0);
        b.frame(c);
    }
    assert!(!seated(&b.cl), "still at the gun");
    let at = b.cl.snapshots().newest().unwrap().ps.origin(p);
    let retail = [-5639.35, -5802.43, 220.45];
    assert!(
        (0..3).all(|i| (at[i] - retail[i]).abs() < 0.01),
        "out at {at:?}, retail's at {retail:?}"
    );
}

/// A script's blasts over a manned vehicle whose health is 1 (coduo-vehicles.md 13.3, "A script's
/// blast"): under 100 none counts, and the riders of a killed one are out before the next victim.
#[test]
fn a_scripted_blast_on_a_manned_vehicle_is_retail_uo_s() {
    let retail = include_str!("fixtures/vehicles/mp_foy-blast-manned-uo.txt");
    for run in retail.split("\nvehicle ").skip(1) {
        let (kind, lines) = run.split_once('\n').unwrap();
        let Some(mut b) = board("mp_foy", kind, &[("probe_blast", "3")]) else {
            return;
        };
        // The capture's client holds the view he was set down with, which turns the Flak.
        let mut log = b.sv.script_log().iter();
        let placed = log.rfind(|l| l.starts_with("PROBE place"));
        let yaw: f32 = placed.unwrap().rsplit(' ').next().unwrap().parse().unwrap();
        for _ in 0..80 {
            let da = |i| {
                (b.cl.snapshots().newest().unwrap().ps).get(&PROTOCOL_V22, PsField::DELTA_ANGLES[i])
            };
            let view = [10.0, yaw, 0.0].map(common::angle_to_short);
            let c = UserCmd {
                angles: std::array::from_fn(|i| (view[i] - da(i)) & 0xffff),
                ..holding(&b.cl, 0)
            };
            b.frame(c);
        }
        let ours = b.sv.script_log().iter().filter_map(|l| {
            let f: Vec<&str> = l.split(';').collect();
            match f[..] {
                [what @ ("D" | "K"), .., damage, mod_, _] => {
                    Some(format!("{what} {damage} {mod_}"))
                }
                _ => l.starts_with("PROBE blast").then(|| l.clone()),
            }
        });
        // The frame after has run as many of his cmds as the client sent.
        let strip = |l: &str| match l.starts_with("PROBE blast 0 ") {
            true => l.split(" (").next().unwrap().to_string(),
            false => l.to_string(),
        };
        let ours: Vec<String> = ours.map(|l| strip(&l)).collect();
        let retail: Vec<String> = lines.lines().map(strip).collect();
        assert_eq!(ours, retail, "{kind}");
    }
}

/// His turn links him with no seat offset, 20 above where his end frame puts `ps.origin`, until a
/// `nextvehslot` asks for a slot (coduo-vehicles.md 13.7, "The tank driver's link offset").
#[test]
fn a_tank_driver_boarded_by_use_sits_in_the_area_tree_at_his_link() {
    let Some(mut b) = board("mp_cassino", "panzeriv_mp", &[]) else {
        return;
    };
    let p = &PROTOCOL_V22;
    // Held still long enough for the turret to settle, whose turn moves
    // the seat between the link and the end frame.
    let lift = |b: &mut Boarded| {
        for _ in 0..100 {
            let c = holding(&b.cl, 0);
            b.frame(c);
        }
        let ps = &b.cl.snapshots().newest().unwrap().ps;
        let (mins, _) = b.sv.test_area_link(0).expect("the driver is linked");
        let mins_z = f(ps.field_i32(p, "mins[2]"));
        let origin_z = ps.origin(p)[2];
        mins[2] - mins_z - origin_z
    };
    let first = lift(&mut b);
    // A link box is grown a unit each way (`SV_LinkEntity`).
    assert!(
        (first - 19.0).abs() < 1e-3,
        "first stint: {first} above the seat"
    );
    for seat in [2, 1] {
        b.cl.send_reliable("nextvehslot");
        for _ in 0..60 {
            let c = holding(&b.cl, 0);
            b.frame(c);
            if b.cl.snapshots().newest().unwrap().ps.field_i32(p, "vehPos") == seat {
                break;
            }
        }
    }
    let back = lift(&mut b);
    assert!(
        (back + 1.0).abs() < 1e-3,
        "back in the driver's seat: {back}"
    );
}

/// `ClientDisconnect` lets go of a vehicle seat first (0x45433).
#[test]
fn a_driver_who_leaves_the_server_frees_his_seat() {
    let Some(mut b) = board("mp_cassino", "panzeriv_mp", &[]) else {
        return;
    };
    b.cl.disconnect();
    // Past `sv_zombietime`, or the next one from this address gets slot 0 back, where the
    // leaver's seat would be his own.
    for _ in 0..50 {
        b.now += Duration::from_millis(common::FRAME_MS as u64);
        step(&mut b.sv, &b.q, &mut b.cl, b.now);
    }
    b.sv.set_cvar("sv_privateClients", "1");
    b.sv.set_cvar("sv_privatePassword", "x");
    let q = Rc::new(RefCell::new(Queues::default()));
    let (cl, ..) = take_seat(&mut b.sv, &q, &mut b.now);
    let ps = &cl.snapshots().newest().unwrap().ps;
    let [slot, seat] = ["clientNum", "vehPos"].map(|n| ps.field_i32(&PROTOCOL_V22, n));
    assert_eq!((slot, seat), (1, 1), "his slot and his seat");
}

const TANK_RESPAWN: &str =
    "tests/fixtures/playerstate/mp_cassino-tdm-slope-8ms-tank-respawn-uo.txt";

/// `PROBE seatnext`, a frame later: he has fallen and walked as far as those
/// cmds' clock took him.
#[test]
fn a_driver_spawned_out_of_the_seat_moves_on_retail_s_cmds() {
    let text = std::fs::read_to_string(TANK_RESPAWN).unwrap();
    let lines = parse(&text);
    let Some(ours) = replay(
        "mp_cassino",
        "panzeriv_mp",
        &[("probe_respawn", "3")],
        &lines,
    ) else {
        return;
    };
    let fixture = include_str!("fixtures/seatspawn/mp_cassino-tank-cmds-uo.txt");
    let read = |log: &mut dyn Iterator<Item = &str>, offset: i32| -> Vec<String> {
        log.filter(|l| l.starts_with("PROBE seat"))
            .map(|l| {
                let t: Vec<&str> = l.splitn(4, ' ').collect();
                let at = t[2].parse::<i32>().unwrap() - offset;
                format!("{} {at} {}", t[1], t[3])
            })
            .collect()
    };
    let theirs = read(&mut fixture.lines(), 0);
    let mine = read(&mut ours.log.iter().map(String::as_str), ours.offset);
    assert_eq!(theirs.len(), 2, "retail's seat and seatnext");
    assert_eq!(
        mine, theirs,
        "what the script reads after the spawn and a frame later"
    );
    tally(&lines, &ours.samples).assert_within(&[]);
}

/// Every impact in the order it first showed on a snapshot.
fn new_impacts(snaps: impl Iterator<Item = Vec<(u32, [i32; 3])>>) -> Vec<[i32; 3]> {
    let mut prev = Vec::new();
    let mut out = Vec::new();
    for cur in snaps {
        out.extend(cur.iter().filter(|i| !prev.contains(*i)).map(|i| i.1));
        prev = cur;
    }
    out
}

const JEEP_RIDER: &str = "tests/fixtures/playerstate/mp_peaks-tdm-slope-8ms-jeep-rider-uo.txt";

/// UO's `CalcMuzzlePoint` puts a rider's muzzle 28 over his origin, not at his eye
/// (cod11-combat.md 2.1); the kar98k has no spread (`common::STEADY_WEAPON`).
#[test]
fn the_jeep_passenger_s_round_lands_as_on_retail() {
    let text = std::fs::read_to_string(JEEP_RIDER).unwrap();
    let lines = parse(&text);
    let cvars = [("probe_side", "75"), ("probe_pitch", "15")];
    let Some(ours) = replay_with(
        "mp_peaks",
        "willyjeep_mp",
        &cvars,
        &lines,
        &Setup::default(),
        |fs| common::steady_weapon(fs, "kar98k_mp"),
    ) else {
        return;
    };
    let retail = new_impacts(lines.iter().filter_map(|l| match l {
        Line::Snap(s) => Some(s.imp.clone()),
        Line::Cmd(_) => None,
    }));
    let ours = new_impacts(ours.samples.iter().map(|s| s.impacts.clone()));
    assert_eq!(retail.len(), 1, "{retail:?}");
    assert_eq!(ours.len(), retail.len(), "retail {retail:?} ours {ours:?}");
    for (r, o) in retail.iter().zip(&ours) {
        // Both snapped to whole units: one muzzle lands on one unit, or the
        // next across an edge.
        assert!(
            r.iter().zip(o).all(|(a, b)| (a - b).abs() <= 1),
            "retail {r:?} ours {o:?}"
        );
    }
}
