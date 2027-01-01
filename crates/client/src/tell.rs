//! The one way a failure reaches the player ([`App::tell_player`]): a click
//! or a command that ends in a log line looks like nothing happened.

use std::time::Instant;

use crate::{App, Mode, Phase, console};

/// What the player is told when a mod's or the game's own files do not open.
pub(crate) fn unopened(e: &anyhow::Error) -> String {
    format!("The game files do not open: {e:#}. Pick another mod, or start vcod again.")
}

impl App {
    /// Tells the player what failed, then what to do: in the console and,
    /// unless that is open, on the screen once [`Self::show_told`] can, in the
    /// game's message window or in `error_popmenu` over the menu that is up.
    pub(crate) fn tell_player(&mut self, text: impl Into<String>) {
        let text = text.into();
        console::log::print(&format!("^3{text}"));
        if !self.console.open && !self.told.contains(&text) {
            self.told.push_back(text);
        }
    }

    /// Once a loop: what [`Self::tell_player`] left, one popup at a time.
    pub(crate) fn show_told(&mut self) {
        let failed = [self.config.take_failure(), self.ui.browser.take_failure()];
        for text in failed.into_iter().flatten() {
            self.tell_player(text);
        }
        let Some(text) = self.told.front().cloned() else {
            return;
        };
        let shown = match &self.mode {
            // No menu and no message window: the console has it.
            Mode::Fly(_) => true,
            _ if self.joining() => false,
            _ if self.in_game() && !self.ui.players_menu() => self.message_line(&text),
            _ => match self.session.cod4_front_mut() {
                Some(f) => f.tell(&text),
                None => {
                    let mut out = Vec::new();
                    let shown = self.ui.tell(&text, &self.shell, &mut out);
                    self.ui_pending.extend(out);
                    shown
                }
            },
        };
        if shown {
            self.told.pop_front();
        }
    }

    /// `text` in the game's message window; false before the game draws one.
    fn message_line(&mut self, text: &str) -> bool {
        match &self.mode {
            Mode::Online(online) => {
                let live = matches!(online.phase, Phase::Live(_));
                if let Some(hud) = self.hud.as_mut().filter(|_| live) {
                    let now = Instant::now() - self.start;
                    hud.game_message(text, (now.as_secs_f64() * 1000.0) as i32);
                }
                live
            }
            _ => {
                self.session.notice(text.to_string());
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cod2_client::Cod2Client;
    use crate::session::Session;
    use crate::tests::{app_in_game, bare_app, bare_app_on};
    use vcod_common::game::Game;
    use winit::keyboard::KeyCode;

    fn popup(app: &App) -> Option<String> {
        app.ui.cvar("com_errorMessage", &app.shell)
    }

    #[test]
    fn a_failure_is_a_popup_over_the_cod1_and_cod2_menus() {
        let fs = [
            (Game::Cod1, vcod_common::testing::game_fs()),
            (Game::Cod2, vcod_common::testing::cod2_fs()),
        ];
        for (game, fs) in fs {
            let Some(fs) = fs else { continue };
            let mut app = bare_app_on(fs);
            if game == Game::Cod2 {
                app.session = Session::Cod2(Box::new(Cod2Client::new(None)));
            }
            app.enter_menu(None);
            // No port number: nothing is looked up.
            app.connect("nowhere:port".into());
            let until = Instant::now() + std::time::Duration::from_secs(10);
            while app.joining() && Instant::now() < until {
                app.poll_cod2_connect();
                std::thread::yield_now();
            }
            app.config.mark();
            app.config.flush(&app.shell);
            app.show_told();
            assert_eq!(
                popup(&app).as_deref(),
                Some(
                    "No server found under the name \"nowhere:port\". Check the spelling or use \
                     its IP address."
                ),
                "{game:?}"
            );
            app.show_told();
            assert!(popup(&app).unwrap().starts_with("No server"), "still up");
            let shell = &app.shell;
            assert!(app.ui.key(KeyCode::Escape, shell).0);
            app.show_told();
            let text = popup(&app).unwrap();
            assert!(text.starts_with("Your settings are not saved"), "{text}");
            app.ui.key(KeyCode::Escape, &app.shell);
            app.show_told();
            assert_eq!(popup(&app).as_deref(), Some(""));
            assert!(app.ui.active() && app.told.is_empty());
        }
    }

    #[test]
    fn a_failure_is_a_popup_over_the_cod4_menu() {
        let Some((mut front, _, players)) = crate::cod4_front::tests::front() else {
            return;
        };
        let cache = players.path().join("servercache.dat");
        std::fs::write(&cache, b"torn").unwrap();
        front.menus.browser = crate::play::cod4_menus::browser::Browser::with_cache(cache);
        let addr = "10.0.0.1:28960".parse().ok();
        front.menus.browser.add_favorite(addr, "Home");
        let mut app = bare_app(Game::Cod4);
        app.session = Session::Cod4Menu(Box::new(front));
        app.load_cod4_profile("gone");
        app.show_told();
        let top = |app: &mut App| {
            let f = app.session.cod4_front_mut().unwrap();
            let shown = f.menus.ui.dvars.get("com_errormessage").cloned();
            (f.menus.open().unwrap().name.clone(), shown.unwrap())
        };
        let (menu, text) = top(&mut app);
        assert_eq!(menu, "error_popmenu");
        assert!(text.starts_with("The profile gone is gone"), "{text}");
        let f = app.session.cod4_front_mut().unwrap();
        assert!(f.key(KeyCode::Escape, None));
        assert_eq!(top(&mut app), ("main_text".into(), String::new()));
        app.cod4_front_requests();
        app.show_told();
        let (menu, text) = top(&mut app);
        assert_eq!(menu, "error_popmenu");
        assert!(text.starts_with("Your favourites are not saved"), "{text}");
    }

    /// The line waits for the map; an open console has it already.
    #[test]
    fn a_failure_in_a_game_is_a_message_line() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let (mut app, _server) = app_in_game();
        app.hud = Some(crate::hud::Hud::new(&fs).unwrap());
        app.console.open = true;
        app.tell_player("read in the console");
        assert!(app.told.is_empty());
        app.console.open = false;
        app.tell_player("not saved");
        app.tell_player("not saved");
        app.show_told();
        assert_eq!(app.told, ["not saved"], "no map yet");
        let cs = [String::from("\\mapname\\mp_harbor")];
        let (_, world, _) = crate::reread_live_map(&fs, &cs).unwrap();
        if let Mode::Online(online) = &mut app.mode {
            online.phase = Phase::Live(Box::new(crate::LivePhase::new(world, Vec::new())));
        }
        app.show_told();
        assert!(app.told.is_empty() && !app.ui.active());
        assert!(!app.hud.as_ref().unwrap().no_game_messages());
    }
}
