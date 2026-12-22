//! The engine half of CoD2 bots (`crate::bots::cod2` holds the brains):
//! a bot is a client with no address that enters the world on the frame
//! after its `ClientConnect`, reads its reliable server commands straight
//! off the ring, answers them through [`Cod2Server::client_command`] and
//! moves by its cmds through the level's `ClientThink`, once per frame
//! ahead of `G_RunFrame`, as a client's packet between two frames would.
//! `addbot`, `removebot`, `listbots` and the management pass are the
//! shared `server/bot_admin.rs` over `engine/bots.rs`, which CoD4 shares;
//! this file holds what CoD2 does its own way.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use vcod_cod2::net::UserCmd2;
use vcod_common::net::msg::UserCmd;

use super::{Cod2Server, State};
use crate::bots::cod2::{self, Cod2Bots, Cod2Frame, Cod2Own};
use crate::bots::driver::{Body, BotDriver, BotWorld, CoverBody, Joining};
use crate::bots::{BotView, EnemyView, Noise, yell};
use crate::engine::bots::{BotGame, read_reliable};
use crate::nav::{Follower, NavGraph};
use crate::server::bot_admin;
use crate::world::World;

impl Cod2Server {
    /// Test-facing: the guard posts' builds for every anchor asked for,
    /// made again and timed: name, ms, instructions, traces, posts, digest
    /// (`bots::posts::build_times`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_post_build_times(&self) -> Vec<(String, f64, u64, u64, usize, u64)> {
        crate::bots::driver::post_build_times(self)
    }

    /// The bots' pass (lnxded 0x8096952) for `addTestClient`'s clients:
    /// each in slot order draws its random cmd and, active, thinks on it
    /// (`SV_ClientThink` 0x8090dac).
    fn step_test_clients(&mut self) {
        let Some(level) = self.game.level.as_mut() else {
            return;
        };
        for (slot, c) in self.core.clients.iter_mut().enumerate() {
            let Some(c) = c.as_mut().filter(|c| c.extra.test) else {
                continue;
            };
            let Some(cmd) = level.test_client_cmd(slot) else {
                continue;
            };
            if c.state == State::Active {
                level.client_think(slot, &cmd);
            }
        }
    }

    /// Test-facing: a bot's view angles in degrees, as its playerstate
    /// holds them.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_bot_view(&self, slot: usize) -> Option<[f32; 3]> {
        self.game.bots.as_ref()?.bots().get(&slot)?;
        let p = self.game.level.as_ref()?.players.get(slot)?.as_ref()?;
        Some(p.ps.view_angles)
    }

    /// Test-facing: whether the bot in `from` has a line to the client in
    /// `to` that its sight would aim along (`Cod2Bots::test_sight_line`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_sight_line(&self, from: usize, to: usize) -> bool {
        match (self.game.bots.as_ref(), self.game.level.as_ref()) {
            (Some(b), Some(l)) => b.test_sight_line(l, from, to),
            _ => false,
        }
    }

    /// Test-facing: a client's eye and chest ([`Self::test_sight_line`]'s points).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_sight_pose(&self, slot: usize) -> Option<[[f32; 3]; 2]> {
        self.game
            .bots
            .as_ref()?
            .test_sight_pose(self.game.level.as_ref()?, slot)
    }

    /// Test-facing: whether the eye of the client in `slot`
    /// ([`Self::test_sight_pose`]) sees `point` (`Cod2Bots::test_line_to`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_line_to(&self, slot: usize, point: [f32; 3]) -> bool {
        match (self.game.bots.as_ref(), self.game.level.as_ref()) {
            (Some(b), Some(l)) => b.test_line_to(l, slot, point),
            _ => false,
        }
    }

    /// Test-facing: the `sd` round as the script holds it, `None` off `sd`
    /// (`Cod2Bots::test_sd_probe`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_sd_state(&mut self) -> Option<crate::bots::SdProbe> {
        let level = self.game.level.as_mut()?;
        let bots = self.game.bots.as_mut()?;
        let mut p = bots.test_sd_probe(level)?;
        bots.driver.test_retake_frags(&mut p);
        Some(p)
    }

    /// Test-facing: `hq` or `ctf` as the script holds it, `None` on any
    /// other gametype (`Cod2Bots::test_obj_probe`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_obj_state(&mut self) -> Option<crate::bots::ObjProbe> {
        let level = self.game.level.as_mut()?;
        self.game.bots.as_ref()?.test_obj_probe(level)
    }

    /// Test-facing: the heard point of the step look the bot in `slot`
    /// holds (`Bot::test_step_look`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_step_look(&self, slot: usize) -> Option<[f32; 3]> {
        self.game.bots.as_ref()?.bots().get(&slot)?.test_step_look()
    }

    /// Test-facing: `slot` is a retaker whose side's retake go came
    /// (`BotDriver::test_retake_went`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_retake_went(&self, slot: usize) -> bool {
        (self.game.bots.as_ref()).is_some_and(|b| b.driver.test_retake_went(slot))
    }

    /// Test-facing: the last tick's steps an enemy bot hearing steps heard,
    /// with the source's quiet-stretch terms (`BotDriver::test_heard_steps`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_heard_steps(&mut self) -> Vec<(usize, [f32; 3], crate::bots::StepSrc)> {
        (self.game.bots.as_mut()).map_or_else(Vec::new, |b| b.driver.test_heard_steps())
    }

    /// Test-facing: both sides' boards written in every gametype, read or
    /// not (`BotDriver::board_always`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_board_always(&mut self, on: bool) {
        if let Some(b) = self.game.bots.as_mut() {
            b.driver.board_always = on;
        }
    }

    /// Test-facing: keeps each bot's dealt post's watch for
    /// `test_post_watched` (`BotDriver::record_posts`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_record_posts(&mut self, on: bool) {
        if let Some(b) = self.game.bots.as_mut() {
            b.driver.record_posts = on;
        }
    }

    /// Test-facing: the board contacts `slot` reads now, each with its age
    /// in ms (`BotDriver::test_board_read`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_board_read(
        &self,
        slot: usize,
    ) -> Vec<([f32; 3], crate::bots::board::ContactKind, i32)> {
        (self.game.bots.as_ref()).map_or_else(Vec::new, |b| b.driver.test_board_read(slot))
    }

    /// Test-facing: the `enemy_from` the bot in `slot` was dealt last tick.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_enemy_from(&self, slot: usize) -> Option<[f32; 3]> {
        self.game.bots.as_ref()?.enemy_from(slot)
    }

    /// Test-facing: the point the post `slot`'s bot was dealt last tick
    /// watches (`GuardPost::watched`); none off a post.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_post_watched(&self, slot: usize) -> Option<[f32; 3]> {
        self.game
            .bots
            .as_ref()?
            .driver
            .post_seen
            .get(&slot)
            .copied()
    }

    /// Test-facing: the bot's fight code aims at its target this tick.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_bot_aimed(&self, slot: usize) -> bool {
        self.game
            .bots
            .as_ref()
            .and_then(|b| b.bots().get(&slot))
            .is_some_and(|b| b.aimed())
    }

    /// The bots, for the in-process measuring runs (`examples/bot_match.rs`'s
    /// CoD2 mode); [`Self::level`] and [`Self::level_mut`] lend the level.
    pub fn bots_mut(&mut self) -> Option<&mut Cod2Bots> {
        self.game.bots.as_mut()
    }

    pub fn level(&self) -> Option<&crate::game::cod2::Cod2Level> {
        self.game.level.as_ref()
    }

    pub fn level_mut(&mut self) -> Option<&mut crate::game::cod2::Cod2Level> {
        self.game.level.as_mut()
    }

    /// One frame of the bots, before `G_RunFrame`: the admin, the test
    /// clients, then the shared driver (`bots::driver::step`): a bot
    /// connected last frame enters the world, then every bot reads its new
    /// server commands, answers them and sends its cmds.
    pub(super) fn step_bots(&mut self) {
        bot_admin::manage(self);
        self.step_test_clients();
        if self.game.bots.is_none() {
            return;
        }
        if self.game.level.is_none() {
            // The bots enter and read, and nothing moves.
            self.enter_bots();
            self.flush_game_commands();
            return;
        }
        // The walks the pass runs (the rest-jump test, the re-proofs) move
        // as the graph's did, as CoD1's pass runs under its server's rules.
        match self.game.bots.as_ref().and_then(|b| b.graph().cloned()) {
            Some(g) => g.moving(|| crate::bots::driver::step(self)),
            None => crate::nav::with_rules(cod2::GRAPH_RULES, || crate::bots::driver::step(self)),
        }
    }

    /// A bot connected last frame enters the world at once (`begin`); every
    /// bot reads all its reliable commands sent and acknowledges them.
    fn enter_bots(&mut self) {
        let Some(bots) = self.game.bots.as_ref() else {
            return;
        };
        let slots: Vec<usize> = bots.bots().keys().copied().collect();
        let mut inbox: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for &slot in &slots {
            // A slot past `sv_maxclients` is out of the engine's reach.
            let Some(c) = self.core.clients.get_mut(slot).and_then(Option::as_mut) else {
                continue;
            };
            if c.state == State::Connected {
                c.state = State::Active;
                if let Some(level) = self.game.level.as_mut() {
                    level.begin(slot);
                }
            }
            // The bot reads everything sent; its acknowledge says so.
            inbox.insert(slot, read_reliable(c));
        }
        if let Some(b) = self.game.bots.as_mut() {
            b.inbox(inbox);
        }
    }

    fn cod2_bots(&self) -> &Cod2Bots {
        self.game
            .bots
            .as_ref()
            .expect("the bots' driver runs with bots")
    }

    fn cod2_level(&self) -> Option<&crate::game::cod2::Cod2Level> {
        self.game.level.as_ref()
    }
}

/// CoD2's game under the bots' driver (`bots::driver`), in CoD1's order;
/// its route leaves out what the driver's consts name, and its brains
/// read the CoD2 playerstate and weapons (`bots::cod2`).
impl BotWorld for Cod2Server {
    type Frame = Cod2Frame;
    type Cmd = Vec<UserCmd2>;

    /// Both on, CoD2's tdm bots stalled more for no kill.
    const YIELDS: bool = false;
    const SPREADS: bool = true;
    /// Off: not measured here; `PARTS_MATES` plans round a still
    /// teammate.
    const SHUNS_BODIES: bool = false;
    /// On: two teammates held each other at mp_decoy's (8650, -12570,
    /// -531) for whole matches.
    const PARTS_MATES: bool = true;
    /// On: on mp_leningrad's ctf a bot hung on the step lip at (-598,
    /// -617, 14) against a carrier holding the capture zone above it,
    /// never on the ground, so never held up.
    const PARTS_MATES_ALOFT: bool = true;
    const PMOVE_PROBES: bool = false;
    /// Off: measured on CoD1 and UO only.
    const HOLDS_LADDER_HEADS: bool = false;
    /// On: mp_brecourt's mantle from (-528, -816, 1) lands 192 across, and
    /// the follower dropped the path at its foot every tick.
    const LONG_MANTLES: bool = true;
    /// On: mp_brecourt's jump edge from (-1440, -570, 28) runs 190
    /// across, and a bot passing its foot 3 short read the top as off
    /// its path and stood there the rest of an `hq` match.
    const FOOT_SLACK: bool = true;
    const YELLS: &'static yell::Rows = &yell::COD2;

    fn driver(&self) -> &BotDriver {
        &self.cod2_bots().driver
    }

    fn driver_mut(&mut self) -> &mut BotDriver {
        &mut self
            .game
            .bots
            .as_mut()
            .expect("the bots' driver runs with bots")
            .driver
    }

    fn now(&self) -> i32 {
        self.cod2_level().map_or(0, |l| l.level_time())
    }

    fn server_id(&self) -> i32 {
        self.game.server_id
    }

    fn spawn_gametype(&self) -> (crate::nav::SpawnGame, String) {
        let gametype = self
            .cod2_level()
            .map(|l| l.rt.cvars().get("g_gametype").to_string());
        (crate::nav::SpawnGame::Cod2, gametype.unwrap_or_default())
    }

    fn world(&self) -> Option<&World> {
        self.cod2_level().map(|l| &*l.world)
    }

    fn connected(&self, slot: usize) -> bool {
        self.bot_connected(slot)
    }

    /// `sd.gsc`'s `level.bombtimer`, `scr_sd_bombtimer` (60 s stock).
    fn bomb_fuse_ms(&self) -> Option<i32> {
        self.cod2_level()?.rt.level_ms("bombtimer")
    }

    /// `sd.gsc`'s `level.defusetime` (10 s).
    fn defuse_ms(&self) -> Option<i32> {
        self.cod2_level()?.rt.level_ms("defusetime")
    }

    fn take_noises(&mut self) -> Vec<Noise> {
        match (self.game.bots.as_mut(), self.game.level.as_mut()) {
            (Some(b), Some(level)) => {
                let plants = level.rt.take_objective_noises();
                let mut noises = b.listen(level);
                noises.extend(b.driver.objective_noises(plants));
                noises
            }
            _ => Vec::new(),
        }
    }

    fn take_calls(&mut self) -> Vec<(usize, crate::game::builtins::sound::QuickCall, i32)> {
        (self.game.level.as_mut()).map_or_else(Vec::new, |l| l.rt.take_quick_calls())
    }

    /// The admin pass ran ahead of the driver (`step_bots`): here the bots
    /// enter and read their commands.
    fn manage(&mut self) {
        self.enter_bots();
    }

    /// No bot: the pass still stamps its packet and sends what the frame
    /// queued.
    fn idle(&mut self) {
        if let Some(level) = self.game.level.as_mut() {
            level.packet();
        }
        self.flush_game_commands();
    }

    fn nav_tick(&mut self) {
        if let (Some(b), Some(level)) = (self.game.bots.as_mut(), self.game.level.as_ref()) {
            b.nav_tick(level, &self.game.cfg.map);
        }
    }

    fn teams(&mut self) -> Vec<i32> {
        let Some(level) = self.game.level.as_mut() else {
            return Vec::new();
        };
        (0..level.players.len())
            .map(|s| level.rt.client_team(s))
            .collect()
    }

    /// CoD2 begins a bot as it connects ([`Self::manage`]) and its commands
    /// were acknowledged as read.
    fn read_commands(
        &mut self,
        slot: usize,
        sid: i32,
        replies: &mut Vec<(usize, String)>,
    ) -> Joining {
        if let (Some(b), Some(level)) = (self.game.bots.as_mut(), self.game.level.as_ref()) {
            b.read_commands(level, slot, &self.core.configstrings, sid, replies);
        }
        Joining::No
    }

    fn frame(&mut self) -> Cod2Frame {
        let (b, level) = (
            self.game
                .bots
                .as_mut()
                .expect("the bots' driver runs with bots"),
            self.game
                .level
                .as_mut()
                .expect("the bots' driver runs on a level"),
        );
        b.frame(level)
    }

    fn feel(&mut self, slot: usize) {
        if let (Some(b), Some(level)) = (self.game.bots.as_mut(), self.game.level.as_ref()) {
            b.feel(level, slot);
        }
    }

    fn body(&self, slot: usize) -> Option<Body> {
        cod2::body(self.cod2_level()?, slot)
    }

    fn enemy(&self, slot: usize, teams: &[i32]) -> Option<EnemyView> {
        self.cod2_bots().sight(self.cod2_level()?, slot, teams)
    }

    fn view(&self, slot: usize, enemy: Option<EnemyView>) -> Option<BotView> {
        self.cod2_bots().felt_view(self.cod2_level()?, slot, enemy)
    }

    fn hurt_of(&self, slot: usize) -> Option<crate::bots::Hurt> {
        cod2::hit_on(self.cod2_level()?, slot)
    }

    fn cover_body(&self, slot: usize, threat: usize) -> Option<CoverBody> {
        cod2::cover_body(self.cod2_level()?, slot, threat)
    }

    fn deal(
        &mut self,
        frame: Cod2Frame,
        teams: &[i32],
        _solo: &[usize],
        round: u32,
        views: &mut Vec<(usize, BotView)>,
    ) {
        if let (Some(b), Some(level)) = (self.game.bots.as_mut(), self.game.level.as_ref()) {
            b.deal(level, frame, teams, round, views);
        }
    }

    fn pre_route(&mut self, slot: usize, view: &mut BotView, teams: &[i32]) {
        if let (Some(b), Some(level)) = (self.game.bots.as_mut(), self.game.level.as_ref()) {
            b.pre_route(level, slot, view, teams);
        }
    }

    fn routed(&mut self, slot: usize, follower: &Follower, g: &NavGraph) {
        if let Some(b) = self.game.bots.as_mut() {
            b.routed(slot, follower, g);
        }
    }

    fn pre_think(&mut self, slot: usize, view: &mut BotView, teams: &[i32]) {
        if let (Some(b), Some(level)) = (self.game.bots.as_mut(), self.game.level.as_ref()) {
            b.pre_think(level, slot, view, teams);
        }
    }

    fn keeps_alive(&mut self, slot: usize) -> bool {
        self.cod2_bots().keeps_alive(slot)
    }

    fn cmd(&mut self, slot: usize, cmd: UserCmd, view: &BotView) -> Option<Vec<UserCmd2>> {
        let (b, level) = (self.game.bots.as_mut()?, self.game.level.as_ref()?);
        b.cmd(level, slot, cmd, view)
    }

    fn move_ps(&self, slot: usize) -> Option<vcod_common::pmove::PlayerState> {
        cod2::move_ps(self.cod2_level()?, slot)
    }

    fn climbing(&self, slot: usize) -> bool {
        self.cod2_level().is_some_and(|l| cod2::climbing(l, slot))
    }

    fn lob_probe(
        &self,
        slot: usize,
        weapon: u8,
        target: [f32; 3],
        teams: &[i32],
        traces: &mut u32,
    ) -> Option<[f32; 2]> {
        cod2::lob_probe(self.cod2_level()?, slot, weapon, target, teams, traces)
    }

    const FANS_AWAY: bool = true;
    fn away_probe(
        &self,
        slot: usize,
        weapon: u8,
        yaw: f32,
        teams: &[i32],
        traces: &mut u32,
    ) -> Option<[f32; 2]> {
        cod2::away_probe(self.cod2_level()?, slot, weapon, yaw, teams, traces)
    }

    fn bot_command(&mut self, slot: usize, text: String) {
        let Some(seq) = (self.core.clients.get(slot))
            .and_then(Option::as_ref)
            .map(|c| c.link.last_client_command + 1)
        else {
            return;
        };
        self.client_command(slot, seq, text);
    }

    /// Off the table `openMenu` precached into, as it looks menus up.
    fn menu_index(&self, name: &str) -> Option<usize> {
        let host = &self.cod2_level()?.rt.host;
        crate::configstrings::script_menu_index(&host.configstrings, host.allocators.layout(), name)
    }

    fn killer(&self, slot: usize) -> Option<usize> {
        let level = self.cod2_level()?;
        let (a, at) = level.players.get(slot)?.as_ref()?.last_attacker?;
        (0..1000)
            .contains(&level.level_time().wrapping_sub(at))
            .then_some(a)
    }

    /// The bots' pass resets the skeleton cache once for all of them
    /// (lnxded 0x8096952), as a packet does.
    fn bot_packet(&mut self) {
        if let Some(level) = self.game.level.as_mut() {
            level.packet();
        }
    }

    /// Each cmd past the client's last runs through the level's
    /// `ClientThink`.
    fn send_cmd(&mut self, slot: usize, cmds: Vec<UserCmd2>, _: bool) {
        for cmd in cmds {
            let Some(c) = self.core.clients.get_mut(slot).and_then(Option::as_mut) else {
                break;
            };
            if cmd.server_time <= c.last_cmd_time {
                continue;
            }
            c.last_cmd_time = cmd.server_time;
            if let Some(level) = self.game.level.as_mut() {
                level.client_think(slot, &cmd);
            }
        }
    }

    fn tick_done(&mut self) {
        if let Some(b) = self.game.bots.as_mut() {
            b.tick_done();
        }
        self.flush_game_commands();
    }
}

/// What CoD2's bot glue does its own way (`engine/bots.rs`).
impl BotGame for super::Cod2Game {
    type Own = Cod2Own;
    const TAG: &'static str = "cod2";

    fn bots(&self) -> Option<&Cod2Bots> {
        self.bots.as_ref()
    }

    fn bots_slot(&mut self) -> &mut Option<Cod2Bots> {
        &mut self.bots
    }

    fn level_running(&self) -> bool {
        self.level.is_some()
    }

    fn gametype(&self) -> &str {
        &self.cfg.gametype
    }

    fn admit_bot(e: &mut Cod2Server, slot: usize, userinfo: &str) {
        e.admit(slot, SocketAddr::from(([0, 0, 0, 0], 0)), 0, 0, userinfo);
        if let Some(c) = e.core.clients[slot].as_mut() {
            c.bot = true;
        }
        if let Some(level) = e.game.level.as_mut() {
            level.mark_bot(slot);
        }
    }

    /// The first `team_` menu in the menu block, all 32 slots of it
    /// (`CL_OpenScriptMenu_f`'s scan, cod2-protocol.md "Script menus on a
    /// CoD2 client"), as CoD4's `menu_names` reads its block.
    fn team_menu(e: &Cod2Server) -> Option<usize> {
        use vcod_common::net::protocol::CsRange;
        let (first, last) = vcod_cod2::net::protocol::CS_LAYOUT_118.bounds(CsRange::Menu);
        (first..=last)
            .find(|&i| {
                e.core
                    .configstrings
                    .get(i)
                    .is_some_and(|m| m.starts_with("team_"))
            })
            .map(|i| i - first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rcon::Redirect;
    use vcod_cod2::net::ops::MAX_RELIABLE_COMMANDS;

    fn bots(sv: &Cod2Server) -> usize {
        sv.game.bots.as_ref().map_or(0, |b| b.bots().len())
    }

    /// `addbot`, `removebot`, `listbots` and `vc_bot_minplayers` on the
    /// CoD2 server, as on CoD1's (`server/bot_admin.rs`). Needs `COD2_DIR`.
    #[test]
    fn rcon_adds_lists_and_removes_cod2_bots() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = Cod2Server::new(
            super::super::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "tdm".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let run = |sv: &mut Cod2Server, line: &str| {
            let mut out = Redirect::default();
            sv.exec(line, &mut out);
            out.finish().concat()
        };
        let said = run(&mut sv, "addbot axis 2 skill 3");
        assert!(said.contains("added 2 bot(s) to axis"), "{said}");
        assert_eq!(bots(&sv), 2);
        let b = sv.game.bots.as_ref().unwrap();
        assert_eq!(b.admin.pinned.len(), 2);
        assert!(
            b.bots()
                .values()
                .all(|b| b.team() == "axis" && b.skill.level == 3.0)
        );
        let list = run(&mut sv, "listbots");
        assert!(list.contains("2 bot(s)"), "{list}");
        // A floor of 4 tops the bots up on the next pass.
        run(&mut sv, "vc_bot_minplayers 4");
        sv.tick_frames(now + std::time::Duration::from_millis(50), 1);
        assert_eq!(bots(&sv), 4);
        run(&mut sv, "vc_bot_minplayers 0");
        let said = run(&mut sv, "kickbot all");
        assert_eq!(said.matches("removed").count(), 4, "{said}");
        sv.tick_frames(now + std::time::Duration::from_millis(100), 1);
        assert_eq!(bots(&sv), 0);
    }

    /// A dropped bot's zombie slot holds no bot: the driver forgets it as
    /// CoD4's does. Needs `COD2_DIR`.
    #[test]
    fn a_zombie_slot_is_no_bot_s() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = Cod2Server::new(
            super::super::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "zombie".into(),
                max_clients: 4,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let slot = sv.add_bots(1, false)[0];
        assert!(BotWorld::connected(&sv, slot));
        sv.core.clients[slot].as_mut().unwrap().state = State::Zombie;
        assert!(!BotWorld::connected(&sv, slot));
    }

    /// The balancer moves a bot that yelled and died once the script's menu
    /// loop is past `_quickmessages.gsc`'s `wait 2` and reads its team
    /// answer, so the bot is on the side its brain answers for. Needs
    /// `COD2_DIR`.
    #[test]
    fn a_cod2_bot_that_yelled_and_died_moves_when_its_menus_answer() {
        use crate::botmgmt::Side;
        use crate::game::script::TEAM_ALLIES;
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = Cod2Server::new(
            super::super::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "tdm".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let bots = [(); 3].map(|()| sv.add_bot(Side::Allies, false, None).unwrap());
        // Pinned while they join, or the balance splits them at the menus.
        let admin = &mut sv.game.bots.as_mut().unwrap().admin;
        admin.manual = 3;
        admin.pinned.extend(bots);
        let mut tick = 0;
        let mut step = |sv: &mut Cod2Server| {
            tick += 1;
            sv.tick_frames(now + std::time::Duration::from_millis(50 * tick), 1);
        };
        let playing = |sv: &Cod2Server, s: usize| sv.body(s).is_some_and(|b| b.playing);
        for _ in 0..200 {
            step(&mut sv);
        }
        assert!(bots.iter().all(|&s| playing(&sv, s)), "all three play");
        let bot = bots[0];
        sv.game.bots.as_mut().unwrap().admin.pinned.clear();
        let (level, sid) = (sv.now(), sv.server_id());
        let menu = sv.menu_index("quickresponses").unwrap();
        let gate = &mut sv.driver_mut().yells;
        let row = gate.pass(bot, TEAM_ALLIES, yell::Yell::Yes, &yell::COD2, level);
        sv.bot_command(bot, format!("mr {sid} {menu} {}", row.unwrap()));
        let mut moved = None;
        for tick in 0..100 {
            if tick == 20 {
                sv.bot_command(bot, "kill".into());
            }
            step(&mut sv);
            let brain = &sv.game.bots.as_ref().unwrap().bots()[&bot];
            let asked = brain.team() == "axis";
            let level = sv.game.level.as_mut().unwrap();
            let on = level.rt.client_pers(bot, "team").as_deref() == Some("axis");
            assert_eq!(asked, on, "tick {tick}: asked for axis, on axis");
            if on {
                moved.get_or_insert(tick);
            }
        }
        let moved = moved.expect("three against none and no bot moved");
        assert!((40..60).contains(&moved), "moved {moved} ticks on");
    }

    /// vcod's bots never vote, so they stay out of `numVotingClients`: one
    /// playing client among seven bots passes `callvote typemap` on the
    /// caller's own yes. Needs `COD2_DIR`.
    #[test]
    fn bots_do_not_hold_a_cod2_vote() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = Cod2Server::new(
            super::super::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "votes".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let slots = sv.add_bots(8, false);
        assert_eq!(slots.len(), 8);
        let mut t = 0u64;
        let mut frames = |sv: &mut Cod2Server, n: u64| {
            for _ in 0..n {
                t += 50;
                sv.drain_console(now);
                sv.tick_frames(now + std::time::Duration::from_millis(t), 1);
            }
        };
        frames(&mut sv, 60);
        // The first bot loses its brain and its mark: a client that votes.
        let human = slots[0];
        sv.game.bots.as_mut().unwrap().bots_mut().remove(&human);
        let level = sv.game.level.as_mut().unwrap();
        level.rt.host.clients[human].roster.as_mut().unwrap().bot = false;
        let from = sv.core.clients[human]
            .as_ref()
            .unwrap()
            .link
            .netchan
            .reliable_sequence;
        let seq = sv.core.clients[human]
            .as_ref()
            .unwrap()
            .link
            .last_client_command
            + 1;
        assert!(sv.client_command(human, seq, "callvote typemap tdm mp_toujane".into()));
        frames(&mut sv, 2);
        let c = sv.core.clients[human].as_ref().unwrap();
        let sent: Vec<&str> = (from + 1..=c.link.netchan.reliable_sequence)
            .map(|s| c.link.netchan.reliable[s as usize & (MAX_RELIABLE_COMMANDS - 1)].as_str())
            .collect();
        assert!(
            sent.iter().any(|l| l.contains("GAME_CALLEDAVOTE")),
            "{sent:?}"
        );
        assert!(
            sent.iter().any(|l| l.contains("GAME_VOTEPASSED")),
            "{sent:?}"
        );
        // The pass loads tdm 3 s later; the bots keep their mark across it.
        frames(&mut sv, 80);
        assert_eq!(sv.game.cfg.gametype, "tdm");
        let level = sv.game.level.as_ref().unwrap();
        assert!(
            level.rt.host.clients[slots[1]]
                .roster
                .is_some_and(|r| r.bot)
        );
    }

    /// A stock `sd` level on mp_toujane, its script run 10 frames, and the
    /// stock `sd.gsc` text. Needs `COD2_DIR`.
    fn sd_level() -> Option<(Cod2Server, String)> {
        let fs = vcod_common::testing::cod2_fs()?;
        let text = vcod_common::testing::stock_file(&fs, "maps/mp/gametypes/sd.gsc");
        let now = std::time::Instant::now();
        let mut sv = Cod2Server::new(
            super::super::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "sd".into(),
                hostname: "sd".into(),
                max_clients: 4,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        for t in 1..=10 {
            sv.tick_frames(now + std::time::Duration::from_millis(50 * t), 1);
        }
        Some((sv, String::from_utf8_lossy(&text).into_owned()))
    }

    /// The whole seconds after the first `from` in a stock script, as ms.
    fn stock_seconds(text: &str, from: &str) -> i32 {
        let at = text
            .find(from)
            .unwrap_or_else(|| panic!("no `{from}` in sd.gsc"))
            + from.len();
        let n: String = text[at..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        n.parse::<i32>().expect("whole seconds") * 1000
    }

    /// The bots' S&D fuse is the running script's `level.bombtimer`, which
    /// stock `sd.gsc` sets from `scr_sd_bombtimer`, 60 unless set.
    #[test]
    #[ignore = "loads a CoD2 sd level, ~1 s; run with --ignored"]
    fn the_fuse_matches_the_stock_script() {
        let Some((sv, text)) = sd_level() else {
            return;
        };
        let stock = stock_seconds(&text, "setCvar(\"scr_sd_bombtimer\", \"");
        assert_eq!(BotWorld::bomb_fuse_ms(&sv), Some(stock));
    }

    /// The bots' S&D defuse hold is the running script's
    /// `level.defusetime`, as stock `sd.gsc` sets it.
    #[test]
    #[ignore = "loads a CoD2 sd level, ~1 s; run with --ignored"]
    fn the_defuse_time_matches_the_stock_script() {
        let Some((sv, text)) = sd_level() else {
            return;
        };
        let stock = stock_seconds(&text, "level.defusetime = ");
        assert_eq!(BotWorld::defuse_ms(&sv), Some(stock));
    }
}
