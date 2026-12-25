//! Bot stall scenarios: one bot placed where a bot_match census saw one
//! stall, sent to the waypoint it was on its way to, for a tick budget,
//! with the navigation state it had there when the line carries it; or,
//! a replay line, the census match itself run to the window's start. A
//! `trial=` turns a candidate rule on (`bots::trial`), on a replay line at
//! the window's start: the match plays without it, the window with it.
//! `control=1` on a replay line turns every bot's random draws over from
//! the window's start, a change to no rule (`bots::trial::control`).
//! Each line of `fixtures/bot_scenarios.txt` is one scenario, made by
//! `tools/stall_scenarios.py` or by hand (docs/dev/testing.md, "Bot
//! scenarios"). `BOT_SCENARIOS=<file>` runs another list.
//!
//! A `cod11` line needs `COD_DIR` at 1.1 and a `uo` line `COD_DIR` at UO;
//! the others skip. The lines parse without an install, so CI checks them.

use crate::common;
use std::time::Duration;
use vcod_server::bots::trial::Trials;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Game {
    Cod11,
    Uo,
}

/// How a run ended. `Reached` and `Left` pass; `Out`, the bot died or
/// stopped playing, is neither a stall nor a way through. `Stale`: the
/// line's state does not fit the graph, and the line is skipped.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Outcome {
    Reached,
    Left,
    Stall,
    Out,
    Stale,
}

impl Outcome {
    fn passed(self) -> bool {
        matches!(self, Outcome::Reached | Outcome::Left)
    }
}

#[derive(Debug)]
struct Scenario {
    line: usize,
    game: Game,
    map: String,
    gametype: String,
    start: [f32; 3],
    yaw: f32,
    /// The goals the bot is sent to, each from its tick of the run on
    /// (`goal=x,y,z@T`, `@0` left out): the first from the start.
    goals: Vec<(usize, [f32; 3])>,
    ticks: usize,
    /// Passes standing on the ground within this distance of the last goal
    /// across, and within [`REACH_DZ`] of its height.
    reach: Option<f32>,
    /// Passes beyond this distance of `start`: the census's 150-unit window.
    leave: Option<f32>,
    /// `Stall` or `Reached` (`expect=pass`: either way through).
    expect: Outcome,
    /// Teammates held at these spots for the run (`mate=`, repeated): the
    /// bodies a census bot found in its way.
    mates: Vec<[f32; 3]>,
    /// Enemies held at these spots, not shooting (`foe=`, repeated).
    foes: Vec<[f32; 3]>,
    /// The census bot's follower and clocks at the window's start
    /// (`state=`, `vcod_server::bots::BotState`), put back before the
    /// first tick.
    state: Option<vcod_server::bots::BotState>,
    /// The census match itself, run to the window's start (`seed=`,
    /// `bots=`, `at=`, `bot=`): every bot plays as it did there, and `bot`
    /// is watched from `at` for `ticks`.
    replay: Option<Replay>,
    /// Candidate rules turned on before the run's tick `T` (`trial=name@T`,
    /// `bots::trial`): a replay's ticks count from the match's start and
    /// default to `at`, the window's first; a one-bot line's from its first
    /// tick, default 0.
    trials: Vec<(usize, Trials)>,
}

/// A `bot_match` census match replayed to a stall window's start: its
/// seed, its bot count, the ticks run before the window and the stalled
/// bot's slot. `bot_match`'s setup (`run` in its example), so a rerun
/// plays the same match.
#[derive(Clone, Copy, Debug)]
struct Replay {
    seed: u64,
    bots: usize,
    at: usize,
    bot: usize,
    /// `bot_match REDRAW=1`'s own draw for the bots (`redraw=1`).
    redraw: bool,
}

/// How far a body standing at a node can be above or below it: a bot
/// pinned on a step under its goal has not reached it.
const REACH_DZ: f32 = 8.0;

fn vec3(v: &str) -> Result<[f32; 3], String> {
    let p: Vec<f32> = v
        .split(',')
        .map(|x| x.parse().map_err(|_| format!("bad number {x:?}")))
        .collect::<Result<_, _>>()?;
    p.try_into().map_err(|_| format!("{v:?} is not x,y,z"))
}

/// One fixture line, `None` for a blank or `#` line:
/// `<cod11|uo> <map> <gametype> start=x,y,z yaw=deg goal=x,y,z[@T]...
/// ticks=N [reach=R] [leave=R] [mate=x,y,z]... [foe=x,y,z]... [state=S]
/// [trial=name[@T]]... [control=1] expect=<stall|pass> [# note]`.
fn parse(line: usize, text: &str) -> Result<Option<Scenario>, String> {
    let text = text.split('#').next().unwrap_or("").trim();
    if text.is_empty() {
        return Ok(None);
    }
    let mut words = text.split_whitespace();
    let mut head = || words.next().ok_or("needs <game> <map> <gametype>");
    let game = match head()? {
        "cod11" => Game::Cod11,
        "uo" => Game::Uo,
        g => return Err(format!("unknown game {g:?}")),
    };
    let (map, gametype) = (head()?.to_string(), head()?.to_string());
    let (mut start, mut yaw, mut ticks, mut reach, mut leave, mut expect) =
        (None, None, None, None, None, None);
    let (mut goals, mut mates, mut foes, mut state) = (Vec::new(), Vec::new(), Vec::new(), None);
    let (mut seed, mut bots, mut at, mut bot) = (None, None, None, None);
    let mut redraw = None;
    let mut trials: Vec<(Option<usize>, Trials)> = Vec::new();
    for w in words {
        let (k, v) = w.split_once('=').ok_or(format!("{w:?} is not key=value"))?;
        let num = |v: &str| v.parse::<f32>().map_err(|_| format!("bad number {v:?}"));
        match k {
            "start" => start = Some(vec3(v)?),
            "yaw" => yaw = Some(num(v)?),
            "goal" => {
                let (p, at) = v.split_once('@').unwrap_or((v, "0"));
                let at = at.parse().map_err(|_| format!("bad goal tick {at:?}"))?;
                if goals.last().map_or(at != 0, |&(t, _)| at <= t) {
                    return Err(format!("goal@{at}: the first at 0, then later ticks"));
                }
                goals.push((at, vec3(p)?));
            }
            "ticks" => ticks = Some(v.parse().map_err(|_| format!("bad ticks {v:?}"))?),
            "reach" => reach = Some(num(v)?),
            "leave" => leave = Some(num(v)?),
            "mate" => mates.push(vec3(v)?),
            "foe" => foes.push(vec3(v)?),
            "state" => state = Some(v.parse()?),
            "seed" => seed = Some(v.parse().map_err(|_| format!("bad seed {v:?}"))?),
            "bots" => bots = Some(v.parse().map_err(|_| format!("bad bots {v:?}"))?),
            "at" => at = Some(v.parse().map_err(|_| format!("bad at {v:?}"))?),
            "bot" => bot = Some(v.parse().map_err(|_| format!("bad bot {v:?}"))?),
            "redraw" => {
                redraw = Some(match v {
                    "0" => false,
                    "1" => true,
                    _ => return Err(format!("redraw={v:?}: 0 or 1")),
                })
            }
            "control" => match v {
                "0" => {}
                "1" => trials.push((None, Trials::CONTROL)),
                _ => return Err(format!("control={v:?}: 0 or 1")),
            },
            "trial" => {
                let (name, at) = match v.split_once('@') {
                    Some((n, t)) => (
                        n,
                        Some(t.parse().map_err(|_| format!("bad trial tick {t:?}"))?),
                    ),
                    None => (v, None),
                };
                trials.push((at, Trials::named(name)?));
            }
            "expect" => {
                expect = Some(match v {
                    "stall" => Outcome::Stall,
                    "pass" => Outcome::Reached,
                    _ => return Err(format!("expect={v:?}: stall or pass")),
                })
            }
            _ => return Err(format!("unknown key {k:?}")),
        }
    }
    let replay = match (seed, bots, at, bot) {
        (None, None, None, None) if redraw.is_none() => None,
        (Some(seed), Some(bots), Some(at), Some(bot)) => Some(Replay {
            seed,
            bots,
            at,
            bot,
            redraw: redraw.unwrap_or(false),
        }),
        _ => return Err("a replay needs seed=, bots=, at= and bot=".into()),
    };
    if replay.is_none() && trials.iter().any(|t| t.1 == Trials::CONTROL) {
        return Err("control=1 needs a replay".into());
    }
    if replay.is_some() {
        // The match plays every bot: nothing is placed, held or sent.
        if !goals.is_empty() || !mates.is_empty() || !foes.is_empty() {
            return Err("a replay takes no goal=, mate= or foe=".into());
        }
        if state.is_some() || yaw.is_some() || reach.is_some() || leave.is_none() {
            return Err("a replay takes leave= and no state=, yaw= or reach=".into());
        }
    } else if goals.is_empty() {
        return Err("needs goal=".into());
    }
    if reach.is_none() && leave.is_none() {
        return Err("needs reach= or leave=".into());
    }
    let ticks: usize = ticks.ok_or("needs ticks=")?;
    // A replay's window runs `ticks` samples, `at` its first.
    let (first, end) = replay.map_or((0, ticks), |r| (r.at, (r.at + ticks).saturating_sub(1)));
    let trials = trials
        .into_iter()
        .map(|(t, set)| match t.unwrap_or(first) {
            t if t < end => Ok((t, set)),
            t => Err(format!("trial@{t}: past the run's {end} ticks")),
        })
        .collect::<Result<_, _>>()?;
    Ok(Some(Scenario {
        line,
        game,
        map,
        gametype,
        start: start.ok_or("needs start=")?,
        yaw: match replay {
            Some(_) => 0.0,
            None => yaw.ok_or("needs yaw=")?,
        },
        goals,
        ticks,
        reach,
        leave,
        expect: expect.ok_or("needs expect=")?,
        mates,
        foes,
        state,
        replay,
        trials,
    }))
}

impl Scenario {
    /// Turns on the trials due before the run's tick `n`.
    fn switch(&self, sv: &mut vcod_server::Server, n: usize) {
        for &(_, t) in self.trials.iter().filter(|t| t.0 == n) {
            sv.test_bot_trial(t, true);
        }
    }
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    glam::Vec3::from(a).distance(glam::Vec3::from(b))
}

fn across(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Runs `s` on a server of its own: the outcome, the ticks it took and
/// where the bot ended. `None` when its install is missing.
fn run(s: &Scenario) -> Option<(Outcome, usize, [f32; 3])> {
    let fs = match s.game {
        Game::Cod11 => vcod_common::testing::game_fs_11(),
        Game::Uo => vcod_common::testing::uo_fs(),
    }?;
    if let Some(r) = s.replay {
        // The lines run 8 at a time already.
        return Some(vcod_server::bots::with_threads(1, || replay(s, r, fs)));
    }
    let mut cfg = common::cfg(&s.map, &s.gametype);
    cfg.bots = 1 + s.mates.len() + s.foes.len();
    let bots = cfg.bots;
    let (mut sv, mut now) = common::Boot {
        proto: (s.game == Game::Uo).then_some(&vcod_common::net::protocol::PROTOCOL_V22),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    let mut tick = |sv: &mut vcod_server::Server| {
        now += Duration::from_millis(50);
        sv.tick(now);
    };
    let slots = (0..1200)
        .find_map(|_| {
            tick(&mut sv);
            let playing: Vec<usize> = sv
                .bot_slots()
                .into_iter()
                .filter(|slot| sv.bot_body(*slot).is_some_and(|b| b.playing))
                .collect();
            let goal = s.goals[0].1;
            // A state's goal stands chest high off the graph; its nodes
            // are checked on restore.
            let graph = match s.state {
                Some(_) => playing
                    .first()
                    .is_some_and(|&b| sv.test_bot_state(b).is_some()),
                None => sv.test_nav_route(goal, goal).is_some(),
            };
            (playing.len() == bots && graph).then_some(playing)
        })
        .unwrap_or_else(|| {
            panic!(
                "line {}: no playing bots on a graph holding the goal",
                s.line
            )
        });
    let slot = slots[0];
    // A start's z is rounded to the unit: 1 up keeps it out of the floor.
    let lift = |p: [f32; 3]| [p[0], p[1], p[2] + 1.0];
    let start = lift(s.start);
    if !s.mates.is_empty() || !s.foes.is_empty() {
        sv.test_set_client_team(slot, "axis");
    }
    let held = s.mates.iter().map(|&p| ("axis", p));
    for (&m, (team, p)) in slots[1..]
        .iter()
        .zip(held.chain(s.foes.iter().map(|&p| ("allies", p))))
    {
        sv.test_set_client_team(m, team);
        if team == "allies" {
            sv.test_bot(m).set_shoot(false);
        }
        sv.place_client(m, lift(p), 0.0);
        sv.test_bot(m).force_goal(Some(p));
    }
    sv.place_client(slot, start, s.yaw);
    if let Some(state) = &s.state {
        let nodes = sv.test_bot_state(slot).map_or(0, |b| b.nodes);
        if let Err(why) = state.fits(nodes) {
            // Past libtest's capture, as the report below.
            let msg = format!(
                "line {}: stale state ({why}): regenerate with tools/stall_scenarios.py\n",
                s.line
            );
            let _ = std::io::Write::write_all(&mut std::io::stderr(), msg.as_bytes());
            return Some((Outcome::Stale, 0, start));
        }
        sv.test_bot_restore(slot, state)
            .unwrap_or_else(|e| panic!("line {}: state: {e}", s.line));
    }
    let last = s.goals[s.goals.len() - 1].1;
    let mut at = start;
    for t in 1..=s.ticks {
        if let Some(&(_, g)) = s.goals.iter().find(|g| g.0 == t - 1) {
            sv.test_bot(slot).force_goal(Some(g));
        }
        s.switch(&mut sv, t - 1);
        tick(&mut sv);
        let Some(b) = sv.bot_body(slot).filter(|b| b.playing && !b.dead) else {
            return Some((Outcome::Out, t, at));
        };
        at = b.origin;
        if s.reach.is_some_and(|r| {
            b.on_ground && across(at, last) < r && (at[2] - last[2]).abs() < REACH_DZ
        }) {
            return Some((Outcome::Reached, t, at));
        }
        if s.leave.is_some_and(|r| dist(at, start) > r) {
            return Some((Outcome::Left, t, at));
        }
    }
    Some((Outcome::Stall, s.ticks, at))
}

/// Runs the census match of `s` to its window's start and watches its bot
/// for `ticks`. `Stale` when the bot is not playing at `start` then: a bot
/// change before the window plays another match.
fn replay(s: &Scenario, r: Replay, fs: vcod_common::pk3::Pk3Fs) -> (Outcome, usize, [f32; 3]) {
    // `bot_match`'s server, as its `run` builds it.
    let cfg = vcod_server::ServerConfig {
        hostname: "match".into(),
        max_clients: (r.bots + 2).max(8),
        bots: r.bots,
        bots_shoot: true,
        ..common::cfg(&s.map, &s.gametype)
    };
    let seed_rng = |sv: &mut vcod_server::Server| {
        sv.test_seed_rng(r.seed * 2 + 1);
        if r.redraw {
            sv.test_seed_bots((r.seed * 2 + 1) ^ 0x2545_f491_4f6c_dd1d);
        }
    };
    let (mut sv, mut now) = common::Boot {
        proto: (s.game == Game::Uo).then_some(&vcod_common::net::protocol::PROTOCOL_V22),
        prep: Some(&seed_rng),
        ..common::Boot::on(cfg)
    }
    .start(fs);
    let mut tick = |sv: &mut vcod_server::Server| {
        now += Duration::from_millis(50);
        sv.tick(now);
    };
    for n in 0..r.at {
        s.switch(&mut sv, n);
        tick(&mut sv);
    }
    let body = |sv: &vcod_server::Server| sv.bot_body(r.bot).filter(|b| b.playing && !b.dead);
    let start = match body(&sv) {
        // The census rounds `start` to the unit.
        Some(b) if dist(b.origin, s.start) < 1.0 => b.origin,
        b => {
            let msg = format!(
                "line {}: stale replay (bot {} at {:?} at tick {}, the line's {:?}): \
                 regenerate with tools/stall_scenarios.py\n",
                s.line,
                r.bot,
                b.map(|b| b.origin.map(f32::round)),
                r.at,
                s.start
            );
            let _ = std::io::Write::write_all(&mut std::io::stderr(), msg.as_bytes());
            return (Outcome::Stale, 0, s.start);
        }
    };
    let mut at = start;
    // The census's window is `ticks` samples, `start` the first.
    for t in 1..s.ticks {
        s.switch(&mut sv, r.at + t - 1);
        tick(&mut sv);
        let Some(b) = body(&sv) else {
            return (Outcome::Out, t, at);
        };
        at = b.origin;
        if s.leave.is_some_and(|l| dist(at, start) > l) {
            return (Outcome::Left, t, at);
        }
    }
    (Outcome::Stall, s.ticks - 1, at)
}

/// Every scenario in the list but the replays ends as its `expect=` says.
/// A `stall` line that passes is a fix showing: flip it to `pass` in the
/// fixing commit.
#[test]
fn bot_scenarios() {
    check(false);
}

/// The replay lines (`seed=`), each a census match's prefix: 15 to 25 s a
/// line at the test profile.
#[test]
#[ignore = "runs census matches to their stall windows"]
fn bot_scenario_replays() {
    check(true);
}

/// A `trial=` names a rule in `bots::trial::TRIALS`: a typo fails the
/// line, not runs it without its candidate.
#[test]
fn a_trial_names_a_listed_rule() {
    let line = "uo mp_arnhem tdm seed=4 bots=10 at=10 bot=4 start=0,0,0 ticks=240 \
                leave=150 trial=no_such_rule expect=stall";
    let e = parse(1, line).unwrap_err();
    assert!(e.contains("no trial \"no_such_rule\""), "{e}");
}

/// `control=1` switches on at the replay's `at` and only on a replay.
#[test]
fn the_control_switches_on_at_the_window() {
    let replay = "uo mp_arnhem tdm seed=4 bots=10 at=10 bot=4 start=0,0,0 ticks=240 leave=150";
    let on = parse(1, &format!("{replay} control=1 expect=stall"))
        .unwrap()
        .unwrap();
    assert_eq!(on.trials, [(10, Trials::CONTROL)]);
    let off = parse(1, &format!("{replay} control=0 expect=stall"))
        .unwrap()
        .unwrap();
    assert!(off.trials.is_empty());
    let one_bot = "uo mp_arnhem tdm start=0,0,0 yaw=0 goal=1,1,1 ticks=40 leave=40 control=1 \
                   expect=stall";
    assert!(parse(1, one_bot).unwrap_err().contains("needs a replay"));
}

/// Runs the list's replay lines (`replays`) or the others; every line
/// parses either way.
fn check(replays: bool) {
    let path = std::env::var("BOT_SCENARIOS").unwrap_or_else(|_| {
        vcod_common::manifest_path!("/tests/fixtures/bot_scenarios.txt").to_string()
    });
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut bad = Vec::new();
    let scenarios: Vec<Scenario> = text
        .lines()
        .enumerate()
        .filter_map(|(i, l)| {
            parse(i + 1, l).unwrap_or_else(|e| {
                bad.push(format!("line {}: {e}", i + 1));
                None
            })
        })
        .collect();
    assert!(bad.is_empty(), "{path}:\n{}", bad.join("\n"));
    let scenarios: Vec<Scenario> = scenarios
        .into_iter()
        .filter(|s| s.replay.is_some() == replays)
        .collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(s) =
                    scenarios.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let t0 = std::time::Instant::now();
                    if let Some(r) = run(s) {
                        let secs = t0.elapsed().as_secs_f32();
                        results.lock().unwrap().push((s.line, s.expect, r, secs));
                    }
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|r| r.0);
    let mut report = String::new();
    for (line, expect, (got, t, at), secs) in &results {
        let ok = got == expect || (got.passed() && expect.passed()) || *got == Outcome::Stale;
        let mark = if *got == Outcome::Stale {
            "stal"
        } else if ok {
            "ok  "
        } else {
            "MISS"
        };
        report += &format!(
            "{mark} line {line}: expect {}, got {got:?} at tick {t}, at {at:.0?} ({secs:.1} s)\n",
            if expect.passed() { "pass" } else { "stall" }
        );
    }
    // One write: libtest swallows a passing test's eprintln! (`--nocapture`).
    let _ = std::io::Write::write_all(&mut std::io::stderr(), report.as_bytes());
    let misses: Vec<&str> = report.lines().filter(|l| l.starts_with("MISS")).collect();
    assert!(
        misses.is_empty(),
        "{path}: {} of {} scenarios ended otherwise:\n{}",
        misses.len(),
        results.len(),
        misses.join("\n")
    );
}
