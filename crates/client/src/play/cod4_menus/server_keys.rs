//! The keys a CoD4 server put on its own menus: `bind <key> openscriptmenu <menu> <response>`
//! off its menus' `exec` lines, the one bind a server may make and the one command a `vstr` of its
//! menus runs (cod4-hud.md 12.3). They live and end with the connection's [`super::ScriptMenus`]
//! and are no binds of the player's: no config, `bindlist` or controls menu has them.

use std::collections::{HashMap, HashSet};
use vcod_common::game::Game;
use vcod_common::text::cmd_tokenize;

use crate::console::keys;
use crate::console::shell::Effect;

/// Keys the client takes itself whether they are bound or not: Esc, the console's, F3 and F4, the
/// click that captures the mouse and the scoreboard's scrolling.
const CLIENTS: &[&str] = &[
    "ESCAPE",
    "`",
    "F3",
    "F4",
    "MOUSE1",
    "PGUP",
    "PGDN",
    "KP_PGUP",
    "KP_PGDN",
    "MWHEELUP",
    "MWHEELDOWN",
];

#[derive(Debug, Default)]
pub struct ServerKeys {
    /// Menu and response, by key.
    keys: HashMap<String, (String, String)>,
    /// What the player bound or unbound on this connection: never the server's again.
    players: HashSet<String>,
}

impl ServerKeys {
    /// Takes the binds in a server's `text`; every other command in it is refused.
    pub(super) fn run(&mut self, text: &str) {
        for line in text.split([';', '\r', '\n']) {
            match menu_bind(line) {
                Some((key, answer))
                    if !CLIENTS.contains(&key.as_str()) && !self.players.contains(&key) =>
                {
                    self.keys.insert(key, answer);
                }
                _ => log::debug!("cod4 menu {line:?}: no free key on the server's menu, not run"),
            }
        }
    }

    /// What a press of `key` does while the player has nothing on it.
    pub fn press(&self, key: &str) -> Option<Effect> {
        let (menu, response) = self.keys.get(key)?;
        Some(Effect::OpenScriptMenu {
            menu: menu.clone(),
            response: response.clone(),
        })
    }

    /// The player bound or unbound `key`, `None` for his `unbindall`.
    pub fn players_own(&mut self, key: Option<&str>) {
        match key {
            Some(key) => {
                self.keys.remove(key);
                self.players.insert(key.to_string());
            }
            None => self.players.extend(self.keys.drain().map(|(key, _)| key)),
        }
    }
}

/// The key, menu and response of `bind <key> openscriptmenu <menu> <response>`, its command quoted
/// as one word or not.
fn menu_bind(line: &str) -> Option<(String, (String, String))> {
    // An open quote is a `;` or a line end inside the bound text; a `\` would hide one.
    if line.contains('\\') || line.matches('"').count() % 2 != 0 {
        return None;
    }
    let words = cmd_tokenize(Game::Cod4, line);
    let [bind, key, text @ ..] = words.as_slice() else {
        return None;
    };
    let text = match text {
        [quoted] => cmd_tokenize(Game::Cod4, quoted),
        words => words.to_vec(),
    };
    let [cmd, menu, response] = text.as_slice() else {
        return None;
    };
    let plain = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_graphic() && b != b'"');
    if !bind.eq_ignore_ascii_case("bind")
        || !cmd.eq_ignore_ascii_case("openscriptmenu")
        || !plain(menu)
        || !plain(response)
    {
        return None;
    }
    Some((keys::canonical(key)?, (menu.clone(), response.clone())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cod4_client::Cod4Client;
    use crate::play::cod4::Cod4Session;
    use crate::play::cod4_menus::{CS_SCRIPT_MENUS, Host, Join, ScriptMenus};
    use std::sync::Arc;
    use vcod_cod4::net::parse::Gamestate;
    use vcod_cod4::scriptmenu::{Cmd, Layout, ScriptMenu};

    const PRESS: &str = "openscriptmenu y essentials_menu";
    static FIXTURES: vcod_common::manifest::ManifestPath =
        vcod_common::manifest_const!("/../cod4/tests/fixtures/net");

    /// The mod's `clientcmd` menu ran with `text` in its dvar.
    fn ran(text: &str) -> ScriptMenus {
        let mut m = ScriptMenus::new(Join::default());
        m.ui.dvars.insert("clientcmd".into(), text.into());
        m.exec("vstr clientcmd");
        m
    }

    fn pressed(m: &ScriptMenus, key: &str) -> Option<String> {
        match m.server_keys.press(key)? {
            Effect::OpenScriptMenu { menu, response } => Some(format!("{menu} {response}")),
            e => panic!("{e:?}"),
        }
    }

    /// DeathRun's own lines: `v`, then a `t` whose menu runs the dvar.
    #[test]
    fn a_servers_menu_puts_a_key_on_its_menu() {
        let mut gs = Gamestate::default();
        gs.configstrings
            .insert(CS_SCRIPT_MENUS + 3, b"clientcmd".to_vec());
        let menu = ScriptMenu {
            name: "clientcmd".into(),
            layout: Some(Arc::new(Layout {
                on_open: vec![
                    Cmd::Exec("vstr clientcmd".into()),
                    Cmd::Close("clientcmd".into()),
                ],
                ..Layout::default()
            })),
            ..ScriptMenu::default()
        };
        let mut m = ScriptMenus::new(Join::default());
        m.set_defs([("clientcmd".into(), menu)].into(), HashMap::new());
        m.command(format!("v clientcmd \"bind P {PRESS}\"").as_bytes(), &gs);
        assert_eq!(pressed(&m, "P"), None, "the dvar alone binds nothing");
        m.command(b"t 3", &gs);
        assert_eq!(pressed(&m, "P").as_deref(), Some("y essentials_menu"));
        assert!(m.take_console().is_empty());
        for quoted in [
            "bind p \"openscriptmenu y essentials_menu\"",
            "BIND \"P\" OpenScriptMenu \"y\" essentials_menu",
        ] {
            let got = pressed(&ran(quoted), "P");
            assert_eq!(got.as_deref(), Some("y essentials_menu"), "{quoted}");
        }
    }

    #[test]
    fn a_server_binds_no_other_command_and_no_key_of_the_clients() {
        for line in [
            "bind P quit",
            "bind P \"quit\"",
            "bind P vstr clientcmd",
            "bind P \"vstr y essentials_menu\"",
            "bind P openscriptmenu",
            "bind P openscriptmenu y",
            "bind P openscriptmenu y essentials_menu quit",
            "bind P \"openscriptmenu y essentials_menu quit\"",
            "bind P \"openscriptmenu y essentials_menu;quit\"",
            "bind P \"openscriptmenu y essentials_menu\nquit\"",
            "bind P \"openscriptmenu y essentials_menu\rquit\"",
            "bind P \"openscriptmenu y \\\"essentials_menu;quit\\\"\"",
            "bind P \"openscriptmenu y essentials_menu\\\";quit\"",
            "bind P openscriptmenu y \"essentials_menu;quit\"",
            "bind P openscriptmenu y \"essentials_menu quit\"",
            "bind P openscriptmenu y \"\"",
            "bind P openscriptmenu y essentials\\menu",
            "bind P openscriptmenu y essentials\"menu\"",
            "bind P openscriptmenu \"y \t\" menu",
            "bind P \"+attack; openscriptmenu y essentials_menu\"",
            "bind P",
            "bind NOKEY openscriptmenu y essentials_menu",
        ] {
            assert_eq!(pressed(&ran(line), "P"), None, "{line:?}");
        }
        let spelled = ["~", "escape", "96", "0x60", "K96", "\u{1b}", "\u{ff40}"];
        for key in spelled.iter().chain(CLIENTS) {
            let m = ran(&format!("bind {key} {PRESS}"));
            assert!(m.server_keys.keys.is_empty(), "{key}");
        }
    }

    /// What a menu's own `exec` line may do, none of it off a dvar.
    #[test]
    fn a_vstr_runs_no_command_but_the_bind() {
        let state = |m: &mut ScriptMenus| {
            (
                m.take_console(),
                m.ui.dvars.clone(),
                m.stat(205),
                m.take_upload_stats(),
                m.open().cloned(),
            )
        };
        for (line, a_menus_own) in [
            ("set mod_x 1", true),
            ("seta sensitivity 3", true),
            ("setfromdvar mod_x clientcmd", true),
            ("statGetInDvar 205 mod_x", true),
            ("statset 205 190", true),
            ("cmd callvote map_restart", true),
            ("uploadstats", true),
            ("vid_restart", true),
            ("disconnect", true),
            ("quit", true),
            ("exec options_graphics.cfg", true),
            ("vstr clientcmd", false),
            ("vstr other", false),
            ("exec autoexec.cfg", false),
            ("rcon status", false),
            ("connect 10.0.0.1", false),
            ("unbind P", false),
            ("bind P quit", false),
            ("writeconfig x", false),
            ("openscriptmenu y essentials_menu", false),
            ("xbind P openscriptmenu y essentials_menu", false),
        ] {
            let mut m = ScriptMenus::new(Join::default());
            m.cfgs
                .insert("options_graphics.cfg".into(), "set mod_x 1".into());
            m.ui.dvars.insert("clientcmd".into(), line.into());
            m.ui.dvars
                .insert("other".into(), format!("bind P {PRESS}; cmd x"));
            let before = state(&mut m);
            m.exec("vstr clientcmd");
            assert_eq!(state(&mut m), before, "{line}");
            assert!(m.server_keys.keys.is_empty(), "{line}");
            if a_menus_own {
                m.exec(line);
                assert_ne!(state(&mut m), before, "{line}, the menu's own");
            }
        }
        let mut m = ran(&format!(
            "cmd x; bind P {PRESS}; quit\nbind O {PRESS}\nset a 1"
        ));
        assert!(pressed(&m, "P").is_some() && pressed(&m, "O").is_some());
        assert!(m.take_console().is_empty() && m.dvar("a").is_none());
    }

    #[test]
    fn the_front_ends_menus_bind_no_key() {
        let mut m = ScriptMenus::front_end();
        m.ui.dvars
            .insert("clientcmd".into(), format!("bind P {PRESS}"));
        m.exec(&format!("vstr clientcmd; bind O {PRESS}"));
        assert!(m.server_keys.keys.is_empty());
    }

    /// A key the server put on its menu, through the client: the player's own binds, typing, a map
    /// change and the end of the connection.
    #[test]
    fn a_servers_key_gives_way_to_the_player_and_ends_with_the_connection() {
        let text =
            std::fs::read_to_string(format!("{FIXTURES}/play-1.7-csb0-shooter.txt")).unwrap();
        let mut app = crate::tests::bare_app(Game::Cod4);
        let join = |app: &mut crate::App| {
            let s = Cod4Session::open_capture(&text).unwrap();
            let c = Cod4Client::new(s, Default::default());
            app.session = crate::session::Session::Cod4(Box::new(c));
            app.mode = crate::Mode::Cod2(crate::camera::FlyCamera::new(glam::Vec3::ZERO, 0.0));
        };
        let server = |app: &mut crate::App, keys: &[&str]| {
            let menus = &mut app.session.cod4_mut().unwrap().session.menus;
            for key in keys {
                menus.exec(&format!("bind {key} openscriptmenu y menu"));
            }
        };
        let player = |app: &mut crate::App, line: &str| {
            for e in app.shell.execute(line) {
                app.session_effect(&e);
            }
        };
        app.shell.execute("bind H +melee");
        join(&mut app);
        server(&mut app, &["P", "O", "K", "H", "MOUSE4"]);
        let works = |app: &crate::App, key: &str| app.server_key(key).is_some();
        assert!(works(&app, "P") && works(&app, "MOUSE4"));
        assert!(!works(&app, "H"), "the player had it");

        // Not his: no config, list or controls menu names it.
        let list = format!("{:?}", app.shell.execute("bindlist"));
        let menu = Host::from_shell(&app.shell, Vec::new());
        for shown in [app.shell.config_text(), list, format!("{:?}", menu.binds)] {
            assert!(shown.contains("melee"), "{shown}");
            assert!(!shown.contains("openscriptmenu y"), "{shown}");
        }

        // His bind wins, and unbinding it gives nothing back.
        player(&mut app, "bind P +melee");
        assert!(!works(&app, "P"));
        for line in ["set x 1", "unbind P", "unbind H"] {
            player(&mut app, line);
            server(&mut app, &["P", "H"]);
            assert!(
                !works(&app, "P") && (line != "unbind H" || !works(&app, "H")),
                "{line}"
            );
        }
        player(&mut app, "unbind O");
        server(&mut app, &["O"]);
        assert!(!works(&app, "O"), "he took it off");

        // Typing: the console, the chat, a menu's field.
        assert!(works(&app, "MOUSE4"));
        app.console.open = true;
        assert!(!works(&app, "MOUSE4"), "the console is down");
        app.console.open = false;
        let c = app.session.cod4_mut().unwrap();
        c.hud.chat_field = Some(crate::hud::ChatField {
            team: false,
            text: String::new(),
        });
        assert!(!works(&app, "MOUSE4"), "the chat field is open");
        let c = app.session.cod4_mut().unwrap();
        c.hud.chat_field = None;
        c.session.menus.editing = Some(0);
        assert!(!works(&app, "MOUSE4"), "a menu's field takes the keys");
        let c = app.session.cod4_mut().unwrap();
        c.session.menus.editing = None;

        app.session.cod4_mut().unwrap().new_map(Default::default());
        assert!(works(&app, "K"), "a map change keeps the connection");
        player(&mut app, "unbindall");
        server(&mut app, &["K"]);
        assert!(!works(&app, "K"), "unbindall");

        // Another server starts with none, and may have a key he took back from the last one.
        join(&mut app);
        assert!(!works(&app, "MOUSE4"), "the last server's key");
        server(&mut app, &["P"]);
        assert!(works(&app, "P"));
        app.disconnect(None);
        assert!(!works(&app, "P"), "disconnected");
        assert!(!app.shell.config_text().contains("openscriptmenu y"));
    }
}
