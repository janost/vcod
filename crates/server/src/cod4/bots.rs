//! The engine half of CoD4 bots (`crate::bots::cod4` holds what feeds the
//! brains), as `cod2/bots.rs` is CoD2's: a bot is a client with no address that
//! reads its reliable commands straight off the ring, answers them through
//! [`Cod4Server::client_command`] and moves by its cmds once a frame in
//! `SV_PreFrame`'s bot slot. The management pass is `server/bot_admin.rs` over
//! `engine/bots.rs`.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use vcod_cod4::assets::ui::Menu;
use vcod_cod4::net::clmsg::UserCmd as UserCmd4;
use vcod_cod4::scriptmenu::Layout;
use vcod_common::net::msg::UserCmd;
use vcod_common::net::protocol::CsRange;

use super::{Cod4Server, State};
use crate::bots::cod4::{self, Cod4Bots, Cod4Own};
use crate::bots::driver::{Body, BotDriver, BotWorld, CoverBody, Joining};
use crate::bots::{BotView, EnemyView, Noise, Respawn, yell};
use crate::engine::bots::{BotGame, read_reliable};
use crate::nav::{Follower, NavGraph};
use crate::server::bot_admin;
use crate::world::World;

/// Every one of the seven stats packets in.
const ALL_STATS: u8 = (1 << vcod_cod4::net::stats::STAT_PACKETS) - 1;

impl Cod4Server {
    /// The guard posts' builds for every anchor asked for, made again and
    /// timed: name, ms, instructions, traces, posts, digest
    /// (`bots::posts::build_times`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_post_build_times(&self) -> Vec<(String, f64, u64, u64, usize, u64)> {
        crate::bots::driver::post_build_times(self)
    }

    /// One bot on axis (else allies) that holds still: its cmds carry no move
    /// and no button, and the view its first one took, so a body put somewhere
    /// stands there as put. Its slot.
    #[cfg(any(test, feature = "testing"))]
    pub fn add_held_bot_for_test(&mut self, axis: bool) -> Option<usize> {
        use crate::botmgmt::Side;
        let side = if axis { Side::Axis } else { Side::Allies };
        let slot = self.add_bot(side, None)?;
        let bots = self.game.bots.as_mut()?;
        bots.own.held.insert(slot, None);
        bots.admin.manual = bots.admin.manual.max(bots.bots().len());
        Some(slot)
    }

    /// The collision world the bots trace in, once their first tick built it.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_collision(&self) -> Option<&vcod_common::collision::CollisionWorld> {
        self.game.bots.as_ref()?.world().map(|w| &w.collision)
    }

    /// A bot's view angles in degrees, as its playerstate holds them.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_bot_view(&self, slot: usize) -> Option<[f32; 3]> {
        self.game.bots.as_ref()?.bots().get(&slot)?;
        Some(self.game.level.as_ref()?.pm_state(slot)?.view_angles)
    }

    /// Whether the bot in `from` has a line to the client in `to` that its
    /// sight would aim along (`Cod4Bots::test_sight_line`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_sight_line(&self, from: usize, to: usize) -> bool {
        self.game
            .bots
            .as_ref()
            .is_some_and(|b| b.test_sight_line(from, to))
    }

    /// A client's eye and chest ([`Self::test_sight_line`]'s points).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_sight_pose(&self, slot: usize) -> Option<[[f32; 3]; 2]> {
        self.game.bots.as_ref()?.test_sight_pose(slot)
    }

    /// Whether the eye of the client in `slot` ([`Self::test_sight_pose`]) sees
    /// `point` (`Cod4Bots::test_line_to`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_line_to(&self, slot: usize, point: [f32; 3]) -> bool {
        (self.game.bots.as_ref()).is_some_and(|b| b.test_line_to(slot, point))
    }

    /// The `sd` round as the script holds it, `None` off `sd`
    /// (`Cod4Bots::test_sd_probe`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_sd_state(&mut self) -> Option<crate::bots::SdProbe> {
        let level = self.game.level.as_mut()?;
        let bots = self.game.bots.as_mut()?;
        let mut p = bots.test_sd_probe(level)?;
        p.retake_frags = bots.driver.test_retake_frags();
        Some(p)
    }

    /// `dom`, `koth` or `sab` as the script holds it, `None` on any other
    /// gametype (`Cod4Bots::test_obj_probe`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_obj_state(&mut self) -> Option<crate::bots::ObjProbe> {
        let level = self.game.level.as_mut()?;
        self.game.bots.as_ref()?.test_obj_probe(level)
    }

    /// The heard point of the step look the bot in `slot` holds
    /// (`Bot::test_step_look`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_step_look(&self, slot: usize) -> Option<[f32; 3]> {
        self.game.bots.as_ref()?.bots().get(&slot)?.test_step_look()
    }

    /// `slot` is a retaker whose side's retake go came
    /// (`BotDriver::test_retake_went`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_retake_went(&self, slot: usize) -> bool {
        (self.game.bots.as_ref()).is_some_and(|b| b.driver.test_retake_went(slot))
    }

    /// The last tick's steps an enemy bot hearing steps heard
    /// (`BotDriver::test_heard_steps`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_heard_steps(&mut self) -> Vec<(usize, [f32; 3])> {
        (self.game.bots.as_mut()).map_or_else(Vec::new, |b| b.driver.test_heard_steps())
    }

    /// How the loop took the routes walked ahead (`BotDriver::route_plans`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_route_plans(&self) -> [u32; 6] {
        (self.game.bots.as_ref()).map_or([0; 6], |b| b.driver.route_plans)
    }

    /// The bot's fight code aims at its target this tick.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_bot_aimed(&self, slot: usize) -> bool {
        self.game
            .bots
            .as_ref()
            .and_then(|b| b.bots().get(&slot))
            .is_some_and(|b| b.aimed())
    }

    pub fn bots_mut(&mut self) -> Option<&mut Cod4Bots> {
        self.game.bots.as_mut()
    }

    pub fn level(&self) -> Option<&crate::game::cod4::level::Cod4Level> {
        self.game.level.as_ref()
    }

    pub fn level_mut(&mut self) -> Option<&mut crate::game::cod4::level::Cod4Level> {
        self.game.level.as_mut()
    }

    /// The frame's bots, in `SV_PreFrame`'s bot slot: the admin, then the
    /// shared driver (`bots::driver::step`). A bot connected since enters the
    /// world first.
    pub(super) fn step_bots(&mut self) {
        {
            let _p = crate::tick_profile::phase("head/bots/admin");
            bot_admin::manage(self);
        }
        if self.game.bots.is_none() {
            return;
        }
        // A bot is never silent: it holds off `SV_CheckTimeouts`.
        let svs = self.core.sv_time_ms;
        for slot in self.bot_slots() {
            if let Some(c) = self.core.clients[slot]
                .as_mut()
                .filter(|c| c.state != State::Zombie)
            {
                c.link.last_packet_ms = svs;
            }
        }
        if self.game.level.is_none() {
            self.enter_bots();
            return;
        }
        let (id, map) = (self.game.server_id, self.game.cfg.map.clone());
        let level = self.game.level.as_ref().map_or(0, |l| l.level_time());
        let frame = self.frame_ms();
        let times = match self.game.bots.as_mut() {
            Some(b) => {
                b.on_level(id, &map);
                b.think_times(level, frame)
            }
            None => return,
        };
        for at in times {
            if let Some(b) = self.game.bots.as_mut() {
                b.own.think_at = Some(at);
            }
            match self.game.bots.as_ref().and_then(|b| b.graph().cloned()) {
                Some(g) => g.moving(|| crate::bots::driver::step(self)),
                None => crate::nav::cod4::moving(|| crate::bots::driver::step(self)),
            }
        }
        if let Some(b) = self.game.bots.as_mut() {
            b.own.think_at = None;
        }
    }

    pub(super) fn bot_slots(&self) -> Vec<usize> {
        (0..self.core.clients.len())
            .filter(|&s| self.core.clients[s].as_ref().is_some_and(|c| c.bot))
            .collect()
    }

    /// A bot connected since its last tick enters the world once the level has
    /// run `BOT_LOAD_MS`; every bot in it reads and acknowledges its reliable
    /// commands. A dropped bot's brain goes.
    fn enter_bots(&mut self) {
        let mut inbox: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        let loaded = match (self.game.level.as_ref(), self.game.bots.as_mut()) {
            (Some(level), Some(b)) => {
                let now = level.level_time();
                now - *b.own.level_start.get_or_insert(now) >= crate::bots::cod4::BOT_LOAD_MS
            }
            _ => true,
        };
        for slot in self.bot_slots() {
            let Some(c) = self.core.clients[slot].as_mut() else {
                continue;
            };
            if c.state == State::Zombie {
                if let Some(b) = self.game.bots.as_mut() {
                    b.remove(slot);
                }
                continue;
            }
            if c.state < State::Active {
                if !loaded {
                    continue;
                }
                c.state = State::Active;
                c.extra.stat_packets = ALL_STATS;
                if let Some(level) = self.game.level.as_mut() {
                    level.begin(slot);
                }
            }
            inbox.insert(slot, read_reliable(c));
        }
        if let Some(b) = self.game.bots.as_mut() {
            b.inbox(inbox);
        }
    }

    fn cod4_bots(&self) -> &Cod4Bots {
        self.game
            .bots
            .as_ref()
            .expect("the bots' driver runs with bots")
    }
}

/// The configstrings' menu block, from its first slot.
fn menu_names(configstrings: &[String]) -> &[String] {
    let (first, last) = vcod_cod4::net::wire::PROTOCOL_17.cs.bounds(CsRange::Menu);
    &configstrings[first..=last]
}

/// CoD4's game under the bots' driver (`bots::driver`), in CoD1's order;
/// its route leaves out what the driver's consts name, as CoD2's, and its
/// brains read the 1.7 playerstate and weapons (`bots::cod4`).
impl BotWorld for Cod4Server {
    type Frame = cod4::Cod4Frame;
    type Cmd = Vec<UserCmd4>;

    /// Off as on CoD2.
    const YIELDS: bool = false;
    const SPREADS: bool = true;
    /// Off: not measured here; `PARTS_MATES` plans round a still
    /// teammate.
    const SHUNS_BODIES: bool = false;
    /// On: a guard standing in a door held his teammates in a queue
    /// behind him. CoD2's is on too.
    const PARTS_MATES: bool = true;
    /// Off: not measured here.
    const PARTS_MATES_ALOFT: bool = false;
    /// On: on mp_cargoship's `koth` a guard held the radio zone from the
    /// top of the stair at (2844, -65, 336), 40 over the treads where his
    /// teammates queued, out of reach of [`Self::PARTS_MATES`] in three dimensions.
    const PARTS_MATES_FLAT: bool = true;
    /// On: on mp_bog's `sd` two guards at (4312, 338, -6) and (4239, 345,
    /// -6) held a teammate pressed in the gap between their boxes, the
    /// way round each one's nearest node running through it.
    const PARTS_MATES_BOX: bool = true;
    const PMOVE_PROBES: bool = false;
    /// On: 1.7's wire carries a move key's sign alone (`to_cmd4`).
    const WHOLE_KEYS: bool = cod4::RULES.whole_keys;
    /// Off: measured on CoD1 and UO only.
    const HOLDS_LADDER_HEADS: bool = false;
    /// On: 56 of mp_crash's mantle edges land past the off-path reach. CoD2's is on too.
    const LONG_MANTLES: bool = true;
    /// Off: not measured here.
    const FOOT_SLACK: bool = false;
    /// On: mp_crash's ledge at (745, 964, 174) is climbed facing the
    /// landing 16 units off its node, never facing the node.
    const MANTLE_AIMS: bool = true;
    /// On: on mp_crash a bot climbed onto a teammate standing on the ledge
    /// at (1403, 196, 188), was pushed off and climbed again for 140
    /// ticks.
    const MANTLE_YIELDS: bool = true;
    /// On: a plan's end short of a point no node reaches left bots walking
    /// at mp_bog's `sab` zone over its wall and round mp_bloc's `koth`
    /// radio stand outside its room.
    const GIVES_UP_GOALS: bool = true;
    /// 64: a plan goes round the runs of jump edges where `dom` and `koth`
    /// bots stalled jumping from rest at the foot.
    const JUMP_COST: f32 = 64.0;
    /// The bots' world is the clip map and the brush entities standing on
    /// the level's first frame (`Cod4Bots::nav_tick`).
    const STILL_WORLD: bool = true;
    /// 3: with two a flag, the takers lost their fights on the census
    /// maps' `dom` (kill share under 47%).
    const DOM_TAKERS: u8 = 3;
    /// Off: a cooking frag has no fuse left for a look all round.
    const FANS_AWAY: bool = false;
    const YELLS: &'static yell::Rows = &yell::COD4;

    fn driver(&self) -> &BotDriver {
        &self.cod4_bots().driver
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
        self.game.level.as_ref().map_or(0, |l| l.level_time())
    }

    fn server_id(&self) -> i32 {
        self.game.server_id
    }

    fn spawn_gametype(&self) -> (crate::nav::SpawnGame, String) {
        let gametype = self.game.cvars().get("g_gametype").to_string();
        (crate::nav::SpawnGame::Cod4, gametype)
    }

    fn world(&self) -> Option<&World> {
        self.cod4_bots().world()
    }

    fn connected(&self, slot: usize) -> bool {
        self.bot_connected(slot)
    }

    /// `sd.gsc`'s and `sab.gsc`'s `level.bombTimer`, dvar `bombtimer`
    /// (45 s stock).
    fn bomb_fuse_ms(&self) -> Option<i32> {
        self.game.level.as_ref()?.rt.level_ms("bombTimer")
    }

    /// `level.defuseTime`, dvar `defusetime` (5 s stock), which
    /// [`crate::bots::KeyBomb::defuse_ticks`] is made from.
    fn defuse_ms(&self) -> Option<i32> {
        self.game.level.as_ref()?.rt.level_ms("defuseTime")
    }

    /// The tick's top: the playerstates read, the hits scored since, then
    /// the gunfire, steps and plant sounds heard.
    fn take_noises(&mut self) -> Vec<Noise> {
        match (self.game.bots.as_mut(), self.game.level.as_mut()) {
            (Some(b), Some(level)) => {
                let plants = level.rt.take_objective_noises();
                b.refresh(level);
                b.read_hits(level);
                let mut noises = b.listen(level);
                noises.extend(b.driver.objective_noises(plants));
                noises
            }
            _ => Vec::new(),
        }
    }

    fn take_calls(&mut self) -> Vec<(usize, crate::game::builtins::sound::QuickCall, i32)> {
        (self.game.level.as_mut())
            .map_or_else(Vec::new, |l| std::mem::take(&mut l.rt.host.quick_calls))
    }

    /// The admin pass ran ahead of the driver (`step_bots`): here the bots
    /// enter and read their commands.
    fn manage(&mut self) {
        self.enter_bots();
    }

    fn idle(&mut self) {
        self.flush_game_commands();
    }

    fn nav_tick(&mut self) {
        let zones = self.game.zones4.clone();
        let (clip, entities) = match zones.as_deref() {
            Some(z) => (z.clip.as_ref(), z.map.entities.as_slice()),
            None => (None, &[][..]),
        };
        if let (Some(b), Some(level)) = (self.game.bots.as_mut(), self.game.level.as_ref()) {
            b.nav_tick(level, &self.game.cfg.map, clip, entities);
        }
    }

    fn teams(&mut self) -> Vec<i32> {
        let Some(level) = self.game.level.as_mut() else {
            return Vec::new();
        };
        (0..level.players.len())
            .map(|s| level.rt.client_team(s).wire())
            .collect()
    }

    /// 1.7's `kill` wants `sv_cheats`. Without it a player held in a crease goes through
    /// the team menu: spectator, whose stock `menuSpectator` suicides him, then his team
    /// again. A dry bot's `kill` goes out as it is and is refused.
    fn respawn(&mut self, slot: usize, team: i32, why: Respawn) -> Vec<String> {
        let cheats = crate::game::builtins::cvar::atoi(self.cvar("sv_cheats")) != 0;
        let menu = <super::Cod4Game as BotGame>::team_menu(self);
        let ps = self.game.level.as_ref().and_then(|l| l.pm_state(slot));
        match (menu, ps, self.game.bots.as_mut()) {
            (Some(_), Some(ps), Some(b)) if !cheats && why == Respawn::Stuck => {
                let side = match team {
                    crate::game::script::TEAM_ALLIES => crate::botmgmt::Side::Allies,
                    crate::game::script::TEAM_AXIS => crate::botmgmt::Side::Axis,
                    _ => crate::botmgmt::Side::None,
                };
                b.rejoin(slot, ps.origin, side.response());
                Vec::new()
            }
            _ => vec!["kill".into()],
        }
    }

    /// The team menu answers of the bots [`Self::respawn`] sends round by
    /// the spectators.
    fn take_orders(&mut self) -> Vec<(usize, String)> {
        let (sid, wait) = (self.game.server_id, self.menu_wait_ms());
        let (Some(b), Some(level)) = (self.game.bots.as_mut(), self.game.level.as_mut()) else {
            return Vec::new();
        };
        let due = b.take_rejoins(level, wait);
        if due.is_empty() {
            return Vec::new();
        }
        let Some(i) = <super::Cod4Game as BotGame>::team_menu(self) else {
            return Vec::new();
        };
        due.into_iter()
            .map(|(s, answer)| (s, format!("mr {sid} {i} {answer}")))
            .collect()
    }

    /// CoD4 begins a bot as it connects ([`Self::manage`]) and its commands
    /// were acknowledged as read.
    fn read_commands(
        &mut self,
        slot: usize,
        sid: i32,
        replies: &mut Vec<(usize, String)>,
    ) -> Joining {
        let menus = menu_names(&self.core.configstrings);
        if let Some(b) = self.game.bots.as_mut() {
            b.read_commands(slot, menus, sid, replies);
        }
        Joining::No
    }

    /// The stock objective scripts' state (`sd`, `sab`, `dom`, `koth`).
    fn frame(&mut self) -> cod4::Cod4Frame {
        let (Some(b), Some(level)) = (self.game.bots.as_mut(), self.game.level.as_mut()) else {
            return cod4::Cod4Frame::default();
        };
        b.frame(level)
    }

    fn feel(&mut self, slot: usize) {
        if let (Some(b), Some(level)) = (self.game.bots.as_mut(), self.game.level.as_ref()) {
            b.feel(level, slot);
        }
    }

    fn body(&self, slot: usize) -> Option<Body> {
        self.cod4_bots().body(self.game.level.as_ref()?, slot)
    }

    fn enemy(&self, slot: usize, teams: &[i32]) -> Option<EnemyView> {
        self.cod4_bots()
            .sight(self.game.level.as_ref()?, slot, teams)
    }

    fn view(&self, slot: usize, enemy: Option<EnemyView>) -> Option<BotView> {
        self.cod4_bots()
            .view(self.game.level.as_ref()?, slot, enemy)
    }

    /// CoD4's stock levels place none.
    fn health_packs(&mut self) -> Vec<[f32; 3]> {
        Vec::new()
    }

    fn hurt_of(&self, slot: usize) -> Option<crate::bots::Hurt> {
        self.cod4_bots().hit_on(self.game.level.as_ref()?, slot)
    }

    /// None: the rule costs CoD4's bots too much CPU.
    fn friend_in_line(
        &self,
        _: usize,
        _: [f32; 3],
        _: &[i32],
        _: Option<([f32; 3], i32)>,
    ) -> (bool, Option<[f32; 3]>) {
        (false, None)
    }

    fn cover_body(&self, slot: usize, threat: usize) -> Option<CoverBody> {
        self.cod4_bots().cover_body(slot, threat)
    }

    fn deal(
        &mut self,
        frame: cod4::Cod4Frame,
        teams: &[i32],
        _: &[usize],
        round: u32,
        views: &mut Vec<(usize, BotView)>,
    ) {
        if let Some(b) = self.game.bots.as_mut() {
            b.deal(frame, teams, round, views);
        }
    }

    fn routed(&mut self, slot: usize, follower: &Follower, g: &NavGraph) {
        if let Some(b) = self.game.bots.as_mut() {
            b.routed(slot, follower, g);
        }
    }

    /// A bot walking to a gun over the graph makes for the spot behind it
    /// (`bots::cod4`'s `gun`).
    fn pre_route(&mut self, slot: usize, view: &mut BotView, _: &[i32]) {
        view.post = self.game.bots.as_ref().and_then(|b| b.gun_post(slot));
    }

    /// The walk to a gun and the throw back (`bots::cod4`'s `gun`).
    fn pre_think(&mut self, slot: usize, view: &mut BotView, teams: &[i32]) {
        if let (Some(b), Some(level)) = (self.game.bots.as_mut(), self.game.level.as_ref()) {
            b.pre_think(level, slot, view, teams);
        }
    }

    fn cmd(&mut self, slot: usize, cmd: UserCmd, view: &BotView) -> Option<Vec<UserCmd4>> {
        let bots = self.game.bots.as_mut()?;
        let mut out = bots.cmd(slot, cmd, view)?;
        if let Some(view) = bots.own.held.get_mut(&slot) {
            for c in &mut out {
                let angles = *view.get_or_insert(c.angles);
                *c = UserCmd4 {
                    server_time: c.server_time,
                    weapon: c.weapon,
                    angles,
                    ..UserCmd4::default()
                };
            }
        }
        Some(out)
    }

    fn move_ps(&self, slot: usize) -> Option<vcod_common::pmove::PlayerState> {
        self.cod4_bots().move_ps(slot)
    }

    fn climbing(&self, slot: usize) -> bool {
        self.cod4_bots().climbing(slot)
    }

    /// Under the level's `bg_fallDamageMinHeight` and `MaxHeight`.
    fn fall_kills(&self, slot: usize) -> Option<f32> {
        let level = self.game.level.as_ref()?;
        let v = level.rt.client_vitals(slot);
        let h = vcod_common::pmove::FallHeights {
            min: level.rules.fall_damage_min_height,
            max: level.rules.fall_damage_max_height,
        };
        Some(crate::nav::fall_that_kills(v.health, v.max_health, h))
    }

    /// No vehicle parks on the level.
    fn blocked_nodes(&self, _: usize, _: &[i32]) -> std::sync::Arc<[u32]> {
        Default::default()
    }

    fn lob_probe(
        &self,
        slot: usize,
        weapon: u8,
        target: [f32; 3],
        teams: &[i32],
        traces: &mut u32,
    ) -> Option<[f32; 2]> {
        self.cod4_bots().lob_probe(
            self.game.level.as_ref()?,
            slot,
            weapon,
            target,
            teams,
            traces,
        )
    }

    fn bot_command(&mut self, slot: usize, text: String) {
        let Some(seq) = self.core.clients[slot]
            .as_ref()
            .map(|c| c.link.last_client_command + 1)
        else {
            return;
        };
        self.client_command(slot, seq, text, false);
    }

    /// Off the table `openMenu` precached into, as it looks menus up.
    fn menu_index(&self, name: &str) -> Option<usize> {
        let host = &self.game.level.as_ref()?.rt.host;
        crate::configstrings::script_menu_index(&host.configstrings, host.allocators.layout(), name)
    }

    fn menu_name(&self, i: usize) -> &str {
        self.game.level.as_ref().map_or("", |l| {
            let host = &l.rt.host;
            crate::configstrings::script_menu_name(&host.configstrings, host.allocators.layout(), i)
        })
    }

    /// Out of the zones a client loads, the last loaded first.
    fn read_menu(&self, name: &str) -> Vec<(String, Layout)> {
        let found = self.game.zones.iter().rev().find_map(|a| {
            let named = |m: &&Menu| {
                (m.window.name.as_deref()).is_some_and(|n| n.eq_ignore_ascii_case(name))
            };
            Some(Layout::of(a.menus.iter().find(named)?, a))
        });
        found.map(|m| (name.to_string(), m)).into_iter().collect()
    }

    fn client_cvar(&self, name: &str) -> Option<String> {
        self.game.level.as_ref()?.rt.cvars().to_clients(name)
    }

    fn client_stat(&self, slot: usize, index: i32) -> i32 {
        let stats = self.game.level.as_ref().and_then(|l| l.stats(slot));
        let index = u16::try_from(index).ok();
        (index.and_then(|i| stats?.get(i))).map_or(0, |v| v as i32)
    }

    /// None: CoD4's menus have no "Enemy down" row.
    fn killer(&self, _: usize) -> Option<usize> {
        None
    }

    /// 1.7's `wait 2` is 40 frames (cod4-gsc.md 4.1, cod4-server-frame.md 8).
    fn menu_wait_ms(&self) -> i32 {
        40 * self.frame_ms()
    }

    fn bot_packet(&mut self) {}

    /// Each cmd past the client's last runs through the level's
    /// `ClientThink`, as `SV_UserMove` runs a packet's.
    fn send_cmd(&mut self, slot: usize, cmds: Vec<UserCmd4>, _: bool) {
        for cmd in cmds {
            let Some(c) = self.core.clients[slot].as_mut() else {
                break;
            };
            if c.state != State::Active || cmd.server_time <= c.gamestate.last_cmd_time {
                continue;
            }
            c.gamestate.last_cmd_time = cmd.server_time;
            c.extra.command_time = cmd.server_time;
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

/// What CoD4's bot glue does its own way (`engine/bots.rs`).
impl BotGame for super::Cod4Game {
    type Own = Cod4Own;
    const TAG: &'static str = "cod4";

    fn bots(&self) -> Option<&Cod4Bots> {
        self.bots.as_ref()
    }

    fn bots_slot(&mut self) -> &mut Option<Cod4Bots> {
        &mut self.bots
    }

    fn level_running(&self) -> bool {
        self.level.is_some()
    }

    fn gametype(&self) -> &str {
        &self.cfg.gametype
    }

    /// With a fresh profile's stats: `Callback_PlayerConnect` kicks a client
    /// whose class stats read 0 (`_globallogic.gsc`), and a `fast_restart`
    /// hands the level the slot's own block.
    fn admit_bot(e: &mut Cod4Server, slot: usize, userinfo: &str) {
        e.admit(
            slot,
            SocketAddr::from(([0, 0, 0, 0], 0)),
            0,
            0,
            String::new(),
            userinfo,
        );
        if let Some(c) = e.core.clients[slot].as_mut() {
            c.bot = true;
            c.extra.stats = vcod_cod4::net::stats::Stats::fresh();
            c.extra.stat_packets = ALL_STATS;
        }
        if let Some(l) = e.game.level.as_mut() {
            l.mark_bot(slot);
        }
    }

    fn team_menu(e: &Cod4Server) -> Option<usize> {
        menu_names(&e.core.configstrings)
            .iter()
            .position(|m| m.starts_with("team_"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::GameModule;
    use crate::game::cod4::bot_feed::Cod4Objectives;
    use crate::game::cod4::level::Cod4Level;
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    use crate::rcon::Redirect;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    /// Its brush entities differ. A round restart under the same gametype keeps
    /// the world and its graph.
    #[test]
    fn cod4_bots_rebuild_their_world_for_another_gametype_on_the_map() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: "mp_crash".into(),
                gametype: "war".into(),
                hostname: "bots".into(),
                max_clients: 8,
            },
            5,
        );
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(&install)).unwrap();
        sv.add_peaceful_bots(1);
        let mut now = Instant::now();
        let mut run = |sv: &mut Cod4Server, frames: usize| {
            for _ in 0..frames {
                now += Duration::from_millis(50);
                super::super::Cod4Game::drain_console(sv);
                sv.tick_frames(now, 1);
                sv.take_outgoing();
            }
        };
        let world = |sv: &Cod4Server| sv.game.bots.as_ref().unwrap().world_rc();
        run(&mut sv, 20);
        let war = world(&sv).expect("no world built");
        sv.push_console("fast_restart");
        run(&mut sv, 20);
        let kept = world(&sv).expect("no world after the restart");
        assert!(Rc::ptr_eq(&kept, &war), "a round restart rebuilt the world");
        sv.push_console("g_gametype sd");
        sv.push_console("map_restart");
        run(&mut sv, 20);
        let sd = world(&sv).expect("no world after the change");
        assert!(!Rc::ptr_eq(&sd, &war), "the war world stayed under sd");
    }

    /// What a round meets: the clip map, then its static models (`cod4-collision.md` 3.4.1).
    #[test]
    fn a_man_behind_a_prop_that_stops_a_round_is_out_of_a_cod4_bots_sight() {
        use glam::Vec3;
        use vcod_common::clipmap::ClipTrace;
        use vcod_common::contents::cod4::MASK_SHOT;
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: "mp_crash".into(),
                gametype: "dm".into(),
                hostname: "bots".into(),
                max_clients: 8,
            },
            5,
        );
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(&install)).unwrap();
        let slots = sv.add_bots(2);
        let (bot, foe) = (slots[0], slots[1]);
        let bots = sv.game.bots.as_mut().unwrap();
        bots.bots_mut().values_mut().for_each(|b| b.eyes = false);
        bots.wait_for_graph();
        let mut now = Instant::now();
        let playing = |sv: &mut Cod4Server| {
            let level = sv.game.level.as_mut().unwrap();
            (slots.iter())
                .all(|&s| level.rt.client_field(s, "sessionstate").as_deref() == Some("playing"))
        };
        for _ in 0..400 {
            if playing(&mut sv) {
                break;
            }
            now += Duration::from_millis(50);
            super::super::Cod4Game::drain_console(&mut sv);
            sv.tick_frames(now, 1);
            sv.take_outgoing();
        }
        assert!(playing(&mut sv), "the bots never spawned");
        let g = sv.game.bots.as_ref().unwrap().graph().unwrap().clone();
        let clip = sv.game.zones4.clone().unwrap().clip.clone().unwrap();
        // Whether the world, then the props, leave a standing eye at `a` its line to one at `b`
        // and to the chest under it.
        let lines = |a: Vec3, b: Vec3| {
            let up = Vec3::Z * 60.0;
            let to = [b + up, crate::bots::chest(b.into(), 60.0).into()];
            let zero = Vec3::ZERO;
            let world = |t| clip.trace(a + up, t, zero, zero, MASK_SHOT).fraction >= 1.0;
            let prop = |t| {
                (clip.trace_static_models(a + up, t, MASK_SHOT, &mut ClipTrace::clear())).is_some()
            };
            (to.iter().all(|&t| world(t)))
                .then(|| (to.iter().any(|&t| prop(t)), to.iter().all(|&t| prop(t))))
        };
        let near = |p: Vec3, lo: f32, hi: f32| {
            (g.nodes.iter().copied()).filter(move |n| (lo..hi).contains(&n.distance(p)))
        };
        let (from, behind, beside) = (g.nodes.iter())
            .find_map(|&a| {
                near(a, 200.0, 500.0).find_map(|b| {
                    let hidden = lines(a, b) == Some((true, true));
                    let open = |c: &Vec3| lines(a, *c) == Some((false, false));
                    let beside = hidden.then(|| near(b, 30.0, 100.0).find(open))?;
                    Some((a, b, beside?))
                })
            })
            .expect("a prop to stand behind");
        let mut sees = |to: Vec3| {
            let yaw = (to - from).y.atan2((to - from).x).to_degrees();
            let level = sv.game.level.as_mut().unwrap();
            for (slot, at) in [(bot, from), (foe, to)] {
                let h = level.pm_state(slot).unwrap().view_height_current;
                let eye = at + Vec3::Z * (h - 1.0);
                level.set_view_pos(slot, eye.into(), [0.0, yaw, 0.0]);
            }
            sv.game.bots.as_mut().unwrap().refresh(level);
            sv.enemy(bot, &[0; 8]).map(|e| e.slot)
        };
        assert_eq!(
            sees(behind),
            None,
            "from {from} to {behind}, behind the prop"
        );
        assert_eq!(
            sees(beside),
            Some(foe),
            "from {from} to {beside}, beside it"
        );
    }

    /// They enter as a loading client would ([`crate::bots::cod4::BOT_LOAD_MS`]):
    /// `spawnPerFrameUpdate` has reached every spawn point by then.
    #[test]
    fn cod4_bots_spawn_clean_on_a_fresh_koth_level() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: "mp_crash".into(),
                gametype: "koth".into(),
                hostname: "bots".into(),
                max_clients: 8,
            },
            5,
        );
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(&install)).unwrap();
        let slots = sv.add_peaceful_bots(2);
        let mut now = Instant::now();
        let mut spawned = std::collections::BTreeSet::new();
        for _ in 0..200 {
            now += Duration::from_millis(50);
            super::super::Cod4Game::drain_console(&mut sv);
            sv.tick_frames(now, 1);
            sv.take_outgoing();
            let level = sv.game.level.as_mut().unwrap();
            for &s in &slots {
                if level.rt.client_field(s, "sessionstate").as_deref() == Some("playing") {
                    spawned.insert(s);
                }
            }
        }
        assert_eq!(spawned.len(), 2, "spawned {spawned:?}");
        let aborts = sv.game.level.as_mut().unwrap().rt.aborts();
        assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
    }

    /// A client playing mp_shipment's `war` allies beside two allied bots
    /// held where they stand, and what it hears of its side.
    struct Yard {
        sv: Cod4Server,
        p: super::super::test_harness::Probe,
        now: Instant,
        bots: [usize; 2],
        me: usize,
        /// The event entities in the newest snapshot.
        temps: std::collections::BTreeSet<u32>,
        /// Each `playSound` read since: the slot of the player nearest
        /// where it plays and the alias.
        heard: Vec<(usize, String)>,
    }

    impl Yard {
        /// All three playing; `None` without `COD4_DIR`.
        fn new() -> Option<Yard> {
            let install = vcod_cod4::testing::cod4_install()?;
            let mut sv = Cod4Server::new(
                super::super::Cod4Config {
                    map: "mp_shipment".into(),
                    gametype: "war".into(),
                    hostname: "bots".into(),
                    max_clients: 8,
                },
                5,
            );
            sv.set_cvar("sv_pure", "0");
            sv.load(Some(&install)).unwrap();
            sv.set_cvar("vc_bot_shoot", "0");
            let bots = [(); 2].map(|()| sv.add_bot(crate::botmgmt::Side::Allies, None).unwrap());
            assert_eq!(bots, [0, 1]);
            // As `addbot allies 2` keeps them: the admin's floor holds both
            // and its balance leaves them.
            let admin = &mut sv.game.bots.as_mut().unwrap().admin;
            admin.manual = 2;
            admin.pinned.extend(bots);
            let me = 2;
            let mut p = super::super::test_harness::Probe::new(
                "leader",
                me as u32,
                28993,
                0,
                &[
                    (1_000, "mr {sid} 8 allies"),
                    (2_500, "mr {sid} 15 assault_mp,0"),
                ],
            );
            p.replay_from = 0;
            p.natural_moves = true;
            let now = Instant::now();
            p.join(&mut sv, now);
            let mut y = Yard {
                sv,
                p,
                now,
                bots,
                me,
                temps: Default::default(),
                heard: Vec::new(),
            };
            while ![0, 1, me].iter().all(|&s| y.playing(s)) && y.sv.core.sv_time_ms < 60_000 {
                y.step();
            }
            assert!([0, 1, me].iter().all(|&s| y.playing(s)), "all three play");
            let own = &mut y.sv.game.bots.as_mut().unwrap().own;
            own.held.extend(bots.map(|b| (b, None)));
            for _ in 0..20 {
                y.step();
            }
            y.heard.clear();
            Some(y)
        }

        fn step(&mut self) {
            let pkt = self.p.packet(self.sv.core.sv_time_ms);
            self.sv.handle_packet(self.p.addr, &pkt, self.now);
            self.now += Duration::from_millis(self.sv.frame_ms() as u64);
            super::super::Cod4Game::drain_console(&mut self.sv);
            self.sv.tick_frames(self.now, 1);
            let svs = self.sv.core.sv_time_ms;
            for (to, pkt) in self.sv.take_outgoing() {
                if to == self.p.addr {
                    self.p.receive(svs, &pkt);
                    self.listen();
                }
            }
        }

        /// The `EV_SOUND_ALIAS` entities new in the newest snapshot, each
        /// alias by its configstring.
        fn listen(&mut self) {
            use vcod_cod4::net::delta::EntityState;
            const ET_EVENTS: u32 = 17;
            let cs = &vcod_cod4::net::wire::PROTOCOL_17.cs;
            let sounds = cs.bounds(CsRange::SoundAlias).0 as u32;
            let level = self.sv.game.level.as_ref().unwrap();
            let Some(s) = self.p.snapshots().last() else {
                return;
            };
            let events = || s.entities.iter().filter(|e| e.etype() >= ET_EVENTS);
            for e in events().filter(|e| !self.temps.contains(&e.number())) {
                let name = vcod_cod4::net::events::event_name(e.etype() - ET_EVENTS);
                if name != Some("EV_SOUND_ALIAS") {
                    continue;
                }
                let at = glam::Vec3::from(e.origin());
                let off = |s: &usize| {
                    let ps = level.pm_state(*s);
                    ps.map_or(f32::MAX, |ps| ps.origin.distance(at))
                };
                let slot = [0, 1, self.me]
                    .into_iter()
                    .min_by(|a, b| off(a).total_cmp(&off(b)));
                let parm = EntityState::table(e.etype())
                    .iter()
                    .find(|f| f.name == "eventParm")
                    .map_or(0, |f| e.0[f.word()]);
                let alias = self.p.configstring((sounds + parm) as u16);
                self.heard.push((slot.unwrap(), alias));
            }
            self.temps = events().map(EntityState::number).collect();
        }

        /// `bot` says "Yes sir", through the driver's gate.
        fn yell(&mut self, bot: usize) {
            let (now, sid) = (self.sv.now(), self.sv.server_id());
            let menu = self.sv.menu_index("quickresponses").unwrap();
            let gate = &mut self.sv.driver_mut().yells;
            let row = gate.pass(bot, TEAM_ALLIES, yell::Yell::Yes, &yell::COD4, now);
            let row = row.unwrap();
            self.sv.bot_command(bot, format!("mr {sid} {menu} {row}"));
        }

        /// `bot`'s brain asks for the way out of a crease.
        fn leave(&mut self, bot: usize) {
            for r in self.sv.respawn(bot, TEAM_ALLIES, Respawn::Stuck) {
                self.sv.bot_command(bot, r);
            }
        }

        /// Moves `slot`'s body: `f` over its playerstate.
        fn push(&mut self, slot: usize, f: impl FnOnce(&mut vcod_cod4::pmove::PlayerState)) {
            let level = self.sv.game.level.as_mut().unwrap();
            let mut ps = level.pm_state(slot).unwrap();
            f(&mut ps);
            ps.write_wire(&mut level.players[slot].as_mut().unwrap().ps);
        }

        /// Where `slot`'s body is and whether it stands on the ground.
        fn at(&self, slot: usize) -> (glam::Vec3, bool) {
            let ps = self.sv.game.level.as_ref().unwrap().pm_state(slot);
            ps.map(|ps| (ps.origin, ps.on_ground())).unwrap()
        }

        /// The teams `bot` is on over the next 10 s, each once in a row.
        fn teams(&mut self, bot: usize) -> Vec<i32> {
            let mut teams = vec![self.sv.teams()[bot]];
            let until = self.sv.now() + 10_000;
            while self.sv.now() < until {
                self.step();
                teams.push(self.sv.teams()[bot]);
            }
            teams.dedup();
            teams
        }

        fn playing(&self, slot: usize) -> bool {
            let ps = self.sv.game.level.as_ref().and_then(|l| l.pm_state(slot));
            ps.is_some_and(|ps| ps.pm_type == 0 && ps.pm_flags & vcod_cod4::pmove::pmf::FROZEN == 0)
        }

        /// Whether the client read the team chat line `text` (a localized
        /// string's name) from `slot`.
        fn told(&self, slot: usize, text: &str) -> bool {
            let name = &self.sv.game.bots.as_ref().unwrap().bots()[&slot].name;
            (self.p.server_commands().iter())
                .any(|c| c.starts_with("i ") && c.contains(name.as_str()) && c.contains(text))
        }
    }

    /// `quickcommands` row 1: the bots' pass reads the call
    /// `_quickmessages.gsc` plays on him.
    #[test]
    fn a_cod4_follow_me_draws_an_escort_and_a_yes_sir() {
        let Some(mut y) = Yard::new() else {
            return;
        };
        let menu = menu_names(&y.sv.core.configstrings)
            .iter()
            .position(|m| m == "quickcommands");
        let menu = menu.expect("the quickcommands menu");
        assert!(y.p.command(&format!("mr {{sid}} {menu} 1")));
        let escort = |y: &Yard| {
            let d = &y.sv.game.bots.as_ref().unwrap().driver;
            y.bots
                .iter()
                .find(|&&b| d.escorting(b) == Some(y.me))
                .copied()
        };
        let dealt = (0..40).find_map(|_| {
            y.step();
            escort(&y)
        });
        let dealt = dealt.expect("no bot escorts the player");
        for _ in 0..20 {
            y.step();
        }
        let said = [(y.me, "UK_mp_cmd_followme"), (dealt, "UK_mp_rsp_yessir")];
        assert_eq!(y.heard, said.map(|(s, a)| (s, a.to_string())));
        assert!(y.told(dealt, "QUICKMESSAGE_YES_SIR"), "no chat line");
    }

    /// Every row of [`yell::COD4`], and none is dropped.
    #[test]
    fn a_cod4_bots_yells_say_what_they_mean() {
        use yell::Yell::*;
        let Some(mut y) = Yard::new() else {
            return;
        };
        let lines = [
            (Advance, 1, "UK_mp_cmd_followme", "FOLLOW_ME"),
            (Advance, 2, "UK_mp_cmd_movein", "MOVE_IN"),
            (Spotted, 1, "UK_mp_stm_enemyspotted", "ENEMY_SPOTTED"),
            (Yes, 1, "UK_mp_rsp_yessir", "YES_SIR"),
        ];
        for k in [Advance, Spotted, Grenade, Down, Yes] {
            let known: Vec<u8> = (lines.iter()).filter(|l| l.0 == k).map(|l| l.1).collect();
            assert_eq!(yell::COD4.of(k), known, "{k:?}");
        }
        let bot = y.bots[0];
        for (k, row, alias, text) in lines {
            let menu = y.sv.menu_index(k.menu()).expect("a quick message menu");
            let sid = y.sv.server_id();
            y.heard.clear();
            y.sv.bot_command(bot, format!("mr {sid} {menu} {row}"));
            for _ in 0..45 {
                y.step();
            }
            assert_eq!(y.heard, [(bot, alias.to_string())], "{k:?} {row}");
            assert!(y.told(bot, &format!("QUICKMESSAGE_{text}")), "{k:?} {row}");
        }
    }

    /// `_quickmessages.gsc`'s `wait 2` holds the menu loop, which loses an
    /// answer sent into it. 40 frames, so 4 s at `sv_fps` 10.
    #[test]
    fn a_cod4_bot_that_yelled_still_answers_the_team_menu() {
        let Some(mut y) = Yard::new() else {
            return;
        };
        let bot = y.bots[0];
        let away = crate::game::script::TEAM_SPECTATOR;
        y.yell(bot);
        y.leave(bot);
        assert_eq!(y.teams(bot), [TEAM_ALLIES, away, TEAM_ALLIES]);
        assert!(y.playing(bot), "the bot never came back");
        y.sv.set_cvar("sv_fps", "10");
        y.step();
        y.yell(bot);
        for _ in 0..25 {
            y.step();
        }
        y.leave(bot);
        assert_eq!(y.teams(bot), [TEAM_ALLIES, away, TEAM_ALLIES], "sv_fps 10");
        assert!(y.playing(bot), "the bot never came back at sv_fps 10");
    }

    /// Its objective shot would wait for the sights.
    #[test]
    fn a_cod4_bot_whose_sights_a_script_bars_has_none() {
        let Some(mut y) = Yard::new() else {
            return;
        };
        let bot = y.bots[0];
        let has_ads = |y: &mut Yard| {
            let (bots, level) = (y.sv.game.bots.as_mut(), y.sv.game.level.as_ref());
            bots.unwrap().refresh(level.unwrap());
            y.sv.view(bot, None).unwrap().has_ads
        };
        assert!(has_ads(&mut y), "a rifle's");
        let rt = &mut y.sv.game.level.as_mut().unwrap().rt;
        rt.install_for_test("bar() { self allowADS(false); }");
        let me = rt.client_entity(bot).unwrap();
        rt.start_thread_for_test(me, "bar");
        y.step();
        y.step();
        assert!(!has_ads(&mut y), "barred");
    }

    /// Its way out waits behind the yell and is dropped: it keeps its life, or
    /// takes the plain respawn.
    #[test]
    fn a_cod4_bot_that_yelled_and_came_free_stays_on_its_team() {
        let Some(mut y) = Yard::new() else {
            return;
        };
        let [freed, died] = y.bots;
        y.yell(freed);
        y.leave(freed);
        y.step();
        y.push(freed, |ps| ps.origin.x += 16.0);
        assert_eq!(y.teams(freed), [TEAM_ALLIES], "it came free");
        y.yell(died);
        y.leave(died);
        // Dead for 2 s from half a second before the menu loop's wait ends,
        // in which the body slides less than `WEDGE_SLACK`.
        for _ in 0..30 {
            y.step();
        }
        y.sv.set_cvar("sv_cheats", "1");
        y.sv.bot_command(died, "kill".into());
        y.step();
        assert!(!y.playing(died));
        assert_eq!(y.teams(died), [TEAM_ALLIES], "it died");
        assert!(y.playing(died), "no respawn");
    }

    /// Its way out waits behind the yell through walks and jumps, and goes out
    /// as it comes down, where the graph reads the pit again.
    #[test]
    fn a_cod4_bot_that_yelled_and_jumped_in_a_pit_still_leaves() {
        let Some(mut y) = Yard::new() else {
            return;
        };
        let bot = y.bots[0];
        // Flat ground clear of the spawns, one of which would own the pit.
        y.push(bot, |ps| ps.origin.y += 192.0);
        for _ in 0..20 {
            y.step();
        }
        // Two nodes under the bot that reach none of the five of the fight.
        let at = y.at(bot).0;
        let far = |k: u32| at + glam::Vec3::new(2000.0 + 16.0 * k as f32, 0.0, 0.0);
        let nodes = [at, at + glam::Vec3::X * 16.0]
            .into_iter()
            .chain((0..5).map(far));
        let edges = vec![
            vec![1],
            vec![0],
            vec![3],
            vec![4],
            vec![5],
            vec![6],
            vec![2],
        ];
        let g = NavGraph::from_parts(nodes.collect(), edges);
        y.sv.driver_mut().swap_graph(std::sync::Arc::new(g));
        let stranded = |y: &Yard| {
            let b = y.sv.game.bots.as_ref().unwrap();
            b.stranded(y.at(bot).0.into())
        };
        assert!(stranded(&y), "no pit at {at}");
        y.yell(bot);
        y.leave(bot);
        y.step();
        y.push(bot, |ps| ps.origin.x += 8.0);
        for _ in 0..35 {
            y.step();
            assert!(stranded(&y) && y.at(bot).1, "off the pit's floor");
        }
        // Up through the end of the menu loop's wait, 40 ticks on.
        y.push(bot, |ps| ps.velocity.z = 300.0);
        let away = crate::game::script::TEAM_SPECTATOR;
        let mut aloft = 0;
        let left = (36..80).any(|tick| {
            let in_pit = stranded(&y);
            y.step();
            aloft += u32::from(tick > 41 && !in_pit);
            let gone = y.sv.teams()[bot] == away;
            assert!(in_pit || !gone, "left out of the pit's reach, {tick}");
            gone
        });
        assert!(aloft > 0, "never up past the end of the wait");
        // Its brain asks again only after 10 s in the pit.
        assert!(left, "the way out was dropped");
        assert_eq!(y.teams(bot), [away, TEAM_ALLIES]);
    }

    /// Once the menu loop reads its team answer again.
    #[test]
    fn a_cod4_bot_that_yelled_and_died_moves_when_its_menus_answer() {
        let Some(mut y) = Yard::new() else {
            return;
        };
        let bot = y.bots[0];
        y.sv.set_cvar("sv_cheats", "1");
        y.sv.game.bots.as_mut().unwrap().admin.pinned.clear();
        y.yell(bot);
        let mut moved = None;
        for tick in 0..100 {
            // Dead for 2 s, half of them inside the loop's own 2.
            if tick == 20 {
                y.sv.bot_command(bot, "kill".into());
            }
            y.step();
            let asked = y.sv.game.bots.as_ref().unwrap().bots()[&bot]
                .team()
                .to_string();
            let on = y.sv.teams()[bot];
            assert_eq!(asked == "axis", on == TEAM_AXIS, "tick {tick}: {asked}");
            if on == TEAM_AXIS {
                moved.get_or_insert(tick);
            }
        }
        let moved = moved.expect("three against none and no bot moved");
        assert!(
            (40..60).contains(&moved),
            "moved {moved} ticks after its yell"
        );
    }

    /// The flag keeps a bot out of `numVotingClients`, and no packet goes to
    /// its address.
    #[test]
    fn cod4_bots_stay_marked_across_restarts_and_map_changes() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: "mp_crash".into(),
                gametype: "war".into(),
                hostname: "bots".into(),
                max_clients: 8,
            },
            5,
        );
        sv.load(Some(&install)).unwrap();
        let slots = sv.add_peaceful_bots(2);
        let marked = |sv: &Cod4Server| {
            let clients = &sv.game.level.as_ref().unwrap().rt.host.clients;
            slots
                .iter()
                .all(|&s| clients[s].roster.is_some_and(|r| r.bot))
        };
        assert!(marked(&sv));
        sv.tick_frames(Instant::now(), 1);
        let id = sv.server_id();
        sv.map_restart(true, &mut Default::default()).unwrap();
        assert_eq!(sv.server_id(), id + 1);
        assert!(marked(&sv), "after fast_restart");
        sv.spawn_server("mp_crash", &mut Default::default())
            .unwrap();
        assert!(marked(&sv), "after the map change");
        sv.drop_client(slots[0], "EXE_PLAYERKICKED");
        let sent = sv.take_outgoing();
        let to: Vec<_> = sent.iter().filter(|(to, _)| to.port() == 0).collect();
        assert!(to.is_empty(), "{to:?}");
    }

    /// Four shooting bots on `war` for 100 s, then `map mp_crash` loads the
    /// level again and they come back through its menus.
    #[test]
    #[ignore = "a 100 s match and a map change, ~15 s"]
    fn cod4_bots_join_roam_mantle_fight_and_rejoin_on_mp_crash() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: "mp_crash".into(),
                gametype: "war".into(),
                hostname: "bots".into(),
                max_clients: 8,
            },
            5,
        );
        sv.load(Some(&install)).unwrap();
        let slots = sv.add_bots(4);
        assert_eq!(slots.len(), 4);
        sv.game.bots.as_mut().unwrap().wait_for_graph();
        let mut now = Instant::now();
        let mut spawned = std::collections::BTreeSet::new();
        let mut mantled = false;
        let mut run =
            |sv: &mut Cod4Server, ticks: usize, spawned: &mut std::collections::BTreeSet<usize>| {
                for _ in 0..ticks {
                    now += Duration::from_millis(50);
                    super::super::Cod4Game::drain_console(sv);
                    sv.tick_frames(now, 1);
                    sv.take_outgoing();
                    let level = sv.game.level.as_mut().unwrap();
                    for &s in &slots {
                        if level.rt.client_field(s, "sessionstate").as_deref() == Some("playing") {
                            spawned.insert(s);
                        }
                        mantled |= level
                            .pm_state(s)
                            .is_some_and(|ps| ps.pm_flags & vcod_cod4::pmove::pmf::MANTLE != 0);
                    }
                }
            };
        run(&mut sv, 2000, &mut spawned);
        assert_eq!(spawned.len(), 4, "spawned {spawned:?}");
        let g = sv.game.bots.as_ref().unwrap().graph().unwrap();
        assert!(
            g.len() > 1000 && !g.edges_where(|k| k.mantle).next().is_none(),
            "{} nodes",
            g.len()
        );
        let level = sv.game.level.as_ref().unwrap();
        let kills = level
            .rt
            .script_log()
            .iter()
            .filter(|l| {
                let f: Vec<&str> = l.trim_end().split(';').collect();
                f[0] == "K" && f.len() >= 13 && f[6] != "-1" && f[6] != f[2]
            })
            .count();
        assert!(kills > 0, "no kill");
        // The new level reopens the menus to every client it connects.
        sv.exec("map mp_crash", &mut Redirect::default());
        let mut again = std::collections::BTreeSet::new();
        run(&mut sv, 400, &mut again);
        assert_eq!(again.len(), 4, "spawned again {again:?}");
        assert!(mantled, "no bot mantled");
    }

    /// `bots` non-shooting bots on `map` under `gametype` for up to `ticks`
    /// ticks, `done` asked of the objectives and the level each tick: the
    /// tick it held, or `None`. Needs `COD4_DIR`.
    fn objective_run(
        map: &str,
        gametype: &str,
        bots: usize,
        ticks: usize,
        mut done: impl FnMut(&Cod4Objectives, &Cod4Level) -> bool,
    ) -> Option<Option<usize>> {
        let install = vcod_cod4::testing::cod4_install()?;
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: map.into(),
                gametype: gametype.into(),
                hostname: "bots".into(),
                max_clients: 8,
            },
            3,
        );
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(&install)).unwrap();
        sv.add_peaceful_bots(bots);
        sv.game.bots.as_mut().unwrap().wait_for_graph();
        let mut now = Instant::now();
        for tick in 0..ticks {
            now += Duration::from_millis(50);
            super::super::Cod4Game::drain_console(&mut sv);
            sv.tick_frames(now, 1);
            sv.take_outgoing();
            let level = sv.game.level.as_mut().unwrap();
            if level.objectives().is_some_and(|o| done(&o, level)) {
                return Some(Some(tick));
            }
        }
        Some(None)
    }

    /// No straight walk reaches the spot behind the gun; the team has seen an
    /// enemy down its lane.
    #[test]
    fn cod4_bot_walks_upstairs_to_backlots_saw() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: "mp_backlot".into(),
                gametype: "war".into(),
                hostname: "bots".into(),
                max_clients: 8,
            },
            3,
        );
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(&install)).unwrap();
        let slot = sv.add_peaceful_bots(1)[0];
        sv.game.bots.as_mut().unwrap().wait_for_graph();
        let gun = (sv.game.level.as_mut().unwrap().gun_list())
            .into_iter()
            .find(|g| (g.origin.x + 720.0).abs() < 8.0 && (g.origin.y - 68.0).abs() < 8.0)
            .expect("mp_backlot's crouch SAW")
            .id;
        let mut now = Instant::now();
        let mut placed = None;
        let mut manned = None;
        let (mut frozen, mut looks) = (0, None);
        for tick in 0..1600 {
            now += Duration::from_millis(50);
            super::super::Cod4Game::drain_console(&mut sv);
            sv.tick_frames(now, 1);
            sv.take_outgoing();
            let level = sv.game.level.as_mut().unwrap();
            // In play past the prematch, which freezes the body.
            let free = level.rt.client_field(slot, "sessionstate").as_deref() == Some("playing")
                && level
                    .pm_state(slot)
                    .is_some_and(|ps| ps.pm_flags & vcod_cod4::pmove::pmf::FROZEN == 0);
            if let Some(ps) =
                (level.pm_state(slot)).filter(|ps| ps.pm_flags & vcod_cod4::pmove::pmf::FROZEN != 0)
            {
                frozen += 1;
                let yaw = ps.view_angles[1];
                assert_eq!(*looks.get_or_insert(yaw), yaw, "frozen, tick {tick}");
            }
            if free && placed.is_none() {
                // The ground floor's eye under the gun, 228 across from
                // the spot and 189 under it.
                level.set_view_pos(slot, [-728.0, 292.0, 129.0], [0.0; 3]);
                placed = Some(tick);
            }
            let level_ms = level.rt.host.level_time_ms;
            if placed.is_some()
                && let Some(b) = sv.game.bots.as_mut()
            {
                b.mark_lane_for_test(gun, TEAM_ALLIES, level_ms);
                b.mark_lane_for_test(gun, TEAM_AXIS, level_ms);
                if b.gun_counts().0 > 0 {
                    manned = Some(tick);
                    break;
                }
            }
        }
        assert!(frozen > 100, "{frozen} ticks of prematch");
        let placed = placed.expect("the bot spawned");
        let manned = manned.expect("the bot manned the gun");
        // About 2 s up the stairs and round: well inside the walk's limit.
        assert!(manned - placed < 300, "manned {} ticks on", manned - placed);
    }

    /// Come up onto the top at this pace, a run off it flies past the ledge 51 under it, down to
    /// the street.
    #[test]
    fn cod4_bot_backs_down_a_drop_its_graph_backed_down() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: "mp_backlot".into(),
                gametype: "war".into(),
                hostname: "bots".into(),
                max_clients: 8,
            },
            3,
        );
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(&install)).unwrap();
        let slot = sv.add_peaceful_bots(1)[0];
        sv.game.bots.as_mut().unwrap().wait_for_graph();
        let top = glam::Vec3::new(317.2, -230.4, 236.125);
        let pace = glam::Vec3::new(88.0, 46.0, 0.0);
        let ledge = glam::Vec3::new(320.5, -184.1, 184.7);
        let mut now = Instant::now();
        let mut placed = None;
        for tick in 0..1200 {
            now += Duration::from_millis(50);
            super::super::Cod4Game::drain_console(&mut sv);
            sv.tick_frames(now, 1);
            sv.take_outgoing();
            let level = sv.game.level.as_mut().unwrap();
            let playing = level.rt.client_field(slot, "sessionstate").as_deref() == Some("playing");
            let Some(mut ps) = level.pm_state(slot) else {
                continue;
            };
            let free = playing && ps.pm_flags & vcod_cod4::pmove::pmf::FROZEN == 0;
            match placed {
                None if free => {
                    ps.origin = top;
                    ps.velocity = pace;
                    ps.write_wire(&mut level.players[slot].as_mut().unwrap().ps);
                    let bots = sv.game.bots.as_mut().unwrap().bots_mut();
                    (bots.get_mut(&slot).unwrap()).force_goal(Some(ledge.into()));
                    placed = Some(tick);
                }
                Some(at) if tick > at + 1 => {
                    assert!(
                        ps.origin.z > ledge.z - 39.0,
                        "past the ledge: {}",
                        ps.origin
                    );
                    if ps.on_ground() && ps.origin.distance(ledge) < 24.0 {
                        break;
                    }
                    assert!(tick < at + 200, "never on the ledge: {}", ps.origin);
                }
                _ => {}
            }
        }
        assert!(placed.is_some(), "the bot spawned");
    }

    /// The crease holds a body under every key, on retail 1.7 too.
    #[test]
    fn cod4_bot_held_in_a_crease_respawns_without_cheats() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: "mp_strike".into(),
                gametype: "war".into(),
                hostname: "bots".into(),
                max_clients: 8,
            },
            3,
        );
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(&install)).unwrap();
        assert_eq!(sv.cvar("sv_cheats"), "0");
        let slot = sv.add_peaceful_bots(1)[0];
        sv.game.bots.as_mut().unwrap().wait_for_graph();
        let crease = glam::Vec3::new(-1763.0786, -905.7203, 22.0177);
        let mut now = Instant::now();
        let mut placed = None;
        let mut out = None;
        let mut team = 0;
        for tick in 0..1200 {
            now += Duration::from_millis(50);
            super::super::Cod4Game::drain_console(&mut sv);
            sv.tick_frames(now, 1);
            sv.take_outgoing();
            let level = sv.game.level.as_mut().unwrap();
            let playing = level.rt.client_field(slot, "sessionstate").as_deref() == Some("playing");
            let Some(mut ps) = level.pm_state(slot) else {
                continue;
            };
            let free = playing && ps.pm_flags & vcod_cod4::pmove::pmf::FROZEN == 0;
            if free && placed.is_none() {
                level.set_view_pos(slot, crease.into(), [0.0; 3]);
                ps = level.pm_state(slot).unwrap();
                ps.origin = crease;
                ps.velocity = glam::Vec3::ZERO;
                ps.write_wire(&mut level.players[slot].as_mut().unwrap().ps);
                placed = Some(tick);
                team = level.rt.client_team(slot).wire();
            } else if placed.is_some() && playing && ps.origin.distance(crease) > 64.0 {
                out = Some((tick, level.rt.client_team(slot).wire()));
                break;
            }
        }
        let placed = placed.expect("the bot spawned");
        let (out, after) = out.expect("the bot stayed in the crease");
        // The brain's wedge wait is 100 ticks, then a respawn.
        assert!(out - placed < 300, "out {} ticks on", out - placed);
        assert_eq!(after, team, "the bot came back on another team");
    }

    /// No move key frees the body, on retail as on ours: only a jump into the
    /// climb pmove offers there.
    #[test]
    fn cod4_bot_held_by_citystreets_curb_climbs_out() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: "mp_citystreets".into(),
                gametype: "war".into(),
                hostname: "bots".into(),
                max_clients: 8,
            },
            3,
        );
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(&install)).unwrap();
        let slot = sv.add_peaceful_bots(1)[0];
        sv.game.bots.as_mut().unwrap().wait_for_graph();
        let pin = glam::Vec3::new(4735.39, 612.6255, -3.6305838);
        let mut now = Instant::now();
        let mut placed = None;
        let mut out = None;
        for tick in 0..1200 {
            now += Duration::from_millis(50);
            super::super::Cod4Game::drain_console(&mut sv);
            sv.tick_frames(now, 1);
            sv.take_outgoing();
            let level = sv.game.level.as_mut().unwrap();
            let playing = level.rt.client_field(slot, "sessionstate").as_deref() == Some("playing");
            let Some(mut ps) = level.pm_state(slot) else {
                continue;
            };
            let free = playing && ps.pm_flags & vcod_cod4::pmove::pmf::FROZEN == 0;
            if free && placed.is_none() {
                level.set_view_pos(slot, pin.into(), [0.0; 3]);
                ps = level.pm_state(slot).unwrap();
                ps.origin = pin;
                ps.velocity = glam::Vec3::ZERO;
                ps.write_wire(&mut level.players[slot].as_mut().unwrap().ps);
                placed = Some(tick);
            } else if placed.is_some() && playing && ps.origin.distance(pin) > 16.0 {
                out = Some(tick);
                break;
            }
        }
        let placed = placed.expect("the bot spawned");
        let out = out.expect("the bot stayed at the curb");
        eprintln!("out {} ticks on", out - placed);
        assert!(out - placed < 300, "out {} ticks on", out - placed);
    }

    /// Neither shoots.
    #[test]
    fn cod4_bots_take_plant_and_defuse_the_sd_bomb() {
        let mut planted = false;
        let Some(t) = objective_run("mp_crash", "sd", 2, 4000, |o, _| {
            let Cod4Objectives::Bomb(g) = o else {
                return false;
            };
            planted |= g.planted.is_some();
            planted && g.planted.is_none() && !g.exploded
        }) else {
            return;
        };
        assert!(t.is_some(), "planted {planted}");
    }

    #[test]
    fn cod4_bots_take_plant_and_defuse_the_sab_bomb() {
        let mut planted = false;
        let Some(t) = objective_run("mp_crash", "sab", 2, 4000, |o, _| {
            let Cod4Objectives::Bomb(g) = o else {
                return false;
            };
            planted |= g.planted.is_some();
            planted && g.planted.is_none() && !g.exploded
        }) else {
            return;
        };
        assert!(t.is_some(), "planted {planted}");
    }

    /// `PMF_SPRINTING`, the key worked by `bots::cod4::sprint_key`.
    #[test]
    fn cod4_bots_sprint_to_dom_flags_and_capture_them() {
        let mut sprinted = false;
        let Some(t) = objective_run("mp_crash", "dom", 2, 2000, |o, level| {
            sprinted |= (0..2)
                .filter_map(|s| level.pm_state(s))
                .any(|ps| ps.pm_flags & vcod_cod4::pmove::pmf::SPRINTING != 0);
            let Cod4Objectives::Zones(z) = o else {
                return false;
            };
            [TEAM_AXIS, TEAM_ALLIES]
                .iter()
                .all(|t| z.iter().any(|f| f.team == *t))
        }) else {
            return;
        };
        assert!(t.is_some());
        assert!(sprinted, "no bot sprinted");
    }

    /// Its stand is on the floor inside the trigger, not the stair under it
    /// whose head only reaches in.
    #[test]
    fn cod4_bots_capture_the_koth_radio_on_mp_crash() {
        let Some(t) = objective_run("mp_crash", "koth", 1, 4000, |o, _| {
            let Cod4Objectives::Zones(z) = o else {
                return false;
            };
            z.iter().any(|r| r.live && r.team != 0)
        }) else {
            return;
        };
        assert!(t.is_some());
    }

    /// `Player_GetUseList`'s item arm. Each gun keeps its camo: the item sends
    /// `weapon + 128 * model` (cod4-client-view.md 4.7).
    #[test]
    fn cod4_use_key_swaps_a_held_gun_for_a_dropped_one() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: "mp_crash".into(),
                gametype: "war".into(),
                hostname: "bots".into(),
                max_clients: 8,
            },
            3,
        );
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(&install)).unwrap();
        let slots = sv.add_peaceful_bots(2);
        sv.game.bots.as_mut().unwrap().wait_for_graph();
        let (taker, dropper) = (slots[0], slots[1]);
        let mut now = Instant::now();
        let mut tick = |sv: &mut Cod4Server| {
            now += Duration::from_millis(50);
            super::super::Cod4Game::drain_console(sv);
            sv.tick_frames(now, 1);
            sv.take_outgoing();
        };
        let playing = |sv: &mut Cod4Server, s: usize| {
            let level = sv.game.level.as_mut().unwrap();
            level.rt.client_field(s, "sessionstate").as_deref() == Some("playing")
        };
        for _ in 0..1500 {
            tick(&mut sv);
            if playing(&mut sv, taker) && playing(&mut sv, dropper) {
                break;
            }
        }
        // The taker is driven by hand from here on.
        sv.game.bots.as_mut().unwrap().remove(taker);
        for _ in 0..40 {
            tick(&mut sv);
        }
        let level = sv.game.level.as_mut().unwrap();
        let clients = &mut level.rt.host.cod4_mut().clients;
        for (s, camo) in [(dropper, 3), (taker, 2)] {
            let l = &mut clients[s].loadout;
            l.weapon_models[l.weapon] = camo;
        }
        level
            .start_player_script(
                dropper,
                "maps/mp/gametypes/_weapons",
                "dropweaponfordeath",
                &["x"],
            )
            .unwrap();
        for _ in 0..60 {
            tick(&mut sv);
        }
        let level = sv.game.level.as_mut().unwrap();
        let item = level
            .rt
            .host
            .cod4()
            .items
            .iter()
            .find(|i| i.resting())
            .cloned();
        let item = item.expect("a dropped weapon at rest");
        assert_eq!(item.model, 3);
        let index = level
            .item_entities()
            .iter()
            .find(|e| e.0[0] == item.id.0)
            .map(|e| {
                let f = vcod_cod4::net::delta::EntityState::table(3)
                    .iter()
                    .find(|f| f.name == "index")
                    .unwrap();
                e.0[f.word()]
            });
        assert_eq!(index, Some(item.weapon + 3 * 128));
        let ps = level.pm_state(taker).unwrap();
        assert!(!ps.has_weapon(item.weapon));
        let held = ps.weapon;
        // Over the item, looking down at it from 40 units off.
        let at = [item.base.x - 40.0, item.base.y, item.base.z + 60.0];
        level.set_view_pos(taker, at, [56.0, 0.0, 0.0]);
        // The press takes the hint the last end frame set (cod4-gsc.md 9.2).
        for _ in 0..2 {
            tick(&mut sv);
        }
        for _ in 0..10 {
            let level = sv.game.level.as_mut().unwrap();
            let ps = level.pm_state(taker).unwrap();
            let short = |a: f32, d: f32| {
                (crate::nav::cod4::cmd_angle(f64::from(a) - f64::from(d)) & 0xffff) as u16
            };
            let cmd = vcod_cod4::net::clmsg::UserCmd {
                server_time: level.level_time() + 50,
                buttons: 0x8,
                angles: [
                    short(56.0, ps.delta_angles[0]),
                    short(0.0, ps.delta_angles[1]),
                    0,
                ],
                weapon: ps.weapon as u8,
                offhand: ps.off_hand_index as u8,
                ..Default::default()
            };
            level.client_think(taker, &cmd);
            tick(&mut sv);
        }
        let level = sv.game.level.as_mut().unwrap();
        let ps = level.pm_state(taker).unwrap();
        assert!(ps.has_weapon(item.weapon), "took {}", item.weapon);
        let c4 = level.rt.host.cod4();
        assert_eq!(
            c4.clients[taker].loadout.weapon_models[item.weapon as usize],
            3
        );
        let items = &c4.items;
        assert!(items.iter().all(|i| i.id != item.id), "the item is gone");
        assert!(
            items
                .iter()
                .any(|i| i.weapon == held && i.model == 2 && i.owner == taker as u32),
            "handed {held} over on its camo: {items:?}"
        );
        assert!(!ps.has_weapon(held));
    }

    /// A stock `sd` level on mp_crash, its script run 10 frames, and the
    /// zones' `sd.gsc` text. Needs `COD4_DIR`.
    fn sd_level() -> Option<(Cod4Server, String)> {
        let install = vcod_cod4::testing::cod4_install()?;
        let mut sv = Cod4Server::new(
            super::super::Cod4Config {
                map: "mp_crash".into(),
                gametype: "sd".into(),
                hostname: "sd".into(),
                max_clients: 4,
            },
            3,
        );
        sv.set_cvar("sv_pure", "0");
        sv.load(Some(&install)).unwrap();
        let mut now = Instant::now();
        for _ in 0..10 {
            now += Duration::from_millis(50);
            super::super::Cod4Game::drain_console(&mut sv);
            sv.tick_frames(now, 1);
            sv.take_outgoing();
        }
        let text = (sv.game.zones.iter().rev())
            .find_map(|z| {
                (z.raw_files.iter())
                    .find(|r| r.name.eq_ignore_ascii_case("maps/mp/gametypes/sd.gsc"))
            })
            .map(|r| vcod_common::text::latin1(&r.data))
            .expect("the zones' sd.gsc");
        Some((sv, text))
    }

    /// The default of `dvarFloatValue( "<dvar>", N, ...)` in a stock
    /// script, whole seconds as ms.
    fn stock_default_ms(text: &str, dvar: &str) -> i32 {
        let from = format!("dvarFloatValue( \"{dvar}\", ");
        let at = text
            .find(&from)
            .unwrap_or_else(|| panic!("no `{from}` in sd.gsc"))
            + from.len();
        let n: String = text[at..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        n.parse::<i32>().expect("whole seconds") * 1000
    }

    /// `level.bombTimer`, off dvar `bombtimer`, 45 unless set.
    #[test]
    #[ignore = "loads a CoD4 sd level, ~2 s; run with --ignored"]
    fn the_fuse_matches_the_stock_script() {
        let Some((sv, text)) = sd_level() else {
            return;
        };
        let stock = stock_default_ms(&text, "bombtimer");
        assert_eq!(BotWorld::bomb_fuse_ms(&sv), Some(stock));
    }

    /// `level.defuseTime`, dvar `defusetime`, 5 unless set.
    #[test]
    #[ignore = "loads a CoD4 sd level, ~2 s; run with --ignored"]
    fn the_defuse_time_matches_the_stock_script() {
        let Some((sv, text)) = sd_level() else {
            return;
        };
        let stock = stock_default_ms(&text, "defusetime");
        assert_eq!(BotWorld::defuse_ms(&sv), Some(stock));
    }
}
