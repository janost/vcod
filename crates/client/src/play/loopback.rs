//! vcod-server in process, played through the client's own steps in the live frame's order
//! (`live_frame.rs`), over a link with optional delay and jitter and a frame rate with hitches. The
//! rounds fired are counted off the server's ammo: each has to play and kick once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use glam::Vec3;
use vcod_common::collision::CollisionWorld;
use vcod_common::net::NetEvent;
use vcod_common::net::events::EventTracker;
use vcod_common::net::msg::{
    BUTTON_ADS, BUTTON_ATTACK, BUTTON_SPRINT_V22, NULL_USERCMD, PlayerState, UserCmd,
    WBUTTON_CROUCH, WBUTTON_LEAN_LEFT, WBUTTON_PRONE, WBUTTON_RELOAD,
};
use vcod_common::net::netsim::{NetSim, NetSimConfig};
use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V1, PROTOCOL_V6, install_protocol};
use vcod_common::pk3::Pk3Fs;
use vcod_common::pmove::movers::SnapshotMovers;
use vcod_common::pmove::predict;
use vcod_common::weapon::WeaponDef;

use super::bad_link::{self, Run};
use super::clock::{Rules, ServerClock, SnapTimes};
use super::cmds::{CMD_MS, CmdClock, CmdRing};
use super::events::{self, PredictedEvents};
use super::predict::{Predictor, solid_bodies};
use super::recoil::{self, Recoil};
use super::walk::SnapshotWalk;

// The server tests' in-process client: the queues, the connect and the
// stock menu join.
#[allow(clippy::all, unused)]
#[path = "../../../server/tests/common/mod.rs"]
mod common;

/// `sv_fps` 20.
const SERVER_FRAME_MS: f64 = 50.0;

/// xorshift, uniform in [0, 1).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % 1_000_000) as f64 / 1_000_000.0
    }
}

/// The link and the client's frame pacing.
struct Conditions {
    link: NetSim,
    /// Frame length range, ms, and the percentage of frames that hitch
    /// for 60 to 250 ms instead.
    frame_ms: (f64, f64),
    hitch_pct: f64,
    seed: u64,
    /// A teammate walks in circles, on a link of his own that loses nothing.
    walker: bool,
}

/// Buttons and keys held for `ms`.
#[derive(Clone, Copy)]
struct Hold {
    ms: f64,
    buttons: u8,
    wbuttons: u8,
    forward: i8,
    right: i8,
    up: i8,
}

const fn hold(ms: f64, buttons: u8, wbuttons: u8, forward: i8, right: i8, up: i8) -> Hold {
    Hold {
        ms,
        buttons,
        wbuttons,
        forward,
        right,
        up,
    }
}

const A: u8 = BUTTON_ATTACK;
const S: u8 = BUTTON_ADS;
const SPRINT: u8 = BUTTON_SPRINT_V22;

/// The trigger held, tapped and on the move, a reload, then UO's sprint into fire and a winded
/// spray in every stance.
const SCRIPT: &[Hold] = &[
    hold(500.0, 0, 0, 0, 0, 0),
    hold(1500.0, A, 0, 0, 0, 0),
    hold(600.0, 0, 0, 0, 0, 0),
    hold(60.0, A, 0, 0, 0, 0),
    hold(300.0, 0, 0, 0, 0, 0),
    hold(60.0, A, 0, 0, 0, 0),
    hold(300.0, 0, 0, 0, 0, 0),
    hold(800.0, S, 0, 0, 0, 0),
    hold(1200.0, S | A, 0, 0, 0, 0),
    hold(700.0, 0, 0, 0, 0, 0),
    hold(1500.0, A, 0, 127, 0, 0),
    hold(1200.0, A, 0, 0, 127, 0),
    hold(1200.0, A, 0, -127, -127, 0),
    hold(1500.0, 0, 0, 0, 0, 0),
    hold(200.0, 0, WBUTTON_RELOAD, 0, 0, 0),
    hold(3000.0, 0, 0, 0, 0, 0),
    hold(1200.0, SPRINT, 0, 127, 0, 0),
    hold(600.0, SPRINT | A, 0, 127, 0, 0),
    hold(900.0, A, 0, 127, 0, 0),
    hold(300.0, A, 0, 127, 0, 127),
    hold(700.0, A, 0, 127, 0, 0),
    hold(1200.0, A, WBUTTON_CROUCH, 0, 0, 0),
    hold(1500.0, A, WBUTTON_PRONE, 0, 0, 0),
    hold(1500.0, 0, 0, 0, 0, 0),
    hold(900.0, A, WBUTTON_LEAN_LEFT, 0, 0, 0),
    hold(900.0, A | SPRINT, 0, 127, 0, 0),
    hold(1500.0, 0, 0, 0, 0, 0),
];

/// What a run fired and played.
#[derive(Debug)]
struct Outcome {
    /// Rounds the server took off the player's ammo.
    rounds: i32,
    /// Fire events the client played, and the kicks they gave the view.
    fires: usize,
    kicks: usize,
    /// Replays whose cmds did not reach the snapshot's `commandTime`.
    misses: u64,
    /// The view's longest way in one frame past 0.4 units a ms.
    jump: f32,
}

/// As `vcod-server` picks them ([`install_protocol`]).
fn setup() -> Option<(Pk3Fs, &'static Cod1Wire)> {
    let fs = vcod_common::testing::uo_fs().or_else(vcod_common::testing::game_fs)?;
    let p = install_protocol(&fs);
    Some((fs, p))
}

/// The install and the client's mp_carentan, loaded once for a test's runs.
struct Level {
    fs: Rc<Pk3Fs>,
    p: &'static Cod1Wire,
    world: CollisionWorld,
}

fn level() -> Option<Level> {
    let (fs, p) = setup()?;
    let bsp_path = fs.resolve_map("mp_carentan").expect("mp_carentan");
    let bsp = vcod_common::bsp::parse(&fs.read(&bsp_path).unwrap()).unwrap();
    let props = vcod_common::props::static_models(&fs, &bsp.entities);
    let build = vcod_common::patch::TraceBuild::client(p);
    let world = CollisionWorld::with_statics(&bsp, &props, build);
    Some(Level {
        fs: Rc::new(fs),
        p,
        world,
    })
}

fn boot(fs: &Rc<Pk3Fs>, p: &'static Cod1Wire, gametype: &str) -> (vcod_server::Server, Instant) {
    let boot = common::Boot {
        proto: Some(p),
        ..common::Boot::new("mp_carentan", gametype)
    };
    boot.start(fs.clone())
}

/// Joins `level` as axis: one client frame at a time beside a server frame every 50 ms.
fn run(level: &Level, mut c: Conditions, weapon: &str) -> (Outcome, Run) {
    let Level { fs, p, world } = level;
    let p = *p;
    let uo = p.is_uo();
    // No friendly fire among a team.
    let gametype = if c.walker { "tdm" } else { "dm" };
    let (mut sv, t0) = boot(fs, p, gametype);
    let mut now = t0;
    let [q, qw] = [(); 2].map(|()| Rc::new(RefCell::new(common::Queues::default())));
    let gun = ("axis", weapon);
    let (mut net, mut walker) = if c.walker {
        let pair = common::PairJoin::new(gun, gun);
        let (a, b, ..) = common::join_pair(&mut sv, &q, &qw, &mut now, pair);
        (a, Some(b))
    } else {
        (common::join(&mut sv, &q, &mut now, gun.0, gun.1).0, None)
    };
    let mut walk = Run::default();
    let weapons = vcod_common::weapon_table::from_configstring(&**fs, net.configstring(7));
    let ps0 = net.snapshots().newest().unwrap().ps.clone();
    let held = ps0.field_i32(p, "weapon") as u8;
    assert_eq!(
        net.configstring(7).split(' ').nth(usize::from(held) - 1),
        Some(weapon),
        "joined with another weapon"
    );
    let def = weapons[usize::from(held)]
        .as_ref()
        .expect("the weapon loads");
    let ammo = |ps: &PlayerState| {
        i32::from(ps.arrays.ammo[def.ammo_index]) + i32::from(ps.arrays.ammoclip[def.clip_index])
    };

    let mut rng = Rng(c.seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut clock = ServerClock::new(Rules::cod1(p));
    let mut cmd_clock = CmdClock::default();
    let mut ring = CmdRing::default();
    let mut predictor = Predictor::default();
    let mut tracked = PredictedEvents::default();
    let mut snaps = events::SnapshotEvents::default();
    let mut snapshot_walk = SnapshotWalk::default();
    let mut recoil = Recoil::default();
    let mut out = Outcome {
        rounds: 0,
        fires: 0,
        kicks: 0,
        misses: 0,
        jump: 0.0,
    };
    let mut last_view = None;
    // Misses before the first snapshot that ran one of the ring's cmds.
    let mut joined = 0;

    let start = now.duration_since(t0).as_secs_f64() * 1000.0;
    let (mut local, mut last_local) = (start, start);
    let mut next_frame = start + SERVER_FRAME_MS;
    let mut script = SCRIPT.iter().copied();
    let mut stretch = script.next().unwrap();
    let mut stretch_end = local + stretch.ms;
    // A second and a half of quiet after the script, for the last snapshot.
    let end = start + SCRIPT.iter().map(|h| h.ms).sum::<f64>() + 1500.0;
    while local < end {
        let mut ft = c.frame_ms.0 + rng.next() * (c.frame_ms.1 - c.frame_ms.0);
        if rng.next() * 100.0 < c.hitch_pct {
            ft = 60.0 + rng.next() * 190.0;
        }
        local += ft;
        while local >= stretch_end {
            stretch = script.next().unwrap_or(hold(f64::MAX, 0, 0, 0, 0, 0));
            stretch_end += stretch.ms;
        }
        // `vcod-server`'s loop: a frame every 50 ms handles what arrived, ticks and sends.
        let clock_at = |ms: f64| t0 + Duration::from_secs_f64(ms / 1000.0);
        for pkt in q.borrow_mut().to_server.drain(..) {
            c.link.depart(clock_at(last_local), &pkt);
        }
        while next_frame <= local {
            let at = clock_at(next_frame);
            let read = |sv: &mut vcod_server::Server, from, pkt: &[u8]| {
                let read = vcod_server::engine::Arrival {
                    now: at,
                    arrived: at,
                    read: at,
                };
                sv.packet_read(from, pkt, read);
            };
            while let Some(pkt) = c.link.take_outgoing(at) {
                read(&mut sv, common::ADDR, &pkt);
            }
            if let Some(w) = &mut walker {
                let yaw = (next_frame * 0.06 * 65536.0 / 360.0) as i32;
                w.send_frame(&UserCmd {
                    forward: 127,
                    angles: [0, yaw, 0],
                    ..common::holding(w)
                });
                for pkt in qw.borrow_mut().to_server.drain(..) {
                    read(&mut sv, common::ADDR_B, &pkt);
                }
            }
            sv.tick(at);
            for (to, pkt) in sv.take_outgoing() {
                if to == common::ADDR {
                    c.link.arrive(at, &pkt);
                } else {
                    qw.borrow_mut().to_client.push_back(pkt);
                }
            }
            sv.frame_sent(at);
            if let Some(w) = &mut walker {
                w.pump_at(at);
                let ps = &w.snapshots().newest().unwrap().ps;
                // An entity runs on from its player's last cmd for 50 ms.
                walk.was(ps.field_i32(p, "commandTime"), Vec3::from(ps.origin(p)));
            }
            next_frame += SERVER_FRAME_MS;
        }

        // The client's frame.
        now = clock_at(local);
        while let Some(pkt) = c.link.take_incoming(now) {
            q.borrow_mut().to_client.push_back(pkt);
        }
        for e in net.pump_at(now) {
            assert!(!matches!(e, NetEvent::Dropped(_)), "{e:?}");
        }
        let snap = net.snapshots().newest().unwrap().clone();
        let realtime = local as i32;
        clock.update(
            realtime,
            SnapTimes {
                newest: snap.server_time.raw(),
                prev: net.snapshots().before_newest().map(|s| s.server_time.raw()),
                num: snap.message_num,
            },
            0,
        );
        let kick = recoil.view_kick();
        for t in cmd_clock.due(clock.cmd_time(snap.server_time.raw())) {
            ring.push(UserCmd {
                server_time: t,
                buttons: if uo {
                    stretch.buttons
                } else {
                    stretch.buttons & !SPRINT
                },
                wbuttons: stretch.wbuttons,
                weapon: held,
                forward: stretch.forward,
                right: stretch.right,
                up: stretch.up,
                angles: std::array::from_fn(|i| (kick[i] * 65536.0 / 360.0) as i32),
                ..NULL_USERCMD
            });
        }
        if ring.packet_due(realtime, true, 30) {
            net.send_cmds(&ring.packet(realtime, 1));
        }
        let client_num = snap.ps.field_i32(p, "clientNum");
        let predicting = predict::predictable(snap.ps.field_i32(p, "pm_type"));
        let predicted = if predicting {
            let bodies = solid_bodies(p, &snap.entities, client_num as u32, &HashMap::new());
            let movers = (
                SnapshotMovers::from_entities(p, &snap.entities),
                snap.server_time.raw(),
            );
            predictor.predict(p, &snap.ps, &ring, world, &bodies, &movers, &weapons, local)
        } else {
            None
        };
        let view = predicted
            .as_ref()
            .map_or_else(|| Vec3::from(snap.ps.origin(p)), |v| v.origin);
        let step = last_view
            .replace(view)
            .map_or(0.0, |l| view.distance(l) - 0.4 * ft as f32);
        if local < start + 1000.0 {
            joined = predictor.misses;
        } else {
            out.jump = out.jump.max(step);
            if let Some(w) = &walker {
                let him = w.gamestate().unwrap().client_num as u32;
                let t = clock.server_time();
                if let Some(at) = crate::entities::drawn_at(net.snapshots(), him, t, p) {
                    walk.drawn(t, at);
                }
                walk.frame(net.meter.ping, predictor.corrections.1 as u64, view);
            }
        }
        let evs = events::frame_events(
            &mut tracked,
            &mut snaps,
            &snapshot_walk.frame(net.snapshots(), Some((&snap, &snap))),
            p,
            Some(client_num),
            predicting,
            predicted.as_ref().map(|v| &v.pred),
            client_num,
        );
        let frac = predicted.as_ref().map_or_else(
            || snap.ps.field_f32(p, "fWeaponPosFrac"),
            |v| v.pred.ps.weapon_pos_frac,
        );
        let kicks = events::view_kicks(&evs, client_num);
        for _ in 0..kicks {
            recoil.fire(def, frac);
        }
        out.kicks += kicks;
        out.fires += evs
            .iter()
            .filter(|e| recoil::fire_calls(e.event) > 0)
            .count();
        recoil.step((local - last_local) as i32, Some(def), frac, true);
        last_local = local;
    }
    out.misses = predictor.misses - joined;
    out.rounds = ammo(&ps0) - ammo(&net.snapshots().newest().unwrap().ps);
    (out, walk)
}

/// An uneven rate with hitches, a delayed, jittery link, and one that also loses 3% each way. While
/// winded UO's fatigue events flood the ring (coduo-movement.md 15).
#[test]
fn each_round_of_held_fire_plays_and_kicks_once() {
    let link = |ping_ms, jitter_ms, loss_pct| NetSimConfig {
        ping_ms,
        jitter_ms,
        loss_pct,
    };
    let cases = [
        ("125 fps", (7.9, 8.1), 0.0, link(0.0, 0.0, 0.0), 1),
        ("uneven", (4.0, 25.0), 1.0, link(0.0, 0.0, 0.0), 2),
        ("jittery link", (6.0, 18.0), 0.5, link(120.0, 40.0, 0.0), 3),
        // This link has the snapshots lag the prediction past the remembered window
        // (`events::filter_snapshot`).
        ("lossy link", (6.0, 18.0), 0.5, link(120.0, 40.0, 3.0), 2),
        (
            "long lossy link",
            (6.0, 18.0),
            0.0,
            link(520.0, 20.0, 5.0),
            1,
        ),
    ];
    let Some(level) = level() else {
        return;
    };
    for (name, frame_ms, hitch_pct, link, seed) in cases {
        let c = Conditions {
            link: NetSim::new(link, seed),
            frame_ms,
            hitch_pct,
            seed,
            walker: false,
        };
        let (o, _) = run(&level, c, "mp44_mp");
        println!("{name}: {o:?}");
        assert!(o.rounds > 50, "{name}: only {} rounds", o.rounds);
        assert_eq!(o.fires as i32, o.rounds, "{name}: fire events played");
        assert_eq!(o.kicks as i32, o.rounds, "{name}: kicks");
        assert_eq!(o.misses, 0, "{name}: the kept cmds reach every snapshot");
        assert!(o.jump < 16.0, "{name}: the view jumped {} units", o.jump);
    }
}

/// Beside a teammate who walks in circles.
#[test]
fn a_bad_link_keeps_up() {
    let c = Conditions {
        link: bad_link::link(),
        frame_ms: (16.0, 16.0),
        hitch_pct: 0.0,
        seed: 1,
        walker: true,
    };
    if let Some(level) = level() {
        let (o, walk) = run(&level, c, "mp44_mp");
        assert_eq!(o.misses, 0, "the kept cmds reach every snapshot");
        assert!(o.jump < 16.0, "the view jumped {} units", o.jump);
        walk.check(8.0);
    }
}

/// A client of an mp_carentan dm server as axis, just spawned.
struct Joined {
    p: &'static Cod1Wire,
    sv: vcod_server::Server,
    q: Rc<RefCell<common::Queues>>,
    net: vcod_common::net::NetClient<common::ClientEnd>,
    now: Instant,
    weapons: Vec<Option<WeaponDef>>,
}

fn joined(weapon: &str) -> Option<Joined> {
    Some(joined_in(setup()?, weapon))
}

fn joined_in((fs, p): (Pk3Fs, &'static Cod1Wire), weapon: &str) -> Joined {
    let fs = Rc::new(fs);
    let (mut sv, mut now) = boot(&fs, p, "dm");
    let q = Rc::new(RefCell::new(common::Queues::default()));
    let (net, _) = common::join(&mut sv, &q, &mut now, "axis", weapon);
    let weapons = vcod_common::weapon_table::from_configstring(&*fs, net.configstring(7));
    Joined {
        p,
        sv,
        q,
        net,
        now,
        weapons,
    }
}

/// The ping is one retail shows nothing at (its screen, 1.1 at 450 ms) and a look back over our own
/// cmds would.
#[test]
fn interrupted_when_a_retail_player_sees_it() {
    let Some((fs, p)) = setup() else {
        return;
    };
    let v6 = vcod_common::testing::game_fs_15().filter(|_| p.is_uo());
    for (fs, p) in [Some((fs, p)), v6.map(|fs| (fs, &PROTOCOL_V6))]
        .into_iter()
        .flatten()
    {
        let Joined {
            mut sv,
            q,
            mut net,
            mut now,
            ..
        } = joined_in((fs, p), "mp44_mp");
        let (ping, kept) = if p.is_v1() {
            (450.0, 64)
        } else {
            (1150.0, 128)
        };
        let t0 = now;
        let mut tick = now;
        let mut clock = ServerClock::new(Rules::cod1(p));
        let (mut cmd_clock, mut ring) = (CmdClock::default(), CmdRing::default());
        // A frame every 8 ms on `link` for `ms`: when the first with the message came.
        let mut frames = |link: &mut NetSim, ms: i32| -> Option<i32> {
            let mut first = None;
            for at in (0..ms).step_by(CMD_MS as usize) {
                now += Duration::from_millis(CMD_MS as u64);
                for pkt in q.borrow_mut().to_server.drain(..) {
                    link.depart(now, &pkt);
                }
                while tick <= now {
                    while let Some(pkt) = link.take_outgoing(tick) {
                        let read = vcod_server::engine::Arrival {
                            now: tick,
                            arrived: tick,
                            read: tick,
                        };
                        sv.packet_read(common::ADDR, &pkt, read);
                    }
                    sv.tick(tick);
                    for (_, pkt) in sv.take_outgoing() {
                        link.arrive(tick, &pkt);
                    }
                    sv.frame_sent(tick);
                    tick += Duration::from_secs_f64(SERVER_FRAME_MS / 1000.0);
                }
                while let Some(pkt) = link.take_incoming(now) {
                    q.borrow_mut().to_client.push_back(pkt);
                }
                net.pump_at(now);
                let snap = net.snapshots().newest().unwrap();
                let newest = snap.server_time.raw();
                let times = SnapTimes {
                    newest,
                    prev: None,
                    num: snap.message_num,
                };
                let realtime = now.duration_since(t0).as_millis() as i32;
                clock.update(realtime, times, 0);
                for server_time in cmd_clock.due(clock.cmd_time(newest)) {
                    ring.push(UserCmd {
                        server_time,
                        ..NULL_USERCMD
                    });
                }
                let t = clock.server_time();
                let (cg_snap, _) = net.snapshots().two_for_time(t).unwrap();
                if ring.interrupted(p, cg_snap.ps.field_i32(p, "commandTime"), t) {
                    first.get_or_insert(at);
                }
                if ring.packet_due(realtime, false, 30) {
                    net.send_cmds(&ring.packet(realtime, 1));
                }
            }
            first
        };
        let version = p.transport.version;
        let mut slow = bad_link::delay(ping);
        frames(&mut slow, 5000);
        assert_eq!(frames(&mut slow, 5000), None, "{version}: {ping} ms");
        let mut fast = bad_link::delay(0.0);
        frames(&mut fast, 5000);
        let ms = frames(&mut bad_link::dead(), 3000).expect("a dead link");
        bad_link::check_interrupted(&format!("protocol {version}"), kept, ms);
    }
}

/// Joins mp_carentan dm as axis, then presses each of `binds` a second apart, gated on
/// `cg_weaponCycleDelay` 0 as `lib.rs` gates it. `give` is handed out once the join settles.
fn switch_run(weapon: &str, give: &[&str], binds: &[super::input::Action]) -> Option<SwitchRun> {
    use super::input::{Held, PlayInput};
    use crate::hud::player::WeaponNameFade;
    type Client = vcod_common::net::NetClient<common::ClientEnd>;
    let Joined {
        p,
        mut sv,
        q,
        mut net,
        mut now,
        weapons,
        ..
    } = joined(weapon)?;
    let mut input = PlayInput::default();
    input.new_gamestate();
    let mut name = WeaponNameFade::default();
    name.select();
    let mut frames = |sv: &mut vcod_server::Server,
                      input: &mut PlayInput,
                      name: &mut WeaponNameFade,
                      net: &mut Client,
                      n: usize| {
        for _ in 0..n {
            now += Duration::from_millis(50);
            let s = net.snapshots().newest().unwrap();
            name.step(s.server_time.raw());
            let cmd = input.build(0, &Held::from_ps(&s.ps, p, &weapons));
            net.send_frame(&cmd);
            common::step(sv, &q, net, now);
        }
        name.cycle_allowed(0)
    };
    let mut allowed = frames(&mut sv, &mut input, &mut name, &mut net, 20);
    for w in give {
        assert!(sv.test_give_weapon(0, w), "give {w}");
    }
    if !give.is_empty() {
        allowed = frames(&mut sv, &mut input, &mut name, &mut net, 10);
    }
    let held = |net: &Client| net.snapshots().newest().unwrap().ps.field_i32(p, "weapon") as u8;
    let start = held(&net);
    let ps = &net.snapshots().newest().unwrap().ps;
    let slots = Held::from_ps(ps, p, &weapons).slots;
    let (mut selected, mut seen) = (Vec::new(), Vec::new());
    for &b in binds {
        assert!(allowed, "cg_weaponCycleDelay 0 refused a select");
        input.key(b, true);
        input.key(b, false);
        name.select();
        selected.push(input.selected());
        allowed = frames(&mut sv, &mut input, &mut name, &mut net, 30);
        seen.push(held(&net));
    }
    Some(SwitchRun {
        uo: p.is_uo(),
        start,
        slots,
        selected,
        seen,
    })
}

/// The weapon held and the slots after the join, the selection after each press and the server's
/// `ps.weapon` a second later.
struct SwitchRun {
    uo: bool,
    start: u8,
    slots: [u8; 8],
    selected: Vec<u8>,
    seen: Vec<u8>,
}

#[test]
fn binds_switch_the_held_weapon() {
    use super::input::Action;
    let binds = [
        Action::Slot(3),
        Action::Slot(1),
        Action::NextWeapon,
        Action::PrevWeapon,
    ];
    let Some(SwitchRun {
        start,
        selected,
        seen,
        ..
    }) = switch_run("kar98k_mp", &[], &binds)
    else {
        return;
    };
    assert_ne!(selected[0], start, "weaponslot pistol selects");
    assert_eq!(selected[1], start, "weaponslot primary selects");
    assert_eq!(seen, selected, "the server holds what the client selects");
}

/// An empty slot or one past the protocol's last leaves the weapon held. dm hands nobody a satchel
/// or binoculars, so the test does.
#[test]
fn every_slot_name_switches_the_held_weapon() {
    use crate::console::shell::{Effect, Shell};
    use vcod_common::weapon::SLOT_NAMES;
    let mut shell = Shell::new();
    let mut binds = Vec::new();
    for name in &SLOT_NAMES[1..] {
        // Back to the rifle between names, so each one is a switch.
        for line in [format!("weaponslot {name}"), "weaponslot primary".into()] {
            match shell.execute(&line).as_slice() {
                [Effect::Impulse(a)] => binds.push(*a),
                other => panic!("{line}: {other:?}"),
            }
        }
    }
    let uo = vcod_common::testing::uo_fs().is_some();
    let give: &[&str] = if uo {
        &["satchelcharge_mp", "binoculars_mp"]
    } else {
        &[]
    };
    let Some(r) = switch_run("kar98k_mp", give, &binds) else {
        return;
    };
    assert_eq!(r.uo, uo);
    let last = if r.uo { 7 } else { 5 };
    for (n, name) in SLOT_NAMES.iter().enumerate().skip(1) {
        let i = 2 * (n - 1);
        let want = if n <= last && r.slots[n] != 0 {
            r.slots[n]
        } else {
            r.start
        };
        println!(
            "{name}: slot {} selected {} held {}",
            r.slots[n], r.selected[i], r.seen[i]
        );
        assert_eq!(r.selected[i], want, "weaponslot {name} selects");
        assert_eq!(r.seen[i], want, "weaponslot {name} reaches the server");
        assert_eq!(r.seen[i + 1], r.start, "weaponslot primary after {name}");
    }
    let held: Vec<_> = (1..=last).filter(|&n| r.slots[n] != 0).collect();
    println!("slots {:?}", r.slots);
    // dm hands 1.1 a rifle, a pistol and grenades; UO adds smoke, and the
    // test the satchel and binoculars.
    assert_eq!(
        held,
        if r.uo {
            vec![1, 3, 4, 5, 6, 7]
        } else {
            vec![1, 3, 4]
        }
    );
}

/// UO's battle rank 0 hands out one frag, so the test fills the grenade's clip; UO's explode is its
/// own `EV_PROJECTILE_EXPLODE`.
#[test]
fn each_thrown_frag_explodes_once() {
    use super::input::{Action, Held, PlayInput};
    use vcod_common::net::event_ids::{EV_GRENADE_EXPLODE, EV_UO_PROJECTILE_EXPLODE};
    use vcod_common::net::flags::ET_MISSILE;
    let Some(Joined {
        p,
        mut sv,
        q,
        mut net,
        mut now,
        weapons,
        ..
    }) = joined("kar98k_mp")
    else {
        return;
    };
    let ps = &net.snapshots().newest().unwrap().ps;
    let frag = Held::from_ps(ps, p, &weapons).slots[4] as usize;
    let frag = net
        .configstring(7)
        .split(' ')
        .nth(frag - 1)
        .unwrap()
        .to_owned();
    assert!(sv.test_give_max_ammo(0, &frag), "fill {frag}");
    let mut input = PlayInput::default();
    input.new_gamestate();
    let mut tracker = EventTracker::new();
    let (mut missiles, mut played) = (std::collections::BTreeSet::new(), 0);
    let mut frames = |input: &mut PlayInput, n: usize| {
        for _ in 0..n {
            now += Duration::from_millis(50);
            let s = net.snapshots().newest().unwrap();
            let cmd = input.build(0, &Held::from_ps(&s.ps, p, &weapons));
            net.send_frame(&cmd);
            common::step(&mut sv, &q, &mut net, now);
            let s = net.snapshots().newest().unwrap();
            for (&num, e) in &s.entities {
                if e.field_i32(p, "eType") == ET_MISSILE {
                    missiles.insert(num);
                }
            }
            played += tracker
                .drain(s, p)
                .iter()
                .filter(|e| matches!(e.event, EV_GRENADE_EXPLODE | EV_UO_PROJECTILE_EXPLODE))
                .count();
        }
    };
    frames(&mut input, 20);
    input.key(Action::Slot(4), true);
    input.key(Action::Slot(4), false);
    frames(&mut input, 30);
    for _ in 0..2 {
        input.key(Action::Attack, true);
        frames(&mut input, 10);
        input.key(Action::Attack, false);
        frames(&mut input, 40);
    }
    frames(&mut input, 100);
    println!("{} frags thrown, {played} explodes played", missiles.len());
    assert_eq!(missiles.len(), 2, "frags thrown");
    assert_eq!(played, missiles.len(), "explodes played");
}

/// cod15-movement.md 5, "The talk button".
#[test]
fn a_key_catcher_lights_the_talk_flag() {
    use super::input::{Held, PlayInput};
    use vcod_common::net::flags::EF_TALK;
    let Some(Joined {
        p,
        mut sv,
        q,
        mut net,
        mut now,
        weapons,
        ..
    }) = joined("kar98k_mp")
    else {
        return;
    };
    let mut input = PlayInput::default();
    input.new_gamestate();
    let mut talk = |talking: bool| {
        input.talking = talking;
        for _ in 0..10 {
            now += Duration::from_millis(50);
            let s = net.snapshots().newest().unwrap();
            let cmd = input.build(0, &Held::from_ps(&s.ps, p, &weapons));
            net.send_frame(&cmd);
            common::step(&mut sv, &q, &mut net, now);
        }
        net.snapshots().newest().unwrap().ps.field_i32(p, "eFlags") & EF_TALK
    };
    assert_eq!(talk(false), 0, "no catcher, no talk flag");
    assert_eq!(talk(true), EF_TALK, "a catcher up lights the talk flag");
    assert_eq!(talk(false), 0, "the flag clears once it is down");
}

/// CoDMP.exe 0x40e540.
#[test]
fn record_while_recording_makes_no_file() {
    let mut now = Instant::now();
    let mut sv = vcod_server::Server::new(common::cfg("mp_carentan", "dm"), now);
    let q = Rc::new(RefCell::new(common::Queues::default()));
    let mut net = common::connect(&mut sv, &q, &mut now);
    let step = |sv: &mut vcod_server::Server, net: &mut _, now: &mut Instant| {
        for _ in 0..4 {
            *now += Duration::from_millis(50);
            vcod_common::net::NetClient::send_frame(net, &NULL_USERCMD);
            common::step(sv, &q, net, *now);
        }
    };
    step(&mut sv, &mut net, &mut now);
    let dir = tempfile::tempdir().unwrap();
    crate::start_record(&mut net, dir.path(), Some("live")).unwrap();
    assert!(net.is_recording());
    step(&mut sv, &mut net, &mut now);
    for name in [Some("live"), None] {
        let again = crate::start_record(&mut net, dir.path(), name);
        assert_eq!(again, Err("Already recording.".into()));
    }
    step(&mut sv, &mut net, &mut now);
    assert!(net.stop_recording().unwrap());
    let mut files: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["live.dm_1"]);
    let demo = std::fs::read(dir.path().join("live.dm_1")).unwrap();
    let mut r = vcod_common::net::demo::DemoReader::new(demo, &PROTOCOL_V1);
    assert!(
        r.next_message().is_ok(),
        "the live demo opens on its gamestate"
    );
}
