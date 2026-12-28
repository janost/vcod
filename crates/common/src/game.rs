//! Which game an install is. A CoD1 install's version (1.1, 1.5, United
//! Offensive) is its [`crate::net::protocol::Cod1Wire`]
//! ([`crate::net::protocol::install_protocol`]); the game sits above it.

use std::ffi::OsStr;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Game {
    /// Call of Duty (2003): 1.1, 1.5 and United Offensive.
    Cod1,
    /// Call of Duty 2 1.3.
    Cod2,
    /// Call of Duty 4 1.7.
    Cod4,
}

impl Game {
    /// The game installed at `root` (the directory that holds `main/`), names case-blind: CoD4 by a
    /// `zone/` or `iw3mp.exe` (its `main/` holds `iw_*.iwd` too), CoD2 by a `main/iw_*.iwd` or
    /// `CoD2MP_s.exe`, else CoD1.
    pub fn detect(root: &Path) -> Game {
        // (lowercased name, is a directory, path) of each entry.
        let entries = |dir: &Path| -> Vec<(String, bool, std::path::PathBuf)> {
            std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| {
                    let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                    (name, e.path().is_dir(), e.path())
                })
                .collect()
        };
        let top = entries(root);
        let has_file = |n: &str| top.iter().any(|(f, d, _)| !d && f == n);
        let main = top
            .iter()
            .find(|(f, d, _)| *d && f == "main")
            .map(|(_, _, p)| entries(p))
            .unwrap_or_default();
        let iwd = main
            .iter()
            .any(|(f, d, _)| !d && f.starts_with("iw_") && f.ends_with(".iwd"));
        if top.iter().any(|(f, d, _)| *d && f == "zone") || has_file("iw3mp.exe") {
            Game::Cod4
        } else if iwd || has_file("cod2mp_s.exe") {
            Game::Cod2
        } else {
            Game::Cod1
        }
    }

    /// Whether its search path is `.iwd`s: material files, `.iwi` images and
    /// the renderer's CoD2 passes, which CoD4 draws through too.
    pub const fn uses_iwds(self) -> bool {
        match self {
            Game::Cod1 => false,
            Game::Cod2 | Game::Cod4 => true,
        }
    }

    /// Where the browser asks and servers heartbeat: cod.pm's, on the game's port. Retail's are
    /// CoDMP.exe 0x566120 (cod11-front-end.md) and cod2_lnxded `SV_MasterHeartbeat` 0x8096ed6
    /// (cod2-protocol.md).
    pub const fn master(self) -> crate::net::master::Master {
        use crate::net::master::{COD1_MASTER, COD2_MASTER, COD4_MASTER};
        match self {
            Game::Cod1 => COD1_MASTER,
            Game::Cod2 => COD2_MASTER,
            Game::Cod4 => COD4_MASTER,
        }
    }

    /// The name `--game` takes.
    pub const fn id(self) -> &'static str {
        match self {
            Game::Cod1 => "cod1",
            Game::Cod2 => "cod2",
            Game::Cod4 => "cod4",
        }
    }

    /// The name on its box, for a message to the player.
    pub const fn title(self) -> &'static str {
        match self {
            Game::Cod1 => "Call of Duty 1",
            Game::Cod2 => "Call of Duty 2",
            Game::Cod4 => "Call of Duty 4",
        }
    }
}

/// Refuses a flag that `game` would take and ignore. `table` holds the clap
/// ids of the flags only some games read, with those games; `given` answers
/// whether the command line has one.
pub fn check_flags(
    table: &[(&str, &[Game])],
    game: Game,
    given: impl Fn(&str) -> bool,
) -> anyhow::Result<()> {
    for (id, games) in table {
        if games.contains(&game) || !given(id) {
            continue;
        }
        let mut names: Vec<&str> = Vec::new();
        for g in *games {
            names.push(g.title());
            if *g == Game::Cod1 {
                names.push("United Offensive");
            }
        }
        let last = names.pop().unwrap_or_default();
        let list = match names.is_empty() {
            true => last.to_string(),
            false => format!("{} and {last}", names.join(", ")),
        };
        anyhow::bail!(
            "--{} works with {list} only; this folder holds {}.",
            id.replace('_', "-"),
            game.title()
        );
    }
    Ok(())
}

/// What `--game` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameFlag {
    Of(Game),
    /// CoD1 with the mod folder `uo`.
    Uo,
}

impl GameFlag {
    /// The name `--game` takes.
    pub const fn id(self) -> &'static str {
        match self {
            GameFlag::Of(game) => game.id(),
            GameFlag::Uo => "uo",
        }
    }
}

impl std::str::FromStr for GameFlag {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "cod1" => Ok(GameFlag::Of(Game::Cod1)),
            "uo" => Ok(GameFlag::Uo),
            "cod2" => Ok(GameFlag::Of(Game::Cod2)),
            "cod4" => Ok(GameFlag::Of(Game::Cod4)),
            _ => Err(format!("unknown game {s:?}: cod1, uo, cod2 or cod4")),
        }
    }
}

/// The game a binary starts in `root` and its `--mod-dir`. `mod_dir` is the flag's value when it was
/// given, `program` the path the process was started by, `chosen` [`crate::game_dir::chosen_by`].
pub fn pick(
    flag: Option<GameFlag>,
    mod_dir: Option<&str>,
    program: &OsStr,
    root: &Path,
    chosen: &str,
) -> anyhow::Result<(Game, String)> {
    let name = Path::new(program).file_name().unwrap_or_default();
    let name = name.to_string_lossy();
    let by_name = flag.is_none() && mod_dir.is_none() && name.to_ascii_lowercase().contains("uo");
    if flag != Some(GameFlag::Uo) && !by_name {
        let game = match flag {
            Some(GameFlag::Of(game)) => game,
            _ => Game::detect(root),
        };
        return Ok((game, mod_dir.unwrap_or("main").to_string()));
    }
    if let Some(other) = mod_dir.filter(|d| !d.eq_ignore_ascii_case("uo")) {
        anyhow::bail!(
            "--game uo reads the folder uo, not --mod-dir {other}. Leave one of the two out."
        );
    }
    if !crate::game_dir::has_uo(root) {
        let fix = match by_name {
            true => format!(
                "The program's file name, {name}, asks for it: rename the program, or name the \
                 game with --game."
            ),
            false => "Name the folder that holds main and uo with --game-dir.".to_string(),
        };
        anyhow::bail!(
            "United Offensive is not installed in {} ({chosen}): it has no uo folder with \
             pakuo*.pk3 files. {fix}",
            root.display()
        );
    }
    Ok((Game::Cod1, "uo".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn install(files: &[&str], dirs: &[&str]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for d in dirs {
            fs::create_dir_all(root.path().join(d)).unwrap();
        }
        for f in files {
            let p = root.path().join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"").unwrap();
        }
        root
    }

    #[test]
    fn detects_each_game_by_its_marker() {
        let cases: [(&[&str], &[&str], Game); 9] = [
            (&["main/pak0.pk3", "CoDMP.exe"], &[], Game::Cod1),
            (&["main/pak0.pk3", "uo/pakuo00.pk3"], &[], Game::Cod1),
            (&[], &[], Game::Cod1),
            (&["main/iw_00.iwd"], &[], Game::Cod2),
            (&["CoD2MP_s.exe"], &["main"], Game::Cod2),
            (&["iw3mp.exe"], &[], Game::Cod4),
            (&[], &["zone/english"], Game::Cod4),
            // A CoD4 install's `main/` holds `iw_*.iwd` as CoD2's does.
            (&["main/iw_00.iwd", "iw3mp.exe"], &[], Game::Cod4),
            (&["main/iw_00.iwd"], &["zone/english"], Game::Cod4),
        ];
        for (files, dirs, want) in cases {
            let root = install(files, dirs);
            assert_eq!(Game::detect(root.path()), want, "{files:?} {dirs:?}");
        }
    }

    #[test]
    fn markers_match_by_kind_and_case() {
        // A directory named like the marker file, or a pak that is not an iwd,
        // is no CoD2.
        let root = install(&["main/iw_00.pk3", "zone"], &["CoD2MP_s.exe"]);
        assert_eq!(Game::detect(root.path()), Game::Cod1);
        let root = install(&["MAIN/IW_07.IWD"], &[]);
        assert_eq!(Game::detect(root.path()), Game::Cod2);
        #[cfg(unix)]
        for (dir, want) in [("zone", Game::Cod4), ("main", Game::Cod2)] {
            let disk = install(&["zone/x.ff", "main/iw_00.iwd"], &[]);
            let root = install(&[], &[]);
            std::os::unix::fs::symlink(disk.path().join(dir), root.path().join(dir)).unwrap();
            assert_eq!(Game::detect(root.path()), want, "{dir}/ is a symlink");
        }
    }

    #[test]
    fn the_flag_overrides_detection() {
        let root = install(&["main/iw_00.iwd"], &[]);
        let flag = |s: &str| s.parse::<GameFlag>();
        let of = |flag| {
            pick(flag, None, "vcod".as_ref(), root.path(), "x")
                .unwrap()
                .0
        };
        assert_eq!(of(flag("CoD1").ok()), Game::Cod1);
        assert_eq!(of(None), Game::Cod2);
        assert_eq!(of(flag("cod4").ok()), Game::Cod4);
        assert!(flag("cod3").is_err());
    }

    /// `--game uo` and a program named after it start CoD1 over `uo`; the other flags win over the
    /// name.
    #[test]
    fn united_offensive_starts_by_flag_and_by_name() {
        let uo = install(&["main/pak0.pk3", "UO/PakUO00.pk3"], &[]);
        let plain = install(&["main/pak0.pk3", "uo/mymod.pk3"], &[]);
        let run = |program: &str, game: &str, mod_dir: Option<&str>, root: &Path| {
            let flag = (!game.is_empty()).then(|| game.parse().unwrap());
            pick(flag, mod_dir, program.as_ref(), root, "--game-dir")
                .map(|(g, dir)| (g, dir.to_ascii_lowercase()))
                .map_err(|e| e.to_string())
        };
        for (program, game, mod_dir, want) in [
            ("vcod", "uo", None, "uo"),
            ("vcod", "UO", Some("UO"), "uo"),
            ("vcod", "", Some("uo"), "uo"),
            ("vcoduo", "", None, "uo"),
            ("/games/VCoDUO.exe", "", None, "uo"),
            ("vcoduo-server", "", None, "uo"),
            ("vcod", "", None, "main"),
            ("vcod.exe", "", None, "main"),
            ("vcod-server", "", None, "main"),
            ("vcod-server.exe", "", None, "main"),
            ("/games/uo/vcod", "", None, "main"),
            ("vcoduo", "cod1", None, "main"),
            ("vcoduo", "", Some("main"), "main"),
            ("vcoduo", "", Some("mymod"), "mymod"),
        ] {
            assert_eq!(
                run(program, game, mod_dir, uo.path()),
                Ok((Game::Cod1, want.to_string())),
                "{program} --game {game:?} --mod-dir {mod_dir:?}"
            );
        }
        let e = run("vcod", "uo", Some("main"), uo.path()).unwrap_err();
        assert!(e.contains("--mod-dir main"), "{e}");
        let e = run("vcod", "uo", None, plain.path()).unwrap_err();
        assert!(
            e.contains("not installed") && !e.contains("file name"),
            "{e}"
        );
        let e = run("vcoduo", "", None, plain.path()).unwrap_err();
        assert!(e.contains("file name, vcoduo,"), "{e}");
    }
}
