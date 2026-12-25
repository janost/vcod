//! A bot moved to the other team while its own yell still holds the
//! script's menu loop (`yell::Gate::holds_menus`), on each game's stock
//! `tdm` (CoD4's `war`): by the server's balancer (`vc_bot_autobalance`),
//! and by the script's own (`scr_teambalance`, which 1.1 lacks). CoD4's
//! move by the server's is with its other yell tests (`cod4/bots.rs`).

use std::rc::Rc;
use std::time::{Duration, Instant};

use super::driver::BotWorld;
use super::yell::Yell;
use crate::botmgmt::Side;
use crate::cod2::{Cod2Config, Cod2Game, Cod2Server};
use crate::cod4::{Cod4Config, Cod4Game, Cod4Server};
use crate::engine::conn::ConnGame;
use crate::game::script::TEAM_ALLIES;
use crate::server::bot_admin::AdminHost;
use crate::server::{Server, ServerConfig};
use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};
use vcod_common::pk3::Pk3Fs;
use vcod_common::testing;

trait Rig: BotWorld + AdminHost {
    fn run(&mut self, now: Instant);
    fn set(&mut self, cvar: &str, value: &str);
    /// The script's `sessionstate` of `slot`.
    fn state(&mut self, slot: usize) -> Option<String>;
}

impl Rig for Server {
    fn run(&mut self, now: Instant) {
        self.tick(now);
    }
    fn set(&mut self, cvar: &str, value: &str) {
        self.set_cvar(cvar, value);
    }
    fn state(&mut self, slot: usize) -> Option<String> {
        self.client_field(slot, "sessionstate")
    }
}

impl Rig for Cod2Server {
    fn run(&mut self, now: Instant) {
        self.tick_frames(now, 1);
    }
    fn set(&mut self, cvar: &str, value: &str) {
        self.set_cvar(cvar, value);
    }
    fn state(&mut self, slot: usize) -> Option<String> {
        Cod2Game::script(self)?.client_field(slot, "sessionstate")
    }
}

impl Rig for Cod4Server {
    fn run(&mut self, now: Instant) {
        self.tick_frames(now, 1);
    }
    fn set(&mut self, cvar: &str, value: &str) {
        self.set_cvar(cvar, value);
    }
    fn state(&mut self, slot: usize) -> Option<String> {
        Cod4Game::script(self)?.client_field(slot, "sessionstate")
    }
}

fn cod1(fs: Pk3Fs, proto: &'static Cod1Wire, map: &str) -> Match<Server> {
    let cfg = ServerConfig {
        map: map.into(),
        hostname: "balance".into(),
        max_clients: 8,
        gametype: "tdm".into(),
        test_entities: 0,
        trace: false,
        bots: 0,
        bots_shoot: false,
    };
    let now = Instant::now();
    let mut sv = Server::new(cfg, now);
    sv.set_protocol(proto);
    let path = fs.resolve_map(map).expect("map in the paks");
    let bsp = vcod_common::bsp::parse(&fs.read(&path).unwrap()).unwrap();
    let mut world = crate::world::World::from_bsp(&bsp, Some(&fs));
    world
        .collision
        .set_source(fs.map_checksum(map).unwrap_or(0));
    sv.load_world(world);
    sv.set_cvar("vc_bot_shoot", "0");
    sv.load_scripts(Rc::new(fs)).expect("load the scripts");
    Match { sv, now }
}

fn cod2(fs: Pk3Fs) -> Match<Cod2Server> {
    let cfg = Cod2Config {
        map: "mp_toujane".into(),
        gametype: "tdm".into(),
        hostname: "balance".into(),
        max_clients: 8,
        gametype_script: None,
    };
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg, 3, now);
    sv.set_cvar("vc_bot_shoot", "0");
    sv.load(Some(Rc::new(fs))).unwrap();
    Match { sv, now }
}

/// `None` without `COD4_DIR`.
fn cod4() -> Option<Match<Cod4Server>> {
    let install = vcod_cod4::testing::cod4_install()?;
    let cfg = Cod4Config {
        map: "mp_crash".into(),
        gametype: "war".into(),
        hostname: "balance".into(),
        max_clients: 8,
    };
    let mut sv = Cod4Server::new(cfg, 5);
    sv.set_cvar("sv_pure", "0");
    sv.set_cvar("vc_bot_shoot", "0");
    sv.load(Some(&install)).unwrap();
    let now = Instant::now();
    Some(Match { sv, now })
}

struct Match<S> {
    sv: S,
    now: Instant,
}

impl<S: Rig> Match<S> {
    fn step(&mut self) {
        self.now += Duration::from_millis(50);
        self.sv.run(self.now);
    }

    fn steps(&mut self, n: usize) {
        for _ in 0..n {
            self.step();
        }
    }

    fn playing(&mut self, bot: usize) -> bool {
        self.sv.state(bot).as_deref() == Some("playing")
    }

    /// The side the script has `bot` on, as the balancer reads it.
    fn side(&mut self, bot: usize) -> Side {
        let roster = self.sv.bot_roster();
        roster.iter().find(|m| m.slot == bot).unwrap().side
    }

    /// A peaceful bot on `side` that the server's balancer leaves alone,
    /// once it plays there.
    fn join(&mut self, side: Side) -> usize {
        let s = self.sv.bot_settings();
        let bot = self.sv.admit_bot(side, s, None).unwrap();
        let l = self.sv.ledger_or_new();
        l.manual += 1;
        l.pinned.insert(bot);
        for _ in 0..200 {
            self.step();
            if self.playing(bot) {
                assert_eq!(self.side(bot), side);
                return bot;
            }
        }
        panic!("bot {bot} never joined");
    }

    /// `bot`, on the allies, says "Yes sir" through the driver's gate.
    fn yell(&mut self, bot: usize) {
        let (now, sid) = (self.sv.now(), self.sv.server_id());
        let menu = self.sv.menu_index(Yell::Yes.menu()).unwrap();
        let gate = &mut self.sv.driver_mut().yells;
        let row = gate.pass(bot, TEAM_ALLIES, Yell::Yes, S::YELLS, now);
        self.sv
            .bot_command(bot, format!("mr {sid} {menu} {}", row.unwrap()));
    }

    /// The ticks until the script has `bot` on `side`.
    fn moved(&mut self, bot: usize, side: Side) -> usize {
        for tick in 1..2000 {
            self.step();
            if self.side(bot) == side {
                return tick;
            }
        }
        panic!("the script never moved the bot");
    }

    /// Whether `bot`, just moved to `side`, plays there 3 s on.
    fn comes_back_on(&mut self, bot: usize, side: Side) -> bool {
        self.steps(60);
        self.playing(bot) && self.side(bot) == side
    }

    /// Three allied bots against one, with the script's own balance on.
    /// Returns the two older allies and the newest, whom it moves: it
    /// compares join times, in whole seconds on 1.5.
    fn unbalanced(&mut self) -> ([usize; 2], usize) {
        self.join(Side::Axis);
        let old = [(); 2].map(|()| self.join(Side::Allies));
        self.steps(20);
        let bot = self.join(Side::Allies);
        self.sv.set("scr_teambalance", "1");
        (old, bot)
    }

    /// The server's balancer moves a bot that yelled and died once the
    /// script's menu loop is past its `wait 2` and reads the team answer,
    /// so the bot is on the side its brain answers for.
    fn the_server_balances(&mut self) {
        let bot = [(); 3].map(|()| self.join(Side::Allies))[0];
        self.sv.ledger_or_new().pinned.clear();
        self.yell(bot);
        let mut moved = None;
        for tick in 0..100 {
            if tick == 20 {
                self.sv.bot_command(bot, "kill".into());
            }
            self.step();
            let asked = self.sv.brains().unwrap()[&bot].team() == "axis";
            let on = self.side(bot) == Side::Axis;
            assert_eq!(asked, on, "tick {tick}: asked for axis, on axis");
            if on {
                moved.get_or_insert(tick);
            }
        }
        let moved = moved.expect("three against none and no bot moved");
        assert!((40..60).contains(&moved), "moved {moved} ticks on");
    }
}

/// The script's balance (`scr_teambalance`) takes a playing bot's weapon
/// and opens the other side's weapon menu. One moved there and later back
/// answers again the menu it answered as it joined.
fn moved_there_and_back<S: Rig>(mut m: Match<S>) {
    let (old, bot) = m.unbalanced();
    m.moved(bot, Side::Axis);
    assert!(m.comes_back_on(bot, Side::Axis), "dead after the way there");
    for bot in old {
        m.sv.remove_bot(bot);
    }
    m.sv.ledger_or_new().manual = 2;
    m.moved(bot, Side::Allies);
    assert!(
        m.comes_back_on(bot, Side::Allies),
        "dead after the way back"
    );
}

/// One that yelled a second before the script moves it answers once the
/// `wait 2` ends. The second match plays as the first, whose move it reads.
fn moved_behind_a_yell<S: Rig>(start: impl Fn() -> Match<S>) {
    let mut m = start();
    let bot = m.unbalanced().1;
    let at = m.moved(bot, Side::Axis);
    let mut m = start();
    m.unbalanced();
    m.steps(at - 20);
    m.yell(bot);
    assert!(m.moved(bot, Side::Axis) <= 20);
    assert!(m.comes_back_on(bot, Side::Axis), "dead after its yell");
}

/// Needs `COD_DIR` at a 1.1 install.
#[test]
fn a_cod11_bot_that_yelled_and_died_moves_when_its_menus_answer() {
    if let Some(fs) = testing::game_fs_11() {
        cod1(fs, &PROTOCOL_V1, "mp_carentan").the_server_balances();
    }
}

/// Needs `COD2_DIR`.
#[test]
fn a_cod2_bot_that_yelled_and_died_moves_when_its_menus_answer() {
    if let Some(fs) = testing::cod2_fs() {
        cod2(fs).the_server_balances();
    }
}

/// Needs `COD_DIR` at a 1.5 or a UO install, whose `main/` is 1.5's.
#[test]
fn a_cod15_bot_that_yelled_and_was_balanced_comes_back() {
    if testing::game_fs_15().is_some() {
        moved_behind_a_yell(|| cod1(testing::game_fs_15().unwrap(), &PROTOCOL_V6, "mp_carentan"));
    }
}

/// Needs `COD_DIR` at a 1.5 or a UO install.
#[test]
fn a_cod15_bot_that_was_balanced_there_and_back_plays() {
    if let Some(fs) = testing::game_fs_15() {
        moved_there_and_back(cod1(fs, &PROTOCOL_V6, "mp_carentan"));
    }
}

/// Needs `COD2_DIR`.
#[test]
fn a_cod2_bot_that_yelled_and_was_balanced_comes_back() {
    if testing::cod2_fs().is_some() {
        moved_behind_a_yell(|| cod2(testing::cod2_fs().unwrap()));
    }
}

/// Needs `COD2_DIR`.
#[test]
fn a_cod2_bot_that_was_balanced_there_and_back_plays() {
    if let Some(fs) = testing::cod2_fs() {
        moved_there_and_back(cod2(fs));
    }
}

/// CoD4's `changeTeam` keeps the class, so the class answer the wait drops
/// is one the respawn never needed. Needs `COD4_DIR`.
#[test]
fn a_cod4_bot_that_yelled_and_was_balanced_comes_back() {
    if vcod_cod4::testing::cod4_install().is_some() {
        moved_behind_a_yell(|| cod4().unwrap());
    }
}

/// UO's `_teams.gsc` moves only the dead, asking every half second from 15 s
/// after its warning. Needs `COD_DIR` at a UO install.
#[test]
fn a_uo_bot_that_yelled_and_was_balanced_comes_back() {
    let Some(fs) = testing::uo_fs() else {
        return;
    };
    let mut m = cod1(fs, &PROTOCOL_V22, "mp_cassino");
    let bot = m.unbalanced().1;
    m.steps(400);
    m.yell(bot);
    m.steps(5);
    m.sv.bot_command(bot, "kill".into());
    assert!(m.moved(bot, Side::Axis) < 20);
    assert!(m.comes_back_on(bot, Side::Axis), "dead after its yell");
}

/// A `map_restart` ends the script's wait with its thread, so a bot that
/// yelled just before it rejoins as soon as one that did not. Needs
/// `COD_DIR` at a 1.1 install.
#[test]
fn a_cod11_bot_that_yelled_rejoins_a_restart_at_once() {
    let Some(fs) = testing::game_fs_11() else {
        return;
    };
    let mut m = cod1(fs, &PROTOCOL_V1, "mp_carentan");
    let [yelled, quiet] = [(); 2].map(|()| m.join(Side::Allies));
    m.yell(yelled);
    m.sv.push_console("map_restart");
    m.sv.drain_console(m.now);
    let joined = (0..100).find(|_| {
        m.step();
        m.playing(quiet) || m.playing(yelled)
    });
    assert!(joined.is_some(), "no bot rejoined");
    assert!(m.playing(quiet) && m.playing(yelled));
}
