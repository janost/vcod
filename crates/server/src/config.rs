//! `--config`: a retail `server.cfg` read before the first level loads, as
//! `+exec server.cfg +map_rotate` runs one. Its sets go in front of the command
//! line's; what only a running server can answer waits for its console.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use vcod_common::game::Game;
use vcod_common::game_dir::Home;
use vcod_common::text::{cmd_tokenize, split_commands, utf8_or_latin1};
use vcod_server::cvars::{Cvars, set_args, set_flags};
use vcod_server::engine::GameModule;
use vcod_server::engine::console::default_cfg;

/// How deep `exec`s are followed; one deeper is left to the console, which
/// counts its own.
const MAX_DEPTH: u32 = 8;

/// What the files of `--config` hold, in order.
#[derive(Default)]
pub struct Config {
    /// The files read.
    pub files: Vec<PathBuf>,
    /// The cvars they set.
    pub sets: Vec<(String, String)>,
    /// The flags `seta`, `sets` and `setu` give their cvar.
    pub flags: Vec<(String, u16)>,
    /// The map of the last `map` line, `None` when a `map_rotate` follows it.
    pub map: Option<String>,
    /// Every other line, for the console once the level is up.
    pub lines: Vec<String>,
}

/// Where a config is looked for, and the game whose console it is written for.
pub struct Source<'a> {
    pub game: Game,
    pub home: &'a Home,
    /// The game's folders, highest priority first.
    pub folders: Vec<&'a str>,
    /// The cvars a line without `set` may name.
    pub cvars: Cvars,
}

impl Source<'_> {
    /// `name` in the working directory, else in the game's folders.
    fn read(&self, name: &Path) -> Result<Option<(PathBuf, String)>> {
        let folders = self.folders.iter();
        let kept = folders.flat_map(|d| self.home.dirs(Path::new(d).join(name)));
        for path in std::iter::once(name.to_path_buf()).chain(kept) {
            let bytes = vcod_common::files::read_if_any(&path).with_context(|| {
                let path = path.display();
                format!("cannot read the config {path}; name a file this user can read")
            })?;
            if let Some(bytes) = bytes {
                return Ok(Some((path, utf8_or_latin1(bytes))));
            }
        }
        Ok(None)
    }
}

impl Config {
    pub fn read(&mut self, name: &Path, from: &Source) -> Result<()> {
        let Some((path, text)) = from.read(name)? else {
            bail!(
                "--config {}: no such file here or in the folders {} of {}. Give its whole path, \
                 or put it into one of them.",
                name.display(),
                from.folders.join(", "),
                from.home.root().display()
            );
        };
        self.files.push(path);
        self.run(&text, from, 0)
    }

    fn run(&mut self, text: &str, from: &Source, depth: u32) -> Result<()> {
        for line in split_commands(text) {
            let mut argv = cmd_tokenize(from.game, &line);
            let Some(cmd) = argv.first().map(|c| c.to_ascii_lowercase()) else {
                continue;
            };
            match (cmd.as_str(), argv.as_slice()) {
                ("map", [_, map, ..]) => {
                    self.map = Some(map.clone());
                    continue;
                }
                ("map_rotate", _) => {
                    self.map = None;
                    continue;
                }
                ("exec", [_, file]) if depth < MAX_DEPTH => {
                    if let Some((path, text)) = from.read(Path::new(&default_cfg(file)))? {
                        self.files.push(path);
                        self.run(&text, from, depth + 1)?;
                        continue;
                    }
                }
                ("set" | "seta" | "sets" | "setu", _) => {}
                (name, _) if from.cvars.lookup(name).is_some() => argv.insert(0, "set".into()),
                _ => argv.clear(),
            }
            match set_args(&argv) {
                Some((name, value)) if names_a_cvar(name) => {
                    self.sets.push((name.to_string(), value));
                    let bits = set_flags(&cmd);
                    if bits != 0 {
                        self.flags.push((name.to_string(), bits));
                    }
                }
                _ => self.lines.push(line),
            }
        }
        Ok(())
    }
}

/// Whether `NAME=VALUE` and a console line can both name such a cvar.
pub fn names_a_cvar(name: &str) -> bool {
    !name.is_empty() && !name.contains([' ', '\t', '"', ';', '\\', '='])
}

/// The cvars `game`'s engine has before a level: what a retail console sets
/// without `set` while it runs its startup configs.
pub fn engine_cvars(game: Game) -> Cvars {
    use vcod_server::{cod2, cod4};
    let (map, gametype, hostname) = Default::default();
    let cvars = match game {
        Game::Cod1 => None,
        Game::Cod2 => {
            let cfg = cod2::Cod2Config {
                map,
                gametype,
                hostname,
                max_clients: 1,
                gametype_script: None,
            };
            let bare = cod2::Cod2Server::new(cfg, 1, std::time::Instant::now());
            GameModule::cvars(&bare).cloned()
        }
        Game::Cod4 => {
            let cfg = cod4::Cod4Config {
                map,
                gametype,
                hostname,
                max_clients: 1,
            };
            GameModule::cvars(&cod4::Cod4Server::new(cfg, 1)).cloned()
        }
    };
    // UO's table holds 1.1's and 1.5's names too.
    cvars.unwrap_or_else(|| Cvars::for_protocol(22))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The files of `files` in a game folder's `main`, the first one read.
    fn read(game: Game, files: &[(&str, &str)]) -> Result<Config> {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("main")).unwrap();
        for (name, text) in files {
            std::fs::write(root.path().join("main").join(name), text).unwrap();
        }
        let from = Source {
            game,
            home: &Home::from(root.path()),
            folders: vec!["main"],
            cvars: engine_cvars(game),
        };
        let mut config = Config::default();
        config.read(Path::new("vc_test_server.cfg"), &from)?;
        Ok(config)
    }

    #[test]
    fn a_config_splits_into_sets_a_map_and_console_lines() {
        let text = concat!(
            "// set vc_a 0\r\n",
            "set vc_a \"b; c\" // note\r\n",
            "SET vc_b d e; sets _Admin \"me\"\r\n",
            "set g_password \"\"\r\n",
            "g_gametype sd\r\n",
            "map mp_x\r\n",
            "g_gametype\r\n",
            "set vc_c\r\n",
            "set vc=d 1\r\n",
            "nosuch 1\r\n",
            "say hi\r\n",
            "exec vc_test_more\r\n",
            "exec vc_test_none\r\n",
        );
        for game in [Game::Cod1, Game::Cod2, Game::Cod4] {
            let more = ("vc_test_more.cfg", "set vc_a 2\n");
            let c = read(game, &[("vc_test_server.cfg", text), more]).unwrap();
            let sets: Vec<_> = c.sets.iter().map(|(n, v)| (&**n, &**v)).collect();
            let want = [
                ("vc_a", "b; c"),
                ("vc_b", "d e"),
                ("_Admin", "me"),
                ("g_password", ""),
                ("g_gametype", "sd"),
                ("vc_a", "2"),
            ];
            assert_eq!(sets, want, "{game:?}");
            assert_eq!(c.flags, [("_Admin".to_string(), set_flags("sets"))]);
            assert_eq!(c.map.as_deref(), Some("mp_x"));
            let left = [
                "g_gametype",
                "set vc_c",
                "set vc=d 1",
                "nosuch 1",
                "say hi",
                "exec vc_test_none",
            ];
            assert_eq!(c.lines, left, "{game:?}");
            assert_eq!(c.files.len(), 2, "{game:?}");
        }
        let own = "set vc_a 1\nmap mp_x\nmap_rotate\nexec vc_test_server.cfg\n";
        let c = read(Game::Cod1, &[("vc_test_server.cfg", own)]).unwrap();
        assert_eq!(c.map, None, "map_rotate after map");
        assert_eq!(c.lines.len(), 1, "a config that execs itself ends");
        let e = read(Game::Cod1, &[]).err().unwrap().to_string();
        assert!(e.contains("vc_test_server.cfg: no such file"), "{e}");
    }
}
