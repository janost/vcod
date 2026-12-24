//! The bots' pass on worker threads moves every bot as the ticking thread
//! alone does (docs/dev/server-tick.md, "The bots' threads"): one seeded
//! match run serial and on four threads gives the same cmds and bodies
//! every tick, on CoD1 (1.1, or UO at a UO install), CoD2 and CoD4 (and
//! CoD4's end-frame poses, also taken on the workers). Each
//! needs its install and returns early without it.

use crate::common;
use std::rc::Rc;
use std::time::{Duration, Instant};

use vcod_server::bots::{ObjProbe, with_threads};
use vcod_server::game::script::TEAM_NONE;

const FRAME: Duration = Duration::from_millis(50);
/// Ticks a `dom` or `bas` match plays on past the first flag held or
/// charge set, while the takers' deal gives the parts anew.
const PLAYS_ON: usize = 400;
/// The most ticks a `dom` or `bas` match waits for that.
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

/// What a `dom` or `bas` match showed of the takers' deal.
#[derive(Default)]
struct Dealt {
    /// A bot played a taker's part.
    taker: bool,
    /// Ticks since a side first held a flag, or set a charge on a breached
    /// base.
    since: usize,
}

impl Dealt {
    /// Reads a tick's objectives; whether the match goes on.
    fn goes_on(&mut self, objectives: Option<ObjProbe>) -> bool {
        let Some(p) = objectives else {
            return true;
        };
        self.taker |= !p.takers.is_empty();
        let taken = p.zones.iter().any(|t| *t != TEAM_NONE)
            || (p.bases.iter()).any(|(_, breached, _, charged)| *breached && *charged);
        self.since += usize::from(taken || self.since > 0);
        self.since < PLAYS_ON
    }

    /// A `dom` or `bas` match that played no part would pass and say
    /// nothing of the deal.
    fn check(&self, gametype: &str) {
        if matches!(gametype, "dom" | "bas") {
            assert!(self.taker, "{gametype}: no taker dealt");
            assert!(self.since > 0, "{gametype}: no objective taken");
        }
    }
}

/// `run`'s per-tick hashes serial and on four threads, the first tick
/// they part at named.
fn same_on_threads(game: &str, run: impl Fn() -> Vec<u64>) {
    let serial = with_threads(1, &run);
    let parallel = with_threads(4, &run);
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

/// `bots` shooting bots on `map` under `gametype` for `ticks` at most
/// ([`Dealt::goes_on`]), on 1.1's or (with `uo`) UO's protocol.
fn cod1_match(
    fs: vcod_common::pk3::Pk3Fs,
    map: &str,
    gametype: &str,
    uo: bool,
    bots: usize,
    ticks: usize,
) -> Vec<u64> {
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
    for _ in 0..ticks {
        now += FRAME;
        sv.tick(now);
        hashes.push(cod1_tick(&sv));
        if !dealt.goes_on(sv.test_obj_state()) {
            break;
        }
    }
    dealt.check(gametype);
    hashes
}

/// 1.1: eight bots on mp_carentan `tdm`, then `sd` (the objective
/// roles, posts and hot sites), for 60 s each. Needs `COD_DIR` at 1.1.
#[test]
fn cod1_bots_move_alike_on_threads() {
    if vcod_common::testing::game_fs_11().is_none() {
        return;
    }
    for gt in ["tdm", "sd"] {
        same_on_threads(&format!("1.1 {gt}"), || {
            let fs = vcod_common::testing::game_fs_11().unwrap();
            cod1_match(fs, "mp_carentan", gt, false, 8, 1200)
        });
    }
}

/// UO: eight bots on mp_cassino `tdm`, vehicles and all, then `ctf`, for
/// 60 s each. Needs `COD_DIR` at a UO install.
#[test]
fn uo_bots_move_alike_on_threads() {
    if vcod_common::testing::uo_fs().is_none() {
        return;
    }
    for gt in ["tdm", "ctf"] {
        same_on_threads(&format!("UO {gt}"), || {
            let fs = vcod_common::testing::uo_fs().unwrap();
            cod1_match(fs, "mp_cassino", gt, true, 8, 1200)
        });
    }
}

/// UO: ten bots on mp_cassino `dom` until 20 s past the first flag, two
/// takers a flag. Of eight, none is left to hold a post by then. Needs
/// `COD_DIR` at a UO install.
#[test]
fn uo_dom_bots_move_alike_on_threads() {
    if vcod_common::testing::uo_fs().is_none() {
        return;
    }
    same_on_threads("UO dom", || {
        let fs = vcod_common::testing::uo_fs().unwrap();
        cod1_match(fs, "mp_cassino", "dom", true, 10, DEALT_BY)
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
        cod1_match(fs, "mp_ponyri", "bas", true, 10, DEALT_BY)
    });
}

/// CoD2: ten bots on mp_toujane `tdm`, then `sd`, for 60 s each. Needs
/// `COD2_DIR`.
#[test]
fn cod2_bots_move_alike_on_threads() {
    if vcod_common::testing::cod2_fs().is_none() {
        return;
    }
    for gt in ["tdm", "sd"] {
        same_on_threads(&format!("CoD2 {gt}"), || cod2_match(gt));
    }
}

/// Each CoD2 bot's last cmd and body per tick over one seeded match.
fn cod2_match(gametype: &str) -> Vec<u64> {
    use vcod_server::cod2::{Cod2Config, Cod2Server};
    {
        let fs = Rc::new(vcod_common::testing::cod2_fs().unwrap());
        let mut now = Instant::now();
        let cfg = Cod2Config {
            map: "mp_toujane".into(),
            gametype: gametype.into(),
            hostname: "vcod test".into(),
            max_clients: 12,
            gametype_script: None,
        };
        let mut sv = Cod2Server::new(cfg, 3, now);
        sv.load(Some(fs)).expect("load the level");
        let mut slots = sv.add_bots(10, true);
        slots.sort_unstable();
        sv.bots_mut().unwrap().wait_for_graph();
        (0..1200)
            .map(|_| {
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
                h.0
            })
            .collect()
    }
}

/// CoD4: ten bots on mp_crash `war`, then `sd`, for 60 s each. Needs
/// `COD4_DIR`.
#[test]
fn cod4_bots_move_alike_on_threads() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    for gt in ["war", "sd"] {
        same_on_threads(&format!("CoD4 {gt}"), || cod4_match(&install, gt, 10, 1200));
    }
}

/// CoD4: ten bots on mp_crash `dom` until 20 s past the first flag, three
/// takers a flag. Needs `COD4_DIR`.
#[test]
fn cod4_dom_bots_move_alike_on_threads() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    same_on_threads("CoD4 dom", || cod4_match(&install, "dom", 10, DEALT_BY));
}

/// Each CoD4 bot's last cmd and body per tick over one seeded match of
/// `ticks` at most ([`Dealt::goes_on`]).
fn cod4_match(
    install: &vcod_cod4::install::Install,
    gametype: &str,
    bots: usize,
    ticks: usize,
) -> Vec<u64> {
    use vcod_server::cod4::{Cod4Config, Cod4Game, Cod4Server};
    use vcod_server::engine::GameModule;
    {
        let mut now = Instant::now();
        let cfg = Cod4Config {
            map: "mp_crash".into(),
            gametype: gametype.into(),
            hostname: "vcod test".into(),
            max_clients: 12,
        };
        let mut sv = Cod4Server::new(cfg, 3);
        sv.load(Some(install)).expect("load the level");
        let mut slots = sv.add_bots(bots, true);
        slots.sort_unstable();
        sv.bots_mut().unwrap().wait_for_graph();
        let (mut dealt, mut hashes) = (Dealt::default(), Vec::new());
        for _ in 0..ticks {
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
            if !dealt.goes_on(sv.test_obj_state()) {
                break;
            }
        }
        dealt.check(gametype);
        hashes
    }
}
