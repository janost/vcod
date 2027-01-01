//! vcod started again as United Offensive or Call of Duty: from the Mods
//! menu's row, and from the question after a server of the other game refused.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::Command;

use clap::CommandFactory;
use clap::parser::ValueSource;
use vcod_common::game::GameFlag;
use winit::event_loop::ActiveEventLoop;

use crate::{App, Args, Mode};

/// What the restart chooses itself: the game and the server it opens with.
/// `--pos` goes with the map, which is no flag and is not kept.
const CHOSEN: [&str; 4] = ["game", "mod_dir", "pos", "connect"];

/// The flags of the command line without [`CHOSEN`], each `--name=value`.
pub(crate) fn kept_args(matches: &clap::ArgMatches) -> Vec<OsString> {
    let mut kept = Vec::new();
    for arg in Args::command().get_arguments() {
        let id = arg.get_id().as_str();
        let Some(long) = arg.get_long().filter(|_| !CHOSEN.contains(&id)) else {
            continue;
        };
        if matches.value_source(id) != Some(ValueSource::CommandLine) {
            continue;
        }
        if !arg.get_action().takes_values() {
            kept.push(format!("--{long}").into());
            continue;
        }
        for value in matches.get_raw(id).into_iter().flatten() {
            let mut flag = OsString::from(format!("--{long}="));
            flag.push(value);
            kept.push(flag);
        }
    }
    kept
}

/// `kept`, as `game`, on `server` when there is one.
fn restart_args(kept: &[OsString], game: GameFlag, server: Option<&str>) -> Vec<OsString> {
    let mut args = kept.to_vec();
    args.push(format!("--game={}", game.id()).into());
    args.extend(server.map(|s| format!("--connect={s}").into()));
    args
}

fn title(game: GameFlag) -> &'static str {
    match game {
        GameFlag::Uo => "United Offensive",
        GameFlag::Of(_) => "Call of Duty",
    }
}

impl App {
    /// A game, a load or a handshake that failed: the main menu says why, or
    /// asks to start the game that the server runs.
    pub(crate) fn game_failed(&mut self, err: anyhow::Error) {
        let other = match &self.mode {
            Mode::Online(online) => online.net.other_game.zip(self.connect_addr.clone()),
            _ => None,
        };
        let Some((game, server)) = other else {
            return self.disconnect(Some(format!("{err:#}")));
        };
        if game == GameFlag::Uo && !vcod_common::game_dir::has_uo(self.home.install()) {
            let why = "This server runs United Offensive, which is not installed here.";
            return self.disconnect(Some(why.into()));
        }
        self.disconnect(None);
        let mut out = Vec::new();
        self.ui
            .offer_other_game((game, title(game)), server, &self.shell, &mut out);
        self.ui_pending.extend(out);
    }

    /// Starts vcod again as `game` and quits this one.
    pub(crate) fn start_game(
        &mut self,
        event_loop: &ActiveEventLoop,
        game: GameFlag,
        server: Option<String>,
    ) {
        if self.spawn_game(std::env::current_exe(), game, server.as_deref()) {
            event_loop.exit();
        }
    }

    /// False, and the player told, when `exe` does not start.
    fn spawn_game(
        &mut self,
        exe: io::Result<PathBuf>,
        game: GameFlag,
        server: Option<&str>,
    ) -> bool {
        self.config.flush(&self.shell);
        let args = restart_args(&self.kept_args, game, server);
        let started = exe.and_then(|exe| Command::new(exe).args(args).spawn());
        if let Err(e) = &started {
            self.tell_player(format!(
                "{} did not start: {e}. Quit and start vcod with --game {}.",
                title(game),
                game.id()
            ));
        }
        started.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::UiEffect;
    use crate::tests::{answer_connect, bare_app, bare_app_on};
    use clap::Parser;
    use std::time::{Duration, Instant};
    use vcod_common::game::Game;
    use vcod_common::net::NetState;
    use vcod_common::pk3::Pk3Fs;

    /// Every flag passes through, a new one too; the game and the map or server it opened with
    /// do not. The address stays one argument whatever it holds.
    #[test]
    fn the_restart_keeps_the_flags_and_picks_the_game() {
        let line = [
            "vcod",
            "mp_x",
            "--pos",
            "-1 2 3 4",
            "--game",
            "cod1",
            "--mod-dir=main",
            "--connect",
            "5.6.7.8:1",
            "--game-dir",
            "/a b",
            "--vanilla",
            "--exec",
            "set a 1; b",
            "--exec=-c",
            "--team",
            "allies",
        ];
        let kept = kept_args(&Args::command().get_matches_from(line));
        let want = [
            "--game-dir=/a b",
            "--vanilla",
            "--team=allies",
            "--exec=set a 1; b",
            "--exec=-c",
        ];
        assert_eq!(kept, want);
        let evil = "--game=cod2 $(x); \"y\"";
        for (game, server) in [
            (GameFlag::Uo, None),
            (GameFlag::Uo, Some("1.2.3.4:28960")),
            (GameFlag::Of(Game::Cod1), Some(evil)),
        ] {
            let args = restart_args(&kept, game, server);
            let again = Args::try_parse_from([OsString::from("vcod")].into_iter().chain(args));
            let again = again.unwrap_or_else(|e| panic!("{server:?}: {e}"));
            assert_eq!(again.connect.as_deref(), server);
            assert_eq!(again.game, Some(game));
            assert_eq!(again.exec, ["set a 1; b", "-c"]);
        }
    }

    #[test]
    fn a_restart_that_does_not_start_is_told() {
        let mut app = bare_app(Game::Cod1);
        // This test binary stands in: it ends on an option it does not know.
        assert!(app.spawn_game(std::env::current_exe(), GameFlag::Uo, None));
        assert!(app.told.is_empty());
        assert!(!app.spawn_game(Ok("/nonexistent/vcod".into()), GameFlag::Uo, None));
        let told = app.told.pop_front().unwrap();
        assert!(
            told.starts_with("United Offensive did not start: "),
            "{told}"
        );
    }

    /// Off the wire to the click on Yes.
    #[test]
    fn a_server_of_the_other_game_offers_the_restart() {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap().to_string();
        let cod1 = Some(GameFlag::Of(Game::Cod1));
        let absent = "This server runs United Offensive, which is not installed here.";
        for (uo_client, version, installed, offered, want) in [
            (false, "1.51", false, None, absent),
            (false, "1.51", true, Some(GameFlag::Uo), ""),
            (false, "", true, None, "refused"),
            (true, "1.1", true, cod1, ""),
            (true, "1.5", true, cod1, ""),
        ] {
            let root = tempfile::tempdir().unwrap();
            let uo = root.path().join("uo");
            if installed {
                std::fs::create_dir_all(&uo).unwrap();
                let pak = vcod_common::testing::pk3_with(&[("a.txt", b"a")]);
                std::fs::write(uo.join("pakuo00.pk3"), pak).unwrap();
            }
            let mut app = match uo_client {
                true => bare_app_on(Pk3Fs::open(&uo).unwrap()),
                false => bare_app(Game::Cod1),
            };
            app.home = root.path().into();
            app.connect(addr.clone());
            let Mode::Online(online) = &mut app.mode else {
                panic!("no join");
            };
            let net = &mut online.net;
            let refusal = format!("error\nEXE_SERVER_IS_DIFFERENT_VER\u{15}{version}\n");
            answer_connect(net, &server, &refusal);
            while net.state() != NetState::Disconnected {
                net.pump();
                std::thread::sleep(Duration::from_millis(1));
            }
            app.game_failed(anyhow::anyhow!("refused"));
            assert!(matches!(app.mode, Mode::Idle));
            let said = app.ui.cvar("com_errorMessage", &app.shell).unwrap();
            assert_eq!(said, want, "{version} installed {installed}");
            assert_eq!(app.ui.active(), offered.is_some(), "the question is up");
            // Yes.
            app.ui.mouse_move(250.0, 242.0, 640.0, 480.0, &app.shell);
            let out = app.ui.click(Instant::now(), &app.shell);
            let started = out.iter().find_map(|e| match e {
                UiEffect::StartGame(game, server) => Some((*game, server.clone())),
                _ => None,
            });
            let want = offered.map(|game| (game, Some(addr.clone())));
            assert_eq!(started, want, "{version} installed {installed}");
            assert!(!app.ui.active());
        }
    }
}
