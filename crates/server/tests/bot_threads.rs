//! The bots' pass on worker threads moves every bot as the ticking thread
//! alone does (docs/dev/server-tick.md, "The bots' threads"): one seeded
//! match run serial and on four threads gives the same cmds and bodies
//! every tick, on CoD1 (1.1, or UO at a UO install), CoD2 and CoD4 (and
//! CoD4's end-frame poses, also taken on the workers). Each
//! needs its install and returns early without it.
//!
//! One match an engine, of a gametype with objectives: the threads are the
//! shared driver's, and a team match's thinking is all in it. Another
//! gametype earns its two matches only with a deal of its own between the
//! bots, as `bas` does.

use crate::common;
use std::rc::Rc;
use std::time::{Duration, Instant};

use vcod_server::bots::{ObjProbe, ROUTE_PLANS, with_threads};
use vcod_server::game::script::TEAM_NONE;

const FRAME: Duration = Duration::from_millis(50);
/// Ticks a `dom` or `bas` match plays on past the first flag held or
/// charge set, while the takers' deal gives the parts anew.
const PLAYS_ON: usize = 400;
/// The same for `sd` past its first kill and plant, which deal the retake
/// and the defuse, and for `ctf` past its first kill.
const FOUGHT_ON: usize = 100;
/// The most ticks a match waits for that.
const DEALT_BY: usize = 3000;

/// FNV-1a 64 over a tick's bots, floats by their bits.
struct Fnv(u64);

impl Fnv {
    fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.0 = (self.0 ^ u64::from(x)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn i32s(&mut self, v: &[i32]) {
        v.iter().for_each(|x| self.bytes(&x.to_le_bytes()));
    }

    fn f32s(&mut self, v: &[f32]) {
        v.iter()
            .for_each(|x| self.bytes(&x.to_bits().to_le_bytes()));
    }
}

/// What a match showed of play: two runs of bots that did nothing are alike
/// on any threads.
#[derive(Default)]
struct Dealt {
    /// A bot played a taker's part.
    taker: bool,
    /// The script log had a kill, and a bomb planted: a round's restart
    /// empties the log.
    kill: bool,
    plant: bool,
    /// Ticks since a side first held a flag, or set a charge on a breached
    /// base; in `sd` since the first kill and plant, in `ctf` the first kill.
    since: usize,
}

impl Dealt {
    /// Reads a tick's objectives and script log; whether the match goes on.
    fn goes_on(&mut self, gametype: &str, objectives: Option<ObjProbe>, log: &[String]) -> bool {
        let taken = match gametype {
            "sd" | "ctf" => {
                self.kill |= log.iter().any(|l| l.contains("K;"));
                self.plant |= log.iter().any(|l| l.contains(";bomb_plant"));
                self.kill && (self.plant || gametype == "ctf")
            }
            _ => objectives.is_some_and(|p| {
                self.taker |= !p.takers.is_empty();
                p.zones.iter().any(|t| *t != TEAM_NONE)
                    || (p.bases.iter()).any(|(_, breached, _, charged)| *breached && *charged)
            }),
        };
        self.since += usize::from(taken || self.since > 0);
        self.since
            < match gametype {
                "sd" | "ctf" => FOUGHT_ON,
                _ => PLAYS_ON,
            }
    }

    fn check(&self, gametype: &str) {
        if matches!(gametype, "dom" | "bas") {
            assert!(self.taker, "{gametype}: no taker dealt");
        }
        let (kill, plant) = (self.kill, self.plant);
        assert!(
            self.since > 0,
            "{gametype}: no objective taken (kill {kill}, plant {plant})"
        );
    }
}

/// `run`'s per-tick hashes serial and on four threads, the first tick
/// they part at named; and the loop takes most routes the workers walked
/// (`run`'s second, by [`ROUTE_PLANS`]) rather than walk them again.
fn same_on_threads(game: &str, run: impl Fn() -> (Vec<u64>, [u32; 6])) {
    let (serial, alone) = with_threads(1, &run);
    let (parallel, routes) = with_threads(4, &run);
    assert_eq!(alone, [0; 6], "{game}: a route walked ahead on one thread");
    let ahead: u32 = routes.iter().sum();
    assert!(
        ahead > 1000 && routes[0] * 5 > ahead * 4,
        "{game}: {ROUTE_PLANS:?} {routes:?}"
    );
    assert!(serial.len() > 100, "{game}: {} ticks", serial.len());
    let parted = serial.iter().zip(&parallel).position(|(a, b)| a != b);
    assert_eq!(parted, None, "{game}: the bots part at tick {parted:?}");
    assert_eq!(serial.len(), parallel.len());
}

/// Each bot's last cmd and body on a CoD1 server, by slot.
fn cod1_tick(sv: &vcod_server::Server) -> u64 {
    let mut h = Fnv::new();
    for slot in sv.bot_slots() {
        h.bytes(&(slot as u32).to_le_bytes());
        let Some((c, ps, health)) = sv.bot_digest_state(slot) else {
            h.bytes(&[0]);
            continue;
        };
        h.i32s(&[c.server_time, health]);
        h.i32s(&c.angles);
        h.bytes(&[
            c.buttons,
            c.wbuttons,
            c.weapon,
            c.forward as u8,
            c.right as u8,
        ]);
        h.f32s(&ps.origin.to_array());
        h.f32s(&ps.velocity.to_array());
    }
    h.0
}

/// `bots` shooting bots on `map` under `gametype` for as long as
/// [`Dealt::goes_on`], on 1.1's or (with `uo`) UO's protocol.
fn cod1_match(
    fs: vcod_common::pk3::Pk3Fs,
    map: &str,
    gametype: &str,
    uo: bool,
    bots: usize,
) -> (Vec<u64>, [u32; 6]) {
    let cfg = vcod_server::ServerConfig {
        max_clients: bots + 2,
        bots,
        bots_shoot: true,
        ..crate::common::cfg(map, gametype)
    };
    let (mut sv, mut now) = common::Boot {
        proto: Some(match uo {
            true => &vcod_common::net::protocol::PROTOCOL_V22,
            false => &vcod_common::net::protocol::PROTOCOL_V1,
        }),
        // `bas` starts with its bases breached: the plants are dealt at once.
        cvars: &[("sv_pure", "0"), ("scr_bas_basehealth", "0")],
        ..common::Boot::on(cfg)
    }
    .start(fs);
    let (mut dealt, mut hashes) = (Dealt::default(), Vec::new());
    for _ in 0..DEALT_BY {
        now += FRAME;
        sv.tick(now);
        hashes.push(cod1_tick(&sv));
        if !dealt.goes_on(gametype, sv.test_obj_state(), sv.script_log()) {
            break;
        }
    }
    dealt.check(gametype);
    (hashes, sv.test_route_plans())
}

/// 1.1: eight bots on mp_carentan `sd` (the objective roles, posts and hot
/// sites) until 5 s past the plant. Needs `COD_DIR` at 1.1.
#[test]
fn cod1_bots_move_alike_on_threads() {
    if vcod_common::testing::game_fs_11().is_none() {
        return;
    }
    same_on_threads("1.1 sd", || {
        let fs = vcod_common::testing::game_fs_11().unwrap();
        cod1_match(fs, "mp_carentan", "sd", false, 8)
    });
}

/// UO: eight bots on mp_cassino `ctf`, vehicles and all, until 5 s past the
/// first kill. Needs `COD_DIR` at a UO install.
#[test]
fn uo_bots_move_alike_on_threads() {
    if vcod_common::testing::uo_fs().is_none() {
        return;
    }
    same_on_threads("UO ctf", || {
        let fs = vcod_common::testing::uo_fs().unwrap();
        cod1_match(fs, "mp_cassino", "ctf", true, 8)
    });
}

/// UO: ten bots on mp_ponyri `bas`, its bases breached from the start, until
/// 20 s past the first charge: the plants are dealt, then the other side's
/// defuse. Of eight, none holds a post by then. mp_ponyri's graph builds
/// quickest of the five `bas` maps. Needs `COD_DIR` at a UO install.
#[test]
#[ignore = "builds mp_ponyri's UO bas graph and plays two matches on it, over 20 s; run with --ignored and COD_DIR at a UO install"]
fn uo_bas_bots_move_alike_on_threads() {
    if vcod_common::testing::uo_fs().is_none() {
        return;
    }
    same_on_threads("UO bas", || {
        let fs = vcod_common::testing::uo_fs().unwrap();
        cod1_match(fs, "mp_ponyri", "bas", true, 10)
    });
}

/// CoD2: ten bots on mp_toujane `sd` until 5 s past the plant. Needs
/// `COD2_DIR`.
#[test]
fn cod2_bots_move_alike_on_threads() {
    vcod_server::nav::testing::keep_graphs();
    if vcod_common::testing::cod2_fs().is_none() {
        return;
    }
    same_on_threads("CoD2 sd", cod2_match);
}

/// Each CoD2 bot's last cmd and body per tick over one seeded match.
fn cod2_match() -> (Vec<u64>, [u32; 6]) {
    use vcod_server::cod2::{Cod2Config, Cod2Server};
    {
        let fs = Rc::new(vcod_common::testing::cod2_fs().unwrap());
        let mut now = Instant::now();
        let cfg = Cod2Config {
            map: "mp_toujane".into(),
            gametype: "sd".into(),
            hostname: "vcod test".into(),
            max_clients: 12,
            gametype_script: None,
        };
        let mut sv = Cod2Server::new(cfg, 3, now);
        sv.load(Some(fs)).expect("load the level");
        let mut slots = sv.add_bots(10, true);
        slots.sort_unstable();
        sv.bots_mut().unwrap().wait_for_graph();
        let (mut dealt, mut hashes) = (Dealt::default(), Vec::new());
        for _ in 0..DEALT_BY {
            now += FRAME;
            sv.drain_console(now);
            sv.tick_frames(now, 1);
            sv.take_outgoing();
            let mut h = Fnv::new();
            let level = sv.level().unwrap();
            for &slot in &slots {
                h.bytes(&(slot as u32).to_le_bytes());
                let Some(p) = level.players.get(slot).and_then(Option::as_ref) else {
                    h.bytes(&[0]);
                    continue;
                };
                let c = p.oldcmd;
                h.i32s(&[
                    c.server_time,
                    c.buttons,
                    level.rt.client_vitals(slot).health,
                ]);
                h.i32s(&c.angles);
                h.bytes(&[c.weapon, c.forward_move as u8, c.right_move as u8]);
                h.f32s(&p.ps.origin.to_array());
                h.f32s(&p.ps.velocity.to_array());
            }
            hashes.push(h.0);
            if !dealt.goes_on("sd", None, level.rt.script_log()) {
                break;
            }
        }
        dealt.check("sd");
        (hashes, sv.test_route_plans())
    }
}

/// CoD4: ten bots on mp_crash `dom` until 20 s past the first flag, three
/// takers a flag. Needs `COD4_DIR`.
#[test]
fn cod4_dom_bots_move_alike_on_threads() {
    vcod_server::nav::testing::keep_graphs();
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    same_on_threads("CoD4 dom", || cod4_match(&install));
}

/// Each CoD4 bot's last cmd and body per tick over one seeded match.
fn cod4_match(install: &vcod_cod4::install::Install) -> (Vec<u64>, [u32; 6]) {
    use vcod_server::cod4::{Cod4Config, Cod4Game, Cod4Server};
    use vcod_server::engine::GameModule;
    {
        let mut now = Instant::now();
        let cfg = Cod4Config {
            map: "mp_crash".into(),
            gametype: "dom".into(),
            hostname: "vcod test".into(),
            max_clients: 12,
        };
        let mut sv = Cod4Server::new(cfg, 3);
        sv.load(Some(install)).expect("load the level");
        let mut slots = sv.add_bots(10, true);
        slots.sort_unstable();
        sv.bots_mut().unwrap().wait_for_graph();
        let (mut dealt, mut hashes) = (Dealt::default(), Vec::new());
        for _ in 0..DEALT_BY {
            now += FRAME;
            Cod4Game::drain_console(&mut sv, now);
            sv.tick_frames(now, 1);
            sv.take_outgoing();
            let mut h = Fnv::new();
            let level = sv.level().unwrap();
            for &slot in &slots {
                h.bytes(&(slot as u32).to_le_bytes());
                let (Some(p), Some(ps)) = (
                    level.players.get(slot).and_then(Option::as_ref),
                    level.pm_state(slot),
                ) else {
                    h.bytes(&[0]);
                    continue;
                };
                let c = p.oldcmd;
                h.i32s(&[
                    c.server_time,
                    c.buttons as i32,
                    level.rt.client_vitals(slot).health,
                ]);
                h.i32s(&c.angles.map(i32::from));
                h.bytes(&[c.weapon, c.forward_move as u8, c.right_move as u8]);
                h.f32s(&ps.origin.to_array());
                h.f32s(&ps.velocity.to_array());
            }
            // The end frame's poses, each taken on this read.
            for b in level.end_frame_poses() {
                h.bytes(&b.entity.to_le_bytes());
                for i in 0..b.rig.skeleton.bones().len() {
                    let (pos, rot) = b.pose().buf.local(i);
                    h.f32s(&pos.to_array());
                    h.f32s(&rot.to_array());
                }
                for m in b.pose().sampled.iter().flatten() {
                    h.f32s(&m.quat);
                    h.f32s(&m.trans);
                }
                h.f32s(&b.eased_controls.head);
            }
            hashes.push(h.0);
            if !dealt.goes_on("dom", sv.test_obj_state(), &[]) {
                break;
            }
        }
        dealt.check("dom");
        (hashes, sv.test_route_plans())
    }
}
