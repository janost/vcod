//! A bot at the menus a mod's script opens, as a player's client runs them (cod4-hud.md 12): which
//! buttons it sees, what they answer and open. The stock answers (`menus.rs`) go first; a menu that
//! does not offer the answer, or came back after it, is clicked through. With no menu open a
//! spectator presses Escape.

use super::driver::BotWorld;
use crate::game::script::TEAM_SPECTATOR;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use vcod_cod4::menuexp::{Env, Value};
use vcod_cod4::scriptmenu::{Cmd, Layout, LayoutItem, WINDOW_DECORATION, WINDOW_VISIBLE};
use vcod_common::game::Game;
use vcod_common::menu::Script;
use vcod_common::pk3::Pk3Fs;
use vcod_common::text::{cmd_tokenize, latin1};
use vcod_common::ui_menu::{UiMenu, parse_menu_file_in, script_commands};

/// A player's look at a menu ahead of a click, ms: this and a draw of up to as much again.
const LOOK_MS: i32 = 600;
/// How long a bot waits, ms, a spectator with no menu open to press Escape and one that pressed
/// every button of a menu to start over; twice as long after each.
const WAIT_MS: i32 = 5000;
/// Menu commands one click may run, over every script it sets off.
const MAX_COMMANDS: u32 = 1000;
const MAX_DEPTH: u32 = 8;

/// The level's menus read so far, by lowercased name; `None` for one no file or zone holds.
pub(crate) type Menus = HashMap<String, Option<Arc<Layout>>>;

/// The menus of `ui_mp/scriptmenus/<name>.menu`, CoD1's to CoD2's, in CoD4's terms.
pub(crate) fn read_file(fs: &Pk3Fs, game: Game, name: &str) -> Vec<(String, Layout)> {
    let read = |p: &str| fs.read_unflagged(p).map(|b| latin1(&b));
    let path = format!("ui_mp/scriptmenus/{name}.menu");
    let Some(text) = read(&path) else {
        return Vec::new();
    };
    let file = parse_menu_file_in(game, &path, &text, &read);
    file.menus.iter().map(layout).collect()
}

fn layout(m: &UiMenu) -> (String, Layout) {
    let item = |it: &vcod_common::ui_menu::UiItem| LayoutItem {
        name: it.name.clone(),
        group: it.group.clone(),
        kind: it.kind,
        static_flags: if it.decoration { WINDOW_DECORATION } else { 0 },
        dynamic_flags: if it.visible { WINDOW_VISIBLE } else { 0 },
        action: commands(&it.action),
        dvar_test: it.gate.as_ref().map(|g| g.cvar.clone()),
        enable_dvar: (it.gate.as_ref())
            .map(|g| g.values.words().map(|v| format!("\"{v}\" ")).collect()),
        dvar_flags: it.gate.as_ref().map_or(0, |g| if g.show { 4 } else { 8 }),
        ..Default::default()
    };
    let menu = Layout {
        on_open: commands(&m.on_open),
        on_close: commands(&m.on_close),
        on_esc: commands(&m.on_esc),
        items: m.items.iter().map(item).collect(),
        ..Default::default()
    };
    (m.name.clone(), menu)
}

fn commands(script: &Script) -> String {
    let mut text = String::new();
    for mut words in script_commands(script) {
        words[0] = words[0].to_ascii_lowercase().replace("cvar", "dvar");
        text.extend(words.iter().map(|w| format!("\"{w}\" ")));
        text.push(';');
    }
    text
}

/// What the bot's client shows: the open menus and what they and the server set.
#[derive(Default)]
pub(crate) struct Screen {
    /// The menus the server opened (their index) and closed since the last tick.
    heard: Vec<Option<usize>>,
    /// The open menus, the one with the focus last.
    open: Vec<OpenMenu>,
    dvars: HashMap<String, String>,
    locals: HashMap<String, Value>,
    /// The buttons pressed since the bot last played, by menu and item: none twice while another
    /// is left.
    pub(super) pressed: HashSet<(String, usize)>,
    /// Of them, the ones that led from menu to menu to where the bot is.
    path: Vec<(String, usize)>,
    /// The stock answer sent last: the menu that was open, the one answered, the answer.
    answered: Option<(String, String, String)>,
    /// `level.time` of the next click.
    due: i32,
    /// Since when a spectator has had no menu.
    idle_since: Option<i32>,
    /// The waits ([`WAIT_MS`]) since the bot last played.
    waits: u32,
    rng: u64,
}

struct OpenMenu {
    name: String,
    layout: Arc<Layout>,
    /// Its `onOpen` ran.
    shown: bool,
}

impl Screen {
    /// The server commands a client's menus act on.
    pub(crate) fn hear<'a>(&mut self, texts: impl IntoIterator<Item = &'a str>) {
        for text in texts {
            let mut words = text.split_whitespace();
            match words.next() {
                Some("t") => {
                    let menu = words.next().and_then(|i| i.parse().ok());
                    self.heard.extend(menu.map(Some));
                }
                Some("u") => self.heard.push(None),
                Some("v") => {
                    for [dvar, value] in cmd_tokenize(Game::Cod4, text)[1..].as_chunks().0 {
                        self.set(dvar, value);
                    }
                }
                _ => {}
            }
        }
    }

    fn set(&mut self, dvar: &str, value: &str) {
        (self.dvars).insert(dvar.to_ascii_lowercase(), value.to_string());
    }

    /// The bot plays, or its level starts over: no menu is open and none has sent it back.
    pub(crate) fn clear(&mut self) {
        *self = Screen {
            dvars: std::mem::take(&mut self.dvars),
            locals: std::mem::take(&mut self.locals),
            rng: self.rng,
            ..Default::default()
        };
    }

    fn draw(&mut self, n: usize) -> usize {
        crate::game::host::rand_int(&mut self.rng) as usize % n
    }

    fn on_path(&self, menu: &str) -> Option<usize> {
        self.path
            .iter()
            .position(|(m, _)| m.eq_ignore_ascii_case(menu))
    }

    fn wait_ms(&self) -> i32 {
        WAIT_MS << self.waits.min(4)
    }

    fn look(&mut self, now: i32) {
        self.due = now + LOOK_MS + self.draw(LOOK_MS as usize) as i32;
    }
}

/// The bot at its client this tick.
struct Seat<'a, W> {
    w: &'a mut W,
    s: Screen,
    slot: usize,
    sid: i32,
    team: i32,
    out: Vec<String>,
    commands: u32,
}

/// What a menu's conditions read.
struct Sight<'a, W>(&'a Seat<'a, W>);

impl<W: BotWorld> Env for Sight<'_, W> {
    fn dvar(&self, name: &str) -> Option<String> {
        let key = name.to_ascii_lowercase();
        let sent = self.0.s.dvars.get(&key).cloned();
        sent.or_else(|| self.0.w.client_cvar(name))
            // As a client registers them (cod4-hud.md 12).
            .or_else(|| {
                ["onlinegame", "ui_multiplayer"]
                    .contains(&&*key)
                    .then(|| "1".into())
            })
    }
    fn local(&self, name: &str) -> Option<Value> {
        self.0.s.locals.get(&name.to_ascii_lowercase()).cloned()
    }
    fn stat(&self, index: i32) -> i32 {
        self.0.w.client_stat(self.0.slot, index)
    }
    fn team(&self) -> i32 {
        self.0.team
    }
    /// No button reads one in the menus seen.
    fn table_lookup(&self, _: &str, _: i32, _: &str, _: i32) -> String {
        String::new()
    }
    /// The level's clock, as `setdvartotime` reads on this server.
    fn millis(&self) -> i32 {
        self.0.w.now()
    }
}

/// One tick of the bot in `slot` at its menus, after the stock answers, `replies[from..]`: drops
/// one its menu does not take, and adds the click that is due.
pub(crate) fn step<W: BotWorld>(
    w: &mut W,
    slot: usize,
    sid: i32,
    team: i32,
    replies: &mut Vec<(usize, String)>,
    from: usize,
) {
    let now = w.now();
    let playing = w.body(slot).is_some_and(|b| b.playing);
    let Some(bot) = w.driver_mut().bots.get_mut(&slot) else {
        return;
    };
    let (held, side) = (bot.menus_held, bot.team.clone());
    let mut s = std::mem::take(&mut bot.screen);
    if s.rng == 0 {
        s.rng = bot.rng;
    }
    let mut seat = Seat {
        w,
        s,
        slot,
        sid,
        team,
        out: Vec::new(),
        commands: 0,
    };
    seat.server_menus(now);
    let mut at = 0;
    replies.retain(|(_, r)| {
        at += 1;
        at <= from || seat.stock_answer(r)
    });
    if playing {
        seat.s.clear();
    } else if !held {
        seat.show();
        seat.click(now, &side);
    }
    let (s, out) = (seat.s, seat.out);
    if let Some(bot) = w.driver_mut().bots.get_mut(&slot) {
        bot.screen = s;
    }
    replies.extend(out.into_iter().map(|r| (slot, r)));
}

impl<W: BotWorld> Seat<'_, W> {
    fn menu(&mut self, name: &str) -> Option<Arc<Layout>> {
        let key = name.to_ascii_lowercase();
        if let Some(m) = self.w.driver().menus.get(&key) {
            return m.clone();
        }
        let read = self.w.read_menu(name);
        let menus = &mut self.w.driver_mut().menus;
        for (n, m) in read {
            menus.insert(n.to_ascii_lowercase(), Some(Arc::new(m)));
        }
        menus.entry(key).or_default().clone()
    }

    /// The server's `t` and `u`. A menu back at once after the stock answer refused it: the
    /// answer's buttons count as pressed.
    fn server_menus(&mut self, now: i32) {
        for heard in std::mem::take(&mut self.s.heard) {
            self.s.open.clear();
            let Some(i) = heard else {
                continue;
            };
            let name = self.w.menu_name(i).to_string();
            if let Some((opened, menu, answer)) = self.s.answered.take()
                && opened == name
                && let Some(m) = self.menu(&menu)
            {
                let back = |(i, it): (usize, &LayoutItem)| {
                    responds(&it.action, &answer).then(|| (menu.to_ascii_lowercase(), i))
                };
                (self.s.pressed).extend(m.items.iter().enumerate().filter_map(back));
            }
            // Sent back to a menu on the path: the last button did it, not the one that led on.
            if let Some(at) = self.s.on_path(&name) {
                if at + 1 < self.s.path.len() {
                    self.s.pressed.remove(&self.s.path[at]);
                }
                self.s.path.truncate(at);
            }
            if let Some(layout) = self.menu(&name) {
                (self.s.open).push(OpenMenu {
                    name,
                    layout,
                    shown: false,
                });
                self.s.look(now);
            }
        }
    }

    /// Whether the stock answer `reply` goes out: its menu cannot be read, or a script of the menu
    /// or a button not pressed yet sends it.
    fn stock_answer(&mut self, reply: &str) -> bool {
        let mut words = reply.splitn(4, ' ').skip(2);
        let (Some(menu), Some(answer)) = (words.next().and_then(|i| i.parse().ok()), words.next())
        else {
            return true;
        };
        let menu = self.w.menu_name(menu).to_string();
        let takes = self.menu(&menu).is_none_or(|m| {
            let key = menu.to_ascii_lowercase();
            let mut buttons = (m.items.iter().enumerate())
                .filter(|(_, it)| responds(&it.action, answer))
                .peekable();
            match buttons.peek() {
                Some(_) => buttons.any(|(i, _)| !self.s.pressed.contains(&(key.clone(), i))),
                None => [&m.on_esc, &m.on_close].iter().any(|c| responds(c, answer)),
            }
        });
        if takes {
            let opened = self.s.open.first().map_or(menu.clone(), |o| o.name.clone());
            self.s.open.clear();
            self.s.answered = Some((opened, menu, answer.to_string()));
        }
        takes
    }

    /// The `onOpen` of the menu the server opened, once no stock answer took it.
    fn show(&mut self) {
        if let Some(o) = self.s.open.last_mut()
            && !std::mem::replace(&mut o.shown, true)
        {
            let (name, layout) = (o.name.clone(), o.layout.clone());
            self.run(&name, &layout.on_open, 0);
        }
    }

    /// The click that is due on the menu with the focus, or a spectator's Escape.
    fn click(&mut self, now: i32, side: &str) {
        if self.s.open.is_empty() {
            return self.escape(now);
        }
        self.s.idle_since = None;
        if now < self.s.due {
            return;
        }
        self.s.look(now);
        let top = self.s.open.last().expect("a menu is open");
        let (name, layout) = (top.name.clone(), top.layout.clone());
        let key = name.to_ascii_lowercase();
        let buttons = self.buttons(&layout);
        let mut fresh = buttons.clone();
        fresh.retain(|&i| !self.s.pressed.contains(&(key.clone(), i)));
        if fresh.is_empty() && !buttons.is_empty() {
            self.s.pressed.retain(|(m, _)| *m != key);
            self.s.due = now + self.s.wait_ms();
            self.s.waits += 1;
            return;
        }
        // The team it was given, or the menu's own choice of one.
        let team = [side, "autoassign"].into_iter().find_map(|team| {
            let gives = |&&i: &&usize| responds(&layout.items[i].action, team);
            fresh.iter().find(gives).copied()
        });
        let pick = match (team, fresh.len()) {
            (Some(i), _) => i,
            (None, 0) => {
                self.run(&name, &layout.on_esc, 0);
                self.s.open.retain(|o| o.name != name);
                return;
            }
            (None, n) => fresh[self.s.draw(n)],
        };
        let at = self.s.on_path(&key).unwrap_or(self.s.path.len());
        self.s.path.truncate(at);
        self.s.path.push((key.clone(), pick));
        self.s.pressed.insert((key, pick));
        self.run(&name, &layout.items[pick].action, 0);
    }

    /// Escape with no menu open brings up the one `g_scriptMainMenu` names.
    fn escape(&mut self, now: i32) {
        let main = self.s.dvars.get("g_scriptmainmenu").cloned();
        let main = main.filter(|m| self.w.menu_index(m).is_some());
        let Some(main) = main.filter(|_| self.team == TEAM_SPECTATOR) else {
            self.s.idle_since = None;
            return;
        };
        let since = *self.s.idle_since.get_or_insert(now);
        if now - since < self.s.wait_ms() {
            return;
        }
        self.s.idle_since = None;
        self.s.waits += 1;
        self.open(&main, 0);
        self.s.look(now);
    }

    /// The items a player could click that answer the server, open such a menu or show more.
    fn buttons(&mut self, m: &Layout) -> Vec<usize> {
        let live = |it: &LayoutItem| {
            let sight = Sight(self);
            it.kind != 0
                && it.static_flags & WINDOW_DECORATION == 0
                && it.visible(&sight)
                && (it.dvar_flags & 3 == 0 || it.dvar_enabled(1, &sight))
        };
        let live: Vec<usize> = (0..m.items.len()).filter(|&i| live(&m.items[i])).collect();
        (live.into_iter())
            .filter(|&i| {
                let action = &m.items[i].action;
                let shows = Cmd::parse(action).iter().any(|c| matches!(c, Cmd::Show(_)));
                shows || self.leads(action, &mut HashSet::new())
            })
            .collect()
    }

    /// Whether `script` answers the server, itself or through a menu it opens.
    fn leads(&mut self, script: &str, seen: &mut HashSet<String>) -> bool {
        Cmd::parse(script).iter().any(|c| match self.opens(c) {
            _ if matches!(c, Cmd::Response(_)) => true,
            Some(name) if seen.insert(name.to_ascii_lowercase()) => {
                let menu = self.menu(name);
                menu.is_some_and(|m| m.items.iter().any(|it| self.leads(&it.action, seen)))
            }
            _ => false,
        })
    }

    /// The menu `c` opens, its dvar's test passed.
    fn opens<'c>(&self, c: &'c Cmd) -> Option<&'c str> {
        match c {
            Cmd::Open(menu) => Some(menu),
            Cmd::OpenMenuOnDvar {
                dvar,
                value,
                menu,
                not,
            } => {
                let reads = Sight(self).dvar(dvar).unwrap_or_default();
                (reads.eq_ignore_ascii_case(value) != *not).then_some(menu)
            }
            _ => None,
        }
    }

    fn run(&mut self, menu: &str, script: &str, depth: u32) {
        for c in &Cmd::parse(script) {
            self.commands += 1;
            if self.commands > MAX_COMMANDS || depth > MAX_DEPTH {
                return;
            }
            if let Some(name) = self.opens(c) {
                self.open(name, depth);
                continue;
            }
            match c {
                Cmd::Response(answer) => {
                    // A popup that is not precached answers for the menu under it.
                    let under = self.s.open.iter().rev().map(|o| o.name.as_str());
                    let i = std::iter::once(menu)
                        .chain(under)
                        .find_map(|m| self.w.menu_index(m));
                    let i = i.unwrap_or(0);
                    self.out.push(format!("mr {} {i} {answer}", self.sid));
                }
                Cmd::Close(m) => {
                    let m = if m.eq_ignore_ascii_case("self") {
                        menu
                    } else {
                        m
                    };
                    let is = |o: &OpenMenu| o.name.eq_ignore_ascii_case(m);
                    if let Some(i) = self.s.open.iter().position(is) {
                        let o = self.s.open.remove(i);
                        self.run(&o.name, &o.layout.on_close, depth + 1);
                    }
                }
                Cmd::Show(item) | Cmd::Hide(item) => {
                    let on = matches!(c, Cmd::Show(_));
                    if let Some(o) = self.s.open.iter_mut().find(|o| o.name == menu) {
                        Arc::make_mut(&mut o.layout).show(item, on);
                    }
                }
                Cmd::SetDvar(dvar, value) => self.s.set(dvar, value),
                Cmd::SetLocal(name, v) => {
                    self.s.locals.insert(name.to_ascii_lowercase(), v.clone());
                }
                Cmd::Exec(line) => self.exec(line),
                Cmd::ExecOnDvar {
                    dvar,
                    value,
                    line,
                    kind,
                } if kind.passes(&Sight(self).dvar(dvar).unwrap_or_default(), value) => {
                    self.exec(line);
                }
                _ => {}
            }
        }
    }

    fn open(&mut self, name: &str, depth: u32) {
        let Some(layout) = self.menu(name) else {
            return;
        };
        self.s.open.retain(|o| !o.name.eq_ignore_ascii_case(name));
        self.s.open.push(OpenMenu {
            name: name.to_string(),
            layout: layout.clone(),
            shown: true,
        });
        self.run(name, &layout.on_open, depth + 1);
    }

    /// A menu's console line: its `set`s, which the menus' conditions read.
    fn exec(&mut self, line: &str) {
        for part in line.split(';') {
            let words: Vec<&str> = part.split_whitespace().collect();
            if let [set, dvar, value @ ..] = &words[..]
                && ["set", "seta"].contains(&&*set.to_ascii_lowercase())
            {
                self.s.set(dvar, &value.join(" "));
            }
        }
    }
}

fn responds(script: &str, answer: &str) -> bool {
    (Cmd::parse(script).iter()).any(|c| matches!(c, Cmd::Response(r) if r == answer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::botmgmt::Side;
    use crate::server::bot_admin::AdminHost;
    use crate::server::{Server, ServerConfig};
    use crate::world::World;
    use std::rc::Rc;
    use std::time::{Duration, Instant};
    use vcod_common::testing;

    /// A mod that opens no menu at the connect. Its classes: one it bars, one it refuses, a way
    /// back and the right one, whose guns are a popup of the client's own.
    const SCRIPT: &str = r#"
        main() {
            maps\mp\gametypes\_callbacksetup::setup();
            level.start = ::start;
            level.connect = ::connect;
        }
        start() {
            precacheMenu("lobby");
            precacheMenu("kits");
            makeCvarServerInfo("ui_allow_sniper", "0");
        }
        connect() {
            self waittill("begin");
            self.sessionteam = "spectator";
            self.sessionstate = "spectator";
            self spawn((0, 0, 0), (0, 0, 0));
            self.log = "";
            self setClientCvar("g_scriptMainMenu", "lobby");
            for (;;) {
                self waittill("menuresponse", menu, answer);
                self.log += menu + ":" + answer + " ";
                if (menu == "lobby" && answer == "axis")
                    self openMenu("kits");
                else if (answer == "medic")
                    self openMenu("kits");
                else if (answer == "back")
                    self openMenu("lobby");
                else if (answer == "go") {
                    self.sessionteam = "axis";
                    self.sessionstate = "playing";
                    self spawn((0, 0, 0), (0, 0, 0));
                }
            }
        }"#;

    const LOBBY: &str = r#"{
        menuDef { name "lobby"
            onOpen { scriptMenuResponse "open" }
            itemDef { visible 1 type 1 action { scriptMenuResponse "watch"; close lobby } }
            itemDef { visible 1 type 1 action { scriptMenuResponse "axis"; close lobby } }
            itemDef { visible 1 type 1 action { scriptMenuResponse "allies"; close lobby } } }
        }"#;

    const KITS: &str = r#"{
        menuDef { name "kits"
            onOpen { setcvar ui_gun "" }
            itemDef { visible 1 type 1 cvartest "ui_allow_sniper" showCvar { "1" }
                action { scriptMenuResponse "sniper" } }
            itemDef { visible 1 type 1 decoration action { scriptMenuResponse "label" } }
            itemDef { visible 1 type 1 action { scriptMenuResponse "medic"; close kits } }
            itemDef { visible 1 type 1 action { scriptMenuResponse "back"; close kits } }
            itemDef { visible 1 type 1 action { exec "disconnect" } }
            itemDef { visible 1 type 1 action { open guns } } }
        menuDef { name "guns"
            onEsc { close guns }
            itemDef { visible 1 type 1 cvartest "ui_gun" hideCvar { "bar" }
                action { setcvar ui_gun "bar"; show accept } }
            itemDef { name "accept" visible 0 type 1 cvartest "ui_gun" showCvar { "bar" }
                action { scriptMenuResponse "go"; close guns; close kits } } }
        }"#;

    /// No install: the menus and the script that hears the answers are the test's.
    #[test]
    fn a_bot_clicks_through_a_mods_menus() {
        let setup = "setup() {}
            CodeCallback_StartGameType() { [[level.start]](); }
            CodeCallback_PlayerConnect() { [[level.connect]](); }";
        // IBSP 59, its lumps empty but for a model and the world's entity.
        let mut bsp = vec![0; 8 + 33 * 8];
        bsp[..8].copy_from_slice(b"IBSP\x3b\0\0\0");
        let world = b"{ \"classname\" \"worldspawn\" }\0";
        for (lump, body) in [(27, &[0; 48][..]), (29, world)] {
            let dir = [body.len() as u32, bsp.len() as u32].map(u32::to_le_bytes);
            bsp[8 + lump * 8..][..8].copy_from_slice(&dir.concat());
            bsp.extend(body);
        }
        let world = World::from_bsp(&vcod_common::bsp::parse(&bsp).unwrap(), None);
        let dir = tempfile::tempdir().unwrap();
        let pak = testing::pk3_with(&[
            ("maps/mp/mp_mod.bsp", &bsp),
            ("maps/mp/mp_mod.gsc", b"main() {}"),
            ("weapons/mp/gun_mp", b""),
            ("maps/mp/gametypes/_callbacksetup.gsc", setup.as_bytes()),
            ("maps/mp/gametypes/kits.gsc", SCRIPT.as_bytes()),
            ("ui_mp/scriptmenus/lobby.menu", LOBBY.as_bytes()),
            ("ui_mp/scriptmenus/kits.menu", KITS.as_bytes()),
        ]);
        std::fs::write(dir.path().join("pak0.pk3"), pak).unwrap();
        let fs = Pk3Fs::open(dir.path()).unwrap();
        let mut now = Instant::now();
        let cfg = ServerConfig {
            map: "mp_mod".into(),
            hostname: "mod".into(),
            max_clients: 8,
            gametype: "kits".into(),
            test_entities: 0,
            trace: false,
            bots: 0,
            bots_shoot: false,
        };
        let mut sv = Server::new(cfg, now);
        sv.load_world(world);
        sv.set_cvar("vc_bot_autobalance", "0");
        sv.load_scripts(Rc::new(fs)).expect("load the scripts");
        let s = sv.bot_settings();
        sv.ledger_or_new().manual = 8;
        let bots = [(); 8].map(|()| sv.admit_bot(Side::Axis, s, None).expect("a slot"));
        for _ in 0..20 * 60 {
            now += Duration::from_millis(50);
            sv.tick(now);
        }
        for bot in bots {
            let log = sv.client_field(bot, "log").unwrap_or_default();
            let state = sv.client_field(bot, "sessionstate");
            assert_eq!(state.as_deref(), Some("playing"), "{log}");
            let first: Vec<&str> = log.split(' ').take(2).collect();
            assert_eq!(first, ["lobby:open", "lobby:axis"], "its own team");
            // Hidden, a label, and what sends it off its team.
            for barred in ["sniper", "label", "watch", "allies"] {
                assert!(!log.contains(barred), "{barred} in {log}");
            }
            for once in ["medic", "back"] {
                assert!(log.matches(once).count() <= 1, "{once} twice in {log}");
            }
        }
    }
}
