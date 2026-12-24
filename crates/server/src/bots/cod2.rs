//! CoD2 bots: vcod's CoD1 brain ([`Bot`]) and graph ([`crate::nav`])
//! driving clients of a [`Cod2Level`] (docs/bots.md, "CoD2").
//!
//! The graph floods the CoD2 collision world (`ClipMap` through the
//! shared [`vcod_common::collision::WorldClip`] hook, its ladder brushes
//! too) with walks under 1.5's movement rules, which CoD2's pmove starts
//! from (cod2-movement.md), and adds the mantles CoD2's own pmove climbs
//! ([`mantle_probe`], `Edge::mantle`). The brain reads a [`BotView`]
//! filled from the CoD2 playerstate, weapon state and weapon table, and
//! its CoD1 usercmd is rewritten into CoD2's button bits ([`to_cmd2`], the
//! frag throw onto the offhand key by [`offhand_cmd`]) and run through
//! the level's own `ClientThink`, so the body moves by CoD2's pmove. The
//! stock menus are answered as a client would: `serverinfo_<gametype>`
//! with `close`, the team menu with the bot's team, the weapon menu off
//! [`WEAPON_MENUS_COD2`]. The `sd`, `ctf` and `hq` objectives are read off
//! the stock scripts (`game/cod2_objectives.rs`) into CoD1's views.
//!
//! The tick is the shared driver's (`bots::driver::step`, through
//! `Cod2Server`'s `BotWorld`): this file holds what CoD2 reads and sends
//! there, in CoD1's order; its route goes without what the trait's consts
//! name (no `YIELDS`, no `PMOVE_PROBES`), though it parts teammates
//! (`PARTS_MATES`).
//!
//! The CoD1 brain's fights are fed as the CoD1 driver feeds them: the hit
//! felt ([`BotView::hurt`], its direction off the playerstate's
//! `damageEvent`, `damageYaw` and `damagePitch`), the gunfire and blasts
//! heard, the cover spot and its leans, and the retreat's cover. Smoke is
//! the driver's own ([`SmokeThrow`]): a bot with a smoke grenade throws it
//! on the line to the enemy when it heads for a plant or defuse, covers a
//! planter or starts a retreat, and a cloud blocks every bot's sight for
//! its life.
//!
//! In `dm` and `tdm` a bot mans a mounted gun with an enemy in its arc
//! ([`gun`], cod2-turrets.md 17).

mod fetch;
mod gun;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use glam::Vec3;
use vcod_cod2::net::UserCmd2;
use vcod_cod2::pmove::{button, pm_type, pmf};
use vcod_common::net::msg::UserCmd;

use super::bridge::eye;
use super::game_bots::{GameBots, OwnBots};
use super::{Bot, BotView, EnemyView, WeaponMenu};
use crate::game::cod2::Cod2Level;
use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
use crate::nav::{NavGraph, NavJob};

/// The movement rules the graph's walks run under: CoD2's movement is
/// 1.5's plus the mantle, the inertia clamp and the jump cap
/// (cod2-movement.md, opening). Walked under CoD2's own pmove instead
/// ([`Cod2Walk`]), the graph changed by under 1% and its bots stalled more, so the walks stay on these.
pub const GRAPH_RULES: vcod_common::pmove::MoveRules = vcod_common::pmove::MoveRules::V1_5;

/// Whether the graph is built for bots that read a leap's lip: CoD2's
/// route has no pmove probes (`BotWorld::PMOVE_PROBES`), so a bot on a
/// leap never jumped and paced mp_decoy's pit at (8650, -12570, -530);
/// its leaps are kept only as plain jumps (`NavGraph::build_opts`), as CoD4's are.
pub const LIP: bool = false;

/// The nav walks' bodies under CoD2's pmove ([`crate::nav::WalkStep`]): each
/// walk's CoD1 body is the read of a CoD2 body stepped as `ClientThink`
/// steps a bot's, its cmd through [`to_cmd2`], over the level's `rules`.
/// Measured and left off: [`Cod2Bots::nav_tick`] hands
/// the build none.
pub struct Cod2Walk {
    rules: vcod_cod2::pmove::Rules,
    key: String,
}

impl Cod2Walk {
    pub fn new(rules: vcod_cod2::pmove::Rules) -> Cod2Walk {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{rules:?}").hash(&mut h);
        Cod2Walk {
            rules,
            key: format!("cod2 {:016x}", h.finish()),
        }
    }
}

impl crate::nav::WalkStep for Cod2Walk {
    fn step(
        &self,
        ps: &mut vcod_common::pmove::PlayerState,
        delta: &mut [i32; 3],
        carry: &mut crate::nav::WalkCarry,
        from_ms: i32,
        cmd: &UserCmd,
        world: &vcod_common::collision::CollisionWorld,
        weapons: &[Option<vcod_common::weapon::WeaponDef>],
    ) {
        use vcod_common::movetrace::MoveWorld;
        let cmd2 = to_cmd2(cmd);
        let scale = weapons
            .get(ps.weapon as usize)
            .and_then(Option::as_ref)
            .map_or(1.0, |d| d.move_speed_scale);
        super::bridge::walk_cmd(
            ps,
            carry,
            from_ms,
            |b: &mut vcod_cod2::pmove::PlayerState, old: &mut UserCmd2| {
                // CoD2 keeps `delta_angles` as shorts, the walk's own.
                b.delta_angles = *delta;
                let mw = MoveWorld::bare(world);
                vcod_cod2::pmove::player_step(b, &cmd2, old, mw, self.rules, scale);
                *delta = b.delta_angles;
                cmd2.buttons & button::JUMP != 0
            },
            // The level's world, as the pmove moves over it.
            |from, to, mins, maxs| {
                let mask = vcod_cod2::pmove::MASK_PLAYERSOLID;
                MoveWorld::bare(world)
                    .box_trace(from, to, mins, maxs, mask)
                    .into()
            },
        );
    }

    fn key(&self) -> String {
        self.key.clone()
    }
}

/// CoD2's stock weapon menus (`weapon_<nationality>`), each weapon with
/// the `scr_allow_*` cvar `_weapons::restrictWeaponByServerCvars` checks
/// (`maps/mp/gametypes/_weapons.gsc`, iw_15.iwd).
pub(crate) const WEAPON_MENUS_COD2: [WeaponMenu; 4] = [
    (
        "american",
        &[
            ("m1carbine_mp", "scr_allow_m1carbine"),
            ("m1garand_mp", "scr_allow_m1garand"),
            ("thompson_mp", "scr_allow_thompson"),
            ("bar_mp", "scr_allow_bar"),
            ("springfield_mp", "scr_allow_springfield"),
            ("greasegun_mp", "scr_allow_greasegun"),
            ("shotgun_mp", "scr_allow_shotgun"),
        ],
    ),
    (
        "british",
        &[
            ("enfield_mp", "scr_allow_enfield"),
            ("sten_mp", "scr_allow_sten"),
            ("bren_mp", "scr_allow_bren"),
            ("enfield_scope_mp", "scr_allow_enfieldsniper"),
            ("m1garand_mp", "scr_allow_m1garand"),
            ("thompson_mp", "scr_allow_thompson"),
            ("shotgun_mp", "scr_allow_shotgun"),
        ],
    ),
    (
        "russian",
        &[
            ("mosin_nagant_mp", "scr_allow_nagant"),
            ("SVT40_mp", "scr_allow_svt40"),
            ("PPS42_mp", "scr_allow_pps42"),
            ("ppsh_mp", "scr_allow_ppsh"),
            ("mosin_nagant_sniper_mp", "scr_allow_nagantsniper"),
            ("shotgun_mp", "scr_allow_shotgun"),
        ],
    ),
    (
        "german",
        &[
            ("kar98k_mp", "scr_allow_kar98k"),
            ("g43_mp", "scr_allow_g43"),
            ("mp40_mp", "scr_allow_mp40"),
            ("mp44_mp", "scr_allow_mp44"),
            ("kar98k_sniper_mp", "scr_allow_kar98ksniper"),
            ("shotgun_mp", "scr_allow_shotgun"),
        ],
    ),
];

/// `weaponClass` `rifle` and `pistol` (`vcod_cod2::weapon::WEAPON_CLASSES`).
const CLASS_RIFLE: i32 = 0;
const CLASS_PISTOL: i32 = 4;
/// `weaponType` `bullet`.
const TYPE_BULLET: i32 = 0;
/// `offhandClass` `Frag Grenade`, `Smoke Grenade`.
const OFFHAND_FRAG: i32 = 1;
const OFFHAND_SMOKE: i32 = 2;
/// A smoke cloud stops a bot's eye line from this long after the burst
/// until this long after it, inside this radius of the burst raised by
/// [`SMOKE_LIFT`]: `fx/explosions/smoke_grenade.efx`'s volumes start
/// 3000 to 8000 ms in, live 30 to 40 s, and spread 150 to 200 units.
/// vcod's own (retail's bots are none; its `SV_FX_GetVisibility` is not
/// ported).
const SMOKE_FORM_MS: i32 = 2000;
const SMOKE_GONE_MS: i32 = 35_000;
const SMOKE_RADIUS: f32 = 150.0;
const SMOKE_LIFT: f32 = 48.0;
/// A smoke throw is for an enemy this far off: nearer, the fight is on.
const SMOKE_MIN_RANGE: f32 = 400.0;
const SMOKE_MAX_RANGE: f32 = 1500.0;
/// How near an objective (the bot's site, the planted bomb) a bot heading
/// to plant or defuse throws.
const SMOKE_OBJECTIVE_REACH: f32 = 800.0;
/// The cloud lands on the line to the enemy this far out, or a third of
/// the way, whichever is further, and at least [`SMOKE_SHORT`] short of
/// him.
const SMOKE_OUT: f32 = 250.0;
const SMOKE_SHORT: f32 = 150.0;
/// A throw that has not let go in this many ticks is dropped.
const SMOKE_TICKS: u32 = 60;
/// The view is on the throw's aim within this, degrees, before the key
/// comes up.
const SMOKE_AIMED_DEG: f32 = 2.0;

/// The CoD2 server's bots: the shared state ([`GameBots`]) and what
/// CoD2's hooks keep beside it ([`Cod2Own`]).
pub type Cod2Bots = GameBots<Cod2Own>;

/// What CoD2's hooks keep beside the shared bot state: the throws, guns,
/// hits heard and smoke.
pub struct Cod2Own {
    /// Whether bots man the mounted guns ([`gun`]); `bot_match`'s
    /// `GUNS=0` turns it off for a before and after.
    pub man_guns: bool,
    /// The bots whose last cmd asked for the frag ([`offhand_cmd`]), and
    /// whether the brain has held the trigger on it since.
    throwing: HashMap<usize, bool>,
    /// The bots following a mantle edge this tick, and whether its climb
    /// has run ([`crate::nav::Follower::mantle_climbed`]).
    mantling: HashMap<usize, bool>,
    /// The bots a mantle onto a ledge too low to stand on forced to crouch
    /// ([`Self::forced_crouch`]), and each bot's `eventSequence` last read
    /// for it.
    crouched: HashSet<usize>,
    stance_seq: HashMap<usize, i32>,
    /// Each bot's walk to a gun or its turn on one ([`gun`]).
    guns: HashMap<usize, gun::GunTask>,
    /// Each bot's walk to a dropped gun ([`fetch`]).
    fetches: HashMap<usize, fetch::Fetch>,
    /// Each bot's view at the last tick: the view its last cmd's shots
    /// left from, which [`BotView::gun_offset`] is read off.
    last_views: HashMap<usize, [f32; 2]>,
    /// Smoke grenades thrown this game.
    smokes: u32,
    /// Each bot's `damageEvent` last read and the hit it reported: the
    /// attacker, the level time read, the direction it came along.
    hits: HashMap<usize, (i32, Option<super::HitFelt>)>,
    /// Every client's `eventSequence` last read, and the gunfire and blasts
    /// of the frame since the last tick.
    heard: HashMap<usize, i32>,
    last_tick: i32,
    /// The smoke clouds burst, each burst point and its level time.
    clouds: Vec<(Vec3, i32)>,
    /// The smoke throws under way, and each bot's retreat last tick.
    smoking: HashMap<usize, SmokeThrow>,
    retreats: HashMap<usize, u8>,
    pass: Pass,
}

/// A smoke grenade on its way out: the throw's (pitch, yaw), the smoke
/// weapon and the ticks since the ask.
#[derive(Clone, Copy, Debug)]
pub struct SmokeThrow {
    aim: [f32; 2],
    weapon: u8,
    ticks: u32,
}

/// What one tick carries from one of the driver's hooks to a later one.
#[derive(Default)]
struct Pass {
    /// Each bot's reliable server commands since the last tick.
    inbox: BTreeMap<usize, Vec<String>>,
    /// Every bot's weapon pick, as the weapon spread counts them.
    loadouts: Vec<(usize, &'static str)>,
    now: i32,
    dm: bool,
    guns: Vec<crate::game::cod2_turret::GunInfo>,
    /// The bot whose hit was just read, and the hit.
    felt: Option<(usize, Option<super::Hurt>)>,
    /// The bot in pass 3 and its smoke throw, gun step, fetch step and
    /// whether it is on its way to a gun.
    smoke: Option<(usize, SmokeThrow)>,
    steps: Option<(usize, Option<gun::GunCmd>, Option<fetch::FetchCmd>, bool)>,
}

/// The tick's objective state ([`super::driver::BotWorld::Frame`]).
pub(crate) struct Cod2Frame(Option<Objectives>);

/// What the stock objective scripts hold this frame, read once a tick.
enum Objectives {
    Sd(crate::game::script::SdObjectives),
    Uo(crate::game::script::UoObjectives),
}

impl OwnBots for Cod2Own {
    fn new() -> Self {
        Cod2Own {
            man_guns: true,
            throwing: HashMap::new(),
            mantling: HashMap::new(),
            crouched: HashSet::new(),
            stance_seq: HashMap::new(),
            guns: HashMap::new(),
            fetches: HashMap::new(),
            last_views: HashMap::new(),
            smokes: 0,
            hits: HashMap::new(),
            heard: HashMap::new(),
            last_tick: 0,
            clouds: Vec::new(),
            smoking: HashMap::new(),
            retreats: HashMap::new(),
            pass: Pass::default(),
        }
    }

    fn dress(bot: &mut Bot) {
        bot.menus = &WEAPON_MENUS_COD2;
    }

    /// The hits, heard events, guns and smoke of the old level go; the
    /// smoke count and `GUNS=0` stay for the match.
    fn new_level(&mut self, _: bool) {
        *self = Cod2Own {
            man_guns: self.man_guns,
            smokes: self.smokes,
            ..Cod2Own::new()
        };
    }

    /// Every field named, so a new one is placed: per-slot or per-game.
    fn forget(&mut self, slot: usize) {
        let Cod2Own {
            man_guns: _,
            throwing,
            mantling,
            crouched,
            stance_seq,
            guns,
            fetches,
            last_views,
            smokes: _,
            hits,
            heard,
            last_tick: _,
            clouds: _,
            smoking,
            retreats,
            pass: _,
        } = self;
        throwing.remove(&slot);
        mantling.remove(&slot);
        crouched.remove(&slot);
        stance_seq.remove(&slot);
        guns.remove(&slot);
        fetches.remove(&slot);
        last_views.remove(&slot);
        hits.remove(&slot);
        heard.remove(&slot);
        smoking.remove(&slot);
        retreats.remove(&slot);
    }
}

impl Cod2Bots {
    /// Smoke grenades the bots threw this game (`bot_match`).
    pub fn smokes(&self) -> u32 {
        self.own.smokes
    }

    /// The graph's build under CoD2's movement and mantle probe, polled
    /// until it lands (`BotWorld::nav_tick`).
    pub(crate) fn nav_tick(&mut self, level: &Cod2Level, map: &str) {
        if self.driver.nav.is_none() {
            let job = self.driver.nav_job.get_or_insert_with(|| {
                // A kept graph's key does not name the movement dvars.
                let rules = vcod_cod2::pmove::Rules {
                    mantle_anims: level.rules.mantle_anims,
                    ..Default::default()
                };
                NavJob::start_opts(
                    map,
                    &level.world,
                    GRAPH_RULES,
                    Some(mantle_probe(rules)),
                    None,
                    LIP,
                )
            });
            self.driver.nav = job.poll(!self.driver.nav_background);
        }
    }

    /// Each bot's reliable server commands since the last tick, for
    /// [`Self::read_commands`]; the weapon spread reads every bot's pick as
    /// it stood here.
    pub(crate) fn inbox(&mut self, inbox: BTreeMap<usize, Vec<String>>) {
        self.own.pass.loadouts = self
            .driver
            .bots
            .iter()
            .filter_map(|(s, b)| Some((*s, b.loadout()?.1)))
            .collect();
        self.own.pass.inbox = inbox;
    }

    /// The `t` menus the bot in `slot` was sent, named off their
    /// configstrings, and the `mr` answers into `replies`
    /// (`serverinfo_*` gets `close`, as a client's `close` button sends).
    pub(crate) fn read_commands(
        &mut self,
        level: &Cod2Level,
        slot: usize,
        configstrings: &[String],
        server_id: i32,
        replies: &mut Vec<(usize, String)>,
    ) {
        use vcod_common::net::protocol::CsRange;
        let base = vcod_cod2::net::protocol::CS_LAYOUT_118
            .bounds(CsRange::Menu)
            .0;
        let cvars = level.rt.cvars();
        let allowed = |name: &str| {
            crate::game::builtins::cvar::atof(cvars.get(name)) != 0.0 || name.is_empty()
        };
        let Some(texts) = self.own.pass.inbox.get(&slot) else {
            return;
        };
        let Some(bot) = self.driver.bots.get_mut(&slot) else {
            return;
        };
        let loadouts = &mut self.own.pass.loadouts;
        let mut named: Vec<(i32, String)> = Vec::new();
        for (seq, text) in texts.iter().enumerate() {
            let menu = text
                .strip_prefix("t ")
                .and_then(|i| i.split_whitespace().next()?.parse::<usize>().ok())
                .map(|i| (i, configstrings.get(base + i).map_or("", String::as_str)));
            match menu {
                Some((i, m)) if m.starts_with("serverinfo_") => {
                    replies.push((slot, format!("mr {server_id} {i} close")));
                    continue;
                }
                Some((_, m)) if !m.is_empty() => {
                    named.push((seq as i32, format!("v g_scriptMainMenu {m}")));
                }
                _ => {}
            }
            named.push((seq as i32, text.clone()));
        }
        if let Some(menu) = named
            .iter()
            .find_map(|(_, t)| t.strip_prefix("v g_scriptMainMenu weapon_"))
        {
            // CoD1's pick is a draw; a CoD2 bot takes the weapon its
            // menu offers that the fewest other bots carry.
            if bot.loadout().is_none_or(|(m, _)| m != menu) {
                let carried: Vec<&'static str> = loadouts
                    .iter()
                    .filter(|(s, _)| *s != slot)
                    .map(|(_, w)| *w)
                    .collect();
                let roll = bot.rng;
                if let Some(w) = spread_pick(menu, &carried, &allowed, roll) {
                    bot.set_loadout(menu, w);
                    loadouts.retain(|(s, _)| *s != slot);
                    loadouts.push((slot, w));
                }
            }
        }
        let named: Vec<(i32, &str)> = named.iter().map(|(q, t)| (*q, t.as_str())).collect();
        for r in bot.observe(server_id, &named, &allowed) {
            replies.push((slot, r));
        }
    }

    /// The stock objective scripts' state and the guns, read once a tick
    /// (`BotWorld::frame`).
    pub(crate) fn frame(&mut self, level: &mut Cod2Level) -> Cod2Frame {
        let gametype = level.rt.cvars().get("g_gametype").to_string();
        let objectives = match gametype.as_str() {
            "sd" => Some(Objectives::Sd(level.rt.cod2_sd_objectives())),
            "ctf" => level
                .rt
                .cod2_ctf_objectives(level.players.len())
                .map(Objectives::Uo),
            "hq" => level
                .rt
                .uo_objectives("hq", level.players.len())
                .map(Objectives::Uo),
            _ => None,
        };
        // The guns only where no objective deals out roles.
        self.own.pass.guns = if objectives.is_none() && self.own.man_guns {
            level.gun_list()
        } else {
            Vec::new()
        };
        self.own.pass.now = level.level_time();
        self.own.pass.dm = gametype == "dm";
        Cod2Frame(objectives)
    }

    /// The hit the bot in `slot` felt this tick ([`Self::hurt`]).
    pub(crate) fn feel(&mut self, level: &Cod2Level, slot: usize) {
        let hurt = self.hurt(level, slot, self.own.pass.now);
        self.own.pass.felt = Some((slot, hurt));
    }

    fn felt(&self, slot: usize) -> Option<super::Hurt> {
        self.own.pass.felt.filter(|f| f.0 == slot).and_then(|f| f.1)
    }

    /// The enemy the bot in `slot` fights, the one that just hit it seen
    /// wherever it stands.
    pub(crate) fn sight(&self, level: &Cod2Level, slot: usize, teams: &[i32]) -> Option<EnemyView> {
        let aware = self.driver.bots.get(&slot).is_none_or(|b| b.aware);
        let attacker = self.felt(slot).map(|h| h.slot).filter(|_| aware);
        self.enemy(
            level,
            slot,
            teams,
            self.own.pass.dm,
            attacker,
            self.own.pass.now,
        )
    }

    /// [`Self::view`] with the hit felt.
    pub(crate) fn felt_view(
        &self,
        level: &Cod2Level,
        slot: usize,
        enemy: Option<EnemyView>,
    ) -> Option<BotView> {
        let mut view = self.view(level, slot, enemy)?;
        view.hurt = self.felt(slot);
        Some(view)
    }

    /// Pass 2's objective roles (`BotWorld::deal`).
    pub(crate) fn deal(
        &mut self,
        level: &Cod2Level,
        frame: Cod2Frame,
        teams: &[i32],
        round: u32,
        views: &mut [(usize, BotView)],
    ) {
        match &frame.0 {
            Some(Objectives::Sd(o)) => self.deal_sd(o, teams, views, round),
            Some(Objectives::Uo(o)) => self.deal_uo(level, o, teams, views),
            None => {}
        }
    }

    /// The smoke throw ahead of the route ([`Self::smoke_start`]): the frag
    /// waits on its key.
    pub(crate) fn pre_route(
        &mut self,
        level: &Cod2Level,
        slot: usize,
        view: &mut BotView,
        teams: &[i32],
    ) {
        let smoke = self.smoke_start(level, slot, view, teams);
        if smoke.is_some() {
            view.grenade = None;
        }
        self.own.pass.smoke = smoke.map(|t| (slot, t));
    }

    /// The bots following a mantle edge (`BotWorld::routed`).
    pub(crate) fn routed(&mut self, slot: usize, follower: &crate::nav::Follower, g: &NavGraph) {
        if follower.mantling(g) {
            (self.own.mantling).insert(slot, follower.mantle_climbed(g));
        } else {
            self.own.mantling.remove(&slot);
        }
    }

    /// The walk to a gun, else to a dropped one, over the route's waypoint.
    pub(crate) fn pre_think(
        &mut self,
        level: &Cod2Level,
        slot: usize,
        view: &mut BotView,
        teams: &[i32],
    ) {
        let guns = std::mem::take(&mut self.own.pass.guns);
        let gun_step = self.gun_step(level, slot, view, &guns, teams, self.own.pass.dm);
        self.own.pass.guns = guns;
        let fetch_step = if gun_step.is_none() {
            self.fetch_step(level, slot, view)
        } else {
            None
        };
        let fetching = self.fetching(slot);
        self.own.pass.steps = Some((slot, gun_step, fetch_step, fetching));
    }

    /// A dry bot on its way to a gun lying near holds off the brain's
    /// respawn.
    pub(crate) fn keeps_alive(&self, slot: usize) -> bool {
        self.own
            .pass
            .steps
            .as_ref()
            .is_some_and(|s| s.0 == slot && s.3)
    }

    /// The brain's `cmd` in CoD2's bits, with the frag, the smoke, the
    /// mantle, the gun, the fetch and the breath over it, stamped for the
    /// tick; `None` with no body.
    pub(crate) fn cmd(
        &mut self,
        level: &Cod2Level,
        slot: usize,
        cmd: UserCmd,
        view: &BotView,
    ) -> Option<Vec<UserCmd2>> {
        let turn_deg = self.driver.bots.get(&slot)?.skill.turn_deg;
        let p = level.players[slot].as_ref()?;
        let smoke = self
            .own
            .pass
            .smoke
            .take()
            .filter(|s| s.0 == slot)
            .map(|s| s.1);
        let (gun_step, fetch_step) = match self.own.pass.steps.take() {
            Some((s, g, f, _)) if s == slot => (g, f),
            _ => (None, None),
        };
        let throwing = self.own.throwing.remove(&slot);
        let (mut c2, armed) = offhand_cmd(&cmd, view.grenade, p.ws.weapon, throwing);
        if let Some(armed) = armed {
            self.own.throwing.insert(slot, armed);
        }
        if let Some(t) = smoke {
            self.smoke_cmd(slot, t, view, p, &mut c2);
        }
        // A mantle edge: on to the ledge with the jump key once pmove
        // offers the climb (`Mantle_CheckLedge`'s hint); a jump short
        // of it would leave the ground and lose the hint. In the air only
        // before the climb: a body carried over the wall comes down past the
        // edge's node, turns back for it and is offered the climb back. And
        // only while the bot walks the edge: with a fight's keys, a cover
        // spot's or a throw's it came off the ledge backwards, again and
        // again.
        if let Some(&climbed) = self.own.mantling.get(&slot) {
            c2.buttons &= !button::JUMP;
            let hint = p.ps.mantle.flags & vcod_cod2::pmove::mantle::flag::HINT != 0;
            let walks =
                (self.driver.bots.get(&slot)).is_some_and(|b| !b.keys_off() && !b.in_throw());
            if hint && walks && (p.ps.on_ground() || !climbed) {
                c2.buttons |= button::JUMP;
            }
        }
        if self.forced_crouch(level, slot) {
            c2.buttons = (c2.buttons & !button::PRONE) | button::CROUCH;
        }
        if let Some(step) = &gun_step {
            gun::apply(&mut c2, step, p.ps.delta_angles);
        }
        if let Some(f) = &fetch_step {
            fetch::apply(&mut c2, f, view, turn_deg);
        }
        let scoped = level
            .combat
            .weapons
            .get(usize::from(p.ws.weapon))
            .and_then(Option::as_ref)
            .is_some_and(|d| d.ads_overlay_reticle != 0 && d.weap_class != 9);
        let breath = Breath {
            held: p.ps.pm_flags & vcod_cod2::pmove::weapon::wpf::HOLD_BREATH != 0,
            timer: p.ws.hold_breath_timer,
        };
        let sighted = scoped && p.ws.pos_frac >= 1.0 && c2.buttons & button::ADS != 0;
        if hold_breath(breath, sighted && view.enemy.is_some()) {
            c2.buttons |= vcod_cod2::pmove::weapon::key::HOLD_BREATH;
        }
        self.own
            .last_views
            .insert(slot, [p.ps.view_angles[0], p.ps.view_angles[1]]);
        let climbing = view.on_ladder && !view.on_ground;
        Some(
            crate::nav::tick_times(self.own.pass.now, climbing)
                .map(|t| UserCmd2 {
                    server_time: t,
                    ..c2
                })
                .collect(),
        )
    }

    /// Whether the bot in `slot` holds crouch for a mantle: an
    /// `EV_STANCE_FORCE_CROUCH` in its own ring since the last tick sets
    /// the client's stance to crouch and `EV_STANCE_FORCE_STAND` back to
    /// stand, as `CG_EntityEvent` does for its own client (Mac 0x1e4650,
    /// cod2-movement.md 9); a player then stands up himself, so the bot
    /// does once a standing body fits where it stands, on the ground.
    /// Standing in the mantle's end under mp_breakout's ledge at (5809,
    /// 4944, 96), a bot hung in the solid for the rest of the round.
    fn forced_crouch(&mut self, level: &Cod2Level, slot: usize) -> bool {
        use vcod_cod2::pmove::{MASK_PLAYERSOLID, PLAYER_MAXS, PLAYER_MINS};
        let Some(ps) = level
            .players
            .get(slot)
            .and_then(Option::as_ref)
            .map(|p| &p.ps)
        else {
            return false;
        };
        let seq = ps.event_sequence;
        let from = self.own.stance_seq.insert(slot, seq).unwrap_or(seq);
        if ps.pm_type != pm_type::NORMAL {
            self.own.crouched.remove(&slot);
            return false;
        }
        match forced_stance(ps, from) {
            Some(true) => {
                self.own.crouched.insert(slot);
            }
            Some(false) => {
                self.own.crouched.remove(&slot);
            }
            None => {}
        }
        if self.own.crouched.contains(&slot)
            && ps.on_ground()
            && !vcod_common::movetrace::MoveWorld::bare(&level.world.collision)
                .box_trace(
                    ps.origin,
                    ps.origin,
                    PLAYER_MINS,
                    PLAYER_MAXS,
                    MASK_PLAYERSOLID,
                )
                .startsolid
        {
            self.own.crouched.remove(&slot);
        }
        self.own.crouched.contains(&slot)
    }

    /// The tick's end: the missiles burst since now are the next tick's.
    pub(crate) fn tick_done(&mut self) {
        self.own.last_tick = self.own.pass.now;
        self.own.pass = Pass::default();
    }

    /// The S&D view off `sd.gsc`'s state, as the CoD1 driver deals it
    /// (`Server`'s `BotWorld::deal`): the role off
    /// `game["attackers"]`, the site rank, the defuse lead (the team's
    /// playing bot nearest the bomb) and a planting teammate to cover.
    fn deal_sd(
        &mut self,
        o: &crate::game::script::SdObjectives,
        teams: &[i32],
        views: &mut [(usize, BotView)],
        round: u32,
    ) {
        use super::{BombView, ObjRole, SdView, SiteView};
        let side = |t: &str| match t {
            "axis" => TEAM_AXIS,
            "allies" => TEAM_ALLIES,
            _ => -1,
        };
        let (attackers, defenders) = (side(&o.attackers), side(&o.defenders));
        let sites: Vec<SiteView> = o
            .sites
            .iter()
            .map(|&(mins, maxs)| SiteView {
                mins,
                maxs,
                stand: self.zone_stand(mins, maxs),
            })
            .collect();
        let bomb = o.bomb.map(|(origin, (lo, hi))| BombView {
            origin,
            aim: std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5),
        });
        let team = |slot: usize| teams.get(slot).copied().unwrap_or(0);
        let bomb_dist = |v: &BotView| bomb.map_or(0.0, |b| super::dist_sq(v.origin, b.origin));
        let roster: Vec<(usize, i32, f32, bool)> = views
            .iter()
            .map(|(s, v)| (*s, team(*s), bomb_dist(v), v.playing))
            .collect();
        let planting: Vec<(usize, [f32; 3], bool)> = views
            .iter()
            .map(|(s, v)| {
                let held =
                    v.playing && v.linked && sites.iter().any(|z| super::inside_site(v.origin, z));
                (*s, v.origin, held)
            })
            .collect();
        for (slot, view) in views.iter_mut() {
            let mine = team(*slot);
            let role = if mine == attackers {
                ObjRole::Attack
            } else if mine == defenders {
                ObjRole::Defend
            } else {
                continue;
            };
            let attack = role == ObjRole::Attack;
            let mates: Vec<usize> = roster.iter().filter(|r| r.1 == mine).map(|r| r.0).collect();
            let alone = self.driver.bots.get(slot).is_some_and(|b| !b.team_play);
            let rank = if alone {
                mates.iter().filter(|s| *s < slot).count()
            } else {
                super::team::site_rank(attack, *slot, &mates, mine, round)
            };
            let cover = (attack && !alone)
                .then(|| {
                    let mates: Vec<_> = planting
                        .iter()
                        .filter(|p| team(p.0) == mine)
                        .copied()
                        .collect();
                    super::team::cover(*slot, view.origin, &mates)
                })
                .flatten();
            let lead = roster
                .iter()
                .filter(|r| r.1 == mine && r.3)
                .min_by(|a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)))
                .is_some_and(|r| r.0 == *slot);
            view.sd = Some(SdView {
                role,
                sites: sites.clone(),
                bomb,
                bomb_left_ms: None,
                rank,
                lead,
                cover,
                key: None,
                hot: None,
                retake: None,
            });
        }
    }

    /// The `ctf` and `hq` views, as `Server::bot_uo_view` deals United
    /// Offensive's: the rank is the bot's place among its team's bots by
    /// slot.
    fn deal_uo(
        &mut self,
        level: &Cod2Level,
        o: &crate::game::script::UoObjectives,
        teams: &[i32],
        views: &mut [(usize, BotView)],
    ) {
        use super::{
            CtfFlagView, CtfView, HqRadioView, HqView, RADIO_HEIGHT_COD2, RADIO_MARGIN, SiteView,
            UoView,
        };
        use crate::game::script::UoObjectives;
        let team = |slot: usize| teams.get(slot).copied().unwrap_or(0);
        let slots: Vec<usize> = views.iter().map(|(s, _)| *s).collect();
        let origin_of = |c: usize| -> Option<[f32; 3]> {
            Some(level.players.get(c)?.as_ref()?.ps.origin.into())
        };
        for (slot, view) in views.iter_mut() {
            let mine = team(*slot);
            if mine != TEAM_AXIS && mine != TEAM_ALLIES {
                continue;
            }
            let rank = slots
                .iter()
                .filter(|s| team(**s) == mine && *s < slot)
                .count();
            view.uo = match o {
                UoObjectives::Ctf(flags) => {
                    let ours = flags.iter().find(|f| f.team == mine);
                    let theirs = flags.iter().find(|f| f.team != mine);
                    let (Some(ours), Some(theirs)) = (ours, theirs) else {
                        continue;
                    };
                    let mut site = |(mins, maxs): crate::game::script::Bounds| SiteView {
                        mins,
                        maxs,
                        stand: self.zone_stand(mins, maxs),
                    };
                    let mut flag = |f: &crate::game::script::CtfFlag| CtfFlagView {
                        home: f.home.map(&mut site),
                        dropped: f.dropped.map(&mut site),
                        goal: site(f.goal),
                        carried: f.carrier.is_some(),
                        carrier: f.carrier,
                    };
                    let (ours_v, theirs_v) = (flag(ours), flag(theirs));
                    Some(UoView::Ctf(Box::new(CtfView {
                        ours: ours_v,
                        theirs: theirs_v,
                        carrying: theirs.carrier == Some(*slot),
                        escort: theirs.carrier.filter(|c| c != slot).and_then(origin_of),
                        rank,
                        hunt: None,
                        lead: None,
                        watch: None,
                        alone: teams.iter().filter(|t| **t == mine).count() == 1,
                    })))
                }
                UoObjectives::Hq { radios, next } => Some(UoView::Hq(HqView {
                    radio: radios.first().map(|r| HqRadioView {
                        at: r.at,
                        radius: r.radius,
                        height: RADIO_HEIGHT_COD2,
                        // The radio's own point can lie past the reach
                        // of the floor a capture stands on: mp_trainstation's
                        // first sits 50 over the floor beside it, and its
                        // nearest node is a platform 115 across.
                        stand: self.driver.radio_stand(
                            r.at,
                            r.radius - 2.0 * RADIO_MARGIN,
                            RADIO_HEIGHT_COD2 - RADIO_MARGIN,
                        ),
                        ours: r.team == mine,
                        losing: r.team == mine && r.entered,
                    }),
                    next: *next,
                    rank,
                })),
                _ => None,
            };
        }
    }

    /// [`super::driver::BotDriver::zone_stand`].
    fn zone_stand(&mut self, mins: [f32; 3], maxs: [f32; 3]) -> [f32; 3] {
        self.driver.zone_stand(mins, maxs)
    }

    /// The enemy in sight the CoD1 driver would pick (`Server::bot_enemy`):
    /// the tracked target, else the nearest in the sight cone within
    /// range whose chest or eye the eye line reaches.
    /// `attacker` is the client who just hit the bot ([`BotView::hurt`]),
    /// whom it sees wherever he stands, as the tracked target; a smoke
    /// cloud between ([`Self::smoked`]) hides anyone.
    fn enemy(
        &self,
        level: &Cod2Level,
        slot: usize,
        teams: &[i32],
        dm: bool,
        attacker: Option<usize>,
        now: i32,
    ) -> Option<EnemyView> {
        if !self.shoots() || !playing(level, slot) {
            return None;
        }
        let me = level.players[slot].as_ref()?;
        let mine = teams.get(slot).copied().unwrap_or(0);
        let (tracked, fov) = super::tracked_and_fov(self.driver.bots.get(&slot));
        let my_eye = eye(&me.ps);
        let looker = super::Looker {
            origin: me.ps.origin,
            eye: my_eye,
            view: me.ps.view_angles,
            fov,
            tracked,
            attacker,
            eyes: super::Eyes::of(
                self.driver.bots.get(&slot),
                slot,
                now,
                me.ps.velocity.into(),
            ),
        };
        let foes = (level.players.iter().enumerate())
            .filter(|&(i, _)| i != slot && playing(level, i))
            .filter(|&(i, _)| super::foe(dm, mine, teams.get(i).copied().unwrap_or(0)))
            .filter_map(|(i, p)| {
                let p = p.as_ref()?;
                Some(super::Seen {
                    slot: i,
                    origin: p.ps.origin,
                    eye: eye(&p.ps),
                    view_height: p.ps.view_height_current,
                    velocity: p.ps.velocity.into(),
                })
            });
        let w = &level.world.collision;
        super::sight_enemy(&looker, foes, |to| {
            w.shot_trace(my_eye, to.into()).fraction >= 1.0 && !self.smoked(my_eye, to.into(), now)
        })
    }

    /// Whether the bot in `from` has a line to the chest or eye of the
    /// client in `to` that [`Self::enemy`] would aim along: the same points
    /// and trace, smoke included, with no cone and no range.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_sight_line(&self, level: &Cod2Level, from: usize, to: usize) -> bool {
        let (Some(me), Some(them)) = (
            level.players.get(from).and_then(Option::as_ref),
            level.players.get(to).and_then(Option::as_ref),
        ) else {
            return false;
        };
        let my_eye = eye(&me.ps);
        let now = self.own.last_tick;
        let w = &level.world.collision;
        let chest = super::chest(them.ps.origin.into(), them.ps.view_height_current);
        super::aim_point(chest, eye(&them.ps).into(), |to| {
            w.shot_trace(my_eye, to.into()).fraction >= 1.0 && !self.smoked(my_eye, to.into(), now)
        })
        .is_some()
    }

    /// A client's eye and chest, the points [`Self::test_sight_line`] looks at.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_sight_pose(&self, level: &Cod2Level, slot: usize) -> Option<[[f32; 3]; 2]> {
        let p = level.players.get(slot)?.as_ref()?;
        let chest = super::chest(p.ps.origin.into(), p.ps.view_height_current);
        Some([eye(&p.ps).into(), chest])
    }

    /// Whether the eye of the client in `slot` sees `point`, by
    /// [`Self::test_sight_line`]'s trace, smoke included.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_line_to(&self, level: &Cod2Level, slot: usize, point: [f32; 3]) -> bool {
        let Some(me) = level.players.get(slot).and_then(Option::as_ref) else {
            return false;
        };
        let (my_eye, to) = (eye(&me.ps), Vec3::from(point));
        let w = &level.world.collision;
        w.shot_trace(my_eye, to).fraction >= 1.0 && !self.smoked(my_eye, to, self.own.last_tick)
    }

    /// The `sd` round as `sd.gsc` holds it, as [`Self::deal_sd`] reads it;
    /// `None` off `sd`.
    /// It fills the stand memo (`BotDriver::sites`) as the bots' own read
    /// does. That is safe while a stand depends on the graph and the box
    /// alone: the memo stores none until the graph lands.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_sd_probe(&mut self, level: &mut Cod2Level) -> Option<super::SdProbe> {
        if level.rt.cvars().get("g_gametype") != "sd" {
            return None;
        }
        let o = level.rt.cod2_sd_objectives();
        let sites: Vec<super::SiteView> = (o.sites.iter())
            .map(|&(mins, maxs)| super::SiteView {
                mins,
                maxs,
                stand: self.zone_stand(mins, maxs),
            })
            .collect();
        let bomb = o.bomb.map(|(origin, (lo, hi))| super::BombView {
            origin,
            aim: std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5),
        });
        let linked = (0..level.players.len()).filter_map(|s| {
            let p = level.players.get(s)?.as_ref()?;
            let dead = level.rt.host.clients.get(s).is_some_and(|c| c.vitals.dead);
            (p.ps.pm_type == pm_type::NORMAL_LINKED && !dead).then(|| (s, p.ps.origin.into()))
        });
        let attackers = match o.attackers.as_str() {
            "axis" => TEAM_AXIS,
            "allies" => TEAM_ALLIES,
            _ => 0,
        };
        let mut probe = super::SdProbe::read(attackers, &sites, bomb, linked);
        probe.bomb_line = self.driver.test_bomb_line();
        Some(probe)
    }

    /// `hq` or `ctf` as the script holds it, as [`Self::frame`] reads it;
    /// `None` on any other gametype.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_obj_probe(&self, level: &mut Cod2Level) -> Option<super::ObjProbe> {
        let clients = level.players.len();
        let o = match level.rt.cvars().get("g_gametype") {
            "ctf" => level.rt.cod2_ctf_objectives(clients),
            "hq" => level.rt.uo_objectives("hq", clients),
            _ => None,
        }?;
        let mut p = super::ObjProbe::from_uo(&o);
        p.takers = self.driver.test_takers();
        Some(p)
    }

    /// Whether the segment `a` to `b` passes through a smoke cloud thick
    /// at `now` ([`SMOKE_FORM_MS`]).
    fn smoked(&self, a: Vec3, b: Vec3, now: i32) -> bool {
        self.own.clouds.iter().any(|&(at, t)| {
            let age = now.wrapping_sub(t);
            (SMOKE_FORM_MS..SMOKE_GONE_MS).contains(&age)
                && segment_dist(a, b, at + Vec3::Z * SMOKE_LIFT) < SMOKE_RADIUS
        })
    }

    /// The frame's noises and clouds since the last tick: each playing
    /// client's new fire events (`EV_FIRE_WEAPON`, `_LASTSHOT`) chest high
    /// as gunfire, its new steps ([`step_event`]) at its feet as one step
    /// while the server has a bot, and each missile burst since as a blast, a
    /// smoke grenade's as a cloud, as the CoD1 driver gathers them
    /// (`BotDriver::noises`). Each ring is read once, both kinds in one
    /// scan.
    pub(crate) fn listen(&mut self, level: &Cod2Level) -> Vec<super::Noise> {
        use vcod_cod2::pmove::weapon::ev;
        // The tick's top, ahead of `frame`: the pass holds no time yet.
        let now = level.level_time();
        let has_bots = self.driver.has_bots();
        let mut noises = Vec::new();
        let chests = |not: usize| {
            (level.players.iter().enumerate())
                .filter(move |&(j, _)| j != not && playing(level, j))
                .filter_map(|(_, p)| p.as_ref())
                .map(|p| super::chest(p.ps.origin.into(), p.ps.view_height_current).into())
        };
        let w = &level.world.collision;
        for (i, p) in level.players.iter().enumerate() {
            let Some(p) = p.as_ref().filter(|_| playing(level, i)) else {
                self.own.heard.remove(&i);
                continue;
            };
            let fire = [ev::FIRE_WEAPON, ev::FIRE_WEAPON_LASTSHOT];
            let (fired, stepped) = super::read_ring(
                &mut self.own.heard,
                i,
                p.ps.event_sequence,
                &p.ps.events,
                &fire,
                |e| step_event(*e).filter(|_| has_bots),
            );
            if let Some(sprint) = stepped {
                noises.push(super::step(p.ps.origin.into(), i, sprint));
            }
            if fired {
                noises.push(super::gunfire(
                    i,
                    p.ps.origin.into(),
                    p.ps.view_height_current,
                    p.ps.view_angles,
                    chests(i),
                    |a, b| w.shot_trace(a, b).fraction,
                ));
            }
        }
        let since = self.own.last_tick;
        for m in &level.combat.missiles {
            let Some(t) = m.exploded_at.filter(|&t| t.wrapping_sub(since) > 0) else {
                continue;
            };
            let def = level
                .combat
                .weapons
                .get(usize::from(m.weapon))
                .and_then(Option::as_ref);
            if def.is_some_and(|d| d.offhand_class == OFFHAND_SMOKE) {
                self.own.clouds.push((m.origin, t));
            } else if let Some(owner) = m.owner
                && def.is_some_and(|d| d.explosion_radius > 0)
            {
                noises.push(super::blast(owner, m.origin.into()));
            }
        }
        self.own
            .clouds
            .retain(|&(_, t)| (0..SMOKE_GONE_MS).contains(&now.wrapping_sub(t)));
        noises
    }

    /// [`BotView::hurt`] for the bot in `slot`: a `damageEvent` new since
    /// the last tick is a hit, by the client `finishPlayerDamage` last
    /// named (`Cod2Player::last_attacker`), along the direction it came
    /// (`Cod2Player::damage_dir`; zero for none); reported for
    /// [`super::HURT_MS`] while the attacker still plays, as the CoD1
    /// driver's `bot_hurt`.
    fn hurt(&mut self, level: &Cod2Level, slot: usize, now: i32) -> Option<super::Hurt> {
        let p = level.players.get(slot)?.as_ref()?;
        let latch = self.own.hits.entry(slot).or_insert((p.damage_event, None));
        let attacker = p.last_attacker.filter(|_| p.damage_event != 0);
        let hit = super::feel_hit(latch, p.damage_event, attacker, || p.damage_dir(), now);
        super::hurt_of(hit, now, |a| playing(level, a))
    }

    /// The smoke throw the bot in `slot` is under way with, or the one it
    /// starts this tick: with a smoke grenade, on the ground, no frag on
    /// its way and an enemy in sight [`SMOKE_MIN_RANGE`] to
    /// [`SMOKE_MAX_RANGE`] off, when it heads for its plant or defuse
    /// within [`SMOKE_OBJECTIVE_REACH`], covers a planting teammate, or
    /// has just started a retreat. The cloud lands on the line to the
    /// enemy ([`smoke_point`]) on a lob [`lob_probe`] finds.
    fn smoke_start(
        &mut self,
        level: &Cod2Level,
        slot: usize,
        view: &BotView,
        teams: &[i32],
    ) -> Option<SmokeThrow> {
        let retreat = self.driver.bots.get(&slot).map_or(0, |b| b.retreating());
        let was = self.own.retreats.insert(slot, retreat).unwrap_or(0);
        if !view.playing {
            self.own.smoking.remove(&slot);
            return None;
        }
        if let Some(t) = self.own.smoking.get(&slot) {
            return Some(*t);
        }
        let p = level.players.get(slot)?.as_ref()?;
        let e = view.enemy?;
        if self.own.throwing.contains_key(&slot) || !view.on_ground || view.on_ladder || view.linked
        {
            return None;
        }
        let range = super::dist_sq(view.origin, e.origin).sqrt();
        if !(SMOKE_MIN_RANGE..SMOKE_MAX_RANGE).contains(&range) {
            return None;
        }
        let near = |at: [f32; 3]| super::dist_sq(view.origin, at) < SMOKE_OBJECTIVE_REACH.powi(2);
        let objective = view.sd.as_ref().is_some_and(|sd| match sd.role {
            super::ObjRole::Attack => {
                sd.cover.is_some()
                    || (sd.bomb.is_none()
                        && !sd.sites.is_empty()
                        && near(sd.sites[sd.rank % sd.sites.len()].stand))
            }
            super::ObjRole::Defend => sd.lead && sd.bomb.is_some_and(|b| near(b.origin)),
        });
        let retreating = was == 0 && matches!(retreat, 1 | 2);
        if !objective && !retreating {
            return None;
        }
        let defs = &level.combat.weapons;
        let weapon = (1u8..64).find(|&w| {
            p.ws.held >> w & 1 == 1
                && defs
                    .get(usize::from(w))
                    .and_then(Option::as_ref)
                    .is_some_and(|d| {
                        d.offhand_class == OFFHAND_SMOKE
                            && p.ws.clip.get(d.clip_index).copied().unwrap_or(0)
                                + p.ws.ammo.get(d.ammo_index).copied().unwrap_or(0)
                                > 0
                    })
        })?;
        let at = smoke_point(view.origin, e.origin);
        let aim = lob_probe(level, slot, weapon, at, teams, &mut 0)?;
        let t = SmokeThrow {
            aim,
            weapon,
            ticks: 0,
        };
        self.own.smoking.insert(slot, t);
        Some(t)
    }

    /// The throw's cmd over the brain's `c2`: the view turned toward the
    /// lob at the bot's turn rate, the gun's trigger and sight up, the
    /// smoke key held through the pullback until `OFFHAND_HOLD` and the
    /// view on the lob, then let go, which throws (`PM_Weapon`'s state 14).
    /// The path's keys follow the turn.
    fn smoke_cmd(
        &mut self,
        slot: usize,
        mut t: SmokeThrow,
        view: &BotView,
        p: &crate::game::cod2::Cod2Player,
        c2: &mut UserCmd2,
    ) {
        use vcod_cod2::pmove::weapon::{key, state};
        let step = self
            .driver
            .bots
            .get(&slot)
            .map_or(15.0, |b| b.skill.turn_deg);
        let turn = |from: f32, to: f32| {
            let d = (to - from + 180.0).rem_euclid(360.0) - 180.0;
            from + d.clamp(-step, step)
        };
        let look = [turn(view.view[0], t.aim[0]), turn(view.view[1], t.aim[1])];
        let off = |a: f32, b: f32| ((a - b + 180.0).rem_euclid(360.0) - 180.0).abs();
        let aimed =
            off(look[0], t.aim[0]) < SMOKE_AIMED_DEG && off(look[1], t.aim[1]) < SMOKE_AIMED_DEG;
        let from = (c2.angles[1] + view.delta_angles[1]) as f32 * 360.0 / 65536.0;
        (c2.forward_move, c2.right_move) =
            super::rekey(c2.forward_move, c2.right_move, from, look[1]);
        c2.angles = super::cmd_angles(view, look);
        c2.buttons &= !(button::ATTACK | button::ADS | key::FRAG);
        c2.off_hand_index = t.weapon;
        let hold = p.ws.state == state::OFFHAND_HOLD;
        t.ticks += 1;
        if hold && aimed {
            // The key comes up: the throw.
            self.own.smoking.remove(&slot);
            self.own.smokes += 1;
            return;
        }
        if t.ticks > SMOKE_TICKS {
            // Let go wherever the view is rather than hold the grenade.
            self.own.smoking.remove(&slot);
            return;
        }
        c2.buttons |= key::SMOKE;
        self.own.smoking.insert(slot, t);
    }

    /// The body in `slot` as the brain reads it.
    fn view(&self, level: &Cod2Level, slot: usize, enemy: Option<EnemyView>) -> Option<BotView> {
        let p = level.players.get(slot)?.as_ref()?;
        let (ps, ws) = (&p.ps, &p.ws);
        let defs = &level.combat.weapons;
        let def = |w: u8| defs.get(usize::from(w)).and_then(Option::as_ref);
        let held = def(ws.weapon);
        let holds = |w: u8| w < 64 && ws.held >> w & 1 == 1;
        let rounds = |w: u8| {
            def(w).map_or(0, |d| {
                let reserve = if d.clip_only {
                    0
                } else {
                    ws.ammo.get(d.ammo_index).copied().unwrap_or(0)
                };
                ws.clip.get(d.clip_index).copied().unwrap_or(0) + reserve
            })
        };
        let loaded = (1u8..64)
            .filter(|&w| holds(w) && rounds(w) > 0)
            .fold(0u64, |m, w| m | 1 << w);
        let pistol =
            (1u8..64).find(|&w| holds(w) && def(w).is_some_and(|d| d.weap_class == CLASS_PISTOL));
        let gun = (1u8..64).find(|&w| {
            loaded >> w & 1 == 1
                && def(w)
                    .is_some_and(|d| d.weap_type == TYPE_BULLET && d.weap_class != CLASS_PISTOL)
        });
        let reload_ms = held.map_or(0, |d| {
            if d.segmented_reload {
                d.reload_start_time + d.reload_time
            } else if d.reload_empty_time > 0 {
                d.reload_empty_time
            } else {
                d.reload_time
            }
        });
        let draw_ms = pistol
            .and_then(def)
            .map_or(0, |p| held.map_or(0, |d| d.drop_time) + p.raise_time);
        // The offhand frag (`offhandClass` 1) with a grenade left.
        let grenade = (1u8..64).find(|&w| {
            holds(w) && rounds(w) > 0 && def(w).is_some_and(|d| d.offhand_class == OFFHAND_FRAG)
        });
        // The brain throws by switching to its frag and holding the
        // trigger; on CoD2 the frag key does both ([`offhand_cmd`]), so
        // the frag reads as in hand from the cmd that asked for it.
        let weapon = match grenade {
            Some(g) if self.own.throwing.contains_key(&slot) => g,
            _ => ws.weapon,
        };
        let vitals = level
            .rt
            .host
            .clients
            .get(slot)
            .map(|c| &c.vitals)
            .copied()
            .unwrap_or_default();
        let dead = vitals.dead || ps.pm_type >= pm_type::DEAD;
        let on_ladder = ps.pm_flags & pmf::LADDER != 0;
        let on_ground = ps.on_ground();
        let origin: [f32; 3] = ps.origin.into();
        let w = &level.world;
        let nav = self.driver.nav.as_ref();
        let enemy_eye =
            enemy.and_then(|e| Some(eye(&level.players.get(e.slot)?.as_ref()?.ps).into()));
        let kept = (self.driver.bots.get(&slot)).map_or(&[][..], |b| b.frags());
        let frags = live_frags(level, slot, kept);
        Some(BotView {
            origin,
            eye_height: ps.view_height_current,
            eye_settled: ps.view_height_current == ps.view_height_target as f32,
            lean_offset: vcod_common::pmove::aim::lean_offset(
                ps.view_angles[1].to_radians(),
                ps.leanf,
            )
            .into(),
            delta_angles: ps.delta_angles,
            view: ps.view_angles,
            gun_offset: self.gun_offset(slot, p),
            weapon,
            weapons_held: ws.held as u64,
            clip: held.map_or(-1, |d| {
                ws.clip.get(d.clip_index).copied().unwrap_or(0) as i16
            }),
            fire_time_ms: held.map_or(0, fire_cycle),
            busy_ms: ws.weapon_time,
            automatic: held.is_some_and(|d| !d.semi_auto && !d.bolt_action),
            has_ads: held.is_some_and(|d| d.aim_down_sight),
            sniper: held.is_some_and(|d| d.name.contains("sniper") || d.name.contains("scope")),
            ads_frac: ws.pos_frac,
            spread_scale: ps.aim_spread_scale,
            speed: ps.velocity.truncate().length(),
            velocity: ps.velocity.into(),
            dead,
            playing: playing(level, slot) && !dead,
            enemy,
            grenade,
            grenade_cooks: grenade.and_then(def).is_some_and(|d| d.cook_off_hold),
            grenade_ready: ws.state == vcod_cod2::pmove::weapon::state::OFFHAND_HOLD,
            frag_near: super::frag_near(ps.origin, &frags, super::FLEE_REACH),
            frag_wait: super::frag_near(ps.origin, &frags, super::FLEE_WAIT),
            frags,
            stand_room: true,
            linked: ps.pm_type == pm_type::NORMAL_LINKED,
            stranded: nav.is_some_and(|g| g.dead_end(origin) || g.pit(origin, &w.spawn_points)),
            on_ladder,
            mounted: self.own.guns.get(&slot).is_some_and(|t| t.manning()),
            ladder_normal: ps.ladder_vec.into(),
            tops_out: true,
            ladder_middle: nav
                .filter(|_| on_ladder)
                .and_then(|g| g.ladder_middle(ps.origin))
                .map(Into::into),
            on_ground,
            // `client_think` steps pmove at the held weapon's scale.
            move_scale: held
                .map(|d| d.move_speed_scale)
                .filter(|&m| m > 0.0)
                .unwrap_or(1.0),
            pistol,
            primaries: [0; 2],
            gun,
            reload_ms,
            draw_ms,
            loaded,
            one_life: level.rt.cvars().get("g_gametype") == "sd",
            survive: super::retreat::Vitals {
                health: vitals.health,
                max_health: vitals.max_health.max(1),
                clip_size: held.map_or(0, |d| d.clip_size.min(i32::from(i16::MAX)) as i16),
                enemy_eye,
                heal: None,
                cover: None,
            },
            ..Default::default()
        })
    }

    /// [`BotView::gun_offset`]: where the last cmd's shots left
    /// (`Cod2Player::fire_angles`, the aim block's sway, bob and gun
    /// spring over the view) off the view that cmd started from, the one
    /// the last tick read. The brain aims by it as by CoD1's reticle.
    fn gun_offset(&self, slot: usize, p: &crate::game::cod2::Cod2Player) -> [f32; 2] {
        let Some(v) = self.own.last_views.get(&slot) else {
            return [0.0; 2];
        };
        let d = |a: f32, b: f32| (a - b + 180.0).rem_euclid(360.0) - 180.0;
        let g = [d(p.fire_angles[0], v[0]), d(p.fire_angles[1], v[1])];
        // A view the cmd turned past what a gun swings (a respawn, a
        // setPlayerAngles) reads no offset.
        if g[0].abs() > 15.0 || g[1].abs() > 15.0 {
            return [0.0; 2];
        }
        g
    }
}

/// The graph's mantle probe ([`crate::nav::MantleProbe`]) under the
/// level's CoD2 movement `rules`: [`mantle_walk`].
pub fn mantle_probe(rules: vcod_cod2::pmove::Rules) -> crate::nav::MantleProbe {
    Arc::new(
        move |world: &vcod_common::collision::CollisionWorld, from: Vec3, yaw: f32| {
            mantle_walk(world, rules, from, yaw)
        },
    )
}

/// Where a CoD2 body standing at `from` and run at the wall along `yaw`
/// stands once it mantles over `world` ([`super::bridge::mantle_walk`],
/// cod2-movement.md 9).
pub fn mantle_walk(
    world: &vcod_common::collision::CollisionWorld,
    rules: vcod_cod2::pmove::Rules,
    from: Vec3,
    yaw: f32,
) -> Option<Vec3> {
    use vcod_common::movetrace::MoveWorld;
    if !rules.mantle_enable || rules.mantle_anims.is_none() {
        return None;
    }
    // 1.3 truncates a yaw to a short (cmd base `cod2_lnxded` 0x8068a04..
    // 0x8068a42); 1.7 rounds ([`super::cod4::cmd_short`]).
    let angle = vcod_common::x87::angle_shorts(yaw);
    let mut old = UserCmd2::default();
    super::bridge::mantle_walk(
        from,
        yaw,
        rules.mantle_check_radius,
        |a, b, mins, maxs, mask| {
            MoveWorld::bare(world)
                .box_trace(a, b, mins, maxs, mask)
                .into()
        },
        |ps: &mut vcod_cod2::pmove::PlayerState, server_time, jump, forward| {
            let cmd = UserCmd2 {
                server_time,
                buttons: if jump { button::JUMP } else { 0 },
                angles: [0, angle, 0],
                forward_move: if forward { 127 } else { 0 },
                ..Default::default()
            };
            vcod_cod2::pmove::player_step(ps, &cmd, &mut old, MoveWorld::bare(world), rules, 1.0);
        },
    )
}

/// The nearest `p` comes to the segment `a` to `b`.
fn segment_dist(a: Vec3, b: Vec3, p: Vec3) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
    (a + ab * t).distance(p)
}

/// Where a smoke grenade thrown from `from` at an enemy at `enemy` is
/// meant to land: on the line between, [`SMOKE_OUT`] or a third of the
/// way out, whichever is further, and [`SMOKE_SHORT`] short of him at
/// least.
fn smoke_point(from: [f32; 3], enemy: [f32; 3]) -> [f32; 3] {
    let (from, enemy) = (Vec3::from(from), Vec3::from(enemy));
    let d = from.distance(enemy);
    let out = (d / 3.0).max(SMOKE_OUT).min(d - SMOKE_SHORT).max(0.0);
    (from + (enemy - from).normalize_or_zero() * out).into()
}

/// The ms between a weapon's shots as the brain reads them
/// ([`BotView::fire_time_ms`]): CoD2 rechambers a bolt rifle after its
/// `fireTime` for `rechamberTime` (`PM_Weapon`'s state 3), so a kar98k's
/// cycle is 1330 ms, not its 330 ms `fireTime`. The shotgun pumps the same
/// way but stays a close gun: read as a bolt rifle the brain would back
/// away inside 300 units.
fn fire_cycle(d: &vcod_cod2::pmove::weapon::WeaponParams) -> i32 {
    if d.bolt_action && d.weap_class == CLASS_RIFLE {
        d.fire_time + d.rechamber_time
    } else {
        d.fire_time
    }
}

/// How long a bot holds its breath down a scope before it lets go: short
/// of `player_breath_hold_time`'s 4.5 s, whose gasp would swing the scope
/// at 4.5 times its sway.
const BREATH_HOLD_MS: i32 = 3000;

/// The breath as the playerstate holds it: `pm_flags` 0x4000 and
/// `holdBreathTimer`.
#[derive(Clone, Copy)]
struct Breath {
    held: bool,
    timer: i32,
}

/// Whether the bot's cmd holds its breath (`+holdbreath`, cod2-movement.md
/// 18) when `aiming`, fully down a scope (`adsOverlayReticle`,
/// `update_hold_breath`'s test) with the sight button down and an enemy in
/// sight: from a breath recovered (timer 0) until [`BREATH_HOLD_MS`].
/// vcod's own rule.
fn hold_breath(b: Breath, aiming: bool) -> bool {
    aiming
        && if b.held {
            b.timer < BREATH_HOLD_MS
        } else {
            b.timer == 0
        }
}

/// The weapon a bot answers `weapon_<menu>` with: of those the menu offers
/// and the cvars allow, one the fewest of `carried` (the other bots'
/// picks) are, drawn among the ties off `roll`.
fn spread_pick(
    menu: &str,
    carried: &[&str],
    allowed: &dyn Fn(&str) -> bool,
    roll: u64,
) -> Option<&'static str> {
    let open: Vec<&'static str> = super::menu_weapons(&WEAPON_MENUS_COD2, menu)?
        .filter(|(_, cvar)| allowed(cvar))
        .map(|(w, _)| *w)
        .collect();
    let count = |w: &str| carried.iter().filter(|c| **c == w).count();
    let least = open.iter().map(|w| count(w)).min()?;
    let ties: Vec<&'static str> = open.into_iter().filter(|w| count(w) == least).collect();
    // The bot's state may hold only its 31-bit seed: mixed, so the high
    // bits draw too.
    let r = roll.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 33;
    Some(ties[r as usize % ties.len()])
}

/// Whether CoD2's pmove event `e` is a sound of the feet: a footstep run,
/// walked or prone, a ladder rung's (a run's), or a landing, soft or hurt;
/// `Some(false)`, CoD2 having no sprint.
pub(crate) fn step_event(e: i32) -> Option<bool> {
    use vcod_cod2::pmove::ev;
    let size = ev::FOOTSTEP_WALK - ev::FOOTSTEP_RUN;
    ((ev::FOOTSTEP_RUN..ev::JUMP).contains(&e)
        || (ev::LANDING..ev::LANDING_PAIN + size).contains(&e))
    .then_some(false)
}

/// A client playing in the world: `pm_type` normal or linked.
fn playing(level: &Cod2Level, slot: usize) -> bool {
    level
        .players
        .get(slot)
        .and_then(Option::as_ref)
        .is_some_and(|p| matches!(p.ps.pm_type, pm_type::NORMAL | pm_type::NORMAL_LINKED))
}

/// The last hit on the client in `slot`, bot or not, as [`BotView::hurt`]
/// holds it: by the client `finishPlayerDamage` last named, at the time it
/// named him, along `Cod2Player::damage_dir`.
pub(crate) fn hit_on(level: &Cod2Level, slot: usize) -> Option<super::Hurt> {
    let p = level.players.get(slot)?.as_ref()?;
    let (a, at) = p.last_attacker?;
    let dir = p.damage_dir().unwrap_or(Vec3::ZERO).to_array();
    super::hurt_of(Some((a, at, dir)), level.level_time(), |a| {
        playing(level, a)
    })
}

/// The stance the last `EV_STANCE_FORCE_*` in `ps`'s ring past
/// `eventSequence` `from` sets: `Some(true)` crouch, `Some(false)` stand.
/// `EV_STANCE_FORCE_PRONE` is left to the brain.
fn forced_stance(ps: &vcod_cod2::pmove::PlayerState, from: i32) -> Option<bool> {
    use vcod_cod2::pmove::ev;
    let seq = ps.event_sequence;
    (from.max(seq - 4)..seq)
        .rev()
        .find_map(|i| match ps.events[(i & 3) as usize] {
            ev::STANCE_FORCE_CROUCH => Some(true),
            ev::STANCE_FORCE_STAND => Some(false),
            _ => None,
        })
}

/// The body in `slot` as the driver's team passes read it. A client
/// killed this frame keeps `pm_type` normal until its end frame; the
/// vitals already say dead, and the yields walk round no corpse.
pub(crate) fn body(level: &Cod2Level, slot: usize) -> Option<super::driver::Body> {
    let p = level.players.get(slot)?.as_ref()?;
    let dead = level
        .rt
        .host
        .clients
        .get(slot)
        .map(|c| &c.vitals)
        .is_some_and(|v| v.dead);
    Some(super::driver::Body {
        origin: p.ps.origin,
        velocity: p.ps.velocity,
        yaw: p.ps.view_angles[1],
        playing: playing(level, slot) && !dead,
        on_ground: p.ps.on_ground(),
        on_ladder: p.ps.pm_flags & pmf::LADDER != 0,
    })
}

/// What the cover search reads of the bot in `slot` and its `threat`:
/// CoD2's standing lean is 0.5, as 1.5's (`PM_UpdateLean`,
/// `vcod_cod2::pmove`).
pub(crate) fn cover_body(
    level: &Cod2Level,
    slot: usize,
    threat: usize,
) -> Option<super::driver::CoverBody> {
    let me = level.players.get(slot)?.as_ref()?;
    let threat = level.players.get(threat)?.as_ref()?;
    Some(super::driver::CoverBody {
        origin: me.ps.origin,
        threat_eye: eye(&threat.ps),
        mask: vcod_cod2::pmove::MASK_PLAYERSOLID,
    })
}

/// The body in `slot` as the follower reads it
/// ([`super::bridge::follower_body`]).
pub(crate) fn move_ps(level: &Cod2Level, slot: usize) -> Option<vcod_common::pmove::PlayerState> {
    let p = level.players.get(slot)?.as_ref()?;
    Some(super::bridge::follower_body(
        &p.ps,
        level.level_time(),
        GRAPH_RULES,
    ))
}

/// Whether the body in `slot` is mid-climb (`pm_flags` 4).
pub(crate) fn climbing(level: &Cod2Level, slot: usize) -> bool {
    (level.players.get(slot).and_then(Option::as_ref))
        .is_some_and(|p| p.ps.pm_flags & vcod_cod2::pmove::pmf::MANTLE != 0)
}

/// The live frags of the bot in `slot`, its own and those it notices
/// ([`super::notices_frag`]), as the CoD1 driver fills [`BotView::frags`].
fn live_frags(level: &Cod2Level, slot: usize, kept: &[super::LiveFrag]) -> Vec<super::LiveFrag> {
    let Some(p) = level.players.get(slot).and_then(Option::as_ref) else {
        return Vec::new();
    };
    let eye = eye(&p.ps);
    let w = &level.world.collision;
    let frags = (level.combat.missiles.iter())
        .filter(|m| !m.rocket && m.exploded_at.is_none())
        .filter_map(|m| {
            let d = level.combat.weapons.get(usize::from(m.weapon))?.as_ref()?;
            (d.explosion_radius > 0 && d.explosion_inner_damage > 0).then_some(super::LiveFrag {
                id: m.id,
                at: m.origin,
                blast: d.explosion_radius as f32,
                known: m.owner == Some(slot),
            })
        });
    super::live_frags(frags, kept, |o| {
        super::notices_frag(eye, p.ps.view_angles[1], o, |a, b| {
            w.shot_trace(a, b).fraction >= 1.0
        })
    })
}

/// [`BotView::lob`] for the bot in `slot` throwing frag `weapon` at
/// `target`, flown by [`super::lob`], its traces added to `traces`. With
/// friendly fire on, none while a live teammate stands within the radius
/// of `target`.
pub(crate) fn lob_probe(
    level: &Cod2Level,
    slot: usize,
    weapon: u8,
    target: [f32; 3],
    teams: &[i32],
    traces: &mut u32,
) -> Option<[f32; 2]> {
    let p = level.players.get(slot)?.as_ref()?;
    let def = level.combat.weapons.get(usize::from(weapon))?.as_ref()?;
    let radius = def.explosion_radius as f32;
    let target = Vec3::from(target);
    let (mine, mates) = (teams.get(slot).copied(), mates_at_risk(level, slot, teams));
    if super::mate_in_blast(mine, mates, target, radius) {
        return None;
    }
    let bodies = bodies_beside(level, slot, super::LOB_BODY_GROW);
    let throw = frag_lob(&p.ps, &p.ws, def, bodies);
    super::lob_counted(
        &|a, b| level.combat.missile_world_trace(a, b),
        &throw,
        target,
        traces,
    )
}

/// [`BotView::lob`] for the bot in `slot` throwing frag `weapon` away
/// about `yaw`, looked for by [`super::away`], its traces added to
/// `traces`. With friendly fire on, a throw that bursts by a live teammate
/// is not clear. The other bodies' own
/// boxes are in its way, not grown as [`lob_probe`]'s are: a teammate close
/// enough to stand inside a grown one shut every way out.
pub(crate) fn away_probe(
    level: &Cod2Level,
    slot: usize,
    weapon: u8,
    yaw: f32,
    teams: &[i32],
    traces: &mut u32,
) -> Option<[f32; 2]> {
    let p = level.players.get(slot)?.as_ref()?;
    let def = level.combat.weapons.get(usize::from(weapon))?.as_ref()?;
    let throw = frag_lob(&p.ps, &p.ws, def, bodies_beside(level, slot, 0.0));
    let (mine, mates) = (teams.get(slot).copied(), mates_at_risk(level, slot, teams));
    super::away(
        &|a, b| level.combat.missile_world_trace(a, b),
        &throw,
        yaw,
        &|burst| super::mate_in_blast(mine, mates.iter().copied(), burst, throw.radius),
        traces,
    )
}

/// The boxes of the live players but `slot`, `grow` larger all round.
fn bodies_beside(level: &Cod2Level, slot: usize, grow: f32) -> Vec<(Vec3, Vec3)> {
    let grow = Vec3::splat(grow);
    (level.players.iter().enumerate())
        .filter(|&(i, _)| i != slot && playing(level, i))
        .filter_map(|(_, o)| {
            let ps = &o.as_ref()?.ps;
            let (lo, hi) = ps.stance_box();
            Some((ps.origin + lo - grow, ps.origin + hi + grow))
        })
        .collect()
}

/// With friendly fire on, the live players but `slot` a blast may not
/// reach, as [`super::mate_in_blast`] reads them.
fn mates_at_risk(level: &Cod2Level, slot: usize, teams: &[i32]) -> Vec<(i32, Vec3)> {
    if crate::game::builtins::cvar::atoi(level.rt.cvars().get("scr_friendlyfire")) == 0 {
        return Vec::new();
    }
    (level.players.iter().enumerate())
        .filter(|&(i, _)| i != slot && playing(level, i))
        .filter_map(|(i, o)| Some((*teams.get(i)?, o.as_ref()?.ps.origin)))
        .collect()
}

/// The lob probe's throw ([`super::Lob`]) of grenade `def` (a frag or a
/// smoke) by the player in `ps` and `ws`, past `bodies`.
pub(crate) fn frag_lob(
    ps: &vcod_cod2::pmove::PlayerState,
    ws: &vcod_cod2::pmove::weapon::WeaponState,
    def: &vcod_cod2::pmove::weapon::WeaponParams,
    bodies: Vec<(Vec3, Vec3)>,
) -> super::Lob {
    let (fuse_ms, fuse_early_ms) =
        super::fuse_window(def.fuse_time, def.cook_off_hold, ws.grenade_time_left);
    let smoke = def.offhand_class == OFFHAND_SMOKE;
    super::Lob {
        from: eye(ps),
        thrower: ps.origin,
        speed: def.projectile_speed as f32,
        speed_up: def.projectile_speed_up as f32,
        speed_forward: 0.0,
        // A smoke's lob is found once, up to 3 s before it goes.
        velocity: if smoke { Vec3::ZERO } else { ps.velocity },
        fuse_ms,
        fuse_early_ms,
        aim_ms: def.fuse_time,
        radius: def.explosion_radius as f32,
        bodies,
        // `G_BounceMissile` reads a surface type past the table's last as
        // its last (cod2-combat.md 9.4); a frag is gone on a no-impact face.
        bounce: std::array::from_fn(|t| {
            let t = t.min(22);
            (def.parallel_bounce[t], def.perpendicular_bounce[t])
        }),
        gone: vcod_common::clipmap::SURF_NOIMPACT,
        lands: smoke,
    }
}

/// The cmd the brain's asks for, in CoD2's bits, and the frag throw's
/// state to keep: the brain throws as on CoD1, switching to the frag and
/// holding the trigger until the release; CoD2's frag is offhand, its key
/// (0x10000) the drop, the pullback and the hold at once, and its release
/// the throw (`PM_Weapon`'s states 12 to 15). So while the brain asks for
/// the frag the weapon byte stays on the gun in hand, the key is held from
/// the ask until the brain has held the trigger and let it go, and the
/// trigger itself goes nowhere. `throwing` is the last cmd's state; the
/// returned one is `None` once the brain asks for the frag no more.
pub fn offhand_cmd(
    cmd: &UserCmd,
    grenade: Option<u8>,
    held: u8,
    throwing: Option<bool>,
) -> (UserCmd2, Option<bool>) {
    let mut c = to_cmd2(cmd);
    let Some(g) = grenade.filter(|&g| cmd.weapon == g) else {
        return (c, None);
    };
    c.weapon = held;
    let trigger = c.buttons & button::ATTACK != 0;
    c.buttons &= !(button::ATTACK | button::ADS);
    let (key, armed) = super::bridge::frag_key(trigger, throwing);
    if key {
        c.buttons |= vcod_cod2::pmove::weapon::key::FRAG;
    }
    c.off_hand_index = g;
    (c, Some(armed))
}

/// CoD2's bits for the CoD1 keys (cod2-movement.md 3, the client's
/// `CL_CmdButtons` map): the attack, melee, use and sight to 0x1, 0x4, 0x8
/// and 0x1000; reload, the leans and the two stances to 0x10, 0x40/0x80
/// and 0x100/0x200; a jump is 0x400.
const BUTTONS: super::bridge::Buttons = super::bridge::Buttons {
    attack: button::ATTACK as u32,
    melee: 0x4,
    use_key: 0x8,
    ads: button::ADS as u32,
    reload: 0x10,
    lean_left: button::LEAN_LEFT as u32,
    lean_right: button::LEAN_RIGHT as u32,
    prone: button::PRONE as u32,
    crouch: button::CROUCH as u32,
    jump: button::JUMP as u32,
    sprint: 0,
};

/// A CoD1 usercmd in CoD2's bits ([`BUTTONS`]); the moves and angles go
/// as they are.
pub fn to_cmd2(cmd: &UserCmd) -> UserCmd2 {
    UserCmd2 {
        server_time: cmd.server_time,
        buttons: super::bridge::cmd_buttons(cmd, &BUTTONS) as i32,
        weapon: cmd.weapon,
        off_hand_index: 0,
        angles: cmd.angles,
        forward_move: cmd.forward,
        right_move: cmd.right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::msg;

    /// The last forced stance in the ring past the mark wins; events at or
    /// before it, or rolled out of the four slots, are not read again.
    #[test]
    fn a_forced_stance_reads_the_ring_past_the_mark() {
        use vcod_cod2::pmove::ev;
        let mut ps = vcod_cod2::pmove::PlayerState::spawn(Vec3::ZERO, 0.0, 0);
        let push = |ps: &mut vcod_cod2::pmove::PlayerState, e: i32| {
            ps.events[(ps.event_sequence & 3) as usize] = e;
            ps.event_sequence += 1;
        };
        assert_eq!(forced_stance(&ps, 0), None);
        push(&mut ps, ev::STANCE_FORCE_CROUCH);
        push(&mut ps, 1);
        assert_eq!(forced_stance(&ps, 0), Some(true));
        assert_eq!(forced_stance(&ps, 1), None, "read last tick");
        push(&mut ps, ev::STANCE_FORCE_STAND);
        assert_eq!(forced_stance(&ps, 0), Some(false));
        for _ in 0..4 {
            push(&mut ps, 1);
        }
        assert_eq!(forced_stance(&ps, 0), None, "rolled out of the ring");
    }

    /// Four shooting bots on mp_toujane `dm` for a minute or two: every one
    /// spawns through the stock menus, runs the graph, and somebody kills
    /// somebody else. Needs `COD2_DIR`; without it the test passes.
    #[test]
    fn cod2_bots_join_roam_and_fight_on_mp_toujane() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let slots = sv.add_bots(4, true);
        assert_eq!(slots.len(), 4);
        sv.bots_mut().unwrap().wait_for_graph();
        let mut mantles = 0;
        let mut mantling = [false; 4];
        let mut walked = [0.0f32; 4];
        let mut last: [Option<Vec3>; 4] = [None; 4];
        let mut hits_felt = 0;
        // A minute, or two if nobody has mantled by then: which routes cross
        // a mantle edge rides the weapons drawn.
        for tick in 1..=2400u64 {
            if tick > 1200 && mantles > 0 {
                break;
            }
            sv.tick_frames(now + std::time::Duration::from_millis(50 * tick), 1);
            // A hit felt names another bot and a direction.
            let bots = sv.bots_mut().unwrap();
            for (slot, (_, hit)) in &bots.own.hits {
                if let Some((a, at, dir)) = hit
                    && *at == bots.own.last_tick
                {
                    assert_ne!(a, slot);
                    assert!(slots.contains(a));
                    assert!((Vec3::from(*dir).length() - 1.0).abs() < 1e-3, "{dir:?}");
                    hits_felt += 1;
                }
            }
            let level = sv.level().unwrap();
            for (i, &slot) in slots.iter().enumerate() {
                let p = level.players[slot].as_ref().unwrap();
                if !level.playing(slot) {
                    last[i] = None;
                    continue;
                }
                if let Some(was) = last[i] {
                    walked[i] += (p.ps.origin - was).truncate().length().min(50.0);
                }
                let m = p.ps.pm_flags & pmf::MANTLE != 0;
                if m && !mantling[i] {
                    mantles += 1;
                }
                mantling[i] = m;
                last[i] = Some(p.ps.origin);
            }
        }
        let level = sv.level().unwrap();
        let aborts: Vec<_> = level
            .rt
            .aborts()
            .into_iter()
            .filter(|e| !e.contains("record cap"))
            .collect();
        assert!(aborts.is_empty(), "{aborts:?}");
        assert!(walked.iter().all(|&d| d > 1000.0), "walked {walked:?}");
        let kills = level
            .rt
            .script_log()
            .iter()
            .filter(|l| {
                let f: Vec<&str> = l.split(';').collect();
                f[0] == "K" && f.len() >= 13 && f[6] != "-1" && f[6] != f[2]
            })
            .count();
        assert!(kills > 0, "no kills in a minute");
        assert!(hits_felt > 0, "no hit felt");
        // The graph's mantle edges, and bots that climb them.
        let g = sv.bots_mut().unwrap().graph().unwrap().clone();
        assert!(
            g.edges_where(|k| k.mantle).count() > 100,
            "{} mantle edges",
            g.edges_where(|k| k.mantle).count()
        );
        assert!(
            mantles > 0,
            "no bot mantled, walked {walked:?} kills {kills}"
        );
    }

    /// Four shooting bots on mp_toujane `tdm` until one yells: its `mr` on
    /// a quick-message menu runs `_quickmessages.gsc`'s `doQuickMessage`,
    /// the one stock script that sets the `talkingicon` head icon
    /// (`bots::yell`). Needs `COD2_DIR`; without it the test passes.
    #[test]
    fn a_fighting_cod2_bot_yells_a_stock_quick_message() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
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
        let slots = sv.add_bots(4, true);
        sv.bots_mut().unwrap().wait_for_graph();
        // A yell is a roll (`bots::yell`); five minutes give a few dozen.
        for tick in 1..=6000u64 {
            sv.tick_frames(now + std::time::Duration::from_millis(50 * tick), 1);
            let level = sv.level_mut().unwrap();
            if slots
                .iter()
                .any(|&s| level.rt.client_field(s, "headicon").as_deref() == Some("talkingicon"))
            {
                return;
            }
        }
        panic!("five minutes of tdm on mp_toujane and no bot yelled");
    }

    /// mp_decoy's pit at (8650, -12570, -530) lies 35 to 55 under the
    /// ledges round it. Its way out were leaps, which a CoD2 bot never
    /// jumps (no lip probe, `BotWorld::PMOVE_PROBES` off); built without
    /// the lip ([`LIP`]) the graph keeps no leap and the pit a plain jump
    /// up out of it. Needs `COD2_DIR`.
    #[test]
    fn a_cod2_graph_keeps_no_leap_and_a_jump_out_of_decoys_pit() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
                map: "mp_decoy".into(),
                gametype: "tdm".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        sv.add_bots(1, false);
        sv.bots_mut().unwrap().wait_for_graph();
        sv.tick_frames(now + std::time::Duration::from_millis(50), 1);
        let g = sv.bots_mut().unwrap().graph().unwrap().clone();
        assert!(
            g.edges_where(|k| k.leap).next().is_none(),
            "{} leaps",
            g.edges_where(|k| k.leap).count()
        );
        let pit = |p: Vec3| (p.x - 8650.0).hypot(p.y + 12570.0) < 100.0 && p.z < -505.0;
        let out = g
            .edges_where(|k| k.jump)
            .any(|(a, b)| pit(g.nodes[a as usize]) && g.nodes[b as usize].z > -500.0);
        assert!(out, "no jump out of the pit");
    }

    /// A bot climbs a wall in its way once, however the graph takes it over:
    /// mp_burgundy's `MANTLE_OVER` walls at (-478, 2207, 28), up a jump edge
    /// onto the top pmove carries it past, and at (-608, 2726, 39), down a
    /// mantle edge to a node short of where the climb lets it down. Turned
    /// back at the wall behind it, the bot climbed to and fro, seven times at
    /// the first. Needs `COD2_DIR`.
    #[test]
    fn a_bot_carried_over_a_wall_does_not_climb_back() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
                map: "mp_burgundy".into(),
                gametype: "dm".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let slot = sv.add_bots(1, false)[0];
        sv.bots_mut().unwrap().wait_for_graph();
        let mut tick = 0;
        let mut step = |sv: &mut crate::cod2::Cod2Server| {
            tick += 1;
            sv.tick_frames(now + std::time::Duration::from_millis(50 * tick), 1);
        };
        let mut life = 0;
        while life < 20 {
            step(&mut sv);
            life += u32::from(sv.level().unwrap().playing(slot));
        }
        for (from, to) in [
            ([-480.6, 2173.5, 0.9], [-440.4, 2240.1, 0.1]),
            ([-608.0, 2759.4, -0.1], [-642.4, 2685.2, -3.2]),
        ] {
            let p = sv.level_mut().unwrap().players[slot].as_mut().unwrap();
            (p.ps.origin, p.ps.velocity) = (from.into(), Vec3::ZERO);
            let bots = sv.bots_mut().unwrap();
            bots.driver.paths.remove(&slot);
            (bots.bots_mut().get_mut(&slot).unwrap()).force_goal(Some(to));
            let (mut climbs, mut climbing) = (0, false);
            let there = (0..160).any(|_| {
                step(&mut sv);
                let ps = &sv.level().unwrap().players[slot].as_ref().unwrap().ps;
                let climbs_now = ps.pm_flags & vcod_cod2::pmove::pmf::MANTLE != 0;
                climbs += u32::from(climbs_now && !climbing);
                climbing = climbs_now;
                ps.on_ground() && ps.origin.distance(to.into()) < 24.0
            });
            assert!(there, "{from:?}: not there after {climbs} climbs");
            assert_eq!(climbs, 1, "{from:?}: climbed to and fro");
        }
    }

    /// A bot gets up the ladders it once hung on: mp_railyard's turned one at
    /// (-1184, -95), where a corner keeps it 10 off the middle of the rungs,
    /// and mp_matmata's at (3488, 5692), with a rail 21 over the head. Needs
    /// `COD2_DIR`.
    #[test]
    fn a_bot_gets_up_a_turned_ladder_and_one_with_a_rail() {
        let rail = [
            [3488.0, 5720.0, 6.2],
            [3460.0, 5696.0, 3.6],
            [3432.0, 5664.0, 0.0],
            [3481.0, 5758.0, 7.7],
            [3456.0, 5760.0, 4.2],
        ];
        for (map, starts, to) in [
            (
                "mp_railyard",
                &[[-1184.0, -94.5, 0.0]][..],
                [-1150.7, -131.6, 166.1],
            ),
            ("mp_matmata", &rail[..], [3602.7, 5719.2, 129.1]),
        ] {
            let Some(fs) = vcod_common::testing::cod2_fs() else {
                return;
            };
            let now = std::time::Instant::now();
            let mut sv = crate::cod2::Cod2Server::new(
                crate::cod2::Cod2Config {
                    map: map.into(),
                    gametype: "dm".into(),
                    hostname: "bots".into(),
                    max_clients: 8,
                    gametype_script: None,
                },
                3,
                now,
            );
            sv.load(Some(std::rc::Rc::new(fs))).unwrap();
            let slot = sv.add_bots(1, false)[0];
            sv.bots_mut().unwrap().wait_for_graph();
            let mut tick = 0;
            let mut step = |sv: &mut crate::cod2::Cod2Server| {
                tick += 1;
                sv.tick_frames(now + std::time::Duration::from_millis(50 * tick), 1);
            };
            let mut life = 0;
            while life < 20 {
                step(&mut sv);
                life += u32::from(sv.level().unwrap().playing(slot));
            }
            for &from in starts {
                let p = sv.level_mut().unwrap().players[slot].as_mut().unwrap();
                (p.ps.origin, p.ps.velocity) = (from.into(), Vec3::ZERO);
                let bots = sv.bots_mut().unwrap();
                bots.driver.paths.remove(&slot);
                (bots.bots_mut().get_mut(&slot).unwrap()).force_goal(Some(to));
                let up = (0..100).any(|_| {
                    step(&mut sv);
                    let ps = &sv.level().unwrap().players[slot].as_ref().unwrap().ps;
                    ps.on_ground() && ps.origin.distance(to.into()) < 40.0
                });
                assert!(up, "{map}: never up from {from:?}");
            }
        }
    }

    /// On a mantle edge with the climb on offer, the jump key goes down only
    /// while the brain walks the edge: not with its keys off the path (a
    /// fight's footwork, a held cover spot), nor with a frag up. A bot on
    /// mp_toujane fought with the back key down under the ledge at (1539,
    /// 1696, 66), and climbed it and came off backwards six times. Needs
    /// `COD2_DIR`.
    #[test]
    fn a_bot_off_its_path_does_not_climb_the_edge() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let slot = sv.add_bots(1, false)[0];
        for tick in 1..100 {
            sv.tick_frames(now + std::time::Duration::from_millis(50 * tick), 1);
        }
        let ps = &mut sv.level_mut().unwrap().players[slot].as_mut().unwrap().ps;
        ps.mantle.flags |= vcod_cod2::pmove::mantle::flag::HINT;
        assert!(ps.on_ground());
        let mut bots = std::mem::replace(sv.bots_mut().unwrap(), Cod2Bots::new(true));
        let level = sv.level().unwrap();
        let view = bots.view(level, slot, None).unwrap();
        let mut jumps = |fight_keys: bool, stage: crate::bots::Stage| {
            bots.own.mantling.insert(slot, false);
            let bot = bots.driver.bots.get_mut(&slot).unwrap();
            (bot.fight_keys, bot.stage) = (fight_keys, stage);
            let cmds = bots.cmd(level, slot, msg::NULL_USERCMD, &view).unwrap();
            cmds.iter().any(|c| c.buttons & button::JUMP != 0)
        };
        assert!(jumps(false, crate::bots::Stage::Wander), "on its path");
        assert!(!jumps(true, crate::bots::Stage::Wander), "in a fight");
        assert!(!jumps(false, crate::bots::Stage::ToGrenade), "in a throw");
    }

    /// mp_trainstation's first `hq` radio sits at (7680.83, -3602.28, 18)
    /// (`hq.gsc`), 50 over the floor beside it: the graph's nearest node
    /// to it is a platform out of the capture's reach, and a bot sent
    /// there paced short of the radio for whole rounds. Its stand is a
    /// node the capture counts (within `level.radioradius` 120, in three
    /// dimensions, and `level.zradioradius` 72 up or down). Needs
    /// `COD2_DIR`.
    #[test]
    fn a_cod2_radio_stand_is_inside_the_capture() {
        use crate::bots::{RADIO_HEIGHT_COD2, RADIO_MARGIN};
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
                map: "mp_trainstation".into(),
                gametype: "hq".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        sv.add_bots(1, false);
        sv.bots_mut().unwrap().wait_for_graph();
        sv.tick_frames(now + std::time::Duration::from_millis(50), 1);
        let bots = sv.bots_mut().unwrap();
        let g = bots.graph().expect("the graph").clone();
        let at = Vec3::new(7680.83, -3602.28, 18.0);
        let counts = |p: Vec3| {
            (p - at).truncate().length() < 120.0 - RADIO_MARGIN
                && (p.z - at.z).abs() < RADIO_HEIGHT_COD2 - RADIO_MARGIN
        };
        let near = g.nodes[g.nearest(at.to_array()).unwrap() as usize];
        assert!(!counts(near), "nearest node {near:?}");
        let stand = Vec3::from(bots.driver.radio_stand(
            at.to_array(),
            120.0 - 2.0 * RADIO_MARGIN,
            RADIO_HEIGHT_COD2 - RADIO_MARGIN,
        ));
        assert!(counts(stand), "stand {stand:?}");
        assert!(stand.distance(at) <= 120.0, "stand {stand:?}");
    }

    /// Two bots that do not shoot on mp_toujane `sd`: the attacker plants
    /// in a bombzone (`trigger_use_touch`, held through the script's
    /// `linkTo`) and the defender defuses. Needs `COD2_DIR`.
    #[test]
    fn cod2_bots_plant_and_defuse_on_mp_toujane() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "sd".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        sv.add_bots(2, false);
        sv.bots_mut().unwrap().wait_for_graph();
        let actions = |sv: &crate::cod2::Cod2Server| -> Vec<String> {
            let log = sv.level().unwrap().rt.script_log();
            log.iter()
                .filter_map(|l| {
                    let f: Vec<&str> = l.trim_end().split(';').collect();
                    (f[0] == "A" && f.len() >= 6).then(|| f[5].to_string())
                })
                .collect()
        };
        let mut seen = Vec::new();
        for tick in 1..=2400u64 {
            let at = now + std::time::Duration::from_millis(50 * tick);
            // The round's `map_restart` runs off the console.
            sv.drain_console(at);
            sv.tick_frames(at, 1);
            seen.extend(actions(&sv));
            if seen.iter().any(|a| a == "bomb_defuse") {
                break;
            }
        }
        assert!(seen.iter().any(|a| a == "bomb_plant"), "{seen:?}");
        assert!(seen.iter().any(|a| a == "bomb_defuse"), "{seen:?}");
    }

    /// The brain's frag throw on CoD2's offhand key: the key goes down with
    /// the ask, stays down through the brain's held trigger and comes up
    /// with its release (the throw); the weapon byte stays on the gun.
    #[test]
    fn a_frag_throw_holds_the_offhand_key_until_the_release() {
        let ask = |buttons: u8| UserCmd {
            weapon: 9,
            buttons,
            ..msg::NULL_USERCMD
        };
        let frag = vcod_cod2::pmove::weapon::key::FRAG;
        let (c, t) = offhand_cmd(&ask(0), Some(9), 3, None);
        assert_eq!((c.weapon, c.off_hand_index, c.buttons), (3, 9, frag));
        assert_eq!(t, Some(false));
        let (c, t) = offhand_cmd(&ask(msg::BUTTON_ATTACK), Some(9), 3, t);
        assert_eq!((c.buttons, t), (frag, Some(true)));
        let (c, t) = offhand_cmd(&ask(0), Some(9), 3, t);
        assert_eq!((c.buttons, t), (0, Some(true)));
        let rifle = UserCmd {
            weapon: 3,
            buttons: msg::BUTTON_ATTACK,
            ..msg::NULL_USERCMD
        };
        let (c, t) = offhand_cmd(&rifle, Some(9), 3, t);
        assert_eq!((c.weapon, c.buttons, t), (3, button::ATTACK, None));
    }

    /// The cloud lands on the line to the enemy, and a line through it
    /// is blocked only while it is thick.
    #[test]
    fn a_smoke_cloud_lands_between_and_blocks_for_its_life() {
        let at = smoke_point([0.0; 3], [900.0, 0.0, 0.0]);
        assert_eq!(at, [300.0, 0.0, 0.0]);
        assert_eq!(smoke_point([0.0; 3], [400.0, 0.0, 0.0]), [250.0, 0.0, 0.0]);
        let mut b = Cod2Bots::new(true);
        b.own.clouds.push((Vec3::from(at), 1000));
        let (eye, far) = (Vec3::new(0.0, 0.0, 60.0), Vec3::new(900.0, 0.0, 60.0));
        assert!(!b.smoked(eye, far, 1000 + SMOKE_FORM_MS - 50));
        assert!(b.smoked(eye, far, 1000 + SMOKE_FORM_MS));
        assert!(!b.smoked(eye, Vec3::new(0.0, 900.0, 60.0), 1000 + SMOKE_FORM_MS));
        assert!(!b.smoked(eye, far, 1000 + SMOKE_GONE_MS));
    }

    /// A bot on mp_toujane `dm` with a foe that cannot shoot pinned 600
    /// off in clear sight, hurt under half its health, starts a retreat and
    /// throws its smoke grenade at the line to the foe ([`Self::smokes`]).
    /// Needs `COD2_DIR`.
    #[test]
    fn a_hurt_bot_with_a_foe_in_sight_throws_its_smoke() {
        use crate::bots::gun::floor_spot;
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let slots = sv.add_bots(2, true);
        let (thrower, foe) = (slots[0], slots[1]);
        sv.bots_mut().unwrap().wait_for_graph();
        // Eyes off: the pinned thrower spots its still foe at once, not by chance.
        for b in sv.bots_mut().unwrap().bots_mut().values_mut() {
            b.eyes = false;
        }
        let at = |t: u64| now + std::time::Duration::from_millis(50 * t);
        let mut tick = 0;
        let playing = |sv: &crate::cod2::Cod2Server| {
            let l = sv.level().unwrap();
            l.playing(thrower) && l.playing(foe)
        };
        while tick < 400 && !playing(&sv) {
            tick += 1;
            sv.tick_frames(at(tick), 1);
        }
        // A graph node with a floor 600 off in clear sight from its eye.
        let g = sv.bots_mut().unwrap().graph().unwrap().clone();
        let level = sv.level_mut().unwrap();
        let w = &level.world.collision;
        let eye = Vec3::Z * 60.0;
        let (from, to) = (g.nodes.iter())
            .find_map(|&n| {
                (0..8).find_map(|k| {
                    let (s, c) = (k as f32 * 45.0).to_radians().sin_cos();
                    let to = floor_spot(
                        w,
                        n + Vec3::new(c, s, 0.0) * 600.0,
                        vcod_cod2::pmove::MASK_PLAYERSOLID,
                    )?;
                    let clear = w.shot_trace(n + eye, to + eye).fraction >= 1.0;
                    (clear && (to.z - n.z).abs() < 16.0).then_some((n, to))
                })
            })
            .expect("a node with a floor 600 off in sight");
        let pin = |sv: &mut crate::cod2::Cod2Server, slot: usize, to: Vec3| {
            let p = sv.level_mut().unwrap().players[slot].as_mut().unwrap();
            p.ps.origin = to + Vec3::Z;
            p.ps.velocity = Vec3::ZERO;
        };
        for k in 0..400 {
            tick += 1;
            // Dried every tick: the foe rearmed once and shot the thrower dead mid-throw.
            sv.level_mut().unwrap().rt.with_host(|host, _| {
                let ammo = &mut host.clients[foe].ammo;
                ammo.clip.iter_mut().for_each(|c| *c = 0);
                ammo.ammo.iter_mut().for_each(|a| *a = 0);
            });
            pin(&mut sv, foe, to);
            if k < 40 {
                pin(&mut sv, thrower, from);
            } else if k == 40 {
                let level = sv.level_mut().unwrap();
                level.rt.host.clients[thrower].vitals.health = 30;
            }
            sv.tick_frames(at(tick), 1);
            if sv.bots_mut().unwrap().smokes() > 0 {
                return;
            }
        }
        panic!("no smoke thrown from {from} at {to}");
    }

    /// A frag turned away on mp_toujane goes off clear of its thrower: in
    /// the corner at (540, 1570, 4) the throw straight up and behind struck
    /// the wall 150 off and lay there, and on the roof at (1067, 1642, 156)
    /// it came back down beside him. Needs `COD2_DIR`.
    #[test]
    fn a_frag_turned_away_goes_off_clear_of_its_thrower() {
        for (from, away) in [
            (Vec3::new(540.0, 1570.0, 4.2), 176.0),
            (Vec3::new(1067.0, 1642.0, 156.2), 45.0),
        ] {
            let Some(fs) = vcod_common::testing::cod2_fs() else {
                return;
            };
            let now = std::time::Instant::now();
            let mut sv = crate::cod2::Cod2Server::new(
                crate::cod2::Cod2Config {
                    map: "mp_toujane".into(),
                    gametype: "dm".into(),
                    hostname: "bots".into(),
                    max_clients: 8,
                    gametype_script: None,
                },
                3,
                now,
            );
            sv.load(Some(std::rc::Rc::new(fs))).unwrap();
            let slot = sv.add_bots(1, true)[0];
            sv.bots_mut().unwrap().wait_for_graph();
            let mut tick = 0;
            let mut step = |sv: &mut crate::cod2::Cod2Server| {
                tick += 1;
                sv.tick_frames(now + std::time::Duration::from_millis(50 * tick), 1);
            };
            // In, and past its first second: a life's start drops a throw.
            let mut life = 0;
            while life < 20 {
                step(&mut sv);
                life += u32::from(sv.level().unwrap().playing(slot));
            }
            let p = sv.level_mut().unwrap().players[slot].as_mut().unwrap();
            (p.ps.origin, p.ps.velocity) = (from, Vec3::ZERO);
            let bot = sv.bots_mut().unwrap().bots_mut().get_mut(&slot).unwrap();
            bot.stage = crate::bots::Stage::ToGrenade;
            bot.throw_away = Some(away);
            let mut thrown = None;
            let burst = (0..200).find_map(|_| {
                step(&mut sv);
                let level = sv.level().unwrap();
                let m = level.combat.missiles.last()?;
                let at = level.players[slot].as_ref().unwrap().ps.origin;
                thrown.get_or_insert(at);
                m.exploded_at.map(|_| m.origin)
            });
            let (burst, thrown) = (burst.expect("no throw"), thrown.unwrap());
            assert!(
                burst.distance(thrown) > 256.0,
                "thrown from {thrown}, went off at {burst}"
            );
        }
    }

    /// A bot in a corner of mp_toujane with its own frag beside it, 3 s of
    /// fuse left, is out of the blast when it goes off: run straight from
    /// the frag it pressed at the wall and stood there, at each of these
    /// spots in matches. Needs `COD2_DIR`.
    #[test]
    fn a_bot_in_a_corner_runs_out_of_its_frags_blast() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let slot = sv.add_bots(1, true)[0];
        sv.bots_mut().unwrap().wait_for_graph();
        let mut tick = 0;
        let mut step = |sv: &mut crate::cod2::Cod2Server| {
            tick += 1;
            sv.tick_frames(now + std::time::Duration::from_millis(50 * tick), 1);
        };
        for (at, frag) in [
            ([535.0, 1593.0, 4.2], [516.0, 1578.0, 6.0]),
            ([1147.0, 1698.0, 32.2], [1172.0, 1636.0, 24.0]),
            ([3199.0, 1430.0, 73.2], [3080.0, 1433.0, 59.0]),
            ([2083.0, 752.0, 48.2], [2099.0, 755.0, 49.0]),
        ] {
            let (at, frag) = (Vec3::from(at), Vec3::from(frag));
            // In, and past its first second: a life's start drops its memory.
            let mut life = 0;
            while life < 20 {
                step(&mut sv);
                life += u32::from(sv.level().unwrap().playing(slot));
            }
            let level = sv.level_mut().unwrap();
            let weapon = (level.combat.weapons.iter())
                .position(|d| (d.as_ref()).is_some_and(|d| d.name.starts_with("frag_grenade")))
                .expect("a frag");
            let p = level.players[slot].as_mut().unwrap();
            (p.ps.origin, p.ps.velocity) = (at, Vec3::ZERO);
            (level.fire_grenade(Some(slot), weapon as u8, frag, Vec3::ZERO, 3000)).unwrap();
            let burst = (0..80).find_map(|_| {
                step(&mut sv);
                let m = sv.level().unwrap().combat.missiles.last()?;
                m.exploded_at.map(|_| m.origin)
            });
            let burst = burst.expect("no blast");
            let stood = sv.level().unwrap().players[slot]
                .as_ref()
                .unwrap()
                .ps
                .origin;
            assert!(
                burst.distance(stood) > 256.0,
                "from {at} with a frag at {frag}: at {stood}, {:.0} off",
                burst.distance(stood)
            );
        }
    }

    /// In a running server: another's frag behind a bot's back is nothing to
    /// it. One it saw, it runs from with its view turned off it, from where
    /// it last saw it, and until it goes off. Needs `COD2_DIR`.
    #[test]
    fn a_bot_remembers_a_frag_it_saw() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let slot = sv.add_bots(1, true)[0];
        sv.bots_mut().unwrap().wait_for_graph();
        let mut tick = 0;
        // A tick with the bot at a street corner, its view along `yaw`: the
        // frag its goal runs from.
        let at = Vec3::new(1147.0, 1698.0, 32.2);
        let mut step = |sv: &mut crate::cod2::Cod2Server, yaw: Option<f32>| {
            if let (Some(yaw), Some(p)) = (yaw, &mut sv.level_mut().unwrap().players[slot]) {
                (p.ps.origin, p.ps.velocity) = (at, Vec3::ZERO);
                p.ps.view_angles = [0.0, yaw, 0.0];
            }
            tick += 1;
            sv.tick_frames(now + std::time::Duration::from_millis(50 * tick), 1);
            match sv.bots_mut().unwrap().driver.paths[&slot].last_goal() {
                Some(crate::bots::Goal::Clear(f)) => Some(Vec3::from(f)),
                _ => None,
            }
        };
        let mut life = 0;
        while life < 20 {
            step(&mut sv, None);
            life += u32::from(sv.level().unwrap().playing(slot));
        }
        let level = sv.level_mut().unwrap();
        let weapon = (level.combat.weapons.iter())
            .position(|d| (d.as_ref()).is_some_and(|d| d.name.starts_with("frag_grenade")))
            .expect("a frag");
        let frag = at + Vec3::new(160.0, 0.0, 2.0);
        (level.fire_grenade(Some(7), weapon as u8, frag, Vec3::ZERO, 2000)).unwrap();
        assert_eq!(step(&mut sv, Some(180.0)), None, "behind its back");
        let seen = step(&mut sv, Some(0.0)).expect("in its view");
        assert!(seen.distance(frag) < 40.0, "{seen} for {frag}");
        // It rolls off behind the bot's back.
        let level = sv.level_mut().unwrap();
        level.combat.missiles.last_mut().unwrap().origin += Vec3::Y * 60.0;
        assert_eq!(step(&mut sv, Some(180.0)), Some(seen));
        let ran = (0..60).find(|_| step(&mut sv, Some(180.0)).is_none());
        assert!(matches!(ran, Some(30..=40)), "until it went off: {ran:?}");
    }

    /// The throw a turned-away frag is looked for with carries the pace the
    /// bot moves at: at a spot on mp_toujane where that changes the answer,
    /// [`away_probe`] gives the moving one. Needs `COD2_DIR`.
    #[test]
    fn a_turned_away_frag_is_probed_at_the_bots_pace() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut sv = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "bots".into(),
                max_clients: 8,
                gametype_script: None,
            },
            3,
            now,
        );
        sv.load(Some(std::rc::Rc::new(fs))).unwrap();
        let slot = sv.add_bots(1, true)[0];
        sv.bots_mut().unwrap().wait_for_graph();
        for tick in 1..100 {
            sv.tick_frames(now + std::time::Duration::from_millis(50 * tick), 1);
        }
        let g = sv.bots_mut().unwrap().graph().unwrap().clone();
        let level = sv.level_mut().unwrap();
        let weapon = (level.combat.weapons.iter())
            .position(|d| (d.as_ref()).is_some_and(|d| d.name.starts_with("frag_grenade")))
            .expect("a frag");
        let pace = Vec3::new(190.0, 0.0, 0.0);
        let differs = g.nodes.iter().step_by(7).any(|&at| {
            let p = level.players[slot].as_mut().unwrap();
            (p.ps.origin, p.ps.velocity) = (at, pace);
            let moving = away_probe(level, slot, weapon as u8, 180.0, &[0; 8], &mut 0);
            let p = level.players[slot].as_ref().unwrap();
            let def = level.combat.weapons[weapon].as_ref().unwrap();
            let trace = |a, b| level.combat.missile_world_trace(a, b);
            let find = |velocity| {
                let throw = crate::bots::Lob {
                    velocity,
                    ..frag_lob(&p.ps, &p.ws, def, Vec::new())
                };
                crate::bots::away(&trace, &throw, 180.0, &|_| false, &mut 0)
            };
            assert_eq!(moving, find(pace), "at {at}");
            moving != find(Vec3::ZERO)
        });
        assert!(differs, "the pace changed no throw");
    }

    /// A weapon menu spreads the bots over its weapons: none twice while
    /// one is left untaken, and never a restricted one.
    #[test]
    fn weapon_picks_spread_over_the_menu() {
        let all = |_: &str| true;
        let mut carried: Vec<&str> = Vec::new();
        for i in 0..6 {
            let w = spread_pick("german", &carried, &all, i).unwrap();
            assert!(!carried.contains(&w), "{w} twice in {carried:?}");
            carried.push(w);
        }
        let w = spread_pick("german", &carried, &all, 7).unwrap();
        assert!(carried.contains(&w));
        let no_mp40 = |c: &str| c != "scr_allow_mp40";
        for r in 0..20 {
            assert_ne!(spread_pick("german", &[], &no_mp40, r), Some("mp40_mp"));
        }
        // Small seeds still draw over the whole menu.
        let firsts: std::collections::BTreeSet<_> = (1..200)
            .filter_map(|r| spread_pick("german", &[], &all, r))
            .collect();
        assert_eq!(firsts.len(), 6, "{firsts:?}");
    }

    /// A bolt rifle's shot cycle counts its rechamber; a semi-automatic's
    /// is its `fireTime`.
    #[test]
    fn a_bolt_rifles_cycle_counts_the_rechamber() {
        use vcod_cod2::pmove::weapon::WeaponParams;
        let kar = WeaponParams {
            fire_time: 330,
            rechamber_time: 1000,
            bolt_action: true,
            ..Default::default()
        };
        let shotgun = WeaponParams {
            weap_class: 3,
            ..kar.clone()
        };
        let garand = WeaponParams {
            fire_time: 135,
            rechamber_time: 100,
            ..Default::default()
        };
        assert_eq!(fire_cycle(&kar), 1330);
        assert_eq!(fire_cycle(&garand), 135);
        assert_eq!(fire_cycle(&shotgun), 330);
    }

    /// The breath is taken only from a recovered breath, held under the
    /// gasp, and let go off the scope.
    #[test]
    fn a_scoped_bot_holds_its_breath_short_of_the_gasp() {
        let b = |held, timer| Breath { held, timer };
        assert!(hold_breath(b(false, 0), true));
        assert!(!hold_breath(b(false, 0), false));
        assert!(!hold_breath(b(false, 200), true));
        assert!(hold_breath(b(true, BREATH_HOLD_MS - 50), true));
        assert!(!hold_breath(b(true, BREATH_HOLD_MS), true));
    }

    #[test]
    fn a_cod1_cmd_lands_on_cod2_bits() {
        let cmd = UserCmd {
            server_time: 50,
            buttons: msg::BUTTON_ATTACK | msg::BUTTON_ADS,
            wbuttons: msg::WBUTTON_RELOAD | msg::WBUTTON_LEAN_LEFT,
            weapon: 7,
            forward: 127,
            right: -127,
            up: 127,
            ..msg::NULL_USERCMD
        };
        let c = to_cmd2(&cmd);
        assert_eq!(
            c.buttons,
            button::ATTACK | button::ADS | 0x10 | button::LEAN_LEFT | button::JUMP
        );
        assert_eq!((c.weapon, c.forward_move, c.right_move), (7, 127, -127));
        let crouch = to_cmd2(&UserCmd {
            up: -127,
            ..msg::NULL_USERCMD
        });
        assert_eq!(crouch.buttons, button::CROUCH);
        let prone = to_cmd2(&UserCmd {
            up: -127,
            wbuttons: msg::WBUTTON_PRONE,
            ..msg::NULL_USERCMD
        });
        assert_eq!(prone.buttons, button::PRONE);
    }
}
