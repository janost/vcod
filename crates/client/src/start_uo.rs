//! vcod started again as United Offensive: from the Mods menu's row, and
//! from the popup a 1.1 or 1.5 install shows for a UO server.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::Command;

use clap::CommandFactory;
use clap::parser::ValueSource;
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

/// `kept`, as United Offensive, on `server` when there is one.
fn restart_args(kept: &[OsString], server: Option<&str>) -> Vec<OsString> {
    let mut args = kept.to_vec();
    args.push("--game=uo".into());
    args.extend(server.map(|s| format!("--connect={s}").into()));
    args
}

impl App {
    /// A game, a load or a handshake that failed: the main menu says why, or
    /// asks to start United Offensive when that is what the server runs.
    pub(crate) fn game_failed(&mut self, err: anyhow::Error) {
        let uo_server = match &self.mode {
            Mode::Online { net, .. } if net.uo_server => self.connect_addr.clone(),
            _ => None,
        };
        let Some(server) = uo_server else {
            return self.disconnect(Some(format!("{err:#}")));
        };
        if !vcod_common::game_dir::has_uo(&self.game_dir) {
            let why = "This server runs United Offensive, which is not installed here.";
            return self.disconnect(Some(why.into()));
        }
        self.disconnect(None);
        let mut out = Vec::new();
        self.ui.offer_uo(server, &self.shell, &mut out);
        self.ui_pending.extend(out);
    }

    /// Starts vcod again as United Offensive and quits this one.
    pub(crate) fn start_uo(&mut self, event_loop: &ActiveEventLoop, server: Option<String>) {
        if self.spawn_uo(std::env::current_exe(), server.as_deref()) {
            event_loop.exit();
        }
    }

    /// False, and the player told, when `exe` does not start.
    fn spawn_uo(&mut self, exe: io::Result<PathBuf>, server: Option<&str>) -> bool {
        self.config.flush(&self.shell);
        let args = restart_args(&self.kept_args, server);
        let started = exe.and_then(|exe| Command::new(exe).args(args).spawn());
        if let Err(e) = &started {
            self.tell_player(format!(
                "United Offensive did not start: {e}. Quit and start vcod with --game uo."
            ));
        }
        started.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::UiEffect;
    use crate::tests::{answer_connect, bare_app};
    use clap::Parser;
    use std::time::{Duration, Instant};
    use vcod_common::net::NetState;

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
        for server in [None, Some("1.2.3.4:28960"), Some(evil)] {
            let args = restart_args(&kept, server);
            let again = Args::try_parse_from([OsString::from("vcod")].into_iter().chain(args));
            let again = again.unwrap_or_else(|e| panic!("{server:?}: {e}"));
            assert_eq!(again.connect.as_deref(), server);
            assert_eq!(again.game, Some(vcod_common::game::GameFlag::Uo));
            assert_eq!(again.exec, ["set a 1; b", "-c"]);
        }
    }

    #[test]
    fn a_restart_that_does_not_start_is_told() {
        let mut app = bare_app(vcod_common::game::Game::Cod1);
        // This test binary stands in: it ends on an option it does not know.
        assert!(app.spawn_uo(std::env::current_exe(), None));
        assert!(app.told.is_empty());
        assert!(!app.spawn_uo(Ok("/nonexistent/vcod".into()), None));
        let told = app.told.pop_front().unwrap();
        assert!(
            told.starts_with("United Offensive did not start: "),
            "{told}"
        );
    }

    /// Off the wire to the click on Yes.
    #[test]
    fn a_refused_uo_server_offers_the_restart() {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap().to_string();
        for (version, installed) in [("1.51", false), ("1.51", true), ("", true)] {
            let root = tempfile::tempdir().unwrap();
            let mut app = bare_app(vcod_common::game::Game::Cod1);
            app.game_dir = root.path().to_path_buf();
            if installed {
                std::fs::create_dir_all(root.path().join("uo")).unwrap();
                std::fs::write(root.path().join("uo/pakuo00.pk3"), b"").unwrap();
            }
            app.connect(addr.clone());
            let Mode::Online { net, .. } = &mut app.mode else {
                panic!("no join");
            };
            let refusal = format!("error\nEXE_SERVER_IS_DIFFERENT_VER\u{15}{version}\n");
            answer_connect(net, &server, &refusal);
            while net.state() != NetState::Disconnected {
                net.pump();
                std::thread::sleep(Duration::from_millis(1));
            }
            app.game_failed(anyhow::anyhow!("refused"));
            assert!(matches!(app.mode, Mode::Idle));
            let said = app.ui.cvar("com_errorMessage", &app.shell).unwrap();
            let want = match (version, installed) {
                ("", _) => "refused",
                (_, false) => "This server runs United Offensive, which is not installed here.",
                (_, true) => "",
            };
            assert_eq!(said, want, "{version} installed {installed}");
            assert_eq!(app.ui.active(), want.is_empty(), "the question is up");
            // Yes.
            app.ui.mouse_move(250.0, 242.0, 640.0, 480.0, &app.shell);
            let out = app.ui.click(Instant::now(), &app.shell);
            let start = UiEffect::StartUo(Some(addr.clone()));
            assert_eq!(out.contains(&start), want.is_empty(), "{out:?}");
            assert!(!app.ui.active());
        }
    }
}
