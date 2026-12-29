//! `client-probes/probe_snapcull` on ours against a retail run of it
//! (`tests/fixtures/entities/snapcull-carentan-*.txt`): the subject's
//! entity lists and the viewer's compass word from the `quiet` step on.
//! Shared by `uocull_ab` (1.1, UO) and `cull15_ab` (1.5), as are the step
//! readers their own cull probes use.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::{Duration, Instant};
use vcod_common::net::Msec;
use vcod_common::net::msg::NULL_USERCMD;
use vcod_common::net::protocol::Cod1Wire;
use vcod_common::net::snapshot::Snapshot;
use vcod_server::Server;

/// An entity list as `number:eType`, the wire's type.
pub type Ents = BTreeSet<String>;
/// A side's run: its `PROBE step` lines and every change of its list.
pub type Run = (Vec<(String, i32)>, Vec<(i32, Ents)>);

fn step_line(l: &str) -> Option<(String, i32)> {
    let rest = l.trim().strip_prefix("PROBE step ")?;
    let (name, t) = rest.split_once(' ')?;
    Some((name.to_string(), t.trim().parse().ok()?))
}

/// `s`'s entities but the event ones.
fn ents(s: &Snapshot, p: &Cod1Wire) -> Ents {
    s.entities
        .iter()
        .map(|(n, e)| (n, e.field_i32(p, "eType")))
        .filter(|&(_, t)| p.event_of(t).is_none())
        .map(|(n, t)| format!("{n}:{t}"))
        .collect()
}

/// A capture's `EDGE ents` lists but the event entities.
fn edge_ents(text: &str, p: &Cod1Wire) -> Vec<(i32, Ents)> {
    text.lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("EDGE ents serverTime=")?;
            let (t, list) = rest.split_once(" [")?;
            let ents = list
                .trim_end_matches(']')
                .split_whitespace()
                .filter(|e| {
                    let t: i32 = e.split_once(':').unwrap().1.parse().unwrap();
                    p.event_of(t).is_none()
                })
                .map(str::to_string)
                .collect();
            Some((t.parse().ok()?, ents))
        })
        .collect()
}

/// A capture's run.
pub fn retail_run(fixture: &str, p: &Cod1Wire) -> Run {
    let text = std::fs::read_to_string(fixture).expect("read the fixture");
    (
        text.lines().filter_map(step_line).collect(),
        edge_ents(&text, p),
    )
}

/// Ours: one idle client for `ms` at most, to the probe's last step.
pub fn our_run(mut sv: Server, mut now: Instant, p: &Cod1Wire, ms: i64) -> Run {
    super::run_alone(&mut sv, &mut now, super::PROBE_JOIN_MS);
    let q = Rc::new(RefCell::new(super::Queues::default()));
    let mut cl = super::connect(&mut sv, &q, &mut now);
    let mut snaps: Vec<(i32, Ents)> = Vec::new();
    let mut seen = i32::MIN;
    for _ in 0..(ms / super::FRAME_MS) {
        now += Duration::from_millis(super::FRAME_MS as u64);
        cl.send_frame(&NULL_USERCMD);
        super::step(&mut sv, &q, &mut cl, now);
        if let Some(s) = cl.snapshots().newest()
            && s.server_time != Msec::from_raw(seen)
        {
            seen = s.server_time.raw();
            let list = ents(s, p);
            if snaps.last().is_none_or(|(_, e)| *e != list) {
                snaps.push((s.server_time.raw(), list));
            }
        }
        if stepped_done(&sv) {
            break;
        }
    }
    (steps(&sv), snaps)
}

fn stepped_done(sv: &Server) -> bool {
    sv.script_log()
        .iter()
        .any(|l| l.contains("PROBE step done"))
}

fn steps(sv: &Server) -> Vec<(String, i32)> {
    sv.script_log()
        .iter()
        .filter_map(|l| step_line(l))
        .collect()
}

/// Each step's run of distinct lists, timed from the step's line: the list
/// in force when the line was logged (at 0), then every different one before
/// the next step.
pub fn by_step(
    steps: &[(String, i32)],
    snaps: &[(i32, Ents)],
) -> BTreeMap<String, Vec<(i32, Ents)>> {
    let mut out = BTreeMap::new();
    for (i, (name, t)) in steps.iter().enumerate() {
        let end = steps.get(i + 1).map_or(i32::MAX, |s| s.1);
        let mut run: Vec<(i32, Ents)> = Vec::new();
        let at = snaps
            .iter()
            .rev()
            .find(|(st, _)| st <= t)
            .map(|(_, e)| (*t, e));
        let later = snaps
            .iter()
            .filter(|(st, _)| st > t && *st < end)
            .map(|(st, e)| (*st, e));
        for (st, e) in at.into_iter().chain(later) {
            if run.last().map(|(_, l)| l) != Some(e) {
                run.push((st - t, e.clone()));
            }
        }
        out.insert(name.clone(), run);
    }
    out
}

/// A side's `probe_snapcull` run: the step lines, the viewer's compass
/// word and the subject's entity list, each at every change.
struct SnapRun {
    steps: Vec<(String, i32)>,
    compass: Vec<(i32, i32)>,
    subject: Vec<(i32, Ents)>,
}

impl SnapRun {
    /// Every change from the `quiet` step to `done`, as (ms past `quiet`,
    /// value), the value in force at `quiet` first.
    fn past_quiet<T: Clone + PartialEq>(&self, changes: &[(i32, T)]) -> Vec<(i32, T)> {
        let at = |name: &str| self.steps.iter().find(|(n, _)| n == name).unwrap().1;
        let (quiet, done) = (at("quiet"), at("done"));
        let mut out: Vec<(i32, T)> = Vec::new();
        let first = changes.iter().rev().find(|(t, _)| *t <= quiet);
        for (t, v) in first
            .into_iter()
            .chain(changes.iter().filter(|(t, _)| *t > quiet && *t < done))
        {
            if out.last().is_none_or(|(_, l)| l != v) {
                out.push(((*t - quiet).max(0), v.clone()));
            }
        }
        out
    }
}

fn retail(path: &str, p: &Cod1Wire) -> SnapRun {
    let text = std::fs::read_to_string(path).expect("read the fixture");
    let field = |l: &str, key: &str| -> Option<String> {
        l.split_whitespace()
            .find_map(|w| w.strip_prefix(key))
            .map(str::to_string)
    };
    let compass = text
        .lines()
        .filter(|l| l.starts_with("COMPASS "))
        .filter_map(|l| {
            let t = field(l, "t=")?.parse().ok()?;
            let info = field(l, "info=0x")?;
            Some((t, u32::from_str_radix(&info, 16).ok()? as i32))
        })
        .collect();
    let subject = edge_ents(&text, p);
    SnapRun {
        steps: text.lines().filter_map(step_line).collect(),
        compass,
        subject,
    }
}

fn ours(fs: vcod_common::pk3::Pk3Fs, p: &'static Cod1Wire, cvars: &[(&str, &str)]) -> SnapRun {
    use super::{ClientEnd, Queues};
    use vcod_common::net::NetClient;
    const SNAP_MAP: &str = "mp_carentan";
    let (mut sv, mut now) = super::Boot {
        proto: Some(p),
        cvars,
        script: Some(include_str!(
            "../../../gsc/tests/fixtures/semantics/client-probes/probe_snapcull.gsc"
        )),
        ..super::Boot::new(SNAP_MAP, "probe_snapcull")
    }
    .start(fs);
    let (qa, qb) = (
        Rc::new(RefCell::new(Queues::default())),
        Rc::new(RefCell::new(Queues::default())),
    );
    let mut viewer = NetClient::start_with_qport(ClientEnd(qa.clone()), now, 0x2001);
    let mut subject = NetClient::start_with_qport(ClientEnd(qb.clone()), now, 0x2002);
    let mut compass: Vec<(i32, i32)> = Vec::new();
    let mut lists: Vec<(i32, Ents)> = Vec::new();
    let (mut seen_v, mut seen_s) = (i32::MIN, i32::MIN);
    for _ in 0..(60_000 / super::FRAME_MS) {
        now += Duration::from_millis(super::FRAME_MS as u64);
        viewer.send_frame(&NULL_USERCMD);
        subject.send_frame(&NULL_USERCMD);
        super::step_pair(&mut sv, (&qa, &mut viewer), (&qb, &mut subject), now);
        if let Some(s) = viewer.snapshots().newest()
            && s.server_time != Msec::from_raw(seen_v)
        {
            seen_v = s.server_time.raw();
            let info = s.ps.field_i32(p, "iCompassFriendInfo");
            if compass.last().is_none_or(|(_, i)| *i != info) {
                compass.push((s.server_time.raw(), info));
            }
        }
        if let Some(s) = subject.snapshots().newest()
            && s.server_time != Msec::from_raw(seen_s)
        {
            seen_s = s.server_time.raw();
            let list = ents(s, p);
            if lists.last().is_none_or(|(_, e)| *e != list) {
                lists.push((s.server_time.raw(), list));
            }
        }
        if stepped_done(&sv) {
            break;
        }
    }
    SnapRun {
        steps: steps(&sv),
        compass,
        subject: lists,
    }
}

/// `probe_snapcull`'s rows, retail's `fixture` against ours.
pub fn matches(fixture: &str, fs: vcod_common::pk3::Pk3Fs, p: &'static Cod1Wire) {
    matches_with(fixture, fs, p, &[]);
}

/// [`matches`] with the probe's `cvars` set on ours as retail's run set them.
pub fn matches_with(
    fixture: &str,
    fs: vcod_common::pk3::Pk3Fs,
    p: &'static Cod1Wire,
    cvars: &[(&str, &str)],
) {
    let r = retail(fixture, p);
    let o = ours(fs, p, cvars);
    let names = |s: &SnapRun| s.steps.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&r), names(&o), "steps");
    let fmt = |c: Vec<(i32, i32)>| {
        c.into_iter()
            .map(|(t, i)| (t, format!("{i:#010x}")))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        fmt(o.past_quiet(&o.compass)),
        fmt(r.past_quiet(&r.compass)),
        "the viewer's iCompassFriendInfo past quiet, (ms, word)"
    );
    let (rs, os) = (r.past_quiet(&r.subject), o.past_quiet(&o.subject));
    assert_eq!(
        os.iter().map(|(t, e)| (*t, e.len())).collect::<Vec<_>>(),
        rs.iter().map(|(t, e)| (*t, e.len())).collect::<Vec<_>>(),
        "the subject's lists past quiet, (ms, entities)"
    );
    for ((t, a), (_, b)) in rs.iter().zip(&os) {
        assert!(
            a == b,
            "+{t}: retail only {:?}, ours only {:?}",
            a.difference(b).collect::<Vec<_>>(),
            b.difference(a).collect::<Vec<_>>()
        );
    }
}
